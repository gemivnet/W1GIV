//! The pure sums of the Digital page's advice, TypeScript against Rust, over many invented cases. Needs `tsx`;
//! `W1GIV_SKIP_CONTRACT=1` skips it on purpose. `W1GIV_FUZZ_N` sets the size (default 4000), `W1GIV_FUZZ_SEED` the seed.

use indexmap::IndexMap;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use w1giv_core::digital::chance::{self, Facts};
use w1giv_core::digital::hears::{Answered, At, Evidence, Hears, Pt, Source};
use w1giv_core::digital::messages::{Read, What, read};
use w1giv_core::digital::rank::{
    Candidate, Kind, Odds, TierIn, Weak, Why, award_weight, likelihood, pick_best, reason, score,
    tier_of,
};
use w1giv_core::digital::strip::{Exchange, Got, Sent, both_reports, decode_at};
use w1giv_core::digital::tries::{Tx, group_tries, is_tail};
use w1giv_core::geo::grid_to_lat_lon;
use w1giv_core::jsutil::{Num, to_json};
use w1giv_server::digital::lotw::parse_users;

#[path = "support/harness.rs"]
mod harness;
use harness::*;

struct Rand(u64);
impl Rand {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % n
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len() as u64) as usize]
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

const WORDS: &[&str] = &[
    "CQ",
    "cq",
    "QRZ",
    "DE",
    "DX",
    "POTA",
    "NA",
    "TEST",
    "K1ABC",
    "N0CALL",
    "n0call",
    "W9XYZ",
    "<PJ4/K1ABC>",
    "<...>",
    "K1ABC;",
    "VE3/W1AW",
    "A1",
    "123",
    "3DA0RS",
    "DM79",
    "FN42",
    "RR73",
    "RRR",
    "73",
    "-12",
    "+05",
    "R-09",
    "R+00",
    "-123",
    "R",
    "+5",
    "599",
    "5NN",
    "ß1a",
    "é1X",
    "K1ABC\u{a0}",
    "\u{feff}",
    "\u{85}X1",
    "",
    ";",
    "W1AW/4",
    "HELLO",
    "25",
    "GE0RGE",
];

fn message(r: &mut Rand) -> String {
    let n = r.below(6);
    let sep = [" ", " ", " ", "  ", "\t", "\u{a0}", "\u{2003}"];
    let mut s = if r.chance(10) {
        " ".to_string()
    } else {
        String::new()
    };
    for i in 0..n {
        if i > 0 {
            s.push_str(r.pick(&sep));
        }
        s.push_str(r.pick(WORDS));
    }
    if r.chance(10) {
        s.push(' ');
    }
    s
}

fn what_name(w: What) -> &'static str {
    match w {
        What::Cq => "cq",
        What::Call => "call",
        What::Grid => "grid",
        What::Report => "report",
        What::Rreport => "rreport",
        What::Roger => "roger",
        What::SeventyThree => "73",
        What::Other => "other",
    }
}

fn read_json(m: &Read) -> Value {
    json!({ "from": m.from, "to": m.to, "what": what_name(m.what), "report": m.report })
}

const CALLS: &[&str] = &["K1ABC", "K2DEF", "W9XYZ", "VE3AAA", "N0CALL", "JA1ZZZ"];
const GRIDS: &[&str] = &[
    "DM79", "DM78", "DN70", "EM29", "FN42", "PM95", "dm79ab", "", "AA00", "ZZ99", "DM7",
];

fn snr(r: &mut Rand) -> Value {
    if r.chance(20) {
        Value::Null
    } else {
        json!(r.below(45) as i64 - 26)
    }
}

fn facts(r: &mut Rand) -> Value {
    let tally = |r: &mut Rand, n: u64| {
        let a = r.below(n);
        json!({ "n": a, "answered": if a == 0 { 0 } else { r.below(a + 1) } })
    };
    let mut f = json!({
        "snr": snr(r), "heard": r.chance(40), "heardSnr": snr(r), "recent": tally(r, 11),
        "missed": r.below(6), "others": r.below(8),
    });
    if r.chance(80) {
        f["band"] = tally(r, 900);
    }
    f
}

