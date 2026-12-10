//! Local storage (SQLite). No network, no cloud.
//!
//! Secrets are stored only as DPAPI blobs and are never returned to the frontend:
//! `SessionInfo` carries `has_password` / `has_passphrase` flags instead.

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// "password" | "key"
    pub auth: String,
    pub key_path: Option<String>,
    pub group: String,
    pub description: String,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub has_passphrase: bool,
}

/// What the frontend sends when saving a session. Secrets travel one way only (UI -> core).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInput {
    pub id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: String,
    pub key_path: Option<String>,
    pub group: String,
    pub description: String,
    /// None = keep existing, Some("") = clear, Some(x) = store x
    pub password: Option<String>,
    pub passphrase: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHost {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
}

pub struct Store {
    conn: Mutex<Connection>,
    pub data_dir: PathBuf,
}

impl Store {
    pub fn open(data_dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let conn = Connection::open(data_dir.join("tac.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS groups (name TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS sessions (
               id TEXT PRIMARY KEY,
               name TEXT NOT NULL,
               host TEXT NOT NULL,
               port INTEGER NOT NULL DEFAULT 22,
               username TEXT NOT NULL DEFAULT '',
               auth TEXT NOT NULL DEFAULT 'password',
               key_path TEXT,
               grp TEXT NOT NULL DEFAULT '',
               description TEXT NOT NULL DEFAULT '',
               password_blob BLOB,
               passphrase_blob BLOB,
               sort INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS known_hosts (
               host TEXT NOT NULL,
               port INTEGER NOT NULL,
               algorithm TEXT NOT NULL,
               fingerprint TEXT NOT NULL,
               PRIMARY KEY (host, port)
             );
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(Self { conn: Mutex::new(conn), data_dir: data_dir.to_path_buf() })
    }

    pub fn list_sessions(&self) -> anyhow::Result<Vec<SessionInfo>> {
        let c = self.conn.lock();
        let mut st = c.prepare(
            "SELECT id,name,host,port,username,auth,key_path,grp,description,
                    password_blob IS NOT NULL, passphrase_blob IS NOT NULL
             FROM sessions ORDER BY grp COLLATE NOCASE, sort, name COLLATE NOCASE",
        )?;
        let rows = st.query_map([], row_to_info)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_session(&self, id: &str) -> anyhow::Result<Option<SessionInfo>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT id,name,host,port,username,auth,key_path,grp,description,
                    password_blob IS NOT NULL, passphrase_blob IS NOT NULL
             FROM sessions WHERE id=?1",
            [id],
            row_to_info,
        )
        .optional()?)
    }

