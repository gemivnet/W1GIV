//! What the Digital page reads from the log to advise the operator (`src/features/digital/`), and the database half of
//! what the WSJT-X link writes: decodes, saved messages, our transmissions, contacts held for review and contacts the
//! log could not take yet. The pure sums are in `w1giv_core::digital`.
//!
//! Nothing here starts anything: no timer, no thread, no socket. What needs the live WSJT-X link takes it as plain
//! values ([`view::View`]); the hub (written later) calls these functions, from a blocking thread, and calls
//! [`record::tick`] about once a second and [`record::flush`] when it stops.
//!
//! Writes go inside `WRITE_LOCK` and one `BEGIN IMMEDIATE`, wait 40 ms at most for another program, and what cannot
//! be written is kept (decodes and messages, 20,000 at most) or worked out again the next time (tries and chances come
//! from `perf_tx`).
//!
//! A QSO WSJT-X logged is sent only once. For the hub (`logAdif`, `retryKept`, `got73` of `wsjtx.ts`), in this order:
//! [`pending::stamp`], then [`pending::log_or_hold`] (or [`kept::await_73`] while their 73 is awaited). Neither can
//! lose the QSO: what the log does not take is kept in [`unlogged`]. Every 2 s while [`unlogged::waiting`], call
//! [`kept::retry_kept`], which asks the hub who has signed off. Their 73 heard: [`kept::got_73`]. Logged by hand:
//! [`kept::drop_await`] first.

pub mod actions;
pub mod advice;
pub mod awards;
pub mod bands;
pub mod chance;
pub mod forest;
pub mod hears;
pub mod kept;
pub mod lotw;
pub mod messages;
pub mod pending;
pub mod power;
pub mod record;
pub mod strip;
pub mod tries;
pub mod unlogged;
pub mod view;

use crate::log::LogError;
use crate::routes::write::WRITE_LOCK;
use crate::state::AppState;
use rusqlite::{Connection, Row, types::ValueRef};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use w1giv_core::config::Station;
use w1giv_core::stations::{live_station, local_day_ms};

/// Why a question could not be answered. Stored text that does not parse is never read as a default.
#[derive(Debug, thiserror::Error)]
pub enum Fail {
    #[error("{0}")]
    Sql(#[from] rusqlite::Error),
    #[error("{0}")]
    Unreadable(String),
}

impl Fail {
    pub fn is_busy(&self) -> bool {
        let m = self.to_string();
        m.contains("database is locked") || m.contains("database table is locked")
    }

    /// The log takes no write at all: the disk is full, or cannot be read or written, or the file cannot be opened
    /// (`isFull` in `src/dbsafe.ts`, and SQLITE_CANTOPEN). What waited to be written still waits.
    pub fn is_unwritable(&self) -> bool {
        use rusqlite::ErrorCode::{CannotOpen, DiskFull, ReadOnly, SystemIoFailure};
        matches!(self, Fail::Sql(rusqlite::Error::SqliteFailure(e, _))
            if matches!(e.code, ReadOnly | SystemIoFailure | DiskFull | CannotOpen))
    }
}

impl From<crate::db::CorruptJson> for Fail {
    fn from(e: crate::db::CorruptJson) -> Self {
        Fail::Unreadable(e.to_string())
    }
}

impl From<LogError> for Fail {
    fn from(e: LogError) -> Self {
        Fail::Unreadable(e.message())
    }
}

pub type R<T> = Result<T, Fail>;

/// What is kept in memory between questions, as the TypeScript server keeps it per log.
#[derive(Default)]
pub struct State {
    pub(crate) kept: Mutex<HashMap<String, (i64, advice::Kept)>>,
    pub(crate) need: Mutex<Option<Arc<awards::Need>>>,
    pub(crate) places: Mutex<awards::PlaceCache>,
    pub(crate) evidence: Mutex<Option<hears::Cached>>,
    pub(crate) lotw: Mutex<lotw::Memo>,
    pub(crate) grids: Mutex<messages::Grids>,
    pub(crate) model: Mutex<Option<Arc<chance::Model>>>,
    pub(crate) forest: Mutex<Option<Arc<forest::Grown>>>,
    pub(crate) new_ones: Mutex<Option<(String, i64)>>,
    /// Text searches of the last 2 s (`offload`).
    pub(crate) searches: crate::routes::perf::Kept,
    /// Reviews, as the TypeScript server keeps them for 30 s.
    pub(crate) reviews: Mutex<HashMap<String, (i64, serde_json::Value)>>,
    pub(crate) tried: Mutex<HashMap<String, i64>>,
    pub(crate) discarded: Mutex<HashMap<String, i64>>,
    pub(crate) recorder: Mutex<record::Waiting>,
    /// One flush at a time.
    pub(crate) flushing: Mutex<()>,
    /// One [`unlogged::drain`] at a time.
    pub(crate) draining: Mutex<()>,
    pub(crate) unlogged: Mutex<unlogged::Kept>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One question: the log, the station profiles and the moment it is asked.
pub struct Ctx<'a> {
    pub app: &'a AppState,
    pub c: &'a Connection,
    pub stations: &'a [Station],
    pub now: i64,
}

impl Ctx<'_> {
    pub(crate) fn state(&self) -> &State {
        &self.app.digital
    }

