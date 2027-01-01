//! The WSJT-X codec both ways and the pure rules of `w1giv_core::wsjtx` and `rules60` against the TypeScript, on
//! made-up traffic with mutations: compound and hashed calls, contest exchanges, odd spacing, cut-off and bit-flipped
//! packets. `W1GIV_FUZZ_N` sets how many of each cheap kind (default 1200); `W1GIV_FUZZ_SEED` moves the seed. Needs
//! `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose. The rules inside the TypeScript's Hub class are in
//! `wsjtx_sim.rs`.

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use w1giv_core::jsutil::{self, Num};
use w1giv_core::privileges as privs;
use w1giv_core::rules60::{self, Kind};
use w1giv_core::wsjtx::boost::{Boost, BoostStep, RadioNow};
use w1giv_core::wsjtx::codec::{self, Parsed};
use w1giv_core::wsjtx::configure::configure_from;
use w1giv_core::wsjtx::drive::{self, RigRead};
use w1giv_core::wsjtx::guards::held_reason;
use w1giv_core::wsjtx::logged::{self, LookupName, Position, TxPower};
use w1giv_core::wsjtx::psk_upload::{Receiver, Spot, Uploader};
use w1giv_core::wsjtx::slot;
use w1giv_core::wsjtx::text::{self, Entity};
use w1giv_core::wsjtx::types::{
    Caller, Decode, DecodeOut, Instance, Meter, Sent, Status, WConfigure, Wait, iso,
};
use w1giv_core::wsjtx::unlogged::{self, Unlogged};
use w1giv_core::wsjtx::{link, spot, status};

#[path = "support/harness.rs"]
mod harness;
use harness::{root, support};
#[path = "support/wsjtx_ts.rs"]
mod ts;
use ts::{CALLS, GRIDS, ME, ODD, Rng, last_word, message, same};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
/// A double as its bits.
fn bits(x: f64) -> String {
    let x = if x.is_nan() { f64::NAN } else { x };
    hex(&x.to_be_bytes())
}
/// A number as the harness writes it: the ones JSON cannot hold as words.
fn num(x: f64) -> Value {
    if x.is_nan() {
        json!("#NaN")
    } else if x.is_infinite() {
        json!(if x > 0.0 { "#Infinity" } else { "#-Infinity" })
    } else if x == 0.0 && x.is_sign_negative() {
        json!("#-0")
    } else {
        json!(Num(x))
    }
}
fn opt(x: Option<f64>) -> Value {
    x.map_or(Value::Null, num)
}

// ---- inputs ---------------------------------------------------------------------------------------------------------

fn word(r: &mut Rng) -> String {
    match r.n(12) {
        0 => String::new(),
        1 => r.pick(CALLS).into(),
        2 => r.pick(GRIDS).into(),
        3 => message(r),
        4 => (0..r.n(6))
            .map(|_| char::from_u32(r.n(0x3000) as u32).unwrap_or('x'))
            .collect(),
        5 => "\u{1f4fb}\0é".into(),
        _ => r.pick(ODD).into(),
    }
}

fn double(r: &mut Rng) -> f64 {
    match r.n(12) {
        0 => 0.0,
        1 => -0.0,
        2 => -1.0,
        3 => 0.5,
        4 => 4_294_967_296.0 + r.n(1000) as f64,
        5 => 1e300,
        6 => -(r.n(100_000) as f64) / 7.0,
        _ => r.n(60_000_000) as f64 / r.pick(&[1.0, 1.0, 1.0, 3.0, 1000.0]),
    }
}

const MODES: &[&str] = &[
    "FT8", "FT8", "FT8", "FT4", "ft8", "Q65", "FST4", "FST4W", "JT65", "JT9", "MSK144", "msk144",
    "WSPR", "JT4", "FT2", "Echo", "FreqCal", "", "X",
];
const DIALS: &[f64] = &[
    14_074_000.0,
    7_074_000.0,
    5_357_000.0,
    5_355_000.0,
    5_364_500.0,
    5_330_500.0,
    5_366_499.0,
    5_351_500.0,
    3_573_000.0,
    1_840_000.0,
    50_313_000.0,
    144_174_000.0,
    432_174_000.0,
    14_000_000.0,
    14_350_000.0,
    0.0,
    10_136_000.0,
    28_074_000.0,
    222_100_000.0,
    902_000_000.0,
    1_296_174_000.0,
    475_600.0,
    137_000.0,
    40_680_000.0,
];

fn dial(r: &mut Rng) -> f64 {
    match r.n(5) {
        0 => r.pick(DIALS) + r.n(6000) as f64 - 3000.0,
        1 => 5_250_000.0 + r.n(210_000) as f64,
        2 => r.n(500_000_000) as f64,
        _ => r.pick(DIALS),
    }
    .max(0.0)
}

fn a_status(r: &mut Rng) -> Status {
    Status {
        dial_hz: dial(r).floor(),
        mode: r.pick(MODES).into(),
        dx_call: if r.one(5) {
            String::new()
        } else {
            r.pick(CALLS).into()
        },
        report: if r.one(3) { word(r) } else { "-10".into() },
        tx_mode: r.pick(MODES).into(),
        tx_enabled: r.one(2),
        transmitting: r.one(2),
        decoding: r.one(3),
        rx_df: r.n(3000) as u32,
        tx_df: if r.one(20) {
            u32::MAX
        } else {
            r.n(3000) as u32
        },
        de_call: if r.one(10) { String::new() } else { ME.into() },
        de_grid: r.pick(GRIDS).into(),
        dx_grid: word(r),
        tx_watchdog: r.one(10),
        sub_mode: r
            .pick(&["", "", "A", "B", "C", "D", "E", "H", "a", "Z", "AB"])
            .into(),
        fast_mode: r.one(4),
        tr_period: r.pick(&[
            None,
            None,
            Some(5),
            Some(10),
            Some(15),
            Some(30),
            Some(60),
            Some(120),
            Some(300),
            Some(900),
            Some(1800),
            Some(0),
            Some(7),
        ]),
        config: if r.one(2) { word(r) } else { "Default".into() },
        tx_message: if r.one(4) { String::new() } else { message(r) },
        special_op: r.pick(&[None, Some(0), Some(1), Some(7), Some(255)]),
        freq_tolerance: r.pick(&[None, Some(None), Some(Some(0)), Some(Some(200))]),
    }
}

fn a_decode(r: &mut Rng) -> Decode {
    Decode {
        is_new: r.n(8) != 0,
        time_ms: match r.n(8) {
            0 => u32::MAX,
            1 => r.next() as u32,
            _ => r.n(86_400_000) as u32,
        },
        snr: match r.n(10) {
            0 => i32::MIN,
            1 => i32::MAX,
            _ => r.n(60) as i32 - 30,
        },
        dt: match r.n(10) {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => -0.0,
            _ => r.n(400) as f64 / 100.0 - 2.0,
        },
        df: f64::from(r.n(5000) as u32),
        mode: r
            .pick(&["~", "+", "`", "#", ":", "&", "$", "@", "", "é"])
            .into(),
        message: if r.one(10) { word(r) } else { message(r) },
        low_confidence: r.one(10),
        off_air: r.one(10),
    }
}

fn decode_json(d: &Decode) -> Value {
    let dt = if d.dt.is_finite() {
        json!(d.dt)
    } else {
        json!(if d.dt.is_nan() {
            "NaN"
        } else if d.dt > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        })
    };
    json!({ "isNew": d.is_new, "timeMs": d.time_ms, "snr": d.snr, "dt": dt, "df": d.df, "mode": d.mode,
        "message": d.message, "lowConfidence": d.low_confidence, "offAir": d.off_air })
}

