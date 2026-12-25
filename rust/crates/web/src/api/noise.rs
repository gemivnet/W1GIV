//! Noise client: /api/noise (src/features/noise.ts). Scans of all HF the operator starts, and the log the server keeps
//! while WSJT-X runs FT8 or FT4. Levels are the radio's S-meter in dB relative to S9. web/src/api/noise.ts.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Restore {
    pub ok: bool,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Before {
    pub freq: f64,
    pub mode: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScanState {
    pub id: i64,
    pub rig: i64,
    pub status: String,
    pub started: String,
    pub total: i64,
    pub done: i64,
    pub hz: Option<f64>,
    pub db: Option<f64>,
    pub error: Option<String>,
    /// "tx", "unknown" or false
    pub tx: Value,
    pub before: Option<Before>,
    pub restore: Option<Restore>,
    pub kind: Option<String>,
    pub label: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScanRow {
    pub id: i64,
    pub started: String,
    pub finished: Option<String>,
    pub status: String,
    pub total: i64,
    pub done: i64,
    pub mode: String,
    pub passband: f64,
    pub agc: Option<String>,
    pub nb: Option<String>,
    pub preamp_before: Option<f64>,
    pub att_before: Option<f64>,
    pub error: Option<String>,
    pub tuner_before: Option<String>,
    pub bypassed: Option<bool>,
    pub kind: Option<String>,
    pub label: Option<String>,
    pub restore: Option<Restore>,
    // quick checks
    pub spots: Vec<CheckSpot>,
    pub above: Option<f64>,
    pub share: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CheckSpot {
    pub hz: f64,
    pub db: f64,
    pub above: f64,
    pub share: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Refs {
    pub city: f64,
    pub residential: f64,
    pub rural: f64,
    pub quiet: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BandFloor {
    pub band: String,
    pub from: f64,
    pub to: f64,
    pub n: i64,
    pub floor: Option<f64>,
    pub median: Option<f64>,
    pub refs: Refs,
    pub audio_floor: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Point {
    pub hz: f64,
    pub db: f64,
    pub audio: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Segment {
    pub from: f64,
    pub to: f64,
    pub floor: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AudioSegs {
    pub n: i64,
    pub segments: Vec<Segment>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScanDetail {
    pub scan: ScanRow,
    pub points: Vec<Point>,
    pub bands: Vec<BandFloor>,
    pub segments: Vec<Segment>,
    pub audio: Option<AudioSegs>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AudioPoint {
    pub t: f64,
    pub db: f64,
    pub tx: bool,
    pub clipped: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AudioLive {
    pub helper: String,
    pub device: Option<String>,
    pub error: Option<String>,
    pub last_at: Option<String>,
    pub now: Option<f64>,
    pub series: Vec<AudioPoint>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LogSetup {
    pub id: i64,
    pub name: String,
    pub n: i64,
    pub median: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LogBand {
    pub band: String,
    pub n: i64,
    pub median: Option<f64>,
    pub audio: Option<f64>,
    pub refs: Refs,
    pub setups: Vec<LogSetup>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LogPoint {
    pub at: f64,
    pub db: f64,
    pub preamp: Option<f64>,
    pub att: Option<f64>,
    pub setup: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Log {
    pub days: i64,
    pub count: i64,
    pub skipped: i64,
    pub bands: Vec<LogBand>,
    pub series: Option<Vec<LogPoint>>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QuickRefs {
    pub quiet: i64,
    pub loud: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QuickSpot {
    pub hz: f64,
    pub quiet: f64,
    pub loud: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QuickView {
    pub references: Option<QuickRefs>,
    pub spots: Vec<QuickSpot>,
    pub checks: Vec<ScanRow>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NoiseView {
    pub quick: Option<QuickView>,
    pub scan: Option<ScanState>,
    pub scans: Vec<ScanRow>,
    pub steps: f64,
    pub log: Log,
}
pub async fn get_view(band: &str, days: i64) -> ApiResult<NoiseView> {
    get(&format!(
        "/api/noise?days={days}{}",
        if band.is_empty() {
            String::new()
        } else {
            format!("&band={}", enc(band))
        }
    ))
    .await
}
pub async fn scan(id: i64) -> ApiResult<ScanDetail> {
    get(&format!("/api/noise/scans/{id}")).await
}
/// STARTS an HF scan: the server steps the radio from 1.8 to 30 MHz, receive only, and puts it back.
pub async fn start() -> ApiResult<ScanState> {
    post("/api/noise/scan", &json!({})).await
}
pub async fn stop() -> ApiResult<ScanState> {
    post("/api/noise/scan/stop", &json!({})).await
}
/// STARTS a quick check: the hot spots read again (receive only), WSJT-X transmit is held meanwhile.
pub async fn quick(label: &str) -> ApiResult<ScanState> {
    post("/api/noise/quick", &json!({ "label": label })).await
}
pub async fn live(minutes: i64) -> ApiResult<AudioLive> {
    get(&format!("/api/noise/audio?minutes={minutes}")).await
}
pub async fn remove(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/noise/scans/{id}")).await
}
/// dB relative to S9 as an S-meter reading: S9+12, S6.5. Six dB per S-unit, the usual convention.
pub fn s_meter(db: f64) -> String {
    if db >= 0.0 {
        return if db < 0.5 {
            "S9".into()
        } else {
            format!("S9+{}", db.round())
        };
    }
    let s = 9.0 + db / 6.0;
    if s < 0.05 {
        "S0".into()
    } else {
        format!("S{s:.1}")
    }
}
/// An estimate of the power at the receiver, taking S9 as -73 dBm.
pub fn dbm(db: f64) -> i64 {
    (-73.0 + db).round() as i64
}
#[allow(unused)]
fn _k(_: HashMap<String, String>) {}
