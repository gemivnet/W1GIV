//! RF math for NanoVNA scans (`src/features/vna/rf.ts`): reflection coefficient to SWR, return loss and impedance, SWR
//! dips, band statistics, distance to fault, and the loss of a coax run with a mismatch at its end.

use super::js::{self, to_int32};
use super::v8math as m;
use crate::jsutil;
use std::cmp::Ordering;
use std::f64::consts::PI;

pub const C: f64 = 299_792_458.0;
pub const FT_PER_M: f64 = 3.28084;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cx {
    pub re: f64,
    pub im: f64,
}

/// The comparison `(a, b) => a - b` of JavaScript's sort (equal and unordered values keep their places).
pub fn by_value(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

pub fn swr_from_mag(mag: f64) -> f64 {
    let x = js::min(js::max(mag, 0.0), 0.999);
    (1.0 + x) / (1.0 - x)
}
pub fn mag_from_swr(s: f64) -> f64 {
    (s - 1.0) / (s + 1.0)
}
pub fn mag_from_rl(rl: f64) -> f64 {
    m::pow10(-rl / 20.0)
}
/// Return loss in dB, positive (bigger = better match).
pub fn return_loss(mag: f64) -> f64 {
    -20.0 * m::log10(js::max(mag, 1e-6))
}
pub fn mags(re: &[f64], im: &[f64]) -> Vec<f64> {
    re.iter().zip(im).map(|(r, i)| m::hypot(*r, *i)).collect()
}

/// Z = z0 (1 + g) / (1 - g).
pub fn impedance(re: f64, im: f64, z0: f64) -> Cx {
    let den = (1.0 - re) * (1.0 - re) + im * im;
    if den < 1e-12 {
        return Cx {
            re: f64::INFINITY,
            im: 0.0,
        };
    }
    Cx {
        re: (z0 * (1.0 - re * re - im * im)) / den,
        im: (z0 * 2.0 * im) / den,
    }
}
/// g = (z - z0) / (z + z0).
pub fn gamma_from_z(r: f64, x: f64, z0: f64) -> Cx {
    let (ar, br) = (r - z0, r + z0);
    let den = br * br + x * x;
    Cx {
        re: (ar * br + x * x) / den,
        im: (x * br - ar * x) / den,
    }
}
/// The same reflection referred to another reference impedance (75 ohm TV coax).
pub fn renormalize(re: &[f64], im: &[f64], z0: f64, from: f64) -> (Vec<f64>, Vec<f64>) {
    if z0 == from {
        return (re.to_vec(), im.to_vec());
    }
    let (mut a, mut b) = (Vec::with_capacity(re.len()), Vec::with_capacity(re.len()));
    for i in 0..re.len() {
        let z = impedance(re[i], im[i], from);
        let n = if z.re.is_finite() {
            gamma_from_z(z.re, z.im, z0)
        } else {
            Cx { re: 1.0, im: 0.0 }
        };
        a.push(n.re);
        b.push(n.im);
    }
    (a, b)
}

/// np.interp: linear, clamped at both ends; xs ascending.
pub fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len();
    if n == 0 {
        return f64::NAN;
    }
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let (mut lo, mut hi) = (0usize, n - 1);
    while hi - lo > 1 {
        let mid = (lo + hi) >> 1;
        if xs[mid] <= x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let span = xs[hi] - xs[lo];
    let t = (x - xs[lo])
        / if span == 0.0 || span.is_nan() {
            1.0
        } else {
            span
        };
    ys[lo] + t * (ys[hi] - ys[lo])
}

/// Running median over `width` samples (made odd); unchanged below 3.
pub fn smooth(y: &[f64], width: f64) -> Vec<f64> {
    let w = to_int32(width.floor()) | 1;
    if w < 3 || y.len() < w as usize {
        return y.to_vec();
    }
    let w = w as usize;
    let (h, n) = (w >> 1, y.len());
    // the window slides: one value leaves and one comes in (the same median as sorting each window)
    let at = |k: isize| y[k.clamp(0, n as isize - 1) as usize];
    let mut win: Vec<f64> = (-(h as isize)..=h as isize).map(at).collect();
    win.sort_by(|a, b| by_value(*a, *b));
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(win[h]);
        if i + 1 < n {
            let gone = at(i as isize - h as isize);
            let p = win.partition_point(|v| *v < gone);
            win.remove(p);
            let new = at((i + 1 + h) as isize);
            let p = win.partition_point(|v| *v < new);
            win.insert(p, new);
        }
    }
    out
}

