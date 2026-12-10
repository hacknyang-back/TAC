//! Import existing sessions from Xshell (.xsh) and OpenSSH config.
//!
//! Encrypted passwords stored by Xshell are deliberately NOT decrypted: the user re-enters them.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportItem {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: String,
    pub key_path: Option<String>,
    pub group: String,
    pub source: String,
    /// Things the user should know about this entry (unsupported directives, password not imported...)
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub items: Vec<ImportItem>,
    pub warnings: Vec<String>,
    pub source: String,
}

// ---------------------------------------------------------------- Xshell

pub fn default_xshell_dirs() -> Vec<PathBuf> {
    let mut out = vec![];
    if let Some(docs) = dirs::document_dir() {
        for v in ["8", "7", "6", "5"] {
            let p = docs.join("NetSarang Computer").join(v).join("Xshell").join("Sessions");
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let u: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(b).into_owned()
}

/// Minimal INI reader: returns (section, key, value) triples.
fn parse_ini(text: &str) -> Vec<(String, String, String)> {
    let mut sec = String::new();
    let mut out = vec![];
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            sec = l[1..l.len() - 1].to_string();
        } else if let Some((k, v)) = l.split_once('=') {
            out.push((sec.clone(), k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

pub fn parse_xsh(text: &str, name: &str, group: &str, source: &str) -> Result<ImportItem, String> {
    let kv = parse_ini(text);
    let get = |s: &str, k: &str| {
        kv.iter().find(|(a, b, _)| a.eq_ignore_ascii_case(s) && b.eq_ignore_ascii_case(k)).map(|x| x.2.clone())
    };
    let protocol = get("CONNECTION", "Protocol").unwrap_or_else(|| "SSH".into());
    if !protocol.eq_ignore_ascii_case("SSH") {
        return Err(format!("{name}: {protocol} 프로토콜은 지원하지 않습니다 (SSH만 지원)"));
    }
    let host = get("CONNECTION", "Host").unwrap_or_default();
    if host.is_empty() {
        return Err(format!("{name}: 호스트 정보가 없습니다"));
    }
    let port = get("CONNECTION", "Port").and_then(|p| p.parse().ok()).unwrap_or(22);
    let username = get("CONNECTION:AUTHENTICATION", "UserName").unwrap_or_default();
    let method = get("CONNECTION:AUTHENTICATION", "Method").unwrap_or_default();
    let user_key = get("CONNECTION:AUTHENTICATION", "UserKey").unwrap_or_default();
    let has_pw = get("CONNECTION:AUTHENTICATION", "Password").map(|p| !p.is_empty()).unwrap_or(false);
    let mut notes = vec![];
    // Xshell Method: 0=Password, 1=Public Key, 2=Keyboard Interactive, 3=GSSAPI ...
    let auth = if method == "1" { "key" } else { "password" };
    let mut key_path = None;
    if auth == "key" {
        if !user_key.is_empty() {
            notes.push(format!("Xshell 키 저장소의 키 \"{user_key}\"는 가져올 수 없습니다. 키 파일(.pem 등)을 지정해 주세요."));
        }
        key_path = None;
    }
    if method == "2" {
        notes.push("Keyboard-interactive는 비밀번호 방식으로 가져왔습니다".into());
    }
    if has_pw {
        notes.push("저장된 비밀번호는 가져오지 않습니다. 첫 접속 때 입력하세요.".into());
    }
    Ok(ImportItem {
        name: name.to_string(),
        host,
        port,
        username,
        auth: auth.into(),
        key_path,
        group: group.to_string(),
        source: source.to_string(),
        notes,
    })
}

pub fn scan_xshell(root: &Path) -> ImportPreview {
    let mut items = vec![];
    let mut warnings = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            warnings.push(format!("폴더를 읽을 수 없습니다: {}", dir.display()));
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if !p.extension().map(|x| x.eq_ignore_ascii_case("xsh")).unwrap_or(false) {
                continue;
            }
            let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let group = p
                .parent()
                .and_then(|par| par.strip_prefix(root).ok())
                .map(|rel| rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/"))
                .unwrap_or_default();
            match std::fs::read(&p) {
                Ok(bytes) => match parse_xsh(&decode_text(&bytes), &name, &group, &p.to_string_lossy()) {
                    Ok(it) => items.push(it),
                    Err(w) => warnings.push(w),
                },
                Err(e) => warnings.push(format!("{}: {e}", p.display())),
            }
        }
    }
    items.sort_by(|a, b| (a.group.clone(), a.name.clone()).cmp(&(b.group.clone(), b.name.clone())));
    ImportPreview { items, warnings, source: root.to_string_lossy().into() }
}

// ---------------------------------------------------------------- OpenSSH

pub fn default_ssh_config() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh").join("config")).filter(|p| p.is_file())
}

const UNSUPPORTED: &[&str] = &[
    "proxyjump",
    "proxycommand",
    "include",
    "match",
    "localforward",
    "remoteforward",
    "dynamicforward",
    "certificatefile",
    "forwardagent",
];

pub fn parse_ssh_config(text: &str, source: &str) -> ImportPreview {
    struct Block {
        patterns: Vec<String>,
        hostname: Option<String>,
        user: Option<String>,
        port: Option<u16>,
        identity: Option<String>,
        notes: Vec<String>,
    }
    let mut blocks: Vec<Block> = vec![];
    let mut warnings = vec![];
    let mut in_match = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.trim().to_lowercase(), v.trim().trim_start_matches('=').trim().trim_matches('"').to_string()),
            None => (line.to_lowercase(), String::new()),
        };
        match k.as_str() {
            "host" => {
                in_match = false;
                blocks.push(Block {
                    patterns: v.split_whitespace().map(String::from).collect(),
                    hostname: None,
                    user: None,
                    port: None,
                    identity: None,
                    notes: vec![],
                });
            }
            "match" => {
                in_match = true;
                warnings.push(format!("Match 블록은 지원하지 않아 무시했습니다: {v}"));
            }
            "include" => warnings.push(format!("Include는 지원하지 않아 무시했습니다: {v}")),
            _ if in_match => {}
            _ => {
                let Some(b) = blocks.last_mut() else {
                    continue; // global options before the first Host: ignored
                };
                match k.as_str() {
                    "hostname" => b.hostname = Some(v),
                    "user" => b.user = Some(v),
                    "port" => b.port = v.parse().ok(),
                    "identityfile" => {
                        if b.identity.is_none() {
                            b.identity = Some(v)
                        }
                    }
                    other if UNSUPPORTED.contains(&other) => b.notes.push(format!("{k} 미지원 (무시됨)")),
                    _ => {}
                }
            }
        }
    }
    let mut items = vec![];
    for b in blocks {
        for pat in &b.patterns {
            if pat.contains('*') || pat.contains('?') || pat.starts_with('!') {
                continue; // wildcard defaults, not a concrete host
            }
            let host = b.hostname.clone().unwrap_or_else(|| pat.clone());
            if host.contains('%') {
                warnings.push(format!("{pat}: HostName의 % 토큰은 지원하지 않아 건너뛰었습니다"));
                continue;
            }
            let mut notes = b.notes.clone();
            let username = b.user.clone().unwrap_or_default();
            if username.is_empty() {
                notes.push("User가 없어 접속 시 입력이 필요합니다".into());
            }
            items.push(ImportItem {
                name: pat.clone(),
                host,
                port: b.port.unwrap_or(22),
                username,
                auth: if b.identity.is_some() { "key".into() } else { "password".into() },
                key_path: b.identity.clone(),
                group: "OpenSSH".into(),
                source: source.into(),
                notes,
            });
        }
    }
    ImportPreview { items, warnings, source: source.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xsh_utf16() {
        let ini = "[CONNECTION]\r\nHost=192.168.56.10\r\nPort=2222\r\nProtocol=SSH\r\n[CONNECTION:AUTHENTICATION]\r\nUserName=moon\r\nMethod=0\r\nPassword=abcdEncrypted==\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for u in ini.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let it = parse_xsh(&decode_text(&bytes), "웹서버", "Lab/VM", "x").unwrap();
        assert_eq!(it.host, "192.168.56.10");
        assert_eq!(it.port, 2222);
        assert_eq!(it.username, "moon");
        assert_eq!(it.auth, "password");
        assert_eq!(it.group, "Lab/VM");
        assert!(it.notes.iter().any(|n| n.contains("비밀번호는 가져오지")));
    }

    #[test]
    fn xsh_non_ssh_rejected() {
        assert!(parse_xsh("[CONNECTION]\nHost=a\nProtocol=TELNET\n", "t", "", "x").is_err());
    }

    #[test]
    fn ssh_config() {
        let cfg = "Host *\n  ServerAliveInterval 30\n\nHost web db\n  HostName 10.0.0.5\n  User ubuntu\n  Port 2200\n  IdentityFile ~/.ssh/id_ed25519\n  ProxyJump bastion\n\nHost bastion\n  HostName bastion.example.com\nInclude conf.d/*\nMatch host foo\n  User x\n";
        let p = parse_ssh_config(cfg, "cfg");
        assert_eq!(p.items.len(), 3);
        let web = &p.items[0];
        assert_eq!((web.name.as_str(), web.host.as_str(), web.port), ("web", "10.0.0.5", 2200));
        assert_eq!(web.auth, "key");
        assert!(web.notes.iter().any(|n| n.contains("proxyjump")));
        assert!(p.warnings.iter().any(|w| w.contains("Include")));
        assert!(p.warnings.iter().any(|w| w.contains("Match")));
        assert_eq!(p.items[2].host, "bastion.example.com");
    }
}