    pub fn get_secret_blobs(&self, id: &str) -> anyhow::Result<(Option<Vec<u8>>, Option<Vec<u8>>)> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT password_blob, passphrase_blob FROM sessions WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or((None, None)))
    }

    pub fn clear_password(&self, id: &str) -> anyhow::Result<()> {
        self.conn.lock().execute("UPDATE sessions SET password_blob=NULL WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn set_password_blob(&self, id: &str, blob: Option<Vec<u8>>) -> anyhow::Result<()> {
        self.conn.lock().execute("UPDATE sessions SET password_blob=?2 WHERE id=?1", params![id, blob])?;
        Ok(())
    }

    /// Insert or update. `pw_blob`/`pp_blob`: None = keep, Some(None) = clear, Some(Some(b)) = set.
    pub fn save_session(
        &self,
        s: &SessionInput,
        pw_blob: Option<Option<Vec<u8>>>,
        pp_blob: Option<Option<Vec<u8>>>,
    ) -> anyhow::Result<String> {
        let id = s.id.clone().filter(|x| !x.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO sessions (id,name,host,port,username,auth,key_path,grp,description)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(id) DO UPDATE SET name=?2,host=?3,port=?4,username=?5,auth=?6,
               key_path=?7,grp=?8,description=?9",
            params![
                id,
                s.name.trim(),
                s.host.trim(),
                s.port,
                s.username.trim(),
                s.auth,
                s.key_path.as_deref().map(str::trim).filter(|x| !x.is_empty()),
                s.group.trim(),
                s.description
            ],
        )?;
        if let Some(b) = pw_blob {
            c.execute("UPDATE sessions SET password_blob=?2 WHERE id=?1", params![id, b])?;
        }
        if let Some(b) = pp_blob {
            c.execute("UPDATE sessions SET passphrase_blob=?2 WHERE id=?1", params![id, b])?;
        }
        if !s.group.trim().is_empty() {
            c.execute("INSERT OR IGNORE INTO groups(name) VALUES (?1)", [s.group.trim()])?;
        }
        Ok(id)
    }

    pub fn duplicate_session(&self, id: &str) -> anyhow::Result<String> {
        let new_id = uuid::Uuid::new_v4().to_string();
        let c = self.conn.lock();
        // Credentials are copied as DPAPI blobs (same user, same PC) — never decrypted here.
        c.execute(
            "INSERT INTO sessions (id,name,host,port,username,auth,key_path,grp,description,password_blob,passphrase_blob)
             SELECT ?2, name || ' (복사본)', host,port,username,auth,key_path,grp,description,password_blob,passphrase_blob
             FROM sessions WHERE id=?1",
            params![id, new_id],
        )?;
        Ok(new_id)
    }

    pub fn delete_session(&self, id: &str) -> anyhow::Result<()> {
        self.conn.lock().execute("DELETE FROM sessions WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn move_session(&self, id: &str, group: &str) -> anyhow::Result<()> {
        let c = self.conn.lock();
        c.execute("UPDATE sessions SET grp=?2 WHERE id=?1", params![id, group.trim()])?;
        if !group.trim().is_empty() {
            c.execute("INSERT OR IGNORE INTO groups(name) VALUES (?1)", [group.trim()])?;
        }
        Ok(())
    }

    pub fn list_groups(&self) -> anyhow::Result<Vec<String>> {
        let c = self.conn.lock();
        let mut st = c.prepare(
            "SELECT name FROM groups UNION SELECT grp FROM sessions WHERE grp<>'' ORDER BY 1 COLLATE NOCASE",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn create_group(&self, name: &str) -> anyhow::Result<()> {
        if name.trim().is_empty() {
            anyhow::bail!("그룹 이름이 비어 있습니다");
        }
        self.conn.lock().execute("INSERT OR IGNORE INTO groups(name) VALUES (?1)", [name.trim()])?;
        Ok(())
    }

    pub fn rename_group(&self, old: &str, new: &str) -> anyhow::Result<()> {
        let new = new.trim();
        if new.is_empty() {
            anyhow::bail!("그룹 이름이 비어 있습니다");
        }
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        tx.execute("INSERT OR IGNORE INTO groups(name) VALUES (?1)", [new])?;
        tx.execute("UPDATE sessions SET grp=?2 WHERE grp=?1", params![old, new])?;
        tx.execute("DELETE FROM groups WHERE name=?1", [old])?;
        tx.commit()?;
        Ok(())
    }

    /// Deleting a group never deletes sessions; they move to the root.
    pub fn delete_group(&self, name: &str) -> anyhow::Result<()> {
        let c = self.conn.lock();
        c.execute("UPDATE sessions SET grp='' WHERE grp=?1", [name])?;
        c.execute("DELETE FROM groups WHERE name=?1", [name])?;
        Ok(())
    }

    pub fn known_host(&self, host: &str, port: u16) -> anyhow::Result<Option<KnownHost>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT host,port,algorithm,fingerprint FROM known_hosts WHERE host=?1 AND port=?2",
            params![host.to_lowercase(), port],
            |r| Ok(KnownHost { host: r.get(0)?, port: r.get(1)?, algorithm: r.get(2)?, fingerprint: r.get(3)? }),
        )
        .optional()?)
    }

    pub fn trust_host(&self, host: &str, port: u16, alg: &str, fp: &str) -> anyhow::Result<()> {
        self.conn.lock().execute(
            "INSERT INTO known_hosts(host,port,algorithm,fingerprint) VALUES (?1,?2,?3,?4)
             ON CONFLICT(host,port) DO UPDATE SET algorithm=?3, fingerprint=?4",
            params![host.to_lowercase(), port, alg, fp],
        )?;
        Ok(())
    }

    pub fn list_known_hosts(&self) -> anyhow::Result<Vec<KnownHost>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT host,port,algorithm,fingerprint FROM known_hosts ORDER BY host")?;
        let rows = st.query_map([], |r| {
            Ok(KnownHost { host: r.get(0)?, port: r.get(1)?, algorithm: r.get(2)?, fingerprint: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn forget_host(&self, host: &str, port: u16) -> anyhow::Result<()> {
        self.conn.lock().execute(
            "DELETE FROM known_hosts WHERE host=?1 AND port=?2",
            params![host.to_lowercase(), port],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        let c = self.conn.lock();
        Ok(c.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn.lock().execute(
            "INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=?2",
            params![key, value],
        )?;
        Ok(())
    }
}

fn row_to_info(r: &rusqlite::Row) -> rusqlite::Result<SessionInfo> {
    Ok(SessionInfo {
        id: r.get(0)?,
        name: r.get(1)?,
        host: r.get(2)?,
        port: r.get::<_, i64>(3)? as u16,
        username: r.get(4)?,
        auth: r.get(5)?,
        key_path: r.get(6)?,
        group: r.get(7)?,
        description: r.get(8)?,
        has_password: r.get(9)?,
        has_passphrase: r.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_and_groups() {
        let dir = std::env::temp_dir().join(format!("tac-test-{}", uuid::Uuid::new_v4()));
        let s = Store::open(&dir).unwrap();
        let input = SessionInput {
            id: None,
            name: "web01".into(),
            host: "10.0.0.5".into(),
            port: 22,
            username: "ubuntu".into(),
            auth: "password".into(),
            key_path: None,
            group: "Lab".into(),
            description: String::new(),
            password: None,
            passphrase: None,
        };
        let id = s.save_session(&input, Some(Some(vec![1, 2, 3])), None).unwrap();
        let all = s.list_sessions().unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].has_password);
        assert_eq!(s.list_groups().unwrap(), vec!["Lab".to_string()]);
        let dup = s.duplicate_session(&id).unwrap();
        assert!(s.get_session(&dup).unwrap().unwrap().name.contains("복사본"));
        s.rename_group("Lab", "VMware").unwrap();
        assert!(s.list_sessions().unwrap().iter().all(|x| x.group == "VMware"));
        s.delete_group("VMware").unwrap();
        assert!(s.list_sessions().unwrap().iter().all(|x| x.group.is_empty()));
        s.delete_session(&id).unwrap();
        assert_eq!(s.list_sessions().unwrap().len(), 1);
        s.trust_host("Host.Example", 22, "ssh-ed25519", "SHA256:abc").unwrap();
        assert_eq!(s.known_host("host.example", 22).unwrap().unwrap().fingerprint, "SHA256:abc");
        std::fs::remove_dir_all(dir).ok();
    }
}
