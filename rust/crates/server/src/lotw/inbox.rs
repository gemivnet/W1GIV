//! `src/inbox.ts`: a certificate dropped in the inbox is installed, and a fresh .p12 backup written.

use super::report::SyncError;
use super::tqsl::{export_backup, import_certificate, list_certificates};
use super::{Cfg, now_iso, tail};
use crate::log::Log;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use w1giv_core::jsutil;

pub struct InboxResult {
    pub file: String,
    pub ok: bool,
    pub detail: String,
}

/// A file uploaded on the page just now, under its name in the inbox: it is tried at once however lately it failed,
/// and a .p12 with the passphrase typed for it.
pub struct ByHand {
    pub file: String,
    pub p12_password: Option<String>,
}

pub fn process_inbox(cfg: &Cfg, log: &Log) -> Result<Vec<InboxResult>, SyncError> {
    process_inbox_with(cfg, log, None)
}

pub fn process_inbox_with(
    cfg: &Cfg,
    log: &Log,
    by_hand: Option<&ByHand>,
) -> Result<Vec<InboxResult>, SyncError> {
    let mut files: Vec<(String, PathBuf)> = vec![];
    let dirs: Vec<PathBuf> = cfg
        .inbox_dir
        .iter()
        .map(PathBuf::from)
        .chain(std::iter::once(cfg.data_dir.join("inbox")))
        .collect();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok().and_then(|e| e.file_name().into_string().ok()))
            .filter(|n| {
                let l = n.to_lowercase();
                l.ends_with(".tq6") || l.ends_with(".p12")
            })
            .collect();
        // JavaScript's default sort: by UTF-16 code units
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        for n in names {
            files.push((n.clone(), dir.join(n)));
        }
    }
    let mut out = vec![];
    for (name, path) in files {
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => {}
            _ => continue,
        }
        let bytes = std::fs::read(&path).map_err(|e| SyncError(e.to_string()))?;
        let sha: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let key = format!("inbox.{sha}");
        let hand =
            by_hand.filter(|h| h.file == name && path.starts_with(cfg.data_dir.join("inbox")));
        // a file uploaded by hand does not wait; one already installed is done all the same
        let now = if hand.is_some() { i64::MAX } else { log.now_ms };
        if log
            .get_state(&key)
            .is_some_and(|seen| done_or_waiting(&seen, now))
        {
            continue;
        }
        let own;
        let cfg = match hand.and_then(|h| h.p12_password.as_ref()) {
            Some(p) => {
                own = Cfg {
                    p12_password: Some(p.clone()),
                    ..cfg.clone()
                };
                &own
            }
            None => cfg,
        };
        let r = import_certificate(cfg, &path)?;
        let text = tail(jsutil::trim(&format!("{}{}", r.stdout, r.stderr)), 2000);
        let certs = list_certificates(cfg).unwrap_or_default();
        let active: Vec<_> = certs.iter().filter(|c| c.status == "active").collect();
        // TQSL fails a file whose certificate it has already: that one is installed, and trying it again every six
        // hours would only write the same failure for ever
        let there = r.code != 0 && only_duplicates(&r.stdout) && !active.is_empty();
        let ok = there || r.code == 0 && !active.is_empty();
        log.set_state(
            &key,
            &w1giv_core::jsutil::to_json(
                &json!({ "name": name, "at": now_iso(), "ok": ok, "code": r.code }),
            )
            .unwrap_or_default(),
        )?;
        log.event(
            "certificate",
            ok,
            &if ok {
                format!(
                    "{}installed {name}: {}",
                    if there { "already " } else { "" },
                    active
                        .iter()
                        .map(|c| format!(
                            "{} until {}",
                            c.call,
                            c.expires.as_deref().unwrap_or("undefined")
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                format!("could not install {name} (TQSL exit {})", r.code)
            },
            Some(&json!({ "output": text })),
        )?;
        let mut detail = if there {
            "already installed".to_string()
        } else if ok {
            "installed".to_string()
        } else {
            format!("TQSL exit {}: {text}", r.code)
        };
        if ok && let Some(p12) = cfg.p12_password.as_deref().filter(|p| !p.is_empty()) {
            let dir = cfg.data_dir.join("backup");
            std::fs::create_dir_all(&dir).map_err(|e| SyncError(e.to_string()))?;
            let target = dir.join(format!("{}-{}.p12", active[0].call, &now_iso()[..10]));
            let b = export_backup(cfg, &target, p12, Some(&active[0].call))?;
            log.event(
                "certificate",
                b.code == 0,
                &if b.code == 0 {
                    format!("backup written: {}", target.display())
                } else {
                    format!("backup failed: {}", jsutil::trim(&b.stderr))
                },
                None,
            )?;
            detail.push_str(&if b.code == 0 {
                format!(", backup {}", target.display())
            } else {
                ", backup FAILED".to_string()
            });
        }
        out.push(InboxResult {
            file: name,
            ok,
            detail,
        });
    }
    Ok(out)
}

/// Every result the helper gave is that a certificate is there already (or was loaded), one of them the callsign's.
fn only_duplicates(stdout: &str) -> bool {
    let results = || stdout.lines().filter_map(|l| l.strip_prefix("result: "));
    results().any(|r| r.starts_with("Duplicate Callsign certificate"))
        && results().all(|r| r.starts_with("Duplicate ") || r.starts_with("Loaded: "))
}

/// What `inbox.<sha>` says of a file met before: installed files are done; a failed one is tried again every 6 hours.
fn done_or_waiting(seen: &str, now_ms: i64) -> bool {
    let prev = crate::db::js_value(seen).unwrap_or_default();
    let ok = prev["ok"].as_bool().unwrap_or(false);
    let at = prev["at"].as_str().and_then(w1giv_core::adif::iso_ms);
    ok || at.is_some_and(|a| now_ms.saturating_sub(a) < 6 * 3_600_000)
}

#[cfg(test)]
mod stored {
    #[test]
    fn a_cut_emoji_does_not_install_a_certificate_twice() {
        let seen = r#"{"name":"x\ud83c.tq6","at":"2025-01-01T00:00:00.000Z","ok":true}"#;
        assert!(super::done_or_waiting(seen, 0));
    }
}
