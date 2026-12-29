//! The sync locks in the `state` table (`src/locks.ts`): one row per lock, `lock.<name>`, shared with the TypeScript
//! server and its command line. The holder renews `beat` while it runs, and a row whose beat is 2 minutes old is dead.
//! A process number or host name says nothing across containers, so neither decides. A row without `beat` was written
//! by W1GIV 1.14.5 or older and is judged as it was then: held for a set time from `at`.

use crate::db;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::Duration;
use w1giv_core::adif::iso_ms;

/// How old a beat may be before the lock is dead.
pub const DEAD_MS: i64 = 2 * 60_000;

static BEAT_MS: AtomicU64 = AtomicU64::new(20_000);
static STOPPING: AtomicBool = AtomicBool::new(false);

/// How often a holder renews its beat (`W1GIV_LOCK_BEAT_MS`, for tests).
pub fn set_beat(v: Option<&str>) {
    if let Some(ms) = v
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|m| *m > 0)
    {
        BEAT_MS.store(ms, Ordering::SeqCst);
    }
}

/// The server is stopping: no new locked work starts.
pub fn stop_new_work() {
    STOPPING.store(true, Ordering::SeqCst);
}

pub fn stopping() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

fn real_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Whether this row still keeps others out. `now` is the caller's clock, for the rows without a beat.
pub fn live(row: &Value, stale_minutes: i64, now: i64) -> bool {
    let since = |k: &str| row.get(k).and_then(Value::as_str).and_then(iso_ms);
    if row.get("beat").is_some() {
        // a beat far ahead of this clock was written by no holder that still runs
        return since("beat").is_some_and(|t| (real_now() - t).abs() < DEAD_MS);
    }
    since("at").is_some_and(|t| now - t < stale_minutes * 60_000)
}

struct Held {
    id: String,
    /// True once stopped. The beat writes while holding it, so after [`stop`] no more beats are written.
    stopped: Arc<(Mutex<bool>, Condvar)>,
}

/// The locks this process holds, by (database file, lock name).
static HELD: LazyLock<Mutex<HashMap<(String, String), Held>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn held() -> std::sync::MutexGuard<'static, HashMap<(String, String), Held>> {
    HELD.lock().unwrap_or_else(|p| p.into_inner())
}

/// A new holder's id: unlike any other holder's, here or in another container.
pub fn new_id() -> String {
    use aes_gcm::aead::rand_core::RngCore;
    let mut b = [0u8; 16];
    aes_gcm::aead::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn row_id(v: &str) -> Option<String> {
    db::js_value(v)?.get("id")?.as_str().map(String::from)
}

enum Renewed {
    Yes,
    /// Somebody else's row: no more beats.
    Taken,
    /// The log could not be read or written just now: tried again soon.
    NotNow,
}

fn renew(c: &Connection, k: &str, id: &str) -> Renewed {
    let Some(cur) = db::get_state(c, k) else {
        return Renewed::NotNow;
    };
    if row_id(&cur).as_deref() != Some(id) {
        return Renewed::Taken;
    }
    let Some(Value::Object(mut row)) = db::js_value(&cur) else {
        return Renewed::Taken;
    };
    row.insert(
        "beat".into(),
        Value::String(w1giv_core::log::iso_from_ms(real_now())),
    );
    let new = w1giv_core::jsutil::to_json(&Value::Object(row)).unwrap_or_default();
    match c.execute(
        "UPDATE state SET v = ? WHERE k = ? AND v = ?",
        [&new, k, &cur],
    ) {
        Ok(_) => Renewed::Yes,
        Err(_) => Renewed::NotNow,
    }
}

/// One key for a database file, however its path is written (relative, or through a symlink).
fn key(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    std::fs::canonicalize(path)
        .map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned())
}

/// The id this process took the lock with, if it has not given it up.
pub fn held_id(path: &str, name: &str) -> Option<String> {
    held()
        .get(&(key(path), name.to_string()))
        .map(|h| h.id.clone())
}

/// Whether the row of a lock this process took is still its own; its beat is then renewed. Call it inside a
/// transaction, so that what follows the answer is written against the same row.
pub fn renew_mine(c: &Connection, name: &str) -> bool {
    let path = c.path().unwrap_or("").to_string();
    held_id(&path, name)
        .is_some_and(|id| matches!(renew(c, &format!("lock.{name}"), &id), Renewed::Yes))
}

/// Renew every beat held in this database, after a wait for it in which the beats could not be written.
pub fn renew_all(c: &Connection) {
    let path = key(c.path().unwrap_or(""));
    let mine: Vec<(String, String)> = held()
        .iter()
        .filter(|((p, _), _)| *p == path)
        .map(|((_, n), h)| (n.clone(), h.id.clone()))
        .collect();
    for (name, id) in mine {
        renew(c, &format!("lock.{name}"), &id);
    }
}

