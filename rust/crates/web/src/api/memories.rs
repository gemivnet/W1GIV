//! The memory library, channel plans, virtual banks and the radio memory job (web/src/api/rigs.ts: rigsApi.memories ...
//! radioApi). Nothing here transmits; `radio_write` and `radio_read` move a radio's memory over rigctld on the server.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Channel {
    pub rig: i64,
    pub channel: i64,
    pub label: String,
    pub name: String,
    pub shown: String,
    pub settings: BTreeMap<String, String>,
    pub vbank: Option<String>,
    pub rx_only: bool,
    pub no_tone: bool,
    pub misfit: Option<String>,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Verified {
    pub state: String,
    pub rig: Option<i64>,
    pub at: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Heard {
    pub at: String,
    pub rig: i64,
    pub seconds: f64,
    pub peak_db: Option<f64>,
}
/// A library entry: one frequency with everything a radio memory holds, its position, and the operator's mark.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Memory {
    pub id: i64,
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub offset: f64,
    pub tone_mode: String,
    pub tone: Option<f64>,
    pub ctone: Option<f64>,
    pub dtcs: Option<i64>,
    pub rx_dtcs: Option<i64>,
    pub dtcs_polarity: String,
    pub cross_mode: String,
    pub duplex: String,
    pub data_mode: bool,
    pub filter: Option<i64>,
    pub tstep: Option<f64>,
    pub skip: String,
    pub dv_code: Option<i64>,
    pub urcall: String,
    pub rpt1call: String,
    pub rpt2call: String,
    pub group: String,
    pub category: String,
    pub notes: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub site: String,
    pub distance_mi: Option<f64>,
    pub bearing: Option<f64>,
    pub verified: Option<Verified>,
    pub heard: Option<Heard>,
    pub radios: Vec<Channel>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DropCandidate {
    pub id: i64,
    pub name: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VBank {
    pub id: i64,
    pub rig: i64,
    pub name: String,
    pub first: i64,
    pub last: i64,
    pub first_label: String,
    pub last_label: String,
    pub size: i64,
    pub used: i64,
    pub free: i64,
    pub full: bool,
    pub members: Vec<i64>,
    pub drop_candidate: Option<DropCandidate>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VBankChoice {
    pub rig: i64,
    pub rig_name: String,
    pub bank: VBank,
    pub on: Option<String>,
    pub refuse: Option<String>,
    pub rx_only: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LayoutBank {
    pub id: i64,
    pub name: String,
    pub from: String,
    pub to: String,
    pub entries: i64,
    pub took_out: Vec<DropCandidate>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TookOut {
    pub id: i64,
    pub name: String,
    pub bank: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VBankLayout {
    pub rig: i64,
    pub spare: i64,
    pub applied: bool,
    pub moved: i64,
    pub banks: Vec<LayoutBank>,
    pub took_out: Vec<TookOut>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ChirpImport {
    pub rows: i64,
    pub added: i64,
    pub skipped: i64,
    pub rejected: Vec<String>,
    pub moved: Vec<MovedRow>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MovedRow {
    pub name: String,
    pub location: Option<i64>,
    pub channel: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PlanGroup {
    pub added: i64,
    pub already: i64,
    pub outside: Vec<String>,
    pub mode: Vec<String>,
    pub full: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Previous {
    pub freq: f64,
    pub mode: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ChannelResult {
    pub channel: i64,
    pub name: Option<String>,
    pub freq: Option<f64>,
    pub ok: bool,
    pub verified: Option<bool>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    /// absent = could not be read; Some(None) = it was blank
    #[serde(deserialize_with = "some_opt")]
    pub previous: Option<Option<Previous>>,
}
fn some_opt<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Previous>>, D::Error> {
    Ok(Some(Option::<Previous>::deserialize(d)?))
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReadChannel {
    pub channel: i64,
    pub freq: f64,
    pub mode: String,
    pub offset: f64,
    pub tone_mode: String,
    pub tone: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Restore {
    pub ok: bool,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RadioJob {
    pub rig: i64,
    pub kind: String,
    pub status: String,
    pub error: Option<String>,
    pub total: i64,
    pub done: i64,
    pub results: Vec<ChannelResult>,
    pub read: Vec<ReadChannel>,
    pub note: Option<String>,
    pub restore: Option<Restore>,
}

pub const CROSS_MODES: &[&str] = &[
    "Tone->Tone",
    "Tone->DTCS",
    "DTCS->Tone",
    "->Tone",
    "->DTCS",
    "DTCS->",
    "DTCS->DTCS",
];
pub async fn list() -> ApiResult<Vec<Memory>> {
    get("/api/rigs/memories").await
}
pub async fn create_memory(m: &Value) -> ApiResult<Memory> {
    post("/api/rigs/memories", m).await
}
pub async fn update_memory(id: i64, m: &Value) -> ApiResult<Memory> {
    put(&format!("/api/rigs/memories/{id}"), m).await
}
pub async fn remove_memory(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/rigs/memories/{id}")).await
}
pub async fn assign(id: i64, rig: i64, channel: Option<Value>, extra: Value) -> ApiResult<Channel> {
    let mut b = json!({ "rig": rig });
    if let Some(c) = channel {
        b["channel"] = c;
    }
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            b[k] = v.clone();
        }
    }
    post(&format!("/api/rigs/memories/{id}/radios"), &b).await
}
pub async fn update_channel(id: i64, rig: i64, v: &Value) -> ApiResult<Channel> {
    put(&format!("/api/rigs/memories/{id}/radios/{rig}"), v).await
}
pub async fn set_verified(id: i64, state: &str, rig: Option<i64>) -> ApiResult<Memory> {
    put(
        &format!("/api/rigs/memories/{id}/verified"),
        &json!({ "state": state, "rig": rig }),
    )
    .await
}
pub async fn unassign(id: i64, rig: i64) -> ApiResult<Value> {
    delete(&format!("/api/rigs/memories/{id}/radios/{rig}")).await
}
pub async fn import_chirp(csv: &str) -> ApiResult<ChirpImport> {
    decode_pub(
        &request_raw(
            "POST",
            "/api/rigs/memories/import?",
            Some(("text/plain".into(), csv.to_string())),
        )
        .await?,
    )
}
pub async fn plan_group(rig: i64, group: &str) -> ApiResult<PlanGroup> {
    post(
        "/api/rigs/memories/plan",
        &json!({ "rig": rig, "group": group }),
    )
    .await
}
pub fn chirp_url(rig: Option<i64>) -> String {
    match rig {
        Some(r) if r != 0 => format!("/api/rigs/memories.csv?rig={r}"),
        _ => "/api/rigs/memories.csv".into(),
    }
}
pub async fn vbanks() -> ApiResult<Vec<VBank>> {
    get("/api/rigs/vbanks").await
}
pub async fn create_vbank(rig: i64, v: &Value) -> ApiResult<VBank> {
    post(&format!("/api/rigs/{rig}/vbanks"), v).await
}
pub async fn update_vbank(id: i64, v: &Value) -> ApiResult<VBank> {
    put(&format!("/api/rigs/vbanks/{id}"), v).await
}
pub async fn remove_vbank(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/rigs/vbanks/{id}")).await
}
pub async fn order_vbank(id: i64, ids: &[i64]) -> ApiResult<Vec<VBank>> {
    post(
        &format!("/api/rigs/vbanks/{id}/order"),
        &json!({ "ids": ids }),
    )
    .await
}
pub async fn seed_vbanks(rig: i64) -> ApiResult<Vec<VBank>> {
    post_empty(&format!("/api/rigs/{rig}/vbanks/seed")).await
}
pub async fn layout_vbanks(rig: i64, apply: bool, spare: Option<i64>) -> ApiResult<VBankLayout> {
    // spare is left out when not given: the server reads null as 0 spare channels, absent as its default of 2
    let mut body = json!({ "apply": apply });
    if let Some(n) = spare {
        body["spare"] = json!(n);
    }
    post(&format!("/api/rigs/{rig}/vbanks/layout"), &body).await
}
pub async fn vbank_choices(id: i64, name: &str) -> ApiResult<Vec<VBankChoice>> {
    get(&format!(
        "/api/rigs/memories/{id}/vbanks?name={}",
        enc(name)
    ))
    .await
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Assigned {
    pub label: String,
    pub took_out: Option<DropCandidate>,
}
pub async fn assign_to_vbank(
    id: i64,
    rig: i64,
    vbank: &str,
    make_room: bool,
) -> ApiResult<Assigned> {
    post(
        &format!("/api/rigs/memories/{id}/radios"),
        &json!({ "rig": rig, "vbank": vbank, "makeRoom": make_room }),
    )
    .await
}
// the radio job: a job on the server, polled
pub async fn radio_job(rig: i64) -> ApiResult<Option<RadioJob>> {
    let v: Value = get(&format!("/api/rigs/{rig}/radio")).await?;
    Ok(v.get("job")
        .and_then(|j| serde_json::from_value(j.clone()).ok()))
}
/// WRITES the plan into the radio's memory channels over rigctld (POST /api/rigs/{rig}/radio/write).
pub async fn radio_write(rig: i64) -> ApiResult<RadioJob> {
    post(&format!("/api/rigs/{rig}/radio/write"), &json!({})).await
}
/// READS the radio's memory channels over rigctld (POST /api/rigs/{rig}/radio/read); the VFO moves and is put back.
pub async fn radio_read(rig: i64) -> ApiResult<RadioJob> {
    post(&format!("/api/rigs/{rig}/radio/read"), &json!({})).await
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Imported {
    pub added: i64,
    pub skipped: i64,
}
pub async fn radio_import(rig: i64) -> ApiResult<Imported> {
    post(&format!("/api/rigs/{rig}/radio/import"), &json!({})).await
}

/// How a radio shows a channel: "A23" with banks it names in the label, else "023" (web/src/api/rigs.ts channelLabel).
pub fn channel_label(p: &super::rigs::RigProfile, ch: i64) -> String {
    let from = p.number_from.unwrap_or(1);
    let names: Vec<&str> = if p.banks.is_empty() {
        vec![]
    } else {
        p.banks.split(',').collect()
    };
    let bs = p.bank_size.unwrap_or(0);
    if names.is_empty() || bs == 0 || p.bank_in_label == Some(false) {
        return format!("{:03}", ch - 1 + from);
    }
    let b = (ch - 1) / bs;
    let i = (ch - 1) % bs + from;
    if (b as usize) < names.len() {
        let w = (bs - 1 + from).to_string().len();
        format!("{}{:0w$}", names[b as usize], i, w = w)
    } else {
        ch.to_string()
    }
}
pub fn dcs3(n: Option<i64>) -> String {
    n.map(|n| format!("{n:03}")).unwrap_or_default()
}
fn js1(x: f64) -> String {
    format!("{x:.1}")
}
/// The tone column in a few characters: "100.0", "T 100.0 / R 88.5", "D023N", "Cross".
pub fn tone_text(m: &Memory) -> String {
    match m.tone_mode.as_str() {
        "DTCS" => {
            let pol = if m.dtcs_polarity.is_empty() {
                "NN"
            } else {
                &m.dtcs_polarity
            };
            format!(
                "D{}{}{}",
                dcs3(m.dtcs),
                if pol.starts_with('R') { 'I' } else { 'N' },
                match m.rx_dtcs {
                    Some(r) if Some(r) != m.dtcs => format!(" / D{}", dcs3(Some(r))),
                    _ => String::new(),
                }
            )
        }
        "Cross" => format!("Cross {}", m.cross_mode),
        "TSQL" => format!(
            "{} sq{}",
            m.tone.map(js1).unwrap_or_default(),
            match m.ctone {
                Some(c) if c != 0.0 && Some(c) != m.tone => format!(" / {}", js1(c)),
                _ => String::new(),
            }
        ),
        _ => m.tone.map(js1).unwrap_or_default(),
    }
}
/// "12.3 mi NE"
pub fn dist_text(m: &Memory) -> String {
    const DIRS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    match m.distance_mi {
        None => String::new(),
        Some(d) => format!(
            "{} mi{}",
            if d < 10.0 {
                format!("{d:.1}")
            } else {
                format!("{}", d.round() as i64)
            },
            m.bearing
                .map(|b| format!(
                    " {}",
                    DIRS[((b / 45.0).round() as i64).rem_euclid(8) as usize % 8]
                ))
                .unwrap_or_default()
        ),
    }
}
pub fn fmt_mhz(hz: f64, dec: usize) -> String {
    format!("{:.dec$}", hz / 1e6, dec = dec)
}
pub fn fmt_offset(hz: f64) -> String {
    if hz == 0.0 {
        return String::new();
    }
    let v = (hz.abs() / 1e6 * 1e4).round() / 1e4;
    format!("{}{}", if hz > 0.0 { "+" } else { "−" }, v)
}
