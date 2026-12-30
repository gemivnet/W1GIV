//! Nothing transmits while something says no: a hold, a job on the radio, the two servers disagreeing, a stop, a Halt
//! since it was asked for. A made-up WSJT-X and a fake rigctld on 127.0.0.1. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::*;
use w1giv_server::radio;

const WHY: &str = "a test holds the radio";

async fn refused(o: &Ours, path: &str, body: serde_json::Value, part: &str) {
    let (s, t) = post(o, path, body).await;
    assert_eq!(s, 422, "{path}: {t}");
    assert!(t.contains(part), "{path}: {t}");
    assert_eq!((o.count(REPLY), o.count(FREE_TEXT)), (0, 0), "{path}");
}

async fn click_and_text_refused(o: &Ours, part: &str) {
    refused(o, "/api/wsjtx/reply", json!({"seq": 1}), part).await;
    refused(
        o,
        "/api/wsjtx/freetext",
        json!({"text": "K1ABC N0CALL", "send": true}),
        part,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_and_a_free_text_are_refused_by_each_hold() {
    if skip() {
        return;
    }
    // the analyzer's hold
    let o = heard(&[]).await;
    o.app.radio.hub().unwrap().hold_tx(WHY, 60_000);
    click_and_text_refused(&o, WHY).await;
    // a feature's
    let o = heard(&[]).await;
    hub(&o).hold_feature("test", WHY);
    click_and_text_refused(&o, WHY).await;
    // a job on the active radio
    let o = heard(&[]).await;
    let lease = radio::acquire(&o.app, 1, "the scanner").unwrap();
    click_and_text_refused(&o, "scanner").await;
    drop(lease);
    assert_eq!(click(&o, 1).await.0, 200);
    // the server is stopping
    let o = heard(&[]).await;
    hub(&o).test_stopping(true);
    click_and_text_refused(&o, "stopping").await;
    hub(&o).test_stopping(false);
    // the two servers disagree about who runs the radio
    let o = heard(&[("W1GIV_OWNS_CHECK_MS", "50")]).await;
    *o.owns.lock().unwrap() = r#"[]"#.to_string();
    let app = o.app.clone();
    wait_for("the disagreement", || {
        w1giv_server::owns::held(&app, "radio")
    })
    .await;
    click_and_text_refused(&o, "disagree").await;
}

/// A transmission under way while something holds the radio is halted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_transmission_during_a_hold_is_halted() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    hub(&o).hold_feature("test", WHY);
    say(&o, &idle()).await;
    assert_eq!(o.count(HALT), 0);
    say(&o, &keyed()).await;
    o.sent(HALT, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_free_text_never_replaces_a_report_going_out() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let mut s = keyed();
    s.tx_message = "K1ABC N0CALL -07".into();
    say(&o, &s).await;
    refused(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "K9ZZ N0CALL", "send": true}),
        "going out now",
    )
    .await;
}

/// A click or a free text on its way when Halt is pressed is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_asked_before_a_halt_is_not_done_after_it() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    for (path, body) in [
        ("/api/wsjtx/reply", r#"{"seq":1}"#),
        (
            "/api/wsjtx/freetext",
            r#"{"text":"K1ABC N0CALL","send":true}"#,
        ),
    ] {
        let asked = headers(&o, path, body.len()).await;
        halt(&o).await;
        let said = finish(asked, body).await;
        assert!(
            said.starts_with("HTTP/1.1 422") && said.contains("Halt"),
            "{path}: {said}"
        );
    }
    assert_eq!((o.count(REPLY), o.count(FREE_TEXT)), (0, 0));
}

/// The press of Enable Tx an answer asks for is not made for a station WSJT-X does not have, nor while held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enable_tx_is_pressed_only_for_the_station_answered_and_not_while_held() {
    if skip() {
        return;
    }
    // WSJT-X has another station in its DX Call box when the answer is checked
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &on(|s| s.dx_call = "W1AW".into())).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    assert_eq!(click(&o, 1).await.0, 200);
    ticks(&o, 2).await;
    assert!(!hub(&o).test_asked().1);
    assert!(poll(&o).await.get("enableTx").is_none());
    // the press is asked for, then a hold comes before the app's poll
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
    fresh_slot().await;
    give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
    assert_eq!(click(&o, 1).await.0, 200);
    let h = hub(&o);
    wait_for("the press", || h.test_asked().1).await;
    hub(&o).hold_feature("test", WHY);
    let told = poll(&o).await;
    assert!(told.get("enableTx").is_none(), "{told}");
}

