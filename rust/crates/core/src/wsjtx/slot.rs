//! Slot and deadline sums, signal widths and bands (`src/features/wsjtx.ts`, and `decodeAt` of `digital/strip.ts`).
//! Times are milliseconds since 1970 as JavaScript numbers.

use crate::jsutil;
use crate::qso::band_of_mhz;

/// Seconds per T/R period by mode, when WSJT-X does not say.
fn period_of(mode: &str) -> Option<f64> {
    Some(match mode {
        "FT8" | "MSK144" => 15.0,
        "FT4" => 7.5,
        "JT65" | "JT9" | "Q65" | "FST4" => 60.0,
        "WSPR" => 120.0,
        _ => return None,
    })
}

/// Width of a mode's signal above its Tx offset, in Hz, by submode where it matters.
pub fn signal_hz(mode: &str, sub_mode: &str, tr_period: Option<f64>) -> f64 {
    let m = mode.to_uppercase();
    let sub = if sub_mode.is_empty() { "A" } else { sub_mode }.to_uppercase();
    let step = sub
        .encode_utf16()
        .next()
        .map_or(0, |u| (i32::from(u) - 65).max(0));
    let times = |base: f64, max: i32| base * f64::from(1u32 << step.min(max));
    match m.as_str() {
        "FT8" => 50.0,
        "FT4" => 90.0,
        "WSPR" => 6.0,
        "JT65" => times(178.0, 2),
        "JT9" => times(16.0, 7),
        // Q65 bandwidth of submode A by T/R period; each later submode doubles it
        "Q65" => {
            let p = tr_period.unwrap_or(60.0);
            let a = match p {
                15.0 => 433.0,
                30.0 => 217.0,
                60.0 => 108.0,
                120.0 => 49.0,
                300.0 => 19.0,
                _ => 433.0,
            };
            times(a, 4)
        }
        "FST4" => 100.0,
        "MSK144" => 2400.0,
        _ => 2800.0,
    }
}

/// The RF span of WSJT-X's signal: dial + Tx offset up to the mode's width; MSK144 fills the passband around 1500 Hz.
pub fn tx_span(
    dial_hz: f64,
    tx_df: f64,
    mode: &str,
    sub_mode: &str,
    tr_period: Option<f64>,
) -> (f64, f64) {
    if mode.to_uppercase() == "MSK144" {
        return (dial_hz + 300.0, dial_hz + 2700.0);
    }
    let lo = dial_hz + tx_df;
    (lo, lo + signal_hz(mode, sub_mode, tr_period))
}

/// Seconds per T/R period. FT8, FT4 and WSPR are fixed (WSJT-X sends whole seconds, so FT4's 7.5 s would arrive as 7).
pub fn period_s(mode: &str, tr_period: Option<f64>) -> f64 {
    if matches!(mode, "FT8" | "FT4" | "WSPR") {
        return period_of(mode).unwrap_or(15.0);
    }
    match tr_period {
        Some(p) if p > 0.0 => p,
        _ => period_of(mode).unwrap_or(15.0),
    }
}

/// `/^\d{6}$/` as seconds of the day in ms.
fn utc_ms(utc: &str) -> Option<f64> {
    let b = utc.as_bytes();
    if b.len() != 6 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let two = |i: usize| f64::from(b[i] - b'0') * 10.0 + f64::from(b[i + 1] - b'0');
    Some((two(0) * 3600.0 + two(2) * 60.0 + two(4)) * 1000.0)
}

/// The time of a decode's "HHMMSS" seen at `now`: today's, or yesterday's when that is over a minute ahead. NaN when it
/// is not six digits.
pub fn decode_at(utc: &str, now: f64) -> f64 {
    let Some(ms) = utc_ms(utc) else {
        return f64::NAN;
    };
    let t = (now / 86_400_000.0).floor() * 86_400_000.0 + ms;
    if t > now + 60_000.0 {
        t - 86_400_000.0
    } else {
        t
    }
}

/// The last moment a page click can still answer a decode in the next period. Infinity when `utc` is not six digits.
pub fn answer_deadline(utc: &str, period_sec: f64, now: f64) -> f64 {
    if utc_ms(utc).is_none() {
        return f64::INFINITY;
    }
    let mut t = decode_at(utc, now);
    let p = period_sec * 1000.0;
    let rest = p % 1000.0;
    if rest != 0.0 && !rest.is_nan() {
        t = jsutil::round(t / p) * p; // FT4: WSJT-X sends whole seconds, so 7.5 s arrives as 7
    }
    // up to 1.5 s late on FT8 (FT4 0.75 s) is on time
    t + p + p * 0.1
}

/// Past this share of our slot an answer is too short to be decoded.
pub const TOO_LATE: f64 = 1.0 / 3.0;
/// Past this share WSJT-X will not start one.
pub const NO_START: f64 = 0.75;

/// A transmission that ends before this many seconds of its slot was stopped.
pub fn whole_by(ps: f64) -> f64 {
    if ps < 10.0 { 4.6 } else { 12.0 }
}

/// Seconds into the slot an answer to this decode goes out in; negative while it is their turn.
pub fn into_slot(utc: &str, period_sec: f64, now: f64) -> f64 {
    let p = period_sec * 1000.0;
    let x = now - (answer_deadline(utc, period_sec, now) - p * 0.1);
    ((((x + p) % (2.0 * p)) + 2.0 * p) % (2.0 * p) - p) / 1000.0
}

/// "20M" from a dial frequency in Hz; "" outside the bands.
pub fn band_of(hz: f64) -> String {
    let mhz = hz / 1e6;
    if !mhz.is_finite() {
        return String::new();
    }
    band_of_mhz(mhz).unwrap_or("").to_string()
}

fn pad2(x: f64) -> String {
    let s = jsutil::number_to_string(x);
    if s.len() < 2 { format!("0{s}") } else { s }
}

/// "HHMMSS" of a time of day in ms (WSJT-X's QTime).
pub fn hhmmss(ms: f64) -> String {
    format!(
        "{}{}{}",
        pad2((ms / 3_600_000.0).floor()),
        pad2((ms / 60_000.0).floor() % 60.0),
        pad2((ms / 1000.0).floor() % 60.0)
    )
}

/// The period our transmission starting at `now` belongs to, as decodes carry it; `pm` is the period in ms.
pub fn tx_period_utc(now: f64, pm: f64) -> String {
    let t = now % 86_400_000.0;
    hhmmss((t / pm).floor() * pm)
}
