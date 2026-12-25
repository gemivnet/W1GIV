//! The glue of a ported feature whose routes read and write its own tables (QSL cards, the contest log): one read
//! transaction for a GET, `WRITE_LOCK` and one `BEGIN IMMEDIATE` around a change. Anything this server cannot answer
//! exactly stops with [`Stop::Forward`], the transaction is rolled back, and the TypeScript server answers instead.

use super::write::{MAX_BODY, Out, WRITE_LOCK};
use crate::db::CorruptJson;
use crate::log::{Log, LogError, qrz_from_of};
use crate::respond::Reply;
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use w1giv_core::config::Station;

const BUSY: &str = "the log is in use by another program; try again in a moment";

/// Why a route did not give its answer.
pub enum Stop {
    /// The TypeScript server's: nothing of this request is kept.
    Forward,
    /// 422, with nothing changed: the TypeScript runs each of these changes in one transaction too.
    Bad(String),
    /// 422 with `confirm`.
    Ask(String),
    Busy,
}

pub type R<T> = Result<T, Stop>;

fn locked(m: &str) -> bool {
    m.contains("database is locked") || m.contains("database table is locked")
}

impl From<rusqlite::Error> for Stop {
    fn from(e: rusqlite::Error) -> Self {
        if locked(&e.to_string()) {
            Stop::Busy
        } else {
            Stop::Forward
        }
    }
}

impl From<LogError> for Stop {
    fn from(e: LogError) -> Self {
        if locked(&e.message()) {
            Stop::Busy
        } else {
            Stop::Forward
        }
    }
}

impl From<CorruptJson> for Stop {
    fn from(_: CorruptJson) -> Self {
        Stop::Forward
    }
}

#[derive(Default)]
struct Files {
    written: Vec<PathBuf>,
    doomed: Vec<PathBuf>,
}

fn remove(files: &[PathBuf]) {
    for f in files {
        if let Err(e) = std::fs::remove_file(f)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("{}: {e}", f.display());
        }
    }
}

/// What a handler works with.
pub struct Cx<'a> {
    pub app: &'a AppState,
    pub log: Log<'a>,
    pub stations: &'a [Station],
    /// `clock()`: now, or `W1GIV_FAKE_NOW`.
    pub clock: i64,
    /// Start the uploads after this change.
    pub kick: Cell<bool>,
    /// Files this change wrote: removed again unless it is committed.
    pub written: RefCell<Vec<PathBuf>>,
    /// Files to remove once this change is committed: a row never points at a missing one.
    pub doomed: RefCell<Vec<PathBuf>>,
}

impl Cx<'_> {
    pub fn c(&self) -> &rusqlite::Connection {
        self.log.c
    }
    /// `localDay()`: today in the server's time zone.
    pub fn today(&self) -> String {
        w1giv_core::stations::local_day_ms(self.log.now_ms, self.log.tz).unwrap_or_default()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn ok(v: Value) -> Reply {
    Reply::json(200, &v)
}

pub fn bad<T>(m: impl Into<String>) -> R<T> {
    Err(Stop::Bad(m.into()))
}

/// A number from a path: digits only, and small enough to be exact.
pub fn id_of(s: &str) -> Option<i64> {
    (!s.is_empty() && s.len() < 16 && s.bytes().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn plain_text(v: &Value) -> bool {
    // a text cut by UTF-16 unit could split a character above U+FFFF, and SQLite text ends at a NUL for node
    let fine = |s: &str| s.chars().all(|c| c != '\0' && (c as u32) < 0x10000);
    match v {
        Value::String(s) => fine(s),
        Value::Array(a) => a.iter().all(plain_text),
        Value::Object(m) => m.iter().all(|(k, v)| fine(k) && plain_text(v)),
        _ => true,
    }
}

/// `obj(c)`: the body as an object (empty when it is anything else).
pub fn body_object(ct: Option<&str>, body: &[u8]) -> R<Map<String, Value>> {
    let json_type = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    if !json_type || body.is_empty() {
        return Ok(Map::new());
    }
    debug_assert!(body.len() <= MAX_BODY);
    let v: Value =
        serde_json::from_str(&String::from_utf8_lossy(body)).map_err(|_| Stop::Forward)?;
    if !plain_text(&v) {
        return Err(Stop::Forward);
    }
    Ok(match v {
        Value::Object(m) => m,
        _ => Map::new(),
    })
}

/// A handler that panics is the TypeScript server's, and like any [`Stop::Forward`] it keeps nothing.
fn guarded<T>(f: impl FnOnce() -> R<T>) -> R<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(Err(Stop::Forward))
}

fn run_in<T>(
    app: &AppState,
    c: &rusqlite::Connection,
    stations: &[Station],
    f: impl FnOnce(&Cx) -> R<T>,
) -> (R<T>, bool, Files) {
    let tz = app.tz();
    let now = now_ms();
    let clock = match app.settings.var("W1GIV_FAKE_NOW").filter(|v| !v.is_empty()) {
        Some(t) => match w1giv_core::adif::iso_ms(t) {
            Some(t) => t,
            None => return (Err(Stop::Forward), false, Files::default()),
        },
        None => now,
    };
    let cx = Cx {
        app,
        log: Log::new(
            c,
            stations,
            tz.as_deref(),
            now,
            qrz_from_of(app.settings.var("QRZ_FROM")),
        ),
        stations,
        clock,
        kick: Cell::new(false),
        written: RefCell::new(vec![]),
        doomed: RefCell::new(vec![]),
    };
    let r = guarded(|| f(&cx));
    let files = Files {
        written: cx.written.take(),
        doomed: cx.doomed.take(),
    };
    (r, cx.kick.get(), files)
}

/// Several SELECTs for one answer, in one read transaction. None: the TypeScript server's.
/// As [`read`], for a handler that reads first and then asks somebody else: Err is a refusal to send, None forwards.
pub async fn read_value<T: Send + 'static>(
    app: &Arc<AppState>,
    f: impl FnOnce(&Cx) -> R<T> + Send + 'static,
) -> Option<Result<T, Reply>> {
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        let _snapshot = c.unchecked_transaction().ok()?;
        let (r, _, _) = run_in(&a, &c, &stations, f);
        match r {
            Ok(v) => Some(Ok(v)),
            Err(Stop::Bad(m)) => Some(Err(Reply::json(422, &json!({ "error": m })))),
            Err(_) => None,
        }
    })
    .await
    .ok()?
}