fn a_packet(r: &mut Rng) -> Vec<u8> {
    let id = r.pick(&["WSJT-X", "w", "WSJT-X - rig2", "", "é\u{1f4fb}"]);
    let mut b = match r.n(8) {
        0..=2 => codec::status(id, &a_status(r)),
        3..=4 => codec::decode(id, &a_decode(r)),
        5 if r.one(2) => codec::heartbeat(id, &word(r)),
        5 => codec::adif(id, &word(r)),
        _ => {
            // any kind, WSPR among them, with whatever follows
            let kind = r.pick(&[0u32, 1, 2, 3, 6, 10, 12, 14, 99, u32::MAX]);
            let mut b = 0xadbc_cbdau32.to_be_bytes().to_vec();
            b.extend(2u32.to_be_bytes());
            b.extend(kind.to_be_bytes());
            b.extend((id.len() as u32).to_be_bytes());
            b.extend(id.as_bytes());
            if kind == 10 {
                b.push(r.n(3) as u8);
                b.extend((r.n(86_400_000) as u32).to_be_bytes());
                b.extend((r.n(60) as i32 - 30).to_be_bytes());
                b.extend((r.n(100) as f64 / 10.0).to_be_bytes());
                b.extend((14_095_600u64 + r.n(1000) as u64).to_be_bytes());
                b.extend((r.n(9) as i32 - 4).to_be_bytes());
                for s in [r.pick(CALLS), r.pick(GRIDS)] {
                    b.extend((s.len() as u32).to_be_bytes());
                    b.extend(s.as_bytes());
                }
                b.extend((r.n(60) as i32).to_be_bytes());
                b.push(r.n(2) as u8);
            } else {
                b.extend((0..r.n(60)).map(|_| r.n(256) as u8));
            }
            b
        }
    };
    match r.n(10) {
        0..=1 => b.truncate(r.n(b.len() + 1)),
        2..=3 => {
            for _ in 0..1 + r.n(6) {
                let at = r.n(b.len());
                b[at] ^= 1 << r.n(8);
            }
        }
        4 => {
            let at = r.n(b.len());
            let v = r.pick(&[0u8, 0xff, 0x80, 0xc0, 0xf4, 0xed]);
            for x in b.iter_mut().skip(at).take(1 + r.n(8)) {
                *x = v;
            }
        }
        5 => b.extend((0..r.n(30)).map(|_| r.n(256) as u8)),
        _ => {}
    }
    b
}

fn parsed_json(p: Option<Parsed>) -> Value {
    let Some(p) = p else { return Value::Null };
    match p {
        Parsed::Heartbeat {
            id,
            max_schema,
            version,
            revision,
        } => {
            json!({ "type": "heartbeat", "id": id, "maxSchema": max_schema, "version": version, "revision": revision })
        }
        Parsed::Status { id, status } => json!({ "type": "status", "id": id, "status": status }),
        Parsed::Decode { id, decode: d } => {
            let mut j = decode_json(&d);
            j["dt"] = json!(bits(d.dt));
            json!({ "type": "decode", "id": id, "decode": j })
        }
        Parsed::Clear { id } => json!({ "type": "clear", "id": id }),
        Parsed::Close { id } => json!({ "type": "close", "id": id }),
        Parsed::Adif { id, adif } => json!({ "type": "adif", "id": id, "adif": adif }),
        Parsed::Wspr { id, wspr: w } => json!({ "type": "wspr", "id": id, "wspr": {
            "isNew": w.is_new, "timeMs": w.time_ms, "snr": w.snr, "dt": bits(w.dt), "freqHz": Num(w.freq_hz), "drift": w.drift,
            "call": w.call, "grid": w.grid, "power": w.power, "offAir": w.off_air } }),
        Parsed::Other { id, kind } => json!({ "type": "other", "id": id, "kind": kind }),
    }
}

// ---- the kinds of case ----------------------------------------------------------------------------------------------

type Case = (Value, Value);

fn parse_case(r: &mut Rng) -> Case {
    let b = a_packet(r);
    (
        json!({ "k": "parse", "hex": hex(&b) }),
        parsed_json(codec::parse(&b)),
    )
}

fn enc_case(r: &mut Rng) -> Case {
    let id = word(r);
    let d = a_decode(r);
    let s = a_status(r);
    let text = word(r);
    let flag = r.one(2);
    let modifiers = r.n(256) as u8;
    let window = r.n(3) as u8;
    let o = |r: &mut Rng| if r.one(2) { None } else { Some(double(r)) };
    let os = |r: &mut Rng| if r.one(2) { None } else { Some(word(r)) };
    let cfg = WConfigure {
        fast_mode: if r.one(3) { None } else { Some(r.one(2)) },
        mode: os(r),
        submode: os(r),
        tr_period: o(r),
        rx_df: o(r),
        freq_tolerance: o(r),
        dx_call: os(r),
        dx_grid: os(r),
        generate: if r.one(2) { None } else { Some(r.one(2)) },
    };
    let text_cfg = WConfigure {
        mode: Some(text.clone()),
        ..WConfigure::default()
    };
    let out: Vec<Vec<u8>> = vec![
        codec::reply(&id, &d, modifiers),
        codec::halt_tx(&id, flag),
        codec::free_text(&id, &text, flag),
        codec::replay(&id),
        codec::configure(&id, &cfg),
        codec::configure(&id, &text_cfg),
        codec::clear(&id, window),
        codec::location(&id, &text),
        codec::switch_config(&id, &text),
        codec::heartbeat(&id, &text),
        codec::heartbeat(&id, "2.7.0"),
        codec::decode(&id, &d),
        codec::status(&id, &s),
        codec::adif(&id, &text),
    ];
    let mut cfg_json = serde_json::to_value(&cfg).unwrap();
    for k in ["trPeriod", "rxDf", "freqTolerance"] {
        // a whole number goes as one
        if let Some(x) = cfg_json.get(k).and_then(Value::as_f64) {
            cfg_json[k] = json!(Num(x));
        }
    }
    (
        json!({ "k": "enc", "id": id, "d": decode_json(&d), "s": s, "text": text, "flag": flag, "mod": modifiers, "window": window, "cfg": cfg_json }),
        json!(out.iter().map(|b| hex(b)).collect::<Vec<_>>()),
    )
}

fn entity(r: &mut Rng) -> Option<(i64, &'static str)> {
    (r.n(5) != 0).then(|| {
        (
            r.pick(&[291, 291, 1, 230, 6, 110, 0]),
            r.pick(&["NA", "NA", "EU", "AS", "SA", "OC", "AF", "AN"]),
        )
    })
}

fn text_case(r: &mut Rng) -> Case {
    let m = message(r);
    let me = r.pick(&[ME, ME, "n0call", "K1ABC", "", "PJ4/K1ABC", "<...>"]);
    let mut who = Map::new();
    for w in text::words(&m).iter().chain([&me.to_uppercase()]) {
        if let Some((dxcc, cont)) = entity(r) {
            who.insert(w.clone(), json!({ "dxcc": dxcc, "cont": cont }));
            who.insert(text::bare(w), json!({ "dxcc": dxcc, "cont": cont }));
        }
    }
    let p = text::parse_message(&m, me);
    let look = |c: &str| {
        who.get(c).map(|v| Entity {
            dxcc: v["dxcc"].as_i64().unwrap(),
            cont: v["cont"].as_str().unwrap().into(),
        })
    };
    let want = json!({
        "p": { "cq": p.cq, "call": p.call, "grid": p.grid, "toMe": p.to_me },
        "cq": text::cq_not_for_me(&m, me, look),
        "opens": text::opens_qso(&m),
        "bare": text::bare(&m),
        "can": text::can_send_grid(&m),
        "can1": m.split(' ').map(text::can_send_grid).collect::<Vec<_>>(),
    });
    (json!({ "k": "text", "m": m, "me": me, "who": who }), want)
}

