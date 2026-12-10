//! End-to-end tests against a REAL sshd. Not mocks.
//!
//! Run:  TAC_E2E=1 cargo test e2e -- --nocapture --test-threads=1
//! Env:  TAC_E2E_HOST (127.0.0.1) TAC_E2E_PORT (2222) TAC_E2E_USER (tacuser) TAC_E2E_PASS
//!       TAC_E2E_KEYS  dir with id_plain / id_enc (passphrase "keypass123") / id_rsa, all authorised
//!       TAC_E2E_BIG_MB  size of the big-file transfer (default 1024)
//! Tests that freeze/kill the server-side sshd process need to run on the same machine as sshd, as root.

use crate::sftp::{self, TransferEvent, TransferItem};
use crate::ssh::{self, ConnectRequest, PaneEvent};
use crate::store::Store;
use crate::AppState;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};

fn enabled() -> bool {
    std::env::var("TAC_E2E").is_ok()
}
fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.to_string())
}
fn host() -> String {
    env("TAC_E2E_HOST", "127.0.0.1")
}
fn port() -> u16 {
    env("TAC_E2E_PORT", "2222").parse().unwrap()
}
fn user() -> String {
    env("TAC_E2E_USER", "tacuser")
}
fn pass() -> String {
    env("TAC_E2E_PASS", "Tac!test123")
}
fn keys() -> String {
    env("TAC_E2E_KEYS", "/tmp/tackeys")
}

fn state() -> Arc<AppState> {
    let dir = std::env::temp_dir().join(format!("tac-e2e-{}", uuid::Uuid::new_v4()));
    Arc::new(AppState {
        store: Arc::new(Store::open(&dir).unwrap()),
        prompts: Arc::new(ssh::HostKeyPrompts::default()),
        creds: ssh::CredCache::default(),
        panes: Arc::new(ssh::Panes::default()),
        sftp: sftp::SftpConns::default(),
        portable: false,
    })
}

fn req_pw(pw: Option<&str>) -> ConnectRequest {
    ConnectRequest {
        session_id: None,
        host: host(),
        port: Some(port()),
        username: user(),
        auth: Some("password".into()),
        key_path: None,
        password: pw.map(String::from),
        passphrase: None,
        save_password: false,
    }
}
fn req_key(name: &str, passphrase: Option<&str>) -> ConnectRequest {
    ConnectRequest {
        auth: Some("key".into()),
        key_path: Some(format!("{}/{name}", keys())),
        passphrase: passphrase.map(String::from),
        password: None,
        ..req_pw(None)
    }
}

#[derive(Clone, Default)]
struct Sink {
    out: Arc<Mutex<Vec<u8>>>,
    events: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl Sink {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out.lock()).to_string()
    }
    fn data_channel(&self) -> Channel<InvokeResponseBody> {
        let out = self.out.clone();
        Channel::new(move |b| {
            if let InvokeResponseBody::Raw(v) = b {
                out.lock().extend_from_slice(&v);
            }
            Ok(())
        })
    }
    /// `accept_hostkey`: how the "user" answers host key prompts.
    fn event_channel<T>(&self, st: &Arc<AppState>, accept_hostkey: bool) -> Channel<T> {
        let events = self.events.clone();
        let prompts = st.prompts.clone();
        Channel::new(move |b| {
            if let InvokeResponseBody::Json(s) = b {
                let v: serde_json::Value = serde_json::from_str(&s).unwrap();
                if v["type"] == "hostKey" {
                    let id = v["requestId"].as_str().unwrap().to_string();
                    let p = prompts.clone();
                    // answer from another task, like the UI would
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        p.answer(&id, accept_hostkey);
                    });
                }
                events.lock().push(v);
            }
            Ok(())
        })
    }
    async fn wait_for(&self, needle: &str, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if self.text().contains(needle) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }
    async fn wait_event(&self, ty: &str, secs: u64) -> Option<serde_json::Value> {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.events.lock().iter().find(|e| e["type"] == ty) {
                return Some(e.clone());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        None
    }
}

