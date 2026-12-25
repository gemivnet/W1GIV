//! Contest logging client (web/src/api/contest.ts): the parts the shell and Spots need (the sessions list).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    pub sent: BTreeMap<String, String>,
    pub qsos: Option<i64>,
    pub id: i64,
    pub def: String,
    pub title: String,
    pub cabrillo: String,
    pub station: String,
    pub callsign: String,
    pub category: BTreeMap<String, String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}
pub async fn sessions() -> ApiResult<Vec<Session>> {
    get("/api/contest/sessions").await
}

/// A contest log that is running in a "not assisted" category: spots are spotting help, which that category does not allow.
pub fn unassisted(list: &[Session], now: f64) -> Option<&Session> {
    const RECENT: f64 = 3.0 * 86_400_000.0;
    list.iter().find(|s| {
        if s.ended_at.is_some()
            || s.category
                .get("assisted")
                .map(|a| a == "ASSISTED")
                .unwrap_or(false)
        {
            return false;
        }
        let start = js_sys::Date::parse(s.from.as_deref().unwrap_or(&s.started_at));
        let end =
            s.to.as_deref()
                .map(js_sys::Date::parse)
                .unwrap_or(start + RECENT);
        start <= now && now < end
    })
}
#[derive(Clone, Debug, PartialEq)]
pub struct NoHelp {
    pub title: String,
    pub unknown: bool,
}
/// The running contest log that hides spotting help, or None. A failed check hides it too: help taken by mistake cannot be given back.
pub async fn no_spotting_help() -> ApiResult<Option<NoHelp>> {
    Ok(match sessions().await {
        Ok(l) => unassisted(&l, crate::util::now_ms()).map(|s| NoHelp {
            title: s.title.clone(),
            unknown: false,
        }),
        Err(_) => Some(NoHelp {
            title: "a contest".into(),
            unknown: true,
        }),
    })
}
pub const NOT_CHECKED: &str =
    "Could not check whether a contest log is running as not assisted, so spots are hidden.";

type M = BTreeMap<String, String>;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub optional: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContestDef {
    pub id: String,
    pub name: String,
    pub cabrillo: String,
    pub bands: Vec<String>,
    pub sent: Vec<Field>,
    pub rcvd: Vec<Field>,
    pub mult_name: Option<String>,
    pub note: Option<String>,
    pub modes: Vec<String>,
    pub generic: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContestQso {
    pub id: i64,
    pub n: i64,
    pub ts: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub freq: Option<f64>,
    pub sent: M,
    pub rcvd: M,
    pub points: i64,
    pub mults: Vec<String>,
    pub new_mults: Vec<String>,
    pub dupe: bool,
    pub problems: Vec<String>,
    pub out: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Hourly {
    pub hour: String,
    pub qsos: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub qsos: i64,
    pub dupes: i64,
    pub points: i64,
    pub mults: i64,
    pub score: i64,
    pub rate10: i64,
    pub rate60: i64,
    pub hourly: Vec<Hourly>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionView {
    pub session: Session,
    pub def: ContestDef,
    pub stats: Stats,
    pub next_serial: i64,
    pub needed: Option<Vec<String>>,
    pub qsos: Vec<ContestQso>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Worked {
    pub band: String,
    pub mode: String,
    pub ts: String,
    pub dupe: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Check {
    pub call: String,
    pub dupe: Option<ContestQso>,
    pub worked: Vec<Worked>,
    pub new_mults: Vec<String>,
    pub entity: Option<String>,
    pub prefill: M,
    pub hints: M,
    pub points: i64,
    pub problems: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct BandSpot {
    pub call: String,
    pub freq: f64,
    pub mode: String,
    pub tag: String,
    pub time: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Suggestion {
    pub title: String,
    pub def: String,
    pub mode: Option<String>,
    pub sessions: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Match {
    pub title: String,
    pub def: String,
    pub mode: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Edited {
    pub qso: ContestQso,
    pub main_log: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Removed {
    pub main_log: String,
}

fn s_(id: i64, rest: &str) -> String {
    format!("/api/contest/sessions/{id}{rest}")
}
pub async fn defs() -> ApiResult<Vec<ContestDef>> {
    get("/api/contest/defs").await
}
pub async fn suggest() -> ApiResult<Vec<Suggestion>> {
    get("/api/contest/suggest").await
}
pub async fn match_title(t: &str) -> ApiResult<Match> {
    get(&format!("/api/contest/match?title={}", crate::util::enc(t))).await
}
pub async fn create(b: &Value) -> ApiResult<Session> {
    post("/api/contest/sessions", b).await
}
pub async fn get_session(id: i64) -> ApiResult<SessionView> {
    get(&s_(id, "")).await
}
pub async fn update(id: i64, b: &Value) -> ApiResult<Session> {
    put(&s_(id, ""), b).await
}
pub async fn log(id: i64, b: &Value) -> ApiResult<ContestQso> {
    post(&s_(id, "/qsos"), b).await
}
pub async fn edit(id: i64, qid: i64, b: &Value) -> ApiResult<Edited> {
    put(&s_(id, &format!("/qsos/{qid}")), b).await
}
pub async fn remove(id: i64, qid: i64) -> ApiResult<Removed> {
    delete(&s_(id, &format!("/qsos/{qid}"))).await
}
pub async fn check(
    id: i64,
    call: &str,
    band: &str,
    mode: &str,
    rcvd: &M,
    freq: Option<f64>,
) -> ApiResult<Check> {
    let c = crate::util::enc(call);
    let r = crate::util::enc(&serde_json::to_string(rcvd).unwrap_or("{}".into()));
    get(&s_(
        id,
        &format!(
            "/check?call={c}&band={band}&mode={mode}&rcvd={r}{}",
            freq.filter(|f| *f != 0.0)
                .map(|f| format!("&freq={f}"))
                .unwrap_or_default()
        ),
    ))
    .await
}
pub async fn band_map(id: i64, band: &str) -> ApiResult<Vec<BandSpot>> {
    get(&s_(id, &format!("/bandmap?band={band}"))).await
}
pub fn cabrillo_url(id: i64) -> String {
    s_(id, "/cabrillo")
}
/// Send CW through the active rig's keyer (or stop it).
pub async fn send_cw(text: &str) -> ApiResult<Value> {
    post("/api/rigs/active/morse", &json!({ "text": text })).await
}
pub async fn stop_cw() -> ApiResult<Value> {
    post("/api/rigs/active/morse", &json!({ "stop": true })).await
}
