//! What must hold for a picture, against this server with its real WSJT-X link and a fake rigctld: Halt and Stop wait
//! for nothing, nothing keys without a person's request, a radio that may be keyed is unkeyed and seen to receive, and
//! the station app gets a job once. Each was seen to fail with its rule taken out. Only 127.0.0.1.
//!
//! Needs `tsx` (to make the log); `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/sstv_rig.rs"]
mod rig;
#[path = "support/hub_sides.rs"]
mod sides;

use app::*;
use rig::*;
use serde_json::json;
use sides::fake_rig::How;
use sides::*;
use std::time::{Duration, Instant};

// ── Halt and Stop wait for nothing ──────────────────────────────────────────────────────────────────────────────

safety!(alone stop_unkeys_while_another_holds_the_log, {
    let t = T::new().await;
    t.on_the_air().await;
    let lock = t.lock_the_log();
    let from = Instant::now();
    // no station app is asked: it says nothing from here on
    let (c, v) = tokio::time::timeout(
        Duration::from_secs(20),
        post(&t.rs, "/api/sstv/stop", json!({})),
    )
    .await
    .expect("Stop waited for the log");
    assert_eq!((c, v), (200, json!({ "stopped": true })));
    assert_eq!(t.rs.rig.state().ptt, 0, "after {:?}", from.elapsed());
    // the app never answers, so the rig is kept a moment more, then given back
    soon("the rig free", || t.holder().is_none()).await;
    drop(lock);
});

safety!(alone halt_unkeys_while_another_holds_the_log, {
    let t = T::new().await;
    t.rs.connect(&idle()).await;
    t.on_the_air().await;
    let lock = t.lock_the_log();
    let (c, v) = tokio::time::timeout(
        Duration::from_secs(20),
        post(&t.rs, "/api/wsjtx/halt", json!({})),
    )
    .await
    .expect("Halt waited for the log");
    assert_eq!(c, 200, "{v}");
    soon("the unkey", || {
        t.rs.rig.state().ptt == 0 && t.holder().is_none()
    })
    .await;
    drop(lock);
    until(&t.rs, "the row", |v| v["send"]["state"] == "stopped").await;
    soon("the note", || {
        t.rs.text("SELECT summary FROM events WHERE kind = 'sstv' ORDER BY id DESC LIMIT 1")
            == "Martin 2 picture stopped: Halt pressed"
    })
    .await;
});

// A Stop, or a Halt, while the radio is still being read: the picture never goes out.
safety!(stop_while_a_picture_is_prepared_stops_it, {
    let t = T::new().await;
    t.rs.connect(&idle()).await;
    for stop in ["/api/sstv/stop", "/api/wsjtx/halt"] {
        t.rs.rig.reset();
        t.rs.rig.set(|s| {
            s.freq = 14_230_000;
            s.mode = "PKTUSB".into();
        });
        t.app.says(&t.rs, None).await;
        t.rs.rig.rule("t", How::Slow(1500), 1);
        let press = async {
            soon("the radio being read", || t.rs.rig.count("t") > 0).await;
            let (c, v) = post(&t.rs, stop, json!({})).await;
            assert_eq!(c, 200, "{v}");
        };
        let (sent, ()) = tokio::join!(post(&t.rs, "/api/sstv/send", card("M2")), press);
        assert_eq!(
            sent.1["error"], "transmitting was stopped before the picture went out",
            "{stop}: {sent:?}"
        );
        assert!(t.app.says(&t.rs, None).await.get("job").is_none(), "{stop}");
        assert_eq!(t.holder(), None);
    }
});

// ── nothing keys without a person's request, and a job goes out once ────────────────────────────────────────────

safety!(the_app_gets_a_job_once, {
    let t = T::new().await;
    assert!(t.app.says(&t.rs, None).await.get("job").is_none());
    let id = t.send().await;
    assert_eq!(t.app.says(&t.rs, None).await["job"]["id"], id);
    // the answer was lost, or the app has not begun: it is not told again
    for _ in 0..3 {
        let v = t.app.says(&t.rs, None).await;
        assert!(v.get("job").is_none(), "{v}");
    }
    assert_eq!(t.rs.rig.count("T 1"), 0, "this server keys nothing");
});