/// Renew this lock's beat until [`stop`]. A database in memory has no other users and gets no beats.
pub fn start(path: &str, name: &str, id: String) {
    let stopped = Arc::new((Mutex::new(false), Condvar::new()));
    let old = held().insert(
        (key(path), name.to_string()),
        Held {
            id: id.clone(),
            stopped: stopped.clone(),
        },
    );
    if let Some(old) = old {
        end(&old);
    }
    if path.is_empty() {
        return;
    }
    let (path, k) = (path.to_string(), format!("lock.{name}"));
    std::thread::spawn(move || {
        let (flag, wake) = &*stopped;
        let mut done = flag.lock().unwrap_or_else(|p| p.into_inner());
        // after a beat that could not be written: soon, so it is not left old once the log is free
        let mut again = false;
        while !*done {
            let beat = BEAT_MS.load(Ordering::SeqCst);
            let every = Duration::from_millis(if again { beat.min(1_000) } else { beat });
            let (g, waited) = wake
                .wait_timeout(done, every)
                .unwrap_or_else(|p| p.into_inner());
            done = g;
            if *done || !waited.timed_out() {
                continue;
            }
            let Ok(c) =
                Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            else {
                again = true;
                continue;
            };
            let _ = c.busy_timeout(Duration::from_secs(1));
            match renew(&c, &k, &id) {
                Renewed::Yes => again = false,
                Renewed::NotNow => again = true,
                Renewed::Taken => return,
            }
        }
    });
}

fn end(h: &Held) {
    *h.stopped.0.lock().unwrap_or_else(|p| p.into_inner()) = true;
    h.stopped.1.notify_all();
}

/// Stop renewing a lock; its holder's id, when this process took it.
pub fn stop(path: &str, name: &str) -> Option<String> {
    let h = held().remove(&(key(path), name.to_string()))?;
    end(&h);
    Some(h.id)
}

/// The locks being given up right now, by database file: no longer held, their row still there.
static LEAVING: Mutex<Vec<String>> = Mutex::new(vec![]);

fn leaving() -> std::sync::MutexGuard<'static, Vec<String>> {
    LEAVING.lock().unwrap_or_else(|p| p.into_inner())
}

struct Leaving(String);

impl Leaving {
    fn new(path: &str) -> Self {
        let path = key(path);
        leaving().push(path.clone());
        Self(path)
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        let mut l = leaving();
        if let Some(i) = l.iter().position(|p| *p == self.0) {
            l.swap_remove(i);
        }
    }
}

/// Whether this process holds any lock in this database, or is still taking the row of one away: a shutdown that did
/// not wait for that would leave a lock behind, and no sync for two minutes.
pub fn holds_any(path: &str) -> bool {
    let path = key(path);
    let held = held().keys().any(|(p, _)| *p == path);
    held || leaving().contains(&path)
}

/// Shutdown: give up what this process still holds in this database.
pub fn release(c: &Connection) -> Vec<String> {
    let path = key(c.path().unwrap_or(""));
    let names: Vec<String> = held()
        .keys()
        .filter(|(p, _)| *p == path)
        .map(|(_, n)| n.clone())
        .collect();
    let mut out = vec![];
    for name in names {
        let Some(id) = stop(&path, &name) else {
            continue;
        };
        let k = format!("lock.{name}");
        let Some(cur) = db::get_state(c, &k).filter(|v| row_id(v).as_deref() == Some(&*id)) else {
            continue;
        };
        if c.execute("DELETE FROM state WHERE k = ? AND v = ?", [&k, &cur])
            .is_ok_and(|n| n > 0)
        {
            out.push(name);
        }
    }
    out
}

/// At start: drop the locks whose holder has stopped beating. Rows without a beat are left to their age (and to the
/// TypeScript server, which knows its own processes).
pub fn clear_dead(c: &Connection) -> Vec<String> {
    let Ok(mut q) = c.prepare("SELECT k, v FROM state WHERE k LIKE 'lock.%'") else {
        return vec![];
    };
    let rows: Vec<(String, String)> = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map(|m| m.flatten().collect())
        .unwrap_or_default();
    let mut out = vec![];
    for (k, v) in rows {
        // a row nobody can read holds nothing (as in `src/locks.ts`)
        let dead = db::js_value(&v)
            .filter(Value::is_object)
            .is_none_or(|row| row.get("beat").is_some() && !live(&row, 120, real_now()));
        if dead
            && c.execute("DELETE FROM state WHERE k = ? AND v = ?", [&k, &v])
                .is_ok_and(|n| n > 0)
        {
            out.push(k[5..].to_string());
        }
    }
    out
}

/// How often, and how long apart, `give_up` tries a log that is busy.
const UNLOCK_TRIES: u32 = 240;
const UNLOCK_WAIT_MS: u64 = 500;