    pub(crate) fn today(&self) -> String {
        local_day_ms(self.now, self.app.tz().as_deref()).unwrap_or_default()
    }

    pub(crate) fn live(&self) -> Option<&Station> {
        live_station(self.stations, &self.today())
    }

    pub(crate) fn get_state(&self, k: &str) -> Option<String> {
        crate::db::get_state(self.c, k)
    }

    /// `callOf`: the call WSJT-X is set to, else the live station's.
    pub fn call_of(&self, inst: Option<&view::Instance>) -> String {
        inst.and_then(|i| i.status.as_ref())
            .map(|s| s.de_call.as_str())
            .filter(|c| !c.is_empty())
            .or_else(|| {
                self.live()
                    .map(|s| s.callsign.as_str())
                    .filter(|c| !c.is_empty())
            })
            .unwrap_or("")
            .to_uppercase()
    }
}

/// Run `f` with a connection and the station profiles.
pub fn with_log<T>(app: &AppState, now: i64, f: impl FnOnce(&Ctx) -> R<T>) -> R<T> {
    let stations = app
        .stations()
        .ok_or_else(|| Fail::Unreadable("the station profiles cannot be read".into()))?;
    let c = app
        .db
        .ready()
        .ok_or_else(|| Fail::Unreadable("the log cannot be opened".into()))?;
    f(&Ctx {
        app,
        c: &c,
        stations: &stations,
        now,
    })
}

/// How long a write waits for this server's other writes before it is left for the next time.
const LOCK_WAIT: Duration = Duration::from_millis(500);
/// `SERVER_BUSY_MS`: how long it waits for another program.
const BUSY_WAIT: Duration = Duration::from_millis(40);

/// Longer waits than the two above, for a test that compares both servers on a loaded machine (`W1GIV_LOG_BUSY_MS`):
/// a write that gives up takes another road than the TypeScript's, which has one connection and no rival in itself.
fn patience(app: &AppState, usual: Duration) -> Duration {
    app.settings
        .var("W1GIV_LOG_BUSY_MS")
        .and_then(|v| v.parse().ok())
        .map_or(usual, Duration::from_millis)
}

/// The connection of one write, which waits [`BUSY_WAIT`] for another program.
fn writer(app: &AppState) -> R<Option<Connection>> {
    let Some(c) = app.db.open_write() else {
        return Ok(None);
    };
    c.busy_timeout(patience(app, BUSY_WAIT))?;
    Ok(Some(c))
}