safety!(nothing_is_sent_without_leave, {
    let t = T::new().await;
    // the operator's acceptance
    t.rs.sql("UPDATE state SET v = '' WHERE k = 'operator.ack'");
    assert!(
        t.refused()
            .await
            .starts_with("accept the operator warning first")
    );
    t.rs.sql("UPDATE state SET v = '2025-01-01T00:00:00.000Z' WHERE k = 'operator.ack'");
    // the analyzer's hold
    t.rs.app
        .radio
        .hub()
        .unwrap()
        .hold_tx("the NanoVNA is measuring", 60_000);
    assert_eq!(
        t.refused().await,
        "transmitting is held: the NanoVNA is measuring"
    );
    t.rs.app.radio.hub().unwrap().release_tx();
    // the two servers disagree about who runs the radio
    t.rs.app
        .owns_held
        .store(0xff, std::sync::atomic::Ordering::SeqCst);
    let why = t.refused().await;
    assert!(why.contains("disagree"), "{why}");
    t.rs.app
        .owns_held
        .store(0, std::sync::atomic::Ordering::SeqCst);
    // the radio is transmitting already
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.said = None;
    });
    assert_eq!(
        t.refused().await,
        "the radio is transmitting: wait until it stops"
    );
    t.rs.rig.set(|s| {
        s.ptt = 0;
        s.said = None; // Hamlib's 500 ms memory of the answer is over
    });
    // what was accepted and then taken back before the app came for it
    let _ = t.send().await;
    t.rs.sql("UPDATE state SET v = '' WHERE k = 'operator.ack'");
    let v = t.app.says(&t.rs, None).await;
    assert!(v.get("job").is_none(), "{v}");
    assert_eq!(t.state().await["send"]["state"], "error");
    t.rs.sql("UPDATE state SET v = '2025-01-01T00:00:00.000Z' WHERE k = 'operator.ack'");
    // the server is stopping
    w1giv_server::radio::shutdown(&t.rs.app, Duration::from_secs(2));
    assert_eq!(t.refused().await, "the server is stopping");
    assert_eq!(t.rs.rig.count("T 1"), 0);
});

safety!(a_license_class_that_may_not_sends_nothing, {
    let rs = ours(&[("W1GIV_LICENSE_CLASS", "technician")], "").await;
    let app = App::pair(&rs).await;
    let (c, v) = post(&rs, "/api/sstv/on", json!({})).await;
    assert_eq!(c, 200, "{v}");
    app.says(&rs, None).await;
    let (c, v) = post(&rs, "/api/sstv/send", card("M2")).await;
    assert_eq!(c, 422, "{v}");
    assert!(v["error"].as_str().unwrap().contains("97."), "{v}");
    assert!(app.says(&rs, None).await.get("job").is_none());
});

safety!(a_radio_known_to_be_off_is_sent_nothing, {
    let t = T::with(&[("RIGS_POLL_MS", "100")], "").await;
    t.rs.rig.rule("f", How::Refuse(-5), 0);
    until(&t.rs, "the watcher to see it", |v| v["rig"].is_null()).await;
    t.app.says(&t.rs, None).await;
    assert_eq!(t.refused().await, "the radio is off or not answering");
});

// ── after it may have keyed: unkeyed and seen to receive ───────────────────────────────────────────────────────

safety!(a_picture_the_app_never_had_leaves_the_radio_alone, {
    let t = T::new().await;
    t.send().await;
    assert_eq!(t.keyed(), "");
    // somebody keys by hand
    t.rs.rig.set(|s| s.ptt = 1);
    let (_, v) = post(&t.rs, "/api/sstv/stop", json!({})).await;
    assert_eq!(v, json!({ "stopped": true }));
    free(&t.rs).await;
    assert_eq!((t.unkeys(), t.rs.rig.state().ptt), (0, 1));
});

safety!(a_radio_handed_over_is_remembered_over_a_restart, {
    let t = T::new().await;
    t.send().await;
    t.app.says(&t.rs, None).await;
    assert_eq!(t.keyed(), "1", "written before the app hears of the job");
    // the next start of a server that died here, on the same note
    let next = ours(&[], "INSERT INTO state (k, v) VALUES ('tune.keyed', '1')").await;
    soon("the unkey of the last run", || {
        next.text("SELECT v FROM state WHERE k = 'tune.keyed'")
            .is_empty()
    })
    .await;
});

safety!(after_done_one_unkey_and_the_operator_may_talk, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    // what transmits after it is the operator, at the microphone
    t.rs.rig.set(|s| s.stuck = true);
    t.app.says(&t.rs, Some((id, "done"))).await;
    free(&t.rs).await;
    soon("the note gone", || t.keyed().is_empty()).await;
    assert_eq!(t.holder(), None, "no rescue");
    assert_eq!(t.unkeys(), 3, "tried, and no more");
    soon("but it is said", || {
        !t.rs
            .text("SELECT summary FROM events WHERE summary LIKE '%transmitting after the picture ended%'")
            .is_empty()
    })
    .await;
});

// it ran to its end, but the app could not confirm its own unkey: not taken at its word
safety!(an_app_that_is_not_sure_is_not_believed, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    t.rs.rig.set(|s| s.stuck = true);
    let (c, v) = t
        .app
        .poll(
            &t.rs,
            json!({ "canPlay": true, "playing": { "id": id, "state": "done", "error": "the radio did not confirm it went back to receive" } }),
        )
        .await;
    assert_eq!(c, 200, "{v}");
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    t.rs.rig.set(|s| s.stuck = false);
    t.receiving_again().await;
});

safety!(a_failure_in_the_app_unkeys, {
    for state in ["stopped", "error"] {
        let t = T::new().await;
        let id = t.on_the_air().await;
        t.app.says(&t.rs, Some((id, state))).await;
        t.receiving_again().await;
        assert!(t.unkeys() >= 1);
    }
});