/// Give up a lock this process took. Without that there is nothing to give up: a row there is somebody else's.
pub fn give_up(c: &Connection, name: &str) {
    let k = format!("lock.{name}");
    let _leaving = Leaving::new(c.path().unwrap_or(""));
    // no more beats from here on, so the row holds still while it is removed
    let Some(id) = stop(c.path().unwrap_or(""), name) else {
        return;
    };
    // the log can be busy at this very moment: a lock left behind would stop every sync for two minutes, so a busy or
    // locked answer is tried again (the TypeScript tries every half second until it is let through)
    for _ in 0..UNLOCK_TRIES {
        let cur: rusqlite::Result<String> =
            c.query_row("SELECT v FROM state WHERE k = ?", [&k], |r| r.get(0));
        let cur = match cur {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => return,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(UNLOCK_WAIT_MS));
                continue;
            }
        };
        if row_id(&cur).as_deref() != Some(&*id) {
            return;
        }
        match c.execute("DELETE FROM state WHERE k = ? AND v = ?", [&k, &cur]) {
            Ok(_) => return,
            Err(e) => {
                let m = e.to_string().to_lowercase();
                if !(m.contains("locked") || m.contains("busy")) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(UNLOCK_WAIT_MS));
            }
        }
    }
}

/// A lock that is given up when this goes out of scope, by the end of the work or by a panic in it.
#[must_use]
pub struct Guard<'a> {
    c: &'a Connection,
    name: &'static str,
}

impl<'a> Guard<'a> {
    /// Around a lock `Log::try_lock` has just taken.
    pub fn new(c: &'a Connection, name: &'static str) -> Self {
        Guard { c, name }
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        // a panic can unwind past a `BEGIN IMMEDIATE`; the unlock must not sit inside it
        if std::thread::panicking() && !self.c.is_autocommit() {
            let _ = self.c.execute_batch("ROLLBACK");
        }
        give_up(self.c, self.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let c = Connection::open(dir.path().join("t.sqlite")).unwrap();
        c.execute_batch("CREATE TABLE state (k TEXT PRIMARY KEY, v TEXT NOT NULL)")
            .unwrap();
        (dir, c)
    }

    fn put(c: &Connection, k: &str, v: &str) {
        c.execute("INSERT OR REPLACE INTO state VALUES (?, ?)", [k, v])
            .unwrap();
    }

    fn has(c: &Connection, k: &str) -> bool {
        db::get_state(c, k).is_some()
    }

    #[test]
    fn a_beat_far_ahead_is_dead() {
        let at = |ms: i64| json!({ "beat": w1giv_core::log::iso_from_ms(real_now() + ms) });
        assert!(live(&at(60_000), 120, 0));
        assert!(!live(&at(3_600_000), 120, 0));
    }

    #[test]
    fn giving_up_a_lock_never_taken_deletes_nothing() {
        let (_dir, c) = file();
        put(&c, "lock.sync", r#"{"id":"theirs"}"#);
        give_up(&c, "sync");
        assert!(has(&c, "lock.sync"));
    }

    #[test]
    fn an_unreadable_row_is_cleared_at_the_start() {
        let (_dir, c) = file();
        put(&c, "lock.sync", "{oops");
        put(&c, "lock.qrz", "null");
        assert_eq!(clear_dead(&c).len(), 2);
    }

    #[test]
    fn a_panic_gives_the_lock_up() {
        let (_dir, c) = file();
        let path = c.path().unwrap().to_string();
        put(&c, "lock.wrl", r#"{"id":"mine"}"#);
        start(&path, "wrl", "mine".into());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _lock = Guard::new(&c, "wrl");
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            panic!("as a panic inside a run");
        }));
        assert!(r.is_err() && c.is_autocommit());
        assert!(!has(&c, "lock.wrl") && !holds_any(&path));
    }

    #[test]
    fn a_lock_counts_as_held_until_its_row_is_gone() {
        let (_dir, c) = file();
        let path = c.path().unwrap().to_string();
        put(&c, "lock.sync", r#"{"id":"mine"}"#);
        start(&path, "sync", "mine".into());
        let busy = Connection::open(&path).unwrap();
        busy.execute_batch("BEGIN IMMEDIATE").unwrap();
        let ending = std::thread::spawn(move || {
            give_up(&c, "sync");
            c
        });
        while held().keys().any(|(p, _)| *p == key(&path)) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(has(&busy, "lock.sync") && holds_any(&path));
        busy.execute_batch("ROLLBACK").unwrap();
        let c = ending.join().unwrap();
        assert!(!has(&c, "lock.sync") && !holds_any(&path));
    }

    #[test]
    fn one_key_however_the_path_is_written() {
        let (dir, c) = file();
        let link = dir.path().join("link.sqlite");
        std::os::unix::fs::symlink(c.path().unwrap(), &link).unwrap();
        start(c.path().unwrap(), "qrz", "mine".into());
        assert!(holds_any(&link.to_string_lossy()));
        stop(&link.to_string_lossy(), "qrz");
        assert!(!holds_any(c.path().unwrap()));
    }
}
