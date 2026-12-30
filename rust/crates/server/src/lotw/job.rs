//! `runSync` and `sync` of `src/server.ts` and `src/sync.ts`: one sync at a time, the lock in the `state` table, the
//! record in `sync.last`, the heartbeat; and what comes after LoTW, which the TypeScript server still runs.

use super::report::SyncError;
use super::upload::{By, LotwRun, PullSummary, lotw_sync, transient_error, transient_uploads};
use super::{Cfg, now_iso, now_ms};
use crate::log::{Log, qrz_from_of};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub fn is_running(app: &AppState) -> bool {
    app.sync_running.load(Ordering::SeqCst)
}

/// What a run came to: the summary (`ok` is LoTW's), or the message it threw.
pub enum Outcome {
    Done(Value, bool, Vec<super::upload::UploadSummary>),
    Failed(String),
    /// The run found its lock taken over: nothing about it is written down, reported or retried; that is the other
    /// run's business. What it came to, for whoever asked for it.
    Lost(Result<Value, String>),
}

impl Outcome {
    pub fn transient(&self) -> bool {
        match self {
            Outcome::Done(_, _, uploads) => transient_uploads(uploads),
            Outcome::Failed(m) => transient_error(m),
            Outcome::Lost(_) => false,
        }
    }
}

