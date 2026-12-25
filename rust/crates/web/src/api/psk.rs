//! PSK Reporter reception reports of our call, through the server (web/src/api/psk.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Receiver {
    pub call: String,
    pub grid: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub km: Option<f64>,
    pub bearing: Option<f64>,
    pub band: String,
    pub mode: String,
    pub freq: f64,
    pub snr: Option<f64>,
    pub best: Option<f64>,
    pub reports: i64,
    pub at: String,
    pub country: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PskBand {
    pub band: String,
    pub receivers: i64,
    pub best: Option<f64>,
    pub median: Option<f64>,
    pub farthest_km: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct From {
    pub grid: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Summary {
    pub receivers: i64,
    pub reports: i64,
    pub median: Option<f64>,
    pub best: Option<f64>,
    pub farthest_km: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PskView {
    pub enabled: bool,
    pub call: String,
    pub from: Option<From>,
    pub minutes: i64,
    pub ok_at: Option<String>,
    pub error: Option<String>,
    pub receivers: Vec<Receiver>,
    pub bands: Vec<PskBand>,
    pub summary: Summary,
}
pub async fn get_psk(minutes: i64, band: &str, mode: &str) -> ApiResult<PskView> {
    get(&format!(
        "/api/psk{}",
        query(&[
            ("minutes", minutes.to_string()),
            ("band", band.into()),
            ("mode", mode.into())
        ])
    ))
    .await
}
/// SNR as one blue scale, weak (light) to strong (dark): the map's dots and the legend.
pub const SNR_STEPS: [(i64, &str, &str); 5] = [
    (-99, "var(--snr-1)", "below -20"),
    (-20, "var(--snr-2)", "-20 to -15"),
    (-15, "var(--snr-3)", "-15 to -10"),
    (-10, "var(--snr-4)", "-10 to 0"),
    (0, "var(--snr-5)", "above 0"),
];
pub fn snr_color(snr: Option<f64>) -> &'static str {
    match snr {
        None => "var(--line-strong)",
        Some(s) => SNR_STEPS
            .iter()
            .rev()
            .find(|(lo, _, _)| s > *lo as f64 || *lo == -99)
            .map(|x| x.1)
            .unwrap_or("var(--line-strong)"),
    }
}
pub fn fmt_snr(s: Option<f64>) -> String {
    match s {
        None => "–".into(),
        Some(s) => format!("{}{} dB", if s > 0.0 { "+" } else { "" }, s),
    }
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Upload {
    pub on: bool,
    pub queued: i64,
    pub sent: i64,
    pub last_sent_at: Option<String>,
    pub last_error: Option<String>,
}
pub async fn get_upload() -> ApiResult<Upload> {
    get("/api/psk/upload").await
}
pub async fn set_upload(on: bool) -> ApiResult<Upload> {
    post("/api/psk/upload", &json!({ "on": on })).await
}

/// Spot our own signal on the DX cluster (once per band per 15 minutes). result: echo = the cluster showed it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SelfSpot {
    pub sent: String,
    /// echo | refused | quiet
    pub result: String,
    pub reply: Vec<String>,
}
pub async fn spot_me(freq: f64, mode: &str) -> ApiResult<SelfSpot> {
    post("/api/spots/self", &json!({ "freq": freq, "mode": mode })).await
}
