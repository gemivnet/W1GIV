//! The chance that a station answers a call: the small logistic model of `digital/chance.ts`. The sums are done in the
//! same order, with V8's exp and log, so the weights come out bit for bit.

use super::{js_max, js_min};
use crate::jsutil::{self, Num, number_to_string};
use crate::v8math;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tally {
    pub n: f64,
    pub answered: f64,
}

/// What is known when the call is made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Facts {
    pub snr: Option<f64>,
    pub heard: bool,
    pub heard_snr: Option<f64>,
    /// Our last calls to others on this band in two hours.
    pub recent: Tally,
    pub missed: f64,
    pub others: f64,
    /// All our earlier calls to others on this band.
    pub band: Option<Tally>,
}

impl Facts {
    /// The stored text (`JSON.stringify(f)`).
    pub fn to_json(&self) -> Value {
        let t = |t: &Tally| json!({ "n": Num(t.n), "answered": Num(t.answered) });
        let mut v = json!({
            "snr": self.snr.map(Num), "heard": self.heard, "heardSnr": self.heard_snr.map(Num),
            "recent": t(&self.recent), "missed": Num(self.missed), "others": Num(self.others),
        });
        if let (Some(b), Some(m)) = (&self.band, v.as_object_mut()) {
            m.insert("band".into(), t(b));
        }
        v
    }

    /// Stored facts. None for anything `learn` does not write: it is never read as a default.
    pub fn from_json(v: &Value) -> Option<Facts> {
        let num = |v: &Value, k: &str| v.get(k)?.as_f64();
        let maybe = |k: &str| match v.get(k)? {
            Value::Null => Some(None),
            x => x.as_f64().map(Some),
        };
        let tally = |v: &Value| {
            Some(Tally {
                n: num(v, "n")?,
                answered: num(v, "answered")?,
            })
        };
        Some(Facts {
            snr: maybe("snr")?,
            heard: v.get("heard")?.as_bool()?,
            heard_snr: maybe("heardSnr")?,
            recent: tally(v.get("recent")?)?,
            missed: num(v, "missed")?,
            others: num(v, "others")?,
            band: match v.get("band") {
                None | Some(Value::Null) => None,
                Some(b) => Some(tally(b)?),
            },
        })
    }
}

const BASE: f64 = 0.35;
/// Of all calls, the share answered.
const ALL: f64 = 0.38;
const START: [f64; 8] = [-0.75, 0.4, 0.8, 0.2, 0.4, -0.4, -0.25, 0.5];
const HOLD: [f64; 8] = [2.0, 6.0, 6.0, 6.0, 6.0, 6.0, 6.0, 6.0];
const N: usize = 8;

fn lg(p: f64) -> f64 {
    v8math::log(p / (1.0 - p))
}
fn cap(v: f64, lo: f64, hi: f64) -> f64 {
    js_min(hi, js_max(lo, v))
}

/// 1, then one number per fact, near -2..2.
pub fn vec(f: &Facts) -> [f64; N] {
    [
        1.0,
        (cap(f.snr.unwrap_or(-13.0), -24.0, 5.0) + 13.0) / 8.0,
        if f.heard { 1.0 } else { 0.0 },
        match f.heard_snr {
            Some(s) if f.heard => (cap(s, -24.0, 5.0) + 12.0) / 8.0,
            _ => 0.0,
        },
        lg((f.recent.answered + 3.0 * BASE) / (f.recent.n + 3.0)) - lg(BASE),
        js_min(3.0, f.missed),
        js_min(5.0, f.others),
        match &f.band {
            Some(b) => lg((b.answered + 12.0 * ALL) / (b.n + 12.0)) - lg(ALL),
            None => 0.0,
        },
    ]
}

pub fn at(w: &[f64; N], v: &[f64; N]) -> f64 {
    let mut s = 0.0;
    for i in 0..N {
        s += w[i] * v[i];
    }
    1.0 / (1.0 + v8math::exp(-s))
}

