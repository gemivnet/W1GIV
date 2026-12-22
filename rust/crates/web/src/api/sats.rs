//! Client for src/features/sats.ts: amateur satellite passes (CelesTrak elements, SGP4), transmitters (SatNOGS DB) and
//! Doppler from the range rate (web/src/api/sats.ts).
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TrackPoint {
    pub t: String,
    pub az: f64,
    pub el: f64,
    pub rr: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SatPass {
    pub id: String,
    pub norad: i64,
    pub sat: String,
    pub name: String,
    pub kind: String,
    pub mode: String,
    pub active: bool,
    pub aos: String,
    pub los: String,
    pub tca: String,
    pub max_el: f64,
    pub aos_az: f64,
    pub los_az: f64,
    pub max_az: f64,
    pub duration_s: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LinkInfo {
    pub hz: f64,
    pub low_hz: Option<f64>,
    pub high_hz: Option<f64>,
    pub mode: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Voice {
    pub description: String,
    pub uplink: Option<LinkInfo>,
    pub downlink: Option<LinkInfo>,
    pub invert: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SatInfo {
    pub norad: i64,
    pub sat: String,
    pub name: String,
    pub epoch: String,
    pub kind: String,
    pub mode: String,
    pub transmitters: i64,
    pub active: bool,
    pub primary: Option<Voice>,
    pub also: Vec<Voice>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PassesReply {
    pub tle_updated: Option<String>,
    pub tx_updated: Option<String>,
    pub error: Option<String>,
    pub grid: Option<String>,
    pub passes: Vec<SatPass>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SatsReply {
    pub tle_updated: Option<String>,
    pub tx_updated: Option<String>,
    pub error: Option<String>,
    pub grid: Option<String>,
    pub sats: Vec<SatInfo>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PassTrack {
    pub id: String,
    pub track: Vec<TrackPoint>,
}

/// The next pass (in progress or upcoming) at or above `min_el` degrees of the given kinds, of a satellite on the curated
/// active list; None when there is none in the next 24 hours (sats.ts nextPass).
pub async fn next_pass(min_el: i64, kinds: &[&str]) -> ApiResult<Option<SatPass>> {
    let mut q = format!("minEl={min_el}");
    if !kinds.is_empty() {
        q += &format!("&kinds={}", enc(&kinds.join(",")));
    }
    let v: Value = get(&format!("/api/sats/next?{q}")).await?;
    Ok(v.get("pass")
        .filter(|p| !p.is_null())
        .and_then(|p| serde_json::from_value(p.clone()).ok()))
}
pub async fn list() -> ApiResult<SatsReply> {
    get("/api/sats").await
}
/// Without the path points, which are 90% of the size.
pub async fn passes(hours: i64, min_el: i64) -> ApiResult<PassesReply> {
    get(&format!(
        "/api/sats/passes?hours={hours}&minEl={min_el}&track=0"
    ))
    .await
}
pub async fn track_path(norad: i64, aos: &str) -> ApiResult<PassTrack> {
    get(&format!(
        "/api/sats/passes/track?norad={norad}&aos={}",
        enc(aos)
    ))
    .await
}

/// Seconds as "in 19 min 18 s", "in 2 h 05 min" or "in 40 s".
pub fn countdown(s: i64) -> String {
    if s >= 3600 {
        format!("in {} h {:02} min", s / 3600, (s / 60) % 60)
    } else if s >= 60 {
        format!("in {} min {} s", s / 60, s % 60)
    } else {
        format!("in {s} s")
    }
}
/// Speed of light, km/s.
const C: f64 = 299_792.458;
/// Doppler-corrected frequency: what you hear for a downlink, what to transmit so the satellite hears the nominal uplink.
pub fn doppler(hz: f64, range_rate: f64, up: bool) -> f64 {
    if !up {
        hz * (1.0 - range_rate / C)
    } else {
        hz / (1.0 - range_rate / C)
    }
}
/// Range rate (km/s) at time t, interpolated along the pass track; clamped to the ends outside the pass. `rate` is the
/// change in range rate per second, km/s squared, used for how fast the Doppler moves.
pub fn range_rate_at(tr: &[TrackPoint], t: f64) -> (f64, f64) {
    if tr.len() < 2 {
        return (0.0, 0.0);
    }
    let ts: Vec<f64> = tr.iter().map(|x| js_sys::Date::parse(&x.t)).collect();
    let mut i = ts
        .iter()
        .position(|x| *x > t)
        .map(|i| i as i64)
        .unwrap_or(-1);
    if i <= 0 {
        i = if i == 0 { 1 } else { tr.len() as i64 - 1 };
    }
    let i = i as usize;
    let (a, b, ta, tb) = (&tr[i - 1], &tr[i], ts[i - 1], ts[i]);
    let f = ((t - ta) / if tb - ta == 0.0 { 1.0 } else { tb - ta })
        .max(0.0)
        .min(1.0);
    let dt = (tb - ta) / 1000.0;
    (
        a.rr + (b.rr - a.rr) * f,
        (b.rr - a.rr) / if dt == 0.0 { 1.0 } else { dt },
    )
}

// ── Doppler tracking (runs on the server, retunes the rig over rigctld) ──
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TrackSide {
    pub nominal_hz: f64,
    pub hz: f64,
    pub mode: Option<String>,
    pub set: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TrackState {
    pub norad: i64,
    pub sat: String,
    pub rig: i64,
    pub aos: String,
    pub los: String,
    pub max_el: f64,
    pub status: String,
    pub error: Option<String>,
    pub note: Option<String>,
    pub az: Option<f64>,
    pub el: Option<f64>,
    pub down: Option<TrackSide>,
    pub up: Option<TrackSide>,
    pub split: Option<bool>,
    pub offset_hz: f64,
    pub interval_s: f64,
    pub updates: i64,
    pub last_at: Option<String>,
    pub tx: Option<bool>,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TrackReply {
    pub track: Option<TrackState>,
}
pub async fn track_get() -> ApiResult<TrackReply> {
    get("/api/sats/track").await
}
pub async fn track_arm(norad: i64, aos: &str, link: Option<&str>) -> ApiResult<TrackState> {
    let mut b = serde_json::json!({ "norad": norad, "aos": aos });
    if let Some(l) = link {
        b["link"] = l.into();
    }
    post("/api/sats/track", &b).await
}
pub async fn track_offset(offset_hz: f64) -> ApiResult<TrackState> {
    put(
        "/api/sats/track",
        &serde_json::json!({ "offsetHz": offset_hz }),
    )
    .await
}
pub async fn track_stop() -> ApiResult<TrackState> {
    post("/api/sats/track/stop", &serde_json::json!({})).await
}
pub fn tracking(t: &Option<TrackState>) -> bool {
    t.as_ref()
        .map_or(false, |t| t.status == "waiting" || t.status == "tracking")
}
