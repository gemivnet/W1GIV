//! What the second review's breakages showed untested in the hub. Only 127.0.0.1, invented calls. Needs `tsx` for the
//! seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::{Value, json};
use sides::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::types::Status;
use w1giv_server::radio::Hub as RadioHub;

const NO_ACK: &str = "DELETE FROM state WHERE k = 'operator.ack'";
/// Settings are read only when a test says so or something may key.
const QUIET: &[(&str, &str)] = &[("W1GIV_HUB_ENV_MS", "3600000")];

async fn cq(o: &Ours) {
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    let body = json!({"text": "CQ N0CALL", "send": true});
    ok(o, "/api/wsjtx/freetext", body).await;
}

fn run_of(v: &Value) -> Value {
    v["instances"][0]["run"].clone()
}

/// Of two readings of the settings the one begun later counts, whichever ends first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_reading_of_the_acceptance_never_overwrites_a_newer_one() {
    if skip() {
        return;
    }
    // (the older one, the newer one): true reads all the settings, false only what decides about keying
    for (older, newer) in [(false, true), (true, false), (true, true)] {
        let o = ours(QUIET, "").await;
        o.connect(&idle()).await;
        let h = hub(&o);
        h.test_read(true);
        assert!(h.test_env_ack());
        let what = if older { "env read" } else { "gate read" };
        h.test_pause_first(what);
        let held = {
            let h = h.clone();
            std::thread::spawn(move || h.test_read(older))
        };
        wait_for("the older reading", || h.test_paused()).await;
        o.sql(NO_ACK);
        h.test_read(newer);
        assert!(!h.test_env_ack(), "{older} {newer}");
        h.test_go_on();
        held.join().unwrap();
        nap(100).await;
        assert!(!h.test_env_ack(), "the older reading won: {older} {newer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_acceptance_that_cannot_be_read_counts_as_none() {
    if skip() {
        return;
    }
    let o = ours(QUIET, "").await;
    o.connect(&idle()).await;
    let h = hub(&o);
    h.test_read(false);
    assert!(h.test_env_ack());
    // a log of a newer W1GIV is not read
    o.sql("PRAGMA user_version = 999");
    h.test_forget_gate_log();
    h.test_read(false);
    assert!(!h.test_env_ack());
}

/// The answer to a click did not go: the Enable Tx asked for on an earlier click of it is not pressed either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_answer_takes_back_an_earlier_press_of_enable_tx() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    let there = on(|s| s.dx_call = "K1ABC".into());
    o.connect(&there).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    poll(&o).await;
    let h = hub(&o);
    assert_eq!(click(&o, 1).await.0, 200);
    say(&o, &there).await;
    wait_for("the press to be asked", || h.test_asked().1).await;
    h.test_set_port("w", 0);
    assert_eq!(click(&o, 1).await.0, 500);
    assert!(!h.test_asked().1, "Enable Tx is still to be pressed");
}

/// One packet of an answer cannot be sent: none of those after it goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_more_of_an_answer_goes_after_a_packet_that_did_not() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&on(|s| s.dx_call = "W9XYZ".into())).await;
    fresh_slot().await;
    // to answer their report with Tx off, their CQ is answered first and the report after it
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    hub(&o).test_fail_next_send();
    let (s, t) = click(&o, 2).await;
    assert_eq!(s, 500, "{t}");
    ticks(&o, 2).await;
    assert_eq!(o.count(REPLY), 0);
}

/// A click for the next slot is answered at once, not when the slot comes; an answer that then cannot be sent is not
/// noted as made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_for_the_next_slot_is_told_at_once() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    next_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    nap(9_000).await;
    let t = Instant::now();
    assert_eq!(click(&o, 1).await.0, 200);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    let h = hub(&o);
    assert_eq!(h.test_waiting(), 1);
    h.test_set_port("w", 0);
    wait_for("the wait to end", || h.test_waiting() == 0).await;
    ticks(&o, 2).await;
    let said = notes(&o.view().await);
    assert!(!said.iter().any(|n| n.starts_with("Answered")), "{said:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_under_stop_cq_that_did_not_go_is_said() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    cq(&o).await;
    hub(&o).test_set_port("w", 0);
    let (s, t) = post(&o, "/api/wsjtx/stop-cq", json!({})).await;
    assert_eq!(s, 500, "{t}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_configure_that_did_not_go_is_said() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    hub(&o).test_set_port("w", 0);
    let (s, t) = post(&o, "/api/wsjtx/configure", json!({"mode": "FT4"})).await;
    assert_eq!(s, 500, "{t}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_cq_that_did_not_go_ends_the_run() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let h = hub(&o);
    h.test_restarted("CQ N0CALL DM79", "20M");
    h.test_resume_run();
    h.test_set_port("w", 0);
    poll(&o).await;
    assert!(run_of(&o.view().await).is_null());
}

/// Each CQ of a run is over once it has gone: the run calls again after the next one too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_run_calls_again_and_again() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    cq(&o).await;
    let texts = || o.count(FREE_TEXT);
    let first = texts();
    for (n, call) in [(1, "K1ABC"), (2, "W1AW")] {
        // our 73 goes out, and WSJT-X turns Enable Tx off after it
        let mut s: Status = keyed();
        s.tx_message = format!("{call} N0CALL 73");
        s.dx_call = call.into();
        say(&o, &s).await;
        s.transmitting = false;
        say(&o, &s).await;
        s.tx_enabled = false;
        say(&o, &s).await;
        let end = Instant::now() + Duration::from_secs(40);
        while texts() < first + n {
            assert!(
                Instant::now() < end,
                "CQ {n} was not called again: {}",
                o.view().await["instances"][0]
            );
            assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
            // the station app is there
            poll(&o).await;
            nap(200).await;
        }
    }
}

/// A server that stops starts no radio job.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_job_starts_once_the_hub_stops() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let h = hub(&o);
    let ran = Arc::new(AtomicBool::new(false));
    h.test_job(ran.clone());
    wait_for("a job", || ran.load(Ordering::SeqCst)).await;
    let port = h.port();
    h.stop_link();
    let ran = Arc::new(AtomicBool::new(false));
    h.test_job(ran.clone());
    nap(300).await;
    assert!(!ran.load(Ordering::SeqCst));
    // and the socket is closed, though the hub is still there
    let end = Instant::now() + Duration::from_secs(5);
    while std::net::UdpSocket::bind(("0.0.0.0", port)).is_err() {
        assert!(Instant::now() < end, "port {port} is still held");
        nap(20).await;
    }
}

