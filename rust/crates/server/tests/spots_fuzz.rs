//! The line reader, the DX line and POTA parsers, the text rules and the buffer of `w1giv_core::spots` against the
//! TypeScript's, on made-up input: odd numbers, half lines, control and high bytes. `W1GIV_FUZZ_N` sets how many of
//! each kind (default 4000). Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use w1giv_core::spots::{self as core, Buffer, LineReader, Source, Spot};

#[path = "support/harness.rs"]
mod harness;
use harness::{root, support};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn n(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, a: &[&'a str]) -> &'a str {
        a[self.n(a.len())]
    }
}

const WORDS: &[&str] = &[
    "FT8",
    "ft4",
    "CW",
    "SSB",
    "usb",
    "RTTY",
    "PSK31",
    "psk",
    "PSK311",
    "JT65",
    "JS8",
    "Q65",
    "MSK144",
    "SSTV",
    "FM",
    "am",
    "WSPR",
    "BEACON",
    "NCDXF",
    "QRT",
    "qrt",
    "NOT",
    "NO",
    "BEFORE",
    "UNTIL",
    "TILL",
    "SOON",
    "IN",
    "AT",
    "BY",
    "SHORTLY",
    "?",
    "RR73",
    "DM79",
    "DM79wa",
    "fn42AA",
    "AA00ZZ",
    "EM12<ES>DM79",
    "DM791",
    "XDM79",
    "ragchew",
    "599",
    "-12 dB",
    "22 WPM",
    "73",
    "I",
    "_",
    ":",
    "/",
    "-",
    "é",
    "ß",
    "ÿ",
    "µ",
    "\u{a0}",
    "\u{85}",
    "\t",
    "  ",
    "de",
    "DE",
    "To",
    "to ",
    "ſ",
];
const CALLS: &[&str] = &[
    "N0CALL",
    "K1ABC",
    "k1abc",
    "VP2E/K1ABC",
    "W1AW/B",
    "W1AW/P",
    "KL7ABC",
    "KH6ABC/MM",
    "3B8ZZ",
    "DL1ABC/QRP",
    "G4ABC",
    "R1ABC",
    "UA9ABC",
    "A61ZZ",
    "F/N0CALL/P",
    "7",
    "K",
    "",
    "/",
    "K1ABC-#",
    "K1ABC-2",
    "VE3ABC/VE7",
    "OH0ABC",
    "SV9ABC",
    "1A0ZZ",
    "ZZ9ZZZ",
    "IS0ABC",
    "EA8ABC",
    "4X1ABC",
    "W1AW/4",
    // 20 characters, and 21
    "VP2E/K1ABCDEFGHIJ/QP",
    "VP2E/K1ABCDEFGHIJ/QRP",
];
const FREQS: &[&str] = &[
    "14074",
    "14074.0",
    "14076.99",
    "14077.1",
    "7047.5",
    "7040",
    "50100",
    "50270",
    "50323",
    "50301",
    "52525",
    "29600",
    "28300",
    "1840.5",
    "3600",
    "5357",
    "10150",
    "144174.3",
    "432100",
    "902100",
    "1296100",
    "0",
    "13000",
    "99999999999",
    "14074.",
    ".5",
    "1e4",
    "-7074",
    "007074",
    "136.5",
    "475",
    "70200",
    "222100",
    "24915",
    "18100",
    "21074",
];

fn text(r: &mut Rng, max: usize) -> String {
    let mut s = String::new();
    for _ in 0..r.n(max + 1) {
        match r.n(12) {
            0 => s.push(char::from(r.n(256) as u8)),
            1 => s.push_str(r.pick(CALLS)),
            _ => s.push_str(r.pick(WORDS)),
        }
        if r.n(3) != 0 {
            s.push(' ');
        }
    }
    s
}

/// Mostly a line a node would send, with the text, the frequency and the call varied.
fn good_line(r: &mut Rng) -> String {
    let by = r.pick(&["K1ABC", "K0ABC-#", "DL1ABC", "w1abc", "VE3ABC/VE7"]);
    let khz = r.pick(FREQS);
    let call = r.pick(CALLS);
    let comment = text(r, 6);
    let at = r.pick(&[
        "0000", "0005", "0040", "0041", "2359", "1200", "9999", "2400", "2360", "0060",
    ]);
    let grid = r.pick(&["", "", " DM79", " fn42"]);
    // now and then about as long as a line may be (1000)
    let pad = if r.n(15) == 0 {
        let c = r.pick(&[" ", "x", "1", "\u{a0}", "1200Z ", "é", "\u{1f4fb}"]);
        c.repeat((930 + r.n(90)) / c.encode_utf16().count())
    } else {
        String::new()
    };
    format!("DX de {by}:     {khz}  {call}  {comment}{pad}  {at}Z{grid}")
}

fn dx_line(r: &mut Rng) -> String {
    if r.n(2) == 0 {
        return good_line(r);
    }
    let gap = |r: &mut Rng| {
        r.pick(&[" ", "  ", "     ", "\t", "\u{a0}", ""])
            .to_string()
    };
    let mut s = r
        .pick(&["DX de ", "dx DE ", "DX de ", "DX  de ", "DXde "])
        .to_string();
    s += r.pick(CALLS);
    s += r.pick(&["", ":", "-#:", "::", "-7:"]);
    s += &gap(r);
    s += r.pick(FREQS);
    s += &gap(r);
    s += r.pick(CALLS);
    s += &gap(r);
    s += &text(r, 6);
    s += &gap(r);
    s += r.pick(&[
        "0000", "0005", "0040", "0041", "2359", "1200", "9999", "123", "12345",
    ]);
    s += r.pick(&["Z", "z", "", "ZZ"]);
    s += r.pick(&[
        "", "", " DM79", " fn42", " XX99", " DM79wa", "  ", " \u{a0}",
    ]);
    // a half line, or one with a stray byte
    if r.n(8) == 0 {
        let cut = r.n(s.chars().count() + 1);
        s = s.chars().take(cut).collect();
    }
    if r.n(10) == 0 {
        let at = r.n(s.chars().count() + 1);
        let c = char::from(r.n(256) as u8);
        let mut v: Vec<char> = s.chars().collect();
        v.insert(at, c);
        s = v.into_iter().collect();
    }
    s
}

fn pota_value(r: &mut Rng, key: &str) -> Option<Value> {
    if r.n(12) == 0 {
        return match r.n(8) {
            0 => None,
            1 => Some(Value::Null),
            2 => Some(json!(true)),
            3 => Some(json!(0)),
            4 => Some(json!(7.5)),
            5 => Some(json!("")),
            6 => Some(json!(["x"])),
            _ => Some(json!({ "a": 1 })),
        };
    }
    Some(match key {
        "activator" | "spotter" => json!(r.pick(CALLS)),
        // now and then about as long as a string may be (500)
        "comments" | "name" | "locationDesc" | "reference" if r.n(15) == 0 => {
            json!("US-CO ".repeat(82) + &"x".repeat(r.n(20)))
        }
        "frequency" => match r.n(4) {
            0 => json!(r.pick(FREQS).parse::<f64>().unwrap_or(14062.0)),
            1 => json!([r.pick(FREQS)]),
            _ => json!(r.pick(FREQS)),
        },
        "spotTime" => json!(r.pick(&[
            "2026-03-01T00:00:01",
            "2026-03-01T00:00:02Z",
            "2026-02-28T23:30:00",
            "2026-03-01T00:05:00.5",
            "2026-02-28T24:00:00",
            "2026-13-01T00:00:00",
            "2026-03-01T25:00:00",
            "2026-03-01",
            "yesterday",
            "2026-03-01T00:00",
            "2026-03-01T00:60:00",
            "2026-03-01T00:00:00+02:00",
            "2026-03-01T00:00:00ZZ",
        ])),
        "mode" => json!(r.pick(&["CW", "ssb", "", "FT8", "ft4", "éß"])),
        "count" => json!(r.n(9)),
        "locationDesc" => json!(r.pick(&["US-CO", "US-CO,US-WY", "CA-ON", "", "US-ZZ", "DE-BY"])),
        _ => json!(text(r, 4)),
    })
}

fn pota_json(r: &mut Rng) -> String {
    if r.n(40) == 0 {
        return r
            .pick(&[
                "{}", "null", "7", "\"x\"", "[null]", "[1]", "[\"a\"]", "[[]]",
            ])
            .to_string();
    }
    let list: Vec<Value> = (0..r.n(5))
        .map(|_| {
            let mut m = serde_json::Map::new();
            for k in [
                "activator",
                "frequency",
                "mode",
                "reference",
                "spotTime",
                "spotter",
                "comments",
                "name",
                "locationDesc",
                "count",
            ] {
                if let Some(v) = pota_value(r, k) {
                    m.insert(k.into(), v);
                }
            }
            Value::Object(m)
        })
        .collect();
    Value::Array(list).to_string()
}

fn chunks(r: &mut Rng) -> Vec<Vec<u8>> {
    let mut all = vec![];
    for _ in 0..r.n(8) {
        match r.n(10) {
            9 => {
                all.extend(b"login:");
                let c = r.pick(&[" ", "x", "\r"]).as_bytes()[0];
                all.extend(std::iter::repeat_n(c, 180 + r.n(40)));
            }
            0 => all.extend(dx_line(r).chars().map(|c| c as u32 as u8)),
            1 => all.extend([0xff, r.n(256) as u8, r.n(256) as u8]),
            2 => all.extend([0xffu8; 1]),
            3 => all.extend(
                r.pick(&[
                    "login: ",
                    "Please enter your call:",
                    "CALL",
                    "call : ",
                    "recall",
                    "login:\u{1}",
                    "Login :  \r\n",
                ])
                .as_bytes(),
            ),
            4 => all.extend((0..r.n(20)).map(|_| r.n(256) as u8)),
            5 => all.extend(std::iter::repeat_n(
                b'x',
                if r.n(20) == 0 {
                    4000 + r.n(200)
                } else {
                    r.n(30)
                },
            )),
            6 => all.extend(*b"call\xa0:\x85 "),
            _ => all.extend(text(r, 4).chars().map(|c| c as u32 as u8)),
        }
        all.extend(r.pick(&["", "\r\n", "\n", "\r", "\r\r\n"]).as_bytes());
    }
    let mut out = vec![];
    while !all.is_empty() {
        let most = 1 + r.n(300);
        let n = 1 + r.n(all.len().min(most).max(1));
        out.push(all.drain(..n.min(all.len())).collect());
    }
    out
}

fn obj(s: &Spot) -> Value {
    s.obj().value()
}

fn list(l: &[Spot]) -> Value {
    Value::Array(l.iter().map(obj).collect())
}

fn rust_answer(c: &Value, buffer: &mut Buffer, now: i64) -> Value {
    let of: &core::EntityOf = &core::entity_by_prefix;
    let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
    match c["k"].as_str().unwrap() {
        "dx" => {
            let src = if s("src") == "rbn" {
                Source::Rbn
            } else {
                Source::Cluster
            };
            let sp = core::parse_dx_line(&s("line"), src, now, of);
            let out = sp.as_ref().map(obj);
            if let Some(sp) = sp {
                buffer.add(sp);
            }
            buffer.prune(now);
            json!({ "sp": out, "list": list(&buffer.list()) })
        }
        "pota" => {
            let l = core::parse_pota(&serde_json::from_str(&s("json")).unwrap(), of);
            let out = list(&l);
            buffer.replace(Source::Pota, l);
            json!({ "list": out, "buffer": list(&buffer.list()) })
        }
        "text" => {
            let (t, khz) = (s("text"), c["khz"].as_f64().unwrap());
            let (base, at) = core::split_call(&t);
            json!({
                "mode": core::guess_mode(khz, &t), "qrt": core::is_qrt(&t), "beacon": core::is_beacon(&t, &t, "CW"),
                "grid": core::comment_grid(&t), "split": { "base": base, "where": at },
                "region": core::call_region(&t).map(|r| json!({ "entity": r.entity, "lat": w1giv_core::jsutil::Num(r.lat), "lon": w1giv_core::jsutil::Num(r.lon) })),
                "somebody": core::is_somebodys(&t),
                "line": core::self_spot_line(khz * 1000.0, &t, "ft8", &t),
            })
        }
        _ => {
            let mut reader = LineReader::default();
            Value::Array(
                c["chunks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| {
                        use base64::Engine;
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(b.as_str().unwrap())
                            .unwrap();
                        let out = reader.feed(&bytes);
                        json!({ "prompt": out.prompt, "lines": out.lines })
                    })
                    .collect(),
            )
        }
    }
}

