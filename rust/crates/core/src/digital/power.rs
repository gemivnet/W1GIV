//! A power to try, from how strongly stations have just reported us (`digital/power.ts`, without its queries).

use crate::jsutil::{self, Num, number_to_string};
use crate::v8math::log10;
use serde::Serialize;
use std::collections::HashMap;

/// `BOOST_BANDS` and `BOOST_MAX_W` of `boost.ts`.
pub const BOOST_BANDS: [&str; 7] = ["40M", "30M", "20M", "17M", "15M", "12M", "10M"];
pub const BOOST_MAX_W: f64 = 50.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerAdvice {
    pub watts: i64,
    pub why: String,
}

const STEPS: [f64; 9] = [5.0, 10.0, 15.0, 20.0, 30.0, 40.0, 50.0, 75.0, 100.0];
const DB: f64 = 0.84;
/// FT8 is lost near -21: at -18 and below a little fading is enough.
const WEAK: f64 = -18.0;
pub const SPAN_S: i64 = 45 * 60;
const MIN_RX: usize = 10;

/// The dB a change of power makes in a report.
pub fn gain(from: f64, to: f64) -> f64 {
    DB * 10.0 * log10(to / from)
}

fn db(n: f64) -> String {
    format!(
        "{}{} dB",
        if n > 0.0 { "+" } else { "" },
        number_to_string(jsutil::round(n))
    )
}

pub struct Ask<'a> {
    pub band: &'a str,
    pub watts: f64,
    pub cap: f64,
    pub target: Option<&'a str>,
    /// A mismatch: no more power.
    pub no_more: bool,
}

/// `reps`: the latest report of us from each receiver, as it would be at `watts`.
pub fn suggest(reps: &HashMap<String, f64>, o: &Ask) -> Option<PowerAdvice> {
    let (w, cap) = (o.watts, o.cap);
    if cap == 0.0 || w.is_nan() || w < 1.0 {
        return None;
    }
    let up = |ok: &dyn Fn(f64) -> bool| -> Option<f64> {
        if o.no_more {
            return None;
        }
        let above: Vec<f64> = STEPS
            .into_iter()
            .filter(|&x| x <= cap && x >= w * 1.5)
            .collect();
        above
            .iter()
            .copied()
            .find(|&x| ok(x))
            .or(above.last().copied())
    };
    let advice = |watts: f64, why: String| {
        Some(PowerAdvice {
            watts: watts as i64,
            why,
        })
    };
    let r = |x: f64| number_to_string(jsutil::round(x));
    let t = o
        .target
        .filter(|t| !t.is_empty())
        .and_then(|t| reps.get(&t.to_uppercase()).copied());
    let target = o.target.unwrap_or("");
    if let Some(t) = t.filter(|&t| t <= -15.0)
        && let Some(to) = up(&|x| t + gain(w, x) >= -11.0)
    {
        return advice(
            to,
            format!(
                "{target} hears you weakly, about {} at {} W. {} W would be about {}.",
                db(t),
                r(w),
                Num(to),
                db(t + gain(w, to))
            ),
        );
    }
    if reps.len() < MIN_RX {
        return None;
    }
    let size = reps.len();
    let weak =
        |x: f64| reps.values().filter(|&&v| v + gain(w, x) <= WEAK).count() as f64 / size as f64;
    let pc = |x: f64| {
        if x != 0.0 {
            format!("{}%", r(100.0 * x))
        } else {
            "none".into()
        }
    };
    let (b, here) = (o.band.to_lowercase(), weak(w));
    if here >= 0.25 {
        let to = up(&|x| weak(x) <= 0.12)?;
        return advice(
            to,
            format!(
                "{} of the {size} stations hearing you on {b} barely copy you. At {} W that would be about {}.",
                pc(here),
                Num(to),
                pc(weak(to))
            ),
        );
    }
    // a station that is weak, or the band, keeps the power it has; less only when it would hardly be missed
    if t.is_some_and(|t| t <= -10.0) {
        return None;
    }
    let to = STEPS
        .into_iter()
        .find(|&x| x >= 10.0 && x <= w / 1.5 && weak(x) <= super::js_max(0.1, here))?;
    let at = weak(to);
    advice(
        to,
        format!(
            "The {size} stations hearing you on {b} copy you well. At {} W {} would barely copy you.",
            Num(to),
            if at != 0.0 {
                format!("only about {}", pc(at))
            } else {
                "none".into()
            }
        ),
    )
}
