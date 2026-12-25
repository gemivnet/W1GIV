//! Nothing the Digital page's side was told is lost: a log that takes no write, a row it refuses, a QSO it cannot take,
//! a crash before the kept file is rewritten, a kept file that cannot be read, and the contacts that wait for a 73.
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use w1giv_core::wsjtx::Instance;
use w1giv_core::wsjtx::types::Caller;
use w1giv_server::digital::{kept, pending, record, unlogged};

#[path = "support/digital_log.rs"]
mod digital_log;
use digital_log::*;

/// WSJT-X with these messages to us, on 20 m.
fn heard(said: &[(&str, &str)]) -> Instance {
    let mut i = Instance::new("WSJT-X", "127.0.0.1", 2237, 0.0);
    for (message, call) in said {
        let c = Caller {
            call: call.to_string(),
            band: "20M".into(),
            at: 0.0,
            utc: String::new(),
            snr: -5,
            message: message.to_string(),
        };
        i.addressed.insert(format!("{call}|20M"), c);
    }
    i
}

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

fn chmod(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn rx(at: i64) -> record::Rx {
    record::Rx {
        at: at as f64,
        band: "20m".into(),
        freq: 14_075_000.0,
        mode: "FT8".into(),
        call: "K1ABC".into(),
        grid: None,
        snr: -10.0,
        dt: 0.1,
    }
}

fn tx(start: i64) -> record::Tx {
    record::Tx {
        start: start as f64,
        end: (start + 12_640) as f64,
        band: "20m".into(),
        freq: 14_075_000.0,
        mode: "FT8".into(),
        msg: "K1ABC N0CALL DM79".into(),
        watts: None,
        fwd: None,
        swr: None,
        swr_peak: None,
        alc: None,
    }
}

fn keeping(call: &str, hold: Option<&str>) -> unlogged::Unlogged {
    unlogged::Unlogged {
        rec: rec(call),
        instance: "WSJT-X".into(),
        hold: hold.map(str::to_string),
        await73: false,
    }
}

/// The hub when no station has signed off.
fn nobody(_: &str, _: &str, _: &str) -> bool {
    false
}

fn one<T: rusqlite::types::FromSql>(log: &Log, sql: &str) -> T {
    log.open().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn a_log_that_takes_no_write_keeps_every_waiting_row_in_order() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("unwritable", &[]);
    let app = &log.app;
    let open = log.open(); // -wal and -shm stay
    let _: i64 = open
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
        .unwrap();
    chmod(&app.db.path, 0o444);
    for i in 0..5 {
        record::record_rx(app, rx(1000 + i));
    }
    record::record_tx(app, tx(5_000_000));
    record::flush(app);
    record::flush(app);
    assert_eq!(record::waiting(app), (0, 6));
    for i in 5..record::KEEP_WAITING as i64 {
        record::record_rx(app, rx(1000 + i));
    }
    record::flush(app);
    assert_eq!(
        record::waiting(app),
        (0, record::KEEP_WAITING),
        "the oldest"
    );
    drop(open);
    chmod(&app.db.path, 0o644);
    record::flush(app);
    assert_eq!(record::waiting(app), (0, 0));
    assert_eq!(log.count("perf_tx"), 1);
    assert_eq!(log.count("perf_rx"), record::KEEP_WAITING as i64 - 1);
    assert_eq!(one::<i64>(&log, "SELECT MIN(at) FROM perf_rx"), 1001);
}

#[test]
fn a_row_the_log_refuses_goes_alone() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("refused", &[]);
    let app = &log.app;
    let held = log.hold();
    record::record_rx(app, rx(1));
    let mut bad = tx(2_000_000);
    bad.freq = f64::NAN; // NULL in a column that may not be
    record::record_tx(app, bad);
    record::record_rx(app, rx(2));
    record::record_tx(app, tx(3_000_000));
    drop(held);
    record::flush(app);
    assert_eq!(record::waiting(app), (0, 0));
    assert_eq!((log.count("perf_rx"), log.count("perf_tx")), (2, 1));
}

/// A trigger that answers as a log held by another program does, at one row of the second transaction.
#[test]
fn a_flush_stops_at_the_first_busy_answer_and_what_it_had_in_hand_still_waits() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("midway", &[]);
    let app = &log.app;
    log.sql(
        "CREATE TRIGGER busy BEFORE INSERT ON perf_rx WHEN NEW.at = 1500 BEGIN SELECT RAISE(ABORT, 'database is locked'); END",
    );
    for i in 0..2500 {
        record::record_rx(app, rx(i));
    }
    record::flush(app);
    assert_eq!(log.count("perf_rx"), 1000);
    assert_eq!(record::waiting(app), (0, 1500));
    log.sql("DROP TRIGGER busy");
    record::flush(app);
    assert_eq!(log.count("perf_rx"), 2500);
    assert_eq!(record::waiting(app), (0, 0));
}

