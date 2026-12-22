//! The rules of what is logged without being asked, one by one and on their edges: a contact WSJT-X did not log, a held
//! one tried again, what counts as logged, and when a try is judged. Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on
//! purpose.

use w1giv_core::digital::strip::Exchange;
use w1giv_server::digital::strip::{self, Taken};
use w1giv_server::digital::view::{Caller, Instance, Status};
use w1giv_server::digital::{self, advice, pending};

#[path = "support/digital_log.rs"]
mod digital_log;
use digital_log::*;

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

const NOW: i64 = 1_781_546_400_000;
/// Two FT8 periods and five seconds.
const GRACE: i64 = 35_000;

fn sent(log: &Log, start: i64, msg: &str) {
    log.open()
        .execute(
            "INSERT INTO perf_tx (start, end, band, freq, mode, msg) VALUES (?, ?, '20M', 14075000, 'FT8', ?)",
            rusqlite::params![start, start + 12_640, msg],
        )
        .unwrap();
}

fn heard(log: &Log, at: i64, call: &str, msg: &str) {
    log.open()
        .execute(
            "INSERT INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, '20M', 14074000, 1000, 'FT8', -10, ?, ?, 'N0CALL')",
            rusqlite::params![at, msg, call],
        )
        .unwrap();
}

fn instance(said_at: i64) -> Instance {
    Instance {
        id: "WSJT-X".into(),
        status: Some(Status {
            dial_hz: 14_074_000.0,
            mode: "FT8".into(),
            de_call: "N0CALL".into(),
            de_grid: "DM79".into(),
            ..Status::default()
        }),
        addressed: vec![Caller {
            call: "K1ABC".into(),
            band: "20M".into(),
            at: said_at,
            message: "N0CALL K1ABC RR73".into(),
        }],
        ..Instance::default()
    }
}

/// A finished contact with K1ABC that nobody logged.
fn finished(name: &str) -> Log {
    let log = Log::new(name, &[]);
    let t = NOW - 700_000;
    sent(&log, t, "K1ABC N0CALL -12");
    heard(&log, t + 15_000, "K1ABC", "N0CALL K1ABC R-09");
    sent(&log, t + 30_000, "K1ABC N0CALL RR73");
    log
}

/// How often `log_finished` asked for the contact to be logged.
fn asked(log: &Log, now: i64, said_at: i64) -> usize {
    let mut n = 0;
    digital::with_log(&log.app, now, |cx| {
        let run = advice::log_finished(cx, Some(&instance(said_at)), |_| {
            n += 1;
            Some(Taken {
                id: None,
                error: Some("no".into()),
            })
        });
        assert!(run.failed.is_none(), "{:?}", run.failed);
        Ok(())
    })
    .unwrap();
    n
}

#[test]
fn a_contact_is_logged_after_the_grace_within_ten_minutes_and_tried_once() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = finished("edges");
    assert_eq!(
        asked(&log, NOW, NOW - GRACE + 1),
        0,
        "WSJT-X may still log it"
    );
    assert_eq!(asked(&log, NOW, NOW - GRACE), 1);
    assert_eq!(asked(&log, NOW, NOW - GRACE), 0, "once");
    assert_eq!(asked(&log, NOW, NOW - 600_001), 0, "too long ago");
    assert_eq!(asked(&log, NOW, NOW - 600_000), 1);
}

#[test]
fn a_discarded_contact_is_not_logged_by_itself() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = finished("discarded");
    let said = NOW - GRACE;
    pending::discarded(&log.app, "K1ABC", "20m", said - 30 * 60_000 - 1);
    assert!(!pending::was_discarded(
        &log.app,
        "K1ABC",
        "20M",
        said - 30 * 60_000
    ));
    pending::discarded(&log.app, "K1ABC", "20m", said - 30 * 60_000);
    assert!(pending::was_discarded(
        &log.app,
        "<K1ABC>",
        "20M",
        said - 30 * 60_000
    ));
    assert_eq!(asked(&log, NOW, said), 0);
}