async fn open(st: &Arc<AppState>, id: &str, req: ConnectRequest, cols: u32, rows: u32) -> (Result<ssh::OpenResult, ssh::CmdError>, Sink) {
    let sink = Sink::default();
    let r = ssh::open_pane(st, id.into(), req, cols, rows, sink.data_channel(), sink.event_channel::<PaneEvent>(st, true)).await;
    (r, sink)
}

async fn send(st: &Arc<AppState>, id: &str, s: &str) {
    ssh::write_pane(st, id, s.as_bytes()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_01_password_pty_utf8_resize_exit() {
    if !enabled() {
        return;
    }
    let st = state();
    let t0 = Instant::now();
    let (r, sink) = open(&st, "p1", req_pw(Some(&pass())), 100, 30).await;
    r.expect("password auth");
    println!("[measure] connect+auth+shell: {} ms", t0.elapsed().as_millis());
    // first contact -> host key prompt must have been raised and stored
    assert_eq!(sink.events.lock()[0]["type"], "hostKey");
    assert_eq!(sink.events.lock()[0]["status"], "new");
    assert!(st.store.known_host(&host(), port()).unwrap().is_some());

    send(&st, "p1", "echo TAC_$((1+1))_한글테스트; stty size; echo $TERM\r").await;
    assert!(sink.wait_for("TAC_2_한글테스트", 5).await, "utf-8 echo: {}", sink.text());
    assert!(sink.wait_for("30 100", 5).await, "pty size");
    assert!(sink.wait_for("xterm-256color", 5).await, "TERM");

    ssh::resize_pane(&st, "p1", 132, 43).await.unwrap();
    send(&st, "p1", "stty size\r").await;
    assert!(sink.wait_for("43 132", 5).await, "resize propagated");

    // Ctrl+C interrupts a running foreground job
    send(&st, "p1", "sleep 300\r").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    send(&st, "p1", "\x03").await;
    send(&st, "p1", "echo AFTER_INT_$?\r").await;
    assert!(sink.wait_for("AFTER_INT_130", 5).await, "Ctrl+C: {}", sink.text());

    // typing latency: single key echo round trip
    let mut lat = vec![];
    for i in 0..20 {
        let mark = format!("k{i}q");
        let before = sink.out.lock().len();
        let t = Instant::now();
        send(&st, "p1", &mark).await;
        loop {
            if String::from_utf8_lossy(&sink.out.lock()[before..]).contains(&mark) {
                break;
            }
            if t.elapsed() > Duration::from_secs(2) {
                panic!("no echo");
            }
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        lat.push(t.elapsed().as_micros() as f64 / 1000.0);
    }
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("[measure] key echo round trip (loopback, core only): median {:.2} ms, max {:.2} ms", lat[10], lat[19]);
    send(&st, "p1", "\x15").await; // Ctrl+U clear line

    send(&st, "p1", "exit 7\r").await;
    let closed = sink.wait_event("closed", 5).await.expect("closed event");
    assert_eq!(closed["exitStatus"], 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_02_auth_failures() {
    if !enabled() {
        return;
    }
    let st = state();
    let (r, _) = open(&st, "a", req_pw(None), 80, 24).await;
    assert_eq!(r.err().unwrap().code, "NEED_PASSWORD");
    let (r, _) = open(&st, "b", req_pw(Some("wrong-password")), 80, 24).await;
    assert_eq!(r.err().unwrap().code, "AUTH_FAILED");
    // a failed password must not be cached for the next attempt
    let (r, _) = open(&st, "c", req_pw(None), 80, 24).await;
    assert_eq!(r.err().unwrap().code, "NEED_PASSWORD");
    // unreachable port
    let mut bad = req_pw(Some("x"));
    bad.port = Some(1);
    let (r, _) = open(&st, "d", bad, 80, 24).await;
    assert_eq!(r.err().unwrap().code, "CONNECT_FAILED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_03_key_auth() {
    if !enabled() {
        return;
    }
    let st = state();
    for k in ["id_plain", "id_rsa"] {
        let (r, sink) = open(&st, k, req_key(k, None), 80, 24).await;
        r.unwrap_or_else(|e| panic!("{k}: {e}"));
        send(&st, k, "echo KEY_$((1+1))_OK\r").await;
        assert!(sink.wait_for("KEY_2_OK", 5).await);
        ssh::close_pane(&st, k).await;
    }
    let (r, _) = open(&st, "enc0", req_key("id_enc", None), 80, 24).await;
    assert_eq!(r.err().unwrap().code, "NEED_PASSPHRASE");
    let (r, _) = open(&st, "enc1", req_key("id_enc", Some("nope")), 80, 24).await;
    assert_eq!(r.err().unwrap().code, "NEED_PASSPHRASE");
    let (r, sink) = open(&st, "enc2", req_key("id_enc", Some("keypass123")), 80, 24).await;
    r.expect("encrypted key with passphrase");
    send(&st, "enc2", "echo ENC_$((1+1))_OK\r").await;
    assert!(sink.wait_for("ENC_2_OK", 5).await);
    // a key the server does not know
    let tmp = std::env::temp_dir().join(format!("tac-unknown-{}", uuid::Uuid::new_v4()));
    let ok = std::process::Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(&tmp).status().unwrap().success();
    assert!(ok);
    let mut rq = req_key("x", None);
    rq.key_path = Some(tmp.to_string_lossy().into());
    let (r, _) = open(&st, "unk", rq, 80, 24).await;
    assert_eq!(r.err().unwrap().code, "AUTH_FAILED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_04_host_key_new_reject_and_changed_blocked() {
    if !enabled() {
        return;
    }
    let st = state();
    // user says "no" on first contact
    let sink = Sink::default();
    let r = ssh::open_pane(&st, "h1".into(), req_pw(Some(&pass())), 80, 24, sink.data_channel(), sink.event_channel::<PaneEvent>(&st, false)).await;
    assert_eq!(r.err().unwrap().code, "HOSTKEY_REJECTED");
    assert!(st.store.known_host(&host(), port()).unwrap().is_none(), "rejected key must not be stored");

    // accept, then pretend the stored key belongs to a different server
    let (r, _) = open(&st, "h2", req_pw(Some(&pass())), 80, 24).await;
    r.unwrap();
    ssh::close_pane(&st, "h2").await;
    let real = st.store.known_host(&host(), port()).unwrap().unwrap();
    st.store.trust_host(&host(), port(), &real.algorithm, "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap();

    let sink = Sink::default();
    let r = ssh::open_pane(&st, "h3".into(), req_pw(Some(&pass())), 80, 24, sink.data_channel(), sink.event_channel::<PaneEvent>(&st, false)).await;
    assert_eq!(r.err().unwrap().code, "HOSTKEY_REJECTED");
    let ev = sink.events.lock()[0].clone();
    assert_eq!(ev["status"], "changed");
    assert_eq!(ev["fingerprint"], real.fingerprint);
    // still the fake one: nothing was silently replaced
    assert_ne!(st.store.known_host(&host(), port()).unwrap().unwrap().fingerprint, real.fingerprint);

    // known + matching key: no prompt at all
    st.store.trust_host(&host(), port(), &real.algorithm, &real.fingerprint).unwrap();
    let sink = Sink::default();
    let r = ssh::open_pane(&st, "h4".into(), req_pw(Some(&pass())), 80, 24, sink.data_channel(), sink.event_channel::<PaneEvent>(&st, false)).await;
    r.unwrap();
    assert!(sink.events.lock().iter().all(|e| e["type"] != "hostKey"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_05_twelve_sessions_one_frozen_one_killed() {
    if !enabled() {
        return;
    }
    let st = state();
    let mut sinks = vec![];
    let t0 = Instant::now();
    for i in 0..12 {
        let id = format!("s{i}");
        let (r, sink) = open(&st, &id, req_pw(Some(&pass())), 80, 24).await;
        r.unwrap_or_else(|e| panic!("session {i}: {e}"));
        sinks.push((id, sink));
    }
    println!("[measure] 12 sequential connects: {} ms", t0.elapsed().as_millis());
    for (id, _) in &sinks {
        send(&st, id, &format!("echo HELLO_{id}_${{PPID}}_END\r")).await;
    }
    // duplicate-tab semantics: same credentials from the in-memory cache, brand new connection
    let (r, dup) = open(&st, "dup", req_pw(None), 80, 24).await;
    r.expect("duplicate without retyping password");
    send(&st, "dup", "echo DUP_$((20+3))_END\r").await;
    assert!(dup.wait_for("DUP_23_END", 5).await);

    // $PPID of the remote bash is the per-connection sshd process
    let pid_of = |sink: &Sink, id: &str| -> String {
        let t = sink.text();
        let key = format!("HELLO_{id}_");
        let i = t.rfind(&key).unwrap() + key.len();
        t[i..].chars().take_while(|c| c.is_ascii_digit()).collect()
    };
    let end = Instant::now() + Duration::from_secs(5);
    while (pid_of(&sinks[0].1, "s0").is_empty() || pid_of(&sinks[1].1, "s1").is_empty()) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let frozen = pid_of(&sinks[0].1, "s0");
    let killed = pid_of(&sinks[1].1, "s1");
    assert!(!frozen.is_empty() && !killed.is_empty());
    assert_ne!(frozen, killed, "each pane has its own sshd process = its own connection");
    let sig = |s: &str, pid: &str| std::process::Command::new("kill").args([s, pid]).status().unwrap().success();
    if !sig("-STOP", &frozen) {
        println!("[skip] cannot signal sshd (not root / remote server): freeze+kill part NOT TESTED");
        return;
    }

    // frozen server: writes to it must not block; every other pane stays responsive
    let t = Instant::now();
    send(&st, "s0", "echo SHOULD_NOT_APPEAR\r").await;
    assert!(t.elapsed() < Duration::from_millis(500), "write to frozen pane blocked");
    for (id, sink) in sinks.iter().skip(2) {
        let t = Instant::now();
        send(&st, id, "echo ALIVE_$((40+2))\r").await;
        assert!(sink.wait_for("ALIVE_42", 3).await, "{id} affected by frozen pane");
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    // killed connection is detected right away
    assert!(sig("-KILL", &killed));
    let c = sinks[1].1.wait_event("closed", 5).await.expect("kill detected");
    println!("[info] killed pane closed: {}", c["reason"]);

    // frozen (no TCP close) is detected by keepalive: 15 s x 3
    let t = Instant::now();
    let c = sinks[0].1.wait_event("closed", 90).await;
    sig("-KILL", &frozen);
    let c = c.expect("frozen connection must be detected by keepalive");
    println!("[measure] frozen server detected after {} s ({})", t.elapsed().as_secs(), c["reason"]);
    // and the rest are still fine afterwards
    send(&st, "s5", "echo STILL_$((1+1))\r").await;
    assert!(sinks[5].1.wait_for("STILL_2", 3).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_06_bulk_output() {
    if !enabled() {
        return;
    }
    let st = state();
    let (r, sink) = open(&st, "bulk", req_pw(Some(&pass())), 200, 50).await;
    r.unwrap();
    let t = Instant::now();
    send(&st, "bulk", "head -c 30000000 /dev/zero | base64 -w 180; echo BULK_DONE_$((7*6))\r").await;
    assert!(sink.wait_for("BULK_DONE_42", 120).await, "bulk output stalled");
    let n = sink.out.lock().len();
    println!("[measure] bulk terminal output: {:.1} MB in {:.2} s = {:.1} MB/s (core only, no rendering)", n as f64 / 1e6, t.elapsed().as_secs_f64(), n as f64 / 1e6 / t.elapsed().as_secs_f64());
    assert!(n > 40_000_000);
}

fn sha256(path: &str) -> String {
    let o = std::process::Command::new("sha256sum").arg(path).output().unwrap();
    String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("").to_string()
}

async fn xfer(st: &Arc<AppState>, id: &str, tid: &str, dir: &str, src: &str, dest: &str, overwrite: bool) -> (Result<(), ssh::CmdError>, Vec<serde_json::Value>) {
    let sink = Sink::default();
    let r = sftp::transfer(st, id.into(), tid.into(), dir.into(), vec![TransferItem { src: src.into(), dest_dir: dest.into() }], overwrite, sink.event_channel::<TransferEvent>(st, true)).await;
    let ev = sink.events.lock().clone();
    (r, ev)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_07_sftp_full() {
    if !enabled() {
        return;
    }
    let st = state();
    let sink = Sink::default();
    // terminal first (also trusts the host key and caches the password, like the real flow)
    let (r, term) = open(&st, "t", req_pw(Some(&pass())), 80, 24).await;
    r.unwrap();
    send(&st, "t", "rm -rf ~/tac_e2e; mkdir -p ~/tac_e2e/한글폴더; cd ~/tac_e2e; echo READY_$((1+1))\r").await;
    assert!(term.wait_for("READY_2", 5).await);

    let o = sftp::open(&st, "f".into(), req_pw(None), Some("~/tac_e2e".into()), sink.event_channel::<PaneEvent>(&st, true)).await.expect("sftp open with cached credentials");
    let base = format!("{}/tac_e2e", o.home);
    assert_eq!(o.start, base, "starts in the terminal's cwd");
    let o2 = sftp::open(&st, "f2".into(), req_pw(None), Some("/definitely/not/here".into()), sink.event_channel::<PaneEvent>(&st, true)).await.unwrap();
    assert_eq!(o2.start, o2.home, "unknown cwd falls back to home");
    sftp::close(&st, "f2").await;

    let local = std::env::temp_dir().join(format!("tac-e2e-local-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&local).unwrap();
    let l = |n: &str| local.join(n).to_string_lossy().to_string();

    // --- big file both ways with SHA-256
    let mb: u64 = env("TAC_E2E_BIG_MB", "1024").parse().unwrap();
    let big = l("big.bin");
    assert!(std::process::Command::new("sh").arg("-c").arg(format!("head -c {} /dev/urandom > '{}'", mb * 1024 * 1024, big)).status().unwrap().success());
    let sum = sha256(&big);

    // typing in the terminal while the upload runs
    let st2 = st.clone();
    let term2 = term.clone();
    let typing = tokio::spawn(async move {
        let mut worst = 0u128;
        for i in 0..15 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let mark = format!("DURING_{i}_X");
            let t = Instant::now();
            ssh::write_pane(&st2, "t", format!("echo {mark}\r").as_bytes()).await.unwrap();
            // the echoed command line contains the mark once; the output line a second time
            let end = Instant::now() + Duration::from_secs(5);
            while term2.text().matches(&mark).count() < 2 {
                assert!(Instant::now() < end, "terminal starved during transfer");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            worst = worst.max(t.elapsed().as_millis());
        }
        worst
    });
    let t = Instant::now();
    let (r, ev) = xfer(&st, "f", "up1", "upload", &big, &base, false).await;
    r.expect("upload");
    let up = t.elapsed().as_secs_f64();
    println!("[measure] SFTP upload {mb} MB: {up:.2} s = {:.1} MB/s (loopback)", mb as f64 / up);
    println!("[measure] worst terminal command round trip during upload: {} ms", typing.await.unwrap());
    assert!(ev.iter().any(|e| e["type"] == "progress"));
    assert!(ev.iter().any(|e| e["type"] == "finished" && e["ok"] == true));
    let remote_big = format!("{base}/big.bin");
    send(&st, "t", "sha256sum ~/tac_e2e/big.bin | cut -c1-64 | sed 's/^/RSUM=/'\r").await;
    assert!(term.wait_for(&format!("RSUM={sum}"), 60).await, "remote checksum mismatch after upload");

    let dl = l("dl");
    std::fs::create_dir_all(&dl).unwrap();
    let t = Instant::now();
    let (r, _) = xfer(&st, "f", "down1", "download", &remote_big, &dl, false).await;
    r.expect("download");
    let down = t.elapsed().as_secs_f64();
    println!("[measure] SFTP download {mb} MB: {down:.2} s = {:.1} MB/s (loopback)", mb as f64 / down);
    assert_eq!(sha256(&format!("{dl}/big.bin")), sum, "local checksum mismatch after download");

    // --- conflict: skip vs overwrite
    std::fs::write(l("small.txt"), "version-1").unwrap();
    xfer(&st, "f", "c1", "upload", &l("small.txt"), &base, false).await.0.unwrap();
    std::fs::write(l("small.txt"), "version-2-longer").unwrap();
    let (r, ev) = xfer(&st, "f", "c2", "upload", &l("small.txt"), &base, false).await;
    r.unwrap();
    assert!(ev.iter().any(|e| e["type"] == "skipped"), "existing file must be skipped when overwrite=false");
    let size = |name: &str, list: &[sftp::Entry]| list.iter().find(|e| e.name == name).map(|e| e.size);
    assert_eq!(size("small.txt", &sftp::list(&st, "f", &base).await.unwrap()), Some(9));
    xfer(&st, "f", "c3", "upload", &l("small.txt"), &base, true).await.0.unwrap();
    assert_eq!(size("small.txt", &sftp::list(&st, "f", &base).await.unwrap()), Some(16));

    // --- cancel: no partial file left on either side
    let st3 = st.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        sftp::cancel(&st3, "cx");
    });
    std::fs::rename(&big, l("cancel-me.bin")).unwrap();
    let (r, ev) = xfer(&st, "f", "cx", "upload", &l("cancel-me.bin"), &base, false).await;
    canceller.await.unwrap();
    assert_eq!(r.err().unwrap().code, "CANCELLED");
    assert!(ev.iter().any(|e| e["type"] == "finished" && e["cancelled"] == true));
    let names: Vec<String> = sftp::list(&st, "f", &base).await.unwrap().into_iter().map(|e| e.name).collect();
    assert!(!names.iter().any(|n| n.contains("cancel-me")), "partial upload left behind: {names:?}");
    // retry after cancel works
    xfer(&st, "f", "cx2", "upload", &l("cancel-me.bin"), &base, false).await.0.expect("retry after cancel");

    // --- permission error is reported as such
    let (r, _) = xfer(&st, "f", "perm", "upload", &l("small.txt"), "/root", false).await;
    let e = r.err().unwrap();
    println!("[info] permission error surfaced as: {} / {}", e.code, e.message);
    assert_eq!(e.code, "PERMISSION_DENIED");

    // --- directory tree with Korean names + a symlinked directory (must not be followed)
    let tree = local.join("트리");
    std::fs::create_dir_all(tree.join("하위/깊은")).unwrap();
    std::fs::write(tree.join("가나다.txt"), "한글 내용").unwrap();
    std::fs::write(tree.join("하위/깊은/leaf.txt"), "leaf").unwrap();
    std::fs::write(tree.join(".hidden"), "h").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", tree.join("etc-link")).unwrap();
    let (r, ev) = xfer(&st, "f", "tree", "upload", &tree.to_string_lossy(), &base, false).await;
    r.expect("recursive upload");
    assert!(ev.iter().any(|e| e["type"] == "skipped" && e["reason"].as_str().unwrap().contains("심볼릭")), "symlink dir skipped");
    let listed = sftp::list(&st, "f", &format!("{base}/트리")).await.unwrap();
    let mut names: Vec<_> = listed.iter().map(|e| e.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec![".hidden", "가나다.txt", "하위"]);
    assert!(listed.iter().find(|e| e.name == ".hidden").unwrap().hidden);

    let back = l("back");
    std::fs::create_dir_all(&back).unwrap();
    xfer(&st, "f", "treeback", "download", &format!("{base}/트리"), &back, false).await.0.expect("recursive download");
    assert_eq!(std::fs::read_to_string(format!("{back}/트리/하위/깊은/leaf.txt")).unwrap(), "leaf");
    assert_eq!(std::fs::read_to_string(format!("{back}/트리/가나다.txt")).unwrap(), "한글 내용");

    // --- mkdir / rename / delete
    sftp::mkdir(&st, "f", &format!("{base}/새 폴더")).await.unwrap();
    sftp::rename(&st, "f", &format!("{base}/새 폴더"), &format!("{base}/renamed")).await.unwrap();
    assert_eq!(sftp::rename(&st, "f", &format!("{base}/small.txt"), &format!("{base}/renamed")).await.err().unwrap().code, "EXISTS");
    sftp::remove(&st, "f", vec![format!("{base}/트리"), format!("{base}/renamed"), format!("{base}/small.txt")]).await.unwrap();
    let names: Vec<String> = sftp::list(&st, "f", &base).await.unwrap().into_iter().map(|e| e.name).collect();
    assert!(!names.contains(&"트리".to_string()) && !names.contains(&"renamed".to_string()), "{names:?}");

    send(&st, "t", "rm -rf ~/tac_e2e; echo CLEANED_$((1+1))\r").await;
    assert!(term.wait_for("CLEANED_2", 10).await);
    std::fs::remove_dir_all(&local).ok();
}
