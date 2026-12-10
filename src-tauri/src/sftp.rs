//! SFTP file manager core.
//!
//! An SFTP view uses its own SSH connection (not the terminal's), so a large transfer
//! never delays keystrokes in the terminal tab it was opened from.

use crate::ssh::{self, CmdError, CmdResult, ConnectRequest, PaneEvent};
use crate::AppState;
use parking_lot::Mutex as PMutex;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::ipc::Channel;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub struct SftpConn {
    sftp: SftpSession,
    _handle: ssh::SshHandle,
    pub home: String,
}

#[derive(Default)]
pub struct SftpConns {
    map: PMutex<HashMap<String, Arc<SftpConn>>>,
    cancels: PMutex<HashMap<String, Arc<AtomicBool>>>,
}

impl SftpConns {
    fn get(&self, id: &str) -> CmdResult<Arc<SftpConn>> {
        self.map
            .lock()
            .get(id)
            .cloned()
            .ok_or_else(|| CmdError::new("NOT_CONNECTED", "SFTP 연결이 없습니다. 다시 연결하세요."))
    }
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub mtime: Option<u64>,
    pub perm: Option<String>,
    pub hidden: bool,
}

fn map_err(op: &str, e: impl std::fmt::Display) -> CmdError {
    let s = e.to_string();
    let lower = s.to_lowercase();
    if lower.contains("permission") {
        CmdError::new("PERMISSION_DENIED", format!("{op}: 권한이 없습니다"))
    } else if lower.contains("no such file") || lower.contains("not found") {
        CmdError::new("NOT_FOUND", format!("{op}: 파일 또는 폴더가 없습니다"))
    } else {
        CmdError::new("SFTP_ERROR", format!("{op}: {s}"))
    }
}

fn perm_string(mode: u32, is_dir: bool, is_link: bool) -> String {
    let t = if is_link { 'l' } else if is_dir { 'd' } else { '-' };
    let mut s = String::with_capacity(10);
    s.push(t);
    for shift in [6, 3, 0] {
        let b = (mode >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

pub fn rjoin(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Reject remote names that would escape the target local folder or are invalid on Windows.
pub fn safe_local_name(name: &str) -> Result<String, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(format!("안전하지 않은 파일 이름: {name:?}"));
    }
    let mut n: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 32 { '_' } else { c })
        .collect();
    // Windows strips trailing dots/spaces
    while n.ends_with('.') || n.ends_with(' ') {
        n.pop();
        n.push('_');
        break;
    }
    let stem = n.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1",
        "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        n = format!("_{n}");
    }
    Ok(n)
}

// ---------------------------------------------------------------- connection

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpOpenResult {
    pub home: String,
    pub start: String,
    pub host: String,
    pub username: String,
}

pub async fn open(
    state: &AppState,
    sftp_id: String,
    req: ConnectRequest,
    start_path: Option<String>,
    on_event: Channel<PaneEvent>,
) -> CmdResult<SftpOpenResult> {
    let r = ssh::resolve(state, &req)?;
    let ssh::Connected { handle, resolved } = ssh::connect(state, r, Some(on_event), sftp_id.clone()).await?;
    let _ = ssh::maybe_save_password(state, &resolved, &req);
    let ch = handle
        .channel_open_session()
        .await
        .map_err(|e| CmdError::new("CHANNEL_FAILED", format!("SFTP 채널을 열 수 없습니다: {e}")))?;
    ch.request_subsystem(true, "sftp")
        .await
        .map_err(|e| CmdError::new("CHANNEL_FAILED", format!("SFTP 서브시스템 요청 실패: {e}")))?;
    let cfg = russh_sftp::client::Config {
        max_concurrent_reads: 64,
        max_concurrent_writes: 64,
        ..Default::default()
    };
    let sftp = SftpSession::new_with_config(ch.into_stream(), cfg)
        .await
        .map_err(|e| CmdError::new("SFTP_ERROR", format!("SFTP 초기화 실패: {e}")))?;
    let home = sftp.canonicalize(".").await.map(|s| s.to_string()).unwrap_or_else(|_| "/".into());
    // Start in the terminal's current directory if we know it and it exists; else home.
    let mut start = home.clone();
    if let Some(p) = start_path.filter(|p| !p.is_empty()) {
        let p = if p == "~" {
            home.clone()
        } else if let Some(rest) = p.strip_prefix("~/") {
            rjoin(&home, rest)
        } else {
            p
        };
        if let Ok(m) = sftp.metadata(p.clone()).await {
            if m.file_type().is_dir() {
                start = p;
            }
        }
    }
    let conn = Arc::new(SftpConn { sftp, _handle: handle, home: home.clone() });
    state.sftp.map.lock().insert(sftp_id, conn);
    Ok(SftpOpenResult { home, start, host: resolved.host, username: resolved.username })
}