/// Ridge logistic regression towards the starting weights, by Newton's method.
#[allow(clippy::needless_range_loop)] // the elimination is written as the TypeScript has it
pub fn fit(rows: &[(Facts, bool)]) -> [f64; N] {
    let mut w = START;
    let vs: Vec<([f64; N], f64)> = rows
        .iter()
        .map(|(f, a)| (vec(f), if *a { 1.0 } else { 0.0 }))
        .collect();
    for _ in 0..12 {
        let mut m = [[0.0f64; N + 1]; N];
        for i in 0..N {
            m[i][i] = HOLD[i];
            m[i][N] = HOLD[i] * (START[i] - w[i]);
        }
        for (v, y) in &vs {
            let p = at(&w, v);
            let q = p * (1.0 - p);
            for i in 0..N {
                m[i][N] += (y - p) * v[i];
                for j in 0..N {
                    m[i][j] += q * v[i] * v[j];
                }
            }
        }
        // positive definite (HOLD is on its diagonal): no pivoting needed
        for i in 0..N {
            let d = m[i][i];
            for j in i..=N {
                m[i][j] /= d;
            }
            for k in 0..N {
                if k != i {
                    let c = m[k][i];
                    for j in i..=N {
                        m[k][j] -= c * m[i][j];
                    }
                }
            }
        }
        let mut step = [0.0; N];
        for i in 0..N {
            step[i] = cap(m[i][N], -1.0, 1.0);
            w[i] += step[i];
        }
        if step.iter().all(|s| s.abs() < 1e-4) {
            break;
        }
    }
    w
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chance {
    pub pct: i64,
    pub why: String,
}

/// The chance of an answer, to the nearest 5%, and what it rests on. `n` is the number of calls the weights learned
/// from.
pub fn chance_of(w: &[f64; N], n: usize, f: &Facts) -> Chance {
    chance_from(at(w, &vec(f)), n, f)
}

/// The same for a chance worked out elsewhere (0 to 1).
pub fn chance_from(p: f64, n: usize, f: &Facts) -> Chance {
    let pct = cap(jsutil::round(p * 20.0) * 5.0, 5.0, 80.0) as i64;
    let s = number_to_string;
    let sign = |x: f64| if x > 0.0 { "+" } else { "" };
    let why: Vec<String> = [
        f.snr.map(|x| {
            format!(
                "You copy them {} ({}{} dB)",
                if x >= -8.0 {
                    "well"
                } else if x >= -16.0 {
                    "fairly"
                } else {
                    "weakly"
                },
                sign(x),
                s(x)
            )
        }),
        Some(if f.heard {
            format!(
                "They heard you in the last hour{}",
                f.heard_snr
                    .map_or(String::new(), |x| format!(" ({}{} dB)", sign(x), s(x)))
            )
        } else {
            "No sign yet that they hear you".into()
        }),
        (f.recent.n != 0.0).then(|| {
            format!(
                "{} of your last {} calls on this band got an answer",
                s(f.recent.answered),
                s(f.recent.n)
            )
        }),
        f.band.filter(|b| b.n >= 10.0).map(|b| {
            format!(
                "{} of all your {} calls on this band did",
                s(b.answered),
                s(b.n)
            )
        }),
        (f.missed != 0.0).then(|| {
            format!(
                "You called them {} today with no answer",
                if f.missed == 1.0 {
                    "once".to_string()
                } else {
                    format!("{} times", s(f.missed))
                }
            )
        }),
        (f.others != 0.0).then(|| {
            format!(
                "{} other{} calling them now",
                s(f.others),
                if f.others == 1.0 { "" } else { "s" }
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    let rough = if n < 20 {
        ", a rough guess so far".to_string()
    } else {
        format!(", going by {n} calls of yours")
    };
    Chance {
        pct,
        why: format!(
            "About {pct}% chance of an answer{rough}. {}.",
            why.join(". ")
        ),
    }
}