#[test]
fn a_qso_the_log_cannot_take_for_any_reason_is_kept() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("anyreason", &[]);
    let app = &log.app;
    log.sql("ALTER TABLE qsos RENAME TO away");
    let out = pending::log_or_hold(app, now(), &rec("K1ABC"), "WSJT-X", None, "unheard");
    assert!(out.id.is_none() && out.pending.is_none(), "{out:?}");
    let file = unlogged::files(&app.db.path)[0].clone();
    assert_eq!(out.kept.unwrap().file, Some(file.clone()));
    let why = out.error.unwrap();
    assert!(
        why.starts_with("Your QSO with K1ABC could not be saved: "),
        "{why}"
    );
    log.sql("ALTER TABLE away RENAME TO qsos; ALTER TABLE wsjtx_pending RENAME TO gone");
    let out = pending::log_or_hold(app, now(), &rec("K2DEF"), "WSJT-X", Some("wait"), "await73");
    assert!(out.kept.is_some(), "{out:?}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("<APP_W1GIV_HOLD:4>wait <APP_W1GIV_KIND:7>await73"),
        "{text}"
    );
    log.sql("ALTER TABLE gone RENAME TO wsjtx_pending");
    // after a restart it still waits for its 73
    let again = log.again();
    assert_eq!(kept::retry_kept(&again, now(), nobody).len(), 2);
    assert_eq!(log.count("qsos"), 1);
    assert_eq!(
        one::<String>(&log, "SELECT kind FROM wsjtx_pending WHERE call = 'K2DEF'"),
        "await73"
    );
    assert!(!file.exists());
}

#[test]
fn what_cannot_be_read_for_the_stamps_does_not_stop_the_logging() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("stamps", &[]);
    let app = &log.app;
    log.sql("ALTER TABLE digital_messages RENAME TO away");
    let mut r = rec("K1ABC");
    pending::stamp(app, now(), &mut r);
    let out = pending::log_or_hold(app, now(), &r, "WSJT-X", None, "unheard");
    assert!(out.created, "{out:?}");
}

#[test]
fn a_crash_before_the_file_is_rewritten_does_not_hold_it_twice() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("twice", &[]);
    let file = unlogged::files(&log.app.db.path)[0].clone();
    let mut u = keeping("K1HLD", Some("why"));
    // the file leaves this out
    u.rec.insert("COMMENT".into(), String::new());
    unlogged::keep(&log.app, &log.app.db.path, u);
    let saved = std::fs::read(&file).unwrap();
    assert_eq!(kept::retry_kept(&log.app, now(), nobody).len(), 1);
    assert_eq!(log.count("wsjtx_pending"), 1);
    std::fs::write(&file, &saved).unwrap();
    // the fields in another order
    log.sql(
        "UPDATE wsjtx_pending SET adif = json_set(json_remove(adif, '$.CALL'), '$.CALL', 'K1HLD')",
    );
    let again = log.again();
    let stored = kept::retry_kept(&again, now(), nobody);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].held.error.as_deref(), Some("why"));
    assert_eq!(log.count("wsjtx_pending"), 1);
    assert!(!file.exists());
}

#[test]
fn a_kept_file_that_cannot_be_read_is_left_alone_and_read_later() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("unread", &[]);
    let files = unlogged::files(&log.app.db.path);
    unlogged::keep(&log.app, &log.app.db.path, keeping("K1OLD", None));
    let old = std::fs::read(&files[0]).unwrap();
    chmod(&files[0], 0);
    let app = log.again();
    let db = &app.db.path;
    assert_eq!(
        unlogged::keep(&app, db, keeping("K1NEW", None)),
        Some(files[1].clone())
    );
    unlogged::keep(&app, db, keeping("K2NEW", None));
    // one goes in and one does not: the file that was not read is not written over with what is left
    let mut left = 1;
    assert_eq!(
        unlogged::drain(&app, db, |_| {
            left -= 1;
            left >= 0
        }),
        1
    );
    chmod(&files[0], 0o600);
    assert_eq!(std::fs::read(&files[0]).unwrap(), old);
    chmod(&files[0], 0);
    assert_eq!(unlogged::drain(&app, db, |_| true), 1);
    assert!(files[0].exists(), "nor removed");
    assert!(unlogged::waiting(&app, db), "still to be read");
    assert_eq!(unlogged::count(&app, db), 0);
    chmod(&files[0], 0o600);
    let mut seen = vec![];
    unlogged::drain(&app, db, |u| {
        seen.push(u.rec["CALL"].clone());
        true
    });
    assert_eq!(seen, ["K1OLD"]);
    assert!(!files[0].exists() && !unlogged::waiting(&app, db));
}