/// One short write: `WRITE_LOCK`, `BEGIN IMMEDIATE`, `f`, `COMMIT`. `Ok(None)`: the log is busy, nothing was written.
/// Call from a blocking thread only.
pub(crate) fn write<T>(app: &AppState, f: impl FnOnce(&Connection) -> R<T>) -> R<Option<T>> {
    let started = Instant::now();
    let _held = loop {
        match WRITE_LOCK.try_lock() {
            Ok(g) => break g,
            Err(_) if started.elapsed() < patience(app, LOCK_WAIT) => {
                std::thread::sleep(Duration::from_millis(2))
            }
            Err(_) => return Ok(None),
        }
    };
    let Some(c) = writer(app)? else {
        return Ok(None);
    };
    let run = || -> R<T> {
        c.execute_batch("BEGIN IMMEDIATE")?;
        let v = f(&c)?;
        c.execute_batch("COMMIT")?;
        Ok(v)
    };
    match run() {
        Ok(v) => Ok(Some(v)),
        // closing the connection rolls back
        Err(e) if e.is_busy() => Ok(None),
        Err(e) => Err(e),
    }
}

/// [`write`], tried again until `until` while the log is busy.
pub(crate) fn write_until<T>(
    app: &AppState,
    until: Instant,
    f: impl Fn(&Connection) -> R<T>,
) -> R<Option<T>> {
    loop {
        match write(app, &f)? {
            Some(v) => return Ok(Some(v)),
            None if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            None => return Ok(None),
        }
    }
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A column as JavaScript reads a number; None for NULL. Text in a number column is unreadable.
pub(crate) fn number(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<f64>> {
    Ok(match r.get_ref(i)? {
        ValueRef::Null => None,
        ValueRef::Integer(v) => Some(v as f64),
        ValueRef::Real(v) => Some(v),
        _ => {
            return Err(rusqlite::Error::InvalidColumnType(
                i,
                "a number".into(),
                rusqlite::types::Type::Text,
            ));
        }
    })
}

pub(crate) fn int(r: &Row<'_>, i: usize) -> rusqlite::Result<i64> {
    Ok(number(r, i)?.unwrap_or(0.0) as i64)
}

/// A column as text; NULL is empty.
pub(crate) fn text(r: &Row<'_>, i: usize) -> rusqlite::Result<String> {
    Ok(crate::db::text(r.get_ref(i)?).unwrap_or_default())
}

pub(crate) fn maybe_text(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<String>> {
    Ok(crate::db::text(r.get_ref(i)?))
}

/// Every row of a query.
pub(crate) fn rows<T>(
    c: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    f: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> R<Vec<T>> {
    let mut st = c.prepare_cached(sql)?;
    let r = st
        .query_map(args, f)?
        .collect::<rusqlite::Result<Vec<T>>>()?;
    Ok(r)
}

/// The first row, if any.
pub(crate) fn row<T>(
    c: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    f: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
) -> R<Option<T>> {
    use rusqlite::OptionalExtension;
    Ok(c.prepare_cached(sql)?.query_row(args, f).optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_waits_40_ms_for_another_program_and_not_the_30_s_of_a_change() {
        let dir = std::env::temp_dir().join(format!("w1giv-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = [("W1GIV_DATA", dir.to_str().unwrap())]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let app = AppState::new(&crate::Options {
            env,
            ts_url: "http://127.0.0.1:9".into(),
            app_root: dir.clone(),
        });
        Connection::open(&app.db.path)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA user_version = {}",
                crate::schema::SCHEMA_VERSION
            ))
            .unwrap();
        let waits = write(&app, |c| {
            Ok(c.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))?)
        });
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(waits.unwrap(), Some(40));
    }

    #[test]
    fn only_a_log_that_takes_nothing_is_unwritable() {
        let of = |code| {
            Fail::Sql(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None,
            ))
        };
        use rusqlite::ffi::*;
        for code in [
            SQLITE_FULL,
            SQLITE_IOERR,
            SQLITE_IOERR_WRITE,
            SQLITE_READONLY,
            SQLITE_CANTOPEN,
        ] {
            assert!(of(code).is_unwritable(), "{code}");
        }
        for code in [SQLITE_CONSTRAINT, SQLITE_ERROR, SQLITE_BUSY] {
            assert!(!of(code).is_unwritable(), "{code}");
        }
    }
}
