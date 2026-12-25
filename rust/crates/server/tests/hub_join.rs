//! Where Halt and the radio's own jobs meet: the late unkey after a CW stop, the notice, and a tune carrier with no
//! WSJT-X linked. A made-up WSJT-X and a fake rigctld on 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::fake_rig::How;
use sides::*;

const NOT_STOPPED: &str = "did not take the stop for CW";

/// A radio that never answers the stop is unkeyed with `T 0` as the last resort, but not once the operator has called
/// somebody since the Halt: that would cut the call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_late_unkey_of_a_cw_stop_never_cuts_a_newer_call() {
    if skip() {
        return;
    }
    for called in [false, true] {
        let o = heard(&[]).await;
        send_cw(&o).await;
        o.rig.rule("\\stop_morse", How::Silent, 0);
        let unkeys = count_cmd(&o, "T 0");
        assert_eq!(halt(&o).await.0, 200);
        if called {
            assert_eq!(click(&o, 1).await.0, 200);
        }
        // the notice comes after the attempts and whatever followed them
        let end = ms() + 60_000;
        while !noted(&o, NOT_STOPPED).await {
            assert!(ms() < end, "no notice");
            nap(100).await;
        }
        assert_eq!(
            count_cmd(&o, "T 0") - unkeys,
            usize::from(!called),
            "called {called}: {:?}",
            sets(&o)
        );
    }
}

/// The page's own Stop says what went wrong in its answer; only Halt puts a notice on the Digital page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_halt_posts_a_notice_for_a_cw_stop_that_failed() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    send_cw(&o).await;
    o.rig.rule("\\stop_morse", How::Refuse(-9), 0);
    let (s, t) = post(&o, "/api/rigs/active/morse", json!({"stop": true})).await;
    assert_ne!(s, 200, "{t}");
    assert!(!noted(&o, NOT_STOPPED).await);
    halt(&o).await;
    let end = ms() + 60_000;
    while !noted(&o, NOT_STOPPED).await {
        assert!(ms() < end, "no notice from Halt");
        nap(50).await;
    }
}

/// A tune of 10 s, once its carrier is on.
async fn carrier(o: &Side) -> tokio::task::JoinHandle<(u16, String)> {
    let (client, url) = (o.client.clone(), format!("{}/api/tune", o.base));
    let tune = tokio::spawn(async move {
        let r = client
            .post(url)
            .header("x-w1giv", "1")
            .header("content-type", "application/json")
            .body(r#"{"watts":5,"seconds":10}"#)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    });
    let end = ms() + 30_000;
    while count_cmd(o, "T 1") == 0 {
        if tune.is_finished() {
            panic!("no carrier: {:?}", tune.await);
        }
        assert!(ms() < end, "no carrier: {:?}", sets(o));
        nap(20).await;
    }
    tune
}

/// With no WSJT-X linked, a tune carrier the radio does not confirm is off is said so, as TypeScript says it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_wsjtx_a_halt_says_when_a_carrier_is_not_confirmed_off() {
    if skip() {
        return;
    }
    let mut answers = vec![];
    let (ts, rs) = (theirs(&[], "").await, ours(&[], "").await);
    for o in [&*ts, &*rs] {
        let tune = carrier(o).await;
        // from here the radio refuses to unkey
        o.rig.rule("T 0", How::Refuse(-9), 0);
        answers.push(halt(o).await);
        o.rig.reset();
        let _ = tune.await;
    }
    assert_eq!(answers[1], answers[0]);
    assert_eq!(answers[1].0, 422, "{:?}", answers[1]);
    assert!(answers[1].1.contains("did not confirm"), "{:?}", answers[1]);
}

/// Halt unkeys at once while a lock of the hub is held: it asks the hub nothing before the unkeys are under way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_state_lock_does_not_delay_the_unkey() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    send_cw(&o).await;
    let tune = carrier(&o).await;
    let h = hub(&o);
    let held = h.test_hold_state();
    let app = o.app.clone();
    let halting = std::thread::spawn(move || drop(w1giv_server::radio::halt(&app)));
    until_cmd(&o, "T 0", 1).await;
    drop(held);
    halting.join().unwrap();
    let _ = tune.await;
}

/// The Halt button stops WSJT-X and the carrier while a contact is slow to be written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_write_to_the_log_does_not_delay_halt() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let h = hub(&o);
    let held = h.test_hold_logging();
    // (not waited for: whoever writes it is stuck on the lock)
    o.wsjtx.send(&qso("K1ABC"));
    let tune = carrier(&o).await;
    let halts = o.count(HALT);
    assert_eq!(halt(&o).await.0, 200);
    o.sent(HALT, halts + 1).await;
    until_cmd(&o, "T 0", 1).await;
    drop(held);
    let _ = tune.await;
}

/// With the real hub a plain tune, a tuner press and CW all go out: a job's own lease does not hold it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_tune_tuner_press_and_cw_go_out() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    send_cw(&o).await;
    o.rig.set(|r| {
        r.mode = "USB".into();
        r.freq = 14_074_000;
    });
    let (s, t) = post(&o, "/api/tune", json!({"watts": 5, "seconds": 1})).await;
    assert_eq!(s, 200, "tune: {t}");
    assert!(count_cmd(&o, "T 1") > 0, "{:?}", sets(&o));
    let (s, t) = post(&o, "/api/tune/tuner", json!({})).await;
    assert_eq!(s, 200, "tuner: {t}");
    assert!(count_cmd(&o, "G TUNE") > 0, "{:?}", sets(&o));
}

/// The same for a picture: the job reaches the station app.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_picture_goes_out() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    let (s, t) = post(&o, "/api/sstv/on", json!({"band": "20m"})).await;
    assert_eq!(s, 200, "{t}");
    let station = app::App::pair(&o).await;
    station.says(&o, None).await;
    let card = app::card("M2");
    let (s, t) = post(&o, "/api/sstv/send", card).await;
    assert_eq!(s, 200, "send: {t}");
    assert!(!station.says(&o, None).await["job"].is_null());
}
