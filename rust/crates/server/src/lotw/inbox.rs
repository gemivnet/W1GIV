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

pub fn process_inbox(cfg: &Cfg, log: &Log) -> Result<Vec<InboxResult>, SyncError> {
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
        if log
            .get_state(&key)
            .is_some_and(|seen| done_or_waiting(&seen, log.now_ms))
        {
            continue;
        }
        let r = import_certificate(cfg, &path)?;
        let text = tail(jsutil::trim(&format!("{}{}", r.stdout, r.stderr)), 2000);
        let certs = list_certificates(cfg).unwrap_or_default();
        let active: Vec<_> = certs.iter().filter(|c| c.status == "active").collect();
        let ok = r.code == 0 && !active.is_empty();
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
                    "installed {name}: {}",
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
        let mut detail = if ok {
            "installed".to_string()
        } else {
            format!("TQSL exit {}: {text}", r.code)
        };
        if ok && let Some(p12) = cfg.p12_password.as_deref().filter(|p| !p.is_empty()) {
            let dir = cfg.data_dir.join("backup");
            std::fs::create_dir_all(&dir).map_err(|e| SyncError(e.to_string()))?;
            let target = dir.join(format!("{}-{}.p12", active[0].call, &now_iso()[..10]));
            let b = export_backup(cfg, &target, p12, &active[0].call)?;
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

/// What `inbox.<sha>` says of a file met before: installed files are done; a failed one is tried again every 6 hours.
fn done_or_waiting(seen: &str, now_ms: i64) -> bool {
    let prev = crate::db::js_value(seen).unwrap_or_default();
    let ok = prev["ok"].as_bool().unwrap_or(false);
    let at = prev["at"].as_str().and_then(w1giv_core::adif::iso_ms);
    ok || at.is_some_and(|a| (now_ms - a) < 6 * 3_600_000)
}

#[cfg(test)]
mod stored {
    #[test]
    fn a_cut_emoji_does_not_install_a_certificate_twice() {
        let seen = r#"{"name":"x\ud83c.tq6","at":"2025-01-01T00:00:00.000Z","ok":true}"#;
        assert!(super::done_or_waiting(seen, 0));
    }
}
