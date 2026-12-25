//! What the two WSJT-X fuzz tests share: made-up randomness, running the TypeScript half and comparing answers.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn n(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    /// One time in `n`.
    pub fn one(&mut self, n: usize) -> bool {
        self.n(n) == 0
    }
    pub fn pick<T: Copy>(&mut self, x: &[T]) -> T {
        x[self.n(x.len())]
    }
}

/// Equal as the page would see it: numbers by value, a missing key as null.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => a.keys().chain(b.keys()).all(|k| {
            same(
                a.get(k).unwrap_or(&Value::Null),
                b.get(k).unwrap_or(&Value::Null),
            )
        }),
        _ => a == b,
    }
}

/// Feed the cases to `support/wsjtx-fuzz.ts` and hand each answer to `check`.
pub fn run(root: &Path, support: &Path, cases: &[Value], mut check: impl FnMut(usize, Value)) {
    let dir = tempfile::tempdir().unwrap();
    let (input, output) = (dir.path().join("cases"), dir.path().join("answers"));
    let mut f = std::io::BufWriter::new(std::fs::File::create(&input).unwrap());
    for c in cases {
        writeln!(f, "{c}").unwrap();
    }
    drop(f);
    let ran = std::process::Command::new(root.join("node_modules/.bin/tsx"))
        .arg(support.join("wsjtx-fuzz.ts"))
        .args([&input, &output])
        .env("TZ", "America/Denver")
        .status()
        .unwrap();
    assert!(ran.success(), "tsx failed");
    let mut n = 0;
    for line in BufReader::new(std::fs::File::open(&output).unwrap()).lines() {
        check(n, serde_json::from_str(&line.unwrap()).unwrap());
        n += 1;
    }
    assert_eq!(n, cases.len(), "answers");
}

pub fn count(default: usize) -> usize {
    std::env::var("W1GIV_FUZZ_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub fn skip() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

// ---- made-up FT8 traffic --------------------------------------------------------------------------------------------

pub const ME: &str = "N0CALL";
pub const CALLS: &[&str] = &[
    "K1ABC",
    "W1AW",
    "K2DEF",
    "W3XYZ",
    "N4QRS",
    "DL1ABC",
    "PJ4/K1ABC",
    "K1ABC/P",
    "VE3ABC",
    "<PJ4/K1ABC>",
    "<...>",
    "JA1XYZ",
    "N0CALL/R",
];
pub const GRIDS: &[&str] = &["DM79", "EM48", "FN42", "JN58", "AA00", "RR99", "SS00"];
pub const ODD: &[&str] = &[
    "", " ", "CQ", "73", "RR73", "RRR", "R-10", "+05", "-99", "+5", "R+05", "R", "DX", "POTA",
    "SOTA", "EU", "NA", "AS", "TEST", "FD", "RU", "WW", "290", "ABCD", "ABCDE", "TU;", "1A", "599",
    "0013", "CO", "~", "é", "ﬀ", "ß", "<", ">", "<>", "K1", "QRZ", "CQDX",
];
pub const SPACES: &[&str] = &[
    " ", " ", " ", " ", " ", "  ", "\t", "\u{a0}", "\u{2003}", "\u{feff}",
];

pub fn last_word(r: &mut Rng) -> String {
    match r.n(8) {
        0 => r.pick(GRIDS).to_string(),
        1 => format!("{:+03}", r.n(60) as i64 - 30),
        2 => format!("R{:+03}", r.n(60) as i64 - 30),
        3 => "RR73".into(),
        4 => "RRR".into(),
        5 => "73".into(),
        6 => String::new(),
        _ => r.pick(ODD).to_string(),
    }
}

/// A message as WSJT-X shows it, with every so often something no radio sends.
pub fn message(r: &mut Rng) -> String {
    let who = |r: &mut Rng| {
        if r.one(3) {
            ME.to_string()
        } else {
            r.pick(CALLS).to_string()
        }
    };
    let mut w: Vec<String> = match r.n(10) {
        0..=1 => {
            let mut v = vec!["CQ".to_string()];
            if r.one(2) {
                v.push(r.pick(ODD).to_string());
            }
            v.push(r.pick(CALLS).to_string());
            if r.n(4) != 0 {
                v.push(r.pick(GRIDS).to_string());
            }
            v
        }
        2..=6 => {
            let mut v = vec![who(r), who(r)];
            let l = last_word(r);
            if !l.is_empty() {
                v.push(l);
            }
            v
        }
        7 => vec![
            who(r),
            "RR73;".into(),
            who(r),
            r.pick(CALLS).into(),
            last_word(r),
        ],
        8 => vec![
            who(r),
            who(r),
            r.pick(&["R", "579", "599"]).into(),
            last_word(r),
            r.pick(ODD).into(),
        ],
        _ => (0..r.n(6))
            .map(|_| {
                if r.one(2) {
                    r.pick(ODD).to_string()
                } else {
                    who(r)
                }
            })
            .collect(),
    };
    if r.one(10) {
        w = w.iter().map(|x| x.to_lowercase()).collect();
    }
    let mut s = String::new();
    if r.one(20) {
        s.push_str(r.pick(SPACES));
    }
    for (i, x) in w.iter().enumerate() {
        if i > 0 {
            s.push_str(if r.one(12) { r.pick(SPACES) } else { " " });
        }
        s.push_str(x);
    }
    if r.one(8) {
        s.push_str(r.pick(SPACES));
    }
    s
}
