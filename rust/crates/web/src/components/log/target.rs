//! "Work this station": another page opens Operate with /?call=&freq=&mode=&grid=. Here it becomes a call for the log
//! form and a place to tune to. Nothing tunes by itself (web/src/components/log/target.ts).
use crate::api::rigs::{mode_family, spot_tune};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuneTo {
    pub mhz: f64,
    pub mode: Option<String>,
    pub label: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub call: String,
    pub grid: String,
    pub tune: Option<TuneTo>,
    /// FT8, RTTY: which data mode.
    pub data: Option<String>,
}

/// A frequency from a link (MHz) as kHz; None when it is not one.
pub fn link_khz(text: &str) -> Option<f64> {
    let t = text.trim();
    let v: f64 = t.replace(',', ".").parse().ok()?;
    if t.is_empty() || !v.is_finite() || v <= 0.0 {
        return None;
    }
    Some((v * 1e6).round() / 1e3)
}

/// hamlib mode names to the panel's buttons.
pub fn from_hamlib(m: Option<&str>) -> Option<&'static str> {
    let m = m.filter(|m| !m.is_empty())?;
    Some(if m == "USB" {
        "USB"
    } else if m == "LSB" {
        "LSB"
    } else if m == "AM" {
        "AM"
    } else if m.starts_with("CW") {
        "CW"
    } else if m.contains("FM") {
        "FM"
    } else if m.starts_with("PKT") || m.starts_with("RTTY") {
        "DATA"
    } else {
        return None;
    })
}

/// Where a call on a frequency (kHz) is worked.
pub fn target_of(call: &str, khz: Option<f64>, mode: &str, grid: &str) -> Target {
    let m = mode.trim().to_uppercase();
    let fam = mode_family(&m);
    let mut t = Target {
        call: call
            .trim()
            .to_uppercase()
            .chars()
            .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '/')
            .take(20)
            .collect(),
        grid: grid.trim().chars().take(8).collect(),
        ..Default::default()
    };
    if fam == "DATA" {
        t.data = Some(m.clone());
    }
    if let Some(khz) = khz {
        let at = spot_tune(khz, &m);
        // a link that names the sideband means it (a satellite, 20 m LSB); 60 m and bare SSB follow the rules
        let side = if (m == "USB" || m == "LSB") && !(khz >= 5250.0 && khz <= 5450.0) {
            Some(m.as_str())
        } else {
            None
        };
        let key = side.or_else(|| from_hamlib(at.mode));
        let mhz = at.freq as f64 / 1e6;
        let digits = if at.freq % 1000 != 0 { 4 } else { 3 };
        let word = key.map(|k| {
            format!(
                " {}",
                if fam == "DATA" && m != "DATA" {
                    m.as_str()
                } else {
                    k
                }
            )
        });
        t.tune = Some(TuneTo {
            mhz,
            mode: key.map(String::from),
            label: format!("{mhz:.digits$}{}", word.unwrap_or_default()),
        });
    }
    t
}

/// The target in Operate's own URL (`search` is the query without the ?), or None when there is none.
pub fn target_from(search: &str) -> Option<Target> {
    let q = web_sys::UrlSearchParams::new_with_str(search).ok()?;
    let g = |k: &str| q.get(k).unwrap_or_default();
    if g("call").is_empty() && g("freq").is_empty() {
        return None;
    }
    Some(target_of(
        &g("call"),
        link_khz(&g("freq")),
        &g("mode"),
        &g("grid"),
    ))
}