fn why(r: &mut Rand) -> Value {
    let kinds = [
        "entity",
        "entity-band",
        "entity-confirm",
        "state",
        "state-confirm",
        "grid",
        "grid-confirm",
        "grid-band-confirm",
        "zone",
        "call",
    ];
    let mut w = json!({ "kind": r.pick(&kinds), "text": r.pick(&["new thing", "ßomething", "", "Another, one", "éa"]), "big": r.chance(40) });
    if r.chance(20) {
        w["weak"] = json!(r.pick(&["none", "idle"]));
    }
    w
}

fn candidate(r: &mut Rand, i: u64) -> Value {
    let hears = if r.chance(30) {
        Value::Null
    } else {
        let strength = [0.95, 0.75, 0.45, 0.6, 0.28, 0.1, 0.12, 0.55][r.below(8) as usize];
        json!({ "kind": r.pick(&["them", "neighbor", "area", "weak"]), "snr": snr(r), "agoMin": r.below(60), "text": r.pick(&["heard you", "near them heard you", ""]), "strength": strength })
    };
    let whys: Vec<Value> = (0..r.below(4)).map(|_| why(r)).collect();
    let mut c = json!({ "call": CALLS[(i % 6) as usize], "seq": r.below(50), "hears": hears, "why": whys, "missed": r.below(7), "callsUs": r.chance(12) });
    if r.chance(60) {
        c["chance"] = json!((r.below(21) * 5) as f64 / 100.0);
    }
    c
}

