//! The nightly schedule, the catch-up after a restart, the retries after a network failure and the inbox timer:
//! `schedule`, `catchUp`, `retryLater`, `missedSync` and `watchInbox` of `src/server.ts`.

use super::inbox::{ByHand, InboxResult, process_inbox, process_inbox_with};
use super::job::{Outcome, is_running, run_sync};
use super::upload::{By, Waiting, only_capped, waiting_retry};
use super::{Cfg, now_ms};
use crate::log::{Log, qrz_from_of};
use crate::state::AppState;
use chrono::{DateTime, Datelike, Duration as CDuration, LocalResult, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// After a network failure (or LoTW busy) the sync runs again this long after the failed run: 1 h, then 3 h more.
pub const RETRY_DELAYS_MS: [i64; 2] = [3_600_000, 3 * 3_600_000];

/// How long after a start the server waits before a catch-up sync.
pub const CATCH_UP_DELAY_MS: i64 = 2 * 60_000;

fn zone(tz: Option<&str>) -> Option<Tz> {
    Some(w1giv_core::stations::date_zone(tz))
}

/// `new Date(y, m, d, h, mm, 0, 0)` in the zone: a time that does not exist (the clock jumped forward) moves ahead by
/// the jump, a time that exists twice is the first.
fn local_ms(tz: Option<&str>, y: i32, m: u32, d: i32, h: u32, mi: u32) -> i64 {
    // d may run past the month or below 1: count days from the 1st
    let base = NaiveDate::from_ymd_opt(y, m, 1).unwrap() + CDuration::days(i64::from(d) - 1);
    let naive = base.and_hms_opt(h, mi, 0).unwrap();
    match zone(tz) {
        Some(z) => match z.from_local_datetime(&naive) {
            LocalResult::Single(t) => t.timestamp_millis(),
            LocalResult::Ambiguous(a, _) => a.timestamp_millis(),
            LocalResult::None => z
                .from_local_datetime(&(naive + CDuration::hours(1)))
                .earliest()
                .map(|t| t.timestamp_millis())
                .unwrap_or_else(|| naive.and_utc().timestamp_millis()),
        },
        None => naive.and_utc().timestamp_millis(),
    }
}

/// (year, month, day) of a moment in the zone.
fn ymd(tz: Option<&str>, ms: i64) -> (i32, u32, i32) {
    let t = DateTime::<Utc>::from_timestamp_millis(ms).unwrap();
    match zone(tz) {
        Some(z) => {
            let l = t.with_timezone(&z);
            (l.year(), l.month(), l.day() as i32)
        }
        None => (t.year(), t.month(), t.day() as i32),
    }
}

fn hm(hhmm: &str) -> (u32, u32) {
    let mut it = hhmm.split(':').map(|x| x.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// `msUntil`: how long until the next HH:MM local time.
pub fn ms_until(hhmm: &str, now: i64, tz: Option<&str>) -> i64 {
    let (h, m) = hm(hhmm);
    let (y, mo, d) = ymd(tz, now);
    for add in 0..=2 {
        let next = local_ms(tz, y, mo, d + add, h, m);
        if next > now {
            return next - now;
        }
    }
    24 * 3_600_000
}

/// `lastSlot`: the most recent HH:MM local time at or before `now`.
pub fn last_slot(hhmm: &str, now: i64, tz: Option<&str>) -> i64 {
    let (h, m) = hm(hhmm);
    let (y, mo, d) = ymd(tz, now);
    for back in 0..=2 {
        let t = local_ms(tz, y, mo, d - back, h, m);
        if t <= now {
            return t;
        }
    }
    now - 24 * 3_600_000
}

#[derive(Debug, PartialEq, Eq)]
pub struct Missed {
    pub in_ms: i64,
    pub nightly: bool,
    pub attempt: i64,
}

/// `missedSync`. `last_started`: `sync.last`'s `started`; `retry`: `sync.retry`'s `at` and `attempt` (when a number).
pub fn missed_sync(
    sync_at: &str,
    last_started: Option<&str>,
    retry: Option<(Option<&str>, Option<i64>)>,
    now: i64,
    tz: Option<&str>,
) -> Option<Missed> {
    let last_at = last_started.and_then(w1giv_core::adif::iso_ms);
    // !(lastAt >= slot): also true when lastAt is NaN
    if !last_at.is_some_and(|l| l >= last_slot(sync_at, now, tz)) {
        return Some(Missed {
            in_ms: CATCH_UP_DELAY_MS,
            nightly: true,
            attempt: 0,
        });
    }
    if let Some((at, attempt)) = retry {
        let at = at.and_then(w1giv_core::adif::iso_ms);
        if let (Some(at), Some(attempt)) = (at, attempt) {
            return Some(Missed {
                in_ms: CATCH_UP_DELAY_MS.max(at - now),
                nightly: false,
                attempt,
            });
        }
    }
    None
}

/// `retryDelay`.
pub fn retry_delay(out: &Outcome, attempt: i64) -> Option<i64> {
    if attempt as usize >= RETRY_DELAYS_MS.len() {
        return None;
    }
    out.transient().then(|| RETRY_DELAYS_MS[attempt as usize])
}

fn state_json(log: &Log, k: &str) -> Option<Value> {
    crate::db::js_value(&log.get_state(k)?)
}

fn with_log<T>(app: &Arc<AppState>, f: impl FnOnce(&Log) -> T) -> Option<T> {
    let c = app.db.open_write()?;
    let stations = app.stations().unwrap_or_default();
    let tz = app.tz();
    let log = Log::new(
        &c,
        &stations,
        tz.as_deref(),
        now_ms(),
        qrz_from_of(app.settings.var("QRZ_FROM")),
    );
    Some(f(&log))
}

/// The run did not start because one is going on already.
fn lock_held(r: &Result<Outcome, String>) -> bool {
    matches!(r, Err(e) if e.contains("is running") || e.contains("already running") || e.starts_with("W1GIV_RUST_OWNS"))
}

/// A run of the schedule: the nightly one, or one nobody asked for by hand.
fn by(nightly: bool) -> By {
    if nightly { By::Nightly } else { By::Auto }
}

/// Run a sync that is due. One that meets a held lock (the command line, the other server) is tried again, not dropped.
fn run_when_free(app: &Arc<AppState>, qrz: bool) -> Result<Outcome, String> {
    let again = app
        .settings
        .var("W1GIV_CATCH_UP_MS")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(CATCH_UP_DELAY_MS as u64);
    loop {
        crate::owns::wait_while_held(app, "sync");
        let r = run_sync(app, None, by(qrz));
        if !lock_held(&r) {
            return r;
        }
        std::thread::sleep(Duration::from_millis(again));
    }
}

/// A sync the TypeScript server asked for (a certificate was just installed): run as soon as nothing keeps it.
pub fn queue_sync(app: &Arc<AppState>) {
    if app.sync_queued.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let r = run_when_free(&app, false);
        app.sync_queued.store(false, Ordering::SeqCst);
        log_failure("sync after certificate", &r);
        retry_waiting(&app, Some(&r));
    });
}

/// A sync by hand (or after a certificate) left contacts waiting: see that they go today.
pub fn retry_waiting(app: &Arc<AppState>, run: Option<&Result<Outcome, String>>) {
    // a run that lost its lock sets nothing over the winner's
    if !matches!(run, Some(Ok(Outcome::Lost(_)))) && waiting(app).is_some() {
        retry_later(app, None, 0);
    }
}

fn waiting(app: &Arc<AppState>) -> Option<Waiting> {
    with_log(app, waiting_retry).flatten()
}

/// `retryLater`: run the sync again, when it failed for a reason that fixes itself or contacts wait for LoTW to show
/// them. `out` is none for a run that is not part of a retry chain.
fn retry_later(app: &Arc<AppState>, out: Option<&Result<Outcome, String>>, attempt: i64) {
    // a run that lost its lock leaves the retry to the winner, and a stopping server to the next start
    if crate::locks::stopping() || matches!(out, Some(Ok(Outcome::Lost(_)))) {
        return;
    }
    // a failure to even start (a sync already running) is an Error too
    let failed = out.and_then(|out| match out {
        Ok(o) => retry_delay(o, attempt),
        Err(m) => retry_delay(&Outcome::Failed(m.clone()), attempt),
    });
    // one that could have gone already and did not is tried as often as a failure, no more
    let waits = waiting(app).filter(|w| !w.due || (attempt as usize) < RETRY_DELAYS_MS.len());
    // a newer retry makes an older one do nothing
    let my = app.retry_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(ms) = failed
        .into_iter()
        .chain(waits.as_ref().map(|w| w.in_ms))
        .min()
    else {
        app.retry_armed.store(false, Ordering::SeqCst);
        with_log(app, |l| {
            let _ = l.c.execute("DELETE FROM state WHERE k = 'sync.retry'", []);
        });
        return;
    };
    // waiting for its hour does not use up the tries
    let next = if failed.is_some() || waits.as_ref().is_some_and(|w| w.due) {
        attempt + 1
    } else {
        attempt
    };
    let at = w1giv_core::log::iso_from_ms(now_ms() + ms);
    let says = if failed.is_some() {
        let verb = if with_log(app, only_capped) == Some(true) {
            "looking"
        } else {
            "trying"
        };
        format!(
            "LoTW could not be reached; {verb} again at {} UTC (retry {next} of {})",
            &at[11..16],
            RETRY_DELAYS_MS.len()
        )
    } else {
        format!(
            "{} QSOs wait for LoTW to show them; syncing again at {} UTC",
            waits.as_ref().map_or(0, |w| w.count),
            &at[11..16]
        )
    };
    with_log(app, |l| {
        let _ = l.set_state(
            "sync.retry",
            &w1giv_core::jsutil::to_json(&json!({ "at": at, "attempt": next })).unwrap_or_default(),
        );
        let _ = l.event("sync", failed.is_none(), &says, None);
    });
    app.retry_armed.store(true, Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms as u64));
        if app.retry_gen.load(Ordering::SeqCst) != my {
            return;
        }
        let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let r = run_when_free(&app, false);
            log_failure("sync retry failed", &r);
            app.retry_armed.store(false, Ordering::SeqCst);
            retry_later(&app, Some(&r), next);
        }));
        if let Err(p) = round {
            eprintln!("the sync retry panicked: {}", super::job::panic_text(&*p));
        }
    });
}

