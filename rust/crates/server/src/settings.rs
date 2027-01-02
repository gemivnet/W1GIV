//! The settings the web app keeps in `<data>/settings.json`, read the way `src/settings.ts` reads them, under the real
//! environment (which wins). Secrets are AES-256-GCM sealed with `<data>/secret.key`. Read only: this server never
//! writes settings (the TypeScript server still owns the Settings page).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Every key the Settings page can set (`SETTINGS` in `src/settings.ts`): nothing else is taken from the file.
pub const SETTING_KEYS: &[&str] = &[
    "W1GIV_LICENSE_CLASS",
    "W1GIV_HOME_LATLON",
    "LOTW_USERNAME",
    "LOTW_PASSWORD",
    "TQSL_KEY_PASSWORD",
    "P12_PASSWORD",
    "QRZ_USERNAME",
    "QRZ_PASSWORD",
    "QRZ_LOGBOOKS",
    "CLUBLOG_TOKEN",
    "HAMQTH_API_KEY",
    "HAMQTH_USERNAME",
    "HAMQTH_PASSWORD",
    "TZ",
    "WRL_API_KEY",
    "SYNC_AT",
    "W1GIV_HOSTS",
    "W1GIV_WSJTX_ALLOW",
    "W1GIV_WSJTX_ADVERTISE",
    "KUMA_PUSH_URL",
    "W1GIV_DXCLUSTER",
    "W1GIV_RBN",
    "W1GIV_POTA",
    "HAMALERT_USERNAME",
    "HAMALERT_PASSWORD",
    "W1GIV_NET_DIRECTORY_CSV",
    "W1GIV_HAMFEST_CSV",
];

/// The settings file is there, or was, and no reading of it has ever worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unknown;

/// What earlier readings of the settings file found.
#[derive(Default)]
struct Kept {
    good: Option<HashMap<String, String>>,
    ever_there: bool,
}

/// The environment as the server sees it: the process environment, then what the app stored.
#[derive(Clone)]
pub struct Settings {
    env: HashMap<String, String>,
    data_dir: PathBuf,
    kept: Arc<Mutex<Kept>>,
}

/// The names only: a value may be a password.
impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<&String> = self.env.keys().collect();
        names.sort();
        f.debug_struct("Settings")
            .field("data_dir", &self.data_dir)
            .field("env_names", &names)
            .finish_non_exhaustive()
    }
}

impl Settings {
    pub fn new(env: HashMap<String, String>, data_dir: PathBuf) -> Self {
        Settings {
            env,
            data_dir,
            kept: Arc::default(),
        }
    }

    /// What the file holds now; when it cannot be read, or was there and is gone, what it last held.
    fn file_values(&self) -> Result<HashMap<String, String>, Unknown> {
        let mut kept = self.kept.lock().unwrap();
        match read_file(&self.data_dir) {
            File::Read(values) => {
                kept.ever_there = true;
                kept.good = Some(values.clone());
                Ok(values)
            }
            File::None if !kept.ever_there => Ok(HashMap::new()),
            File::None => kept.good.clone().ok_or(Unknown),
            File::Unreadable => {
                kept.ever_there = true;
                kept.good.clone().ok_or(Unknown)
            }
        }
    }

    /// As [`Settings::get`], saying when the answer is not known rather than "not set".
    pub fn checked(&self, key: &str) -> Result<Option<String>, Unknown> {
        if let Some(v) = self.real_env(key) {
            return Ok(Some(v.to_string()));
        }
        if !SETTING_KEYS.contains(&key) {
            return Ok(self.env.get(key).cloned());
        }
        Ok(self.file_values()?.remove(key))
    }

    /// For what decides about transmitting: an earlier reading never permits more than the file does now. A file
    /// that is there and cannot be read is unknown, whatever it held before. One that was there and is gone keeps
    /// what it last held: "not set" would permit more.
    pub fn checked_now(&self, key: &str) -> Result<Option<String>, Unknown> {
        if let Some(v) = self.real_env(key) {
            return Ok(Some(v.to_string()));
        }
        let mut kept = self.kept.lock().unwrap();
        match read_file(&self.data_dir) {
            File::Read(values) => {
                kept.ever_there = true;
                let v = values.get(key).cloned();
                kept.good = Some(values);
                Ok(v)
            }
            File::None if !kept.ever_there => Ok(None),
            File::None => kept
                .good
                .as_ref()
                .map(|g| g.get(key).cloned())
                .ok_or(Unknown),
            File::Unreadable => {
                kept.ever_there = true;
                Err(Unknown)
            }
        }
    }

