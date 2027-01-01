//! Writing `settings.json` and `secret.key` as `SettingsStore` of `src/settings.ts` does, for the server that runs
//! alone: the same checks and words, the same file byte for byte, the same sealing, so that either server reads what
//! the other left. A value is never logged.

use crate::routes::setup::DEFS;
use crate::settings::{self, SETTING_KEYS};
use crate::state::AppState;
use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use regex::Regex;
use serde_json::{Map, Value};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use w1giv_core::jsutil;
use w1giv_core::privileges::parse_license_class;

/// One change at a time: each is a read, a change and a rename.
static ONE: Mutex<()> = Mutex::new(());

#[derive(Debug, PartialEq, Eq)]
pub enum SetError {
    /// The page's mistake: 422 with these words.
    Refused(String),
    /// Something here: nothing was written.
    Failed(String),
    /// What is sealed in settings.json cannot be opened and would be left behind or written over: nothing was
    /// written. 422, and the page can ask for a new key.
    Lost(String),
}

impl SetError {
    pub fn words(&self) -> &str {
        match self {
            SetError::Refused(w) | SetError::Failed(w) | SetError::Lost(w) => w,
        }
    }
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a fixed pattern")
}

/// `\s` of JavaScript.
const SPACE: &str = r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";

fn is_url(v: &str) -> bool {
    url::Url::parse(v).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

fn lat_lon(v: &str) -> bool {
    static SHAPE: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"^-?[0-9]{{1,2}}(\.[0-9]+)?{SPACE}*[, ]{SPACE}*-?[0-9]{{1,3}}(\.[0-9]+)?$"
        ))
    });
    let mut parts = v.split([',', ' ']).filter(|x| !x.is_empty());
    let first = parts.next().map_or(f64::NAN, jsutil::number);
    let last = parts.next_back().map_or(first, jsutil::number);
    SHAPE.is_match(jsutil::trim(v)) && first.abs() <= 90.0 && last.abs() <= 180.0
}

/// The `check` of a setting: why the value is refused.
fn why(key: &str, v: &str) -> Option<String> {
    static HHMM: LazyLock<Regex> = LazyLock::new(|| re(r"^([01][0-9]|2[0-3]):[0-5][0-9]$"));
    static HOST_PORT: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9_.-]+:[0-9]{1,5}$"));
    static HOST: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9_.-]+$"));
    static NET: LazyLock<Regex> = LazyLock::new(|| re(r"^!?[0-9.]+(/[0-9]{1,2})?$"));
    static BOOK: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"^[A-Za-z0-9_-]+=[^{}]+$",
            &SPACE[1..SPACE.len() - 1]
        ))
    });
    let no = |ok: bool, words: &str| (!ok).then(|| words.to_string());
    let every = |re: &Regex| v.split(',').all(|x| re.is_match(jsutil::trim(x)));
    match key {
        "W1GIV_LICENSE_CLASS" => no(
            parse_license_class(Some(v)).is_some(),
            "one of the listed classes",
        ),
        "W1GIV_HOME_LATLON" => no(
            lat_lon(v),
            "latitude, longitude in degrees, like 39.70, -105.00",
        ),
        "SYNC_AT" => no(HHMM.is_match(v), "a time as HH:MM, 24-hour"),
        "TZ" => {
            let ascii = v.bytes().all(|b| (0x20..=0x7e).contains(&b));
            (!(ascii && w1giv_core::stations::tz_supported(v))).then(|| {
                format!(
                    "the time zone {} is not one W1GIV can use: set an IANA zone name such as America/Denver",
                    Value::String(v.into())
                )
            })
        }
        "W1GIV_RBN" | "W1GIV_POTA" => no(v == "0" || v == "1", "1 (on) or 0 (off)"),
        "W1GIV_DXCLUSTER" => no(
            v == "off" || every(&HOST_PORT),
            "host:port, comma-separated for several, or off",
        ),
        "W1GIV_HOSTS" | "W1GIV_WSJTX_ADVERTISE" => {
            no(every(&HOST), "host names separated by commas")
        }
        "W1GIV_WSJTX_ALLOW" => no(
            every(&NET),
            "addresses or ranges such as 192.0.2.0/24, separated by commas; ! in front refuses one",
        ),
        "QRZ_LOGBOOKS" => no(every(&BOOK), "station=KEY pairs separated by commas"),
        "KUMA_PUSH_URL" => no(is_url(v), "an http or https address"),
        "W1GIV_NET_DIRECTORY_CSV" | "W1GIV_HAMFEST_CSV" => {
            no(v.starts_with('/') || is_url(v), "an http or https address")
        }
        _ => no(!v.contains(['\r', '\n']), "one line"),
    }
}

