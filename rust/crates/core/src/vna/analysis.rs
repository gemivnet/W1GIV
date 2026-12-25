//! What a scan says, and what changed between two scans of the same antenna from the same place
//! (`src/features/vna/analysis.ts`), plus the page's and the `.s1p` file's form of it (`analyse` and `touchstone` of
//! `index.ts`).

// `!(a > b)` is JavaScript's `!(a > b)`: true for NaN, which `a <= b` is not
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use super::js::{self, J, nums, obj};
use super::profiles::{MHZ, Profile};
use super::rf::{self, BandStats, Cx, Dip, FT_PER_M, Peak, by_value, r6};
use super::v8math as m;
use super::{R, Stop, inherited_key};
use crate::jsutil::{self, to_fixed};
use crate::log::{js_key_order, js_truthy};
use serde_json::Value;
use std::f64::consts::PI;

#[derive(Debug, Clone)]
pub struct SweepData {
    pub name: String,
    pub f: Vec<f64>,
    /// Real and imaginary parts of the reflection; None for a sweep known by return loss only.
    pub g: Option<(Vec<f64>, Vec<f64>)>,
    pub mag: Vec<f64>,
    pub rl_lo: Option<Vec<J>>,
    pub rl_hi: Option<Vec<J>>,
}

#[derive(Debug, Clone, Copy)]
pub struct Spot {
    pub f: f64,
    pub r: f64,
    pub x: f64,
}

#[derive(Debug, Clone)]
pub struct Run {
    pub id: i64,
    pub taken: String,
    pub location: String,
    pub source: String,
    pub note: String,
    /// In the order JavaScript lists the keys of the object the TypeScript keeps them in.
    pub sweeps: Vec<SweepData>,
    pub spots: Vec<Spot>,
    pub z0: f64,
}

impl Run {
    pub fn sweep(&self, name: &str) -> Option<&SweepData> {
        self.sweeps.iter().find(|s| s.name == name)
    }
}

fn finite(v: &Value, limit: f64) -> R<f64> {
    v.as_f64()
        .filter(|n| n.is_finite() && n.abs() <= limit)
        .ok_or(Stop::Unsupported)
}
fn finite_list(v: Option<&Value>, len: usize, limit: f64) -> R<Vec<f64>> {
    let a = v.and_then(Value::as_array).ok_or(Stop::Unsupported)?;
    if a.len() != len {
        return Err(Stop::Unsupported);
    }
    a.iter().map(|x| finite(x, limit)).collect()
}

/// A stored sweep (`vna_sweeps.data`). Only what a scan can hold in the ordinary way: rising frequencies and as many
/// finite values as frequencies; anything else (a null where a reading was not a number) is left to JavaScript.
pub fn sweep_data(name: &str, data: &Value) -> R<SweepData> {
    if inherited_key(name) {
        return Err(Stop::Unsupported);
    }
    let fa = data
        .get("f")
        .and_then(Value::as_array)
        .ok_or(Stop::Unsupported)?;
    let f: Vec<f64> = fa.iter().map(|x| finite(x, 1e12)).collect::<R<_>>()?;
    if f.is_empty() || f.windows(2).any(|w| w[1] <= w[0]) {
        return Err(Stop::Unsupported);
    }
    let truthy = |k: &str| data.get(k).filter(|v| js_truthy(v));
    let (g, mag) = match (truthy("re"), truthy("im")) {
        (Some(re), Some(im)) => {
            let re = finite_list(Some(re), f.len(), 1e6)?;
            let im = finite_list(Some(im), f.len(), 1e6)?;
            let mag = rf::mags(&re, &im);
            (Some((re, im)), mag)
        }
        _ => {
            let rl = finite_list(data.get("rl"), f.len(), 1000.0)?;
            (None, rl.into_iter().map(rf::mag_from_rl).collect())
        }
    };
    let echo = |k: &str| -> R<Option<Vec<J>>> {
        match truthy(k) {
            None => Ok(None),
            Some(Value::Array(a)) if a.iter().all(|x| x.is_number() || x.is_null()) => {
                Ok(Some(a.iter().map(J::from_value).collect()))
            }
            Some(_) => Err(Stop::Unsupported),
        }
    };
    Ok(SweepData {
        name: name.to_string(),
        rl_lo: echo("rlLo")?,
        rl_hi: echo("rlHi")?,
        f,
        g,
        mag,
    })
}

/// The sweeps of one scan, as read in rowid order, in the order the TypeScript's object lists them.
pub fn in_key_order(sweeps: Vec<SweepData>) -> Vec<SweepData> {
    js_key_order(sweeps.into_iter().map(|s| (s.name.clone(), s)).collect())
        .into_iter()
        .map(|x| x.1)
        .collect()
}

/// Exact readings kept with a scan (`vna_scans.spots`).
pub fn spots(v: &Value) -> R<Vec<Spot>> {
    let a = v.as_array().ok_or(Stop::Unsupported)?;
    a.iter()
        .map(|s| {
            let f = finite(s.get("f").ok_or(Stop::Unsupported)?, 1e12)?;
            let z = s
                .get("z")
                .and_then(Value::as_array)
                .ok_or(Stop::Unsupported)?;
            if z.len() < 2 {
                return Err(Stop::Unsupported);
            }
            Ok(Spot {
                f,
                r: finite(&z[0], 1e9)?,
                x: finite(&z[1], 1e9)?,
            })
        })
        .collect()
}

