//! What goes wrong, and a stop of the server: a packet that cannot be sent, a job that dies, what is under way when the
//! process is told to end. Only 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::*;
use std::time::Duration;
use w1giv_core::wsjtx::codec;

/// A Reply that could not be sent is an error to who clicked: nothing is said to be answered, and Enable Tx is not
/// pressed for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_that_did_not_go_is_not_reported_as_answered() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    let there = on(|s| s.dx_call = "K1ABC".into());
    o.connect(&there).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    poll(&o).await;
    hub(&o).test_set_port("w", 0);
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 500, "{t}");
    say(&o, &there).await;
    ticks(&o, 2).await;
    assert!(!hub(&o).test_asked().1, "Enable Tx is to be pressed");
    assert!(poll(&o).await.get("enableTx").is_none());
    let said = notes(&o.view().await);
    assert!(!said.iter().any(|n| n.starts_with("Answered")), "{said:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_that_did_not_go_is_an_error() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &idle()).await;
    hub(&o).test_set_port("w", 0);
    let (s, t) = post(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    assert_eq!(s, 500, "{t}");
    assert!(o.view().await["instances"][0]["run"].is_null());
}

/// The job that reads the repeater shift dies: the shift is read again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shift_read_that_dies_is_tried_again() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    hub(&o).test_fail_job("shift");
    let tx = on(|s| s.tx_enabled = true);
    say(&o, &tx).await;
    assert_eq!(count_cmd(&o, "\\get_rptr_shift"), 0);
    again(&o, &tx, "\\get_rptr_shift").await;
}

/// The same status until the radio is asked: the dead job's mark comes off on its own thread.
async fn again(o: &Ours, s: &w1giv_core::wsjtx::types::Status, cmd: &str) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while count_cmd(o, cmd) == 0 {
        assert!(
            std::time::Instant::now() < end,
            "never asked again: {:?}",
            sets(o)
        );
        say(o, s).await;
        nap(100).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_60_m_power_read_that_dies_is_tried_again() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.rig.set(|r| r.freq = 5_357_000);
    o.connect(&idle()).await;
    hub(&o).test_fail_job("power");
    let low = on(|s| {
        s.dial_hz = 5_357_000.0;
        s.tx_enabled = true;
    });
    say(&o, &low).await;
    again(&o, &low, "L RFPOWER").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_swr_reading_that_dies_does_not_end_the_guard() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.rig.set(|r| {
        r.ptt = 1;
        r.swr = 6.0;
    });
    o.connect(&idle()).await;
    hub(&o).test_fail_job("swr");
    say(&o, &keyed()).await;
    o.sent(HALT, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_boost_job_that_dies_leaves_the_power_to_be_put_back() {
    if skip() {
        return;
    }
    let boosted = r#"{"rid":1,"from":29,"to":50,"level":0.29,"raised":0.5,"inst":"w","dx":"K1ABC","band":"20M","at":1}"#;
    let before =
        format!("INSERT OR REPLACE INTO state (k, v) VALUES ('wsjtx.boosted', '{boosted}')");
    let o = ours(&[("W1GIV_BOOST_TICK_MS", "200")], &before).await;
    hub(&o).test_fail_job("putting back");
    o.rig.set(|r| {
        r.levels.insert("RFPOWER".into(), "0.5".into());
    });
    until_cmd(&o, "L RFPOWER 0.290", 1).await;
}

/// A raise that dies: the next one is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_raise_that_dies_does_not_end_the_raising() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.rig.set(|r| {
        r.levels.insert("RFPOWER".into(), "0.29".into());
    });
    o.connect(&idle()).await;
    hub(&o).test_fail_job("raising");
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    next_slot().await;
    say(&o, &s).await;
    s.transmitting = false;
    // Enable Tx on again by hand: raised at once
    for _ in 0..2 {
        s.tx_enabled = false;
        say(&o, &s).await;
        s.tx_enabled = true;
        say(&o, &s).await;
        ticks(&o, 1).await;
        let h = hub(&o);
        wait_for("the raise to end", || !h.test_boost_busy()).await;
    }
    until_cmd(&o, "L RFPOWER 0.500", 1).await;
}

/// The server is told to stop with a logged QSO still on its way in: every one received is on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_received_before_a_stop_is_written_down() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let have = |o: &Ours| -> usize {
        let n: usize = o
            .text("SELECT (SELECT COUNT(*) FROM qsos WHERE call LIKE 'W%AW') + (SELECT COUNT(*) FROM wsjtx_pending WHERE call LIKE 'W%AW')")
            .parse()
            .unwrap();
        let kept = std::fs::read_to_string(o.db.parent().unwrap().join("unlogged.adi"))
            .unwrap_or_default()
            .matches("<CALL:5>W")
            .count();
        n + kept
    };
    for n in 0..30 {
        o.wsjtx.send(&qso(&format!("W{}{}AW", n / 10, n % 10)));
    }
    w1giv_server::stop(&o.app, Duration::from_secs(8)).await;
    assert_eq!(have(&o), 30);
}

