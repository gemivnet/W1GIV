//! `src/inbox.ts`: a certificate dropped in the inbox is installed, and a fresh .p12 backup written.

use super::report::SyncError;
use super::tqsl::{export_backup, import_certificate, list_certificates};
use super::{Cfg, now_iso, tail};
use crate::log::Log;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use w1giv_core::jsutil;

/// Real certificates are a few kilobytes. tqsllib unpacks a .tq6 without a limit, so it is measured here first.
const MAX_P12: usize = 256 * 1024;
const MAX_TQ6: usize = 2 * 1024 * 1024;

/// At most `limit` + 1 bytes of a file: enough to tell that it is too large without holding it.
fn head(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut out = vec![];
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut out)?;
    Ok(out)
}

/// Why a file is not handed to tqsllib. A .tq6 is XML, usually gzipped, and must bring a certificate.
fn refusal(name: &str, bytes: &[u8]) -> Option<&'static str> {
    let p12 = name.to_lowercase().ends_with(".p12");
    if bytes.len() > if p12 { MAX_P12 } else { MAX_TQ6 } {
        return Some("the file is too large to be a certificate");
    }
    if p12 {
        return None;
    }
    let mut xml = bytes.to_vec();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        xml.clear();
        // every member, as tqsllib's gzread reads them
        if flate2::read::MultiGzDecoder::new(bytes)
            .take(MAX_TQ6 as u64 + 1)
            .read_to_end(&mut xml)
            .is_err()
        {
            return Some("the file cannot be unpacked");
        }
        if xml.len() > MAX_TQ6 {
            return Some("the file unpacks to more than any certificate holds");
        }
    }
    let brings = xml.windows(10).any(|w| {
        w.starts_with(b"<usercert") && (w[9].is_ascii_whitespace() || b"/>".contains(&w[9]))
    });
    (!brings).then_some("the file holds no certificate of yours (send the .tq6 ARRL sent you)")
}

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
        let bytes = head(&path, MAX_TQ6).map_err(|e| SyncError(e.to_string()))?;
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
        if let Some(why) = refusal(&name, &bytes) {
            log.set_state(
                &key,
                &w1giv_core::jsutil::to_json(
                    &json!({ "name": name, "at": now_iso(), "ok": false }),
                )
                .unwrap_or_default(),
            )?;
            log.event(
                "certificate",
                false,
                &format!("could not install {name}: {why}"),
                None,
            )?;
            out.push(InboxResult {
                file: name,
                ok: false,
                detail: why.to_string(),
            });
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

/// Every message the helper gave is that a certificate is there already (or a key was loaded), one of them the
/// callsign's. TQSL sends these as notes as well as results (`note: Duplicate Callsign certificate: ...`), and blank
/// notes between them.
fn only_duplicates(stdout: &str) -> bool {
    let results = || {
        stdout
            .lines()
            .filter_map(|l| {
                l.strip_prefix("result:")
                    .or_else(|| l.strip_prefix("note:"))
            })
            .map(str::trim)
            .filter(|r| !r.is_empty())
    };
    results().any(|r| r.starts_with("Duplicate Callsign certificate"))
        && results().all(|r| r.starts_with("Duplicate ") || r.starts_with("Loaded"))
}

/// What `inbox.<sha>` says of a file met before: installed files are done; a failed one is tried again every 6 hours.
fn done_or_waiting(seen: &str, now_ms: i64) -> bool {
    let prev = crate::db::js_value(seen).unwrap_or_default();
    let ok = prev["ok"].as_bool().unwrap_or(false);
    let at = prev["at"].as_str().and_then(w1giv_core::adif::iso_ms);
    ok || at.is_some_and(|a| now_ms.saturating_sub(a) < 6 * 3_600_000)
}

#[cfg(test)]
mod limits {
    use super::refusal;
    use std::io::Write;

    fn gz(b: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn only_a_certificate_reaches_tqsllib() {
        let cert = b"<tqsldata><tqslcerts><usercert>invented</usercert></tqslcerts></tqsldata>";
        let config = b"<tqsldata><tqslconfig majorversion=\"999\"></tqslconfig></tqsldata>";
        assert_eq!(refusal("a.tq6", cert), None);
        assert_eq!(refusal("a.tq6", &gz(cert)), None);
        assert_eq!(refusal("a.p12", b"backup bytes"), None);
        for c in [config.to_vec(), gz(config)] {
            assert!(refusal("a.tq6", &c).unwrap().contains("no certificate"));
        }
        let big = vec![b' '; 3 << 20];
        let two = [gz(cert), gz(&big)].concat();
        assert!(refusal("a.tq6", &two).unwrap().contains("unpacks to more"));
        assert!(refusal("a.tq6", &big).unwrap().contains("too large"));
        assert!(
            refusal("a.P12", &big[..300 * 1024])
                .unwrap()
                .contains("too large")
        );
        assert!(refusal("a.tq6", &gz(cert)[..20]).is_some());
    }
}

#[cfg(test)]
mod stored {
    #[test]
    fn a_cut_emoji_does_not_install_a_certificate_twice() {
        let seen = r#"{"name":"x\ud83c.tq6","at":"2025-01-01T00:00:00.000Z","ok":true}"#;
        assert!(super::done_or_waiting(seen, 0));
    }

    #[test]
    fn a_backup_already_in_the_store_counts_as_installed_when_tqsl_says_so_in_notes() {
        let out = "note: Loaded private key for: N0CALL\nnote: Duplicate Trusted Root Authority certificate:   Invented Root\nnote: Duplicate Certificate Authority certificate:   Invented CA\nnote: \nnote: Duplicate Callsign certificate:   N0CALL (A N OTHER)  DXCC = 291\n";
        assert!(super::only_duplicates(out));
        let results = "result: Duplicate Callsign certificate:   N0CALL  DXCC = 291\nresult: Loaded: N0CALL\n";
        assert!(super::only_duplicates(results));
    }

    #[test]
    fn a_real_failure_among_duplicates_is_still_a_failure() {
        let out =
            "note: Duplicate Callsign certificate:   N0CALL  DXCC = 291\nnote: Bad password\n";
        assert!(!super::only_duplicates(out));
        assert!(!super::only_duplicates(
            "note: Duplicate Certificate Authority certificate:   Invented CA\n"
        ));
    }
}