/// The run with its reflection coefficients referred to z0. Stored scans stay against 50 ohm.
pub fn renormalized(run: &Run, z0: f64) -> R<Run> {
    let mut out = run.clone();
    if z0 == run.z0 {
        return Ok(out);
    }
    for s in &mut out.sweeps {
        let Some((re, im)) = &s.g else { continue };
        let g = rf::renormalize(re, im, z0, run.z0);
        s.mag = rf::mags(&g.0, &g.1);
        // a reading of minus the new reference has no reflection coefficient
        if s.mag.iter().any(|v| !v.is_finite()) {
            return Err(Stop::Unsupported);
        }
        s.g = Some(g);
    }
    out.z0 = z0;
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Watch,
    Changed,
}
impl Level {
    pub fn text(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Watch => "watch",
            Level::Changed => "changed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub item: String,
    pub before: String,
    pub now: String,
    pub change: String,
    pub level: Level,
    pub hint: Option<String>,
}

impl Finding {
    fn new(item: String, before: String, now: String, change: String, level: Level) -> Finding {
        Finding {
            item,
            before,
            now,
            change,
            level,
            hint: None,
        }
    }
    pub fn json(&self) -> J {
        let mut v = vec![
            ("item".to_string(), J::from(self.item.as_str())),
            ("before".to_string(), J::from(self.before.as_str())),
            ("now".to_string(), J::from(self.now.as_str())),
            ("change".to_string(), J::from(self.change.as_str())),
            ("level".to_string(), J::from(self.level.text())),
        ];
        if let Some(h) = &self.hint {
            v.push(("hint".to_string(), J::from(h.as_str())));
        }
        J::Obj(v)
    }
}

pub fn fmt_swr(s: f64) -> String {
    if s < 10.0 {
        to_fixed(s, 2)
    } else if s < 100.0 {
        to_fixed(s, 0)
    } else {
        ">99".into()
    }
}
pub fn fmt_mhz(hz: f64) -> String {
    let t = to_fixed(hz / 1e6, 3);
    if !t.contains('.') {
        return t;
    }
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}
fn fmt_dist(d: f64) -> String {
    format!("{} ft / {} m", to_fixed(d * FT_PER_M, 1), to_fixed(d, 1))
}
/// `+` before a number that is not below zero (`-0.00` stays itself).
fn signed(x: f64, digits: usize) -> String {
    format!("{}{}", if x >= 0.0 { "+" } else { "" }, to_fixed(x, digits))
}
pub fn tuner_needed(swr_worst: f64) -> &'static str {
    if swr_worst <= 2.0 {
        "no tuner needed"
    } else if swr_worst <= 3.0 {
        "tuner needed"
    } else if swr_worst <= 10.0 {
        "wide-range tuner needed"
    } else {
        "very hard to match"
    }
}

fn step(s: &SweepData) -> f64 {
    (s.f[s.f.len() - 1] - s.f[0]) / js::max(1.0, s.f.len() as f64 - 1.0)
}
fn covers(s: &SweepData, f: f64) -> bool {
    s.f.len() > 1 && s.f[0] <= f && f <= s.f[s.f.len() - 1]
}
/// The sweep with the smallest step among those that pass.
fn finest(run: &Run, pass: impl Fn(&SweepData) -> bool) -> Option<&SweepData> {
    let mut c: Vec<&SweepData> = run.sweeps.iter().filter(|s| pass(s)).collect();
    c.sort_by(|a, b| by_value(step(a), step(b)));
    c.first().copied()
}
fn spot_at(run: &Run, f: f64) -> Option<&Spot> {
    run.spots.iter().find(|s| (s.f - f).abs() <= 1e-4 * f)
}
pub fn mag_at(run: &Run, f: f64) -> Option<f64> {
    if let Some(sp) = spot_at(run, f) {
        let g = rf::gamma_from_z(sp.r, sp.x, run.z0);
        return Some(m::hypot(g.re, g.im));
    }
    finest(run, |s| covers(s, f)).map(|s| rf::interp(f, &s.f, &s.mag))
}
pub fn z_at(run: &Run, f: f64) -> Option<Cx> {
    if let Some(sp) = spot_at(run, f) {
        return Some(Cx { re: sp.r, im: sp.x });
    }
    let s = finest(run, |s| covers(s, f) && s.g.is_some())?;
    let (re, im) = s.g.as_ref()?;
    // magnitude and phase separately (see the TypeScript). No point lies above f at the last frequency of the sweep:
    // that is the last interval, not the first
    let i = match s.f.iter().position(|x| *x > f) {
        Some(above) => above.saturating_sub(1),
        None => s.f.len() - 2,
    };
    let t = js::max(0.0, js::min(1.0, (f - s.f[i]) / (s.f[i + 1] - s.f[i])));
    let (m0, m1) = (m::hypot(re[i], im[i]), m::hypot(re[i + 1], im[i + 1]));
    let p0 = m::atan2(im[i], re[i]);
    let mut dp = m::atan2(im[i + 1], re[i + 1]) - p0;
    if dp > PI {
        dp -= 2.0 * PI;
    } else if dp < -PI {
        dp += 2.0 * PI;
    }
    let mag = m0 + (m1 - m0) * t;
    let ph = p0 + dp * t;
    Some(rf::impedance(mag * m::cos(ph), mag * m::sin(ph), run.z0))
}
fn z_of(s: &SweepData, i: usize, z0: f64) -> Option<Cx> {
    s.g.as_ref().map(|(re, im)| rf::impedance(re[i], im[i], z0))
}
/// Curves are compared smoothed over 3% of the span.
fn smoothed_mag(s: &SweepData, span: f64) -> Vec<f64> {
    rf::smooth(&s.mag, (0.03 * span) / step(s))
}

#[derive(Debug, Clone)]
pub struct AtAntenna {
    pub at: f64,
    pub coax_db: f64,
    pub swr_shack: f64,
    pub swr_antenna: f64,
    pub loss_db: f64,
    pub reach_pct: f64,
    pub length_ft: f64,
    pub from_profile: bool,
    pub uncertain: bool,
    /// (lo Hz, hi Hz, magnitude in the shack), with the SWR and reach ranges.
    pub gated: Option<(Gated, [f64; 2], [f64; 2])>,
}

impl AtAntenna {
    pub fn json(&self) -> J {
        let mut v = vec![
            ("at".to_string(), J::Num(self.at)),
            ("coaxDb".to_string(), J::Num(self.coax_db)),
            ("swrShack".to_string(), J::Num(self.swr_shack)),
            ("swrAntenna".to_string(), J::Num(self.swr_antenna)),
            ("lossDb".to_string(), J::Num(self.loss_db)),
            ("reachPct".to_string(), J::Num(self.reach_pct)),
            ("lengthFt".to_string(), J::Num(self.length_ft)),
            (
                "lengthFrom".to_string(),
                J::from(if self.from_profile { "profile" } else { "echo" }),
            ),
            ("uncertain".to_string(), J::Bool(self.uncertain)),
        ];
        if let Some((g, swr, reach)) = &self.gated {
            v.push((
                "gated".to_string(),
                obj([
                    ("lo", J::Num(g.lo)),
                    ("hi", J::Num(g.hi)),
                    ("magShack", J::Num(g.mag)),
                ]),
            ));
            v.push(("swrRange".to_string(), nums(*swr)));
            v.push(("reachRange".to_string(), nums(*reach)));
        }
        J::Obj(v)
    }
}

