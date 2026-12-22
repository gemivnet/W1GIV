//! Callsign lookup (QRZ, local FCC data, callook.info, cty) from src/features/lookup.ts (web/src/api/lookup.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QslPrefs {
    pub lotw: Option<bool>,
    pub eqsl: Option<bool>,
    pub paper: Option<bool>,
    pub manager: Option<String>,
    pub note: Option<String>,
    pub attn: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Lookup {
    pub call: String,
    pub found: bool,
    pub name: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub grid: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub dxcc: Option<i64>,
    pub entity: Option<String>,
    pub utc_offset: Option<f64>,
    pub qsl: QslPrefs,
    pub from: BTreeMap<String, String>,
    pub street: Option<String>,
    pub zip: Option<String>,
    pub county: Option<String>,
    pub license_class: Option<String>,
    pub license_status: Option<String>,
    pub granted: Option<String>,
    pub expires: Option<String>,
    pub previous_call: Option<String>,
    pub cqz: Option<i64>,
    pub ituz: Option<i64>,
    pub continent: Option<String>,
    pub home_call: Option<String>,
    pub notes: BTreeMap<String, String>,
    pub sources: Vec<SourceStatus>,
    pub qrz_url: String,
    pub address: Option<Address>,
    pub attn: Option<String>,
    pub email: Option<String>,
    pub web: Option<String>,
    pub photo: Option<String>,
    pub iota: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SourceStatus {
    pub source: String,
    pub status: String,
    pub detail: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Address {
    pub lines: Vec<String>,
}
pub fn source_label(s: &str) -> String {
    match s {
        "qrz" => "QRZ",
        "fcc" => "FCC license data",
        "callook" => "callook.info",
        "cty" => "cty country file",
        o => o,
    }
    .to_string()
}
pub async fn lookup(call: &str) -> ApiResult<Lookup> {
    get(&format!("/api/lookup/{}", enc(&call.trim().to_uppercase()))).await
}

/// The QSL line of a lookup card: "LoTW, eQSL, paper direct", or None when the lookup says nothing about QSLs.
pub fn qsl_line(q: &QslPrefs) -> Option<String> {
    let mut parts: Vec<String> = vec![];
    if q.paper == Some(false) {
        parts.push("No paper cards".into());
    }
    if q.lotw == Some(true) {
        parts.push("LoTW".into());
    }
    if q.eqsl == Some(true) {
        parts.push("eQSL".into());
    }
    let mgr = q.manager.clone().filter(|m| !m.is_empty());
    if q.paper == Some(true) {
        parts.push(match &mgr {
            Some(m) => format!("paper via {m}"),
            None => "paper direct".into(),
        });
    } else if let Some(m) = &mgr {
        parts.push(format!("via {m}"));
    }
    if let Some(n) = q.note.as_ref().filter(|n| !n.is_empty()) {
        parts.push(format!(
            "\"{}\"",
            if n.chars().count() > 80 {
                format!("{}…", n.chars().take(78).collect::<String>())
            } else {
                n.clone()
            }
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}
/// Their local time from a UTC offset in hours: "14:05 (UTC+1)".
pub fn local_time(offset: f64) -> String {
    let t = js_sys::Date::new(&(crate::util::now_ms() + offset * 3_600_000.0).into());
    let sign = if offset < 0.0 { '-' } else { '+' };
    let a = offset.abs();
    let off = if a.fract() == 0.0 {
        format!("{}", a as i64)
    } else {
        format!(
            "{}:{:02}",
            a.floor() as i64,
            ((a % 1.0) * 60.0).round() as i64
        )
    };
    format!(
        "{:02}:{:02} (UTC{sign}{off})",
        t.get_utc_hours(),
        t.get_utc_minutes()
    )
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Cty {
    pub call: String,
    pub dxcc: i64,
    pub entity: String,
    pub lat: f64,
    pub lon: f64,
}
pub async fn dxcc_resolve(call: &str) -> ApiResult<Cty> {
    get(&format!("/api/dxcc/{}", enc(&call.trim().to_uppercase()))).await
}
