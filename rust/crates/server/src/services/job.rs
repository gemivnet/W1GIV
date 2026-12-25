//! The run routes (`POST /api/qrz/sync` and the others), the kicks and their timers (`src/kick.ts`, `kickQrz`,
//! `kickClublog`), and the part of the nightly run that follows LoTW (`syncRest` of `src/sync.ts`).

use super::common::{Svc, now_iso};
use super::{clublog, hamqth, qrz, wrl};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;

/// How long a route waits for its run before it answers 202 (`waitMs` of the TypeScript); tests raise it.
fn wait_limit(app: &AppState) -> Duration {
    Duration::from_millis(
        app.settings
            .var("W1GIV_SERVICE_WAIT_MS")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v as u64)
            .unwrap_or(20_000),
    )
}

/// `qrzBusy` and its kin: a run of this process, or a lock row held under 120 minutes.
fn busy(app: &AppState, name: &'static str) -> bool {
    if app.services_running.lock().is_ok_and(|r| r.contains(name)) {
        return true;
    }
    let Some(c) = app.db.open_write() else {
        return false;
    };
    let svc = Svc::new(app, &c);
    qrz::busy(&svc, name)
}

/// A name in `services_running`, taken out when the run ends, by a panic too.
struct Running(Arc<AppState>, &'static str);

impl Drop for Running {
    fn drop(&mut self) {
        if let Ok(mut r) = self.0.services_running.lock() {
            r.remove(self.1);
        }
    }
}

/// A run that started: wait for its answer up to `WAIT`; beyond that the run goes on and the answer is 202.
fn wait<T: Send + 'static>(
    app: &Arc<AppState>,
    name: &'static str,
    work: impl FnOnce(Arc<AppState>) -> T + Send + 'static,
) -> Option<T> {
    if let Ok(mut r) = app.services_running.lock() {
        r.insert(name);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let a = app.clone();
    std::thread::spawn(move || {
        let running = Running(a.clone(), name);
        let out = work(a);
        drop(running);
        let _ = tx.send(out);
    });
    rx.recv_timeout(wait_limit(app)).ok()
}

fn q_has(query: &[(String, String)], k: &str, v: &str) -> bool {
    query.iter().any(|(a, b)| a == k && b == v)
}

fn q_get<'a>(query: &'a [(String, String)], k: &str) -> Option<&'a str> {
    query.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

/// `POST /api/qrz/sync`, `/api/clublog/sync`, `/api/hamqth/sync`, `/api/wrl/sync`: the status and the body.
pub fn start(app: &Arc<AppState>, service: &str, query: &[(String, String)]) -> (u16, Value) {
    let retry = q_has(query, "retry", "errors");
    match service {
        "qrz" => {
            if busy(app, "qrz") {
                return (409, json!({ "error": "a QRZ sync is already running" }));
            }
            let Some(c) = app.db.open_write() else {
                return (
                    500,
                    json!({ "error": "the log is in use by another program; try again in a moment" }),
                );
            };
            let svc = Svc::new(app, &c);
            let linked = svc.qrz_books();
            if linked.is_empty() {
                return (
                    400,
                    json!({ "error": "no QRZ logbook is linked: set QRZ_LOGBOOKS (stationId=APIKEY, comma separated)" }),
                );
            }
            let station = q_get(query, "station")
                .filter(|s| !s.is_empty())
                .map(String::from);
            if let Some(st) = &station
                && !linked.contains_key(st)
            {
                return (
                    400,
                    json!({ "error": format!("station {st} has no QRZ logbook linked") }),
                );
            }
            drop(svc);
            drop(c);
            let r = wait(app, "qrz", move |a| {
                let Some(c) = a.db.open_write() else {
                    return Err(
                        "the log is in use by another program; try again in a moment".to_string(),
                    );
                };
                let svc = Svc::new(&a, &c);
                let r = qrz::qrz_sync(
                    &svc,
                    &qrz::RunOpts {
                        station,
                        retry_errors: retry,
                        delay_ms: None,
                        cap: None,
                    },
                );
                if let Err(e) = &r {
                    svc.event("qrz", false, &format!("QRZ sync: {e}"), None);
                }
                r
            });
            match r {
                None => (202, json!({ "running": true })),
                Some(Ok(v)) => (200, v),
                // not caught in the TypeScript: the server answers 500 with the message
                Some(Err(e)) => (500, json!({ "error": e })),
            }
        }
        "clublog" => {
            if svc_none(app, |s| s.clublog_token().is_none()) {
                return (
                    400,
                    json!({ "error": "Club Log is not linked: set CLUBLOG_TOKEN" }),
                );
            }
            if busy(app, "clublog") {
                return (
                    409,
                    json!({ "error": "a Club Log sync is already running" }),
                );
            }
            finish(wait(app, "clublog", move |a| {
                let c = a.db.open_write().ok_or(
                    "the log is in use by another program; try again in a moment".to_string(),
                )?;
                let svc = Svc::new(&a, &c);
                let r = clublog::clublog_sync(
                    &svc,
                    &clublog::RunOpts {
                        retry_errors: retry,
                        allow_deletes: false,
                        manual: true,
                        gap_ms: None,
                        cap: None,
                    },
                );
                if let Err(e) = &r {
                    svc.event("clublog", false, &format!("Club Log sync: {e}"), None);
                }
                r
            }))
        }
        "hamqth" => {
            if svc_none(app, |s| s.hamqth_login().is_none()) {
                return (
                    400,
                    json!({ "error": "HamQTH is not linked: set HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD" }),
                );
            }
            if busy(app, "hamqth") {
                return (409, json!({ "error": "a HamQTH sync is already running" }));
            }
            finish(wait(app, "hamqth", move |a| {
                let c = a.db.open_write().ok_or(
                    "the log is in use by another program; try again in a moment".to_string(),
                )?;
                let svc = Svc::new(&a, &c);
                let r = hamqth::hamqth_sync(
                    &svc,
                    &hamqth::RunOpts {
                        retry_errors: retry,
                        allow_deletes: false,
                        replace: false,
                        manual: true,
                        checks: None,
                        whole_at: None,
                        gap_ms: None,
                    },
                );
                if let Err(e) = &r {
                    svc.event("hamqth", false, &format!("HamQTH sync: {e}"), None);
                }
                r
            }))
        }
        _ => {
            if svc_none(app, |s| s.wrl_key().is_none()) {
                return (
                    400,
                    json!({ "error": "World Radio League is not linked: set WRL_API_KEY" }),
                );
            }
            if busy(app, "wrl") {
                return (
                    409,
                    json!({ "error": "a World Radio League sync is already running" }),
                );
            }
            finish(wait(app, "wrl", move |a| {
                let c = a.db.open_write().ok_or(
                    "the log is in use by another program; try again in a moment".to_string(),
                )?;
                let svc = Svc::new(&a, &c);
                let r = wrl::wrl_sync(
                    &svc,
                    &wrl::RunOpts {
                        retry_errors: retry,
                        allow_deletes: false,
                        manual: true,
                        file_at: None,
                        gap_ms: None,
                    },
                );
                if let Err(e) = &r {
                    svc.event("wrl", false, &format!("World Radio League sync: {e}"), None);
                }
                r
            }))
        }
    }
}