fn utc_text(r: &mut Rng, now: f64) -> String {
    match r.n(10) {
        0 => r
            .pick(&[
                "",
                "1",
                "12345",
                "1234567",
                "abcdef",
                "999999",
                "240000",
                "12 456",
                "１２３４５６",
            ])
            .into(),
        1 => format!("{:06}", r.n(1_000_000)),
        _ => slot::hhmmss(
            ((now + r.n(120_000) as f64 - 60_000.0) % 86_400_000.0 / 7500.0).floor() * 7500.0,
        ),
    }
}

fn a_now(r: &mut Rng) -> f64 {
    let day = 1_770_000_000_000.0 - 1_770_000_000_000.0 % 86_400_000.0;
    day + match r.n(4) {
        // round midnight
        0 => r.n(120_000) as f64 - 60_000.0,
        _ => r.n(200_000_000) as f64,
    }
}

fn slot_case(r: &mut Rng) -> Case {
    let st = a_status(r);
    let now = a_now(r);
    let utc = utc_text(r, now);
    let ps = r.pick(&[15.0, 15.0, 7.5, 30.0, 60.0, 5.0, 120.0, 0.0, 1.0]);
    let tr = st.tr_period.map(f64::from);
    let (lo, hi) = st.tx_span();
    let want = json!({
        "sig": num(slot::signal_hz(&st.mode, &st.sub_mode, tr)), "span": [num(lo), num(hi)], "ps": num(st.period_s()),
        "band": slot::band_of(st.dial_hz), "dead": num(slot::answer_deadline(&utc, ps, now)), "into": num(slot::into_slot(&utc, ps, now)),
    });
    (
        json!({ "k": "slot", "st": st, "utc": utc, "ps": ps, "now": now }),
        want,
    )
}

fn loose(r: &mut Rng) -> Value {
    match r.n(14) {
        0 => Value::Null,
        1 => json!(true),
        2 => json!(false),
        3 => json!(""),
        4 => json!(word(r)),
        5 => json!([r.n(3000)]),
        6 => json!([]),
        7 => json!({}),
        8 => json!(r.pick(&[
            "1500", " 30 ", "0x10", "1e3", "Infinity", "-0", "15.5", "1_0", "0b11"
        ])),
        9 => json!(r.n(100) as f64 / 3.0),
        10 => json!(-(r.n(100) as i64)),
        11 => json!(r.pick(MODES)),
        12 => json!(r.pick(&[0u64, 4_294_967_295, 4_294_967_296, 1_000_000])),
        _ => json!(r.n(3000)),
    }
}

fn cfg_case(r: &mut Rng) -> Case {
    let mut b = Map::new();
    for k in [
        "mode",
        "submode",
        "trPeriod",
        "rxDf",
        "freqTolerance",
        "fastMode",
        "dxCall",
        "dxGrid",
        "generate",
        "other",
    ] {
        if r.one(5) {
            // mostly what the page sends, so whole requests get through
            let good = match k {
                "mode" => json!(r.pick(&["FT8", "ft4", "Q65", "MSK144", "WSPR", "JT65"])),
                "submode" => json!(r.pick(&["", "a", "B", "H"])),
                "trPeriod" => json!(r.pick(&[5, 15, 30, 300, 1800])),
                "rxDf" => json!(r.pick(&[200, 1500, 5000])),
                "freqTolerance" => json!(r.pick(&[0, 10, 1000])),
                "fastMode" | "generate" => json!(r.one(2)),
                "dxCall" => json!(r.pick(CALLS)),
                "dxGrid" => json!(r.pick(&["DM79", "dm79wa", ""])),
                _ => json!(1),
            };
            if r.n(4) != 0 {
                b.insert(k.into(), good);
                continue;
            }
            let v = match k {
                "mode" if r.n(3) != 0 => json!(r.pick(MODES)),
                "submode" if r.one(2) => json!(r.pick(&["", "A", "b", "H", "I", "AB"])),
                "dxCall" if r.one(2) => json!(r.pick(CALLS)),
                "dxGrid" if r.one(2) => {
                    json!(r.pick(&["DM79", "dm79wa", "DM7", "", "ZZ00", "DM79WA12"]))
                }
                "trPeriod" if r.one(2) => {
                    json!(r.pick(&[5, 10, 15, 30, 60, 120, 300, 900, 1800, 7]))
                }
                _ => loose(r),
            };
            b.insert(k.into(), v);
        }
    }
    let st = if r.one(4) { None } else { Some(a_status(r)) };
    let want = match configure_from(&b, st.as_ref()) {
        Ok(c) => json!({ "ok": c }),
        Err(e) => json!({ "err": e }),
    };
    (json!({ "k": "cfg", "b": b, "st": st }), want)
}

fn r60_case(r: &mut Rng) -> Case {
    let gain: Option<&str> = r.pick(&[
        None,
        Some(""),
        Some("0"),
        Some("3"),
        Some("-2.5"),
        Some("6.02"),
        Some("x"),
        Some(" 2 "),
        Some("Infinity"),
        Some("40"),
        Some("-40"),
    ]);
    let g = rules60::gain_dbd(gain);
    let lo = if r.one(2) {
        dial(r) + r.pick(&[0.0, 1.0, 300.0, 1500.0, -1500.0, 0.5, 49.0, 51.0])
    } else {
        let c = r.pick(&[
            5_332_000.0,
            5_348_000.0,
            5_373_000.0,
            5_405_000.0,
            5_351_500.0,
            5_366_500.0,
        ]);
        c + r.pick(&[
            -1500.0, -1451.0, -1449.0, -1400.0, -1401.0, -2900.0, -50.0, 0.0, -25.0,
        ]) + r.n(3) as f64
            - 1.0
    };
    let hi = lo
        + r.pick(&[
            0.0, 50.0, 90.0, 300.0, 2400.0, 2700.0, 2800.0, 2801.0, 3000.0,
        ]);
    let mode = r.pick(&[
        "CW", "CWR", "RTTY", "RTTYR", "USB", "usb", "PKTUSB", "LSB", "PKTLSB", "AM", "FM", "WFM",
        "AMS", "PKTFM", "PKTAM", "FMN", "FT8", "",
    ]);
    let erp = r.pick(&[9.15, 100.0, 0.0, 1.0, 50.0]);
    let watts = if r.one(3) {
        None
    } else {
        Some(r.pick(&[
            0.0, 5.0, 9.1, 9.15, 9.2, 9.25, 10.0, 45.9, 46.0, 99.9, 100.0, 100.04, 100.06, 120.0,
        ]))
    };
    let w = rules60::where60(lo, hi, g).map(|w| {
        let mut m = json!({ "kind": if w.kind == Kind::Segment { "segment" } else { "channel" }, "maxW": num(w.max_w) });
        if let Some(c) = w.channel {
            m["channel"] = num(c);
        }
        m
    });
    let span = rules60::span_of(lo, mode).map(|(a, b)| json!([num(a), num(b)]));
    let want = json!({
        "watts": num(rules60::radio_watts(erp, g)), "where": w, "span": span, "why": rules60::check60(lo, hi, mode, watts, g),
        "lim": opt(rules60::limit60(lo, mode, g)), "is": rules60::is_60m(lo),
    });
    (
        json!({ "k": "r60", "gain": gain, "lo": lo, "hi": hi, "mode": mode, "erp": erp, "watts": watts }),
        want,
    )
}

