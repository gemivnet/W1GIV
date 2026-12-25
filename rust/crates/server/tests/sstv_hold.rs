//! A hold that arrives between a picture's first look and its taking the rig, against a fake WSJT-X side and a fake
//! rigctld on 127.0.0.1.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::*;
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};
use w1giv_server::radio::sstv_send;

fn object(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

/// A Martin M2 picture, all black.
fn picture() -> Map<String, Value> {
    object(
        json!({ "mode": "M2", "width": 320, "height": 256, "rgb": "A".repeat(320 * 256 * 4), "kind": "cq" }),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_placed_just_after_the_first_look_stops_the_picture() {
    if skip() {
        return;
    }
    let on = r#"INSERT OR REPLACE INTO state (k, v) VALUES ('sstv.on',
        '{"since":"2026-01-01T00:00:00.000Z","band":"20M","freq":14230000,"back":{"freq":14074000,"mode":"PKTUSB"}}')"#;
    let o = ours_after(&[], on).await;
    o.side.rig.set(|s| {
        s.freq = 14_230_000;
        s.mode = "PKTUSB".into();
    });
    // what the watchdog's start would do, which this test has no use for
    o.app
        .radio
        .sstv
        .started
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let app = o.app.clone();
    let send = move || {
        sstv_send::agent_poll(&app, &object(json!({ "canPlay": true })), true);
        sstv_send::start_send(&app, &picture(), app.radio.sstv.stops_seen())
    };
    // the radio answers, and a picture goes: then stop it, so that the next try starts from nothing
    let end = Instant::now() + Duration::from_secs(60);
    while let Err(e) = send() {
        assert!(Instant::now() < end, "never sent: {e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    sstv_send::stop(&o.app, "stopped");
    sstv_send::wait_free(&o.app);
    // as the analyzer does it: it looked for a job on the radio before this one took the lease, and holds now
    let hub = o.hub.clone();
    *o.hub.hook.lock().unwrap() = Some((
        "held_reason",
        Box::new(move || *hub.held.lock().unwrap() = Some("the NanoVNA is measuring".into())),
    ));
    let refused = format!(
        "{:?}",
        send().expect_err("the picture went out past the hold")
    );
    assert!(
        refused.contains("transmitting is held: the NanoVNA is measuring"),
        "{refused}"
    );
    assert_eq!(o.app.radio.holder(1), None, "the rig is kept");
}