/// `schedule`: the nightly run, and the one a restart made the server miss.
pub fn start_schedule(app: &Arc<AppState>) {
    let a = app.clone();
    std::thread::spawn(move || {
        loop {
            // a panic in one round must not end the schedule
            let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let cfg = Cfg::load(&a);
                std::thread::sleep(Duration::from_millis(ms_until(
                    &cfg.sync_at,
                    now_ms(),
                    a.tz().as_deref(),
                ) as u64));
                let r = run_when_free(&a, true);
                log_failure("nightly sync failed", &r);
                retry_later(&a, Some(&r), 0);
            }));
            if let Err(p) = round {
                eprintln!(
                    "the nightly round panicked: {}",
                    super::job::panic_text(&*p)
                );
                std::thread::sleep(Duration::from_secs(60));
            }
        }
    });
    catch_up(app);
}

fn log_failure(what: &str, r: &Result<Outcome, String>) {
    match r {
        Err(e) | Ok(Outcome::Failed(e)) | Ok(Outcome::Lost(Err(e))) => eprintln!("{what}: {e}"),
        _ => {}
    }
}

/// `catchUp`: at start, run the nightly sync this server missed, or the retry a restart dropped.
fn catch_up(app: &Arc<AppState>) {
    let cfg = Cfg::load(app);
    let g = |k: &str| app.settings.get(k).is_some();
    let configured = cfg.username.is_some()
        || !app.qrz_logbooks().is_empty()
        || g("CLUBLOG_TOKEN")
        || g("HAMQTH_API_KEY")
        || (g("HAMQTH_USERNAME") && g("HAMQTH_PASSWORD"))
        || g("WRL_API_KEY");
    if !configured {
        return;
    }
    let tz = app.tz();
    let snap = |app: &Arc<AppState>| {
        with_log(app, |l| {
            let last = state_json(l, "sync.last");
            let retry = state_json(l, "sync.retry");
            (
                l.get_state("sync.retry"),
                last.and_then(|v| v["started"].as_str().map(String::from)),
                retry.map(|v| (v["at"].as_str().map(String::from), v["attempt"].as_i64())),
            )
        })
    };
    let Some((retry_at_start, last, retry)) = snap(app) else {
        return;
    };
    let due = missed_sync(
        &cfg.sync_at,
        last.as_deref(),
        retry.as_ref().map(|(a, n)| (a.as_deref(), *n)),
        now_ms(),
        tz.as_deref(),
    );
    let Some(due) = due else { return };
    let at = w1giv_core::log::iso_from_ms(now_ms() + due.in_ms);
    println!(
        "{}",
        if due.nightly {
            format!(
                "the {} sync did not run since it was last due: running it at {} UTC",
                cfg.sync_at,
                &at[11..16]
            )
        } else {
            format!(
                "a LoTW retry was waiting when the server stopped: running it at {} UTC",
                &at[11..16]
            )
        }
    );
    let a = app.clone();
    // a sync that is running, here or in another process, is looked at again when it may be over, not tomorrow
    let fixed = a
        .settings
        .var("W1GIV_CATCH_UP_MS")
        .and_then(|v| v.parse::<i64>().ok());
    let (first, again) = (
        fixed.unwrap_or(due.in_ms),
        fixed.unwrap_or(CATCH_UP_DELAY_MS),
    );
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(first as u64));
        loop {
            crate::owns::wait_while_held(&a, "sync");
            if is_running(&a) {
                std::thread::sleep(Duration::from_millis(again as u64));
                continue;
            }
            // things may have moved on meanwhile: only what is still due
            let Some((retry_now, last, retry)) = snap(&a) else {
                return;
            };
            let still = missed_sync(
                &cfg.sync_at,
                last.as_deref(),
                retry.as_ref().map(|(x, n)| (x.as_deref(), *n)),
                now_ms(),
                a.tz().as_deref(),
            );
            let Some(still) = still else { return };
            if still.nightly != due.nightly || (!due.nightly && retry_now != retry_at_start) {
                return;
            }
            let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let r = run_sync(&a, None, by(due.nightly));
                log_failure("catch-up sync failed", &r);
                if lock_held(&r) {
                    return false;
                }
                retry_later(&a, Some(&r), due.attempt);
                true
            }));
            match round {
                Ok(true) => return,
                Ok(false) => std::thread::sleep(Duration::from_millis(again as u64)),
                Err(p) => {
                    eprintln!(
                        "the catch-up sync panicked: {}",
                        super::job::panic_text(&*p)
                    );
                    return;
                }
            }
        }
    });
}

