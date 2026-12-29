//! Where the station app keeps its pairing (the server's address and its token) and its log.
//!   Windows: %ProgramData%\W1GIV Station      Linux: /var/lib/w1giv-station      W1GIV_STATION_HOME overrides both
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pairing {
    pub server: String,
    pub token: String,
    #[serde(default)]
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "pairedAt", default)]
    pub paired_at: String,
}

/// The home folder from an environment lookup and the platform (so a test can try both).
pub fn home_dir_for(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> PathBuf {
    if let Some(h) = env("W1GIV_STATION_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    if windows {
        let base = env("ProgramData").unwrap_or_else(|| "C:\\ProgramData".to_string());
        PathBuf::from(format!("{}\\W1GIV Station", base.trim_end_matches('\\')))
    } else {
        PathBuf::from("/var/lib/w1giv-station")
    }
}

pub fn home_dir() -> PathBuf {
    home_dir_for(&|k| std::env::var(k).ok(), cfg!(windows))
}

pub fn read_pairing(dir: &Path) -> Option<Pairing> {
    let text = std::fs::read_to_string(dir.join("pairing.json")).ok()?;
    let p: Pairing = serde_json::from_str(&text).ok()?;
    if p.server.is_empty() || p.token.is_empty() {
        None
    } else {
        Some(p)
    }
}

pub fn write_pairing(dir: &Path, p: &Pairing) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let f = dir.join("pairing.json");
    let tmp = dir.join("pairing.json.tmp");
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut file = o.open(&tmp)?;
        file.write_all(
            serde_json::to_string_pretty(p)
                .map_err(std::io::Error::other)?
                .as_bytes(),
        )?;
    }
    std::fs::rename(&tmp, &f)?;
    // Windows: the folder's ACL protects it (the installer limits it to the user, SYSTEM and Administrators)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// One running station app per home folder: two would both command the radio. The file is held (and locked) for as long
/// as the value lives. A folder that cannot be locked at all gives `Alone(None)`: the station must not stay off for
/// that.
pub enum RunLock {
    Alone(Option<std::fs::File>),
    Taken,
}

pub fn lock_run(dir: &Path) -> RunLock {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("run.lock"));
    let Ok(file) = file else {
        return RunLock::Alone(None);
    };
    match file.try_lock() {
        Ok(()) => RunLock::Alone(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => RunLock::Taken,
        Err(std::fs::TryLockError::Error(_)) => RunLock::Alone(None),
    }
}