/// (index, prominence) of the local maxima of y that stand out by at least `min_prominence`.
pub fn peaks(y: &[f64], min_prominence: f64, floor: f64) -> Vec<(usize, f64)> {
    let n = y.len();
    let mut out = vec![];
    for i in 1..n.saturating_sub(1) {
        if !(y[i] > y[i - 1] && y[i] >= y[i + 1] && y[i] > floor) {
            continue;
        }
        let mut left = y[i];
        for &v in y[..i].iter().rev().take_while(|v| **v <= y[i]) {
            left = js::min(left, v);
        }
        let mut right = y[i];
        for &v in y[i + 1..].iter().take_while(|v| **v <= y[i]) {
            right = js::min(right, v);
        }
        let prom = y[i] - js::max(left, right);
        if prom >= min_prominence {
            out.push((i, prom));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dip {
    pub f: f64,
    pub i: usize,
    pub swr: f64,
    pub rl: f64,
    pub prominence: f64,
    pub z: Option<Cx>,
}

/// SWR dips (return-loss peaks): the strongest four that stand out by 3 dB, sorted by frequency.
pub fn find_dips(f: &[f64], mag: &[f64]) -> Vec<Dip> {
    let rl: Vec<f64> = mag.iter().map(|v| return_loss(*v)).collect();
    let rs = smooth(&rl, 3.0);
    let mut found = vec![];
    for (i, prom) in peaks(&rs, 3.0, f64::NEG_INFINITY) {
        let (y0, y1, y2) = (rs[i - 1], rs[i], rs[i + 1]);
        let den = y0 - 2.0 * y1 + y2;
        let off = if den != 0.0 && !den.is_nan() {
            js::min(1.0, js::max(-1.0, (0.5 * (y0 - y2)) / den))
        } else {
            0.0
        };
        found.push(Dip {
            f: f[i] + (off * (f[i + 1] - f[i - 1])) / 2.0,
            i,
            swr: swr_from_mag(mag[i]),
            rl: rl[i],
            prominence: prom,
            z: None,
        });
    }
    found.sort_by(|a, b| by_value(b.prominence, a.prominence));
    found.truncate(4);
    found.sort_by(|a, b| by_value(a.f, b.f));
    found
}

#[derive(Debug, Clone, PartialEq)]
pub struct BandStats {
    pub f_best: f64,
    pub mag_best: f64,
    pub swr_best: f64,
    pub swr_worst: f64,
    pub mag_mid: f64,
    pub swr_lo: f64,
    pub swr_mid: f64,
    pub swr_hi: f64,
    pub swr_median: f64,
    pub pct_le2: f64,
}

pub fn band_stats(f: &[f64], mag: &[f64], lo: f64, hi: f64) -> Option<BandStats> {
    let idx: Vec<usize> = (0..f.len()).filter(|&i| f[i] >= lo && f[i] <= hi).collect();
    if idx.len() < 2 {
        return None;
    }
    let mut best = idx[0];
    for &i in &idx {
        if mag[i] < mag[best] {
            best = i;
        }
    }
    let s: Vec<f64> = idx.iter().map(|&i| swr_from_mag(mag[i])).collect();
    let mut sorted = s.clone();
    sorted.sort_by(|a, b| by_value(*a, *b));
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n >> 1]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    };
    let at = |x: f64| interp(x, f, mag);
    Some(BandStats {
        f_best: f[best],
        mag_best: mag[best],
        swr_best: swr_from_mag(mag[best]),
        swr_worst: s.iter().copied().fold(f64::NEG_INFINITY, js::max),
        mag_mid: at((lo + hi) / 2.0),
        swr_lo: swr_from_mag(at(lo)),
        swr_mid: swr_from_mag(at((lo + hi) / 2.0)),
        swr_hi: swr_from_mag(at(hi)),
        swr_median: median,
        pct_le2: (100.0 * s.iter().filter(|v| **v <= 2.0).count() as f64) / s.len() as f64,
    })
}

/// The span around sample i where SWR stays at or below the limit: (lo, hi, clipped lo, clipped hi).
pub fn span_below(
    f: &[f64],
    mag: &[f64],
    i: usize,
    limit_swr: f64,
) -> Option<(f64, f64, bool, bool)> {
    let lim = mag_from_swr(limit_swr);
    if mag[i] > lim {
        return None;
    }
    let (mut a, mut b) = (i, i);
    while a > 0 && mag[a - 1] <= lim {
        a -= 1;
    }
    while b < mag.len() - 1 && mag[b + 1] <= lim {
        b += 1;
    }
    let cross = |inside: usize, outside: usize| {
        let (m0, m1) = (mag[inside], mag[outside]);
        let t = if m1 != m0 {
            (lim - m0) / (m1 - m0)
        } else {
            0.0
        };
        f[inside] + t * (f[outside] - f[inside])
    };
    let first = a == 0;
    let last = b == f.len() - 1;
    Some((
        if first { f[0] } else { cross(a, a - 1) },
        if last {
            f[f.len() - 1]
        } else {
            cross(b, b + 1)
        },
        first,
        last,
    ))
}

// ── distance to fault ───────────────────────────────────────────────────────────────────────────────────────────

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0f64, 1.0f64);
    for k in 1..60 {
        let r = x / (2.0 * f64::from(k));
        term *= r * r;
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

pub fn kaiser(n: usize, beta: f64) -> Vec<f64> {
    if n == 1 {
        return vec![1.0];
    }
    let d = bessel_i0(beta);
    (0..n)
        .map(|i| {
            let r = (2.0 * i as f64) / (n as f64 - 1.0) - 1.0;
            bessel_i0(beta * js::max(0.0, 1.0 - r * r).sqrt()) / d
        })
        .collect()
}

/// In-place radix-2 FFT; sign +1 = inverse direction (no 1/n scaling).
pub fn fft(re: &mut [f64], im: &mut [f64], sign: f64) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = (sign * 2.0 * PI) / len as f64;
        let (wr, wi) = (m::cos(ang), m::sin(ang));
        for i in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for k in 0..len / 2 {
                let a = i + k;
                let b = a + len / 2;
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
        }
        len <<= 1;
    }
}