/// The QSOs that waited for a certificate go up now, not at night.
fn sync_waiting(app: &Arc<AppState>, what: &str) {
    let r = run_sync(app, None, By::Auto);
    log_failure(what, &r);
    retry_waiting(app, Some(&r));
}

/// A certificate uploaded on the page: `place` puts the file in the inbox and gives its name, then the inbox is read,
/// with the watcher kept out so this request is the one that installs it. The name and what `processInbox` said.
/// `p12_password`: the one typed with a .p12.
pub fn install_now(
    app: &Arc<AppState>,
    p12_password: Option<String>,
    place: impl FnOnce() -> Result<String, String>,
) -> Result<(String, Vec<InboxResult>), String> {
    let cfg = Cfg::load(app);
    let _one = app.inbox.blocking_lock();
    let name = place()?;
    let by_hand = ByHand {
        file: name.clone(),
        p12_password,
    };
    let done = with_log(app, |l| {
        process_inbox_with(&cfg, l, Some(&by_hand)).map_err(|e| e.0)
    })
    .ok_or("the log cannot be opened")??;
    Ok((name, done))
}

/// As [`sync_waiting`], on a thread of its own.
pub fn sync_after_certificate(app: &Arc<AppState>) {
    let a = app.clone();
    std::thread::spawn(move || {
        if !is_running(&a) {
            sync_waiting(&a, "sync after certificate");
        }
    });
}