fn priv_case(r: &mut Rng) -> Case {
    let cls = r.pick(&[
        "extra",
        "Extra",
        " general ",
        "technician",
        "advanced",
        "novice",
        "",
        "x",
        "GENERAL",
        " ",
        "genral",
    ]);
    let edge = r.pick(&[
        1_800_000.0,
        2_000_000.0,
        3_500_000.0,
        3_525_000.0,
        3_600_000.0,
        5_330_500.0,
        5_351_500.0,
        5_366_500.0,
        7_000_000.0,
        7_025_000.0,
        7_100_000.0,
        7_125_000.0,
        7_300_000.0,
        10_100_000.0,
        10_150_000.0,
        14_000_000.0,
        14_025_000.0,
        14_150_000.0,
        14_175_000.0,
        14_225_000.0,
        14_350_000.0,
        18_068_000.0,
        18_110_000.0,
        21_000_000.0,
        21_025_000.0,
        21_200_000.0,
        24_890_000.0,
        24_930_000.0,
        28_000_000.0,
        28_300_000.0,
        28_500_000.0,
        29_700_000.0,
        50_100_000.0,
        54_000_000.0,
        144_100_000.0,
        148_000_000.0,
        222_000_000.0,
        420_000_000.0,
        450_000_000.0,
    ]);
    let lo = if r.one(4) {
        dial(r)
    } else {
        edge + r.pick(&[-3000.0, -1.0, 0.0, 1.0, 300.0, -300.0, 100_000.0])
    };
    let hi = lo + r.pick(&[0.0, 50.0, 2400.0, 2700.0, 100_000.0]);
    let c = privs::parse_license_class(Some(cls));
    let mode = r.pick(&["USB", "LSB", "FM", "PKTFM", "PKTUSB", "PKTLSB"]);
    let setting = privs::class_setting(Some(cls));
    let want = json!({
        "cls": c.map(privs::LicenseClass::value), "d": privs::check_privileges(c, lo, hi), "i": privs::check_image_privileges(c, lo, hi),
        "unread": setting.unreadable(), "send": privs::sstv_send_refusal(setting, lo, mode),
    });
    (
        json!({ "k": "priv", "cls": cls, "lo": lo, "hi": hi, "mode": mode }),
        want,
    )
}

fn state_text(r: &mut Rng) -> String {
    match r.n(5) {
        0 => word(r),
        1 => r
            .pick(&[
                "0", "1", "2", "20", "21", "-1", "1.5", " 3 ", "0x5", "1e1", "", "-0",
            ])
            .into(),
        2 => format!("{},{}", r.n(120) as f64 / 10.0, r.n(120) as f64 / 10.0),
        3 => r
            .pick(&[
                "2",
                ",",
                "2,",
                ",3",
                "1.2,1.5",
                "5,10",
                "5.01,10.01",
                "a,b",
                "2,3,4",
            ])
            .into(),
        _ => r.n(30).to_string(),
    }
}

fn some_text(r: &mut Rng, pool: &[&str]) -> Option<String> {
    match r.n(5) {
        0 => None,
        1 => Some(word(r)),
        _ => Some(r.pick(pool).into()),
    }
}

fn misc_case(r: &mut Rng) -> Case {
    let mut state = Map::new();
    for k in ["wsjtx.tries", "wsjtx.tries.first", "wsjtx.swr"] {
        if r.n(3) != 0 {
            state.insert(k.into(), json!(state_text(r)));
        }
    }
    let get = |k: &str| state.get(k).and_then(Value::as_str);
    let addr = r.pick(&[
        "127.0.0.1",
        "10.0.0.3",
        "172.17.0.1",
        "172.32.0.1",
        "192.168.1.20",
        "8.8.8.8",
        "100.64.0.1",
        "::1",
        "::ffff:192.168.1.2",
        "fe80::1",
        "fd00::2",
        "169.254.1.1",
        "",
        "192.168.1.01",
        "300.1.1.1",
    ]);
    let spec = r.pick(&[
        "private",
        "private",
        "any",
        "",
        "192.168.1.0/24",
        "8.8.8.8",
        "10.0.0.0/8, 8.8.8.8/32",
        "0.0.0.0/0",
        "private,8.8.8.8",
        "192.168.1.0/33",
        "x/8",
        " 10.0.0.3 ",
        "10.0.0.3/abc",
        "::1",
    ]);
    let name = some_text(
        r,
        &[
            "PAT SMITH",
            "pat",
            "McKay Jo",
            " Lee",
            "JEAN-PIERRE X",
            "O'BRIEN",
            "ÉLODIE",
            "X Æ",
        ],
    );
    let city = some_text(
        r,
        &[
            "DAYTON",
            "dayton",
            "Fort Collins",
            "NEW YORK",
            "st. louis",
            "MÜNCHEN",
        ],
    );
    let st_name = some_text(r, &["OH", "CO", "oh", "ON", "Bavaria", "O", "HI"]);
    let ent = some_text(r, &["United States", "Germany", "Canada", ""]);
    let dxcc = r.pick(&[
        None,
        Some(291.0),
        Some(6.0),
        Some(110.0),
        Some(230.0),
        Some(0.0),
    ]);
    let mut look = Map::new();
    for (k, v) in [
        ("name", &name),
        ("city", &city),
        ("state", &st_name),
        ("entity", &ent),
    ] {
        if let Some(v) = v {
            look.insert(k.into(), json!(v));
        }
    }
    if let Some(d) = dxcc {
        look.insert("dxcc".into(), json!(Num(d)));
    }
    let who = logged::who_of(&LookupName {
        name: name.as_deref(),
        city: city.as_deref(),
        state: st_name.as_deref(),
        entity: ent.as_deref(),
        dxcc,
        country: None,
        lat: None,
        lon: None,
    });
    let level = |r: &mut Rng| match r.n(8) {
        0 => None,
        1 => Some(0.0),
        2 => Some(1.0),
        3 => Some(r.pick(&[0.15, 0.3, 0.6, 0.05, 0.149, 0.301, 0.601, 1.01, -0.1])),
        _ => Some(r.n(1000) as f64 / 1000.0),
    };
    let watts_of = |r: &mut Rng| {
        if r.one(5) {
            None
        } else {
            Some(
                r.pick(&[
                    0.0, 0.4, 0.99, 1.0, 4.0, 8.0, 20.0, 24.75, 25.0, 50.0, 100.0, 2.5, 30.0, 39.0,
                    40.0, 41.0, 41.7,
                ]) + if r.one(3) {
                    r.n(100) as f64 / 100.0
                } else {
                    0.0
                },
            )
        }
    };
    let vol = level(r).unwrap_or(0.5);
    let (alc, fwd, set_w) = (level(r), watts_of(r), watts_of(r));
    let watts = watts_of(r).unwrap_or(0.6);
    let mut wst = a_status(r);
    if r.n(3) != 0 {
        wst.mode = r.pick(&["FT8", "FT4"]).into();
        wst.transmitting = false;
    }
    let online = r.n(5) != 0;
    let rig = RigRead {
        online,
        ptt: r.one(6),
        mode: Some(r.pick(&["PKTUSB", "PKTUSB", "PKTUSB", "USB"]).into()),
        freq: if r.one(8) {
            None
        } else {
            Some((wst.dial_hz + r.pick(&[0.0, 0.0, 100.0, 101.0, -100.0, 5000.0])).max(0.0))
        },
        passband: if r.one(8) {
            None
        } else {
            Some(r.pick(&[0.0, 1200.0, 2400.0, 2799.0, 2800.0, 3000.0]))
        },
    };
    let wst = if r.one(10) { None } else { Some(wst) };
    let mut rig_json =
        json!({ "status": if online { "online" } else { "offline" }, "ptt": rig.ptt });
    for (k, v) in [
        ("mode", json!(rig.mode)),
        ("freq", json!(rig.freq)),
        ("passband", json!(rig.passband)),
    ] {
        if !v.is_null() {
            rig_json[k] = v;
        }
    }
    let (w, st_) = (
        r.pick(&[1.0, 1.2, 2.0, 2.5, 5.0, 5.1, f64::NAN]),
        r.pick(&[1.4, 1.5, 2.0, 2.5, 3.0, 10.0, 10.1]),
    );
    let free = if r.one(2) { word(r) } else { message(r) };
    let lim = status::swr_limits(get("wsjtx.swr"));
    let want = json!({
        "allowed": link::allowed(addr, spec),
        "swr": { "warn": num(lim.warn), "stop": num(lim.stop) },
        "tries": status::tries_limit(get("wsjtx.tries")),
        "first": status::first_tries(get("wsjtx.tries.first"), get("wsjtx.tries")),
        "who": who,
        "step": opt(drive::audio_step(vol, alc, fwd, set_w)),
        "narrow": opt(drive::too_narrow(wst.as_ref(), &rig)),
        "boost": opt(w1giv_core::wsjtx::boost::boost_to(watts)),
        "swrSet": status::swr_setting(w, st_).ok(),
        "free": status::free_text_check(&free).unwrap_or_else(|e| e),
    });
    (
        json!({ "k": "misc", "state": state, "addr": addr, "spec": spec, "look": look, "vol": vol, "alc": alc, "fwd": fwd, "setW": set_w, "st": wst, "rig": rig_json, "watts": watts, "warn": if w.is_nan() { json!("x") } else { json!(w) }, "stop": st_, "free": free }),
        want,
    )
}