/// Band-pass time-domain reflectometry: reflection level (dB) against one-way distance (m).
pub fn distance_to_fault(f: &[f64], g_re: &[f64], g_im: &[f64], vf: f64) -> (Vec<f64>, Vec<f64>) {
    let n = f.len();
    let df = (f[n - 1] - f[0]) / (n as f64 - 1.0);
    let w = kaiser(n, 6.0);
    let wsum = w.iter().fold(0.0, |a, b| a + b);
    let nfft = (n * 8).next_power_of_two();
    let (mut re, mut im) = (vec![0.0; nfft], vec![0.0; nfft]);
    for i in 0..n {
        re[i] = g_re[i] * w[i];
        im[i] = g_im[i] * w[i];
    }
    fft(&mut re, &mut im, 1.0);
    let d = (0..nfft)
        .map(|k| (k as f64 * C * vf) / (2.0 * nfft as f64 * df))
        .collect();
    let db = (0..nfft)
        .map(|k| 20.0 * m::log10(js::max(m::hypot(re[k], im[k]) / wsum, 1e-6)))
        .collect();
    (d, db)
}
/// Distance (m) between two reflections that can just be told apart (Kaiser window, about 1.5 bins).
pub fn dtf_resolution(f: &[f64], vf: f64) -> f64 {
    (1.5 * C * vf) / (2.0 * (f[f.len() - 1] - f[0]))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub d: f64,
    pub db: f64,
}

pub fn dtf_peaks(d: &[f64], db: &[f64]) -> Vec<Peak> {
    let mut p = peaks(db, 6.0, -40.0);
    p.sort_by(|a, b| by_value(db[b.0], db[a.0]));
    p.truncate(6);
    let mut out: Vec<Peak> = p
        .iter()
        .map(|&(i, _)| Peak { d: d[i], db: db[i] })
        .collect();
    out.sort_by(|a, b| by_value(a.d, b.d));
    out
}