fn failed(what: &str) -> impl Fn(std::io::Error) -> SetError + '_ {
    move |e| SetError::Failed(format!("{what}: {e}"))
}

/// `values` and `secrets`, in the file's order.
type Parts = (Map<String, Value>, Map<String, Value>);

fn read(data: &Path) -> Result<Parts, SetError> {
    let bad = || SetError::Failed("settings.json cannot be read; nothing was changed".into());
    let text = match std::fs::read_to_string(data.join("settings.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(_) => return Err(bad()),
    };
    let Some(Value::Object(mut doc)) = crate::db::js_value(&text) else {
        return Err(bad());
    };
    let mut part = |k: &str| match doc.remove(k) {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(m)) if m.values().all(Value::is_string) => Ok(m),
        Some(_) => Err(bad()),
    };
    Ok((part("values")?, part("secrets")?))
}

/// The key of `secret.key`, made when there is none and nothing is sealed yet. With `sealed` values in the settings a
/// key that is gone is not replaced unless a person said so (`new_key`): they would never open again, without a word.
fn key(data: &Path, sealed: bool, new_key: bool) -> Result<Vec<u8>, SetError> {
    let file = data.join("secret.key");
    let unusable = match std::fs::read(&file) {
        Ok(k) if k.len() == 32 => return Ok(k),
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(failed("secret.key cannot be read")(e)),
    };
    if sealed && !new_key {
        return Err(SetError::Lost(format!(
            "secret.key is {}, and settings.json holds passwords and keys that only it can open. Put secret.key back into the data folder from a backup, or confirm on the Settings page that a new key is to be made; each saved password and key then has to be typed again.",
            if unusable { "not a key" } else { "missing" }
        )));
    }
    if unusable {
        let aside = data.join(format!("secret.key.unusable-{}", crate::lotw::now_ms()));
        std::fs::rename(&file, aside).map_err(failed("secret.key cannot be moved aside"))?;
    }
    make_key(data, |f, k| f.write_all(k))
}

/// A new `secret.key`: written whole and synced under another name, then put in place without overwriting, so that a
/// full disk or a stop leaves no short key behind.
fn make_key(
    data: &Path,
    write: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
) -> Result<Vec<u8>, SetError> {
    let cannot = failed("secret.key cannot be written");
    std::fs::create_dir_all(data).map_err(failed("the data folder cannot be made"))?;
    let mut k = vec![0u8; 32];
    OsRng.fill_bytes(&mut k);
    let tmp = data.join(format!("secret.key.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let file = data.join("secret.key");
    let done = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            write(&mut f, &k)?;
            f.sync_all()
        })
        .and_then(|()| match std::fs::hard_link(&tmp, &file) {
            // a file system without hard links
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists && !file.exists() => {
                std::fs::rename(&tmp, &file)
            }
            other => other,
        });
    let _ = std::fs::remove_file(&tmp);
    match done {
        Ok(()) => {
            let _ = std::fs::File::open(data).and_then(|d| d.sync_all());
            Ok(k)
        }
        // made by someone else in between: that one
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => std::fs::read(&file)
            .ok()
            .filter(|k| k.len() == 32)
            .ok_or_else(|| cannot(e)),
        Err(e) => Err(cannot(e)),
    }
}

fn seal(key: &[u8], plain: &str) -> Result<String, SetError> {
    let no = || SetError::Failed("the value could not be sealed".into());
    let mut iv = [0u8; 12];
    OsRng.fill_bytes(&mut iv);
    let out = Aes256Gcm::new_from_slice(key)
        .map_err(|_| no())?
        .encrypt(Nonce::from_slice(&iv), plain.as_bytes())
        .map_err(|_| no())?;
    let (body, tag) = out.split_at(out.len() - 16);
    Ok([&iv[..], tag, body]
        .map(|p| URL_SAFE_NO_PAD.encode(p))
        .join("."))
}

fn label(key: &str) -> Option<&'static str> {
    DEFS.iter().find(|d| d.key == key).map(|d| d.label)
}