fn adif_date(r: &mut Rng) -> String {
    match r.n(14) {
        0 => String::new(),
        1 => r
            .pick(&[
                "20260230",
                "20261301",
                "20260100",
                "2026012",
                "202601010",
                "2026-1-1",
                "2026ab01",
                "20240229",
                "00000101",
                "99991231",
                "20260132",
            ])
            .into(),
        _ => format!("202602{:02}", 1 + r.n(3)),
    }
}
fn adif_time(r: &mut Rng) -> String {
    match r.n(14) {
        0 => String::new(),
        1 => r
            .pick(&[
                "240000", "240001", "246000", "250000", "1260", "12", "123", "12345", "1234567",
                "236060", "ab0000", "2400", " 1200",
            ])
            .into(),
        2 => format!("{:02}{:02}", r.n(24), r.n(60)),
        _ => format!("12{:02}{:02}", r.n(8), r.n(60)),
    }
}

fn log_case(r: &mut Rng) -> Case {
    let call = r.pick(&[
        "K1ABC",
        "K1ABC",
        "k1abc",
        "W1AW",
        "<PJ4/K1ABC>",
        "PJ4/K1ABC",
        "",
    ]);
    let band = r.pick(&["20M", "20m", "40M", ""]);
    let mut rec: IndexMap<String, String> = IndexMap::new();
    let mut put = |k: &str, v: String| {
        rec.insert(k.into(), v);
    };
    if r.n(10) != 0 {
        put("CALL", call.into());
    }
    if r.n(10) != 0 {
        put("BAND", band.into());
    }
    if r.n(10) != 0 {
        put("QSO_DATE", adif_date(r));
    }
    if r.n(10) != 0 {
        put("TIME_ON", adif_time(r));
    }
    if r.one(2) {
        put("QSO_DATE_OFF", adif_date(r));
    }
    if r.one(2) {
        put("TIME_OFF", adif_time(r));
    }
    if r.one(4) {
        put("GRIDSQUARE", r.pick(&["", " ", "EM48", "DM79"]).into());
    }
    if r.one(2) {
        put(
            "MY_GRIDSQUARE",
            r.pick(&[
                "", "DM79", "DM79wa", "dm79WA", "EM48", "DM7", "DM79wa12", "ﬀ79",
            ])
            .into(),
        );
    }
    if r.one(5) {
        put("MY_STATE", r.pick(&["", "CO"]).into());
    }
    if r.one(5) {
        put("MY_CNTY", r.pick(&["", "CO,Example"]).into());
    }
    let rec_get = |k: &str| rec.get(k).cloned().unwrap_or_default();
    // times near the record's own, so the windows are hit
    let on = logged::adif_utc(&rec_get("QSO_DATE"), &rec_get("TIME_ON"));
    let base = if on.is_finite() {
        on
    } else {
        1_770_000_000_000.0
    };
    let near = |r: &mut Rng| {
        base + r.pick(&[
            -700_000.0,
            -600_001.0,
            -600_000.0,
            -181_000.0,
            -180_000.0,
            -90_000.0,
            -60_000.0,
            -59_999.0,
            -30_000.0,
            0.0,
            30_000.0,
            31_000.0,
            100_000.0f64,
        ]) + r.pick(&[0.0, 1.0, -1.0])
    };
    let here = Position {
        grid: r.pick(&["DM79", "DM79wa", "EM48"]).into(),
        state: r.pick(&[None, Some(""), Some("CO")]).map(str::to_string),
        county: r
            .pick(&[None, Some(""), Some("Example")])
            .map(str::to_string),
    };
    let kind = r.pick(&["mobile", "mobile", "fixed"]);
    let sent: Option<&str> = r.pick(&[None, Some(""), Some("EM48")]);
    let rows: Vec<TxPower> = (0..r.n(7))
        .map(|_| TxPower {
            fwd: r.pick(&[5.0, 10.0, 20.5, 50.0, 1.0, 99.9]),
            msg: match r.n(4) {
                0 => format!("{} N0CALL -10", call),
                1 => format!("<{}> N0CALL RR73", call.to_lowercase()),
                2 => "CQ N0CALL DM79".into(),
                _ => message(r),
            },
            start: near(r),
        })
        .collect();
    let mut inst = Instance::new("w", "127.0.0.1", 1, 0.0);
    inst.watch_since = if r.one(5) { None } else { Some(near(r)) };
    let callers: Vec<Caller> = (0..r.n(4))
        .map(|_| Caller {
            call: if r.one(2) {
                text::bare(call)
            } else {
                r.pick(CALLS).into()
            },
            band: r.pick(&["20M", "40M"]).into(),
            at: near(r),
            utc: "000000".into(),
            snr: -5,
            message: format!("N0CALL {} {}", call, last_word(r)),
        })
        .collect();
    for c in &callers {
        inst.addressed
            .insert(format!("{}|{}", c.call, c.band), c.clone());
    }
    let to = |r: &mut Rng| {
        format!(
            "{} N0CALL {}",
            if r.n(3) != 0 { call } else { "W1AW" },
            r.pick(&["RR73", "rr73", "RRR", "73", "R-10", "-10", "xRR73", "DM79"])
        )
    };
    for _ in 0..r.n(3) {
        inst.sent.push(Sent {
            utc: "000000".into(),
            message: to(r),
            df: 1500,
            at: 0.0,
        });
    }
    let st = (r.n(4) != 0).then(|| Status {
        tx_message: if r.one(4) {
            format!(" {} ", to(r))
        } else {
            to(r)
        },
        ..Status::default()
    });
    inst.status = st.clone();

    let mut a = rec.clone();
    if kind == "mobile" {
        logged::stamp_mobile(&mut a, &here);
    }
    let mut b = rec.clone();
    let asked = logged::grid_stamp_at(&b).map(|at| {
        if let Some(g) = sent.filter(|g| !g.is_empty()) {
            b.insert("GRIDSQUARE".into(), g.into());
        }
        json!([rec_get("CALL"), num(at), 11_700_000])
    });
    let window = logged::tx_window(&rec);
    let (query, power) = match &window {
        Some((from, to, band)) => {
            let inside: Vec<TxPower> = rows
                .iter()
                .filter(|x| x.start >= *from && x.start <= *to)
                .cloned()
                .collect();
            (
                json!([num(*from), num(*to), band]),
                logged::tx_power(&inside, &rec_get("CALL"), *from),
            )
        }
        None => (Value::Null, None),
    };
    let entries = |m: &IndexMap<String, String>| json!(m.iter().collect::<Vec<_>>());
    let want = json!({
        "a": entries(&a), "b": entries(&b), "asked": asked, "query": query, "power": opt(power),
        "unheard": logged::unheard(&inst, &rec), "wants73": logged::wants73(&inst, &rec_get("CALL"), &rec_get("BAND")),
    });
    let rows_json: Vec<Value> = rows
        .iter()
        .map(|x| json!({ "fwd": x.fwd, "msg": x.msg, "start": x.start }))
        .collect();
    let case = json!({
        "k": "log", "kind": kind, "here": { "grid": here.grid, "state": here.state, "county": here.county }, "sent": sent, "rec": rec, "rows": rows_json,
        "inst": {
            "watchSince": inst.watch_since, "status": st,
            "addressed": callers.iter().map(|c| json!({ "call": c.call, "band": c.band, "at": c.at, "utc": c.utc, "snr": c.snr, "message": c.message })).collect::<Vec<_>>(),
            "sent": inst.sent.iter().map(|s| json!({ "utc": s.utc, "message": s.message, "df": s.df, "at": iso(s.at) })).collect::<Vec<_>>(),
        },
    });
    (case, want)
}