fn cases(n: usize) -> Vec<Value> {
    let seed = std::env::var("W1GIV_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(17);
    let mut r = Rand(seed);
    let now: i64 = 1_781_546_400_000;
    let mut out = vec![];
    for _ in 0..n * 4 {
        out.push(json!({ "f": "read", "message": message(&mut r), "me": r.pick(&["", "N0CALL", "K1ABC"]) }));
    }
    for _ in 0..n / 5 {
        let csv: String = (0..r.below(12))
            .map(|_| {
                let call = r.pick(&[
                    "K1ABC",
                    "n0call",
                    "W1AW/4",
                    "AB",
                    "ABCDEF",
                    "1234567890123456",
                    "K1ABC ",
                    "é1AB",
                    "ſ1AB",
                    "K\u{212a}1A",
                ]);
                let date = r.pick(&[
                    "2026-01-02",
                    "2024-13-99",
                    "26-01-02",
                    "2026-1-2",
                    "２０２６-01-02",
                ]);
                let lead = r.pick(&["", " ", "\"", " \"", "\u{feff}", "\u{85}", "\u{a0}"]);
                let mid = r.pick(&[",", ",\"", ", ", ",\u{feff}\"", ";", ",,"]);
                format!(
                    "{lead}{call}{}{mid}{date}{}",
                    r.pick(&["", "\""]),
                    r.pick(&["", "\",x", "\r"])
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        out.push(json!({ "f": "users", "csv": csv }));
    }
    for _ in 0..n {
        let utc = r.pick(&[
            "000000", "235959", "1234", "12345", "123456", "250000", "126100", "", "ab0000",
            "180015", "175959", "180100",
        ]);
        out.push(json!({ "f": "decodeAt", "utc": utc, "now": now + r.below(200_000_000) as i64 - 100_000_000 }));
    }
    for i in 0..n / 40 {
        let len = if i % 10 == 0 { 1000 } else { r.below(120) };
        let rows: Vec<Value> = (0..len)
            .map(|_| json!({ "f": facts(&mut r), "ans": r.chance(35) }))
            .collect();
        out.push(json!({ "f": "fit", "rows": rows }));
    }
    for _ in 0..n {
        let cs: Vec<Value> = (0..1 + r.below(7)).map(|i| candidate(&mut r, i)).collect();
        out.push(json!({ "f": "rank", "cs": cs, "onBand": r.chance(25) }));
    }
    for _ in 0..n / 2 {
        let report = |r: &mut Rand| json!({ "at": now - r.below(3_600_000) as i64, "snr": snr(r) });
        let map = |r: &mut Rand| -> Vec<Value> {
            let mut m: IndexMap<&str, Value> = IndexMap::new();
            for _ in 0..r.below(4) {
                m.insert(r.pick(CALLS), report(r));
            }
            m.into_iter().map(|(k, v)| json!([k, v])).collect()
        };
        let them = map(&mut r);
        let near = map(&mut r);
        let answered: Vec<Value> = map(&mut r)
            .into_iter()
            .map(|mut v| {
                v[1]["called"] = json!(r.chance(50));
                v
            })
            .collect();
        let mut rx: IndexMap<String, Value> = IndexMap::new();
        for i in 0..r.below(12) {
            let call = format!("W{i}RX{}", r.below(3));
            let v = json!({ "call": call, "grid": r.pick(GRIDS), "at": now - r.below(1_800_000) as i64, "snr": snr(&mut r) });
            rx.insert(call, v);
        }
        // the TypeScript keeps the first place of a receiver seen again, and only those with a grid
        let rx: Vec<Value> = rx.into_values().collect();
        let asks: Vec<Value> = (0..5)
            .map(|_| {
                json!({ "call": r.pick(CALLS), "grid": if r.chance(20) { Value::Null } else { json!(r.pick(GRIDS)) }, "copied": snr(&mut r) })
            })
            .collect();
        out.push(json!({ "f": "hears", "them": them, "near": near, "answered": answered, "rx": rx, "asks": asks, "now": now }));
    }
    for _ in 0..n / 2 {
        let mut at = now;
        let txs: Vec<Value> = (0..r.below(14))
            .map(|_| {
                at += [15_000, 30_000, 300_000, 300_001, 600_000][r.below(5) as usize];
                let to = r.pick(&["K1ABC", "K2DEF", "CQ", "<W9XYZ>"]);
                let from = r.pick(&["N0CALL", "N0CALL", "n0call", "K9ZZ"]);
                let last = r.pick(&["DM79", "-12", "R-09", "RR73", "73", ""]);
                json!({ "start": at, "end": at + 12_640, "band": r.pick(&["20M", "20M", "40M"]), "mode": r.pick(&["FT8", "FT4"]), "msg": format!("{to} {from} {last}"), "fwd": 20, "swr": 1.2 })
            })
            .collect();
        out.push(json!({ "f": "tries", "txs": txs, "me": r.pick(&["N0CALL", "n0call"]) }));
        let last = if r.chance(15) {
            Value::Null
        } else {
            json!({ "message": message(&mut r), "at": now - r.below(60_000) as i64 })
        };
        out.push(json!({ "f": "tail", "last": last, "first": now, "p": r.pick(&["7500", "15000"]).parse::<i64>().unwrap(), "me": "N0CALL" }));
        let side = |r: &mut Rand, a: &str, b: &str| -> Vec<Value> {
            (0..r.below(5))
                .map(|i| {
                    let last = r.pick(&["DM79", "-12", "+03", "R-09", "RR73", "73"]);
                    json!({ "message": format!("{a} {b} {last}"), "at": now + i as i64 * 30_000 + r.below(20_000) as i64 })
                })
                .collect()
        };
        let mine = side(&mut r, "K1ABC", "N0CALL");
        let theirs = side(&mut r, "N0CALL", "K1ABC");
        out.push(json!({ "f": "both", "me": "N0CALL", "mine": mine, "theirs": theirs }));
    }
    out
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn why_of(v: &Value) -> Why {
    let kind = match text(&v["kind"]) {
        "entity" => Kind::Entity,
        "entity-band" => Kind::EntityBand,
        "entity-confirm" => Kind::EntityConfirm,
        "state" => Kind::State,
        "state-confirm" => Kind::StateConfirm,
        "grid" => Kind::Grid,
        "grid-confirm" => Kind::GridConfirm,
        "grid-band-confirm" => Kind::GridBandConfirm,
        "zone" => Kind::Zone,
        _ => Kind::Call,
    };
    Why {
        kind,
        text: text(&v["text"]).into(),
        short: None,
        big: v["big"].as_bool().unwrap(),
        weak: v["weak"]
            .as_str()
            .map(|w| if w == "none" { Weak::None } else { Weak::Idle }),
    }
}

fn candidate_of(v: &Value) -> Candidate {
    let h = &v["hears"];
    Candidate {
        call: text(&v["call"]).into(),
        seq: v["seq"].as_i64().unwrap(),
        hears: (!h.is_null()).then(|| Hears {
            kind: match text(&h["kind"]) {
                "them" => Source::Them,
                "neighbor" => Source::Neighbor,
                "area" => Source::Area,
                _ => Source::Weak,
            },
            snr: h["snr"].as_f64(),
            ago_min: h["agoMin"].as_i64(),
            text: text(&h["text"]).into(),
            strength: h["strength"].as_f64().unwrap(),
        }),
        why: v["why"].as_array().unwrap().iter().map(why_of).collect(),
        missed: v["missed"].as_i64().unwrap(),
        calls_us: v["callsUs"].as_bool().unwrap(),
        chance: v["chance"].as_f64(),
    }
}

fn answer(c: &Value) -> Value {
    let list = |k: &str| c[k].as_array().unwrap().clone();
    let at = |v: &Value| v["at"].as_i64().unwrap();
    match text(&c["f"]) {
        "read" => read_json(&read(text(&c["message"]), text(&c["me"]))),
        "users" => json!(parse_users(text(&c["csv"]))),
        "decodeAt" => json!(decode_at(text(&c["utc"]), c["now"].as_i64().unwrap())),
        "fit" => {
            let rows: Vec<(Facts, bool)> = list("rows")
                .iter()
                .map(|r| {
                    (
                        Facts::from_json(&r["f"]).unwrap(),
                        r["ans"].as_bool().unwrap(),
                    )
                })
                .collect();
            json!(chance::fit(&rows).map(Num))
        }
        "rank" => {
            let cs: Vec<Candidate> = list("cs").iter().map(candidate_of).collect();
            let one = &cs[0];
            json!({
                "pick": pick_best(&cs),
                "score": cs.iter().map(|c| Num(score(Odds::from(c)))).collect::<Vec<_>>(),
                "likely": cs.iter().map(|c| Num(likelihood(Odds::from(c)))).collect::<Vec<_>>(),
                "weight": cs.iter().map(|c| Num(award_weight(&c.why))).collect::<Vec<_>>(),
                "reason": cs.iter().map(reason).collect::<Vec<_>>(),
                "tier": tier_of(TierIn { why: &one.why, chance: one.chance, missed: one.missed, calls_us: one.calls_us, worked_on_band: c["onBand"].as_bool().unwrap() }),
            })
        }
        "hears" => {
            let at_of = |v: &Value| At {
                at: at(v),
                snr: v["snr"].as_f64(),
            };
            let mut ev = Evidence::default();
            for e in list("them") {
                ev.them.insert(text(&e[0]).into(), at_of(&e[1]));
            }
            for e in list("near") {
                ev.near.insert(text(&e[0]).into(), at_of(&e[1]));
            }
            for e in list("answered") {
                ev.answered.insert(
                    text(&e[0]).into(),
                    Answered {
                        at: at(&e[1]),
                        snr: e[1]["snr"].as_f64(),
                        called: e[1]["called"].as_bool().unwrap(),
                    },
                );
            }
            for x in list("rx") {
                if let Some(pos) = grid_to_lat_lon(text(&x["grid"])) {
                    ev.rx.insert(
                        text(&x["call"]).into(),
                        Pt {
                            pos,
                            at: at(&x),
                            snr: x["snr"].as_f64(),
                        },
                    );
                }
            }
            let now = c["now"].as_i64().unwrap();
            Value::Array(
                list("asks")
                    .iter()
                    .map(|a| {
                        json!(ev.hears_for(
                            text(&a["call"]),
                            a["grid"].as_str(),
                            a["copied"].as_f64(),
                            now
                        ))
                    })
                    .collect(),
            )
        }
        "tries" => {
            let txs: Vec<Tx> = list("txs")
                .iter()
                .map(|t| Tx {
                    start: t["start"].as_i64().unwrap(),
                    end: t["end"].as_i64().unwrap(),
                    band: text(&t["band"]).into(),
                    mode: text(&t["mode"]).into(),
                    msg: text(&t["msg"]).into(),
                    fwd: t["fwd"].as_f64(),
                    swr: t["swr"].as_f64(),
                    what: What::Other,
                })
                .collect();
            Value::Array(
                group_tries(txs, text(&c["me"]), false)
                    .iter()
                    .map(|g| json!({ "call": g.call, "band": g.band, "mode": g.mode, "txs": g.txs.iter().map(|t| json!([t.start, what_name(t.what)])).collect::<Vec<_>>() }))
                    .collect(),
            )
        }
        "tail" => {
            let last = (!c["last"].is_null())
                .then(|| (read(text(&c["last"]["message"]), ""), at(&c["last"])));
            json!(is_tail(
                last.as_ref().map(|(r, t)| (r, *t)),
                c["first"].as_i64().unwrap(),
                c["p"].as_i64().unwrap(),
                text(&c["me"])
            ))
        }
        "both" => {
            let me = text(&c["me"]);
            let x = Exchange {
                call: "K1ABC".into(),
                band: "20M".into(),
                mine: list("mine")
                    .iter()
                    .map(|m| Sent {
                        r: read(text(&m["message"]), me),
                        at: at(m),
                        msg: String::new(),
                        band: String::new(),
                        freq: 0.0,
                        mode: String::new(),
                    })
                    .collect(),
                theirs: list("theirs")
                    .iter()
                    .map(|m| Got {
                        r: read(text(&m["message"]), me),
                        at: at(m),
                        msg: String::new(),
                    })
                    .collect(),
                start: 0,
            };
            json!(both_reports(&x).map(|(sent, rcvd)| json!({ "sent": sent, "rcvd": rcvd })))
        }
        other => panic!("{other}"),
    }
}

#[test]
fn the_pure_sums_match_typescript() {
    if std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1") {
        return;
    }
    let n = std::env::var("W1GIV_FUZZ_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4000);
    let cases = cases(n);
    let mut child = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("digital-fuzz.ts"))
        .current_dir(root())
        .env("TZ", "America/Denver")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start tsx");
    let mut stdin = child.stdin.take().unwrap();
    let input: Vec<String> = cases.iter().map(|c| to_json(c).unwrap()).collect();
    let sent = input.clone();
    let writer = std::thread::spawn(move || {
        for line in sent {
            writeln!(stdin, "{line}").unwrap();
        }
    });
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut failures = vec![];
    let mut bad = 0;
    let mut by: IndexMap<String, usize> = IndexMap::new();
    for (i, line) in input.iter().enumerate() {
        let theirs = lines.next().expect("an answer").unwrap();
        // what the line said, as the TypeScript read it
        let c: Value = serde_json::from_str(line).unwrap();
        let ours = to_json(&answer(&c)).unwrap();
        *by.entry(text(&c["f"]).to_string()).or_default() += 1;
        if ours != theirs {
            bad += 1;
            if failures.len() < 8 {
                failures.push(format!("case {i}: {line}\n  ts   {theirs}\n  rust {ours}"));
            }
        }
    }
    writer.join().unwrap();
    assert!(child.wait().unwrap().success());
    println!("{} cases: {by:?}", input.len());
    assert!(bad == 0, "{bad} differ\n{}", failures.join("\n"));
}