/// The last transmission ends while another program holds the log, and the server stops: it is written once the log is
/// free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_transmission_is_written_at_a_stop_on_a_busy_log() {
    if skip() {
        return;
    }
    for busy in [false, true] {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        say(&o, &keyed()).await;
        let lock = rusqlite::Connection::open(&o.db).unwrap();
        if busy {
            lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        }
        say(&o, &idle()).await;
        let app = o.app.clone();
        let stop =
            tokio::spawn(async move { w1giv_server::stop(&app, Duration::from_secs(8)).await });
        if busy {
            // any time within the few seconds a stop goes on trying
            nap(700).await;
            lock.execute_batch("ROLLBACK").unwrap();
        }
        stop.await.unwrap();
        assert_eq!(o.text("SELECT COUNT(*) FROM perf_tx"), "1", "busy {busy}");
    }
}

/// What went out to a station is what its QSO is logged with.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_logged_qso_carries_the_power_measured_while_calling() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    // 2026-01-01 13:00 UTC, the time of the QSO below
    o.sql(
        "INSERT INTO perf_tx (start, end, band, freq, mode, msg, fwd) VALUES (1767272400000, 1767272412000, '20M', 14075200, 'FT8', 'K1ABC N0CALL -07', 42)",
    );
    give(&o, &qso("K1ABC")).await;
    let h = || o.text("SELECT group_concat(adif, ' ') FROM wsjtx_pending");
    wait_for("the QSO", || h().contains("K1ABC")).await;
    assert!(h().contains(r#""TX_PWR":"42""#), "{}", h());
}

/// Logged by hand while it waits for their 73: what waited goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logging_by_hand_drops_the_copy_that_waits_for_their_73() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    // a report each way, then our RR73
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    say(&o, &s).await;
    s.transmitting = false;
    say(&o, &s).await;
    // their answer counts only from a slot after ours
    next_slot().await;
    next_slot().await;
    give(&o, &decode_at("N0CALL K1ABC R-09", -7, 2200.0)).await;
    // what WSJT-X would send next; not sent, so it does not take the report's place in the same slot
    s.tx_message = "K1ABC N0CALL RR73".into();
    say(&o, &s).await;
    give(&o, &qso("K1ABC")).await;
    let waiting = || o.text("SELECT COUNT(*) FROM wsjtx_pending WHERE kind = 'await73'");
    wait_for("the copy that waits", || waiting() == "1").await;
    s.tx_enabled = false;
    say(&o, &s).await;
    ok(&o, "/api/digital/log", json!({"call": "K1ABC"})).await;
    assert_eq!(waiting(), "0");
}

/// Their 73 logs the contact that waited for it, at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn their_73_logs_the_contact_that_waited() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    say(&o, &s).await;
    s.transmitting = false;
    say(&o, &s).await;
    next_slot().await;
    next_slot().await;
    give(&o, &decode_at("N0CALL K1ABC R-09", -7, 2200.0)).await;
    s.tx_message = "K1ABC N0CALL RR73".into();
    say(&o, &s).await;
    give(&o, &qso("K1ABC")).await;
    let waiting = || o.text("SELECT COUNT(*) FROM wsjtx_pending WHERE kind = 'await73'");
    wait_for("the copy that waits", || waiting() == "1").await;
    let logged = o.text("SELECT COUNT(*) FROM qsos");
    s.tx_enabled = false;
    say(&o, &s).await;
    next_slot().await;
    give(&o, &decode_at("N0CALL K1ABC 73", -7, 2200.0)).await;
    wait_for("their 73 to log it", || waiting() == "0").await;
    assert_ne!(o.text("SELECT COUNT(*) FROM qsos"), logged);
}

/// WSJT-X logging the same contact again a moment later adds nothing, and the page is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_contact_logged_again_is_said_not_to_be_logged_twice() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    // WSJT-X stamps a contact with the time it was made
    let (date, time) = now_utc();
    let record = format!(
        "<CALL:5>K1ABC<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>{date}<TIME_ON:6>{time}<STATION_CALLSIGN:6>N0CALL<EOR>"
    );
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC FN42", -7, 2200.0)).await;
    hub(&o).test_watched_for(200_000.0);
    ticks(&o, 4).await;
    give(&o, &codec::adif("w", &record)).await;
    let logged = || o.text("SELECT COUNT(*) FROM qsos WHERE fields LIKE '%K1ABC%'");
    wait_for("the contact", || logged() == "1").await;
    give(&o, &codec::adif("w", &record)).await;
    let end = ms() + 30_000;
    while !noted(&o, "was not logged twice").await {
        assert!(ms() < end, "not said: {}", o.view().await);
        nap(20).await;
    }
    assert_eq!(logged(), "1");
}