/// The three that answer an error with 409.
fn finish(r: Option<Result<Value, String>>) -> (u16, Value) {
    match r {
        None => (202, json!({ "running": true })),
        Some(Ok(v)) => (200, v),
        Some(Err(e)) => (409, json!({ "error": e })),
    }
}

fn svc_none(app: &AppState, f: impl FnOnce(&Svc) -> bool) -> bool {
    match app.db.open_write() {
        Some(c) => f(&Svc::new(app, &c)),
        None => false,
    }
}

// ── the kicks ───────────────────────────────────────────────────────────────────────────────────────────────────

/// 30 s, or `W1GIV_KICK_DELAY_MS` (tests).
fn kick_delay(app: &AppState, delay_ms: Option<u64>) -> u64 {
    delay_ms.unwrap_or_else(|| {
        app.settings
            .var("W1GIV_KICK_DELAY_MS")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v as u64)
            .unwrap_or(30_000)
    })
}

/// A timer started by every call: only the last one of a burst runs.
fn timer(
    app: &Arc<AppState>,
    name: &'static str,
    delay: u64,
    work: impl FnOnce(Arc<AppState>) + Send + 'static,
) {
    let my = {
        let Ok(mut g) = app.kick_gen.lock() else {
            return;
        };
        let n = g.entry(name).or_insert(0);
        *n += 1;
        *n
    };
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(delay));
        let current = a.kick_gen.lock().ok().and_then(|g| g.get(name).copied());
        if current == Some(my) {
            crate::owns::wait_while_held(&a, "services");
            work(a);
        }
    });
}

/// `kickQrz`: a new QSO goes up within a minute instead of waiting for the night.
pub fn kick_qrz(app: &Arc<AppState>, delay_ms: Option<u64>) {
    let linked = app.qrz_logbooks().into_values().any(|k| !k.is_empty());
    if !linked || app.settings.var("W1GIV_QRZ_LIVE") == Some("0") {
        return;
    }
    timer(app, "qrz", kick_delay(app, delay_ms), |a| {
        let Some(c) = a.db.open_write() else { return };
        let svc = Svc::new(&a, &c);
        if let Err(e) = qrz::qrz_sync(
            &svc,
            &qrz::RunOpts {
                station: None,
                retry_errors: false,
                delay_ms: None,
                cap: None,
            },
        ) && !regex::Regex::new(r"(?i)already running|another QRZ sync")
            .is_ok_and(|re| re.is_match(&e))
        {
            svc.event(
                "qrz",
                false,
                &format!("QRZ upload after a new QSO failed: {e}"),
                None,
            );
        }
    });
}

