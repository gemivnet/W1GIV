//! Never retuning a keyed radio: scans, what they leave behind, the tracker, memories and the 60 m mending, on this
//! server alone against a fake rigctld on 127.0.0.1.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use w1giv_server::radio::{self as unit};

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < end, "never {what}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn noted(o: &Ours, text: &str) -> bool {
    o.hub.notes.lock().unwrap().iter().any(|n| n.contains(text))
}

fn marker(o: &Ours) -> String {
    o.side
        .sql_text("SELECT v FROM state WHERE k = 'tune.keyed'")
}

/// Wait for `more` further PTT questions: whatever a job does between two of them is done by then.
async fn asked_again(rig: &FakeRig, more: usize) {
    let n = rig.count("t") + more;
    wait_until(rig, "asked again", move |l| {
        l.iter().filter(|s| s.cmd == "t").count() >= n
    })
    .await;
}

/// Everything sent from `from` on that moves the dial or changes what is set.
fn retunes(rig: &FakeRig, from: usize) -> Vec<String> {
    rig.commands()[from..]
        .iter()
        .filter(|c| {
            ["F ", "M ", "I ", "X ", "S ", "E ", "V "]
                .iter()
                .any(|p| c.starts_with(p))
        })
        .cloned()
        .collect()
}

fn key_the(rig: &FakeRig) {
    // (and nothing out of Hamlib's memory, which an earlier reading is still in)
    rig.set(|s| (s.ptt, s.said) = (1, None));
}

// ── never retune a keyed radio ──────────────────────────────────────────────────────────────────────────────────

fn range() -> Option<Value> {
    Some(
        json!({ "range": { "fromHz": 146000000, "toHz": 148000000, "stepHz": 20000, "mode": "FM" } }),
    )
}

async fn scanning(o: &Ours, path: &str, body: Option<Value>) {
    let (status, text) = o.side.call("POST", path, body).await;
    assert_eq!(status, 200, "{text}");
    wait_until(&o.side.rig, "scanning", |l| {
        l.iter().filter(|s| s.cmd.starts_with("F ")).count() >= 3
    })
    .await;
}

safety!(
    a_scan_holds_still_and_is_not_put_back_while_the_radio_is_keyed,
    {
        for (start, stop) in [
            ("/api/scanner/start", "/api/scanner/stop"),
            ("/api/noise/scan", "/api/noise/scan/stop"),
        ] {
            let o = ours(&[("W1GIV_RECEIVE_WAIT_MS", "500")]).await;
            o.side.rig.set(|s| {
                s.levels.insert("STRENGTH".into(), "-60".into());
            });
            let body = start.contains("scanner").then(range).flatten();
            scanning(&o, start, body).await;
            key_the(&o.side.rig);
            // a step that was under way ends at its next look
            asked_again(&o.side.rig, 2).await;
            let from = o.side.rig.log().len();
            asked_again(&o.side.rig, 4).await;
            assert_eq!(retunes(&o.side.rig, from), Vec::<String>::new(), "{start}");
            o.side.call("POST", stop, None).await;
            assert_eq!(retunes(&o.side.rig, from), Vec::<String>::new(), "{stop}");
        }
    }
);

/// What a scan that could not put the radio back leaves behind.
fn left_over(o: &Ours, tuner: &str) {
    let v = json!({ "rig": 1, "before": { "freq": 14074000, "mode": "USB", "passband": 2400, "tuner": tuner }, "last": 7000000 });
    o.side.sql(&format!(
        "INSERT INTO state (k, v) VALUES ('noise.restore', '{v}') ON CONFLICT(k) DO UPDATE SET v = excluded.v"
    ));
}

async fn restore(o: &Ours) -> Option<&'static str> {
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || {
        unit::rig_noise::restore_leftover(&app).map_err(|e| e.message())
    })
    .await
    .unwrap()
    .unwrap()
}

