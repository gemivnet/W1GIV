//! The sums of the noise scan and of the Noise page (`src/features/noise.ts`).

use crate::jsutil::round;

pub const S9_DBM: f64 = -73.0;
pub const SCAN_MODE: &str = "PKTUSB";
pub const SCAN_PASSBAND: f64 = 3000.0;

/// HF amateur bands (US), Hz.
pub const HAM: [(&str, f64, f64); 10] = [
    ("160M", 1_800_000.0, 2_000_000.0),
    ("80M", 3_500_000.0, 4_000_000.0),
    ("60M", 5_330_000.0, 5_406_500.0),
    ("40M", 7_000_000.0, 7_300_000.0),
    ("30M", 10_100_000.0, 10_150_000.0),
    ("20M", 14_000_000.0, 14_350_000.0),
    ("17M", 18_068_000.0, 18_168_000.0),
    ("15M", 21_000_000.0, 21_450_000.0),
    ("12M", 24_890_000.0, 24_990_000.0),
    ("10M", 28_000_000.0, 29_700_000.0),
];

pub fn ham_band(hz: f64) -> Option<&'static str> {
    HAM.iter().find(|b| hz >= b.1 && hz <= b.2).map(|b| b.0)
}

/// ITU-R P.372 man-made noise: (key, label, c, d).
pub const P372: [(&str, &str, f64, f64); 4] = [
    ("city", "City", 76.8, 27.7),
    ("residential", "Residential", 72.5, 27.7),
    ("rural", "Rural", 67.2, 27.7),
    ("quiet", "Quiet rural", 53.6, 28.6),
];

pub fn ref_db(c: f64, d: f64, hz: f64, bw: f64) -> f64 {
    let fa = c - d * libm::log10(hz / 1e6);
    round((-174.0 + 10.0 * libm::log10(bw) + fa - S9_DBM) * 10.0) / 10.0
}

/// The frequencies a full scan visits.
pub fn scan_plan() -> Vec<f64> {
    let (from, to, in_band, between) = (1_800_000.0, 30_000_000.0, 10_000.0, 25_000.0);
    let mut out = vec![];
    let mut f: f64 = from;
    while f <= to {
        out.push(f);
        let mut next = f + if ham_band(f).is_some() {
            in_band
        } else {
            between
        };
        if let Some(edge) = HAM.iter().find(|b| b.1 > f && b.1 < next) {
            next = edge.1;
        }
        f = next;
    }
    out
}

/// Nearest-rank percentile (p from 0 to 100).
pub fn pct(xs: &[f64], p: f64) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let i = ((p / 100.0) * s.len() as f64).ceil() - 1.0;
    Some(s[(i.max(0.0) as usize).min(s.len() - 1)])
}

/// A digital mode's period and the quiet end of it, ms: (period, from, to).
pub fn quiet_gap(mode: &str) -> Option<(i64, i64, i64)> {
    match mode {
        "FT8" => Some((15_000, 13_850, 14_750)),
        "FT4" => Some((7_500, 6_300, 7_250)),
        _ => None,
    }
}

/// The floor in steps of `width` Hz: (from, to, floor).
pub fn segments(points: &[(f64, f64)], width: f64) -> Vec<(f64, f64, f64)> {
    let mut by: std::collections::BTreeMap<i64, Vec<f64>> = Default::default();
    for (hz, db) in points {
        by.entry((hz / width).floor() as i64).or_default().push(*db);
    }
    by.into_iter()
        .map(|(k, xs)| {
            (
                k as f64 * width,
                (k + 1) as f64 * width,
                pct(&xs, 25.0).unwrap_or(0.0),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_and_percentiles() {
        let p = scan_plan();
        assert_eq!(
            (p[0], p[1], *p.last().unwrap() <= 30e6),
            (1.8e6, 1.81e6, true)
        );
        assert!(p.contains(&3.5e6) && p.contains(&5.33e6));
        assert_eq!(pct(&[3.0, 1.0, 2.0, 4.0], 25.0), Some(1.0));
        assert_eq!(pct(&[], 50.0), None);
    }
}
