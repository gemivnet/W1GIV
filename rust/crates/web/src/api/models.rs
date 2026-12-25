//! Shapes of what the server sends (web/src/api.ts). Everything defaults, so a missing field never breaks a page.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Position {
    pub grid: String,
    pub state: Option<String>,
    pub county: Option<String>,
    pub at: Option<String>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Station {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub callsign: String,
    pub grid: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub dxcc: Option<i64>,
    pub state: Option<String>,
    pub county: Option<String>,
    pub cq_zone: Option<i64>,
    pub itu_zone: Option<i64>,
    pub rig: Option<String>,
    pub antenna: Option<String>,
    pub upload: bool,
    pub archive: bool,
    pub tqsl_location: Option<String>,
    pub here: Option<Position>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lotw {
    pub status: String,
    pub uploaded_at: Option<String>,
    pub confirmed: bool,
    pub confirmed_on: Option<String>,
    pub sent: Option<bool>,
    pub problem: Option<String>,
}

/// QRZ, Club Log, HamQTH and World Radio League state on a QSO share one loose shape.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Svc {
    pub status: String,
    pub linked: Option<bool>,
    pub logid: Option<String>,
    pub qsoid: Option<String>,
    pub uploaded_at: Option<String>,
    pub confirmed_on: Option<String>,
    pub matched_at: Option<String>,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub why: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Qso {
    pub id: i64,
    pub station: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub submode: Option<String>,
    pub time: String,
    pub freq: Option<String>,
    pub source: String,
    pub updated: Option<String>,
    pub lotw: Lotw,
    pub qrz: Option<Svc>,
    pub clublog: Option<Svc>,
    pub hamqth: Option<Svc>,
    pub wrl: Option<Svc>,
    pub fields: BTreeMap<String, String>,
}
impl Qso {
    pub fn mode_name(&self) -> String {
        self.submode
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.mode.clone())
    }
    pub fn field(&self, k: &str) -> &str {
        self.fields.get(k).map(|s| s.as_str()).unwrap_or("")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationSummary {
    pub station: String,
    pub name: String,
    pub total: i64,
    pub first: Option<String>,
    pub last: Option<String>,
    pub in_lotw: i64,
    pub confirmed: i64,
    pub to_upload: i64,
    pub uploaded: i64,
    pub not_for_upload: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CertInfo {
    pub call: String,
    pub dxcc: i64,
    pub status: String,
    pub serial: Option<String>,
    #[serde(rename = "qsoFrom")]
    pub qso_from: Option<String>,
    #[serde(rename = "qsoTo")]
    pub qso_to: Option<String>,
    pub expires: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogEvent {
    pub id: i64,
    pub at: String,
    pub kind: String,
    pub ok: i64,
    pub summary: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastSync {
    pub started: String,
    pub finished: String,
    pub ok: bool,
    pub error: Option<String>,
    pub result: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub stations: Vec<StationSummary>,
    pub certificates: Value,
    pub watermarks: Value,
    #[serde(rename = "lastSync")]
    pub last_sync: Option<LastSync>,
    #[serde(rename = "lastUpload")]
    pub last_upload: Value,
    pub retry: Option<Value>,
    pub events: Vec<LogEvent>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facets {
    pub bands: Vec<String>,
    pub modes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Contest {
    pub title: String,
    pub link: String,
    pub when: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub major: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AwardScope {
    pub stations: Vec<String>,
    pub rule: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AwardScopes {
    pub dxcc: AwardScope,
    pub was: AwardScope,
    pub waz: AwardScope,
    pub vucc: AwardScope,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkedConf {
    pub worked: i64,
    pub confirmed: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Entity {
    pub dxcc: String,
    pub country: String,
    pub confirmed: bool,
    pub bands: Vec<String>,
    pub confirmed_bands: Vec<String>,
    pub from_call: Option<bool>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Dxcc {
    pub worked: i64,
    pub confirmed: i64,
    pub by_band: BTreeMap<String, WorkedConf>,
    pub entities: Vec<Entity>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StateRow {
    pub state: String,
    pub confirmed: bool,
    pub derived: Option<bool>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Was {
    pub worked: i64,
    pub confirmed: i64,
    pub states: Vec<StateRow>,
    pub combos: Option<BTreeMap<String, Vec<StateRow>>>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Totals {
    pub qsos: i64,
    pub confirmed: i64,
    pub bands: i64,
    pub modes: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Awards {
    pub station: Option<String>,
    pub scope: Option<AwardScopes>,
    pub dxcc: Dxcc,
    pub was: Was,
    pub waz: Waz,
    pub vucc: BTreeMap<String, Vucc>,
    pub totals: Totals,
    pub busted: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Zone {
    pub zone: i64,
    pub confirmed: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Waz {
    pub worked: i64,
    pub confirmed: i64,
    pub zones: Vec<Zone>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grid {
    pub grid: String,
    pub confirmed: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vucc {
    pub worked: i64,
    pub confirmed: i64,
    pub goal: i64,
    pub grids: Vec<Grid>,
}