/// A radio job still running is not started a second time by the clock.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clocked_radio_jobs_do_not_pile_up() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_KEEPWIDE_EVERY_MS", "20")], "").await;
    let h = hub(&o);
    h.test_pause("job filter");
    wait_for("the job", || h.test_paused()).await;
    nap(500).await;
    let n = h.test_arrived();
    h.test_go_on();
    assert_eq!(n, 1);
}

/// A job that takes a radio which is not the one WSJT-X uses leaves WSJT-X alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_on_another_radio_does_not_stop_wsjtx() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&on(|s| s.tx_enabled = true)).await;
    let before = o.count(HALT);
    let h = hub(&o);
    tokio::task::spawn_blocking(move || h.quiet(99))
        .await
        .unwrap()
        .unwrap();
    ticks(&o, 2).await;
    assert_eq!(o.count(HALT), before);
}

/// The switch of PSK Reporter cannot be read: what waits is kept, not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_goes_to_psk_reporter_while_its_switch_cannot_be_read() {
    if skip() {
        return;
    }
    // with the log readable the report goes: without that this would show nothing
    for readable in [true, false] {
        let env = [
            ("W1GIV_HUB_ENV_MS", "3600000"),
            ("W1GIV_PSK_UPLOAD_MS", "1500"),
        ];
        let o = ours(&env, "").await;
        o.psk.set_nonblocking(true).unwrap();
        o.connect(&idle()).await;
        ok(&o, "/api/psk/upload", json!({"on": true})).await;
        fresh_slot().await;
        // before the report is there: a send can fall due at any moment, and until then it is right to send
        if !readable {
            o.sql("ALTER TABLE state RENAME TO state_away");
        }
        give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
        nap(3_500).await;
        let sent = || o.psk.recv(&mut [0u8; 2000]).is_ok();
        let first = sent();
        if !readable {
            o.sql("ALTER TABLE state_away RENAME TO state");
        }
        assert_eq!(first, readable, "readable {readable}");
        if !readable {
            // kept, not lost: it goes once the switch reads on again
            wait_for("the report that waited", sent).await;
        }
    }
}

/// A contact logged without a power, with no transmission measured: the radio's setting read a moment ago is used.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_logged_qso_gets_the_radios_power_setting() {
    if skip() {
        return;
    }
    let o = ours(&[("RIGS_POLL_MS", "100")], "").await;
    o.rig.set(|r| {
        r.levels.insert("RFPOWER".into(), "0.29".into());
    });
    o.connect(&idle()).await;
    let w = w1giv_server::radio::rig_watch::watcher(&o.app, 1);
    let end = Instant::now() + Duration::from_secs(20);
    while w.touch(&o.app)["power"].as_f64().is_none() {
        assert!(Instant::now() < end, "no power read");
        nap(100).await;
    }
    give(&o, &qso("K1ABC")).await;
    // a station never heard: it waits, as it will be logged
    let fields =
        || o.text("SELECT COALESCE((SELECT adif FROM wsjtx_pending WHERE call = 'K1ABC'), '')");
    wait_for("the QSO", || !fields().is_empty()).await;
    assert!(fields().contains("TX_PWR"), "{}", fields());
}

/// A contact the operator threw away is not logged again by the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_discarded_contact_is_remembered() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    // a station never heard: the contact waits for the operator
    give(&o, &qso("K1ABC")).await;
    let id = || o.text("SELECT COALESCE((SELECT id FROM wsjtx_pending WHERE call = 'K1ABC'), '')");
    wait_for("the QSO to wait", || !id().is_empty()).await;
    let (s, t) = o
        .call("DELETE", &format!("/api/wsjtx/pending/{}", id()), None)
        .await;
    assert_eq!(s, 200, "{t}");
    assert!(w1giv_server::digital::pending::was_discarded(
        &o.app, "K1ABC", "20m", 0
    ));
}