fn unlogged_case(r: &mut Rng, dir: &std::path::Path) -> Case {
    let list: Vec<Unlogged> = (0..1 + r.n(3))
        .map(|_| {
            let mut rec: IndexMap<String, String> = IndexMap::new();
            for k in [
                "CALL", "BAND", "QSO_DATE", "TIME_ON", "COMMENT", "NAME", "NOTES",
            ] {
                if r.n(3) != 0 {
                    rec.insert(
                        k.into(),
                        match k {
                            "CALL" => r.pick(CALLS).into(),
                            _ => word(r),
                        },
                    );
                }
            }
            Unlogged {
                rec,
                instance: r.pick(&["WSJT-X", "w", "é<EOH>x", ""]).into(),
                hold: r
                    .pick(&[None, Some(""), Some("unheard"), Some("await73")])
                    .map(str::to_string),
            }
        })
        .collect();
    let text: String = list.iter().map(unlogged::to_adif).collect();
    let j: Vec<Value> = list
        .iter()
        .map(|u| json!({ "rec": u.rec, "instance": u.instance, "hold": u.hold }))
        .collect();
    (
        json!({ "k": "unlogged", "db": dir.join("x.db"), "list": j }),
        json!({ "text": text }),
    )
}

fn psk_case(r: &mut Rng) -> Case {
    let rx = Receiver {
        call: ME.into(),
        grid: r.pick(&["DM79", "DM79wa", ""]).into(),
        software: "W1GIV 1.0".into(),
        antenna: match r.n(5) {
            0 => None,
            1 => Some(String::new()),
            2 => Some("é".repeat(200)),
            _ => Some("wire at 10 m".into()),
        },
    };
    let domain = r.next() as u32;
    let mut at = 1_770_000_000_000.0 + r.n(1_000_000) as f64;
    let mut u = Uploader::new(domain);
    let mut rx_on = true;
    let mut fail = false;
    let mut ops = Vec::new();
    let mut want = Vec::new();
    // now and then enough to fill a datagram, or to outgrow it with nobody to send for
    let many = r.one(15);
    let calls = if many { 160 + r.n(100) } else { 4 + r.n(30) };
    for _ in 0..calls {
        at += r.pick(&[
            0.0,
            1_000.0,
            20_000.0,
            299_999.0,
            300_000.0,
            1_800_000.0,
            3_600_000.0f64,
        ]) * if many { 0.001 } else { 1.0 };
        at = at.floor();
        if r.n(if many { 60 } else { 6 }) == 0 {
            fail = r.one(2);
            rx_on = r.n(4) != 0;
            let b = u.flush(rx_on.then_some(&rx), at);
            let (n, sent) = match b {
                Some(b) => {
                    let n = b.spots.len();
                    let bytes = hex(b.bytes.as_deref().unwrap_or_default());
                    if fail {
                        u.failed(b, "no route".into());
                        (0, bytes)
                    } else {
                        u.sent_ok(&b);
                        (n, bytes)
                    }
                }
                None => (0, String::new()),
            };
            ops.push(json!({ "op": "flush", "at": at, "fail": fail, "rx": rx_on }));
            want.push(json!({ "n": n, "sent": sent, "len": u.queue.len(), "q": u.queue.iter().map(|s| s.call.clone()).collect::<Vec<_>>().join(" "),
                "st": { "queued": u.queue.len(), "sent": u.sent, "lastSentAt": u.last_sent_at.map(iso), "lastError": u.last_error } }));
            continue;
        }
        let s = Spot {
            call: if many {
                format!("K{}AB{}", r.n(10), char::from(b'A' + r.n(26) as u8))
            } else {
                match r.n(6) {
                    0 => word(r),
                    1 => " k1abc ".into(),
                    _ => r.pick(CALLS).into(),
                }
            },
            grid: r
                .pick(&[None, Some(""), Some("EM48"), Some("DM79wa")])
                .map(str::to_string),
            hz: r.pick(&[
                0.0,
                -1.0,
                14_075_500.0,
                14_075_500.5,
                7_074_123.0,
                5_000_000_000.0,
            ]),
            snr: r.pick(&[-24.0, 0.0, 10.5, -10.5, 127.0, 200.0, -200.0]),
            mode: r.pick(&["FT8", "FT4", "é"]).into(),
            at: at - r.n(20_000) as f64,
            band: r.pick(&["20M", "40M"]).into(),
        };
        let (q, full) = u.add(&s, at);
        let mut sent = String::new();
        if full && let Some(b) = u.flush(rx_on.then_some(&rx), at) {
            sent = hex(b.bytes.as_deref().unwrap_or_default());
            if fail {
                u.failed(b, "no route".into());
            } else {
                u.sent_ok(&b);
            }
        }
        ops.push(json!({ "op": "add", "at": at, "spot": { "call": s.call, "grid": s.grid, "hz": s.hz, "snr": s.snr, "mode": s.mode, "at": s.at, "band": s.band } }));
        want.push(json!({ "q": q, "sent": sent, "n": u.queue.len(), "seq": u.seq }));
    }
    let mut rx_json = json!({ "call": rx.call, "grid": rx.grid, "software": rx.software });
    if let Some(a) = &rx.antenna {
        rx_json["antenna"] = json!(a);
    }
    (
        json!({ "k": "psk", "domain": domain, "rx": rx_json, "ops": ops }),
        Value::Array(want),
    )
}