#[derive(Debug, Clone)]
pub struct BandSummary {
    pub st: BandStats,
    pub band: String,
    pub lo: f64,
    pub hi: f64,
    pub sweep: String,
    pub z_best: Option<Cx>,
    pub bw2: Option<(f64, f64, bool, bool)>,
    pub dip: Option<Dip>,
    pub deepest: Option<Dip>,
    pub tuner: &'static str,
    pub at_antenna: Option<AtAntenna>,
}

#[derive(Debug, Clone)]
pub struct Marker {
    pub f: f64,
    pub mag: f64,
    pub swr: f64,
    pub rl: f64,
    pub z: Option<Cx>,
}

#[derive(Debug, Clone)]
pub struct Dtf {
    pub d: Vec<f64>,
    pub db: Vec<f64>,
    pub peaks: Vec<Peak>,
    pub res: f64,
    /// Index into `peaks`.
    pub far_end: Option<usize>,
}
impl Dtf {
    pub fn far(&self) -> Option<Peak> {
        self.far_end.map(|i| self.peaks[i])
    }
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub bands: Vec<BandSummary>,
    pub dips: Vec<(String, Vec<Dip>)>,
    pub markers: Vec<Marker>,
    pub dtf: Option<Dtf>,
    pub spikes: Vec<(String, f64)>,
}
impl Summary {
    fn dips_of(&self, sweep: &str) -> &[Dip] {
        self.dips
            .iter()
            .find(|d| d.0 == sweep)
            .map_or(&[], |d| d.1.as_slice())
    }
}

/// Indexes of single-point spikes.
pub fn spikes_of(s: &SweepData) -> Vec<usize> {
    let mut out = vec![];
    for i in 1..s.f.len().saturating_sub(1) {
        let (dev, spread) = match &s.g {
            Some((re, im)) => (
                m::hypot(
                    re[i] - (re[i - 1] + re[i + 1]) / 2.0,
                    im[i] - (im[i - 1] + im[i + 1]) / 2.0,
                ),
                m::hypot(re[i + 1] - re[i - 1], im[i + 1] - im[i - 1]),
            ),
            None => (
                (s.mag[i] - (s.mag[i - 1] + s.mag[i + 1]) / 2.0).abs(),
                (s.mag[i + 1] - s.mag[i - 1]).abs(),
            ),
        };
        if dev > 0.03 && dev > 4.0 * spread {
            out.push(i);
        }
    }
    out
}

/// The end of the coax: the strongest reflection past the first 0.3 m.
pub fn far_end(pk: &[Peak]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, p) in pk.iter().enumerate() {
        if p.d > 0.3 && best.is_none_or(|b| p.db > pk[b].db) {
            best = Some(i);
        }
    }
    best
}

/// Places that are the antenna end of the coax.
pub const ANTENNA_END: [&str; 4] = ["junction", "feedpoint", "antenna", "balun"];

#[derive(Debug, Clone, Copy)]
pub struct Gated {
    pub lo: f64,
    pub hi: f64,
    pub mag: f64,
}

/// The far end's reflection seen at the shack, on its own (see the TypeScript).
pub fn gated_far_end(run: &Run, fc: f64, peaks: &[Peak], far: usize, vf: f64) -> Option<Gated> {
    let tau = |d: f64| (2.0 * d) / (rf::C * vf);
    let t_far = tau(peaks[far].d);
    if !(t_far > 0.0) {
        return None;
    }
    let width = 3.0 / t_far;
    let (lo, hi) = (fc - width / 2.0, fc + width / 2.0);
    if width > 0.15 * fc {
        return None;
    }
    let s = finest(run, |x| x.g.is_some() && covers(x, lo) && covers(x, hi))?;
    let (re, im) = s.g.as_ref()?;
    let idx: Vec<usize> = (0..s.f.len())
        .filter(|&i| s.f[i] >= lo && s.f[i] <= hi)
        .collect();
    let mut others: Vec<usize> = (0..peaks.len())
        .filter(|&i| i != far && peaks[i].db >= peaks[far].db - 20.0)
        .collect();
    others.sort_by(|&a, &b| by_value(peaks[b].db, peaks[a].db));
    let mut keep = vec![0.0];
    for i in std::iter::once(far).chain(others) {
        let t = tau(peaks[i].d);
        if keep.iter().all(|k: &f64| (k - t).abs() >= t_far / 3.0) {
            keep.push(t);
        }
    }
    if idx.len() < 2 * keep.len() + 2 {
        return None;
    }
    let a: Vec<Vec<Cx>> = idx
        .iter()
        .map(|&i| {
            keep.iter()
                .map(|t| {
                    let ph = -2.0 * PI * s.f[i] * t;
                    Cx {
                        re: m::cos(ph),
                        im: m::sin(ph),
                    }
                })
                .collect()
        })
        .collect();
    let b: Vec<Cx> = idx
        .iter()
        .map(|&i| Cx {
            re: re[i],
            im: im[i],
        })
        .collect();
    let x = lsq(&a, &b)?;
    Some(Gated {
        lo,
        hi,
        mag: m::hypot(x[1].re, x[1].im),
    })
}