/// `SettingsStore.set`: a value sets, empty or None clears. Everything is checked before anything is written. Returns
/// the keys that changed.
pub fn set(app: &AppState, changes: &[(String, Option<String>)]) -> Result<Vec<String>, SetError> {
    set_with(app, changes, false)
}

/// `new_key`: a person confirmed that a lost `secret.key` is to be replaced.
pub fn set_with(
    app: &AppState,
    changes: &[(String, Option<String>)],
    new_key: bool,
) -> Result<Vec<String>, SetError> {
    // the server that runs alone only: with the TypeScript server behind, the file has one writer, and it is not this
    if !app.only {
        return Err(SetError::Failed(
            "the TypeScript server writes the settings".into(),
        ));
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for (k, v) in changes {
        let Some(label) = label(k).filter(|_| SETTING_KEYS.contains(&k.as_str())) else {
            return Err(SetError::Refused(format!(
                "{k} is not a setting the app can change"
            )));
        };
        if app.settings.real_env(k).is_some() {
            return Err(SetError::Refused(format!(
                "{label} is set by the server's environment ({k}); change it there"
            )));
        }
        if let Some(v) = v.as_deref().filter(|v| !v.is_empty())
            && let Some(why) = why(k, jsutil::trim(v))
        {
            return Err(SetError::Refused(format!("{label}: {why}")));
        }
    }
    let data = &app.data_dir;
    let (mut values, mut secrets) = read(data)?;
    // the secrets as they open now
    let opened = settings::stored(data);
    let sealed = !secrets.is_empty();
    let mut changed = vec![];
    for (k, raw) in changes {
        let v = jsutil::trim(raw.as_deref().unwrap_or(""));
        let secret = DEFS.iter().any(|d| d.key == k && d.secret);
        let had = if secret {
            secrets
                .get(k)
                .and_then(|_| opened.get(k).map(String::as_str))
        } else {
            values.get(k).and_then(Value::as_str)
        };
        if had.unwrap_or("") == v {
            continue;
        }
        changed.push(k.clone());
        values.shift_remove(k);
        secrets.shift_remove(k);
        if !v.is_empty() {
            if secret {
                secrets.insert(k.clone(), seal(&key(data, sealed, new_key)?, v)?.into());
            } else {
                values.insert(k.clone(), v.into());
            }
        }
    }
    if !changed.is_empty() {
        write(data, values, secrets)?;
    }
    Ok(changed)
}

fn write(
    data: &Path,
    values: Map<String, Value>,
    secrets: Map<String, Value>,
) -> Result<(), SetError> {
    let mut doc = Map::new();
    doc.insert("values".into(), values.into());
    doc.insert("secrets".into(), secrets.into());
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|_| SetError::Failed("the settings could not be written".into()))?;
    std::fs::create_dir_all(data).map_err(failed("the data folder cannot be made"))?;
    let file = data.join("settings.json");
    let tmp = data.join(format!("settings.json.{}.tmp", std::process::id()));
    let done = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            writeln!(f, "{text}")?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, &file));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        failed("the settings could not be written")(e)
    })
}

/// A passphrase the operator never has to know: made and kept when the setting is empty and the environment does not
/// set it.
pub fn ensure_passphrase(app: &AppState, key: &str) -> Result<String, SetError> {
    if let Some(v) = app.settings.get(key).filter(|v| !v.is_empty()) {
        return Ok(v);
    }
    // one that is saved and does not open is not written over: the private key it protects would be lost with it
    if read(&app.data_dir)?.1.contains_key(key) {
        let name = label(key).unwrap_or(key);
        return Err(SetError::Lost(format!(
            "the saved {name} cannot be opened: secret.key in the data folder is missing or another one. Put the right secret.key back, or type the {name} again on the Settings page."
        )));
    }
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    let made = URL_SAFE_NO_PAD.encode(bytes);
    set(app, &[(key.to_string(), Some(made.clone()))])?;
    Ok(made)
}

#[cfg(test)]
mod full_disk {
    use super::*;

    #[test]
    fn a_failed_first_write_leaves_no_key_behind() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let failed = make_key(data, |f, k| {
            f.write_all(&k[..5])?;
            Err(std::io::ErrorKind::StorageFull.into())
        });
        assert!(matches!(failed, Err(SetError::Failed(_))), "{failed:?}");
        assert_eq!(std::fs::read_dir(data).unwrap().count(), 0);
        assert_eq!(key(data, false, false).unwrap().len(), 32);
    }
}