/// Waiting for the next slot, an answer is dropped by a hold and by a Halt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_waiting_for_its_slot_is_dropped_by_a_hold_or_a_halt() {
    if skip() {
        return;
    }
    let (held, halted) = (ours(&[], "").await, ours(&[], "").await);
    held.connect(&idle()).await;
    halted.connect(&idle()).await;
    next_slot().await;
    for o in [&held, &halted] {
        give(o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    }
    // too late in our slot to start: the answer waits for the next one
    nap(9_000).await;
    for o in [&held, &halted] {
        assert_eq!(click(o, 1).await.0, 200);
        assert_eq!(o.count(REPLY), 0, "it did not wait");
    }
    assert_eq!(
        (hub(&held).test_waiting(), hub(&halted).test_waiting()),
        (1, 1)
    );
    hub(&held).hold_feature("test", WHY);
    halt(&halted).await;
    until_noted(&held, "was dropped").await;
    // silently: a Halt counts as something else clicked
    let h = hub(&halted);
    wait_for("the wait to end", || h.test_waiting() == 0).await;
    ticks(&halted, 2).await;
    assert_eq!((held.count(REPLY), halted.count(REPLY)), (0, 0));
}

/// A Halt while our signal is being moved: neither the answer nor the CQ that waited for the move goes out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_during_a_move_of_the_tx_frequency_stops_what_waited_for_it() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    busy_band(&o).await;
    let clicked = posting(&o, "/api/wsjtx/reply", json!({"seq": 1}));
    until_move(&o).await;
    halt(&o).await;
    assert_eq!(clicked.await.unwrap().0, 200);
    ticks(&o, 3).await;
    assert_eq!(o.count(REPLY), 0);

    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    busy_band(&o).await;
    let asked = posting(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    );
    until_move(&o).await;
    halt(&o).await;
    let (s, t) = asked.await.unwrap();
    assert_eq!(s, 422, "{t}");
    assert_eq!(o.count(FREE_TEXT), 0);
}

/// Tries used up, then their answer: replied to by itself, but not while the radio is held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_the_server_waits_to_send_is_not_sent_while_held() {
    if skip() {
        return;
    }
    let one_try = "INSERT OR REPLACE INTO state (k, v) VALUES ('wsjtx.tries', '1'), ('wsjtx.tries.first', '1')";
    for hold in [false, true] {
        let o = ours(&[], one_try).await;
        o.connect(&idle()).await;
        assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
        let mut s = keyed();
        say(&o, &s).await;
        s.transmitting = false;
        say(&o, &s).await;
        ticks(&o, 1).await;
        s.tx_enabled = false;
        say(&o, &s).await;
        if hold {
            hub(&o).hold_feature("test", WHY);
        }
        give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
        ticks(&o, 2).await;
        let replied = o.count(REPLY) > 0;
        assert_eq!(replied, !hold, "hold {hold}: {:?}", notes(&o.view().await));
        assert!(
            !noted(&o, "Nothing was sent to WSJT-X").await,
            "only the last gate stopped it"
        );
    }
}

/// A CQ run and a queued station end at a hold by their own rules, not by being stopped at the last moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_run_and_a_queued_station_give_up_at_a_hold() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    assert!(!o.view().await["instances"][0]["run"].is_null());
    hub(&o).hold_feature("test", WHY);
    ticks(&o, 2).await;
    assert!(
        o.view().await["instances"][0]["run"].is_null(),
        "the run goes on"
    );
    assert!(!noted(&o, "Nothing was sent to WSJT-X").await);

    let o = queued().await;
    hub(&o).hold_feature("test", WHY);
    // dropped at the next tick, while the contact is still on: not left for the last gate to refuse
    ticks(&o, 2).await;
    assert!(noted(&o, "was dropped").await, "{:?}", o.view().await);
    over(&o).await;
    ticks(&o, 3).await;
    assert_eq!(o.count(REPLY), 0);
    assert!(!noted(&o, "Nothing was sent to WSJT-X").await);
}

/// W1AW queued while the last word of a contact with K1ABC is out.
async fn queued() -> Ours {
    // settings are read again only before something that may key: this is what must see the change
    let o = ours(&[("W1GIV_HUB_ENV_MS", "3600000")], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    say(&o, &last_word()).await;
    give(&o, &decode_at("CQ W1AW EM48", -9, 1900.0)).await;
    let v = ok(&o, "/api/wsjtx/reply", json!({"seq": 1, "queue": true})).await;
    assert!(v.get("queued").is_some(), "{v}");
    o
}

fn last_word() -> w1giv_core::wsjtx::types::Status {
    on(|s| {
        s.tx_enabled = true;
        s.tx_message = "K1ABC N0CALL 73".into();
    })
}

async fn over(o: &Ours) {
    let mut s = last_word();
    s.tx_enabled = false;
    say(o, &s).await;
}

/// The last gate: what was planned while all was well is not sent once it is not, whatever planned it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_planned_is_not_sent_once_the_notice_is_no_longer_accepted() {
    if skip() {
        return;
    }
    for accepted in [true, false] {
        let o = queued().await;
        if !accepted {
            o.sql("DELETE FROM state WHERE k = 'operator.ack'");
        }
        over(&o).await;
        if accepted {
            o.sent(REPLY, 1).await;
        } else {
            ticks(&o, 4).await;
            assert_eq!(o.count(REPLY), 0);
            until_noted(&o, "Nothing was sent to WSJT-X").await;
        }
        // and a click sees it at once
        if !accepted {
            let (s, t) = click(&o, 1).await;
            assert_eq!(s, 422, "{t}");
        }
    }
}