/// Complex least squares by the normal equations; small systems only.
fn lsq(a: &[Vec<Cx>], b: &[Cx]) -> Option<Vec<Cx>> {
    let n = a[0].len();
    let mul = |a: Cx, c: Cx| Cx {
        re: a.re * c.re - a.im * c.im,
        im: a.re * c.im + a.im * c.re,
    };
    let conj = |a: Cx| Cx {
        re: a.re,
        im: -a.im,
    };
    let zero = Cx { re: 0.0, im: 0.0 };
    let mut mm = vec![vec![zero; n]; n];
    let mut v = vec![zero; n];
    for i in 0..n {
        for j in 0..n {
            let (mut re, mut im) = (0.0, 0.0);
            for row in a {
                let p = mul(conj(row[i]), row[j]);
                re += p.re;
                im += p.im;
            }
            mm[i][j] = Cx { re, im };
        }
        let (mut re, mut im) = (0.0, 0.0);
        for (k, row) in a.iter().enumerate() {
            let p = mul(conj(row[i]), b[k]);
            re += p.re;
            im += p.im;
        }
        v[i] = Cx { re, im };
    }
    for i in 0..n {
        let piv = mm[i][i];
        let d = piv.re * piv.re + piv.im * piv.im;
        if d < 1e-12 {
            return None;
        }
        let inv = Cx {
            re: piv.re / d,
            im: -piv.im / d,
        };
        for j in i + 1..n {
            let r = mul(mm[j][i], inv);
            for k in i..n {
                let p = mul(r, mm[i][k]);
                mm[j][k] = Cx {
                    re: mm[j][k].re - p.re,
                    im: mm[j][k].im - p.im,
                };
            }
            let p = mul(r, v[i]);
            v[j] = Cx {
                re: v[j].re - p.re,
                im: v[j].im - p.im,
            };
        }
    }
    let mut x = vec![zero; n];
    for i in (0..n).rev() {
        let (mut re, mut im) = (v[i].re, v[i].im);
        for k in i + 1..n {
            let p = mul(mm[i][k], x[k]);
            re -= p.re;
            im -= p.im;
        }
        let piv = mm[i][i];
        let d = piv.re * piv.re + piv.im * piv.im;
        x[i] = mul(
            Cx { re, im },
            Cx {
                re: piv.re / d,
                im: -piv.im / d,
            },
        );
    }
    Some(x)
}

/// SWR at the far end of the coax and the share of power that reaches it, at the band centre.
pub fn at_antenna(
    profile: &Profile,
    location: &str,
    f: f64,
    mag_here: f64,
    echo_ft: Option<f64>,
    gated: Option<Gated>,
) -> Option<AtAntenna> {
    let at = location.to_lowercase();
    let shack = at == "shack";
    if !shack && !ANTENNA_END.contains(&at.as_str()) {
        return None;
    }
    let length_ft = profile
        .coax
        .length_ft
        .or(if shack { echo_ft } else { None })
        .filter(|l| *l != 0.0 && !l.is_nan())?;
    let coax = rf::coax(&profile.coax.kind)?;
    let a = rf::coax_loss_db(coax, f / 1e6, length_ft);
    let g = match gated {
        Some(g) if shack => g.mag,
        _ => mag_here,
    };
    let top = |aa: f64| {
        if shack {
            rf::gamma_at_load(aa, g)
        } else {
            js::min(0.999, mag_here)
        }
    };
    let gl = top(a);
    let loss = rf::line_loss_db(a, gl);
    let g_in = if shack {
        mag_here
    } else {
        gl / m::pow10(a / 10.0)
    };
    Some(AtAntenna {
        at: f,
        coax_db: a,
        swr_shack: rf::swr_from_mag(g_in),
        swr_antenna: rf::swr_from_mag(gl),
        loss_db: loss,
        reach_pct: 100.0 * m::pow10(-loss / 10.0),
        length_ft,
        from_profile: profile.coax.length_ft.is_some_and(|l| l != 0.0),
        uncertain: shack && gated.is_none() && (gl > 0.8 || a > 2.0),
        gated: gated.filter(|_| shack).map(|gt| {
            let (g_lo, g_hi) = (top(0.8 * a), top(1.2 * a));
            (
                gt,
                [rf::swr_from_mag(g_lo), rf::swr_from_mag(g_hi)],
                [
                    100.0 * m::pow10(-rf::line_loss_db(1.2 * a, g_hi) / 10.0),
                    100.0 * m::pow10(-rf::line_loss_db(0.8 * a, g_lo) / 10.0),
                ],
            )
        }),
    })
}

pub fn summarize(run: &Run, profile: &Profile) -> Summary {
    let mut spikes = vec![];
    // band figures use each sweep with its spikes replaced by the mean of their neighbours
    let clean: Vec<Option<Vec<f64>>> = run
        .sweeps
        .iter()
        .map(|s| {
            let sp = spikes_of(s);
            if sp.is_empty() {
                return None;
            }
            let mut mm = s.mag.clone();
            for i in sp {
                mm[i] = (s.mag[i - 1] + s.mag[i + 1]) / 2.0;
                spikes.push((s.name.clone(), s.f[i]));
            }
            Some(mm)
        })
        .collect();
    let dips: Vec<(String, Vec<Dip>)> = run
        .sweeps
        .iter()
        .map(|s| {
            let mut dips = rf::find_dips(&s.f, &smoothed_mag(s, s.f[s.f.len() - 1] - s.f[0]));
            for d in &mut dips {
                d.swr = rf::swr_from_mag(s.mag[d.i]);
                d.z = z_of(s, d.i, run.z0);
            }
            (s.name.clone(), dips)
        })
        .collect();
    let mut out = Summary {
        bands: vec![],
        dips,
        markers: vec![],
        dtf: None,
        spikes,
    };
    let w = profile
        .dtf_sweep
        .as_deref()
        .filter(|n| !n.is_empty())
        .and_then(|n| run.sweep(n));
    if let Some(w) = w
        && let Some((re, im)) = &w.g
        && w.f.len() > 8
    {
        let vf = profile.coax.vf;
        let (d, db) = rf::distance_to_fault(&w.f, re, im, vf);
        let peaks = rf::dtf_peaks(&d, &db);
        let far = far_end(&peaks);
        out.dtf = Some(Dtf {
            d,
            db,
            res: rf::dtf_resolution(&w.f, vf),
            far_end: far,
            peaks,
        });
    }
    let echo_ft = out.dtf.as_ref().and_then(Dtf::far).map(|p| p.d * FT_PER_M);
    let specs = profile.sweeps_of();
    for b in profile.bands_of() {
        // the band's own zoom if the scan has it, else the finest sweep that covers the band
        let own = specs
            .iter()
            .find(|s| s.bands.iter().any(|x| x.name == b.name));
        let own_sweep = own.and_then(|o| run.sweep(&o.name));
        let Some(s) = own_sweep.or_else(|| finest(run, |x| covers(x, b.lo) && covers(x, b.hi)))
        else {
            continue;
        };
        let index = run
            .sweeps
            .iter()
            .position(|x| x.name == s.name)
            .unwrap_or(0);
        let mag = clean[index].as_deref().unwrap_or(&s.mag);
        let Some(st) = rf::band_stats(&s.f, mag, b.lo, b.hi) else {
            continue;
        };
        let mut i = 0;
        for k in 1..s.f.len() {
            if (s.f[k] - st.f_best).abs() < (s.f[i] - st.f_best).abs() {
                i = k;
            }
        }
        let centre = (b.lo + b.hi) / 2.0;
        // a wide sweep's dips far from the band say nothing about it
        let reach = js::max(b.hi - b.lo, 0.15 * centre);
        let is_own = own_sweep.is_some_and(|o| o.name == s.name);
        let near: Vec<&Dip> = out
            .dips_of(&s.name)
            .iter()
            .filter(|d| is_own || (d.f - centre).abs() <= reach)
            .collect();
        let dip = near.iter().copied().reduce(|a, c| {
            if (c.f - centre).abs() < (a.f - centre).abs() {
                c
            } else {
                a
            }
        });
        let deepest = near
            .iter()
            .copied()
            .reduce(|a, c| if c.swr < a.swr { c } else { a });
        let (dip, deepest) = (dip.cloned(), deepest.cloned());
        let gated = match &out.dtf {
            Some(d) if run.location.to_lowercase() == "shack" => d
                .far_end
                .and_then(|far| gated_far_end(run, centre, &d.peaks, far, profile.coax.vf)),
            _ => None,
        };
        let at = at_antenna(profile, &run.location, centre, st.mag_mid, echo_ft, gated);
        out.bands.push(BandSummary {
            band: b.name.clone(),
            lo: b.lo,
            hi: b.hi,
            sweep: s.name.clone(),
            z_best: z_of(s, i, run.z0),
            bw2: rf::span_below(&s.f, &s.mag, i, 2.0),
            dip,
            deepest,
            tuner: tuner_needed(st.swr_worst),
            at_antenna: at,
            st,
        });
    }
    for mhz in &profile.markers {
        let f = mhz * 1e6;
        if let Some(mag) = mag_at(run, f) {
            out.markers.push(Marker {
                f,
                mag,
                swr: rf::swr_from_mag(mag),
                rl: rf::return_loss(mag),
                z: z_at(run, f),
            });
        }
    }
    out
}