safety!(a_scan_left_over_is_not_put_back_on_a_keyed_radio, {
    let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
    o.side.rig.set(|s| (s.freq, s.ptt) = (7_000_000, 1));
    left_over(&o, "0");
    assert_eq!(restore(&o).await, None);
    assert_eq!(retunes(&o.side.rig, 0), Vec::<String>::new());
    o.side.rig.set(|s| (s.ptt, s.said) = (0, None));
    assert_eq!(restore(&o).await, Some("put back"));
    assert_eq!(o.side.rig.state().freq, 14_074_000);
});

/// The position of the first `T 0` after the tuner was switched on, checked to come before the tuner is switched off.
fn unkeyed_before_the_tuner_went_off(sent: &[String]) {
    let on = first(sent, "U TUNER 1");
    let off = after(sent, on, "T 0").expect("T 0");
    let bypass = after(sent, on, "U TUNER 0").expect("U TUNER 0");
    assert!(off < bypass, "{sent:?}");
}

safety!(a_radio_keyed_by_its_tuner_is_unkeyed_first, {
    for deaf in [false, true] {
        let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
        o.side
            .rig
            .set(|s| (s.freq, s.stuck, s.keys_on) = (7_000_000, deaf, Some("U TUNER 1")));
        left_over(&o, "1");
        restore(&o).await;
        unkeyed_before_the_tuner_went_off(&o.side.rig.commands());
        assert_eq!(o.side.rig.state().ptt, u8::from(deaf));
        if deaf {
            // handed to the rescue, under its own lease
            until("told", || {
                noted(&o, "did not confirm that its transmitter is off")
            })
            .await;
            assert_eq!(marker(&o), "1");
            assert_eq!(unit::keying(&o.app).as_deref(), Some("the tune carrier"));
            assert!(unit::acquire(&o.app, 1, "somebody").is_err());
            let n = o.side.rig.count("T 0");
            let rig = o.side.rig.clone();
            until("still trying", || rig.count("T 0") > n).await;
            o.side.rig.set(|s| s.stuck = false);
            until("off", || marker(&o).is_empty()).await;
        }
    }
});

safety!(a_noise_scan_whose_tuner_keys_the_radio_unkeys_it, {
    for (on, deaf) in [
        ("U TUNER 1", false),
        ("U TUNER 1", true),
        ("U TUNER 0", false),
    ] {
        let o = ours(&[]).await;
        o.side.rig.set(|s| (s.stuck, s.keys_on) = (deaf, Some(on)));
        let (status, text) = o.side.call("POST", "/api/noise/scan", None).await;
        assert_eq!(status, 200, "{text}");
        if on == "U TUNER 1" {
            wait_until(&o.side.rig, "scanning", |l| {
                l.iter().filter(|s| s.cmd.starts_with("F ")).count() >= 2
            })
            .await;
            o.side.call("POST", "/api/noise/scan/stop", None).await;
            unkeyed_before_the_tuner_went_off(&o.side.rig.commands());
        } else {
            wait_for(&o.side.rig, "T 0").await;
            let v = poll(&o.side, "/api/noise", |v| v["scan"]["status"] != "scanning").await;
            assert!(
                v.to_string()
                    .contains("keyed when the tuner was switched to bypass"),
                "{v}"
            );
            assert_eq!(o.side.rig.count("F 7000000"), 0);
        }
        if deaf {
            until("told", || {
                noted(&o, "did not confirm that its transmitter is off")
            })
            .await;
            assert_eq!(marker(&o), "1");
            o.side.rig.set(|s| s.stuck = false);
            until("off", || marker(&o).is_empty()).await;
        } else {
            assert_eq!(o.side.rig.state().ptt, 0);
        }
    }
});

safety!(a_noise_scan_says_it_left_no_band_changed, {
    let o = ours(&[]).await;
    scanning(&o, "/api/noise/scan", None).await;
    let v: Value = serde_json::from_str(&o.side.call("GET", "/api/noise", None).await.1).unwrap();
    assert_eq!(v["scan"]["before"]["bands"], json!([]), "{v}");
    o.side.call("POST", "/api/noise/scan/stop", None).await;
});

