//! What the hub keeps of the log and the settings: read on time whatever else is slow, never undone by an older
//! reading, and nothing forgotten because a reading failed. Only 127.0.0.1. Needs `tsx` for the seed.

// a test holds the settings' lock over awaits on purpose: that is what keeps the hub's thread from storing them
#![allow(clippy::await_holding_lock)]

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::{Value, json};
use sides::fake_rig::How;
use sides::*;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The settings are read on a thread of their own: the TypeScript server not answering for the spots holds them up
/// not at all, and they are read again and again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_settings_are_read_again_while_the_spots_are_not_answered() {
    if skip() {
        return;
    }
    HANG.store(true, Ordering::SeqCst);
    let env = [
        ("W1GIV_POTA_ASK_MS", "20"),
        ("W1GIV_POTA_TIMEOUT_MS", "600000"),
        ("W1GIV_HUB_ENV_MS", "20"),
    ];
    let o = ours(&env, "").await;
    o.connect(&idle()).await;
    // the ask is under way, and stays so
    wait_for("the ask for spots", || {
        ASKED
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("/api/spots"))
    })
    .await;
    ok(&o, "/api/psk/upload", json!({"on": false})).await;
    // changed behind the server's back: only a reading of the settings brings it in
    for (n, on) in ["on", "off", "on"].into_iter().enumerate() {
        o.sql(&format!(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('psk.upload', '{on}')"
        ));
        let asked = Instant::now();
        for k in 0u32.. {
            // a call not used before: each is reported once
            let call = format!(
                "W{n}{}{}AW",
                (b'A' + (k / 26 % 26) as u8) as char,
                (b'A' + (k % 26) as u8) as char
            );
            let before = queued_reports(&o).await.as_u64().unwrap();
            give(&o, &decode_at(&format!("CQ {call} FM18"), -7, 900.0)).await;
            let now = queued_reports(&o).await.as_u64().unwrap();
            // "off" is seen when what waited is dropped or nothing more is added
            if (on == "on" && now > before) || (on == "off" && now <= before) {
                break;
            }
            assert!(
                asked.elapsed() < Duration::from_secs(60),
                "psk {on} not seen"
            );
            nap(20).await;
        }
    }
}

/// Which radio is the active one cannot be read: it stays the one known, and that one being off still refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_radio_stays_the_active_one_when_that_cannot_be_read() {
    if skip() {
        return;
    }
    let o = heard(&[("RIGS_POLL_MS", "250")]).await;
    let (_, t) = o.call("GET", "/api/rigs/active/state", None).await;
    assert!(t.contains("online"), "{t}");
    for c in o.rig.commands() {
        o.rig.rule(&c, How::Close, 0);
    }
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let (_, t) = o.call("GET", "/api/rigs/active/state", None).await;
        if t.contains("offline") {
            break;
        }
        assert!(Instant::now() < end, "the radio never read as off: {t}");
        nap(100).await;
    }
    o.sql("ALTER TABLE rigs_rigs RENAME TO rigs_elsewhere");
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 422, "{t}");
    assert!(t.contains("off or not answering"), "{t}");
    assert_eq!(o.count(REPLY), 0);
}

async fn queued_reports(o: &Side) -> Value {
    serde_json::from_str::<Value>(&o.call("GET", "/api/psk/upload", None).await.1).unwrap()["queued"]
        .clone()
}

/// Switched off while the settings are being read: the older reading does not switch it on again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn psk_reporter_switched_off_stays_off_whatever_was_being_read() {
    if skip() {
        return;
    }
    // no reading but the one a click makes
    let o = ours(&[("W1GIV_HUB_ENV_MS", "3600000")], "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/psk/upload", json!({"on": true})).await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 900.0)).await;
    assert_eq!(queued_reports(&o).await, 1);
    let h = hub(&o);
    let hold = h.test_hold_env();
    let asked = posting(&o, "/api/wsjtx/reply", json!({"seq": 999}));
    wait_for("a reading", || h.test_env_waiting()).await;
    ok(&o, "/api/psk/upload", json!({"on": false})).await;
    assert_eq!(queued_reports(&o).await, 0);
    drop(hold);
    assert_eq!(asked.await.unwrap().0, 422);
    give(&o, &decode_at("CQ W1AW FM18", -7, 900.0)).await;
    assert_eq!(queued_reports(&o).await, 0, "reported while switched off");
}

/// Switched off behind this server's back: nothing that waited is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_goes_to_psk_reporter_once_the_log_says_off() {
    if skip() {
        return;
    }
    let env = [
        ("W1GIV_HUB_ENV_MS", "3600000"),
        ("W1GIV_PSK_UPLOAD_MS", "1500"),
    ];
    let o = ours(&env, "").await;
    o.psk.set_nonblocking(true).unwrap();
    o.connect(&idle()).await;
    ok(&o, "/api/psk/upload", json!({"on": true})).await;
    o.sql("INSERT OR REPLACE INTO state (k, v) VALUES ('psk.upload', 'off')");
    give(&o, &decode_at("CQ K1ABC FN42", -7, 900.0)).await;
    let end = Instant::now() + Duration::from_secs(20);
    while queued_reports(&o).await != 0 {
        assert!(Instant::now() < end, "the report stayed");
        nap(20).await;
    }
    let mut b = [0u8; 2048];
    assert!(o.psk.recv(&mut b).is_err(), "a report went out");
}

/// The worked list could not be read for one decode after a new QSO: the next one asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_qso_is_not_forgotten_when_the_worked_list_cannot_be_read() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_SPOTS_MARKS_MS", "3600000")], "").await;
    o.connect(&idle()).await;
    let needed = |v: &Value, n: usize| v["instances"][0]["decodes"][n]["needed"].clone();
    give(&o, &decode_at("CQ DL1XYZ JO31", -7, 900.0)).await;
    let before = needed(&o.view().await, 0);
    assert!(before.is_string(), "{before}");
    // WSJT-X logs a contact with them (never heard calling us, so it is logged by hand below)
    let adif = "<CALL:6>DL1XYZ<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>20260101<TIME_ON:6>130000<STATION_CALLSIGN:6>N0CALL<EOR>";
    let logged = o.text("SELECT COUNT(*) FROM qsos");
    give(&o, &decode_at("N0CALL DL1XYZ -07", -7, 900.0)).await;
    give(&o, &w1giv_core::wsjtx::codec::adif("w", adif)).await;
    wait_for("the QSO", || o.text("SELECT COUNT(*) FROM qsos") != logged).await;
    o.sql("ALTER TABLE qsos RENAME TO qsos_elsewhere");
    give(&o, &decode_at("CQ K1ABC FN42", -7, 1100.0)).await;
    o.sql("ALTER TABLE qsos_elsewhere RENAME TO qsos");
    give(&o, &decode_at("CQ DL1XYZ JO31", -7, 900.0)).await;
    let after = needed(&o.view().await, 3);
    assert_ne!(after, before, "the worked list is the old one");
}