/// A license class changed while nothing else reads the settings halts a transmission it forbids.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_license_class_reaches_the_guards_at_once() {
    if skip() {
        return;
    }
    let o = ours(
        &[("W1GIV_LICENSE_CLASS", ""), ("W1GIV_HUB_ENV_MS", "3600000")],
        "",
    )
    .await;
    let settings = o.db.parent().unwrap().join("settings.json");
    let class = |c: &str| {
        std::fs::write(
            &settings,
            format!(r#"{{"values":{{"W1GIV_LICENSE_CLASS":"{c}"}}}}"#),
        )
        .unwrap();
    };
    class("extra");
    o.connect(&idle()).await;
    let mut low = keyed();
    low.dial_hz = 14_010_000.0;
    say(&o, &low).await;
    assert_eq!(o.count(HALT), 0);
    say(&o, &idle()).await;
    class("general");
    say(&o, &low).await;
    o.sent(HALT, 1).await;
}

/// A settings file that breaks after a class was read from it: that class no longer permits anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_license_class_from_a_file_that_broke_permits_nothing() {
    if skip() {
        return;
    }
    let o = ours(
        &[("W1GIV_LICENSE_CLASS", ""), ("W1GIV_HUB_ENV_MS", "3600000")],
        "",
    )
    .await;
    let settings = o.db.parent().unwrap().join("settings.json");
    std::fs::write(&settings, r#"{"values":{"W1GIV_LICENSE_CLASS":"extra"}}"#).unwrap();
    o.connect(&idle()).await;
    let mut low = keyed();
    low.dial_hz = 14_010_000.0;
    say(&o, &low).await;
    assert_eq!(o.count(HALT), 0);
    say(&o, &idle()).await;
    std::fs::write(&settings, r#"{"values":{"W1GIV_LIC"#).unwrap();
    say(&o, &low).await;
    o.sent(HALT, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeater_shift_is_cleared_and_60_m_gets_its_power() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.rig.set(|r| {
        r.funcs.insert("SHIFT".into(), "+".into());
    });
    o.connect(&idle()).await;
    say(&o, &on(|s| s.tx_enabled = true)).await;
    wait_for("simplex", || {
        o.rig
            .state()
            .funcs
            .get("SHIFT")
            .is_some_and(|s| s == "None")
    })
    .await;

    let o = ours(&[], "").await;
    o.rig.set(|r| r.freq = 5_357_000);
    o.connect(&idle()).await;
    say(
        &o,
        &on(|s| {
            s.dial_hz = 5_357_000.0;
            s.tx_enabled = true;
        }),
    )
    .await;
    wait_for("less power", || {
        o.rig
            .state()
            .levels
            .get("RFPOWER")
            .is_some_and(|p| p.parse::<f64>().unwrap() < 0.4)
    })
    .await;
}

/// Transmit turned off in WSJT-X ends a CQ run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_by_hand_in_wsjtx_ends_a_cq_run() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    let cq = on(|s| {
        s.tx_enabled = true;
        s.tx_message = "CQ N0CALL".into();
    });
    say(&o, &cq).await;
    assert!(!o.view().await["instances"][0]["run"].is_null());
    let mut off = cq;
    off.tx_enabled = false;
    say(&o, &off).await;
    assert!(
        o.view().await["instances"][0]["run"].is_null(),
        "the run goes on"
    );
    assert!(
        noted(&o, "turned off in WSJT-X").await,
        "{:?}",
        notes(&o.view().await)
    );
}

/// A CQ run goes on only while somebody is at a page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_run_ends_when_nobody_is_at_a_page() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    ticks(&o, 2).await;
    assert!(!o.view().await["instances"][0]["run"].is_null());
    hub(&o).test_page_away(200_000.0);
    ticks(&o, 2).await;
    assert!(
        o.view().await["instances"][0]["run"].is_null(),
        "nobody is there"
    );
}

/// Halt drops what was planned for an instance: the CQ run and the station queued.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_drops_the_cq_run_and_the_queued_station() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    ok(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "CQ N0CALL", "send": true}),
    )
    .await;
    assert!(!o.view().await["instances"][0]["run"].is_null());
    halt(&o).await;
    assert!(o.view().await["instances"][0]["run"].is_null());

    let o = queued().await;
    assert!(!o.view().await["instances"][0]["queued"].is_null());
    halt(&o).await;
    assert!(o.view().await["instances"][0]["queued"].is_null());
}