/// `kickClublog`.
pub fn kick_clublog(app: &Arc<AppState>, delay_ms: Option<u64>) {
    if svc_none(app, |s| s.clublog_token().is_none())
        || app.settings.var("W1GIV_CLUBLOG_LIVE") == Some("0")
    {
        return;
    }
    timer(app, "clublog", kick_delay(app, delay_ms), |a| {
        let Some(c) = a.db.open_write() else { return };
        let svc = Svc::new(&a, &c);
        if let Err(e) = clublog::clublog_sync(
            &svc,
            &clublog::RunOpts {
                retry_errors: false,
                allow_deletes: false,
                manual: false,
                gap_ms: None,
                cap: None,
            },
        ) && !regex::Regex::new(
            r"(?i)already running|another Club Log sync|waiting|refused the token earlier",
        )
        .is_ok_and(|re| re.is_match(&e))
        {
            svc.event(
                "clublog",
                false,
                &format!("Club Log upload after a new QSO failed: {e}"),
                None,
            );
        }
    });
}

/// `kickUploadsHere`.
pub fn kick_uploads(app: &Arc<AppState>, delay_ms: Option<u64>) {
    kick_qrz(app, delay_ms);
    kick_clublog(app, delay_ms);
}

// ── the nightly run ─────────────────────────────────────────────────────────────────────────────────────────────

/// `syncRest`: the services after LoTW, each whether or not the one before worked. The keys are those it sets.
pub fn sync_rest(app: &Arc<AppState>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(c) = app.db.open_write() else {
        return out;
    };
    let svc = Svc::new(app, &c);
    let books = svc.qrz_books();
    if !qrz::linked_stations(&svc, &books).is_empty() {
        let r = qrz::qrz_sync(
            &svc,
            &qrz::RunOpts {
                station: None,
                retry_errors: false,
                delay_ms: None,
                cap: None,
            },
        );
        out.insert("qrz".into(), settle(&svc, "qrz", "QRZ sync", r));
    }
    if svc.clublog_token().is_some() {
        let r = clublog::clublog_sync(
            &svc,
            &clublog::RunOpts {
                retry_errors: false,
                allow_deletes: false,
                manual: false,
                gap_ms: None,
                cap: None,
            },
        );
        out.insert(
            "clublog".into(),
            settle(&svc, "clublog", "Club Log sync", r),
        );
    }
    if svc.hamqth_login().is_some() {
        let r = hamqth::hamqth_sync(
            &svc,
            &hamqth::RunOpts {
                retry_errors: false,
                allow_deletes: false,
                replace: false,
                manual: false,
                checks: Some(hamqth::CHECKS),
                whole_at: None,
                gap_ms: None,
            },
        );
        out.insert("hamqth".into(), settle(&svc, "hamqth", "HamQTH sync", r));
    }
    if svc.wrl_key().is_some() {
        let r = wrl::wrl_sync(
            &svc,
            &wrl::RunOpts {
                retry_errors: false,
                allow_deletes: false,
                manual: false,
                file_at: None,
                gap_ms: None,
            },
        );
        out.insert(
            "wrl".into(),
            settle(&svc, "wrl", "World Radio League sync", r),
        );
    }
    out
}

fn settle(svc: &Svc, kind: &str, what: &str, r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => v,
        Err(e) => {
            svc.event(kind, false, &format!("{what}: {e}"), None);
            json!({ "error": e })
        }
    }
}

#[allow(dead_code)]
fn _unused() -> String {
    now_iso()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Options;

    /// A run that panics leaves no name behind (the next request would be answered "already running" for good) and no
    /// lock row.
    #[test]
    fn a_run_that_panics_gives_up_its_name_and_its_lock() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppState::new(&Options {
            env: [(
                "W1GIV_DATA".to_string(),
                dir.path().to_string_lossy().into_owned(),
            )]
            .into(),
            ts_url: "http://127.0.0.1:9".into(),
            app_root: dir.path().to_path_buf(),
        });
        let path = dir.path().join("w1giv.sqlite");
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE state (k TEXT PRIMARY KEY, v TEXT NOT NULL); INSERT INTO state VALUES ('lock.wrl', '{\"id\":\"mine\"}')",
        )
        .unwrap();
        let file = path.to_string_lossy().into_owned();
        crate::locks::start(&file, "wrl", "mine".into());
        let run = path.clone();
        let out: Option<()> = wait(&app, "wrl", move |_| {
            let c = rusqlite::Connection::open(run).unwrap();
            let _lock = crate::locks::Guard::new(&c, "wrl");
            panic!("as a panic inside a run");
        });
        assert!(out.is_none());
        assert!(app.services_running.lock().unwrap().is_empty());
        assert!(!crate::locks::holds_any(&file));
        assert!(crate::db::get_state(&c, "lock.wrl").is_none());
    }
}
