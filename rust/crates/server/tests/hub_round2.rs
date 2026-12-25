//! Halt right after a band change, Halt beside a slow radio, a stop right after a contact, a click that does not go out,
//! the repeats beside a slow log, and a Halt whose body is late. A made-up WSJT-X and a fake rigctld on 127.0.0.1.
//! Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::fake_rig::How;
use sides::*;
use std::time::{Duration, Instant};

/// A band change asks for the radio's TUNE; a Halt pressed the moment it is taken in drops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_right_after_a_band_change_drops_the_auto_tune() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "100")], "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/tune/auto", json!({"on": true})).await;
    let h = hub(&o);
    for k in 0..40u32 {
        let hz = if k % 2 == 0 {
            7_074_000.0
        } else {
            14_074_000.0
        };
        h.test_age_asks(120_000.0);
        o.rig.set(|r| r.freq = hz as _);
        o.wsjtx.send(&status(&on(|s| s.dial_hz = hz)));
        let t = Instant::now();
        while h.json(0.0)["instances"][0]["status"]["dialHz"].as_f64() != Some(hz) {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "the band never showed"
            );
            std::hint::spin_loop();
        }
        assert!(h.halt(false).sent.is_ok());
        // the tuner is pressed 100 ms after a band change, when it is
        nap(250).await;
        assert_eq!(count_cmd(&o, "G TUNE"), 0, "round {k}: {:?}", sets(&o));
    }
    // and without a Halt it is pressed
    h.test_age_asks(120_000.0);
    o.rig.set(|r| r.freq = 7_074_000);
    o.wsjtx.send(&status(&on(|s| s.dial_hz = 7_074_000.0)));
    until_cmd(&o, "G TUNE", 1).await;
}

/// Halt answers at once while the job it stopped waits for the unkey of the Halt before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_does_not_wait_for_an_unkey_under_way() {
    if skip() {
        return;
    }
    let o = ours(&[("RIGS_TIMEOUT_MS", "20000")], "").await;
    o.connect(&idle()).await;
    let job = posting(&o, "/api/tune", json!({"watts": 5, "seconds": 8}));
    until_cmd(&o, "T 1", 1).await;
    // every unkey but the job's own takes 5 s: the job waits for the Halt's before it lets the radio go
    o.rig.rule("T 0", How::Others(5000), 0);
    let h = hub(&o);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(40) {
        let h = h.clone();
        let took = tokio::task::spawn_blocking(move || {
            let at = Instant::now();
            drop(h.halt(false));
            at.elapsed()
        })
        .await
        .unwrap();
        assert!(took < Duration::from_secs(2), "a Halt took {took:?}");
        nap(200).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(30), job).await;
}

/// A contact received in the last moment before a stop is kept, also when the stop falls where the events thread wakes
/// by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_contact_received_right_before_a_stop_is_kept() {
    if skip() {
        return;
    }
    let mut lost = vec![];
    for round in 0..40u64 {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        let h = hub(&o);
        let ticks = h.test_ticks();
        while h.test_ticks() == ticks {
            std::hint::spin_loop();
        }
        let t = Instant::now();
        let at = Duration::from_micros(496_000 + (round % 10) * 500);
        while t.elapsed() < at {
            std::hint::spin_loop();
        }
        o.wsjtx.send(&qso("K1ABC"));
        w1giv_server::stop(&o.app, Duration::from_secs(8)).await;
        nap(100).await;
        let logged =
            o.text("SELECT (SELECT COUNT(*) FROM qsos) + (SELECT COUNT(*) FROM wsjtx_pending)");
        if logged != "1" && !o.db.parent().unwrap().join("unlogged.adi").exists() {
            lost.push(round);
        }
    }
    assert!(lost.is_empty(), "lost in rounds {lost:?}");
}

/// A click that could not be sent calls nobody: a report from that station later is not answered by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_that_did_not_go_is_no_call() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    hub(&o).test_set_port("w", 0);
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 500, "{t}");
    nap(300).await;
    o.connect(&idle()).await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    nap(2000).await;
    assert_eq!(o.count(REPLY), 0, "{:?}", notes(&o.view().await));
    assert_eq!(o.count(CONFIGURE), 0);
}

/// The repeats of a Halt go out while a contact is slow to be written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_repeats_of_a_halt_do_not_wait_for_the_log() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&keyed()).await;
    let h = hub(&o);
    let held = h.test_hold_logging();
    o.wsjtx.send(&qso("K1ABC"));
    let before = o.count(HALT);
    assert_eq!(halt(&o).await.0, 200);
    nap(2500).await;
    let out = o.count(HALT) - before;
    drop(held);
    assert_eq!(out, 3, "the Halt and both repeats");
}

/// A Halt whose body never comes still stops WSJT-X, after a moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_whose_body_never_comes_still_halts() {
    use tokio::io::AsyncWriteExt;
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let addr = o.base.trim_start_matches("http://").to_string();
    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let before = o.count(HALT);
    let head = format!(
        "POST /api/wsjtx/halt HTTP/1.1\r\nhost: {addr}\r\nx-w1giv: 1\r\ncontent-type: application/json\r\ncontent-length: 40\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    let t = Instant::now();
    while o.count(HALT) == before {
        assert!(t.elapsed() < Duration::from_secs(15), "no Halt Tx");
        nap(20).await;
    }
}

/// The radio, the link and the writes share one time to stop: a log thread that hangs uses up only that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_keeps_to_one_deadline() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let h = hub(&o);
    let held = h.test_hold_logging();
    o.wsjtx.send(&qso("K1ABC"));
    nap(300).await;
    let t = Instant::now();
    w1giv_server::stop(&o.app, Duration::from_secs(3)).await;
    let took = t.elapsed();
    drop(held);
    assert!(took < Duration::from_secs(6), "the stop took {took:?}");
}
