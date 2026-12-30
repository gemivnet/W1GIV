//! A job on the radio (the scanner, the tuner, a memory write) takes it from WSJT-X: transmit is stopped and waited
//! for, and nothing planned before goes out. Also the CQ after a restart. Only 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::*;
use w1giv_core::wsjtx::codec;

/// The radio half asks the link to be quiet, as a scan or a tune does.
async fn quiet(o: &Ours) -> tokio::task::JoinHandle<Result<(), String>> {
    let side = o.app.radio.hub().unwrap();
    tokio::task::spawn_blocking(move || side.quiet(1))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_stops_wsjtx_and_waits_until_it_is_off() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let asked = quiet(&o).await;
    o.sent(HALT, 1).await;
    say(&o, &idle()).await;
    assert_eq!(asked.await.unwrap(), Ok(()));
    assert!(noted(&o, "tuned somewhere else").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_is_told_when_wsjtx_stays_on() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let said = quiet(&o).await.await.unwrap();
    assert!(said.is_err(), "it is still set to transmit");
}

/// What was planned before the job took the radio is dropped: a press of Enable Tx, and an answer that waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_planned_is_dropped_when_a_job_takes_the_radio() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    assert_eq!(click(&o, 1).await.0, 200);
    quiet(&o).await.await.unwrap().unwrap();
    ticks(&o, 2).await;
    assert!(!hub(&o).test_asked().1, "Enable Tx is to be pressed");

    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    next_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    // too late in our slot to start: the answer waits for the next one
    nap(9_000).await;
    assert_eq!(click(&o, 1).await.0, 200);
    assert_eq!(hub(&o).test_waiting(), 1);
    quiet(&o).await.await.unwrap().unwrap();
    let h = hub(&o);
    wait_for("the wait to end", || h.test_waiting() == 0).await;
    ticks(&o, 2).await;
    assert_eq!(o.count(REPLY), 0);
}

/// The tuner turns Enable Tx off before it keys.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tuner_turns_enable_tx_off() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &on(|s| s.tx_enabled = true)).await;
    let side = o.app.radio.hub().unwrap();
    tokio::task::spawn_blocking(move || side.halt_auto())
        .await
        .unwrap();
    o.sent(HALT, 1).await;
}

/// The CQ after a restart for 0 W is called again, but not while something holds the radio.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_is_not_called_again_while_held() {
    if skip() {
        return;
    }
    for held in [false, true] {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        if held {
            hub(&o).hold_feature("test", "a test holds the radio");
        }
        hub(&o).test_restarted("CQ N0CALL DM79", "20M");
        poll(&o).await;
        if held {
            ticks(&o, 2).await;
            assert_eq!(o.count(FREE_TEXT), 0);
            // given up by the restart's own rule, not stopped at the last moment
            assert!(!noted(&o, "Nothing was sent to WSJT-X").await);
        } else {
            o.sent(FREE_TEXT, 1).await;
        }
    }
}

/// Halt drops the CQ a restart was going to call again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_drops_the_cq_to_be_called_again() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    hub(&o).test_restarted("CQ N0CALL DM79", "20M");
    assert_eq!(halt(&o).await.0, 200);
    poll(&o).await;
    ticks(&o, 2).await;
    assert_eq!(o.count(FREE_TEXT), 0);
}

/// Stop CQ during a contact halts nothing, and still drops the CQ a restart was going to call again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_cq_in_a_contact_drops_the_cq_to_be_called_again() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    hub(&o).test_restarted("CQ N0CALL DM79", "20M");
    ok(&o, "/api/wsjtx/stop-cq", json!({})).await;
    assert_eq!(o.count(HALT), 0, "the contact is finished");
    say(&o, &idle()).await;
    poll(&o).await;
    ticks(&o, 2).await;
    assert_eq!(o.count(FREE_TEXT), 0);
}

/// A WSJT-X belongs to the address it was first heard from: another one speaking with its id changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_address_cannot_speak_for_a_wsjtx() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let port = o.view().await["listening"]["port"].as_u64().unwrap();
    let other = std::net::UdpSocket::bind("127.0.0.2:0").unwrap();
    let before = o.view().await["instances"].clone();
    let lie = on(|s| s.dial_hz = 7_074_000.0);
    other
        .send_to(&status(&lie), ("127.0.0.1", u16::try_from(port).unwrap()))
        .unwrap();
    // one of its own without a status, sent after it: once that is taken in, the other packet has been read
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    let after = o.view().await["instances"].clone();
    assert_eq!(after.as_array().map(Vec::len), Some(1), "{after}");
    assert!(!after.to_string().contains("7074000"), "{before} {after}");
}

/// An answer that waits for its slot is dropped when the operator sends something else meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_answer_gives_way_to_a_newer_click() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    next_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    nap(9_000).await;
    assert_eq!(click(&o, 1).await.0, 200);
    assert_eq!(hub(&o).test_waiting(), 1);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "TU", "send": true}),
    )
    .await;
    let h = hub(&o);
    wait_for("the wait to end", || h.test_waiting() == 0).await;
    ticks(&o, 2).await;
    assert_eq!(o.count(REPLY), 0, "{:?}", o.view().await);
}

/// With the log never read nobody knows who was worked: a station that calls is listed and not answered by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_answered_by_itself_while_the_log_was_never_read() {
    if skip() {
        return;
    }
    for unread in [false, true] {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
        ok(
            &o,
            "/api/wsjtx/freetext",
            json!({"text": "CQ N0CALL", "send": true}),
        )
        .await;
        if unread {
            o.sql("ALTER TABLE qsos RENAME TO qsos_away");
        }
        fresh_slot().await;
        give(&o, &decode_at("N0CALL K1ABC FN42", -7, 2200.0)).await;
        ticks(&o, 3).await;
        assert_eq!(o.count(REPLY) > 0, !unread, "unread {unread}");
        if unread {
            o.sql("ALTER TABLE qsos_away RENAME TO qsos");
        }
    }
}

/// A second WSJT-X on the same server.
fn second() -> Vec<u8> {
    codec::status("w2", &idle())
}

/// An answer that waits for its slot is dropped when the operator sends something with another WSJT-X meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_answer_gives_way_to_a_click_on_another_wsjtx() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    give(&o, &second()).await;
    next_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    nap(9_000).await;
    assert_eq!(click(&o, 1).await.0, 200);
    assert_eq!(hub(&o).test_waiting(), 1);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"id": "w2", "text": "TU", "send": true}),
    )
    .await;
    let h = hub(&o);
    wait_for("the wait to end", || h.test_waiting() == 0).await;
    ticks(&o, 2).await;
    assert_eq!(o.count(REPLY), 0, "{:?}", o.view().await);
}

/// A job is like a Halt for a WSJT-X that starts after it too: a click from before the job answers nobody there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_from_before_a_job_answers_nobody_on_a_new_wsjtx() {
    if skip() {
        return;
    }
    for job in [false, true] {
        let o = heard(&[]).await;
        assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
        assert_eq!(click(&o, 1).await.0, 200);
        o.sent(REPLY, 1).await;
        if job {
            quiet(&o).await.await.unwrap().unwrap();
        }
        give(&o, &second()).await;
        let replies = o.count(REPLY);
        give(&o, &decode_from("w2", "N0CALL W1AW FM18", -7, 900.0)).await;
        ticks(&o, 3).await;
        assert_eq!(
            o.count(REPLY) > replies,
            !job,
            "job {job}: {:?}",
            o.view().await
        );
    }
}
