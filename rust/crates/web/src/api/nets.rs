//! Client for src/features/nets.ts: the nets calendar (followed directory nets, your own nets and skeds, hamfests, contests),
//! the area net directory, your nets CRUD, check-ins and hamfests (web/src/api/nets.ts).
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Checkin {
    pub id: i64,
    pub at: String,
    pub source: String,
    #[serde(rename = "ref")]
    pub ref_: String,
    pub name: String,
    pub occurrence: String,
    pub heard: String,
    pub notes: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Checkins {
    pub count: i64,
    pub of: i64,
    pub last: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalEvent {
    pub id: String,
    pub kind: String,
    pub source: String,
    #[serde(rename = "ref")]
    pub ref_: String,
    pub title: String,
    /// Local date ("YYYY-MM-DD") and time ("HH:MM") in the calendar zone; time None = all day.
    pub date: String,
    pub end_date: Option<String>,
    pub time: Option<String>,
    pub end_time: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub occurrence: String,
    pub freq: Option<String>,
    pub freqs: Vec<String>,
    pub mode: Option<String>,
    pub tone: Option<String>,
    pub ncs: Option<String>,
    pub reminder_min: Option<f64>,
    pub notes: Option<String>,
    pub status: Option<String>,
    pub sponsor: Option<String>,
    pub location: Option<String>,
    pub address: Option<String>,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    pub info: Option<String>,
    pub links: Vec<String>,
    pub price: Option<String>,
    pub time_text: Option<String>,
    pub cancelled: bool,
    pub schedule: Option<String>,
    pub following: bool,
    pub checkins: Option<Checkins>,
    pub checked_in: Option<Checkin>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceState {
    pub configured: bool,
    pub attempted_at: Option<String>,
    pub ok_at: Option<String>,
    pub error: Option<String>,
    pub rows: Option<i64>,
    pub updated: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Calendar {
    pub from: String,
    pub to: String,
    pub today: String,
    pub zone: String,
    pub events: Vec<CalEvent>,
    pub contests_error: Option<String>,
    pub directory: SourceState,
    pub hamfests: SourceState,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DirFreq {
    pub freq: String,
    pub offset: String,
    pub pl: String,
    pub link: String,
    pub location: String,
    pub label: String,
    pub text: String,
    pub band: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DirectoryNet {
    pub key: String,
    pub name: String,
    pub day: String,
    pub time: String,
    pub at: Option<String>,
    pub sponsor: String,
    pub location: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub freqs: Vec<DirFreq>,
    pub bands: Vec<String>,
    pub info: String,
    pub links: Vec<String>,
    pub last_checked: String,
    pub schedule: String,
    pub flagged: bool,
    pub following: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DirectoryReply {
    pub nets: Vec<DirectoryNet>,
    pub source: SourceState,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hamfest {
    pub key: String,
    pub state: String,
    pub date_text: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub time: String,
    pub name: String,
    pub location: String,
    pub address: String,
    pub price: String,
    pub website: String,
    pub link: Option<String>,
    pub comment: String,
    pub cancelled: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HamfestReply {
    pub hamfests: Vec<Hamfest>,
    pub source: SourceState,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MyNet {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub freq: String,
    pub mode: String,
    pub tone: String,
    pub recurrence: String,
    pub time: String,
    pub duration_min: Option<f64>,
    pub ncs: String,
    pub reminder_min: Option<f64>,
    pub notes: String,
    pub status: String,
    pub following: bool,
}

pub async fn calendar(from: &str, to: &str, view: &str) -> ApiResult<Calendar> {
    get(&format!(
        "/api/nets/calendar{}",
        if from.is_empty() {
            query(&[("view", view.to_string())])
        } else {
            query(&[("from", from.to_string()), ("to", to.to_string())])
        }
    ))
    .await
}
/// The next followed net or sked (Operate's Up next), None when nothing is followed in the next 14 days (nets.ts nextFollowedNet).
pub async fn next_followed() -> ApiResult<Option<CalEvent>> {
    let l: Vec<CalEvent> = get("/api/nets/next?limit=1").await?;
    Ok(l.into_iter().next())
}
/// The next nets from the whole directory and your own (two days ahead), followed or not, soonest first.
pub async fn next_all(limit: i64) -> ApiResult<Vec<CalEvent>> {
    get(&format!("/api/nets/next?limit={limit}&all=1")).await
}
pub async fn directory(q: &str, day: &str, band: &str) -> ApiResult<DirectoryReply> {
    get(&format!(
        "/api/nets/directory{}",
        query(&[
            ("q", q.to_string()),
            ("day", day.to_string()),
            ("band", band.to_string())
        ])
    ))
    .await
}
pub async fn follow(key: &str, on: bool) -> ApiResult<Value> {
    let p = format!("/api/nets/directory/{}/follow", enc(key));
    if on {
        post_empty(&p).await
    } else {
        delete(&p).await
    }
}
pub async fn mine() -> ApiResult<Vec<MyNet>> {
    get("/api/nets/mine").await
}
pub async fn create(n: &Value) -> ApiResult<MyNet> {
    post("/api/nets/mine", n).await
}
pub async fn update(id: i64, n: &Value) -> ApiResult<MyNet> {
    put(&format!("/api/nets/mine/{id}"), n).await
}
pub async fn remove(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/nets/mine/{id}")).await
}
/// Check in to one occurrence; sending `heard` again for the same occurrence adds the list to that check-in.
pub async fn check_in(e: &CalEvent, heard: Option<&str>) -> ApiResult<Checkin> {
    let mut b =
        json!({ "source": e.source, "ref": e.ref_, "name": e.title, "occurrence": e.occurrence });
    if let Some(h) = heard {
        b["heard"] = h.into();
    }
    post("/api/nets/checkins", &b).await
}
pub async fn hamfests(upcoming: bool) -> ApiResult<HamfestReply> {
    get(&format!(
        "/api/hamfests{}",
        if upcoming { "?upcoming=1" } else { "" }
    ))
    .await
}
