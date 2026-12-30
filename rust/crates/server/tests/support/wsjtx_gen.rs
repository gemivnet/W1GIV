//! The made-up sessions of tests/wsjtx_sim.rs: random events, contacts on the slot clock, and WSJT-X restarting for
//! lost audio. Now and then a second WSJT-X, a machine clock set back or forward, a Tx frequency that is set late or
//! never, the station app's poll and a WSJT-X that closes.

use super::ts::{CALLS, GRIDS, ME, Rng, SPACES, last_word, message};
use serde_json::{Value, json};
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::{Decode, Status};

pub type Session = (Value, Vec<Option<Vec<u8>>>);

#[path = "wsjtx_gen_restart.rs"]
mod restart;
pub use restart::restarting;

/// The station's side of one session, as WSJT-X would report it.
struct Model {
    st: Status,
    partner: &'static str,
    flavor: Flavor,
}

/// What a session leans on, so the rarer paths are walked too.
#[derive(Clone, Copy, PartialEq)]
enum Flavor {
    Anything,
    /// Contacts that hold together: one partner for long, Enable Tx mostly on.
    Contact,
    /// Whole transmissions with the radio being read.
    Radio,
    /// The same on 60 m.
    Sixty,
    /// A CQ run: callers, ticks and somebody at the page.
    Run,
}

const DIALS: &[f64] = &[
    14_074_000.0,
    14_074_000.0,
    14_074_000.0,
    7_074_000.0,
    14_080_000.0,
    5_357_000.0,
    5_355_000.0,
    5_364_500.0,
    5_346_500.0,
    3_573_000.0,
    14_000_000.0,
    14_200_000.0,
    50_313_000.0,
    0.0,
];

fn our_message(r: &mut Rng, partner: &str) -> String {
    match r.n(12) {
        0 => format!("CQ {ME} DM79"),
        1 => "CQ DX N0CALL DM79".into(),
        2 => message(r),
        3 => format!("{partner} {ME}"),
        _ => {
            let l = match r.n(6) {
                0 => "DM79".to_string(),
                1 => "-10".into(),
                2 => "R-10".into(),
                3 => "RR73".into(),
                4 => "73".into(),
                _ => last_word(r),
            };
            let gap = if r.one(30) { r.pick(SPACES) } else { " " };
            format!("{partner}{gap}{ME} {l}")
        }
    }
}