fn spots_case(r: &mut Rng) -> Case {
    let now = a_now(r).floor();
    let mut st = a_status(r);
    if r.n(4) != 0 {
        st.mode = r.pick(&["FT8", "FT4"]).into();
        st.special_op = None;
        st.sub_mode = String::new();
    }
    st.tx_df = r.n(3000) as u32;
    let p = st.period_s() * 1000.0;
    let mut inst = Instance::new("w", "127.0.0.1", 1, now);
    let time = |r: &mut Rng| {
        let back = r.pick(&[0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 4.0, 5.0, 25.0]);
        let ms = ((now / p).floor() - back) * p;
        (slot::hhmmss(ms % 86_400_000.0), ms)
    };
    // decodes crowd somewhere, so gaps of every width come up
    let width = r.pick(&[200, 700, 1500, 2600, 3000]);
    let from = r.n(800);
    for _ in 0..r.n(60) {
        let (utc, ms) = time(r);
        inst.decodes.push(DecodeOut {
            d: Decode {
                is_new: r.n(12) != 0,
                off_air: r.one(20),
                low_confidence: r.one(20),
                df: (from + r.n(width)) as f64 + if r.one(30) { 0.5 } else { 0.0 },
                ..Decode::default()
            },
            utc,
            at: ms + 500.0,
            band: Some(if r.one(15) { "40M" } else { "20M" }.into()),
            ..DecodeOut::default()
        });
    }
    for _ in 0..r.n(2) {
        let (utc, ms) = time(r);
        inst.sent.push(Sent {
            utc,
            message: "K1ABC N0CALL -10".into(),
            df: 1500,
            at: ms,
        });
    }
    inst.band_since = r.one(4).then(|| now - r.n(400_000) as f64);
    st.dial_hz = if r.one(10) { 5_357_000.0 } else { 14_074_000.0 };
    inst.status = (r.n(12) != 0).then(|| st.clone());
    let (time_ms, df) = (r.n(86_400_000) as u32, f64::from(r.n(3000) as u32));
    let want = json!({
        "quiet": spot::quiet_spots(&inst, now).iter().map(|q| json!({ "df": num(q.df), "text": q.text })).collect::<Vec<_>>(),
        "cq": opt(spot::cq_spot(&inst, now, None)),
        "ans": opt(spot::answer_spot(&inst, time_ms, df, now)),
    });
    let decodes: Vec<Value> = inst.decodes.iter().map(|d| json!({ "isNew": d.d.is_new, "offAir": d.d.off_air, "lowConfidence": d.d.low_confidence, "df": d.d.df, "utc": d.utc, "at": iso(d.at), "band": d.band })).collect();
    let mut i = json!({ "status": inst.status, "decodes": decodes,
        "sent": inst.sent.iter().map(|s| json!({ "utc": s.utc, "message": s.message, "df": s.df, "at": iso(s.at) })).collect::<Vec<_>>() });
    if let Some(s) = inst.band_since {
        i["bandSince"] = json!(iso(s));
    }
    (
        json!({ "k": "spots", "now": now, "inst": i, "d": { "timeMs": time_ms, "df": df } }),
        want,
    )
}

