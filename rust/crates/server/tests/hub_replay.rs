//! The made-up sessions of the simulation, played to both servers over real sockets: the same packets, clicks, CQs and
//! Halts, and after each the same packets back and the same page. The simulation's clock is not the servers': what
//! depends on time is compared by `wsjtx_sim.rs`. `W1GIV_REPLAY_N` sessions (default 2). Needs `tsx`.

#[path = "support/hub_both.rs"]
mod both;
#[allow(dead_code, unused_imports)]
#[path = "support/wsjtx_gen.rs"]
mod generate;
#[path = "support/harness.rs"]
mod harness;
#[path = "support/hub_sides.rs"]
mod sides;
#[allow(dead_code)]
#[path = "support/wsjtx_ts.rs"]
mod ts;

use both::*;
use serde_json::{Value, json};
use sides::*;
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::Decode;

/// The simulation's decode, heard in the slot that just ended here.
fn now_decode(id: &str, d: &Value) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let start = (now / 15_000) * 15_000 - 15_000;
    codec::decode(
        id,
        &Decode {
            is_new: d["isNew"] == true,
            time_ms: (start % 86_400_000) as u32,
            snr: d["snr"].as_i64().unwrap() as i32,
            dt: d["dt"].as_f64().unwrap_or(0.0),
            df: d["df"].as_f64().unwrap(),
            mode: d["mode"].as_str().unwrap().into(),
            message: d["message"].as_str().unwrap().into(),
            low_confidence: d["lowConfidence"] == true,
            off_air: d["offAir"] == true,
        },
    )
}

/// What an event of the simulation is here; None: it has no counterpart (the ticks come by themselves).
async fn act(ts: &Side, e: &Value, bytes: Option<&Vec<u8>>) -> Option<Act> {
    let id = e["id"].as_str().unwrap_or("w");
    let post = |p: &'static str, b: Value| Some(Act::Post(p, b));
    match e["ev"].as_str().unwrap() {
        "status" | "close" => bytes.map(|b| Act::Packet(b.clone())),
        "decode" => Some(Act::Packet(now_decode(id, &e["d"]))),
        "click" => {
            let v = ts.view().await;
            let list = v["instances"].as_array()?.iter().find(|i| i["id"] == id)?["decodes"]
                .as_array()?
                .clone();
            let back = e["back"].as_u64().unwrap() as usize;
            let d = &list[list.len().checked_sub(1 + back)?];
            post(
                "/api/wsjtx/reply",
                json!({ "id": id, "seq": d["seq"], "message": d["message"], "queue": e["queue"] }),
            )
        }
        "cq" => post(
            "/api/wsjtx/freetext",
            json!({ "id": id, "text": e["text"], "send": true }),
        ),
        "stopcq" => post("/api/wsjtx/stop-cq", json!({ "id": id })),
        "halt" => post("/api/wsjtx/halt", json!({ "autoOnly": e["auto"] })),
        "page" => Some(Act::Post("/api/wsjtx/watching", serde_json::json!({}))),
        "poll" => post(
            "/api/wsjtx/audio",
            json!({ "volume": e["volume"], "hold": e["hold"] }),
        ),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_simulations_sessions_over_real_sockets() {
    if skip() {
        return;
    }
    let n: u64 = std::env::var("W1GIV_REPLAY_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    for seed in 1..=n {
        let (case, bytes) = if seed % 2 == 0 {
            generate::session(seed, 60)
        } else {
            generate::scripted(seed, 5)
        };
        let ts = theirs(&[], "").await;
        let rs = ours(&[("W1GIV_LOG_BUSY_MS", "5000")], "").await;
        ts.connect(&idle()).await;
        rs.connect(&idle()).await;
        agree(&ts, &rs, "linked").await;
        let mut done = 0;
        for (k, e) in case["events"].as_array().unwrap().iter().enumerate() {
            let Some(a) = act(&ts, e, bytes[k].as_ref()).await else {
                continue;
            };
            both(&ts, &rs, &format!("session {seed} event {k} {e}"), &a).await;
            done += 1;
        }
        same_tables(&ts, &rs);
        eprintln!(
            "session {seed}: {done} events, {} packets back",
            rs.wsjtx.got().len()
        );
    }
}