fn step_status(m: &mut Model, r: &mut Rng) {
    let st = &mut m.st;
    if matches!(m.flavor, Flavor::Radio | Flavor::Sixty) {
        // one whole transmission after another, the same message now and then
        st.transmitting = !st.transmitting;
        st.tx_enabled = st.transmitting || r.n(4) != 0;
        if st.transmitting && r.one(2) {
            st.tx_message = our_message(r, m.partner);
            st.dx_call = m.partner.to_string();
        }
        if r.one(12) {
            st.tx_df = r.pick(&[150, 800, 1200, 1500, 2000, 2700, 3000]);
        }
        if m.flavor == Flavor::Sixty && r.one(6) {
            st.dial_hz = r.pick(&[
                5_357_000.0,
                5_355_000.0,
                5_364_500.0,
                5_346_500.0,
                5_403_500.0,
                14_074_000.0,
            ]);
        }
        return;
    }
    if m.flavor == Flavor::Run {
        st.tx_enabled = r.n(6) != 0;
        st.transmitting = !st.transmitting && st.tx_enabled;
        if st.transmitting {
            if r.one(2) {
                st.tx_message = format!("CQ {ME} DM79");
            } else {
                if r.one(3) {
                    m.partner = r.pick(&["K1ABC", "W1AW", "K2DEF"]);
                }
                st.dx_call = m.partner.to_string();
                st.tx_message = format!(
                    "{} {ME} {}",
                    m.partner,
                    r.pick(&["-10", "R-10", "RR73", "73"])
                );
            }
        }
        return;
    }
    if m.flavor == Flavor::Contact {
        if r.one(40) {
            m.partner = r.pick(CALLS);
        }
        if r.one(2) {
            st.transmitting = !st.transmitting;
            if st.transmitting {
                st.tx_enabled = true;
                if r.one(2) {
                    st.tx_message = our_message(r, m.partner);
                }
                st.dx_call = m.partner.to_string();
            }
        } else if r.one(12) {
            st.tx_enabled = !st.tx_enabled;
        }
        return;
    }
    if r.one(8) {
        m.partner = r.pick(CALLS);
    }
    if r.one(4) {
        st.dx_call = if r.one(8) {
            String::new()
        } else {
            m.partner.to_string()
        };
    }
    if r.one(5) {
        st.tx_enabled = !st.tx_enabled;
    }
    if r.one(2) {
        st.transmitting = !st.transmitting;
        if st.transmitting {
            st.tx_enabled |= r.n(5) != 0;
            if r.n(4) != 0 {
                st.tx_message = our_message(r, m.partner);
                st.dx_call = m.partner.to_string();
            }
        }
    } else if st.transmitting && r.one(8) {
        st.tx_message = our_message(r, m.partner);
    }
    if r.one(30) {
        st.dial_hz = r.pick(DIALS);
    }
    if r.one(40) {
        st.mode = r.pick(&["FT8", "FT8", "FT4", "JT65", "WSPR"]).into();
    }
    if r.one(25) {
        st.tx_df = r.pick(&[150, 800, 1200, 1500, 2000, 2700, 3000]);
    }
    if r.one(50) {
        st.special_op = r.pick(&[None, Some(0), Some(1)]);
    }
    st.tx_watchdog = r.one(30);
    st.decoding = r.one(3);
}

fn decode(r: &mut Rng, m: &Model, now: f64) -> Decode {
    let kind = if m.flavor == Flavor::Contact && r.one(2) {
        0
    } else if m.flavor == Flavor::Run && r.n(4) != 0 {
        10 + r.n(3)
    } else {
        r.n(10)
    };
    let msg = match kind {
        10 => format!(
            "{ME} {} {}",
            r.pick(&["K1ABC", "W1AW", "K2DEF", "W3XYZ"]),
            r.pick(GRIDS)
        ),
        11 => format!(
            "{ME} {} {}",
            r.pick(&["K1ABC", "W1AW", "K2DEF", "W3XYZ"]),
            r.pick(&["-05", "R-12", "RR73", "73"])
        ),
        12 => format!("{ME} {} -07", m.partner),
        // somebody answering us, or the station we are with
        0..=2 => format!("{ME} {} {}", m.partner, last_word(r)),
        3 => format!("{} {} {}", r.pick(CALLS), m.partner, last_word(r)),
        4 => format!("CQ {} {}", m.partner, r.pick(GRIDS)),
        5 => format!("{ME} {} {}", r.pick(CALLS), r.pick(GRIDS)),
        _ => message(r),
    };
    let day = (now % 86_400_000.0) as u32;
    let slot = day - day % 15_000;
    Decode {
        is_new: r.n(20) != 0,
        time_ms: match r.n(10) {
            0 => slot.saturating_sub(15_000),
            1 => slot.saturating_sub(30_000),
            2 => r.n(86_400_000) as u32,
            _ => slot,
        },
        snr: r.n(50) as i32 - 24,
        dt: if r.one(30) {
            f64::NAN
        } else {
            r.n(30) as f64 / 10.0 - 1.0
        },
        df: f64::from(200 + r.n(2600) as u32),
        mode: r.pick(&["~", "~", "~", "+", "`", "#"]).into(),
        message: msg,
        low_confidence: r.one(30),
        off_air: r.one(40),
    }
}