pub async fn close(state: &AppState, sftp_id: &str) {
    let c = state.sftp.map.lock().remove(sftp_id);
    if let Some(c) = c {
        let _ = c.sftp.close().await;
    }
}

// ---------------------------------------------------------------- remote ops

pub async fn list(state: &AppState, sftp_id: &str, path: &str) -> CmdResult<Vec<Entry>> {
    let c = state.sftp.get(sftp_id)?;
    let rd = c.sftp.read_dir(path.to_string()).await.map_err(|e| map_err("목록 읽기", e))?;
    let mut out = Vec::new();
    for e in rd {
        let name = e.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let md = e.metadata();
        let is_link = e.file_type().is_symlink();
        let mut is_dir = e.file_type().is_dir();
        let full = rjoin(path, &name);
        if is_link {
            // Show where a link points to (dir or file) without following it for transfers.
            if let Ok(t) = c.sftp.metadata(full.clone()).await {
                is_dir = t.file_type().is_dir();
            }
        }
        out.push(Entry {
            hidden: name.starts_with('.'),
            name,
            path: full,
            is_dir,
            is_link,
            size: md.size.unwrap_or(0),
            mtime: md.mtime.map(|m| m as u64),
            perm: md.permissions.map(|p| perm_string(p, is_dir, is_link)),
        });
    }
    Ok(out)
}

pub async fn mkdir(state: &AppState, sftp_id: &str, path: &str) -> CmdResult<()> {
    let c = state.sftp.get(sftp_id)?;
    c.sftp.create_dir(path.to_string()).await.map_err(|e| map_err("폴더 만들기", e))
}

pub async fn rename(state: &AppState, sftp_id: &str, from: &str, to: &str) -> CmdResult<()> {
    let c = state.sftp.get(sftp_id)?;
    if c.sftp.try_exists(to.to_string()).await.unwrap_or(false) {
        return Err(CmdError::new("EXISTS", "같은 이름이 이미 있습니다"));
    }
    c.sftp.rename(from.to_string(), to.to_string()).await.map_err(|e| map_err("이름 바꾸기", e))
}

pub async fn remove(state: &AppState, sftp_id: &str, paths: Vec<String>) -> CmdResult<()> {
    let c = state.sftp.get(sftp_id)?;
    for p in paths {
        remove_remote_recursive(&c.sftp, &p).await?;
    }
    Ok(())
}

