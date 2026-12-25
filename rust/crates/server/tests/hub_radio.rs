//! What the hub does to the radio by itself, on both servers, each with a fake rigctld: more power for a repeated
//! report, the receive filter held open, the SWR guard. The same commands must reach the two radios, the same packets
//! WSJT-X, and the page must say the same. Only 127.0.0.1. Needs `tsx`.

#[path = "support/hub_both.rs"]
mod both;
#[path = "support/harness.rs"]
mod harness;
#[path = "support/hub_sides.rs"]
mod sides;

use both::*;
use sides::fake_rig::FakeRig;
use sides::*;
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::types::Status;

/// What changes the radio, and nothing that only reads it.
fn sets(r: &FakeRig) -> Vec<String> {
    r.commands()
        .into_iter()
        .filter(|c| {
            ["L ", "M ", "T ", "F ", "R ", "U "]
                .iter()
                .any(|p| c.starts_with(p))
        })
        .collect()
}

async fn until_both(ts: &Side, rs: &Side, what: &str, f: impl Fn(&[String]) -> bool) {
    let end = Instant::now() + Duration::from_secs(40);
    while !(f(&sets(&ts.rig)) && f(&sets(&rs.rig))) {
        assert!(
            Instant::now() < end,
            "{what}: Rust {:?}, TypeScript {:?}",
            sets(&rs.rig),
            sets(&ts.rig)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(sets(&rs.rig), sets(&ts.rig), "{what}");
}

fn with(f: impl FnOnce(&mut Status)) -> Act {
    let mut s = idle();
    f(&mut s);
    Act::Packet(status(&s))
}

/// Our report to K1ABC going out, or gone out.
fn report(transmitting: bool) -> Act {
    with(|s| {
        s.tx_enabled = true;
        s.transmitting = transmitting;
        s.dx_call = "K1ABC".into();
        s.tx_message = "K1ABC N0CALL R-11".into();
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

async fn until_time(at: u64) {
    tokio::time::sleep(Duration::from_millis(at.saturating_sub(now_ms()))).await;
}

/// The start of the next FT8 slot, waited for.
async fn next_slot() -> u64 {
    let at = (now_ms() / 15_000 + 1) * 15_000;
    until_time(at + 100).await;
    at
}

/// A decode of the slot that began at `slot`.
fn decode_of(slot: u64, message: &str, df: f64) -> Vec<u8> {
    w1giv_core::wsjtx::codec::decode(
        "w",
        &w1giv_core::wsjtx::types::Decode {
            is_new: true,
            time_ms: (slot % 86_400_000) as u32,
            snr: -11,
            dt: 0.1,
            df,
            mode: "~".into(),
            message: message.into(),
            low_confidence: false,
            off_air: false,
        },
    )
}

async fn pair(env: &[(&str, &str)]) -> (Theirs, Ours) {
    let ts = theirs(env, "").await;
    let patient = [env, &[("W1GIV_LOG_BUSY_MS", "5000")]].concat();
    let rs = ours(&patient, "").await;
    ts.connect(&idle()).await;
    rs.connect(&idle()).await;
    agree(&ts, &rs, "linked").await;
    (ts, rs)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeated_report_raises_the_power_and_a_halt_puts_it_back() {
    if skip() {
        return;
    }
    let (ts, rs) = pair(&[("RIGS_POLL_MS", "250")]).await;
    for s in [&*ts, &*rs] {
        s.rig.set(|r| {
            r.levels.insert("RFPOWER".into(), "0.29".into());
        });
    }
    // a whole transmission on the slot clock, and their report again in the slot after it
    let slot = next_slot().await;
    both(&ts, &rs, "transmitting", &report(true)).await;
    until_time(slot + 12_700).await;
    both(&ts, &rs, "sent", &report(false)).await;
    until_time(slot + 27_500).await;
    let again = Act::Packet(decode_of(slot + 15_000, "N0CALL K1ABC -11", 900.0));
    both(&ts, &rs, "their report again", &again).await;
    until_both(&ts, &rs, "more power", |c| {
        c.iter().any(|x| x == "L RFPOWER 0.500")
    })
    .await;
    agree(&ts, &rs, "boosted").await;
    both(
        &ts,
        &rs,
        "Halt",
        &Act::Post("/api/wsjtx/halt", serde_json::json!({})),
    )
    .await;
    both(&ts, &rs, "stopped", &with(|_| {})).await;
    until_both(&ts, &rs, "put back", |c| {
        c.iter().any(|x| x == "L RFPOWER 0.290")
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_narrow_receive_filter_is_opened_the_same() {
    if skip() {
        return;
    }
    let (ts, rs) = pair(&[("RIGS_POLL_MS", "250"), ("W1GIV_KEEPWIDE_EVERY_MS", "500")]).await;
    for s in [&*ts, &*rs] {
        s.rig.set(|r| {
            r.mode = "PKTUSB".into();
            r.passband = 1200;
        });
    }
    until_both(&ts, &rs, "opened", |c| !c.is_empty()).await;
    agree(&ts, &rs, "noted").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_high_swr_stops_the_transmission_the_same() {
    if skip() {
        return;
    }
    let (ts, rs) = pair(&[("RIGS_POLL_MS", "250")]).await;
    for s in [&*ts, &*rs] {
        s.rig.set(|r| {
            r.ptt = 1;
            r.swr = 6.0;
        });
    }
    let call = with(|s| {
        s.tx_enabled = true;
        s.transmitting = true;
        s.tx_message = "CQ N0CALL DM79".into();
    });
    both(&ts, &rs, "transmitting into a bad antenna", &call).await;
    ts.sent(HALT, 1).await;
    rs.sent(HALT, 1).await;
    agree(&ts, &rs, "stopped").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_transmission_left_keyed_by_a_silent_wsjtx_is_unkeyed_the_same() {
    if skip() {
        return;
    }
    let (ts, rs) = pair(&[("RIGS_POLL_MS", "250")]).await;
    for s in [&*ts, &*rs] {
        s.rig.set(|r| r.ptt = 1);
    }
    let call = with(|s| {
        s.tx_enabled = true;
        s.transmitting = true;
        s.tx_message = "CQ N0CALL DM79".into();
    });
    both(&ts, &rs, "transmitting", &call).await;
    // and WSJT-X is never heard from again
    until_long(&ts, &rs, |c| c.iter().any(|x| x == "T 0")).await;
}

async fn until_long(ts: &Side, rs: &Side, f: impl Fn(&[String]) -> bool) {
    let end = Instant::now() + Duration::from_secs(150);
    while !(f(&sets(&ts.rig)) && f(&sets(&rs.rig))) {
        assert!(
            Instant::now() < end,
            "not unkeyed: Rust {:?}, TypeScript {:?}",
            sets(&rs.rig),
            sets(&ts.rig)
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_heard_goes_to_psk_reporter_only_while_it_is_on() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_PSK_UPLOAD_MS", "200")], "").await;
    o.psk
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    o.connect(&idle()).await;
    let datagram_with = |call: &str| {
        let mut b = [0u8; 4096];
        o.psk
            .recv(&mut b)
            .ok()
            .filter(|&n| b[..n].windows(call.len()).any(|w| w == call.as_bytes()))
            .is_some()
    };
    let (s, t) = o
        .call(
            "POST",
            "/api/psk/upload",
            Some(serde_json::json!({ "on": false })),
        )
        .await;
    assert_eq!(s, 200, "{t}");
    o.wsjtx.send(&decode_at("CQ K1ABC FN42", -7, 2200.0));
    o.until("the decode", |v| {
        v["instances"][0]["decodes"]
            .as_array()
            .is_some_and(|d| d.len() == 1)
    })
    .await;
    let (s, t) = o
        .call(
            "POST",
            "/api/psk/upload",
            Some(serde_json::json!({ "on": true })),
        )
        .await;
    assert_eq!(s, 200, "{t}");
    o.wsjtx.send(&decode_at("CQ W1AW EM48", -9, 1900.0));
    let end = Instant::now() + Duration::from_secs(30);
    while !datagram_with("W1AW") {
        assert!(
            Instant::now() < end,
            "nothing reached PSK Reporter's stand-in"
        );
    }
    // the one heard while it was off never does
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        assert!(!datagram_with("K1ABC"));
    }
}