/// The power boost, event by event, with its timers.
fn boost_case(r: &mut Rng) -> Case {
    let start = 1_770_000_000_000.0 + (r.n(100_000) as f64) * 15_000.0;
    let state = match r.n(6) {
        0 => json!({ "wsjtx.boost": "0" }),
        1 => {
            json!({ "wsjtx.boosted": r.pick(&["", "null", "x", r#"{"rid":1,"from":20,"to":40,"level":0.2,"raised":0.4,"inst":"w","dx":"K1ABC","band":"20M","at":0}"#]) })
        }
        2 => json!({ "wsjtx.swr": "1.5,2" }),
        _ => json!({}),
    };
    let mut b =
        Boost::restored(state.get("wsjtx.boosted").and_then(Value::as_str)).unwrap_or_default(); // "x": the TypeScript goes on without a word
    let on = w1giv_core::wsjtx::boost::boost_on(state.get("wsjtx.boost").and_then(Value::as_str));
    let warn = status::swr_limits(state.get("wsjtx.swr").and_then(Value::as_str)).warn;
    let mut stored = state
        .get("wsjtx.boosted")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut inst = Instance::new("w", "127.0.0.1", 1, start);
    let rig: Option<i64> = r.pick(&[Some(1), Some(1), Some(1), None]);
    let (mut at, mut ops, mut want) = (start, Vec::new(), Vec::new());
    let mut timer: Option<f64> = None;
    let mut st = Status {
        dial_hz: 14_074_000.0,
        mode: "FT8".into(),
        de_call: ME.into(),
        ..Status::default()
    };
    let mut radio = RadioNow {
        online: true,
        band: "20M".into(),
        hz: 14_074_000.0,
        ptt: false,
        watts: Some(20.0),
        level: Some(0.2),
    };
    let mut max: Option<f64>;
    let mut held: Option<String> = None;
    let (mut busy, mut set_fail) = (false, false);
    let mut seen = start;
    let mut now = start;
    for _ in 0..30 {
        at += r.pick(&[
            0.0,
            200.0,
            1_000.0,
            2_600.0,
            3_100.0,
            12_600.0,
            15_000.0,
            30_000.0,
            200_000.0f64,
        ]);
        if r.one(5) {
            at = (at / 15_000.0).floor() * 15_000.0
                + 15_000.0
                + r.pick(&[0.0, 100.0, 2_499.0, 2_501.0]);
        }
        at = at.max(now);
        let mut sets: Vec<f64> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        // one raise, as the hub does it
        macro_rules! raise {
            ($replying:expr) => {
                if let Some(s) = b.sent.get("w").cloned()
                    && b.may_raise(&inst, on, $replying, held.is_some(), warn, now)
                    && let Some(rid) = rig
                    && !busy
                {
                    let due = b.raise_due(&inst, $replying, held.is_some(), now);
                    if let Some(a) = b.raise("w", &s, rid, &radio, due, now) {
                        stored = b.stored();
                        if set_fail {
                            if let Some(x) = &mut b.active {
                                x.end = Some(true);
                            }
                        } else {
                            sets.push(a.to);
                            notes.push(Boost::raised_note(&a));
                        }
                    }
                }
            };
        }
        // the timer of the step before fires with what was there then
        if let Some(t) = timer.filter(|&t| t <= at) {
            timer = None;
            now = t;
            raise!(false);
        }
        now = at;
        // what changes before this op
        held = r
            .one(12)
            .then(|| "the scanner is using the radio".to_string());
        busy = r.one(12);
        set_fail = r.one(12);
        radio = RadioNow {
            online: r.n(12) != 0,
            band: if r.one(15) { "40M" } else { "20M" }.into(),
            hz: if r.one(20) { 5_357_000.0 } else { 14_074_000.0 },
            ptt: r.one(10),
            watts: if r.one(12) {
                None
            } else {
                Some(r.pick(&[
                    0.5, 1.0, 5.0, 20.0, 20.4, 30.0, 39.0, 40.0, 41.0, 45.0, 50.0,
                ]))
            },
            level: match r.n(10) {
                0 => None,
                1 => Some(0.0),
                2..=4 => b
                    .active
                    .as_ref()
                    .map(|a| a.raised + r.pick(&[0.0, 0.01, 0.019, 0.021, -0.3])),
                _ => Some(r.pick(&[0.05, 0.2, 0.3, 0.45])),
            },
        };
        max = r.pick(&[Some(100.0), Some(100.0), Some(50.0), None]);
        if r.n(8) != 0 {
            seen = now;
        }
        inst.last_seen = seen;
        inst.meter = r.one(6).then(|| Meter {
            band: r.pick(&["20M", "20m", "40M"]).into(),
            peak_swr: r.pick(&[None, Some(1.2), Some(2.0), Some(3.0)]),
            at: now,
            ..Meter::default()
        });
        inst.wait = r.one(8).then(|| Wait {
            dx: "K1ABC".into(),
            since: now,
            until: now + r.pick(&[-1.0, 0.0, 30_000.0]),
            last: String::new(),
            replied: false,
        });
        let addressed = r.one(5).then(|| Caller {
            call: "K1ABC".into(),
            band: "20M".into(),
            at: now - r.pick(&[0.0, 5_000.0, 40_000.0]),
            utc: "000000".into(),
            snr: 0,
            message: format!(
                "N0CALL K1ABC {}",
                r.pick(&["RR73", "R-10", "-10", "73", "DM79"])
            ),
        });
        if let Some(c) = &addressed {
            inst.addressed.insert("K1ABC|20M".into(), c.clone());
        }
        let op = r.pick(&[
            "status", "status", "status", "status", "tick", "tick", "tick", "raise", "halt", "set",
        ]);
        let mut o = json!({
            "op": op, "at": at, "held": held, "busy": busy, "setFail": set_fail, "seen": seen,
            "radio": { "online": radio.online, "band": radio.band, "hz": radio.hz, "ptt": radio.ptt, "watts": radio.watts, "level": radio.level, "max": max },
            "meter": inst.meter.as_ref().map(|m| json!({ "band": m.band, "peakSwr": m.peak_swr })),
            "wait": inst.wait.as_ref().map(|w| json!({ "dx": w.dx, "until": w.until })),
            "addressed": addressed.as_ref().map(|c| json!({ "call": c.call, "band": c.band, "at": c.at, "message": c.message })),
        });
        // over(), then the radio read that puts the power back
        macro_rules! tick {
            () => {
                if let Some(rid) = b.active.as_ref().map(|a| a.rid) {
                    let at_inst = b.active.as_ref().filter(|a| a.inst == "w").map(|_| &inst);
                    if b.over(at_inst, on, now) && !busy {
                        let _ = rid;
                        let watts = b.restore(&radio, |_, level, _| {
                            max.map(|m| jsutil::round(level * m * 10.0) / 10.0)
                        });
                        if b.active.is_none() {
                            stored = String::new();
                        }
                        if let Some(w) = watts
                            && !set_fail
                        {
                            sets.push(w);
                            notes.push(Boost::restored_note(w));
                            b.done();
                            stored = String::new();
                        }
                    }
                }
            };
        }
        match op {
            "status" => {
                if r.one(3) {
                    st.tx_enabled = !st.tx_enabled;
                }
                if r.one(2) {
                    st.transmitting = !st.transmitting;
                    st.tx_enabled |= st.transmitting;
                }
                st.dx_call = r.pick(&["K1ABC", "K1ABC", "K1ABC", "W1AW", ""]).into();
                if r.one(2) {
                    st.tx_message = format!(
                        "{} N0CALL {}",
                        r.pick(&["K1ABC", "K1ABC", "<K1ABC>", "W1AW", "CQ"]),
                        r.pick(&["-10", "R-10", "+02", "RR73", "73", "DM79"])
                    );
                }
                if r.one(20) {
                    st.dial_hz = r.pick(&[14_074_000.0, 7_074_000.0, 3_573_000.0, 50_313_000.0]);
                }
                o["st"] = serde_json::to_value(&st).unwrap();
                let prev = inst.status.replace(st.clone());
                match b.on_status("w", prev.as_ref(), &st, now) {
                    BoostStep::Report { in_ms } => timer = in_ms.map(|ms| now + ms),
                    BoostStep::Raise => raise!(false),
                    BoostStep::Nothing => {}
                }
                if !st.transmitting || prev.is_some_and(|p| p.transmitting) {
                } else if b.sent.get("w").is_none() {
                    timer = None;
                }
            }
            "tick" => tick!(),
            "raise" => raise!(true),
            "halt" => {
                timer = None;
                b.halted();
                tick!();
            }
            _ => {
                b.operator_set();
                stored = String::new();
            }
        }
        ops.push(o);
        let parsed = |s: &str| {
            if s.is_empty() || s == "null" || s == "x" {
                json!(s)
            } else {
                serde_json::from_str(s).unwrap_or(json!(s))
            }
        };
        want.push(
            json!({ "active": b.active, "sets": sets, "notes": notes, "stored": parsed(&stored) }),
        );
    }
    (
        json!({ "k": "boost", "now": start, "state": state, "rig": rig, "ops": ops }),
        Value::Array(want),
    )
}

/// Held reasons: a hold by the server, a feature's, a job's.
#[test]
fn held_reasons() {
    assert_eq!(
        held_reason(Some(("vna", 10.0)), Some("sstv"), None, 9.0).as_deref(),
        Some("vna")
    );
    assert_eq!(
        held_reason(Some(("vna", 10.0)), Some("sstv"), None, 10.0).as_deref(),
        Some("sstv")
    );
    assert_eq!(
        held_reason(None, None, Some("the scanner"), 0.0).as_deref(),
        Some("the scanner is using the radio")
    );
    assert_eq!(
        held_reason(None, None, Some("the Doppler tracker"), 0.0),
        None
    );
    assert_eq!(held_reason(None, None, None, 0.0), None);
}

/// A boost's stored text comes out as the TypeScript's, parsed.
fn fix_stored(mut v: Value) -> Value {
    for step in v.as_array_mut().into_iter().flatten() {
        if let Some(s) = step["stored"].as_str()
            && let Ok(j) = serde_json::from_str::<Value>(s)
            && !j.is_null()
        {
            step["stored"] = j;
        }
    }
    v
}

#[test]
fn rules_match_the_typescript() {
    if ts::skip() {
        return;
    }
    let n = ts::count(1200);
    let seed: u64 = std::env::var("W1GIV_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let dir = tempfile::tempdir().unwrap();
    let kinds: &[(&str, usize)] = &[
        ("parse", 4),
        ("enc", 1),
        ("text", 6),
        ("slot", 2),
        ("cfg", 1),
        ("r60", 3),
        ("priv", 1),
        ("misc", 2),
        ("log", 2),
        ("unlogged", 0),
        ("psk", 0),
        ("spots", 1),
        ("boost", 0),
    ];
    let mut total = Vec::new();
    for &(kind, times) in kinds {
        // the sessions are each worth many cases
        let count = if times == 0 {
            (n / 5).max(50)
        } else {
            n * times
        };
        let r = &mut Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ kind
                .bytes()
                .fold(7u64, |h, c| h.wrapping_mul(131) + u64::from(c)));
        let mut done = 0;
        let mut steps = 0;
        while done < count {
            let batch = (count - done).min(20_000);
            let cases: Vec<Case> = (0..batch)
                .map(|_| match kind {
                    "parse" => parse_case(r),
                    "enc" => enc_case(r),
                    "text" => text_case(r),
                    "slot" => slot_case(r),
                    "cfg" => cfg_case(r),
                    "r60" => r60_case(r),
                    "priv" => priv_case(r),
                    "misc" => misc_case(r),
                    "log" => log_case(r),
                    "unlogged" => unlogged_case(r, dir.path()),
                    "psk" => psk_case(r),
                    "spots" => spots_case(r),
                    _ => boost_case(r),
                })
                .collect();
            let asked: Vec<Value> = cases.iter().map(|c| c.0.clone()).collect();
            ts::run(&root(), &support(), &asked, |i, answer| {
                let answer = if kind == "boost" {
                    fix_stored(answer)
                } else {
                    answer
                };
                let mine = if kind == "boost" {
                    fix_stored(cases[i].1.clone())
                } else {
                    cases[i].1.clone()
                };
                let answer = if kind == "cfg" {
                    match answer["ok"].as_str() {
                        Some(s) => json!({ "ok": serde_json::from_str::<Value>(s).unwrap() }),
                        None => answer,
                    }
                } else {
                    answer
                };
                steps += mine.as_array().map_or(1, Vec::len);
                assert!(
                    same(&mine, &answer),
                    "{kind} case {}: {}\nrust: {mine}\nts:   {answer}",
                    done + i,
                    cases[i].0
                );
            });
            done += batch;
        }
        total.push((kind, count, steps));
    }
    for (kind, cases, steps) in total {
        eprintln!("{kind:9} {cases:8} cases {steps:9} answers, no difference");
    }
}