async fn remove_remote_recursive(sftp: &SftpSession, path: &str) -> CmdResult<()> {
    let md = sftp.symlink_metadata(path.to_string()).await.map_err(|e| map_err("삭제", e))?;
    if md.file_type().is_dir() {
        // iterative stack (no async recursion); never follows symlinks
        let mut stack = vec![(path.to_string(), false)];
        while let Some((dir, visited)) = stack.pop() {
            if visited {
                sftp.remove_dir(dir.clone()).await.map_err(|e| map_err("폴더 삭제", e))?;
                continue;
            }
            stack.push((dir.clone(), true));
            for e in sftp.read_dir(dir.clone()).await.map_err(|e| map_err("목록 읽기", e))? {
                let n = e.file_name();
                if n == "." || n == ".." {
                    continue;
                }
                let p = rjoin(&dir, &n);
                if e.file_type().is_dir() {
                    stack.push((p, false));
                } else {
                    sftp.remove_file(p).await.map_err(|e| map_err("파일 삭제", e))?;
                }
            }
        }
        Ok(())
    } else {
        sftp.remove_file(path.to_string()).await.map_err(|e| map_err("파일 삭제", e))
    }
}

// ---------------------------------------------------------------- local ops

pub fn local_list(path: &str) -> CmdResult<Vec<Entry>> {
    let rd = std::fs::read_dir(path).map_err(|e| map_err("로컬 목록 읽기", e))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(lmd) = e.path().symlink_metadata() else { continue };
        let is_link = lmd.file_type().is_symlink();
        let md = if is_link { e.path().metadata().unwrap_or(lmd.clone()) } else { lmd.clone() };
        #[cfg(windows)]
        let hidden = {
            use std::os::windows::fs::MetadataExt;
            name.starts_with('.') || (lmd.file_attributes() & 0x2) != 0
        };
        #[cfg(not(windows))]
        let hidden = name.starts_with('.');
        out.push(Entry {
            name,
            path: e.path().to_string_lossy().to_string(),
            is_dir: md.is_dir(),
            is_link,
            size: if md.is_dir() { 0 } else { md.len() },
            mtime: md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()),
            perm: None,
            hidden,
        });
    }
    Ok(out)
}

pub fn local_roots() -> Vec<String> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .map(|c| format!("{}:\\", c as char))
            .filter(|d| Path::new(d).exists())
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".into()]
    }
}