/// `watchInbox`: every 5 minutes install a certificate dropped in the inbox, then upload what was waiting for it.
pub fn start_inbox(app: &Arc<AppState>) {
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(inbox_first_ms(&a)));
        loop {
            crate::owns::wait_while_held(&a, "sync");
            let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let cfg = Cfg::load(&a);
                let done = {
                    let _one = a.inbox.blocking_lock();
                    with_log(&a, |l| process_inbox(&cfg, l))
                };
                match done {
                    Some(Ok(res)) => {
                        for r in &res {
                            println!("inbox: {}: {}", r.file, r.detail);
                        }
                        if res.iter().any(|r| r.ok) && !is_running(&a) {
                            sync_waiting(&a, "sync after the inbox");
                        }
                    }
                    Some(Err(e)) => eprintln!("inbox check failed: {e}"),
                    None => {}
                }
                // contacts another process left waiting (the command line, the other server) get their retry too
                if !a.retry_armed.load(Ordering::SeqCst) && waiting(&a).is_some_and(|w| !w.due) {
                    retry_waiting(&a, None);
                }
            }));
            if let Err(p) = round {
                eprintln!("the inbox check panicked: {}", super::job::panic_text(&*p));
            }
            std::thread::sleep(Duration::from_millis(inbox_every_ms(&a)));
        }
    });
}

/// 10 s after the start, then every 5 minutes (`W1GIV_INBOX_MS` shortens both, for tests).
fn inbox_first_ms(app: &AppState) -> u64 {
    app.settings
        .var("W1GIV_INBOX_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000)
}
fn inbox_every_ms(app: &AppState) -> u64 {
    app.settings
        .var("W1GIV_INBOX_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(300_000)
}

/// Start everything this server owns of the sync.
pub fn start(app: &Arc<AppState>) {
    start_schedule(app);
    start_inbox(app);
}

#[cfg(test)]
mod stored {
    use super::*;

    #[test]
    fn a_cut_emoji_does_not_hide_the_last_sync() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE state (k TEXT PRIMARY KEY, v TEXT NOT NULL)")
            .unwrap();
        let log = Log::new(&c, &[], None, 0, "2024-01-01".into());
        log.set_state(
            "sync.last",
            r#"{"started":"2025-01-01T00:00:00.000Z","error":"x\ud83c"}"#,
        )
        .unwrap();
        let v = state_json(&log, "sync.last").unwrap();
        assert_eq!(v["started"], "2025-01-01T00:00:00.000Z");
    }
}