/// Numbers as one kind: 7 and 7.0 are the same to JavaScript.
fn plain(v: Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.into_iter().map(plain).collect()),
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (k, plain(v))).collect()),
        v => v,
    }
}

fn cases(path: &Path, n: usize) {
    use base64::Engine;
    let mut r = Rng(0x2545_f491_4f6c_dd1d);
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    for i in 0..n * 4 {
        let c = match i % 4 {
            0 => json!({ "k": "dx", "src": r.pick(&["cluster", "rbn"]), "line": dx_line(&mut r) }),
            1 => json!({ "k": "pota", "json": pota_json(&mut r) }),
            2 => {
                let t = if r.n(3) == 0 {
                    r.pick(CALLS).to_string()
                } else {
                    let by = r.pick(&[
                        "",
                        "",
                        "",
                        "To ALL de ",
                        "K1ABC de ",
                        "to  de ",
                        "x\u{a0}DE ",
                    ]);
                    format!("{by}{}", text(&mut r, 7))
                };
                let khz: f64 = r.pick(FREQS).parse().unwrap_or(14074.0);
                json!({ "k": "text", "text": t, "khz": khz })
            }
            _ => {
                let c: Vec<String> = chunks(&mut r)
                    .iter()
                    .map(|c| base64::engine::general_purpose::STANDARD.encode(c))
                    .collect();
                json!({ "k": "chunks", "chunks": c })
            }
        };
        writeln!(f, "{c}").unwrap();
    }
}