/// The delay before the confirm pull: 60 s, `W1GIV_CONFIRM_DELAY_MS` for tests.
fn confirm_delay(app: &AppState) -> Duration {
    Duration::from_millis(
        app.settings
            .var("W1GIV_CONFIRM_DELAY_MS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(60_000),
    )
}

/// The token and the TypeScript server's address, for what still runs there.
fn ts_call(app: &AppState, path: &str, timeout: Option<Duration>) -> Result<Value, String> {
    let token = app
        .settings
        .var("W1GIV_INTERNAL_TOKEN")
        .filter(|t| !t.is_empty())
        .ok_or("W1GIV_INTERNAL_TOKEN is not set")?;
    // no limit of time: the services' syncs take as long as they take
    let time = timeout.unwrap_or(Duration::MAX);
    let mut b = crate::http::secret_blocking();
    b = match timeout {
        Some(t) => b.timeout(t),
        None => b.timeout(None),
    };
    let r = b
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{}{path}", app.proxy.base()))
        .header("x-w1giv-internal", token)
        .header("content-length", "0")
        .send()
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let body = crate::http::read_blocking(r, crate::http::FEED, time)
        .map_err(|e| e.words(ToString::to_string))?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

/// `kickUploads` (everything) or `kickClublog` (only) in the TypeScript server, which still owns those timers.
pub fn kick_ts(app: &Arc<AppState>, only_clublog: bool) {
    if crate::owns::owns(app, "services") {
        if only_clublog {
            crate::services::job::kick_clublog(app, None);
        } else {
            crate::services::job::kick_uploads(app, None);
        }
        return;
    }
    let path = if only_clublog {
        "/api/internal/kick-uploads?only=clublog"
    } else {
        "/api/internal/kick-uploads"
    };
    if let Err(e) = ts_call(app, path, Some(Duration::from_secs(5))) {
        tracing::warn!("kick-uploads in the TypeScript server: {e}");
    }
}

/// `sync()`: LoTW, then (`qrz`, the nightly run) the rest, whether or not LoTW worked.
fn sync(
    app: &Arc<AppState>,
    cfg: &Cfg,
    c: &rusqlite::Connection,
    upload: Option<bool>,
    by: By,
) -> Result<(Value, Vec<super::upload::UploadSummary>), SyncError> {
    let stations = app.stations().unwrap_or_default();
    let tz = app.tz();
    let qrz_from = qrz_from_of(app.settings.var("QRZ_FROM"));
    let qrz = by == By::Nightly;
    let res: Result<LotwRun, SyncError> = lotw_sync(
        cfg,
        &stations,
        c,
        tz.as_deref(),
        &qrz_from,
        upload,
        by,
        confirm_delay(app),
    );
    let mk = || Log::new(c, &stations, tz.as_deref(), now_ms(), qrz_from.clone());
    let mut rest = Map::new();
    if qrz && crate::locks::stopping() {
        // a server that is stopping starts nothing more; `run_sync` leaves the night to the next start
    } else if qrz && crate::owns::owns(app, "services") {
        // the services run here too: the same order, whether or not LoTW worked
        rest = crate::services::job::sync_rest(app);
    } else if qrz && !crate::locks::stopping() {
        match ts_call(app, "/api/internal/sync-rest", None) {
            Ok(Value::Object(m)) => rest = m,
            Ok(_) => {}
            Err(e) => {
                let _ = mk().event(
                    "sync",
                    false,
                    &format!("the QRZ, Club Log, HamQTH and World Radio League runs could not be started: {e}"),
                    None,
                );
            }
        }
    }
    // a daytime pull (a button, a retry): a QSO new to the log goes to QRZ and Club Log, a new confirmation to Club Log
    if let Ok(r) = &res
        && !qrz
    {
        let got: Vec<&PullSummary> = std::iter::once(&r.pull).chain(r.confirm.iter()).collect();
        if got.iter().any(|p| p.new_to_log > 0) {
            kick_ts(app, false);
        } else if got.iter().any(|p| p.new_qsls > 0) {
            kick_ts(app, true);
        }
    }
    let r = res?;
    let mut m = r.json();
    let uploads = r.uploads.clone();
    for k in ["qrz", "clublog", "hamqth", "wrl"] {
        if let Some(v) = rest.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    Ok((Value::Object(m), uploads))
}

/// `heartbeat`: tell the monitor how the run went.
fn heartbeat(cfg: &Cfg, ok: bool, msg: &str) {
    let Some(base) = &cfg.kuma else { return };
    let Ok(mut u) = url::Url::parse(base) else {
        return;
    };
    // URLSearchParams.set: the first one replaced, the others dropped, else added
    let mut pairs: Vec<(String, String)> = u
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    for (k, v) in [
        ("status", if ok { "up" } else { "down" }.to_string()),
        ("msg", super::head(msg, 200)),
    ] {
        if let Some(i) = pairs.iter().position(|(n, _)| *n == k) {
            pairs[i].1 = v;
            let mut j = pairs.len();
            while j > i + 1 {
                j -= 1;
                if pairs[j].0 == k {
                    pairs.remove(j);
                }
            }
        } else {
            pairs.push((k.to_string(), v));
        }
    }
    u.query_pairs_mut().clear().extend_pairs(pairs);
    if let Ok(c) = crate::http::secret_blocking()
        .timeout(Duration::from_secs(15))
        .build()
    {
        let _ = c.get(u).send(); // the monitor will notice the silence
    }
}

pub fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".into())
}

/// A sync that panics ends as any failed one does (its result written, its lock let go, the schedule kept). A panic
/// can unwind past a `BEGIN IMMEDIATE` on `c`; that transaction is rolled back here, or the result and the unlock
/// written after it would sit inside it, hold the log's write lock and be lost when the connection closes.
fn caught<T>(
    c: &rusqlite::Connection,
    f: impl FnOnce() -> Result<T, SyncError>,
) -> Result<T, SyncError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|p| {
        if !c.is_autocommit() {
            let _ = c.execute_batch("ROLLBACK");
        }
        Err(SyncError(format!(
            "the sync failed inside the server: {}",
            panic_text(&*p)
        )))
    })
}

/// `sync_running`, false again however the run ends.
struct Flag<'a>(&'a AppState);

impl Drop for Flag<'_> {
    fn drop(&mut self) {
        self.0.sync_running.store(false, Ordering::SeqCst);
    }
}