#[test]
fn a_contact_that_cannot_be_looked_up_holds_up_no_other_and_is_tried_again() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = finished("lookup");
    // a second finished contact, on 40 m, whose decodes hold a row that cannot be read
    let t = NOW - 700_000;
    sent(&log, t + 5_000, "K2DEF N0CALL -12");
    heard(&log, t + 20_000, "K2DEF", "N0CALL K2DEF R-09");
    // its own row in the log cannot be read: asking whether it is logged fails, for this station alone
    log.sql(&format!(
        "UPDATE perf_tx SET band = '40M' WHERE msg LIKE 'K2DEF%';
         UPDATE digital_messages SET band = '40M' WHERE call = 'K2DEF';
         INSERT INTO qsos (id, station, call, band, mode, submode, mode_group, ts, source, sources, lotw_status, fields, defaults, created_at, updated_at)
         VALUES (99, 'home', 'K2DEF', '40m', 'FT8', '', 'DATA', '{0}', 'wsjtx', 'wsjtx', 'new', 'not json', '{{}}', '{0}', '{0}')",
        w1giv_core::log::iso_from_ms(NOW)
    ));
    let mut inst = instance(NOW - GRACE);
    inst.addressed.insert(
        0,
        Caller {
            call: "K2DEF".into(),
            band: "40M".into(),
            at: NOW - GRACE,
            message: "N0CALL K2DEF RR73".into(),
        },
    );
    let run = || {
        let mut asked = vec![];
        let failed = digital::with_log(&log.app, NOW, |cx| {
            let out = advice::log_finished(cx, Some(&inst), |adif| {
                asked.push(if adif.contains("K1ABC") {
                    "K1ABC"
                } else {
                    "K2DEF"
                });
                Some(Taken {
                    id: Some(7),
                    error: None,
                })
            });
            Ok((out.done.len(), out.failed.is_some()))
        })
        .unwrap();
        (asked, failed)
    };
    assert_eq!(run(), (vec!["K1ABC"], (1, true)));
    log.sql("DELETE FROM qsos WHERE id = 99");
    assert_eq!(run(), (vec!["K2DEF"], (1, false)));
}

fn held_row(log: &Log, call: &str, time: &str) {
    let mut r = rec(call);
    r.insert("TIME_ON".into(), time.into());
    log.open()
        .execute(
            "INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES ('2026-06-15T17:00:00Z', 'WSJT-X', ?, ?, 'r', 'profile')",
            [call.to_string(), w1giv_core::jsutil::to_json(&r).unwrap()],
        )
        .unwrap();
}

fn retry(log: &Log) -> pending::Retried {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    pending::retry_pending(&log.app, NOW, None, false, until).unwrap()
}

#[test]
fn a_held_row_the_log_refuses_stays() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("stays", &[]);
    held_row(&log, "K1ABC", "999999"); // a profile takes it, the log does not
    assert_eq!(
        retry(&log),
        pending::Retried {
            logged: 0,
            still: 1
        }
    );
}

#[test]
fn a_held_row_that_went_meanwhile_is_not_logged() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("went", &[]);
    held_row(&log, "K1ABC", "170000");
    held_row(&log, "K2DEF", "170000");
    // someone else deals with the second while the first is being logged
    log.sql("CREATE TRIGGER meanwhile AFTER INSERT ON qsos BEGIN DELETE FROM wsjtx_pending WHERE call = 'K2DEF'; END");
    assert_eq!(
        retry(&log),
        pending::Retried {
            logged: 1,
            still: 0
        }
    );
    assert_eq!(log.count("qsos"), 1);
}

#[test]
fn a_contact_waiting_for_its_73_is_not_logged_yet() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("kind", &[]);
    let x = Exchange {
        call: "K1ABC".into(),
        band: "20M".into(),
        mine: vec![],
        theirs: vec![],
        start: NOW,
    };
    let logged = || digital::with_log(&log.app, NOW, |cx| strip::logged(cx, None, &x)).unwrap();
    log.open()
        .execute(
            "INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES (?, 'WSJT-X', 'K1ABC', '{}', 'r', 'await73')",
            [w1giv_core::log::iso_from_ms(NOW)],
        )
        .unwrap();
    assert!(!logged());
    log.sql("UPDATE wsjtx_pending SET kind = 'unheard'");
    assert!(logged());
}

#[test]
fn transmitting_stops_at_3_to_1_until_told_otherwise() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("swr", &[]);
    let limits = digital::with_log(&log.app, NOW, |cx| Ok(pending::swr_limits(cx))).unwrap();
    assert_eq!(limits, (2.0, 3.0));
}

#[test]
fn the_try_still_going_on_is_not_judged() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("active", &[]);
    heard(&log, NOW - 400_000, "K9ZZ", "CQ K9ZZ EM29");
    sent(&log, NOW - 120_000, "K1ABC N0CALL DM79");
    let mut inst = instance(NOW);
    inst.addressed.clear();
    let settle = |inst: &Instance| {
        digital::with_log(&log.app, NOW, |cx| advice::settle_now(cx, Some(inst))).unwrap();
        log.count("digital_tries")
    };
    let st = inst.status.as_mut().unwrap();
    st.tx_enabled = true;
    st.tx_message = "K1ABC N0CALL DM79".into();
    assert_eq!(settle(&inst), 0);
    inst.status.as_mut().unwrap().tx_enabled = false;
    assert_eq!(settle(&inst), 1);
}
