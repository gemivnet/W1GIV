//! What the hub does on its own after a change in WSJT-X, and what follows a contact into the log. A made-up WSJT-X and
//! a fake rigctld on 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::*;
use w1giv_core::wsjtx::codec;

/// Transmit turned off by hand: a press of Enable Tx asked before it is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_by_hand_drops_the_press_of_enable_tx() {
    if skip() {
        return;
    }
    for stopped in [false, true] {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
        fresh_slot().await;
        give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
        assert_eq!(click(&o, 1).await.0, 200);
        o.sent(REPLY, 1).await;
        // WSJT-X did not turn it on by itself
        let h = hub(&o);
        wait_for("the press", || h.test_asked().1).await;
        let mut s = on(|s| {
            s.tx_enabled = true;
            s.dx_call = "K1ABC".into();
            s.tx_message = "K1ABC N0CALL DM79".into();
        });
        say(&o, &s).await;
        assert!(hub(&o).test_asked().1, "no press was asked for");
        if stopped {
            s.tx_enabled = false;
            say(&o, &s).await;
            assert!(!hub(&o).test_asked().1, "still to be pressed");
        }
    }
}

/// A CQ run ends when the operator calls somebody in WSJT-X itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_made_in_wsjtx_ends_the_cq_run() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    say(&o, &keyed()).await;
    assert!(o.view().await["instances"][0]["run"].is_null());
    assert!(noted(&o, "you called K1ABC").await);
}

/// WSJT-X starts a report to a station that has not called: a leftover DX call, stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_report_to_a_station_that_never_called_is_stopped() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    fresh_slot().await;
    give(&o, &decode_at("CQ W1AW FM18", -7, 900.0)).await;
    hub(&o).test_watched_for(200_000.0);
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    say(&o, &s).await;
    o.sent(HALT, 1).await;
    assert!(noted(&o, "leftover DX call").await);
}

/// Two transmissions with no power out: WSJT-X has lost its audio, and the station app is told to restart it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_power_out_twice_restarts_wsjtx() {
    if skip() {
        return;
    }
    let o = ours(&[("RIGS_POLL_MS", "100")], "").await;
    o.rig.set(|r| r.watts = 0.0);
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    for _ in 0..2 {
        o.rig.set(|r| {
            r.ptt = 1;
            r.said = None;
        });
        let read = count_cmd(&o, "l RFPOWER_METER_WATTS");
        next_slot().await;
        say(&o, &keyed()).await;
        // three readings, and four seconds of transmission for them to count
        nap(5_000).await;
        until_cmd(&o, "l RFPOWER_METER_WATTS", read + 3).await;
        o.rig.set(|r| {
            r.ptt = 0;
            r.said = None;
        });
        say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
    }
    assert_eq!(poll(&o).await["restartWsjtx"], true);
}

/// A contact WSJT-X logs without their grid gets the one they sent, and whoever uploads is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_logged_contact_gets_their_grid_and_is_sent_on() {
    if skip() {
        return;
    }
    let kicks = || {
        ASKED
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("kick-uploads"))
            .count()
    };
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC FN42", -7, 2200.0)).await;
    // their grid is stamped from the messages: the decode is on disk before the contact comes
    let heard = || o.text("SELECT COUNT(*) FROM digital_messages WHERE call = 'K1ABC'");
    wait_for("the decode in the log", || heard() != "0").await;
    // received long enough to say they did call
    hub(&o).test_watched_for(200_000.0);
    ticks(&o, 4).await;
    let before = kicks();
    let (date, time) = now_utc();
    let record = format!(
        "<CALL:5>K1ABC<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>{date}<TIME_ON:6>{time}<STATION_CALLSIGN:6>N0CALL<EOR>"
    );
    give(&o, &codec::adif("w", &record)).await;
    let logged =
        || o.text("SELECT COALESCE(MAX(fields), '') FROM qsos WHERE fields LIKE '%K1ABC%'");
    wait_for("the contact in the log", || !logged().is_empty()).await;
    assert!(logged().contains("FN42"), "{}", logged());
    wait_for("the uploads to be asked for", || kicks() > before).await;
}

/// A report to PSK Reporter that could not be sent is not counted as sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_psk_report_that_did_not_go_is_not_counted() {
    if skip() {
        return;
    }
    // port 0 takes no datagram
    let env = [
        ("W1GIV_PSK_UPLOAD", "127.0.0.1:0"),
        ("W1GIV_PSK_UPLOAD_MS", "100"),
    ];
    let o = ours(&env, "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/psk/upload", json!({"on": true})).await;
    fresh_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    let status = || async {
        let t = o.call("GET", "/api/psk/upload", None).await.1;
        serde_json::from_str::<serde_json::Value>(&t.to_string()).unwrap()
    };
    let end = ms() + 60_000;
    let mut s = status().await;
    while s["lastError"].is_null() && s["lastSentAt"].is_null() {
        assert!(ms() < end, "no attempt: {s}");
        nap(50).await;
        s = status().await;
    }
    assert!(!s["lastError"].is_null(), "{s}");
    assert_eq!(s["sent"], 0, "{s}");
}

/// The stations heard are looked up, and what is found goes with the page's view.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_heard_is_looked_up() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_WSJTX_WHO", "on")], "").await;
    o.connect(&idle()).await;
    fresh_slot().await;
    give(&o, &decode_at("CQ K9ZZZ EN50", -7, 2200.0)).await;
    let end = ms() + 60_000;
    loop {
        let v = o.view().await;
        if !v["instances"][0]["who"]["K9ZZZ"].is_null() {
            break;
        }
        assert!(ms() < end, "not looked up: {}", v["instances"][0]["who"]);
        nap(50).await;
    }
}

/// Call CQ tells the app to tick even or odd for the next period; during a transmission it waits for the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn call_cq_starts_with_the_next_period_never_in_one() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    // the app is there, so there is someone to tick the box
    poll(&o).await;
    let cq = json!({"text": "CQ N0CALL", "send": true});

    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL DM79".into();
    say(&o, &s).await;
    ok(&o, "/api/wsjtx/freetext", cq).await;
    let r = poll(&o).await;
    assert!(r.get("txNext").is_none(), "still transmitting: {r}");

    // their one try is over: the server turns Enable Tx off, and the CQ waits to see it off
    s.transmitting = false;
    say(&o, &s).await;
    let r = poll(&o).await;
    assert!(r.get("txNext").is_none(), "Enable Tx is going off: {r}");
    s.tx_enabled = false;
    say(&o, &s).await;
    let mut next = poll(&o).await;
    if next.get("txNext").is_none() {
        next = poll(&o).await;
    }
    assert_eq!(next["txNext"], 15_000, "{next}");
    assert_eq!(next["enableTx"], true, "{next}");
    assert!(poll(&o).await.get("txNext").is_none(), "told once");
}

/// A CQ waiting for a transmission to end is dropped by anything that stops transmitting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_cq_does_not_outlive_stop_cq() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    poll(&o).await;
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    say(&o, &s).await;
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    ok(&o, "/api/wsjtx/stop-cq", json!({})).await;
    say(&o, &on(|s| s.tx_enabled = true)).await;
    let r = poll(&o).await;
    assert!(
        r.get("txNext").is_none() && r.get("enableTx").is_none(),
        "{r}"
    );
    assert!(poll(&o).await.get("txNext").is_none());
}