/// `runSync`: one sync at a time. Err is the message the TypeScript throws.
pub fn run_sync(app: &Arc<AppState>, upload: Option<bool>, by: By) -> Result<Outcome, String> {
    let qrz = by == By::Nightly;
    if is_running(app) {
        return Err("a sync is already running".into());
    }
    if crate::owns::held(app, "sync") {
        return Err(
            "W1GIV_RUST_OWNS differs between the two servers: nothing new starts until they agree"
                .into(),
        );
    }
    let cfg = Cfg::load(app);
    let Some(c) = app.db.open_write() else {
        return Err("the log is in use by another program; try again in a moment".into());
    };
    let stations = app.stations().unwrap_or_default();
    let tz = app.tz();
    let qrz_from = qrz_from_of(app.settings.var("QRZ_FROM"));
    let mk = || Log::new(&c, &stations, tz.as_deref(), now_ms(), qrz_from.clone());
    let locked = mk().try_lock("sync", 120).map_err(|e| e.message())?;
    if !locked {
        return Err("another sync is running (lock in the state table)".into());
    }
    // given up however this ends
    let lock = crate::locks::Guard::new(&c, "sync");
    app.sync_running.store(true, Ordering::SeqCst);
    let _flag = Flag(app);
    let started = now_iso();
    // a panic inside the sync (a corrupt row, say) ends it as any other failure: last result written, lock let go
    let res = caught(&c, || sync(app, &cfg, &c, upload, by));
    // stopped part way through the nightly run: not written down, so the start after this one runs what is left
    let cut = qrz && crate::locks::stopping();
    // another run took over: it writes down and reports what happened, not this one
    let lost = !cut && {
        let log = mk();
        match log.begin() {
            Ok(tx) => {
                let mine = crate::locks::renew_mine(&c, "sync");
                let _ = log.commit(tx);
                !mine
            }
            Err(_) => false,
        }
    };
    let out = match res {
        Ok((v, _)) if lost => Outcome::Lost(Ok(v)),
        Err(e) if lost => Outcome::Lost(Err(e.0)),
        Ok((v, uploads)) if cut => {
            let ok = v["ok"].as_bool().unwrap_or(false);
            Outcome::Done(v, ok, uploads)
        }
        Err(e) if cut => Outcome::Failed(e.0),
        Ok((v, uploads)) => {
            let ok = v["ok"].as_bool().unwrap_or(false);
            let _ = mk().set_state(
                "sync.last",
                &w1giv_core::jsutil::to_json(
                    &json!({ "started": started, "finished": now_iso(), "ok": ok, "result": v }),
                )
                .unwrap_or_default(),
            );
            heartbeat(&cfg, ok, if ok { "ok" } else { "upload problem" });
            Outcome::Done(v, ok, uploads)
        }
        Err(e) => {
            let _ = mk().set_state(
                "sync.last",
                &w1giv_core::jsutil::to_json(
                    &json!({ "started": started, "finished": now_iso(), "ok": false, "error": e.0 }),
                )
                .unwrap_or_default(),
            );
            heartbeat(&cfg, false, &e.0);
            Outcome::Failed(e.0)
        }
    };
    drop(_flag);
    drop(lock);
    Ok(out)
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    #[test]
    fn a_panicking_sync_is_a_failed_one() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        let e = caught::<()>(&c, || panic!("boom")).unwrap_err();
        assert!(e.0.contains("boom"), "{}", e.0);
        assert_eq!(caught(&c, || Ok(5)).unwrap(), 5);
    }

    #[test]
    fn a_panic_inside_a_transaction_leaves_none_open() {
        let dir = std::env::temp_dir().join(format!("w1giv-caught-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sqlite");
        let _ = std::fs::remove_file(&path);
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE state (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        let e = caught::<()>(&c, || {
            c.execute_batch("BEGIN IMMEDIATE; INSERT INTO state VALUES ('half', 'done')")
                .unwrap();
            panic!("boom")
        })
        .unwrap_err();
        assert!(e.0.contains("boom"));
        assert!(
            c.is_autocommit(),
            "the transaction the panic left was rolled back"
        );
        // what the sync writes after it is committed at once, and another program can write meanwhile
        c.execute("INSERT INTO state VALUES ('sync.last', 'x')", [])
            .unwrap();
        let other = rusqlite::Connection::open(&path).unwrap();
        other
            .busy_timeout(std::time::Duration::from_millis(40))
            .unwrap();
        other
            .execute("INSERT INTO state VALUES ('other', 'y')", [])
            .unwrap();
        let n: i64 = other
            .query_row(
                "SELECT count(*) FROM state WHERE key IN ('sync.last', 'other')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 2);
        let half: i64 = other
            .query_row("SELECT count(*) FROM state WHERE key = 'half'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(half, 0, "the half-done write was rolled back");
        drop(other);
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
