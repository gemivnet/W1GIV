//! What the page polls, what the site asks of the station app, and what the hub does to the radio without being asked:
//! the cases of test/wsjtx.test.ts with no other counterpart here. Only 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::{Value, json};
use sides::fake_rig::How;
use sides::*;
use std::time::{Duration, Instant};
use w1giv_server::radio;
use w1giv_server::radio::rig_tune_jobs::auto_tune_wanted;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_page_polls_with_since() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    assert_eq!(o.view().await["lastHeard"], Value::Null);
    o.connect(&idle()).await;
    give(&o, &decode_at("CQ W1AW FM18", -9, 900.0)).await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    let full = o.view().await;
    let inst = &full["instances"][0];
    assert_eq!(inst["decodes"].as_array().unwrap().len(), 2);
    assert!(full["boot"].as_str().is_some_and(|b| !b.is_empty()));
    assert!(full.get("awards").is_some());
    assert_eq!(full["lastHeard"], Value::Null, "it is here");
    let (s, t) = o
        .call(
            "GET",
            &format!("/api/wsjtx?since={}", inst["lastSeq"]),
            None,
        )
        .await;
    assert_eq!(s, 200);
    let part: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(part["instances"][0]["decodes"], json!([]));
    assert_eq!(part["instances"][0]["firstSeq"], inst["decodes"][0]["seq"]);
    assert_eq!(part["boot"], full["boot"]);
    // not heard for over ten minutes: forgotten, but when it was last heard is kept
    hub(&o).test_age("w", 700_000.0);
    // another WSJT-X says something: the silent one is dropped from the list as it does
    o.wsjtx
        .send(&w1giv_core::wsjtx::codec::status("x", &idle()));
    o.until("the other one", |v| v["instances"][0]["id"] == "x")
        .await;
    hub(&o).test_age("x", 700_000.0);
    o.wsjtx.send(&w1giv_core::wsjtx::codec::adif("y", "<EOR>"));
    o.until("it to be forgotten", |v| v["instances"] == json!([]))
        .await;
    assert!(o.view().await["lastHeard"].is_string());
}

/// Restart radio and Start WSJT-X reach the station app once, and only within a minute.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_the_site_asks_of_the_app_reaches_it_once_and_only_in_time() {
    if skip() {
        return;
    }
    for (path, field) in [
        ("/api/wsjtx/restart-rig", "restartRig"),
        ("/api/wsjtx/start", "startWsjtx"),
    ] {
        let o = ours(&[], "").await;
        if field == "restartRig" {
            o.connect(&idle()).await;
        }
        let (s, t) = post(&o, path, json!({})).await;
        assert_eq!(s, 422, "with no station app: {t}");
        poll(&o).await;
        ok(&o, path, json!({})).await;
        assert_eq!(poll(&o).await[field], true);
        assert!(poll(&o).await.get(field).is_none(), "twice");
        ok(&o, path, json!({})).await;
        hub(&o).test_age_asks(70_000.0);
        assert!(poll(&o).await.get(field).is_none(), "over a minute old");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_and_restart_are_refused_when_they_would_do_harm() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    poll(&o).await;
    let (s, t) = post(&o, "/api/wsjtx/start", json!({})).await;
    assert_eq!(s, 422, "heard just now: {t}");
    for busy in [keyed(), on(|s| s.tx_enabled = true)] {
        say(&o, &busy).await;
        let (s, t) = post(&o, "/api/wsjtx/restart-rig", json!({})).await;
        assert_eq!(s, 422, "{t}");
    }
    say(&o, &idle()).await;
    ok(&o, "/api/wsjtx/restart-rig", json!({})).await;
    // not heard for two minutes: there is something to start
    hub(&o).test_age("w", 120_000.0);
    ok(&o, "/api/wsjtx/start", json!({})).await;
}

#[test]
fn auto_tune_is_for_hf_and_6_m_only() {
    for (band, mode, wanted) in [
        ("80M", "FT8", true),
        ("6M", "FT4", true),
        ("60M", "FT8", false),
        ("2M", "FT8", false),
        ("20M", "WSPR", false),
    ] {
        assert_eq!(auto_tune_wanted(band, mode, true), wanted, "{band} {mode}");
    }
    assert!(!auto_tune_wanted("80M", "FT8", false));
}

/// A click while the app's idle poll is held open is told to it at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_ends_the_held_poll() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    let h = hub(&o);
    let started = Instant::now();
    let held = tokio::spawn(async move { h.audio_poll(0.5, 60_000, Some(true)).await });
    assert_eq!(click(&o, 1).await.0, 200);
    let told = held.await.unwrap();
    assert!(
        told.get("enableTx").is_some() || told.get("txDf").is_some(),
        "{told}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "held to its end"
    );
}