fn radio(r: &mut Rng, flavor: Flavor) -> Value {
    let state = json!({
        "wsjtx.tries": r.pick(&["1", "1", "2", "3", "0", "x", "21"]),
        "wsjtx.tries.first": r.pick(&["", "1", "2", "3", "0"]),
        "wsjtx.swr": r.pick(&["2,3", "1.5,2", "x,9", ""]),
    });
    let dead = matches!(flavor, Flavor::Radio | Flavor::Sixty) && r.one(2);
    let reading = json!({
        "status": if r.one(8) { "offline" } else { "online" },
        "ptt": r.n(5) != 0,
        "swr": if r.one(6) { None } else { Some(r.pick(&[1.1, 1.6, 2.05, 2.5, 3.0, 3.45, 9.9])) },
        "fwd": if dead { Some(0.0) } else if r.one(6) { None } else { Some(r.pick(&[0.0, 0.0, 0.4, 5.0, 9.15, 10.2, 30.0, 99.0, 120.0])) },
        "alc": if r.one(4) { None } else { Some(r.n(100) as f64 / 100.0) },
        "power": if r.one(5) { None } else { Some(r.pick(&[5.0, 9.0, 9.15, 10.0, 25.0, 50.0, 100.0])) },
    });
    json!({
        "ev": "radio",
        "holder": r.pick(&[None, None, None, Some("the scanner"), Some("a memory read"), Some("the tuner")]),
        "freed": r.pick(&[None, None, Some(1000), Some(70_000), Some(700_000)]),
        "reading": reading,
        "shift": { "rid": r.pick(&[Some(1), Some(1), None]), "shift": r.pick(&[Some("None"), Some("None"), Some("+"), Some("-"), None]) },
        "power": { "rid": r.pick(&[Some(1), Some(1), None]), "watts": r.pick(&[None, Some(5.0), Some(9.0), Some(20.0), Some(100.0)]) },
        "state": state,
        "moveMs": move_ms(r),
    })
}

/// How long the app takes to set the Tx frequency; null: it never does.
fn move_ms(r: &mut Rng) -> Value {
    r.pick(&[
        Some(0),
        Some(0),
        Some(100),
        Some(700),
        Some(1_000),
        Some(3_000),
        None,
    ])
    .map_or(Value::Null, |x| json!(x))
}

fn poll(r: &mut Rng) -> Value {
    json!({ "ev": "poll", "volume": r.pick(&[0.05, 0.3, 0.5, 0.99, 1.0]), "hold": r.pick(&[Some(true), Some(true), Some(false), None]) })
}

