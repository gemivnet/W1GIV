//! The reading half of `POST /api/vna/import` (`importScan` and `readTouchstone` of `index.ts`): a `.s1p` file, a field
//! capture or a saved scan, and the stored form of a sweep.

use super::cal::Scan;
use super::js::{self, J, get, nums};
use super::rf::{self, r6};
use super::v8math as m;
use super::{R, Stop};
use crate::jsutil;
use std::f64::consts::PI;

/// Words in a field-capture label that say where it was measured (checked in this order).
const LOCATION_WORDS: [(&str, &str); 10] = [
    ("flat-top", "feedpoint"),
    ("center insulator", "feedpoint"),
    ("centre insulator", "feedpoint"),
    ("feedpoint", "feedpoint"),
    ("feed point", "feedpoint"),
    ("junction", "junction"),
    ("arrestor", "arrestor"),
    ("arrester", "arrestor"),
    ("ground block", "ground block"),
    ("shack", "shack"),
];
pub fn infer_location(label: &str) -> Option<&'static str> {
    let l = label.to_lowercase();
    LOCATION_WORDS
        .iter()
        .find(|(w, _)| l.contains(w))
        .map(|x| x.1)
}

fn words(line: &str) -> Vec<&str> {
    // split(/\s+/) of a trimmed line: an empty line gives one empty word
    let w: Vec<&str> = line
        .split(|c: char| jsutil::trim(c.encode_utf8(&mut [0; 4])).is_empty())
        .filter(|s| !s.is_empty())
        .collect();
    if w.is_empty() { vec![""] } else { w }
}

/// (Hz, S11) from a Touchstone `.s1p`/`.s2p` (RI, MA or DB, any reference impedance), referred to 50 ohm.
pub fn read_touchstone(text: &str) -> R<Scan> {
    let (mut unit, mut fmt, mut z0) = (1e9, "MA".to_string(), 50.0);
    let mut s = Scan::default();
    for raw in text.split('\n') {
        let line = jsutil::trim(raw.split('!').next().unwrap_or(""));
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let upper = jsutil::trim(rest).to_uppercase();
            let t = words(&upper);
            for (i, w) in t.iter().enumerate() {
                match *w {
                    "HZ" => unit = 1.0,
                    "KHZ" => unit = 1e3,
                    "MHZ" => unit = 1e6,
                    "GHZ" => unit = 1e9,
                    "RI" | "MA" | "DB" => fmt = w.to_string(),
                    "R" => {
                        if let Some(next) = t.get(i + 1).filter(|x| !x.is_empty()) {
                            let n = jsutil::number(next);
                            z0 = if n == 0.0 || n.is_nan() { 50.0 } else { n };
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        let w = words(line);
        let at = |i: usize| w.get(i).map_or(f64::NAN, |x| jsutil::number(x));
        let (f, a, b) = (at(0), at(1), at(2));
        if !(f.is_finite() && a.is_finite() && b.is_finite()) {
            continue;
        }
        let (mut re, mut im) = if fmt == "RI" {
            (a, b)
        } else {
            let mag = if fmt == "DB" { m::pow10(a / 20.0) } else { a };
            let ang = (b * PI) / 180.0;
            // past the range of the ported sine and cosine
            if ang.abs() > 800_000.0 {
                return Err(Stop::Unsupported);
            }
            (mag * m::cos(ang), mag * m::sin(ang))
        };
        if z0 != 50.0 {
            let z = rf::impedance(re, im, z0);
            let g = rf::gamma_from_z(z.re, z.im, 50.0);
            (re, im) = (g.re, g.im);
        }
        s.f.push(f * unit);
        s.re.push(re);
        s.im.push(im);
    }
    Ok(s)
}

/// A sweep to be stored.
#[derive(Debug, Clone, Default)]
pub struct NewSweep {
    pub name: String,
    pub f: Vec<f64>,
    pub re: Option<Vec<f64>>,
    pub im: Option<Vec<f64>>,
    pub rl: Option<Vec<f64>>,
    pub rl_lo: Option<Vec<f64>>,
    pub rl_hi: Option<Vec<f64>>,
}

impl NewSweep {
    pub fn from_scan(name: String, s: Scan) -> NewSweep {
        NewSweep {
            name,
            f: s.f,
            re: Some(s.re),
            im: Some(s.im),
            ..NewSweep::default()
        }
    }

    /// `vna_sweeps.data`.
    pub fn data(&self) -> String {
        let mut v = vec![(
            "f".to_string(),
            nums(self.f.iter().map(|x| jsutil::round(*x))),
        )];
        match (&self.re, &self.im) {
            (Some(re), Some(im)) => {
                v.push(("re".into(), nums(re.iter().map(|x| r6(*x)))));
                v.push(("im".into(), nums(im.iter().map(|x| r6(*x)))));
            }
            _ => {
                if let Some(rl) = &self.rl {
                    v.push(("rl".into(), nums(rl.iter().copied())));
                    if let Some(x) = &self.rl_lo {
                        v.push(("rlLo".into(), nums(x.iter().copied())));
                    }
                    if let Some(x) = &self.rl_hi {
                        v.push(("rlHi".into(), nums(x.iter().copied())));
                    }
                }
            }
        }
        J::Obj(v).text()
    }
}

/// `v.map(Number)` of an array of plain values; None when `v` is not an array.
pub fn number_list(v: Option<&serde_json::Value>) -> R<Option<Vec<f64>>> {
    match v.and_then(serde_json::Value::as_array) {
        Some(a) => Ok(Some(
            a.iter().map(|x| js::number(Some(x))).collect::<R<_>>()?,
        )),
        None => Ok(None),
    }
}

/// An array a field capture must have.
pub fn required_list(w: &serde_json::Value, k: &str) -> R<Vec<f64>> {
    number_list(get(w, k))?.ok_or(Stop::Unsupported)
}
