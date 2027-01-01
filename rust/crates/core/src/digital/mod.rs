//! The pure sums behind the Digital page's advice (`src/features/digital/` in TypeScript): what a message says, who
//! to call, the learned chance of an answer, who hears us, how a try went and a power to try. The SQL that feeds them
//! is in the server (`server/src/digital/`). Numbers come out equal to the TypeScript's to the last digit.

pub mod chance;
pub mod forest;
pub mod hears;
pub mod messages;
pub mod power;
pub mod rank;
pub mod strip;
pub mod tries;

use crate::jsutil;

/// JavaScript's `\s`.
fn space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `s.trim().split(/\s+/)`: one empty word for a text with none.
pub fn words(s: &str) -> Vec<&str> {
    let t = jsutil::trim(s);
    let w: Vec<&str> = t.split(space).filter(|w| !w.is_empty()).collect();
    if w.is_empty() { vec![""] } else { w }
}

/// `/^[A-R]{2}\d{2}$/`.
pub fn grid4(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 4
        && (b'A'..=b'R').contains(&b[0])
        && (b'A'..=b'R').contains(&b[1])
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
}

/// `new Date(ms).toISOString().replace(/\.\d+Z/, 'Z')`.
pub fn iso_seconds(ms: i64) -> String {
    let s = crate::log::iso_from_ms(ms);
    match s.rfind('.') {
        Some(i) if s.ends_with('Z') => format!("{}Z", &s[..i]),
        _ => s,
    }
}

/// `Math.max` (NaN wins, unlike `f64::max`).
pub fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `Math.min`.
pub fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}