pub fn local_remove(paths: Vec<String>) -> CmdResult<()> {
    for p in paths {
        let pb = PathBuf::from(&p);
        let md = pb.symlink_metadata().map_err(|e| map_err("삭제", e))?;
        if md.is_dir() {
            std::fs::remove_dir_all(&pb).map_err(|e| map_err("폴더 삭제", e))?;
        } else {
            std::fs::remove_file(&pb).map_err(|e| map_err("파일 삭제", e))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- transfers

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferItem {
    /// source path (local path for upload, remote path for download)
    pub src: String,
    /// destination directory
    pub dest_dir: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TransferEvent {
    #[serde(rename_all = "camelCase")]
    Progress { file: String, bytes: u64, total: u64, file_bytes: u64, file_total: u64, speed: f64 },
    #[serde(rename_all = "camelCase")]
    FileDone { file: String },
    #[serde(rename_all = "camelCase")]
    Skipped { file: String, reason: String },
    #[serde(rename_all = "camelCase")]
    Finished { ok: bool, cancelled: bool, error: Option<String>, bytes: u64, seconds: f64 },
}

struct Job {
    src: String,
    dest: String,
    size: u64,
    is_dir: bool,
}

struct Progress<'a> {
    ch: &'a Channel<TransferEvent>,
    total: u64,
    done: u64,
    start: Instant,
    last_emit: Instant,
}

impl Progress<'_> {
    fn tick(&mut self, file: &str, fb: u64, ft: u64, force: bool) {
        if force || self.last_emit.elapsed() >= Duration::from_millis(150) {
            self.last_emit = Instant::now();
            let secs = self.start.elapsed().as_secs_f64().max(0.001);
            let _ = self.ch.send(TransferEvent::Progress {
                file: file.to_string(),
                bytes: self.done,
                total: self.total,
                file_bytes: fb,
                file_total: ft,
                speed: self.done as f64 / secs,
            });
        }
    }
}

pub fn cancel(state: &AppState, transfer_id: &str) {
    if let Some(f) = state.sftp.cancels.lock().get(transfer_id) {
        f.store(true, Ordering::SeqCst);
    }
}

const CHUNK: usize = 256 * 1024;

/// direction: "upload" | "download". overwrite: replace existing files, else skip them.
pub async fn transfer(
    state: &AppState,
    sftp_id: String,
    transfer_id: String,
    direction: String,
    items: Vec<TransferItem>,
    overwrite: bool,
    on_event: Channel<TransferEvent>,
) -> CmdResult<()> {
    let c = state.sftp.get(&sftp_id)?;
    let flag = Arc::new(AtomicBool::new(false));
    state.sftp.cancels.lock().insert(transfer_id.clone(), flag.clone());
    let upload = direction == "upload";
    let start = Instant::now();

    let result: CmdResult<u64> = async {
        // 1) plan: expand directories (symlinked dirs are not followed)
        let mut jobs = Vec::new();
        for it in &items {
            if upload {
                plan_local(&it.src, &it.dest_dir, &mut jobs, &on_event)?;
            } else {
                plan_remote(&c.sftp, &it.src, &it.dest_dir, &mut jobs, &on_event).await?;
            }
        }
        let total = jobs.iter().map(|j| j.size).sum();
        let mut pr = Progress { ch: &on_event, total, done: 0, start, last_emit: Instant::now() };

        // 2) run
        for j in &jobs {
            if flag.load(Ordering::SeqCst) {
                return Err(CmdError::new("CANCELLED", "취소됨"));
            }
            if j.is_dir {
                if upload {
                    if !c.sftp.try_exists(j.dest.clone()).await.unwrap_or(false) {
                        c.sftp.create_dir(j.dest.clone()).await.map_err(|e| map_err(&format!("폴더 만들기 {}", j.dest), e))?;
                    }
                } else {
                    std::fs::create_dir_all(&j.dest).map_err(|e| map_err(&format!("폴더 만들기 {}", j.dest), e))?;
                }
                continue;
            }
            let exists = if upload {
                c.sftp.try_exists(j.dest.clone()).await.unwrap_or(false)
            } else {
                Path::new(&j.dest).exists()
            };
            if exists && !overwrite {
                pr.done += j.size;
                let _ = on_event.send(TransferEvent::Skipped { file: j.dest.clone(), reason: "이미 있음".into() });
                continue;
            }
            if upload {
                upload_file(&c.sftp, j, &flag, &mut pr).await?;
            } else {
                download_file(&c.sftp, j, &flag, &mut pr).await?;
            }
            let _ = on_event.send(TransferEvent::FileDone { file: j.dest.clone() });
        }
        Ok(pr.done)
    }
    .await;

    state.sftp.cancels.lock().remove(&transfer_id);
    let secs = start.elapsed().as_secs_f64();
    match result {
        Ok(bytes) => {
            let _ = on_event.send(TransferEvent::Finished { ok: true, cancelled: false, error: None, bytes, seconds: secs });
            Ok(())
        }
        Err(e) => {
            let cancelled = e.code == "CANCELLED";
            let _ = on_event.send(TransferEvent::Finished {
                ok: false,
                cancelled,
                error: Some(e.message.clone()),
                bytes: 0,
                seconds: secs,
            });
            Err(e)
        }
    }
}

fn plan_local(src: &str, dest_dir: &str, jobs: &mut Vec<Job>, ev: &Channel<TransferEvent>) -> CmdResult<()> {
    let root = PathBuf::from(src);
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut stack = vec![(root, rjoin(dest_dir, &name))];
    while let Some((p, dest)) = stack.pop() {
        let md = p.symlink_metadata().map_err(|e| map_err(&p.to_string_lossy(), e))?;
        if md.file_type().is_symlink() {
            match p.metadata() {
                Ok(t) if t.is_file() => jobs.push(Job { src: p.to_string_lossy().into(), dest, size: t.len(), is_dir: false }),
                _ => {
                    let _ = ev.send(TransferEvent::Skipped { file: p.to_string_lossy().into(), reason: "심볼릭 링크 폴더는 따라가지 않음".into() });
                }
            }
        } else if md.is_dir() {
            jobs.push(Job { src: p.to_string_lossy().into(), dest: dest.clone(), size: 0, is_dir: true });
            let mut children: Vec<_> = std::fs::read_dir(&p).map_err(|e| map_err("로컬 목록 읽기", e))?.flatten().collect();
            children.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
            for e in children {
                let n = e.file_name().to_string_lossy().to_string();
                stack.push((e.path(), rjoin(&dest, &n)));
            }
        } else {
            jobs.push(Job { src: p.to_string_lossy().into(), dest, size: md.len(), is_dir: false });
        }
    }
    Ok(())
}

async fn plan_remote(
    sftp: &SftpSession,
    src: &str,
    dest_dir: &str,
    jobs: &mut Vec<Job>,
    ev: &Channel<TransferEvent>,
) -> CmdResult<()> {
    let name = src.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    let local_name = safe_local_name(&name).map_err(|m| CmdError::new("UNSAFE_NAME", m))?;
    let mut stack = vec![(src.to_string(), PathBuf::from(dest_dir).join(local_name))];
    while let Some((p, dest)) = stack.pop() {
        let lmd = sftp.symlink_metadata(p.clone()).await.map_err(|e| map_err(&p, e))?;
        let ft = lmd.file_type();
        if ft.is_symlink() {
            match sftp.metadata(p.clone()).await {
                Ok(t) if t.file_type().is_file() => {
                    jobs.push(Job { src: p, dest: dest.to_string_lossy().into(), size: t.size.unwrap_or(0), is_dir: false })
                }
                _ => {
                    let _ = ev.send(TransferEvent::Skipped { file: p, reason: "심볼릭 링크 폴더는 따라가지 않음".into() });
                }
            }
        } else if ft.is_dir() {
            jobs.push(Job { src: p.clone(), dest: dest.to_string_lossy().into(), size: 0, is_dir: true });
            let mut kids = Vec::new();
            for e in sftp.read_dir(p.clone()).await.map_err(|e| map_err("목록 읽기", e))? {
                let n = e.file_name();
                if n == "." || n == ".." {
                    continue;
                }
                match safe_local_name(&n) {
                    Ok(ln) => kids.push((rjoin(&p, &n), dest.join(ln))),
                    Err(m) => {
                        let _ = ev.send(TransferEvent::Skipped { file: rjoin(&p, &n), reason: m });
                    }
                }
            }
            kids.sort_by(|a, b| b.0.cmp(&a.0));
            stack.extend(kids);
        } else if ft.is_file() {
            jobs.push(Job { src: p, dest: dest.to_string_lossy().into(), size: lmd.size.unwrap_or(0), is_dir: false });
        } else {
            let _ = ev.send(TransferEvent::Skipped { file: p, reason: "일반 파일이 아님".into() });
        }
    }
    Ok(())
}

fn part_name(dest: &str, sep: char) -> String {
    match dest.rfind(sep) {
        Some(i) => format!("{}.{}.tacpart", &dest[..=i], &dest[i + 1..]),
        None => format!(".{dest}.tacpart"),
    }
}

async fn upload_file(sftp: &SftpSession, j: &Job, flag: &AtomicBool, pr: &mut Progress<'_>) -> CmdResult<()> {
    let mut src = tokio::fs::File::open(&j.src).await.map_err(|e| map_err(&j.src, e))?;
    let tmp = part_name(&j.dest, '/');
    let mut dst = sftp
        .open_with_flags(tmp.clone(), OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE)
        .await
        .map_err(|e| map_err(&format!("업로드 {}", j.dest), e))?;
    let mut buf = vec![0u8; CHUNK];
    let mut fb = 0u64;
    let res: CmdResult<()> = async {
        loop {
            if flag.load(Ordering::SeqCst) {
                return Err(CmdError::new("CANCELLED", "취소됨"));
            }
            let n = src.read(&mut buf).await.map_err(|e| map_err(&j.src, e))?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| map_err(&format!("업로드 {}", j.dest), e))?;
            fb += n as u64;
            pr.done += n as u64;
            pr.tick(&j.dest, fb, j.size, false);
        }
        dst.flush().await.map_err(|e| map_err("업로드", e))?;
        dst.shutdown().await.map_err(|e| map_err("업로드", e))?;
        Ok(())
    }
    .await;
    if let Err(e) = res {
        drop(dst);
        let _ = sftp.remove_file(tmp).await; // never leave half files behind
        return Err(e);
    }
    if sftp.try_exists(j.dest.clone()).await.unwrap_or(false) {
        let ok = sftp.posix_rename(tmp.clone(), j.dest.clone()).await.unwrap_or(false);
        if !ok {
            sftp.remove_file(j.dest.clone()).await.map_err(|e| map_err(&format!("덮어쓰기 {}", j.dest), e))?;
            sftp.rename(tmp, j.dest.clone()).await.map_err(|e| map_err("이름 바꾸기", e))?;
        }
    } else {
        sftp.rename(tmp, j.dest.clone()).await.map_err(|e| map_err("이름 바꾸기", e))?;
    }
    pr.tick(&j.dest, fb, j.size, true);
    Ok(())
}

async fn download_file(sftp: &SftpSession, j: &Job, flag: &AtomicBool, pr: &mut Progress<'_>) -> CmdResult<()> {
    let mut src = sftp.open(j.src.clone()).await.map_err(|e| map_err(&format!("다운로드 {}", j.src), e))?;
    let sep = std::path::MAIN_SEPARATOR;
    let tmp = part_name(&j.dest, sep);
    let mut dst = tokio::fs::File::create(&tmp).await.map_err(|e| map_err(&j.dest, e))?;
    let mut buf = vec![0u8; CHUNK];
    let mut fb = 0u64;
    let res: CmdResult<()> = async {
        loop {
            if flag.load(Ordering::SeqCst) {
                return Err(CmdError::new("CANCELLED", "취소됨"));
            }
            let n = src.read(&mut buf).await.map_err(|e| map_err(&format!("다운로드 {}", j.src), e))?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| map_err(&j.dest, e))?;
            fb += n as u64;
            pr.done += n as u64;
            pr.tick(&j.dest, fb, j.size, false);
        }
        dst.flush().await.map_err(|e| map_err(&j.dest, e))?;
        Ok(())
    }
    .await;
    drop(dst);
    let _ = src.shutdown().await;
    if let Err(e) = res {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if Path::new(&j.dest).exists() {
        tokio::fs::remove_file(&j.dest).await.map_err(|e| map_err(&format!("덮어쓰기 {}", j.dest), e))?;
    }
    tokio::fs::rename(&tmp, &j.dest).await.map_err(|e| map_err(&j.dest, e))?;
    pr.tick(&j.dest, fb, j.size, true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert!(safe_local_name("..").is_err());
        assert!(safe_local_name("a/b").is_err());
        assert!(safe_local_name("a\\b").is_err());
        assert_eq!(safe_local_name("CON").unwrap(), "_CON");
        assert_eq!(safe_local_name("nul.txt").unwrap(), "_nul.txt");
        assert_eq!(safe_local_name("a:b?.txt").unwrap(), "a_b_.txt");
        assert_eq!(safe_local_name("trail.").unwrap(), "trail_");
        assert_eq!(safe_local_name("한글 파일.txt").unwrap(), "한글 파일.txt");
        assert_eq!(part_name("/home/u/a.iso", '/'), "/home/u/.a.iso.tacpart");
        assert_eq!(perm_string(0o755, true, false), "drwxr-xr-x");
    }
}