pub fn compare(
    cur: &Run,
    refr: &Run,
    profile: &Profile,
    s_cur: &Summary,
    s_ref: &Summary,
) -> Vec<Finding> {
    let th = &profile.thresholds;
    let mut out = vec![];
    // a far end that moved by more than one resolution cell means another line or a break
    let (dc, dr) = (s_cur.dtf.as_ref(), s_ref.dtf.as_ref());
    let cell = match (dc, dr) {
        (Some(c), Some(r)) => js::max(c.res, r.res),
        _ => 0.0,
    };
    let line_moved = match (dc.and_then(Dtf::far), dr.and_then(Dtf::far)) {
        (Some(c), Some(r)) => (c.d - r.d).abs() > cell,
        _ => false,
    };
    let level_for = |dm: f64| {
        if dm.abs() >= th.gamma_change {
            Level::Changed
        } else if dm.abs() >= th.gamma_watch {
            Level::Watch
        } else {
            Level::Ok
        }
    };

    // 1. single frequencies: the markers, plus exact readings the reference has
    let mut freqs: Vec<f64> = profile.markers.iter().map(|x| x * 1e6).collect();
    for s in &refr.spots {
        if freqs.iter().all(|x| (s.f - x).abs() > 1e3) {
            freqs.push(s.f);
        }
    }
    freqs.sort_by(|a, b| by_value(*a, *b));
    for f in freqs {
        let (Some(a), Some(b)) = (mag_at(refr, f), mag_at(cur, f)) else {
            continue;
        };
        let (sa, sb) = (rf::swr_from_mag(a), rf::swr_from_mag(b));
        out.push(Finding::new(
            format!("SWR at {} MHz", fmt_mhz(f)),
            fmt_swr(sa),
            fmt_swr(sb),
            signed(sb - sa, 2),
            level_for(b - a),
        ));
    }
    // 2. bands
    for b in &s_cur.bands {
        let Some(a) = s_ref.bands.iter().find(|x| x.band == b.band) else {
            continue;
        };
        if profile.kind == "multiband" || profile.kind == "broadband" {
            let trio = |s: &BandSummary| {
                [s.st.swr_lo, s.st.swr_mid, s.st.swr_hi]
                    .map(fmt_swr)
                    .join("/")
            };
            let delta = |x: f64, y: f64| rf::mag_from_swr(x) - rf::mag_from_swr(y);
            let worst = [
                delta(b.st.swr_mid, a.st.swr_mid),
                delta(b.st.swr_hi, a.st.swr_hi),
            ]
            .into_iter()
            .fold(delta(b.st.swr_lo, a.st.swr_lo), |x, y| {
                if y.abs() > x.abs() { y } else { x }
            });
            let d = b.st.swr_mid - a.st.swr_mid;
            out.push(Finding::new(
                format!("{} SWR low/mid/high", b.band),
                trio(a),
                trio(b),
                format!("{} mid", signed(d, 2)),
                level_for(worst),
            ));
        } else {
            let d = b.st.swr_best - a.st.swr_best;
            let at =
                |s: &BandSummary| format!("{} @ {}", fmt_swr(s.st.swr_best), fmt_mhz(s.st.f_best));
            out.push(Finding::new(
                format!("{} best SWR", b.band),
                at(a),
                at(b),
                signed(d, 2),
                level_for(b.st.mag_best - a.st.mag_best),
            ));
        }
    }
    // 3. resonance dips (single and dual band antennas)
    let specs = profile.sweeps_of();
    if profile.kind == "resonant" && !line_moved {
        for sw in specs.iter().filter(|s| !s.bands.is_empty()) {
            let cur_dips = s_cur.dips_of(&sw.name);
            for d in s_ref
                .dips_of(&sw.name)
                .iter()
                .filter(|x| x.prominence >= 6.0)
            {
                let near = cur_dips.iter().reduce(|a, c| {
                    if (c.f - d.f).abs() < (a.f - d.f).abs() {
                        c
                    } else {
                        a
                    }
                });
                let item = format!("Resonance dip ({})", sw.name);
                let near = match near {
                    Some(n) if !((n.f - d.f).abs() > 0.1 * d.f) => n,
                    _ => {
                        let mut f = Finding::new(
                            item,
                            format!("{} MHz", fmt_mhz(d.f)),
                            "gone".into(),
                            String::new(),
                            Level::Changed,
                        );
                        f.hint = Some("the resonance seen before is no longer there".into());
                        out.push(f);
                        continue;
                    }
                };
                let shift = (100.0 * (near.f - d.f)) / d.f;
                let a = shift.abs();
                out.push(Finding::new(
                    item,
                    format!("{} MHz", fmt_mhz(d.f)),
                    format!("{} MHz", fmt_mhz(near.f)),
                    format!("{}%", signed(shift, 1)),
                    if a >= th.dip_shift_pct {
                        Level::Changed
                    } else if a >= th.dip_shift_pct / 2.0 {
                        Level::Watch
                    } else {
                        Level::Ok
                    },
                ));
            }
        }
    }
    // 4. whole curves, smoothed
    for sw in specs.iter().filter(|_| !line_moved) {
        if profile.kind == "multiband" && !sw.bands.is_empty() {
            continue;
        }
        let (Some(a), Some(b)) = (refr.sweep(&sw.name), cur.sweep(&sw.name)) else {
            continue;
        };
        let lo = js::max(a.f[0], b.f[0]);
        let hi = js::min(a.f[a.f.len() - 1], b.f[b.f.len() - 1]);
        if hi - lo < 0.5 * (sw.stop - sw.start) {
            continue;
        }
        let (sa, sb) = (smoothed_mag(a, hi - lo), smoothed_mag(b, hi - lo));
        let (mut moved, mut sum, mut sw_a, mut sw_b) = (0u32, 0.0, 0.0, 0.0);
        for k in 0..400 {
            let x = lo + ((hi - lo) * f64::from(k)) / 399.0;
            let (ma, mb) = (rf::interp(x, &a.f, &sa), rf::interp(x, &b.f, &sb));
            if (mb - ma).abs() >= th.gamma_change {
                moved += 1;
            }
            sum += mb - ma;
            sw_a += rf::swr_from_mag(ma);
            sw_b += rf::swr_from_mag(mb);
        }
        let pct = f64::from(moved) / 4.0;
        let level = if pct >= 25.0 {
            Level::Changed
        } else if pct >= 10.0 {
            Level::Watch
        } else {
            Level::Ok
        };
        let mut f = Finding::new(
            format!(
                "Whole curve, {} ({}-{} MHz)",
                sw.name,
                fmt_mhz(lo),
                fmt_mhz(hi)
            ),
            format!("avg SWR {}", to_fixed(sw_a / 400.0, 2)),
            format!("avg SWR {}", to_fixed(sw_b / 400.0, 2)),
            format!("{}% of range moved", to_fixed(pct, 0)),
            level,
        );
        if level != Level::Ok && sum / 400.0 < -th.gamma_watch {
            f.hint = Some("reflections are weaker across the range: usually more loss somewhere (wet coax, connector or antenna), not a better antenna".into());
        }
        out.push(f);
    }
    // 5. distance to fault
    if let (Some(dc), Some(dr)) = (dc, dr) {
        let (end_ref, end_cur) = (dr.far(), dc.far());
        let past_hint = if profile.kind == "multiband" {
            "past the end of the coax, so in the antenna system (ladder line, matching section, balun or choke), not a cable connector"
        } else {
            "past the end of the coax, so at the antenna or its connection at the top, not a cable connector along the run"
        };
        if line_moved && let (Some(r), Some(c)) = (end_ref, end_cur) {
            let longer = c.d > r.d;
            let mut f = Finding::new(
                "Far end of the coax".into(),
                fmt_dist(r.d),
                fmt_dist(c.d),
                format!(
                    "{}{}",
                    if longer { "+" } else { "-" },
                    fmt_dist((c.d - r.d).abs())
                ),
                Level::Changed,
            );
            f.hint = Some(if longer {
                "the line to the antenna is longer than in that scan: a different coax, a jumper added, or the antenna moved. Points past the old end and the far-end echo are not compared".into()
            } else {
                "the line ends sooner than in that scan: the cable may be open or shorted there, or it is a shorter coax or a jumper taken out. Points past the new end and the far-end echo are not compared".into()
            });
            out.push(f);
        }
        // reflections along the line; with a moved end only the stretch both lines share still lines up
        let limit = match (end_ref, end_cur) {
            (Some(r), Some(c)) if line_moved => js::min(r.d, c.d) - cell,
            _ => f64::INFINITY,
        };
        for p in &dc.peaks {
            if p.d >= limit {
                continue;
            }
            if end_ref.is_some_and(|r| (p.d - r.d).abs() <= cell) {
                continue;
            }
            // the far end's echo bouncing a second time
            if end_cur.is_some_and(|c| (p.d - 2.0 * c.d).abs() <= 2.0 * cell) {
                continue;
            }
            // the reference's distances rise, so only the stretch around p is read
            let from = dr.d.partition_point(|d| p.d - d > cell);
            let mut before = -60.0;
            for k in from..dr.d.len() {
                if !((dr.d[k] - p.d).abs() <= cell) {
                    break;
                }
                before = js::max(before, dr.db[k]);
            }
            if p.db - before >= th.dtf_new_db {
                let past = end_ref.is_some_and(|r| p.d > r.d + cell);
                let mut f = Finding::new(
                    format!("Reflection at {}", fmt_dist(p.d)),
                    format!("{} dB", to_fixed(before, 0)),
                    format!("{} dB", to_fixed(p.db, 0)),
                    format!("+{} dB", to_fixed(p.db - before, 0)),
                    Level::Changed,
                );
                f.hint = Some(if past {
                    past_hint.into()
                } else {
                    "new or stronger reflection at this point along the cable: check connectors, splices or damage there".into()
                });
                out.push(f);
            }
        }
        if let (Some(r), Some(c)) = (end_ref, end_cur)
            && !line_moved
        {
            let delta = c.db - r.db;
            let a = delta.abs();
            let mut f = Finding::new(
                format!("Echo from far end ({})", fmt_dist(c.d)),
                format!("{} dB", to_fixed(r.db, 1)),
                format!("{} dB", to_fixed(c.db, 1)),
                format!("{} dB", signed(delta, 1)),
                if a >= 3.0 {
                    Level::Changed
                } else if a >= 1.5 {
                    Level::Watch
                } else {
                    Level::Ok
                },
            );
            if delta <= -1.5 {
                f.hint = Some(format!(
                    "weaker echo from the far end: about {} dB more loss each way (coax, connectors, or a wet antenna)",
                    to_fixed(a / 2.0, 1)
                ));
            } else if delta >= 1.5 {
                f.hint = Some(
                    "stronger echo from the far end: the antenna reflects more than before".into(),
                );
            }
            out.push(f);
        }
    }
    out
}