#[test]
fn keeping_and_counting_do_not_wait_for_a_drain_and_nothing_added_is_lost() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("meanwhile", &[]);
    let app = &log.app;
    let db = &app.db.path;
    unlogged::keep(app, db, keeping("K1ABC", None));
    let mut seen = vec![];
    let done = unlogged::drain(app, db, |u| {
        seen.push(u.rec["CALL"].clone());
        if seen.len() > 1 {
            return false;
        }
        let other = app.clone();
        let (send, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            unlogged::keep(&other, &other.db.path, keeping("K2DEF", None));
            let n = unlogged::count(&other, &other.db.path);
            let nested = unlogged::drain(&other, &other.db.path, |_| true);
            let _ = send.send((n, nested));
        });
        // only a guard against hanging: a lock held over `put` never answers
        let answer = got.recv_timeout(std::time::Duration::from_secs(120));
        assert_eq!(answer, Ok((2, 0)));
        true
    });
    assert_eq!(
        (done, seen),
        (1, vec!["K1ABC".to_string(), "K2DEF".to_string()])
    );
    let text = std::fs::read_to_string(&unlogged::files(db)[0]).unwrap();
    assert!(text.contains("K2DEF") && !text.contains("K1ABC"), "{text}");
}

#[test]
fn a_contact_in_the_kept_files_twice_is_tried_once() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("dupes", &[]);
    let files = unlogged::files(&log.app.db.path);
    unlogged::keep(&log.app, &log.app.db.path, keeping("K1ABC", None));
    let text = std::fs::read(&files[0]).unwrap();
    std::fs::write(&files[0], [text.clone(), text.clone()].concat()).unwrap();
    std::fs::write(&files[1], &text).unwrap();
    let app = log.again();
    assert_eq!(unlogged::count(&app, &app.db.path), 1);
}

fn waiting_row(log: &Log, adif: &str) {
    log.open()
        .execute(
            "INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES (?, 'WSJT-X', 'K1ABC', ?, 'r', 'await73')",
            [w1giv_core::log::iso_from_ms(now() - 1000), adif.to_string()],
        )
        .unwrap();
}

#[test]
fn a_newer_copy_replaces_the_waiting_one_only_once_it_is_stored() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("await", &[]);
    let app = &log.app;
    waiting_row(&log, "not json");
    waiting_row(&log, &w1giv_core::jsutil::to_json(&rec("K1ABC")).unwrap());
    let ids = || -> String { one(&log, "SELECT group_concat(id) FROM wsjtx_pending") };
    let found = kept::awaiting(&log.open(), "K1ABC", "20M", now(), 600_000).unwrap();
    assert_eq!(
        found,
        [(2, "FT8".to_string())],
        "the damaged one is passed over"
    );

    log.sql(
        "CREATE TRIGGER no BEFORE INSERT ON wsjtx_pending BEGIN SELECT RAISE(ABORT, 'no'); END",
    );
    let out = kept::await_73(app, now(), &rec("K1ABC"), "WSJT-X");
    assert!(out.kept.is_some(), "{out:?}");
    assert_eq!(ids(), "1,2", "the older copy stays");
    log.sql("DROP TRIGGER no");

    let out = kept::await_73(app, now(), &rec("K1ABC"), "WSJT-X");
    assert_eq!(out.pending, Some(3));
    assert_eq!(out.error.as_deref(), Some("K1ABC has not sent 73 yet."));
    assert_eq!(ids(), "1,3");

    assert_eq!(
        kept::got_73(app, now(), "K1ABC", "20m"),
        [(
            "FT8".to_string(),
            Some(one::<i64>(&log, "SELECT id FROM qsos"))
        )]
    );
    assert_eq!(ids(), "1");

    waiting_row(&log, &w1giv_core::jsutil::to_json(&rec("K1ABC")).unwrap());
    kept::drop_await(app, now(), "K1ABC", "20m");
    assert_eq!(ids(), "1");
}

#[test]
fn a_kept_contact_whose_73_came_meanwhile_is_logged() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("signedoff", &[]);
    let app = &log.app;
    let held = log.hold();
    let out = kept::await_73(app, now(), &rec("K1ABC"), "WSJT-X");
    assert!(out.kept.is_some(), "{out:?}");
    // held for another reason: their 73 changes nothing about that
    unlogged::keep(app, &app.db.path, keeping("K2DEF", Some("check it")));
    drop(held);
    let inst = heard(&[
        (" n0call k1abc rr73 ", "K1ABC"),
        ("N0CALL K2DEF 73", "K2DEF"),
    ]);
    let stored = kept::retry_kept(app, now(), |id, call, band| {
        id == inst.id && kept::signed_off(&inst, call, band)
    });
    assert_eq!(stored.len(), 2);
    assert!(stored[0].held.created, "{stored:?}");
    assert!(stored[1].held.pending.is_some(), "{stored:?}");
    assert_eq!((log.count("qsos"), log.count("wsjtx_pending")), (1, 1));
}

#[test]
fn only_a_final_word_on_that_band_signs_a_station_off() {
    let inst = |message: &str| heard(&[(message, "<K1ABC>")]);
    for last in ["RR73", "RRR", "73"] {
        assert!(kept::signed_off(
            &inst(&format!("N0CALL K1ABC {last}")),
            "k1abc",
            "20m"
        ));
    }
    assert!(!kept::signed_off(
        &inst("N0CALL K1ABC R-09"),
        "K1ABC",
        "20M"
    ));
    assert!(!kept::signed_off(&inst("N0CALL K1ABC 73"), "K1ABC", "40M"));
    assert!(!kept::signed_off(&inst("N0CALL K1ABC 73"), "K2DEF", "20M"));
}
