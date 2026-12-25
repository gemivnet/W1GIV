//! Client for the NanoVNA feature (src/features/vna/): the analyser on the shack PC, driven from the site (web/src/api/vna.ts).
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SweepSpec {
    pub name: String,
    pub start: f64,
    pub stop: f64,
    pub points: f64,
    pub analyze: Option<Vec<String>>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Coax {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "lengthFt")]
    pub length_ft: Option<f64>,
    pub vf: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    pub kind: String,
    pub bands: Vec<String>,
    pub sweeps: Vec<SweepSpec>,
    pub band_points: f64,
    pub band_margin: f64,
    pub average: f64,
    pub dtf_sweep: Option<String>,
    pub markers: Vec<f64>,
    pub z0: f64,
    pub coax: Coax,
    pub location: String,
    pub connect: String,
    pub thresholds: Value,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CoaxInfo {
    pub label: String,
    pub vf: f64,
    pub z0: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileOf {
    pub antenna_id: i64,
    pub profile: Profile,
}
/// A JSON object read as pairs in the order the server wrote them (JS keeps insertion order; a map would sort).
fn ordered<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<(String, T)>, D::Error> {
    struct V<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for V<T> {
        type Value = Vec<(String, T)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut v = vec![];
            while let Some(kv) = m.next_entry::<String, T>()? {
                v.push(kv);
            }
            Ok(v)
        }
    }
    d.deserialize_map(V(std::marker::PhantomData))
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Profiles {
    #[serde(deserialize_with = "ordered")]
    pub templates: Vec<(String, String)>,
    #[serde(deserialize_with = "ordered")]
    pub coax: Vec<(String, CoaxInfo)>,
    pub bands: Vec<String>,
    pub profiles: Vec<ProfileOf>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    pub label: String,
    pub started: String,
    pub finished: Option<String>,
    pub done: f64,
    pub total: f64,
    pub text: String,
    pub error: Option<String>,
    pub result: Option<Value>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Agent {
    pub online: bool,
    pub present: bool,
    pub port: Option<String>,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Device {
    pub board: String,
    pub firmware: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Calibrating {
    pub done: Vec<String>,
    pub grids: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalRow {
    pub age_days: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VnaStatus {
    pub agent: Agent,
    pub device: Option<Device>,
    pub job: Option<Job>,
    pub live: bool,
    pub calibrating: Option<Calibrating>,
    pub calibration: Vec<CalRow>,
    pub tx_held: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScanItem {
    pub id: i64,
    pub antenna_id: i64,
    pub taken: String,
    pub location: String,
    pub source: String,
    pub note: String,
    pub baseline: bool,
    pub pinned: bool,
    pub cal: String,
    pub cal_taken: Option<String>,
    pub changed_since: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Z {
    pub r: f64,
    pub x: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Gated {
    pub lo: f64,
    pub hi: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AtAntenna {
    pub swr_antenna: f64,
    pub reach_pct: f64,
    pub length_ft: f64,
    pub length_from: String,
    pub uncertain: bool,
    pub gated: Option<Gated>,
    pub swr_range: Option<(f64, f64)>,
    pub reach_range: Option<(f64, f64)>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FSwr {
    pub f: f64,
    pub swr: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BandRow {
    pub band: String,
    pub lo: f64,
    pub hi: f64,
    pub sweep: String,
    pub swr_lo: f64,
    pub swr_mid: f64,
    pub swr_hi: f64,
    pub swr_best: f64,
    pub f_best: f64,
    pub swr_worst: f64,
    pub swr_median: f64,
    pub pct_le2: f64,
    pub z_best: Option<Z>,
    pub bw2: Option<(f64, f64, bool, bool)>,
    pub dip: Option<FSwr>,
    pub tuner: String,
    pub at_antenna: Option<AtAntenna>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Finding {
    pub item: String,
    pub before: String,
    pub now: String,
    pub change: String,
    pub level: String,
    pub hint: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScanHead {
    pub id: i64,
    pub antenna_id: i64,
    pub antenna: String,
    pub taken: String,
    pub location: String,
    pub source_label: String,
    pub note: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProfileHead {
    pub kind: String,
    pub z0: f64,
    pub coax: Coax,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Marker {
    pub f: f64,
    pub swr: f64,
    pub rl: f64,
    pub z: Option<Z>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Sweep {
    pub name: String,
    pub start: f64,
    pub stop: f64,
    pub f: Vec<f64>,
    pub swr: Vec<f64>,
    pub smith: Option<Vec<(f64, f64)>>,
    pub bands: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Overlay {
    pub role: String,
    pub name: String,
    pub f: Vec<f64>,
    pub swr: Vec<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DtfPeak {
    pub ft: f64,
    pub db: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Dtf {
    pub ft: Vec<f64>,
    pub db: Vec<f64>,
    pub peaks: Vec<DtfPeak>,
    pub res_ft: f64,
    pub far_end_ft: Option<f64>,
    pub vf: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CmpScan {
    pub id: i64,
    pub taken: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Comparison {
    pub role: String,
    pub scan: CmpScan,
    pub findings: Vec<Finding>,
    pub level: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spike {
    pub sweep: String,
    pub f: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Analysis {
    pub scan: ScanHead,
    pub profile: ProfileHead,
    pub bands: Vec<BandRow>,
    pub markers: Vec<Marker>,
    pub sweeps: Vec<Sweep>,
    pub overlays: Vec<Overlay>,
    pub dtf: Option<Dtf>,
    pub spikes: Option<Vec<Spike>>,
    pub comparisons: Vec<Comparison>,
    pub verdict: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveFrame {
    pub f: Vec<f64>,
    pub swr: Vec<f64>,
    pub calibrated: Option<String>,
    pub z0: f64,
    pub markers: Vec<f64>,
}

pub async fn status() -> ApiResult<VnaStatus> {
    get("/api/vna/status").await
}
pub async fn profiles() -> ApiResult<Profiles> {
    get("/api/vna/profiles").await
}
pub async fn save_profile(antenna: i64, body: &Value) -> ApiResult<Profile> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct R {
        profile: Profile,
    }
    Ok(put::<R>(&format!("/api/vna/profiles/{antenna}"), body)
        .await?
        .profile)
}
/// Takes a reading of one calibration standard on the analyser (receive only: the NanoVNA has no transmitter on air).
pub async fn calibrate(standard: &str) -> ApiResult<Job> {
    post("/api/vna/calibrate", &json!({ "standard": standard })).await
}
pub async fn cancel_cal() -> ApiResult<Value> {
    post("/api/vna/calibrate/cancel", &json!({})).await
}
pub async fn measure(antenna: i64, location: &str, note: &str) -> ApiResult<Job> {
    post(
        "/api/vna/measure",
        &json!({ "antenna": antenna, "location": location, "note": note }),
    )
    .await
}
pub async fn live(antenna: i64, sweep: &str) -> ApiResult<LiveFrame> {
    post(
        "/api/vna/live",
        &json!({ "antenna": antenna, "sweep": sweep }),
    )
    .await
}
pub async fn scans(antenna: i64) -> ApiResult<Vec<ScanItem>> {
    get(&format!("/api/vna/scans?antenna={antenna}")).await
}
pub async fn scan(id: i64) -> ApiResult<Analysis> {
    get(&format!("/api/vna/scans/{id}")).await
}
pub async fn remove_scan(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/vna/scans/{id}")).await
}
pub async fn set_baseline(id: i64) -> ApiResult<Value> {
    post(&format!("/api/vna/scans/{id}/baseline"), &json!({})).await
}
/// A .s1p file (text) or a field capture / saved scan (JSON).
pub async fn import_file(
    antenna: i64,
    name: &str,
    text: &str,
    location: &str,
) -> ApiResult<(i64, bool)> {
    let path = format!(
        "/api/vna/import?antenna={antenna}&name={}{}",
        enc(name),
        if location.is_empty() {
            String::new()
        } else {
            format!("&location={}", enc(location))
        }
    );
    let ct = if text.trim_start().starts_with('{') {
        "application/json"
    } else {
        "text/plain"
    };
    let r = request_raw("POST", &path, Some((ct.into(), text.to_string()))).await?;
    let v: Value = serde_json::from_str(&r.text).unwrap_or(Value::Null);
    Ok((
        v["id"].as_i64().unwrap_or(0),
        v["duplicate"].as_bool().unwrap_or(false),
    ))
}