// ── coax loss ───────────────────────────────────────────────────────────────────────────────────────────────────

pub struct Coax {
    pub key: &'static str,
    pub label: &'static str,
    pub z0: f64,
    pub vf: f64,
    /// (MHz, dB per 100 ft) from makers' datasheets, interpolated on log-log axes.
    pub loss: &'static [(f64, f64)],
}

#[rustfmt::skip]
pub const COAX: [Coax; 6] = [
    Coax { key: "RG-58", label: "RG-58", z0: 50.0, vf: 0.66, loss: &[(1.0, 0.4), (10.0, 1.4), (50.0, 3.3), (100.0, 4.9), (400.0, 11.5), (1000.0, 21.5)] },
    Coax { key: "RG-8X", label: "RG-8X", z0: 50.0, vf: 0.8, loss: &[(1.0, 0.3), (10.0, 0.9), (50.0, 2.1), (100.0, 3.1), (200.0, 4.5), (400.0, 6.6), (700.0, 9.1), (900.0, 10.7), (1000.0, 11.2)] },
    Coax { key: "RG-213", label: "RG-213", z0: 50.0, vf: 0.66, loss: &[(1.0, 0.2), (10.0, 0.6), (50.0, 1.6), (100.0, 2.2), (400.0, 4.7), (1000.0, 8.0)] },
    Coax { key: "LMR-240", label: "LMR-240", z0: 50.0, vf: 0.84, loss: &[(1.0, 0.24), (30.0, 1.3), (50.0, 1.7), (150.0, 3.0), (450.0, 5.3), (900.0, 7.6), (1500.0, 9.9)] },
    Coax { key: "LMR-400", label: "LMR-400", z0: 50.0, vf: 0.85, loss: &[(1.0, 0.12), (30.0, 0.7), (50.0, 0.9), (150.0, 1.5), (450.0, 2.7), (900.0, 3.9), (1500.0, 5.1)] },
    Coax { key: "RG-6", label: "RG-6 (75 ohm)", z0: 75.0, vf: 0.85, loss: &[(1.0, 0.25), (10.0, 0.6), (50.0, 1.4), (100.0, 2.0), (400.0, 4.0), (1000.0, 6.6)] },
];

pub fn coax(key: &str) -> Option<&'static Coax> {
    COAX.iter().find(|c| c.key == key)
}

/// Matched loss of `length_ft` of this coax at `f_mhz`, dB.
pub fn coax_loss_db(c: &Coax, f_mhz: f64, length_ft: f64) -> f64 {
    let lx: Vec<f64> = c.loss.iter().map(|p| m::log(p.0)).collect();
    let ly: Vec<f64> = c.loss.iter().map(|p| m::log(p.1)).collect();
    let x = m::log(f_mhz);
    let n = lx.len();
    let y = if x <= lx[0] {
        ly[0] + ((ly[1] - ly[0]) / (lx[1] - lx[0])) * (x - lx[0])
    } else if x >= lx[n - 1] {
        ly[n - 1] + ((ly[n - 1] - ly[n - 2]) / (lx[n - 1] - lx[n - 2])) * (x - lx[n - 1])
    } else {
        interp(x, &lx, &ly)
    };
    (m::exp(y) * length_ft) / 100.0
}
/// A coax run of matched loss `a_db` with a load reflecting |gL|: the total loss (dB), mismatch included.
pub fn line_loss_db(a_db: f64, gl: f64) -> f64 {
    let a = m::pow10(a_db / 10.0);
    let r = js::min(gl, 0.999);
    10.0 * m::log10((a * a - r * r) / (a * (1.0 - r * r)))
}
/// |g| at the far end of the coax, from |g| measured at the near end.
pub fn gamma_at_load(a_db: f64, g_in: f64) -> f64 {
    js::min(0.999, g_in * m::pow10(a_db / 10.0))
}

/// `Math.round(x * 1e6) / 1e6`.
pub fn r6(x: f64) -> f64 {
    jsutil::round(x * 1e6) / 1e6
}
