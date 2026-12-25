//! One-port calibration (open, short, load) and combining repeated reads (`src/features/vna/device.ts`), and which
//! stored calibration a sweep uses (`termsFor` of `index.ts`).

use super::js;
use super::rf::by_value;
use super::v8math as m;
use crate::jsutil;

/// Frequencies and the raw or corrected reflection at each.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scan {
    pub f: Vec<f64>,
    pub re: Vec<f64>,
    pub im: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CalTerms {
    pub f: Vec<f64>,
    pub e00re: Vec<f64>,
    pub e00im: Vec<f64>,
    pub e11re: Vec<f64>,
    pub e11im: Vec<f64>,
    pub dere: Vec<f64>,
    pub deim: Vec<f64>,
}

type C = (f64, f64);
fn add(a: C, b: C) -> C {
    (a.0 + b.0, a.1 + b.1)
}
fn sub(a: C, b: C) -> C {
    (a.0 - b.0, a.1 - b.1)
}
fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}
fn div(a: C, b: C) -> C {
    let d = b.0 * b.0 + b.1 * b.1;
    let d = if d == 0.0 || d.is_nan() { 1e-30 } else { d };
    ((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d)
}

/// Error terms from raw readings of ideal standards (open +1, short -1, load 0). The three must be of one length.
pub fn solve_cal(open: &Scan, short: &Scan, load: &Scan) -> CalTerms {
    let mut t = CalTerms {
        f: load.f.clone(),
        ..CalTerms::default()
    };
    for i in 0..load.f.len() {
        let go = (open.re[i], open.im[i]);
        let gs = (short.re[i], short.im[i]);
        let e00 = (load.re[i], load.im[i]);
        let e11 = div(sub(add(go, gs), (2.0 * e00.0, 2.0 * e00.1)), sub(go, gs));
        let de = sub(add(e00, mul(go, e11)), go);
        t.e00re.push(e00.0);
        t.e00im.push(e00.1);
        t.e11re.push(e11.0);
        t.e11im.push(e11.1);
        t.dere.push(de.0);
        t.deim.push(de.1);
    }
    t
}

/// Raw reading to calibrated reflection: (Gm - e00) / (Gm e11 - de).
pub fn correct(s: &Scan, t: &CalTerms) -> Scan {
    let mut out = Scan {
        f: s.f.clone(),
        re: vec![],
        im: vec![],
    };
    for i in 0..s.f.len() {
        let gm = (s.re[i], s.im[i]);
        let g = div(
            sub(gm, (t.e00re[i], t.e00im[i])),
            sub(mul(gm, (t.e11re[i], t.e11im[i])), (t.dere[i], t.deim[i])),
        );
        out.re.push(g.0);
        out.im.push(g.1);
    }
    out
}

/// Terms for other frequencies, by linear interpolation of each term. `t` has at least one point.
pub fn interp_terms(t: &CalTerms, f: &[f64]) -> CalTerms {
    let at = |ys: &[f64]| -> Vec<f64> {
        f.iter()
            .map(|&x| {
                if x <= t.f[0] {
                    return ys[0];
                }
                if x >= t.f[t.f.len() - 1] {
                    return ys[ys.len() - 1];
                }
                let (mut lo, mut hi) = (0usize, t.f.len() - 1);
                while hi > lo + 1 {
                    let mid = (lo + hi) >> 1;
                    if t.f[mid] <= x {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let u = (x - t.f[lo]) / (t.f[hi] - t.f[lo]);
                ys[lo] + u * (ys[hi] - ys[lo])
            })
            .collect()
    };
    CalTerms {
        f: f.to_vec(),
        e00re: at(&t.e00re),
        e00im: at(&t.e00im),
        e11re: at(&t.e11re),
        e11im: at(&t.e11im),
        dere: at(&t.dere),
        deim: at(&t.deim),
    }
}

/// A stored calibration grid: its span, how many points, and when it was taken.
#[derive(Debug, Clone)]
pub struct Grid {
    pub start: f64,
    pub stop: f64,
    pub points: f64,
}

/// Whether stored terms of the same grid fit these frequencies.
pub fn exact_fit(t: &CalTerms, f: &[f64]) -> bool {
    t.f.len() == f.len() && t.f.iter().zip(f).all(|(a, b)| (a - b).abs() <= 2.0)
}

/// The finest calibrated grid that spans the sweep: its index in `grids` (ordered by start, then stop).
pub fn covering(grids: &[Grid], start: f64, stop: f64, f: &[f64]) -> Option<usize> {
    let lo = js::min(start, f.first().copied().unwrap_or(start));
    let hi = js::max(stop, f.last().copied().unwrap_or(stop));
    let mut cover: Vec<usize> = (0..grids.len())
        .filter(|&i| grids[i].start <= lo + 1.0 && grids[i].stop >= hi - 1.0)
        .collect();
    let fine = |i: usize| (grids[i].stop - grids[i].start) / grids[i].points;
    cover.sort_by(|&a, &b| by_value(fine(a), fine(b)));
    cover.first().copied()
}

fn median(xs: &[f64]) -> f64 {
    let mut s = xs.to_vec();
    s.sort_by(|a, b| by_value(*a, *b));
    let n = s.len();
    if n % 2 == 1 {
        s[n >> 1]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

/// Three or more reads are combined by median, two are averaged.
pub fn combine(reads: &[Scan]) -> Scan {
    if reads.len() == 1 {
        return reads[0].clone();
    }
    let mut out = Scan {
        f: reads[0].f.clone(),
        re: vec![],
        im: vec![],
    };
    let one = |xs: Vec<f64>| {
        if xs.len() >= 3 {
            median(&xs)
        } else {
            xs.iter().fold(0.0, |a, b| a + b) / xs.len() as f64
        }
    };
    for i in 0..reads[0].f.len() {
        out.re.push(one(reads.iter().map(|r| r.re[i]).collect()));
        out.im.push(one(reads.iter().map(|r| r.im[i]).collect()));
    }
    out
}

/// The classic mistake: a standard was not swapped between two steps. Readings in the order open, short, load.
pub fn check_standards(raw: [&Scan; 3]) -> Vec<String> {
    const NAMES: [&str; 3] = ["OPEN", "SHORT", "LOAD"];
    let mut dist = vec![];
    for a in 0..3 {
        for b in a + 1..3 {
            let (x, y) = (raw[a], raw[b]);
            let d: Vec<f64> =
                x.re.iter()
                    .enumerate()
                    .map(|(i, r)| m::hypot(r - y.re[i], x.im[i] - y.im[i]))
                    .collect();
            dist.push((NAMES[a], NAMES[b], median(&d)));
        }
    }
    let biggest = dist.iter().fold(f64::NEG_INFINITY, |a, d| js::max(a, d.2));
    dist.iter()
        .filter(|(_, _, d)| *d < 0.05 || *d < 0.1 * biggest)
        .map(|(a, b, _)| {
            format!("the {a} and {b} readings are almost identical: was the standard changed?")
        })
        .collect()
}

/// `+(hz / 1e6).toFixed(3)`-`...` MHz, n points.
pub fn describe_sweep(start: f64, stop: f64, points: f64) -> String {
    let mhz = |v: f64| jsutil::number_to_string(jsutil::number(&jsutil::to_fixed(v / 1e6, 3)));
    format!(
        "{}-{} MHz, {} points",
        mhz(start),
        mhz(stop),
        jsutil::number_to_string(points)
    )
}
