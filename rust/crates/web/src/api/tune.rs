//! The SWR checks (web/src/tunechecks.ts and the calls of web/src/screens/Tune.tsx). `check`, `press_tuner` and
//! `set_auto` can make the radio transmit; the server (src/features/tune.ts) puts frequency, mode and power back and always unkeys.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Point {
    pub freq: f64,
    pub swr: Option<f64>,
    pub fwd: Option<f64>,
    pub alc: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CheckResult {
    pub at: String,
    pub band: String,
    pub mode: String,
    pub watts: f64,
    pub points: Vec<Point>,
    pub warnings: Vec<String>,
}
/// The last SWR check per band; only checks (the same list on the server could hold a setting).
pub async fn load_tune() -> ApiResult<BTreeMap<String, CheckResult>> {
    let r: BTreeMap<String, Value> = get("/api/tune").await?;
    Ok(r.into_iter()
        .filter(|(_, v)| {
            v.get("points")
                .and_then(|p| p.as_array())
                .map_or(false, |a| !a.is_empty())
        })
        .filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?)))
        .collect())
}
/// A tune point's SWR, only when RF went out (1 W or more forward, or a rig that cannot read forward power).
pub fn tune_swr(p: &Point) -> Option<f64> {
    match p.swr {
        None => None,
        Some(s) => match p.fwd {
            Some(f) if f < 1.0 => None,
            _ => Some(s),
        },
    }
}
pub fn same_band(a: &str, b: &str) -> bool {
    a.trim().to_uppercase() == b.trim().to_uppercase()
}
pub fn swr_tone(s: Option<f64>) -> &'static str {
    match s {
        None => "ss-tag ss-warn",
        Some(s) if s >= 3.0 => "ss-tag ss-bad",
        Some(s) if s >= 2.0 => "ss-tag ss-warn",
        _ => "ss-tag ss-good",
    }
}
fn js(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
/// A check as a chip: "1.32", "1.10 to 2.40", or that no SWR was read.
pub fn tune_words(r: &CheckResult) -> (String, &'static str) {
    let s: Vec<f64> = r.points.iter().filter_map(tune_swr).collect();
    let lo = s.iter().cloned().reduce(f64::min);
    let hi = s.iter().cloned().reduce(f64::max);
    let text = match (lo, hi) {
        (Some(l), Some(h)) => {
            if l == h {
                format!("{l:.2}")
            } else {
                format!("{l:.2} to {h:.2}")
            }
        }
        _ => format!(
            "No reading ({} W out)",
            js(r.points.first().and_then(|p| p.fwd).unwrap_or(0.0))
        ),
    };
    (text, swr_tone(hi))
}
/// KEYS a short carrier and reads SWR (POST /api/tune). A 403 gets React's plain explanation.
pub async fn check(body: &Value) -> Result<CheckResult, String> {
    post::<CheckResult>("/api/tune", body).await.map_err(|e| if e.status == 403 { "Refused (403): this browser reached the server through an address that may not send commands.".into() } else { e.message })
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Tuned {
    pub swr: Option<f64>,
    pub fwd: Option<f64>,
    pub keyed: bool,
    pub warnings: Vec<String>,
}
/// Presses the radio's own TUNE button (POST /api/tune/tuner): the radio transmits while the tuner matches.
pub async fn press_tuner() -> Result<Tuned, String> {
    let r = request_raw("POST", "/api/tune/tuner", None)
        .await
        .map_err(|e| e.message)?;
    decode_pub(&r).map_err(|e| e.message)
}
pub async fn auto_get() -> ApiResult<bool> {
    let v: Value = get("/api/tune/auto").await?;
    Ok(v["on"].as_bool().unwrap_or(false))
}
/// Whether a band change tunes by itself (POST /api/tune/auto {on}); the server decides what that sends.
pub async fn auto_set(on: bool) -> ApiResult<Value> {
    post("/api/tune/auto", &json!({ "on": on })).await
}