/// A job that moves the dial is no band change: nothing is tuned for it. The same change by hand is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_band_change_by_hand_tunes() {
    if skip() {
        return;
    }
    let env = [("W1GIV_AUTOTUNE_MS", "100")];
    let forty = on(|s| s.dial_hz = 7_074_000.0);
    for job in [true, false] {
        let o = ours(&env, "").await;
        o.connect(&idle()).await;
        hub(&o).test_age_asks(120_000.0);
        o.rig.set(|r| r.freq = 7_074_000);
        let lease = job.then(|| radio::acquire(&o.app, 1, "the scanner").unwrap());
        say(&o, &forty).await;
        drop(lease);
        if job {
            // past the time it waits for the band to hold
            ticks(&o, 4).await;
            assert_eq!(count_cmd(&o, "U TUNER"), 0, "{:?}", sets(&o));
        } else {
            until_cmd(&o, "U TUNER", 1).await;
        }
    }
}

/// A radio that refuses the wider filter is asked once a minute at most, and nothing is said to be done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_radio_that_refuses_the_receive_width_is_not_said_to_have_it() {
    if skip() {
        return;
    }
    let env = [("RIGS_POLL_MS", "250"), ("W1GIV_KEEPWIDE_EVERY_MS", "100")];
    let o = ours(&env, "").await;
    o.rig.set(|r| {
        r.mode = "PKTUSB".into();
        r.passband = 1200;
    });
    o.rig.rule("M PKTUSB 3000", How::Refuse(-9), 0);
    o.connect(&idle()).await;
    until_cmd(&o, "M PKTUSB", 1).await;
    say(&o, &idle()).await;
    ticks(&o, 3).await;
    assert_eq!(count_cmd(&o, "M PKTUSB"), 1, "{:?}", sets(&o));
    assert!(!noted(&o, "receive filter").await);
}

/// WSJT-X silent in the middle of a transmission while something else holds the radio with its own keying (a picture,
/// satellite tracking): that is not cut off. Once it lets go, the radio is told to receive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_wsjtx_does_not_unkey_a_radio_a_picture_holds() {
    if skip() {
        return;
    }
    let env = [("W1GIV_ORPHAN_EVERY_MS", "100")];
    let o = ours(&env, "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    o.rig.set(|r| r.ptt = 1);
    let lease = radio::acquire(&o.app, 1, "the SSTV sender").unwrap();
    hub(&o).test_age("w", 60_000.0);
    ticks(&o, 3).await;
    assert_eq!(count_cmd(&o, "T 0"), 0, "{:?}", sets(&o));
    drop(lease);
    until_cmd(&o, "T 0", 1).await;
}

/// Halt, then Queue next right after it: the station is still called.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_queued_right_after_a_halt_is_called() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    halt(&o).await;
    let last = on(|s| {
        s.tx_enabled = true;
        s.tx_message = "K1ABC N0CALL 73".into();
    });
    say(&o, &last).await;
    give(&o, &decode_at("CQ W1AW EM48", -9, 1900.0)).await;
    let v = ok(&o, "/api/wsjtx/reply", json!({"seq": 1, "queue": true})).await;
    assert!(v.get("queued").is_some(), "{v}");
    let mut over = last;
    over.tx_enabled = false;
    say(&o, &over).await;
    o.sent(REPLY, 1).await;
}

/// The PSK Reporter upload of a log that already had contacts and no setting stays as TypeScript leaves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn psk_upload_of_a_log_with_contacts_is_the_same_as_typescript_has_it() {
    if skip() {
        return;
    }
    let (ts, rs) = (theirs(&[], "").await, ours(&[], "").await);
    let ask = async |s: &Side| {
        let (_, t) = s.call("GET", "/api/psk/upload", None).await;
        serde_json::from_str::<Value>(&t).unwrap()["on"].clone()
    };
    assert_eq!(ask(&rs).await, ask(&ts).await);
}

/// The restart for new settings is the TypeScript server's, which cannot see a link this server holds: a station set to
/// transmit or transmitting is refused here; an idle one is passed on to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_restart_while_the_station_here_is_set_to_transmit() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let passed_on = o.call("POST", "/api/restart", Some(json!({}))).await;
    assert_ne!(passed_on.0, 409, "{passed_on:?}");
    say(&o, &on(|s| s.tx_enabled = true)).await;
    let (status, body) = o.call("POST", "/api/restart", Some(json!({}))).await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body.contains("not now: WSJT-X has Enable Tx on. Try again when the station is idle."),
        "{body}"
    );
    say(&o, &keyed()).await;
    let (status, body) = o.call("POST", "/api/restart", Some(json!({}))).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("WSJT-X is transmitting"), "{body}");
    say(&o, &idle()).await;
    let after = o.call("POST", "/api/restart", Some(json!({}))).await;
    assert_eq!(after.0, passed_on.0, "{after:?}");
}