pub fn verdict(fs: &[Finding]) -> Level {
    fs.iter().map(|f| f.level).max().unwrap_or(Level::Ok)
}

/// Thin a curve for the browser: at most about n points, always keeping `keep` (the dip).
pub fn thin<T: Clone>(xs: &[T], n: usize, keep: Option<usize>) -> Vec<T> {
    if xs.len() <= n {
        return xs.to_vec();
    }
    let step = xs.len().div_ceil(n);
    xs.iter()
        .enumerate()
        .filter(|(i, _)| i % step == 0 || *i == xs.len() - 1 || Some(*i) == keep)
        .map(|(_, x)| x.clone())
        .collect()
}

fn curve(s: &SweepData) -> (J, J) {
    let mut low = 0;
    for i in 1..s.mag.len() {
        if s.mag[i] < s.mag[low] {
            low = i;
        }
    }
    let all: Vec<usize> = (0..s.f.len()).collect();
    let idx = thin(&all, 600, Some(low));
    (
        nums(idx.iter().map(|&i| r6(s.f[i] / MHZ))),
        nums(
            idx.iter()
                .map(|&i| jsutil::round(rf::swr_from_mag(s.mag[i]) * 1000.0) / 1000.0),
        ),
    )
}

/// The scan's own facts, as the page's answer shows them.
pub struct ScanHead<'a> {
    pub antenna_id: i64,
    pub antenna: &'a str,
    /// `meta` and `spots` as stored.
    pub meta: J,
    pub spots: J,
}