safety!(a_memory_is_not_selected_on_a_keyed_radio, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.ptt = 1);
    let (status, text) = o
        .side
        .call("POST", "/api/rigs/1/memory", Some(json!({ "channel": 5 })))
        .await;
    assert!(status != 200, "{text}");
    assert_eq!(retunes(&o.side.rig, 0), Vec::<String>::new());
});

// The WSJT-X side clears a repeater shift through this.
safety!(a_keyed_radio_keeps_its_repeater_shift, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.ptt = 1);
    let app = o.app.clone();
    let got =
        tokio::task::spawn_blocking(move || w1giv_server::radio::rig_set::set_simplex(&app, 1))
            .await
            .unwrap();
    assert!(got.is_err());
    assert!(
        !o.side
            .rig
            .commands()
            .iter()
            .any(|c| c.starts_with("\\set_"))
    );
});

// On 60 m already, the mode is refused and the radio is on the air by then: nothing is retuned to mend it.
safety!(a_half_done_change_on_60_m_is_not_undone_on_a_keyed_radio, {
    let o = ours(&[]).await;
    o.side
        .rig
        .set(|s| (s.freq, s.mode, s.keys_on) = (5_357_000, "FM".into(), Some("M ")));
    o.side.rig.rule("M", How::Refuse(-9), 1);
    let body = json!({ "freq": 5357000, "mode": "USB" });
    let (status, text) = o.side.call("POST", "/api/rigs/1/set", Some(body)).await;
    assert!(
        status != 200 && text.contains("may be transmitting"),
        "{text}"
    );
    let sent = o.side.rig.commands();
    let from = first(&sent, "M USB 0");
    assert_eq!(
        retunes(&o.side.rig, from + 1),
        Vec::<String>::new(),
        "{sent:?}"
    );
});

safety!(a_tracker_does_not_retune_a_keyed_radio, {
    let now = during_a_pass().await;
    let o = ours(&[("W1GIV_FAKE_NOW", now.as_str())]).await;
    o.side.sql(ELEMENTS);
    let body = json!({ "norad": 25544, "intervalS": 1 });
    let (status, text) = o.side.call("POST", "/api/sats/track", Some(body)).await;
    assert_eq!(status, 200, "{text}");
    wait_until(&o.side.rig, "tracking", |l| {
        l.iter().any(|s| s.cmd.starts_with("F "))
    })
    .await;
    key_the(&o.side.rig);
    asked_again(&o.side.rig, 2).await;
    let from = o.side.rig.log().len();
    // an offset that would move both sides at the next step
    o.side
        .call("PUT", "/api/sats/track", Some(json!({ "offsetHz": 5000 })))
        .await;
    asked_again(&o.side.rig, 3).await;
    let moved: Vec<String> = retunes(&o.side.rig, from);
    assert!(moved.is_empty(), "retuned while keyed: {moved:?}");
    o.side.call("POST", "/api/sats/track/stop", None).await;
});

safety!(a_tracker_with_no_ptt_reading_changes_nothing_and_ends, {
    let now = during_a_pass().await;
    let o = ours(&[("W1GIV_FAKE_NOW", now.as_str())]).await;
    o.side.sql(ELEMENTS);
    o.side.rig.rule("t", How::Refuse(-11), 0);
    let body = json!({ "norad": 25544, "intervalS": 1 });
    let (status, text) = o.side.call("POST", "/api/sats/track", Some(body)).await;
    assert_eq!(status, 200, "{text}");
    let v = poll(&o.side, "/api/sats/track", |v| {
        v.to_string().contains(r#""status":"error""#)
    })
    .await;
    assert!(v.to_string().contains("so tracking did not start"), "{v}");
    assert_eq!(retunes(&o.side.rig, 0), Vec::<String>::new());
    assert_eq!(o.side.rig.count("t"), 5);
});
