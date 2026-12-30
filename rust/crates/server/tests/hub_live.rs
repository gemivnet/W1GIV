//! The hub against the TypeScript one, live: the same packets and requests go to both servers over real sockets, and
//! every packet sent back, every notice, every answer and every row written must be the same. Only 127.0.0.1.
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/hub_both.rs"]
mod both;
#[path = "support/harness.rs"]
mod harness;
#[path = "support/hub_sides.rs"]
mod sides;

use both::*;
use serde_json::{Value, json};
use sides::*;
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::Status;

async fn same(session: Vec<(&str, Act)>, before: &str) {
    same_env(&[], session, before).await;
}

async fn same_env(env: &[(&str, &str)], session: Vec<(&str, Act)>, before: &str) {
    if skip() {
        return;
    }
    let ts = theirs(env, before).await;
    // on a loaded machine a write must not give up where the other server's cannot
    let patient = [env, &[("W1GIV_LOG_BUSY_MS", "5000")]].concat();
    let rs = ours(&patient, before).await;
    ts.connect(&idle()).await;
    rs.connect(&idle()).await;
    agree(&ts, &rs, "linked").await;
    for (name, a) in &session {
        both(&ts, &rs, name, a).await;
    }
    same_tables(&ts, &rs);
}

fn with(f: impl FnOnce(&mut Status)) -> Act {
    let mut s = idle();
    f(&mut s);
    Act::Packet(status(&s))
}

