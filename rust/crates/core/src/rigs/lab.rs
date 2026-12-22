//! Touchstone .s1p sweeps (`parseS1p` of `src/features/rigs/lab.ts`).

use super::is_space;
use crate::jsutil;
use regex::Regex;
use std::sync::LazyLock;

/// V8's `Math.hypot` of two numbers (scaled, with the sum compensated), so a point is the same to the last bit.
fn hypot(a: f64, b: f64) -> f64 {
    let (a, b) = (a.abs(), b.abs());
    let max = a.max(b);
    if max.is_infinite() {
        return max;
    }
    if max == 0.0 {
        return 0.0;
    }
    let (mut sum, mut comp) = (0.0f64, 0.0f64);
    for x in [a, b] {
        let n = x / max;
        let summand = n * n - comp;
        let prelim = sum + summand;
        comp = (prelim - sum) - summand;
        sum = prelim;
    }
    sum.sqrt() * max
}

fn round(v: f64, d: i32) -> f64 {
    let k = 10f64.powi(d);
    jsutil::round(v * k) / k
}

/// [MHz, SWR] points, thinned to at most `max`; the lowest SWR point always stays.
pub fn parse_s1p(text: &str, max: usize) -> Vec<(f64, f64)> {
    let mut unit = 1e3;
    let mut fmt = "MA";
    let mut out: Vec<(f64, f64)> = vec![];
    for raw in text.split('\n') {
        let line = jsutil::trim(raw.split('!').next().unwrap_or(""));
        if line.is_empty() {
            continue;
        }
        if let Some(opts) = line.strip_prefix('#') {
            for w in jsutil::trim(opts).to_uppercase().split(is_space) {
                match w {
                    "HZ" => unit = 1e-6,
                    "KHZ" => unit = 1e-3,
                    "MHZ" => unit = 1.0,
                    "GHZ" => unit = 1e3,
                    "RI" => fmt = "RI",
                    "MA" => fmt = "MA",
                    "DB" => fmt = "DB",
                    _ => {}
                }
            }
            continue;
        }
        let mut n = line
            .split(is_space)
            .filter(|w| !w.is_empty())
            .map(jsutil::number);
        let (Some(f), Some(a), Some(b)) = (n.next(), n.next(), n.next()) else {
            continue;
        };
        if !(f.is_finite() && a.is_finite() && b.is_finite()) {
            continue;
        }
        let g = match fmt {
            "RI" => hypot(a, b),
            "DB" => 10f64.powf(a / 20.0),
            _ => a,
        }
        .min(0.999);
        out.push((round(f * unit, 6), round((1.0 + g) / (1.0 - g), 3)));
    }
    let step = out.len().div_ceil(max).max(1);
    let mut low = 0;
    for i in 1..out.len() {
        if out[i].1 < out[low].1 {
            low = i;
        }
    }
    let last = out.len().saturating_sub(1);
    out.into_iter()
        .enumerate()
        .filter(|(i, _)| i % step == 0 || *i == last || *i == low)
        .map(|(_, p)| p)
        .collect()
}

/// The default label of a sweep: `new Date(taken).toLocaleDateString('en-US', { month: 'short', day: '2-digit',
/// timeZone: 'UTC' })`, for a date or a date-time with its zone. None for every other text `taken` may hold, which
/// JavaScript's date reader takes in ways this does not copy (local time, days past the end of a month).
pub fn day_label(taken: &str) -> Option<String> {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})(T([01][0-9]|2[0-3]):[0-5][0-9](:[0-5][0-9](\.[0-9]{1,3})?)?(Z|[+-]([01][0-9]|2[0-3]):[0-5][0-9]))?$")
            .unwrap()
    });
    let c = R.captures(taken)?;
    let y: i32 = c[1].parse().ok()?;
    let d = chrono::NaiveDate::from_ymd_opt(y, c[2].parse().ok()?, c[3].parse().ok()?)?;
    if y < 1000 {
        return None;
    }
    let mut at = d;
    if let Some(zone) = c.get(8).map(|m| m.as_str()).filter(|z| *z != "Z") {
        let h: i64 = zone[1..3].parse().ok()?;
        let m: i64 = zone[4..6].parse().ok()?;
        let off = (h * 60 + m) * if zone.starts_with('-') { -1 } else { 1 };
        let hm = c.get(4)?.as_str();
        let local = hm[1..3].parse::<i64>().ok()? * 60 + hm[4..6].parse::<i64>().ok()?;
        let shift = (local - off).div_euclid(1440);
        at = d.checked_add_signed(chrono::TimeDelta::days(shift))?;
    }
    Some(at.format("%b %d").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dip_survives_thinning() {
        let mut t = String::from("# MHZ S MA R 50\n");
        for i in 0..1000 {
            t += &format!(
                "{} {} 0\n",
                14.0 + i as f64 / 1000.0,
                if i == 7 { 0.0 } else { 0.5 }
            );
        }
        let p = parse_s1p(&t, 201);
        assert!(p.len() <= 203);
        assert!(p.contains(&(14.007, 1.0)));
    }
}