    /// A variable of the real environment, set and not empty (`(env[k] ?? '') !== ''`).
    pub fn real_env(&self, key: &str) -> Option<&str> {
        self.env
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// What `process.env[key]` holds in the TypeScript server: the environment, else the stored value, else an empty
    /// variable as it is.
    pub fn effective(&self, key: &str) -> Option<String> {
        self.get(key).or_else(|| self.var(key).map(String::from))
    }

    /// A setting: the environment wins, then the stored value. Read from disk each time (a few hundred bytes), so a
    /// change made on the page shows at once.
    pub fn get(&self, key: &str) -> Option<String> {
        self.checked(key).unwrap_or_default()
    }

    /// Any variable, for values that are not settings: the process environment as it was at start.
    pub fn var(&self, key: &str) -> Option<&str> {
        self.env.get(key).map(String::as_str)
    }
}

/// One reading of the settings file.
enum File {
    /// There is no file.
    None,
    /// It is there and cannot be read, or does not hold settings.
    Unreadable,
    Read(HashMap<String, String>),
}

/// Every stored setting, secrets opened. A secret that cannot be opened is left out (it reads as unset).
pub fn stored(data_dir: &Path) -> HashMap<String, String> {
    match read_file(data_dir) {
        File::Read(v) => v,
        _ => HashMap::new(),
    }
}

fn read_file(data_dir: &Path) -> File {
    let text = match std::fs::read_to_string(data_dir.join("settings.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return File::None,
        Err(_) => return File::Unreadable,
    };
    let Some(serde_json::Value::Object(doc)) = crate::db::js_value(&text) else {
        return File::Unreadable;
    };
    // a part that is not an object of texts is a file this server cannot go by
    let part = |k: &str| match doc.get(k) {
        None | Some(serde_json::Value::Null) => Some(Vec::new()),
        Some(serde_json::Value::Object(o)) => o
            .iter()
            .map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect(),
        Some(_) => None,
    };
    let (Some(values), Some(secrets)) = (part("values"), part("secrets")) else {
        return File::Unreadable;
    };
    let mut out: HashMap<String, String> = values.into_iter().collect();
    // a key that is there and cannot be read is not "no credentials": the file is unreadable. One that reads and is not
    // the key (lost, replaced, cut short) leaves the secrets unset, as the TypeScript server has it
    let key = match std::fs::read(data_dir.join("secret.key")) {
        Ok(k) => Some(k).filter(|k| k.len() == 32),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) if secrets.is_empty() => None,
        Err(_) => return File::Unreadable,
    };
    for (k, sealed) in secrets {
        if let Some(plain) = key.as_deref().and_then(|key| open(key, &sealed)) {
            out.insert(k, plain);
        }
    }
    File::Read(out)
}

/// A sealed value, when this key opens it.
pub(crate) fn open(key: &[u8], sealed: &str) -> Option<String> {
    let mut parts = sealed.split('.');
    let iv = URL_SAFE_NO_PAD.decode(parts.next()?).ok()?;
    let tag = URL_SAFE_NO_PAD.decode(parts.next()?).ok()?;
    let body = URL_SAFE_NO_PAD.decode(parts.next()?).ok()?;
    if iv.len() != 12 {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let mut ct = body;
    ct.extend_from_slice(&tag);
    String::from_utf8(
        cipher
            .decrypt(&Nonce::try_from(iv.as_slice()).ok()?, ct.as_ref())
            .ok()?,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(key: &[u8], plain: &str) -> String {
        let mut iv = [0u8; 12];
        crate::random::fill(&mut iv);
        let out = Aes256Gcm::new_from_slice(key)
            .unwrap()
            .encrypt(&Nonce::from(iv), plain.as_bytes())
            .unwrap();
        let (body, tag) = out.split_at(out.len() - 16);
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(iv),
            URL_SAFE_NO_PAD.encode(tag),
            URL_SAFE_NO_PAD.encode(body)
        )
    }

    #[test]
    fn an_old_reading_never_permits_more_than_the_file_does_now() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let s = Settings::new(HashMap::new(), dir.path().to_path_buf());
        let now = || s.checked_now("W1GIV_LICENSE_CLASS");
        assert_eq!(now(), Ok(None));
        for last in [r#"{"values":{"W1GIV_LICENSE_CLASS":"extra"}}"#, "{}"] {
            std::fs::write(&file, last).unwrap();
            assert!(now().is_ok());
            for broken in [r#"{"values":{"W1GIV_LIC"#, "", "null", r#"{"values":5}"#] {
                std::fs::write(&file, broken).unwrap();
                assert_eq!(now(), Err(Unknown), "{last} then {broken:?}");
            }
        }
        std::fs::write(&file, r#"{"values":{"W1GIV_LICENSE_CLASS":"technician"}}"#).unwrap();
        assert!(now().is_ok());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            now(),
            Ok(Some("technician".into())),
            "gone is not \"not set\""
        );
    }

    /// Sealed by the TypeScript server's own code (Node's AES-256-GCM): an update of the cipher must still open what
    /// is already on disk.
    #[test]
    fn a_secret_sealed_before_still_opens() {
        let key: Vec<u8> = (0..32).collect();
        let sealed = "dzFnaXYtbm9uY2Ux.xWjAly5-fTvVn0R5b4y1hg.R6719ZZuxmaZ0O4mgt5w_E4";
        assert_eq!(open(&key, sealed).as_deref(), Some("invented-pw é 73"));
        let mut other = key.clone();
        other[0] ^= 1;
        assert_eq!(open(&other, sealed), None);
        let (iv, rest) = sealed.split_once('.').unwrap();
        assert_eq!(open(&key, &format!("AAAA.{rest}")), None);
        assert_eq!(open(&key, &format!("{iv}.AAAA.AAAA")), None);
    }

    #[test]
    fn debug_shows_no_value() {
        let env = HashMap::from([("LOTW_PASSWORD".to_string(), "invented-pw".to_string())]);
        let s = Settings::new(env, PathBuf::from("/nonexistent"));
        let text = format!("{s:?}");
        assert!(
            text.contains("LOTW_PASSWORD") && !text.contains("invented-pw"),
            "{text}"
        );
    }

    #[test]
    fn a_cut_emoji_does_not_lose_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"values":{"W1GIV_LICENSE_CLASS":"technician","KUMA_PUSH_URL":"x\ud83c"},"secrets":{}}"#,
        )
        .unwrap();
        let s = Settings::new(HashMap::new(), dir.path().to_path_buf());
        assert_eq!(s.get("W1GIV_LICENSE_CLASS").as_deref(), Some("technician"));
    }

    #[test]
    fn the_environment_wins_then_stored_values_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let key = [7u8; 32];
        std::fs::write(dir.path().join("secret.key"), key).unwrap();
        let doc = serde_json::json!({ "values": { "TZ": "America/Denver", "W1GIV_HOSTS": "a.example" }, "secrets": { "CLUBLOG_TOKEN": seal(&key, "cl_invented"), "WRL_API_KEY": "bad.bad.bad" } });
        std::fs::write(dir.path().join("settings.json"), doc.to_string()).unwrap();
        let env = HashMap::from([
            ("W1GIV_HOSTS".to_string(), "b.example".to_string()),
            ("OTHER".to_string(), "x".to_string()),
        ]);
        let s = Settings::new(env, dir.path().to_path_buf());
        assert_eq!(s.get("W1GIV_HOSTS").as_deref(), Some("b.example"));
        assert_eq!(s.get("TZ").as_deref(), Some("America/Denver"));
        assert_eq!(s.get("CLUBLOG_TOKEN").as_deref(), Some("cl_invented"));
        assert_eq!(
            s.get("WRL_API_KEY"),
            None,
            "an unreadable secret reads as unset"
        );
        assert_eq!(s.get("OTHER").as_deref(), Some("x"));
        assert_eq!(s.get("NOPE"), None);
    }

    #[test]
    fn a_key_that_cannot_be_read_is_not_no_credentials() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let key = [7u8; 32];
        let file = dir.path().join("secret.key");
        std::fs::write(&file, key).unwrap();
        let doc = serde_json::json!({ "values": {}, "secrets": { "CLUBLOG_TOKEN": seal(&key, "cl_invented") } });
        std::fs::write(dir.path().join("settings.json"), doc.to_string()).unwrap();
        let s = Settings::new(HashMap::new(), dir.path().to_path_buf());
        assert_eq!(s.get("CLUBLOG_TOKEN").as_deref(), Some("cl_invented"));
        let mode = |m| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        // the last good values are kept, and one that never read them does not know
        assert_eq!(s.get("CLUBLOG_TOKEN").as_deref(), Some("cl_invented"));
        let fresh = Settings::new(HashMap::new(), dir.path().to_path_buf());
        assert!(fresh.checked("CLUBLOG_TOKEN").is_err());
        mode(0o600);
    }
}