/// A Close packet of `id`: the header of a Replay with another type.
fn close(id: &str) -> Vec<u8> {
    let mut b = codec::replay(id);
    b[8..12].copy_from_slice(&6u32.to_be_bytes());
    b
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn close_event(id: &str) -> (Value, Option<Vec<u8>>) {
    let b = close(id);
    (json!({ "ev": "close", "id": id, "hex": hex(&b) }), Some(b))
}

/// The machine's clock set back or forward.
fn clock_step(r: &mut Rng) -> f64 {
    r.pick(&[
        -3_600_000.0,
        -200_000.0,
        -6_000.0,
        -3_000.0,
        4_000.0,
        70_000.0,
        3_600_000.0,
    ])
}

/// A session: its settings and events, and the bytes of each packet.
pub fn session(seed: u64, events: usize) -> Session {
    let r = &mut Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for _ in 0..8 {
        r.next();
    }
    let start = 1_770_000_000_000.0 + r.n(100_000_000) as f64;
    let flavor = r.pick(&[
        Flavor::Anything,
        Flavor::Anything,
        Flavor::Contact,
        Flavor::Radio,
        Flavor::Sixty,
        Flavor::Run,
    ]);
    let mut m = Model {
        flavor,
        st: Status {
            dial_hz: match flavor {
                Flavor::Sixty => r.pick(&[5_357_000.0, 5_355_000.0, 5_346_500.0]),
                _ if r.n(4) == 0 => r.pick(DIALS),
                _ => 14_074_000.0,
            },
            mode: "FT8".into(),
            de_call: if r.one(30) { String::new() } else { ME.into() },
            de_grid: "DM79".into(),
            tx_mode: "FT8".into(),
            tx_df: 1500,
            rx_df: 1500,
            ..Status::default()
        },
        partner: r.pick(CALLS),
    };
    // now and then a second WSJT-X beside it
    let two = r.one(3);
    let mut other = Model {
        flavor: Flavor::Anything,
        st: m.st.clone(),
        partner: r.pick(CALLS),
    };
    // what the clock has been set by so far
    let mut set_by = 0.0;
    // a calmer session gets further into each contact
    let calm = r.one(2);
    let mut at = start;
    let mut helper = r.n(5) != 0;
    let mut list = Vec::new();
    let mut bytes = Vec::new();
    for k in 0..events {
        at += match r.n(20) {
            0 => r.n(100_000) as f64,
            1..=2 => r.n(20_000) as f64,
            3..=8 => r.n(400) as f64,
            9..=14 => {
                // to near a slot boundary
                let next = (at / 15_000.0).floor() * 15_000.0 + 15_000.0;
                next - at
                    + r.pick(&[0.0, 100.0, 400.0, 1_500.0, 2_600.0, 13_000.0, -600.0f64])
                        .max(at - next)
            }
            _ => r.n(4_000) as f64,
        }
        .max(0.0);
        at = at.floor();
        if r.one(40) {
            helper = !helper;
        }
        let second = two && k > 0 && r.one(4);
        if second {
            std::mem::swap(&mut m, &mut other);
        }
        let radio_led = matches!(flavor, Flavor::Radio | Flavor::Sixty);
        // a transmission lasts about 13 s: long enough for the guard to read the radio
        if radio_led && m.st.transmitting && r.n(3) != 0 {
            at += r.pick(&[1_000.0, 2_500.0, 4_000.0, 12_600.0]);
        }
        let pick = if k == 0 {
            0
        } else if radio_led && r.one(2) {
            r.pick(&[0, 0, 0, 0, 42, 62, 68, 70])
        } else {
            r.n(if calm { 70 } else { 100 })
        };
        let pick = if flavor == Flavor::Run && k > 0 {
            // a slot at a time: decodes, ticks, a status, the page, now and then anything
            match r.n(20) {
                0..=4 => 30,
                5..=10 => 45,
                11..=14 => 1,
                15 => 66,
                16 => 72,
                _ => pick,
            }
        } else {
            pick
        };
        if flavor == Flavor::Run {
            helper = k % 97 != 0;
        }
        let (e, b) = match pick {
            0..=19 => {
                if k > 0 {
                    step_status(&mut m, r);
                }
                let b = codec::status("w", &m.st);
                (
                    json!({ "ev": "status", "s": serde_json::to_value(&m.st).unwrap() }),
                    Some(b),
                )
            }
            20..=41 => {
                let d = decode(r, &m, at);
                let j = json!({ "isNew": d.is_new, "timeMs": d.time_ms, "snr": d.snr, "dt": if d.dt.is_nan() { json!("NaN") } else { json!(d.dt) },
                    "df": d.df, "mode": d.mode, "message": d.message, "lowConfidence": d.low_confidence, "offAir": d.off_air });
                (
                    json!({ "ev": "decode", "d": j }),
                    Some(codec::decode("w", &d)),
                )
            }
            42..=56 => (json!({ "ev": "tick" }), None),
            57..=61 => (
                json!({ "ev": "click", "back": r.pick(&[0, 0, 0, 1, 2, 5]), "queue": r.one(5) }),
                None,
            ),
            62..=65 => (radio(r, flavor), None),
            66..=67 => (json!({ "ev": "page" }), None),
            68..=69 => (
                json!({ "ev": "cq", "text": r.pick(&["CQ N0CALL DM79", "cq dx n0call dm79", "CQ POTA N0CALL"]) }),
                None,
            ),
            70..=73 => (json!({ "ev": "cq", "text": "CQ N0CALL DM79" }), None),
            74..=78 => (json!({ "ev": "page" }), None),
            79..=80 => (json!({ "ev": "stopcq" }), None),
            81..=83 => (json!({ "ev": "halt", "auto": r.one(2) }), None),
            84 => (json!({ "ev": "job" }), None),
            85..=86 => (
                json!({ "ev": "held", "v": r.pick(&[None, None, Some("the NanoVNA is on the antenna"), Some("the scanner is using the radio")]) }),
                None,
            ),
            87..=88 => (
                json!({ "ev": "logged", "call": m.partner.replace(['<', '>'], ""), "band": r.pick(&["20M", "40M", "20m"]) }),
                None,
            ),
            _ => (json!({ "ev": "tick" }), None),
        };
        let (mut e, mut b) = (e, b);
        match r.n(60) {
            0 => (e, b) = (json!({ "ev": "step", "by": clock_step(r) }), None),
            1 if two => (e, b) = close_event(if second { "x" } else { "w" }),
            2..=7 => (e, b) = (poll(r), None),
            _ => {}
        }
        let id = if second { "x" } else { "w" };
        if e["ev"] != "close" {
            e["id"] = json!(id);
        }
        if second && b.is_some() && e["ev"] != "close" {
            b = b.map(|b| renamed(&b));
        }
        e["at"] = json!(at + set_by);
        if e["ev"] == "step" {
            set_by += e["by"].as_f64().unwrap();
        }
        e["helper"] = json!(helper);
        list.push(e);
        bytes.push(b);
        if second {
            std::mem::swap(&mut m, &mut other);
        }
    }
    let case = json!({
        "k": "sim",
        "start": start,
        "cls": r.pick(&["", "", "extra", "general", "technician", "advanced", "novice", " ", "other"]),
        "gain": r.pick(&["", "", "3", "-2", "x"]),
        "cqWait": r.pick(&[0, 0, 300]),
        "moveMs": move_ms(r),
        "state": radio(r, flavor)["state"],
        "events": list,
    });
    (case, bytes)
}

/// A session on the slot clock: what it takes to reach the answer windows (a newer caller, a station that keeps
/// sending the same thing, the next CQ), which random events seldom line up.
pub fn scripted(seed: u64, slots: usize) -> Session {
    let r = &mut Rng(seed.wrapping_mul(0xD6E8_FEB8_6659_FD93) | 1);
    for _ in 0..8 {
        r.next();
    }
    const HAMS: &[&str] = &["K1ABC", "W1AW", "K2DEF", "W3XYZ", "N4QRS"];
    let ft4 = r.one(5);
    let p: f64 = if ft4 { 7_500.0 } else { 15_000.0 };
    let mode = if ft4 { "FT4" } else { "FT8" };
    let start = (1_770_000_000_000.0 + r.n(100_000_000) as f64) / 60_000.0;
    let start = start.floor() * 60_000.0;
    let mut st = Status {
        dial_hz: 14_074_000.0,
        mode: mode.into(),
        de_call: ME.into(),
        tx_df: 1500,
        ..Status::default()
    };
    let mut events: Vec<Value> = Vec::new();
    let mut bytes = Vec::new();
    let mut push = |mut e: Value, b: Option<Vec<u8>>, at: f64| {
        e["at"] = json!(at.floor());
        e["helper"] = json!(true);
        events.push(e);
        bytes.push(b);
    };
    let status = |st: &Status| {
        (
            json!({ "ev": "status", "s": serde_json::to_value(st).unwrap() }),
            Some(codec::status("w", st)),
        )
    };
    let heard = |msg: String, at: f64, snr: i32, df: u32| {
        let day = (at % 86_400_000.0) as u32;
        let slot = day - day % p as u32;
        let d = Decode {
            is_new: true,
            time_ms: slot,
            snr,
            dt: 0.2,
            df: f64::from(df),
            mode: if ft4 { "+" } else { "~" }.into(),
            message: msg,
            low_confidence: false,
            off_air: false,
        };
        let j = json!({ "isNew": true, "timeMs": d.time_ms, "snr": d.snr, "dt": d.dt, "df": d.df, "mode": d.mode, "message": d.message, "lowConfidence": false, "offAir": false });
        (
            json!({ "ev": "decode", "d": j }),
            Some(codec::decode("w", &d)),
        )
    };
    let (e, b) = status(&st);
    push(e, b, start);
    push(json!({ "ev": "page" }), None, start + 10.0);
    push(
        json!({ "ev": "cq", "text": "CQ N0CALL DM79" }),
        None,
        start + 20.0,
    );
    let mut partner = r.pick(HAMS);
    let two = r.one(3);
    if two {
        let (e, b) = status(&st);
        push(with_id(e, "x"), b.map(|b| renamed(&b)), start + 40.0);
    }
    // one who never gets our answer says the same over and over
    let stubborn = r.one(3);
    for k in 0..slots {
        let t0 = start + p * (2 * k + 2) as f64;
        // our slot
        st.tx_enabled = r.n(8) != 0;
        st.transmitting = st.tx_enabled;
        st.decoding = false;
        if st.transmitting {
            if !stubborn && r.one(3) {
                st.tx_message = format!("CQ {ME} DM79");
            } else {
                if !stubborn && r.one(4) {
                    partner = r.pick(HAMS);
                }
                st.dx_call = partner.into();
                let last = if stubborn {
                    "-10"
                } else {
                    r.pick(&["-10", "-10", "R-10", "RR73", "73", "DM79"])
                };
                st.tx_message = format!("{partner} {ME} {last}");
            }
        }
        let (e, b) = status(&st);
        push(e, b, t0 + r.pick(&[30.0, 200.0, 900.0, 3_000.0]));
        st.transmitting = false;
        if r.one(12) {
            st.tx_enabled = false;
        }
        let (e, b) = status(&st);
        push(e, b, t0 + p * r.pick(&[0.86, 0.86, 0.86, 0.5]));
        // their slot
        let t1 = t0 + p;
        let mut at = t1 + p * 0.83;
        for _ in 0..r.pick(&[0, 1, 1, 1, 2, 3]) {
            let msg = if stubborn {
                format!("{ME} {partner} {}", r.pick(&["EM48", "-12"]))
            } else {
                match r.n(6) {
                    0 => format!("{ME} {partner} {}", last_word(r)),
                    1..=3 => format!("{ME} {} {}", r.pick(HAMS), r.pick(&["EM48", "-05", "EM48"])),
                    4 => format!(
                        "{partner} {} {}",
                        r.pick(HAMS),
                        r.pick(&["-05", "EM48", "RR73"])
                    ),
                    _ => format!("CQ {} FN42", r.pick(HAMS)),
                }
            };
            let (e, b) = heard(msg, t1 + 100.0, r.n(30) as i32 - 20, 300 + r.n(2200) as u32);
            push(e, b, at);
            at += 40.0;
        }
        if r.one(12) {
            push(
                json!({ "ev": "click", "back": 0, "queue": r.one(3) }),
                None,
                at + r.pick(&[5.0, 100.0, 299.0, 301.0]),
            );
        }
        if r.one(25) {
            let after = at + r.pick(&[10.0, 200.0]);
            push(
                json!({ "ev": r.pick(&["halt", "stopcq", "job"]), "auto": false }),
                None,
                after,
            );
            // a click in the middle of the Halt's repeats
            if r.one(2) {
                push(
                    json!({ "ev": "click", "back": 0, "queue": r.one(2) }),
                    None,
                    after + r.pick(&[50.0, 500.0, 1_300.0]),
                );
            }
        }
        if two && r.one(3) {
            let (e, b) = status(&st);
            push(with_id(e, "x"), b.map(|b| renamed(&b)), at + 15.0);
        }
        if two && r.one(30) {
            let (e, b) = close_event("x");
            push(e, b, at + 30.0);
        }
        if r.one(3) {
            push(poll(r), None, at + r.pick(&[1.0, 350.0, 900.0]));
        }
        if r.n(5) != 0 {
            push(json!({ "ev": "page" }), None, at + 20.0);
        }
        // the twice-a-second ticks near the end of their slot, where the decisions are
        for back in [2_100.0, 1_400.0, 900.0, 300.0] {
            if r.n(3) != 0 {
                push(json!({ "ev": "tick" }), None, at.max(t1 + p - back) + 1.0);
            }
        }
    }
    // Call CQ, the press handed over, something that stops it, and only then Enable Tx on
    for k in 0..2 {
        let t = start + p * (2 * (slots + 2 + k)) as f64;
        st.tx_enabled = false;
        st.transmitting = false;
        let (e, b) = status(&st);
        push(e, b, t);
        push(json!({ "ev": "page" }), None, t + 10.0);
        push(
            json!({ "ev": "cq", "text": "CQ N0CALL DM79" }),
            None,
            t + 20.0,
        );
        let press = t + r.pick(&[900.0, 1_500.0]);
        push(
            json!({ "ev": "poll", "volume": 0.5, "hold": true }),
            None,
            press,
        );
        let stop = r.pick(&["halt", "stopcq", "job", "held", "none"]);
        let at = press + r.pick(&[100.0, 1_300.0]);
        match stop {
            "none" => {}
            "held" => push(json!({ "ev": "held", "v": "testing" }), None, at),
            ev => push(json!({ "ev": ev, "auto": false }), None, at),
        }
        push(json!({ "ev": "tick" }), None, at + 200.0);
        if stop == "held" {
            push(json!({ "ev": "held", "v": null }), None, at + 210.0);
        }
        if r.one(4) {
            push(
                json!({ "ev": "cq", "text": "CQ N0CALL DM79" }),
                None,
                at + 220.0,
            );
        }
        st.tx_enabled = true;
        st.tx_message = "CQ N0CALL DM79".into();
        let (e, b) = status(&st);
        push(e, b, at + r.pick(&[300.0, 1_400.0, 3_500.0, 5_500.0]));
    }
    // events in time order
    let mut order: Vec<usize> = (0..events.len()).collect();
    order.sort_by(|&a, &b| {
        events[a]["at"]
            .as_f64()
            .unwrap()
            .total_cmp(&events[b]["at"].as_f64().unwrap())
    });
    let mut order_events: Vec<Value> = order.iter().map(|&i| events[i].clone()).collect();
    let mut bytes: Vec<_> = order.iter().map(|&i| bytes[i].clone()).collect();
    if r.one(4) && order_events.len() > 8 {
        // the clock is set once in the middle: all that follows is that much later or earlier
        let n = 4 + r.n(order_events.len() - 8);
        let by = clock_step(r);
        let at = order_events[n]["at"].as_f64().unwrap();
        for e in &mut order_events[n..] {
            e["at"] = json!(e["at"].as_f64().unwrap() + by);
        }
        order_events.insert(
            n,
            json!({ "ev": "step", "by": by, "at": at, "helper": true }),
        );
        bytes.insert(n, None);
    }
    let case = json!({
        "k": "sim",
        "start": start,
        "moveMs": move_ms(r),
        "cls": r.pick(&["", "extra", "general", "genral"]),
        "gain": "",
        "cqWait": r.pick(&[0, 300]),
        "state": { "wsjtx.tries": r.pick(&["1", "1", "2", "0"]), "wsjtx.tries.first": r.pick(&["", "2"]) },
        "events": order_events,
    });
    (case, bytes)
}

fn with_id(mut e: Value, id: &str) -> Value {
    e["id"] = json!(id);
    e
}

/// The same packet from the instance "x" (the ids are one letter each).
fn renamed(b: &[u8]) -> Vec<u8> {
    let mut b = b.to_vec();
    assert_eq!(&b[12..17], &[0, 0, 0, 1, b'w'], "a packet of w");
    b[16] = b'x';
    b
}