fn post(p: &'static str, b: Value) -> Act {
    Act::Post(p, b)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refusals_and_settings_answer_the_same() {
    let tx = "/api/wsjtx";
    let _ = tx;
    same(
        vec![
            (
                "watching",
                Act::Post("/api/wsjtx/watching", serde_json::json!({})),
            ),
            (
                "a click on nothing",
                post("/api/wsjtx/reply", json!({"seq": 99})),
            ),
            (
                "volume out of range",
                post("/api/wsjtx/audio", json!({"volume": 2})),
            ),
            (
                "volume",
                post("/api/wsjtx/audio", json!({"volume": 0.4, "hold": true})),
            ),
            (
                "restart while idle",
                post("/api/wsjtx/restart-rig", json!({})),
            ),
            ("start while running", post("/api/wsjtx/start", json!({}))),
            ("tries", post("/api/wsjtx/tries", json!({"tries": 4}))),
            (
                "first tries",
                post("/api/wsjtx/tries", json!({"tries": 2, "first": true})),
            ),
            ("bad tries", post("/api/wsjtx/tries", json!({"tries": 2.5}))),
            ("swr", post("/api/wsjtx/swr", json!({"warn": 2, "stop": 3}))),
            (
                "bad swr",
                post("/api/wsjtx/swr", json!({"warn": 3, "stop": 2})),
            ),
            ("boost off", post("/api/wsjtx/boost", json!({"on": false}))),
            ("boost on", post("/api/wsjtx/boost", json!({}))),
            (
                "configure",
                post(
                    "/api/wsjtx/configure",
                    json!({"rxDf": 900, "txDf": 1800, "mode": "FT8"}),
                ),
            ),
            (
                "configure badly",
                post("/api/wsjtx/configure", json!({"txDf": -5})),
            ),
            ("clear", post("/api/wsjtx/clear", json!({"window": 2}))),
            ("clear what", post("/api/wsjtx/clear", json!({"window": 7}))),
            ("replay", post("/api/wsjtx/replay", json!({}))),
            (
                "location",
                post("/api/wsjtx/location", json!({"grid": "dm79WA"})),
            ),
            (
                "location badly",
                post("/api/wsjtx/location", json!({"grid": "ZZ"})),
            ),
            (
                "configuration",
                post("/api/wsjtx/configuration", json!({"name": " FT8 "})),
            ),
            (
                "configuration badly",
                post("/api/wsjtx/configuration", json!({"name": ""})),
            ),
            (
                "for no WSJT-X",
                post("/api/wsjtx/clear", json!({"id": "gone", "window": 1})),
            ),
            (
                "text too long",
                post(
                    "/api/wsjtx/freetext",
                    json!({"text": "THIS IS FAR TOO LONG"}),
                ),
            ),
            (
                "text empty",
                post("/api/wsjtx/freetext", json!({"text": " "})),
            ),
            (
                "text kept",
                post(
                    "/api/wsjtx/freetext",
                    json!({"text": "tnx 73", "send": false}),
                ),
            ),
            ("unqueue", post("/api/wsjtx/unqueue", json!({}))),
            ("stop cq", post("/api/wsjtx/stop-cq", json!({}))),
            ("who", Act::Get("/api/who?calls=k1abc,x,W1AW")),
            ("psk", Act::Get("/api/psk/upload")),
            ("psk off", post("/api/psk/upload", json!({"on": false}))),
            ("review", Act::Get("/api/digital/review?days=3")),
            (
                "log nobody",
                post("/api/digital/log", json!({"call": "K1ABC"})),
            ),
            ("discard nothing", Act::Delete("/api/wsjtx/pending/999")),
        ],
        "",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_a_halt_and_a_logged_qso_are_the_same() {
    let cq = decode_at("CQ K1ABC FN42", -7, 1200.0);
    same(
        vec![
            ("a CQ is heard", Act::Packet(cq)),
            ("watching", Act::Post("/api/wsjtx/watching", serde_json::json!({}))),
            ("answered", post("/api/wsjtx/reply", json!({"seq": 1, "message": "CQ K1ABC FN42"}))),
            (
                "WSJT-X calls",
                with(|s| {
                    s.tx_enabled = true;
                    s.dx_call = "K1ABC".into();
                    s.tx_message = "K1ABC N0CALL DM79".into();
                }),
            ),
            (
                "it transmits",
                with(|s| {
                    s.tx_enabled = true;
                    s.transmitting = true;
                    s.dx_call = "K1ABC".into();
                    s.tx_message = "K1ABC N0CALL DM79".into();
                }),
            ),
            ("Halt", post("/api/wsjtx/halt", json!({}))),
            ("it stopped", with(|s| s.dx_call = "K1ABC".into())),
            (
                "it logs",
                Act::Packet(codec::adif(
                    "w",
                    "<CALL:5>K1ABC<GRIDSQUARE:4>FN42<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>20260101<TIME_ON:6>120000<RST_SENT:3>-07<RST_RCVD:3>-10<STATION_CALLSIGN:6>N0CALL<MY_GRIDSQUARE:6>DM79wa<EOR>",
                )),
            ),
            ("the list", Act::Get("/api/wsjtx/pending")),
            ("closed", Act::Packet(codec::status("w", &idle()))),
        ],
        "",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_and_its_answer_are_the_same() {
    same(
        vec![
            (
                "watching",
                Act::Post("/api/wsjtx/watching", serde_json::json!({})),
            ),
            (
                "call CQ",
                post(
                    "/api/wsjtx/freetext",
                    json!({"text": "CQ N0CALL", "send": true}),
                ),
            ),
            (
                "WSJT-X calls CQ",
                with(|s| {
                    s.tx_enabled = true;
                    s.transmitting = true;
                    s.tx_message = "CQ N0CALL".into();
                }),
            ),
            (
                "over",
                with(|s| {
                    s.tx_enabled = true;
                    s.tx_message = "CQ N0CALL".into();
                }),
            ),
            (
                "answered",
                Act::Packet(decode_at("N0CALL K1ABC FN42", -3, 900.0)),
            ),
            ("stop", post("/api/wsjtx/stop-cq", json!({}))),
        ],
        "",
    )
    .await;
}

/// WSJT-X calling or working a station.
fn calling(call: &str, last: &str, transmitting: bool) -> Act {
    with(|s| {
        s.tx_enabled = true;
        s.transmitting = transmitting;
        s.dx_call = call.into();
        s.tx_message = format!("{call} N0CALL {last}");
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tries_run_out_the_same_and_a_queued_station_is_called_next() {
    same(
        vec![
            (
                "watching",
                Act::Post("/api/wsjtx/watching", serde_json::json!({})),
            ),
            ("a CQ", Act::Packet(decode_at("CQ K1ABC FN42", -7, 1200.0))),
            (
                "another",
                Act::Packet(decode_at("CQ W1AW EM48", -9, 1900.0)),
            ),
            ("answered", post("/api/wsjtx/reply", json!({"seq": 1}))),
            ("first try", calling("K1ABC", "DM79", true)),
            ("over", calling("K1ABC", "DM79", false)),
            (
                "queued",
                post("/api/wsjtx/reply", json!({"seq": 2, "queue": true})),
            ),
            ("advice", Act::Get("/api/digital/advice")),
            ("second try", calling("K1ABC", "DM79", true)),
            ("over again", calling("K1ABC", "DM79", false)),
            ("third try", calling("K1ABC", "DM79", true)),
            ("over thrice", calling("K1ABC", "DM79", false)),
        ],
        "",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn outside_the_license_class_is_halted_the_same() {
    same_env(
        &[("W1GIV_LICENSE_CLASS", "general")],
        vec![
            (
                "watching",
                Act::Post("/api/wsjtx/watching", serde_json::json!({})),
            ),
            (
                "Enable Tx below the General segment",
                with(|s| {
                    s.dial_hz = 14_010_000.0;
                    s.tx_enabled = true;
                }),
            ),
            (
                "keyed there",
                with(|s| {
                    s.dial_hz = 14_010_000.0;
                    s.tx_enabled = true;
                    s.transmitting = true;
                    s.tx_message = "CQ N0CALL".into();
                }),
            ),
            ("back inside", with(|s| s.tx_enabled = true)),
            (
                "off the channels of 60 m",
                with(|s| {
                    s.dial_hz = 5_360_000.0;
                    s.tx_enabled = true;
                    s.transmitting = true;
                }),
            ),
        ],
        "",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_qso_no_profile_covers_is_held_and_handled_the_same() {
    let adif = "<CALL:5>K1ABC<GRIDSQUARE:4>FN42<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>19990101<TIME_ON:6>120000<RST_SENT:3>-07<RST_RCVD:3>-10<STATION_CALLSIGN:6>N0CALL<EOR>";
    let other = "<CALL:4>W1AW<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>19990101<TIME_ON:6>130000<STATION_CALLSIGN:6>N0CALL<EOR>";
    same(
        vec![
            ("logged in WSJT-X", Act::Packet(codec::adif("w", adif))),
            ("the same again", Act::Packet(codec::adif("w", adif))),
            ("another", Act::Packet(codec::adif("w", other))),
            ("the list", Act::Get("/api/wsjtx/pending")),
            ("retried", post("/api/wsjtx/pending/retry", json!({}))),
            ("one dropped", Act::Delete("/api/wsjtx/pending/1")),
            ("the list again", Act::Get("/api/wsjtx/pending")),
            ("advice", Act::Get("/api/digital/advice?need=entity")),
        ],
        "",
    )
    .await;
}
