//! Scanner client: /api/scanner (a scan runs on the server and steps the rig over rigctld). web/src/api/scanner.ts.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub group: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Level {
    pub db: f64,
    pub at: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Untunable {
    pub name: String,
    pub freq: f64,
    pub why: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScanState {
    pub id: i64,
    pub rig: i64,
    pub source: String,
    pub label: String,
    pub channels: Vec<Channel>,
    pub threshold: f64,
    pub dwell_ms: f64,
    pub hang_ms: f64,
    pub status: String,
    pub error: Option<String>,
    pub index: i64,
    pub current: Option<Channel>,
    pub level: Option<f64>,
    pub since: Option<String>,
    pub peak: Option<f64>,
    pub lockouts: Vec<f64>,
    pub levels: HashMap<String, Level>,
    pub steps: i64,
    pub hits: i64,
    pub started_at: String,
    pub untunable: Vec<Untunable>,
    pub tx: bool,
    pub note: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScanList {
    pub group: String,
    pub channels: i64,
    pub skipped: i64,
    pub lo: f64,
    pub hi: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScanHit {
    pub id: i64,
    pub at: String,
    pub rig: i64,
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub seconds: i64,
    pub peak: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScannerView {
    pub scan: Option<ScanState>,
    pub lists: Vec<ScanList>,
    pub hits: Vec<ScanHit>,
}
pub fn running(s: Option<&ScanState>) -> bool {
    s.map_or(false, |s| {
        matches!(s.status.as_str(), "scanning" | "holding" | "paused")
    })
}
pub async fn get_view() -> ApiResult<ScannerView> {
    get("/api/scanner").await
}
/// STARTS a scan: the server retunes the radio over rigctld and steps it (receive only).
pub async fn start(b: &Value) -> ApiResult<ScanState> {
    post("/api/scanner/start", b).await
}
pub async fn stop() -> ApiResult<ScanState> {
    post("/api/scanner/stop", &json!({})).await
}
pub async fn pause() -> ApiResult<ScanState> {
    post("/api/scanner/pause", &json!({})).await
}
pub async fn resume() -> ApiResult<ScanState> {
    post("/api/scanner/resume", &json!({})).await
}
pub async fn skip() -> ApiResult<ScanState> {
    post("/api/scanner/skip", &json!({})).await
}
pub async fn lockout() -> ApiResult<ScanState> {
    post("/api/scanner/lockout", &json!({})).await
}
pub async fn clear_lockouts() -> ApiResult<ScanState> {
    post("/api/scanner/lockout", &json!({ "clear": true })).await
}
pub async fn clear_hits() -> ApiResult<Value> {
    delete("/api/scanner/hits").await
}