#[test]
fn the_parsers_read_made_up_input_as_the_typescript_does() {
    if std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1") {
        return;
    }
    let n = std::env::var("W1GIV_FUZZ_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4000);
    let dir = tempfile::tempdir().unwrap();
    let (input, output) = (dir.path().join("cases"), dir.path().join("answers"));
    cases(&input, n);
    let ran = std::process::Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("spots-fuzz.ts"))
        .args([&input, &output])
        .env("TZ", "America/Denver")
        .status()
        .unwrap();
    assert!(ran.success());
    let read = |p: &Path| BufReader::new(std::fs::File::open(p).unwrap()).lines();
    let now = w1giv_core::adif::iso_ms("2026-03-01T00:10:00Z").unwrap();
    let mut buffer = Buffer::new(7);
    let mut answers = read(&output);
    let (mut count, mut differ, mut parsed) = (0, vec![], [0usize; 4]);
    for case in read(&input) {
        let c: Value = serde_json::from_str(&case.unwrap()).unwrap();
        let theirs: Value =
            serde_json::from_str(&answers.next().expect("an answer").unwrap()).unwrap();
        let ours = rust_answer(&c, &mut buffer, now);
        parsed[0] += usize::from(!ours["sp"].is_null());
        parsed[1] += usize::from(ours["list"].is_array() && c["k"] == "pota");
        parsed[2] += usize::from(ours.get("error").is_some());
        parsed[3] += ours.as_array().map_or(0, |a| {
            a.iter()
                .map(|x| x["lines"].as_array().map_or(0, Vec::len))
                .sum()
        });
        count += 1;
        let (ours, theirs) = (plain(ours), plain(theirs));
        if ours != theirs {
            if differ.len() < 5 {
                differ.push(format!("case {c}\n rust {ours}\n ts   {theirs}"));
            } else {
                differ.push(String::new());
            }
        }
    }
    println!(
        "{count} cases: {} DX lines read, {} POTA lists read, {} POTA polls refused, {} telnet lines; {} differ",
        parsed[0],
        parsed[1],
        parsed[2],
        parsed[3],
        differ.len()
    );
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
