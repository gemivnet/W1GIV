//! /api/awards/detail and /api/awards/missing (web/src/api/awards.ts).
use super::spots::Spot;
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AwardContact {
    pub id: i64,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub time: String,
    pub station: String,
    pub confirmed: bool,
    pub lotw: Option<bool>,
    pub qrz: Option<bool>,
    pub derived: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AwardDetail {
    pub kind: String,
    pub key: String,
    pub station: Option<String>,
    pub worked: bool,
    pub confirmed: bool,
    pub total: i64,
    pub contacts: Vec<AwardContact>,
    pub live: bool,
    pub spots: Vec<Spot>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MissingEntity {
    pub dxcc: String,
    pub country: String,
    pub prefix: String,
    pub cont: String,
    pub cqz: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AwardMissing {
    pub station: Option<String>,
    pub entities: Vec<MissingEntity>,
    pub states: Vec<String>,
}
pub async fn detail(
    kind: &str,
    key: &str,
    band: &str,
    station: &str,
    via: &str,
) -> ApiResult<AwardDetail> {
    get(&format!(
        "/api/awards/detail{}",
        query(&[
            ("kind", kind.into()),
            ("key", key.into()),
            ("band", band.into()),
            ("station", station.into()),
            ("via", via.into())
        ])
    ))
    .await
}
pub async fn missing(station: &str) -> ApiResult<AwardMissing> {
    get(&format!(
        "/api/awards/missing{}",
        query(&[("station", station.into())])
    ))
    .await
}
pub async fn place(call: &str, grid: &str) -> Option<Option<String>> {
    let r = net_fetch(
        "GET",
        &format!(
            "/api/awards/place{}",
            query(&[("call", call.into()), ("grid", grid.into())])
        ),
        None,
    )
    .await
    .ok()?;
    if !r.ok {
        return None;
    }
    let v: Value = serde_json::from_str(&r.text).ok()?;
    Some(v.get("state").and_then(|s| s.as_str()).map(String::from))
}
