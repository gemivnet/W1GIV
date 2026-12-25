//! /api/digital/advice, the part the Map page reads: the band the radio is on and the grid each decoded caller sent
//! (web/src/api/digital.ts).
use super::*;
use serde::Deserializer;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GridAdvice {
    pub g: String,
    pub have: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Hears {
    /// them | neighbor | area | weak
    pub kind: String,
    pub snr: Option<f64>,
    #[serde(rename = "agoMin")]
    pub ago_min: Option<f64>,
    pub text: String,
    pub strength: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Why {
    /// entity | entity-band | entity-confirm | state | state-confirm | grid | grid-confirm | grid-band-confirm | zone | call
    pub kind: String,
    pub text: String,
    pub big: bool,
    pub short: Option<String>,
    /// none | idle
    pub weak: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Lotw {
    pub last: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WorkedBefore {
    pub n: i64,
    pub last: String,
    pub bands: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Chance {
    pub pct: f64,
    pub why: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CallAdvice {
    pub hears: Option<Hears>,
    pub why: Vec<Why>,
    /// Absent while the list has not loaded; `Some(None)` when they do not use LoTW.
    #[serde(deserialize_with = "opt_opt")]
    pub lotw: Option<Option<Lotw>>,
    pub worked: Option<WorkedBefore>,
    pub missed: f64,
    pub score: f64,
    /// must | worth | plain | skip
    pub tier: Option<String>,
    pub grid: Option<GridAdvice>,
    pub chance: Option<Chance>,
}
fn opt_opt<'de, D: Deserializer<'de>, T: serde::Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// A JSON object as pairs in the order the server wrote it (a map would sort the keys).
fn pairs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, CallAdvice)>, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Vec<(String, CallAdvice)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = vec![];
            while let Some((k, v)) = m.next_entry::<String, CallAdvice>()? {
                out.push((k, v));
            }
            Ok(out)
        }
    }
    d.deserialize_map(V)
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Advice {
    pub band: String,
    #[serde(deserialize_with = "pairs")]
    pub calls: Vec<(String, CallAdvice)>,
}
pub async fn advice() -> ApiResult<Advice> {
    get("/api/digital/advice").await
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Rescue {
    pub seq: i64,
    pub message: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QsoStrip {
    pub call: String,
    pub instance: String,
    /// cq | calling | answered | reports | rogers | done | stalled
    pub stage: String,
    pub step: f64,
    pub now: String,
    pub next: String,
    pub tries: i64,
    pub tries_limit: i64,
    pub since_ms: f64,
    pub hears: Option<Hears>,
    pub rescue: Option<Rescue>,
    pub can_log: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TryResult {
    pub id: i64,
    pub at: String,
    pub call: String,
    pub band: String,
    pub tries: i64,
    pub outcome: String,
    pub cause: String,
    pub text: String,
    pub confidence: String,
    pub tail: Option<bool>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Best {
    pub call: String,
    pub seq: i64,
    pub reason: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PowerAdvice {
    pub watts: f64,
    pub why: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BandAdvice {
    pub band: String,
    pub hear_you: i64,
    pub you_hear: i64,
    pub far: Option<String>,
    pub text: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Quiet {
    pub df: f64,
    pub text: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    pub since: String,
    pub qsos: i64,
    pub per_hour: f64,
    pub called: i64,
    pub unanswered: i64,
    pub new_ones: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Tails {
    pub n: i64,
    pub worked: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Odds {
    pub tries: i64,
    pub answered: i64,
    pub percent_ready: bool,
    pub calibration: Option<String>,
    pub record: Option<String>,
    pub tails: Option<Tails>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DigitalAdvice {
    pub at: String,
    pub instance: Option<String>,
    pub band: String,
    pub calls: std::collections::BTreeMap<String, CallAdvice>,
    pub best: Option<Best>,
    pub qso: Option<QsoStrip>,
    pub power: Option<PowerAdvice>,
    pub tries: Vec<TryResult>,
    pub bands: Vec<BandAdvice>,
    pub quiet: Vec<Quiet>,
    pub session: Option<Session>,
    pub odds: Option<Odds>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReviewItem {
    pub call: String,
    pub entity: String,
    pub why: String,
    pub band: String,
    pub times: i64,
    pub hears: Option<String>,
    pub usually: Option<String>,
    pub last: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DecodeRow {
    pub at: String,
    pub band: String,
    pub mode: String,
    pub snr: f64,
    pub df: f64,
    pub message: String,
    pub call: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Review {
    pub from: String,
    pub items: Vec<ReviewItem>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct History {
    pub rows: Vec<DecodeRow>,
    pub complete: Option<bool>,
    pub searched_to: Option<String>,
}
/// The full advice (digital.ts advice): `instance` picks the WSJT-X, `need` is the Looking for step the server weighs.
pub async fn full_advice(instance: &str, need: &str) -> ApiResult<DigitalAdvice> {
    let mut q = vec![];
    if !instance.is_empty() {
        q.push(("id", instance.to_string()));
    }
    if !need.is_empty() {
        q.push(("need", need.to_string()));
    }
    get(&format!("/api/digital/advice{}", query(&q))).await
}
/// Needed stations decoded and not worked since `days` ago.
pub async fn review(days: i64) -> ApiResult<Review> {
    get(&format!("/api/digital/review?days={days}")).await
}
/// Saved decodes, newest first: a call or text; every decode is kept.
pub async fn history(q: &str, limit: i64) -> ApiResult<History> {
    get(&format!(
        "/api/digital/messages?q={}&limit={limit}",
        crate::util::enc(q)
    ))
    .await
}
/// Log the contact under way (or just ended) with this station by hand.
pub async fn log_now(call: &str) -> ApiResult<Value> {
    post("/api/digital/log", &json!({ "call": call })).await
}