fn source_label(s: &str) -> &str {
    match s {
        "scan" => "scanned from the site",
        "tool" => "scanned with the desktop tool",
        "file" => "imported file",
        "screenshot" => "recovered from NanoVNA-Saver screenshots",
        "field" => "field capture (Mac)",
        other => other,
    }
}

/// Everything the page shows for one scan. `run0` and `refs` (role, scan) are as stored (against 50 ohm).
pub fn report(head: ScanHead<'_>, run0: &Run, refs: &[(&str, Run)], profile: &Profile) -> R<J> {
    if inherited_key(&run0.source) {
        return Err(Stop::Unsupported);
    }
    let run = renormalized(run0, profile.z0)?;
    let summ = summarize(&run, profile);
    let mut comparisons = vec![];
    let mut levels = vec![];
    let mut overlays = vec![];
    for (role, stored) in refs {
        let r = renormalized(stored, profile.z0)?;
        let findings = compare(&run, &r, profile, &summ, &summarize(&r, profile));
        let level = verdict(&findings);
        levels.push(level);
        comparisons.push(obj([
            ("role", J::from(*role)),
            (
                "scan",
                obj([
                    ("id", J::from(r.id)),
                    ("taken", J::from(r.taken.as_str())),
                    ("note", J::from(r.note.as_str())),
                    ("source", J::from(r.source.as_str())),
                ]),
            ),
            (
                "findings",
                J::Arr(findings.iter().map(Finding::json).collect()),
            ),
            ("level", J::from(level.text())),
        ]));
        for s in &r.sweeps {
            if run.sweep(&s.name).is_some() {
                let (f, swr) = curve(s);
                overlays.push(obj([
                    ("role", J::from(*role)),
                    ("name", J::from(s.name.as_str())),
                    ("f", f),
                    ("swr", swr),
                ]));
            }
        }
    }
    let specs = profile.sweeps_of();
    let place = |name: &str| {
        specs
            .iter()
            .position(|s| s.name == name)
            .map_or(99, |i| i + 1)
    };
    let mut ordered: Vec<&SweepData> = run.sweeps.iter().collect();
    ordered.sort_by_key(|s| place(&s.name));
    let sweeps = ordered
        .iter()
        .map(|s| {
            let (f, swr) = curve(s);
            let smith = match &s.g {
                Some((re, im)) => {
                    let pairs: Vec<J> = re
                        .iter()
                        .zip(im)
                        .map(|(re, im)| nums([r6(*re), r6(*im)]))
                        .collect();
                    J::Arr(thin(&pairs, 300, None))
                }
                None => J::Null,
            };
            let bands = specs
                .iter()
                .find(|x| x.name == s.name)
                .map(|x| x.bands.iter().map(|b| J::from(b.name.as_str())).collect())
                .unwrap_or_default();
            let mut v = vec![
                ("name".to_string(), J::from(s.name.as_str())),
                ("start".to_string(), J::Num(s.f[0] / MHZ)),
                ("stop".to_string(), J::Num(s.f[s.f.len() - 1] / MHZ)),
                ("f".to_string(), f),
                ("swr".to_string(), swr),
                ("smith".to_string(), smith),
                ("bands".to_string(), J::Arr(bands)),
            ];
            if let Some(x) = &s.rl_lo {
                v.push(("rlLo".to_string(), J::Arr(thin(x, 600, None))));
            }
            if let Some(x) = &s.rl_hi {
                v.push(("rlHi".to_string(), J::Arr(thin(x, 600, None))));
            }
            J::Obj(v)
        })
        .collect();
    let dtf = summ.dtf.as_ref().map_or(J::Null, |dt| {
        let end = dt.far();
        let dmax = dt.d[dt.d.len() - 1];
        let xmax = js::min(
            js::max(25.0 / FT_PER_M, 1.35 * end.map_or(10.0, |e| e.d)),
            dmax,
        );
        let idx: Vec<usize> = (0..dt.d.len()).take_while(|&i| dt.d[i] <= xmax).collect();
        let keep = thin(&idx, 600, None);
        obj([
            ("ft", nums(keep.iter().map(|&i| r6(dt.d[i] * FT_PER_M)))),
            (
                "db",
                nums(keep.iter().map(|&i| js::max(-70.0, r6(dt.db[i])))),
            ),
            (
                "peaks",
                J::Arr(
                    dt.peaks
                        .iter()
                        .map(|p| obj([("ft", J::Num(p.d * FT_PER_M)), ("db", J::Num(p.db))]))
                        .collect(),
                ),
            ),
            ("resFt", J::Num(dt.res * FT_PER_M)),
            ("farEndFt", J::from(end.map(|e| e.d * FT_PER_M))),
            ("vf", J::Num(profile.coax.vf)),
        ])
    });
    let zj = |z: Option<Cx>| match z {
        Some(z) if z.re.is_finite() => obj([("r", J::Num(z.re)), ("x", J::Num(z.im))]),
        _ => J::Null,
    };
    let dip = |d: &Option<Dip>| {
        d.as_ref().map_or(J::Null, |d| {
            obj([("f", J::Num(d.f / MHZ)), ("swr", J::Num(d.swr))])
        })
    };
    let bands = summ
        .bands
        .iter()
        .map(|s| {
            let t = &s.st;
            obj([
                ("band", J::from(s.band.as_str())),
                ("lo", J::Num(s.lo / MHZ)),
                ("hi", J::Num(s.hi / MHZ)),
                ("sweep", J::from(s.sweep.as_str())),
                ("swrLo", J::Num(t.swr_lo)),
                ("swrMid", J::Num(t.swr_mid)),
                ("swrHi", J::Num(t.swr_hi)),
                ("swrBest", J::Num(t.swr_best)),
                ("fBest", J::Num(t.f_best / MHZ)),
                ("swrWorst", J::Num(t.swr_worst)),
                ("swrMedian", J::Num(t.swr_median)),
                ("pctLe2", J::Num(t.pct_le2)),
                ("zBest", zj(s.z_best)),
                (
                    "bw2",
                    s.bw2.map_or(J::Null, |(a, b, c, d)| {
                        J::Arr(vec![
                            J::Num(a / MHZ),
                            J::Num(b / MHZ),
                            J::Bool(c),
                            J::Bool(d),
                        ])
                    }),
                ),
                ("dip", dip(&s.dip)),
                ("deepest", dip(&s.deepest)),
                ("tuner", J::from(s.tuner)),
                (
                    "atAntenna",
                    s.at_antenna.as_ref().map_or(J::Null, AtAntenna::json),
                ),
            ])
        })
        .collect();
    let dips = J::Obj(
        summ.dips
            .iter()
            .map(|(k, v)| {
                let list = v
                    .iter()
                    .map(|d| {
                        obj([
                            ("f", J::Num(d.f / MHZ)),
                            ("swr", J::Num(d.swr)),
                            ("z", zj(d.z)),
                        ])
                    })
                    .collect();
                (k.clone(), J::Arr(list))
            })
            .collect(),
    );
    let markers = summ
        .markers
        .iter()
        .map(|x| {
            obj([
                ("f", J::Num(x.f / MHZ)),
                ("swr", J::Num(x.swr)),
                ("rl", J::Num(x.rl)),
                ("z", zj(x.z)),
            ])
        })
        .collect();
    Ok(obj([
        (
            "scan",
            obj([
                ("id", J::from(run0.id)),
                ("antennaId", J::from(head.antenna_id)),
                ("antenna", J::from(head.antenna)),
                ("taken", J::from(run0.taken.as_str())),
                ("location", J::from(run0.location.as_str())),
                ("source", J::from(run0.source.as_str())),
                ("sourceLabel", J::from(source_label(&run0.source))),
                ("note", J::from(run0.note.as_str())),
                ("meta", head.meta),
                ("spots", head.spots),
            ]),
        ),
        (
            "profile",
            obj([
                ("kind", J::from(profile.kind.as_str())),
                ("z0", J::Num(profile.z0)),
                ("coax", profile.coax_json()),
            ]),
        ),
        ("bands", J::Arr(bands)),
        ("dips", dips),
        ("markers", J::Arr(markers)),
        ("sweeps", J::Arr(sweeps)),
        ("overlays", J::Arr(overlays)),
        ("dtf", dtf),
        ("comparisons", J::Arr(comparisons)),
        (
            "spikes",
            J::Arr(
                summ.spikes
                    .iter()
                    .map(|(s, f)| obj([("sweep", J::from(s.as_str())), ("f", J::Num(f / MHZ))]))
                    .collect(),
            ),
        ),
        (
            "verdict",
            J::from(levels.into_iter().max().map(Level::text)),
        ),
    ]))
}

