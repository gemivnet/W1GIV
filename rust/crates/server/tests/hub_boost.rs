//! The power raised for a report that has to be sent again: never past a Halt or a hold that came meanwhile, and up
//! before the server's own repeat goes out. A made-up WSJT-X and a fake rigctld on 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use sides::*;
use w1giv_core::wsjtx::types::Status;

const UP: &str = "L RFPOWER 0.500";

fn report() -> Status {
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    s
}

fn after(enabled: bool) -> Status {
    let mut s = report();
    s.transmitting = false;
    s.tx_enabled = enabled;
    s
}

/// A report has gone out, and the radio is at 29 W.
async fn reported(env: &[(&str, &str)], before: &str) -> Ours {
    let o = ours(env, before).await;
    o.rig.set(|r| {
        r.levels.insert("RFPOWER".into(), "0.29".into());
    });
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    next_slot().await;
    say(&o, &report()).await;
    say(&o, &after(true)).await;
    o
}

/// Enable Tx off and on again by hand: the power is raised at once.
async fn again(o: &Ours) {
    say(o, &after(false)).await;
    say(o, &after(true)).await;
}

async fn pause_at(o: &Ours, what: &str) {
    hub(o).test_pause(what);
    again(o).await;
    let h = hub(o);
    wait_for("the raise to get there", || h.test_paused()).await;
}

async fn go_on(o: &Ours) {
    hub(o).test_go_on();
    let h = hub(o);
    wait_for("the raise to end", || !h.test_boost_busy()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_raises_the_power() {
    if skip() {
        return;
    }
    let o = reported(&[], "").await;
    again(&o).await;
    until_cmd(&o, UP, 1).await;
}

/// A Halt between the old power being written down and the new one being set: the radio is not touched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_power_is_not_raised_past_a_halt() {
    if skip() {
        return;
    }
    let o = reported(&[], "").await;
    pause_at(&o, "kept").await;
    halt(&o).await;
    go_on(&o).await;
    assert_eq!(count_cmd(&o, UP), 0, "{:?}", sets(&o));
}

/// A hold taken while the radio was being read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_power_is_not_raised_past_a_hold() {
    if skip() {
        return;
    }
    let o = reported(&[], "").await;
    pause_at(&o, "raising").await;
    hub(&o).hold_feature("test", "a test holds the radio");
    go_on(&o).await;
    assert_eq!(count_cmd(&o, UP), 0, "{:?}", sets(&o));
}

/// Their report again after our last allowed call: the power goes up, and the server's repeat follows as soon as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_power_is_up_before_the_servers_own_repeat() {
    if skip() {
        return;
    }
    let one_try = "INSERT OR REPLACE INTO state (k, v) VALUES ('wsjtx.tries', '1'), ('wsjtx.tries.first', '1')";
    // the wait for the power never runs out by itself here
    let o = reported(&[("W1GIV_BOOST_WAIT_MS", "3600000")], one_try).await;
    ticks(&o, 1).await;
    say(&o, &after(false)).await;
    assert_eq!(count_cmd(&o, UP), 0);
    give(&o, &decode_at("N0CALL K1ABC -09", -7, 2200.0)).await;
    o.sent(REPLY, 1).await;
    assert_eq!(count_cmd(&o, UP), 1, "{:?}", sets(&o));
}

/// A job takes the radio while the server's own repeat waits for the power: the repeat is not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_servers_own_repeat_is_not_sent_past_a_job() {
    if skip() {
        return;
    }
    let one_try = "INSERT OR REPLACE INTO state (k, v) VALUES ('wsjtx.tries', '1'), ('wsjtx.tries.first', '1')";
    let o = reported(&[("W1GIV_BOOST_WAIT_MS", "3600000")], one_try).await;
    ticks(&o, 1).await;
    say(&o, &after(false)).await;
    hub(&o).test_pause("kept");
    give(&o, &decode_at("N0CALL K1ABC -09", -7, 2200.0)).await;
    let h = hub(&o);
    wait_for("the raise to get there", || h.test_paused()).await;
    let side = o.app.radio.hub().unwrap();
    tokio::task::spawn_blocking(move || side.quiet(1))
        .await
        .unwrap()
        .unwrap();
    go_on(&o).await;
    ticks(&o, 3).await;
    assert_eq!(o.count(REPLY), 0, "{:?}", o.view().await);
}

/// The old power cannot be written down: the radio stays as it is, since nothing could put it back after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_power_is_not_raised_when_the_old_one_cannot_be_written_down() {
    if skip() {
        return;
    }
    let o = reported(&[], "").await;
    o.sql("CREATE TRIGGER no_boost BEFORE INSERT ON state WHEN NEW.k = 'wsjtx.boosted' BEGIN SELECT RAISE(ABORT, 'no'); END");
    again(&o).await;
    let h = hub(&o);
    ticks(&o, 3).await;
    wait_for("the raise to end", || !h.test_boost_busy()).await;
    assert_eq!(count_cmd(&o, UP), 0, "{:?}", sets(&o));
}

/// A power the operator sets while it is raised is theirs: the old one is not put back over it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_power_set_by_the_operator_is_not_overwritten() {
    if skip() {
        return;
    }
    for set in [false, true] {
        let o = reported(&[], "").await;
        again(&o).await;
        until_cmd(&o, UP, 1).await;
        if set {
            say(&o, &after(false)).await;
            // the same watts as the raise: what the radio reads cannot tell the two apart
            ok(&o, "/api/rigs/active/set", serde_json::json!({"power": 50})).await;
        }
        halt(&o).await;
        if set {
            ticks(&o, 4).await;
            assert_eq!(count_cmd(&o, "L RFPOWER 0.290"), 0, "{:?}", sets(&o));
        } else {
            until_cmd(&o, "L RFPOWER 0.290", 1).await;
        }
    }
}

/// The drive each band was left at is read at the start and set when the station app polls.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_drive_of_the_band_comes_back_after_a_restart() {
    if skip() {
        return;
    }
    let seed = "INSERT OR REPLACE INTO state (k, v) VALUES ('wsjtx.drive', '20M=0.41,40M=0.3')";
    let o = ours(&[], seed).await;
    o.connect(&idle()).await;
    let body = || Some(serde_json::json!({ "volume": 0.3, "hold": true }));
    let (code, text) = o.call("POST", "/api/wsjtx/audio", body()).await;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!((code, v["volume"].as_f64()), (200, Some(0.41)), "{text}");
    let (_, text) = o.call("POST", "/api/wsjtx/audio", body()).await;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(v["volume"].is_null(), "once: {text}");
}