safety!(an_app_that_stops_answering_ends_the_picture, {
    let t = T::new().await;
    t.on_the_air().await;
    // it says nothing more
    soon_within(Duration::from_secs(40), || t.rs.rig.state().ptt == 0).await;
    t.receiving_again().await;
    assert_eq!(
        t.state().await["send"]["error"],
        "the station app stopped answering in the middle of the picture"
    );
});

safety!(a_job_nobody_takes_is_dropped, {
    let t = T::new().await;
    t.send().await;
    until(&t.rs, "the end of it", |v| v["send"]["state"] == "error").await;
    free(&t.rs).await;
    assert!(t.app.says(&t.rs, None).await.get("job").is_none());
});

safety!(a_picture_that_runs_past_its_length_is_ended, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    let seconds = t.state().await["send"]["seconds"].as_f64().unwrap();
    let from = Instant::now();
    while t.state().await["send"]["state"] == "playing" {
        assert!(from.elapsed().as_secs_f64() < seconds + 60.0, "never ended");
        t.app.says(&t.rs, Some((id, "playing"))).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(
        t.state().await["send"]["error"],
        "the picture ran past its length"
    );
    t.receiving_again().await;
});

safety!(a_server_that_stops_unkeys_first, {
    let t = T::new().await;
    t.on_the_air().await;
    // the radio is slow to take the unkey
    t.rs.rig.rule("T", How::Slow(1500), 1);
    w1giv_server::radio::shutdown(&t.rs.app, Duration::from_secs(6));
    assert_eq!(t.rs.rig.state().ptt, 0, "before the server is gone");
});

// The radio does not take the unkey: held, tried until it does, said.
safety!(a_radio_that_stays_keyed_is_held_until_it_receives, {
    let t = T::new().await;
    t.on_the_air().await;
    t.rs.rig.set(|s| s.stuck = true);
    let (_, v) = post(&t.rs, "/api/sstv/stop", json!({})).await;
    assert_eq!(v, json!({ "stopped": true }));
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    assert_eq!(t.keyed(), "1");
    let tries = t.unkeys();
    soon("tried again", || t.unkeys() > tries).await;
    assert!(t.holder().is_some());
    t.rs.rig.set(|s| s.stuck = false);
    t.receiving_again().await;
    // the picture no longer counts as a tune going on
    assert!(!t.rs.app.radio.tune.going());
    soon("the note", || {
        !t.rs
            .text("SELECT summary FROM events WHERE summary LIKE 'The radio did not confirm%'")
            .is_empty()
    })
    .await;
});

// The app unkeys over the same rigctld a moment later, which the radio's word could be mistaken for: read twice.
safety!(an_answer_that_does_not_last_is_not_believed, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    let before = t.rs.rig.count("t");
    let key_again = async {
        // the first reading after our unkey says it receives; then it does not
        soon("the first reading", || {
            t.unkeys() > 0 && t.rs.rig.count("t") > before
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        t.rs.rig.set(|s| {
            s.ptt = 1;
            s.stuck = true;
        });
    };
    let (_, ()) = tokio::join!(t.app.says(&t.rs, Some((id, "stopped"))), key_again);
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    t.rs.rig.set(|s| s.stuck = false);
    t.receiving_again().await;
});

safety!(an_unkey_thread_that_dies_leaves_the_radio_to_the_rescue, {
    let t = T::new().await;
    t.rs.rig.set(|s| s.ptt = 1);
    w1giv_server::radio::sstv_send::abandon(&t.rs.app, 1);
    soon("the unkey", || t.rs.rig.state().ptt == 0).await;
    soon("the note gone", || t.keyed().is_empty()).await;
});

safety!(a_link_that_dies_is_tried_again, {
    let t = T::new().await;
    t.on_the_air().await;
    t.rs.rig.rule("T", How::Close, 4);
    post(&t.rs, "/api/sstv/stop", json!({})).await;
    soon_within(Duration::from_secs(40), || t.rs.rig.state().ptt == 0).await;
    t.receiving_again().await;
});

// ── and SSTV on ────────────────────────────────────────────────────────────────────────────────────────────────

safety!(a_restart_with_sstv_on_keeps_wsjtx_held, {
    let rs = ours(
        &[],
        r#"INSERT INTO state (k, v) VALUES ('sstv.on', '{"since":"2025-01-01T00:00:00.000Z","band":"20M","freq":14230000,"back":{"freq":14074000,"mode":"USB"}}')"#,
    )
    .await;
    let held = || rs.app.radio.hub().unwrap().held_reason(true);
    soon("the hold", || held().as_deref() == Some(HOLD)).await;
    let (c, v) = post(&rs, "/api/sstv/off", json!({})).await;
    assert_eq!(c, 200, "{v}");
    assert_ne!(held().as_deref(), Some(HOLD));
    assert_eq!(rs.rig.state().freq, 14_074_000);
});

safety!(while_a_picture_goes_out_the_rig_is_the_senders, {
    let t = T::new().await;
    t.send().await;
    assert_eq!(t.holder().as_deref(), Some(SENDER));
    let (c, v) = post(&t.rs, "/api/tune", json!({})).await;
    assert_ne!(c, 200, "{v}");
});
