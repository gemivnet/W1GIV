//! The third kind of made-up session: WSJT-X restarting for lost audio.

use super::{Session, clock_step, move_ms, poll};
use crate::ts::{ME, Rng};
use serde_json::{Value, json};
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::Status;

/// WSJT-X loses its audio while calling CQ: two transmissions with 0 W out, the restart, and what the app's polls do
/// about the CQ afterwards.
pub fn restarting(seed: u64) -> Session {
    let r = &mut Rng(seed.wrapping_mul(0xA076_1D64_78BD_642F) | 1);
    for _ in 0..8 {
        r.next();
    }
    let start = ((1_770_000_000_000.0 + r.n(100_000_000) as f64) / 60_000.0).floor() * 60_000.0;
    let mut st = Status {
        dial_hz: 14_074_000.0,
        mode: "FT8".into(),
        de_call: ME.into(),
        tx_df: 1500,
        ..Status::default()
    };
    let (mut events, mut bytes) = (Vec::new(), Vec::new());
    let mut set_by = 0.0;
    let mut push = |mut e: Value, b: Option<Vec<u8>>, at: f64| {
        e["at"] = json!((at + set_by).floor());
        e["helper"] = json!(true);
        if e["ev"] == "step" {
            set_by += e["by"].as_f64().unwrap();
        }
        events.push(e);
        bytes.push(b);
    };
    let status = |st: &Status| {
        (
            json!({ "ev": "status", "s": serde_json::to_value(st).unwrap() }),
            Some(codec::status("w", st)),
        )
    };
    let radio = |fwd: f64| {
        json!({ "ev": "radio", "holder": null, "freed": null, "power": { "rid": 1, "watts": null },
            "shift": { "rid": 1, "shift": "None" }, "state": {},
            "reading": { "status": "online", "ptt": true, "swr": 1.1, "fwd": fwd, "alc": r_alc(seed), "power": 30.0 } })
    };
    let (e, b) = status(&st);
    push(e, b, start);
    push(json!({ "ev": "page" }), None, start + 10.0);
    push(
        radio(r.pick(&[0.0, 0.0, 0.0, 0.4, 5.0])),
        None,
        start + 15.0,
    );
    push(
        json!({ "ev": "cq", "text": "CQ N0CALL DM79" }),
        None,
        start + 20.0,
    );
    push(poll(r), None, start + 400.0);
    for k in 0..2 {
        let t0 = start + 30_000.0 * k as f64 + 15_000.0;
        st.tx_enabled = true;
        st.transmitting = true;
        st.tx_message = r
            .pick(&["CQ N0CALL DM79", "CQ N0CALL DM79", "K1ABC N0CALL -10"])
            .into();
        let (e, b) = status(&st);
        push(e, b, t0 + 100.0);
        for n in 1..13 {
            if r.n(3) != 0 {
                push(poll(r), None, t0 + 100.0 + 1_000.0 * n as f64 + 30.0);
            }
        }
        st.transmitting = false;
        let (e, b) = status(&st);
        push(e, b, t0 + 13_000.0);
    }
    st.tx_enabled = false;
    st.tx_message = "CQ N0CALL DM79".into();
    let from = start + 58_100.0;
    let mut at = from;
    push(poll(r), None, at);
    let unattended = r.one(3);
    if unattended {
        // long enough after the page's last report that nobody counts as there, soon enough that the CQ still waits
        at += r.pick(&[95_000.0, 110_000.0]);
    }
    for _ in 0..r.n(14) + 4 {
        at += r.pick(&[1_000.0, 3_000.0, 9_000.0, 26_000.0, 70_000.0]);
        match r.n(14) {
            0 => push(json!({ "ev": "halt", "auto": false }), None, at),
            1 => push(json!({ "ev": "job" }), None, at),
            2 => push(json!({ "ev": "stopcq" }), None, at),
            3 => push(
                json!({ "ev": "held", "v": "the NanoVNA is on the antenna" }),
                None,
                at,
            ),
            4 => push(json!({ "ev": "step", "by": clock_step(r) }), None, at),
            5 if !unattended => push(json!({ "ev": "page" }), None, at),
            _ => {}
        }
        if r.one(8) {
            st.tx_enabled = !st.tx_enabled;
        }
        if r.one(12) {
            st.dial_hz = r.pick(&[14_074_000.0, 7_074_000.0]);
        }
        let (e, b) = status(&st);
        push(e, b, at + 50.0);
        push(poll(r), None, at + r.pick(&[60.0, 2_000.0, 6_000.0]));
        push(poll(r), None, at + 6_100.0);
        push(json!({ "ev": "tick" }), None, at + 6_200.0);
        at += 6_200.0;
    }
    let case = json!({
        "k": "sim",
        "start": start,
        "cls": "",
        "gain": "",
        "cqWait": 0,
        "moveMs": move_ms(r),
        "state": {},
        "events": events,
    });
    (case, bytes)
}

/// An ALC reading for [`restarting`]: the same for the whole session.
fn r_alc(seed: u64) -> f64 {
    [0.0, 0.1, 0.2, 0.5, 0.8][(seed % 5) as usize]
}
