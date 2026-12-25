//! A checked Configure request from the page (`configureFrom`), from the JSON body's values as JavaScript reads them.

use super::types::{Status, WConfigure};
use crate::jsutil;
use crate::log::js_string;
use crate::rigs::js_number;
use serde_json::{Map, Value};

/// Modes WSJT-X switches to on a Configure message (its own names).
pub const WSJTX_MODES: [&str; 8] = ["FT8", "FT4", "WSPR", "JT65", "JT9", "Q65", "FST4", "MSK144"];

/// Submodes WSJT-X knows per mode.
pub fn submodes(mode: &str) -> &'static [&'static str] {
    match mode {
        "Q65" => &["A", "B", "C", "D", "E"],
        "JT65" => &["A", "B", "C"],
        "JT9" => &["A", "B", "C", "D", "E", "F", "G", "H"],
        "JT4" => &["A", "B", "C", "D", "E", "F", "G"],
        _ => &[],
    }
}

/// T/R periods (s) a mode can be switched to; the others have a fixed period.
pub fn tr_periods(mode: &str) -> &'static [u32] {
    match mode {
        "Q65" => &[15, 30, 60, 120, 300],
        "FST4" => &[15, 30, 60, 120, 300, 900, 1800],
        "FST4W" => &[120, 300, 900, 1800],
        "MSK144" => &[5, 10, 15, 30],
        _ => &[],
    }
}

const TOLERANCES: [f64; 10] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0];

fn is_call(c: &str) -> bool {
    (3..=13).contains(&c.len())
        && c.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
}

/// `/^[A-R]{2}\d{2}([A-X]{2})?$/i`.
pub fn is_locator(g: &str) -> bool {
    let b = g.as_bytes();
    let field = |c: &u8| (b'A'..=b'R').contains(&c.to_ascii_uppercase());
    let sub = |c: &u8| (b'A'..=b'X').contains(&c.to_ascii_uppercase());
    (b.len() == 4 || b.len() == 6)
        && b[..2].iter().all(field)
        && b[2..4].iter().all(u8::is_ascii_digit)
        && b[4..].iter().all(sub)
}

/// A grid as WSJT-X takes it: `FN42ab`.
pub fn format_locator(g: &str) -> String {
    format!(
        "{}{}",
        jsutil::slice16(g, 0, 4).to_uppercase(),
        jsutil::slice16(g, 4, usize::MAX).to_lowercase()
    )
}

/// What to send, or why the request is refused (HTTP 422).
pub fn configure_from(b: &Map<String, Value>, st: Option<&Status>) -> Result<WConfigure, String> {
    let mut out = WConfigure {
        fast_mode: Some(st.is_some_and(|s| s.fast_mode)),
        ..WConfigure::default()
    };
    if let Some(v) = b.get("mode") {
        let mode = js_string(v).to_uppercase();
        if !WSJTX_MODES.contains(&mode.as_str()) {
            return Err(format!("mode must be one of {}", WSJTX_MODES.join(", ")));
        }
        out.mode = Some(mode);
    }
    let m = out
        .mode
        .clone()
        .or_else(|| st.map(|s| s.mode.clone()))
        .unwrap_or_default();
    if let Some(v) = b.get("submode") {
        let sm = js_string(v).to_uppercase();
        if !submodes(&m).contains(&sm.as_str()) {
            return Err(format!("{m} has no submode {sm}"));
        }
        out.submode = Some(sm);
    }
    if let Some(v) = b.get("trPeriod") {
        let p = js_number(v);
        if !tr_periods(&m).iter().any(|&x| f64::from(x) == p) {
            let list = tr_periods(&m)
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let list = if list.is_empty() {
                "none (fixed)".to_string()
            } else {
                list
            };
            return Err(format!("{m} T/R period must be one of {list}"));
        }
        out.tr_period = Some(p);
    }
    if let Some(v) = b.get("rxDf") {
        let df = js_number(v);
        if !(df.is_finite() && df.fract() == 0.0 && (100.0..=5000.0).contains(&df)) {
            return Err("Rx offset must be 100 to 5000 Hz".into());
        }
        out.rx_df = Some(df);
    }
    if let Some(v) = b.get("freqTolerance") {
        let t = js_number(v);
        if !TOLERANCES.contains(&t) {
            return Err(
                "frequency tolerance must be 1, 2, 5, 10, 20, 50, 100, 200, 500 or 1000 Hz".into(),
            );
        }
        out.freq_tolerance = Some(t);
    }
    if let Some(v) = b.get("fastMode") {
        out.fast_mode = Some(v == &Value::Bool(true));
    }
    if let Some(v) = b.get("dxCall") {
        let s = js_string(v);
        let dc = jsutil::trim(&s).to_uppercase();
        if !dc.is_empty() && !is_call(&dc) {
            return Err("not a callsign".into());
        }
        out.dx_call = Some(dc);
    }
    if let Some(v) = b.get("dxGrid") {
        let s = js_string(v);
        let g = jsutil::trim(&s);
        if !g.is_empty() && !is_locator(g) {
            return Err("grid must be 4 or 6 characters".into());
        }
        out.dx_grid = Some(if g.is_empty() {
            String::new()
        } else {
            format_locator(g)
        });
    }
    if let Some(v) = b.get("generate") {
        out.generate = Some(v == &Value::Bool(true));
    }
    let nothing = out
        == WConfigure {
            fast_mode: out.fast_mode,
            ..WConfigure::default()
        };
    if nothing && !b.contains_key("fastMode") {
        return Err("send something to change: mode, submode, trPeriod, rxDf, freqTolerance, fastMode, dxCall, dxGrid, generate".into());
    }
    Ok(out)
}