/// The scan as a Touchstone `.s1p` file (50 ohm, as stored).
pub fn touchstone(antenna: &str, run: &Run) -> String {
    let mut pts: Vec<(f64, f64, f64)> = vec![];
    for s in &run.sweeps {
        if let Some((re, im)) = &s.g {
            pts.extend((0..s.f.len()).map(|i| (s.f[i], re[i], im[i])));
        }
    }
    pts.sort_by(|a, b| by_value(a.0, b.0));
    let mut out = vec![
        format!(
            "! {antenna}, {}, measured at the {}",
            run.taken, run.location
        ),
        format!("! note: {}", run.note),
        "# Hz S RI R 50".to_string(),
    ];
    let mut last = -1.0;
    for (f, re, im) in pts {
        if f <= last {
            continue;
        }
        last = f;
        out.push(format!(
            "{} {} {}",
            jsutil::number_to_string(jsutil::round(f)),
            to_fixed(re, 6),
            to_fixed(im, 6)
        ));
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_impedance_at_a_sweeps_first_and_last_frequency_is_that_points_own() {
        let (re, im) = ([0.1, 0.3, -0.2], [0.0, 0.2, 0.4]);
        let data = json!({ "f": [1e6, 2e6, 3e6], "re": re, "im": im });
        let run = Run {
            id: 1,
            taken: String::new(),
            location: "shack".into(),
            source: "tool".into(),
            note: String::new(),
            sweeps: vec![sweep_data("wide", &data).unwrap()],
            spots: vec![],
            z0: 50.0,
        };
        for (f, i) in [(1e6, 0), (3e6, 2)] {
            let z = z_at(&run, f).unwrap();
            let want = rf::impedance(re[i], im[i], 50.0);
            assert!(
                (z.re - want.re).abs() < 1e-9 && (z.im - want.im).abs() < 1e-9,
                "at {f}: {} {}, want {} {}",
                z.re,
                z.im,
                want.re,
                want.im
            );
        }
    }
}