pub async fn read(
    app: &Arc<AppState>,
    f: impl FnOnce(&Cx) -> R<Reply> + Send + 'static,
) -> Option<Reply> {
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        // one snapshot, rolled back when it goes
        let _snapshot = c.unchecked_transaction().ok()?;
        let (r, _, _) = run_in(&a, &c, &stations, f);
        match r {
            Ok(reply) => Some(reply),
            Err(Stop::Bad(m)) => Some(Reply::json(422, &json!({ "error": m }))),
            Err(Stop::Ask(m)) => Some(Reply::json(422, &json!({ "error": m, "confirm": true }))),
            // busy or anything unexpected: the TypeScript server words it
            Err(Stop::Forward | Stop::Busy) => None,
        }
    })
    .await
    .ok()?
}

/// A change.
pub async fn write(app: &Arc<AppState>, f: impl FnOnce(&Cx) -> R<Reply> + Send + 'static) -> Out {
    let budget = app
        .settings
        .var("W1GIV_WRITE_BUDGET_MS")
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(30));
    let started = std::time::Instant::now();
    let busy = || Out::Reply(Reply::json(503, &json!({ "error": BUSY })), false);
    let Ok(_held) = tokio::time::timeout(budget, WRITE_LOCK.lock()).await else {
        return busy();
    };
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let Some(stations) = a.stations() else {
            return Out::Forward;
        };
        let Some(c) = a.db.open_write() else {
            return Out::Forward;
        };
        let _ = c.busy_timeout(
            budget
                .saturating_sub(started.elapsed())
                .max(Duration::from_millis(1)),
        );
        if let Err(e) = c.execute_batch("BEGIN IMMEDIATE") {
            return if locked(&e.to_string()) {
                busy()
            } else {
                Out::Forward
            };
        }
        let (r, kick, files) = run_in(&a, &c, &stations, f);
        // nothing of it stays: the rows are rolled back and the files it wrote go
        let undo = || {
            let _ = c.execute_batch("ROLLBACK");
            remove(&files.written);
        };
        let refused = |m: String, confirm: bool| {
            undo();
            let mut v = json!({ "error": m });
            if confirm {
                v["confirm"] = json!(true);
            }
            Out::Reply(Reply::json(422, &v), false)
        };
        let reply = match r {
            Ok(reply) => reply,
            Err(Stop::Bad(m)) => return refused(m, false),
            Err(Stop::Ask(m)) => return refused(m, true),
            Err(stop) => {
                undo();
                return if matches!(stop, Stop::Busy) {
                    busy()
                } else {
                    Out::Forward
                };
            }
        };
        if c.execute_batch("COMMIT").is_err() {
            undo();
            return busy();
        }
        remove(&files.doomed);
        Out::Reply(reply, kick)
    })
    .await
    .unwrap_or_else(|_| {
        Out::Reply(
            Reply::json(
                500,
                &json!({ "error": "the request failed inside the server; see its log" }),
            ),
            false,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_handed_back() {
        let r: R<()> = guarded(|| panic!("boom"));
        assert!(matches!(r, Err(Stop::Forward)));
    }
}
