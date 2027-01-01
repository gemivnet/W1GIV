//! The paper card manager's routes (`/api/qsl/desk/`, this server only).
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Evidence {
    pub source: String,
    pub words: String,
    pub date: Option<String>,
    pub says: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Contact {
    pub id: i64,
    pub ts: String,
    pub band: String,
    pub mode: String,
    pub confirmed: bool,
    pub rst_sent: Option<String>,
    pub rst_rcvd: Option<String>,
}

/// A station in a list.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Row {
    pub call: String,
    pub name: String,
    pub place: String,
    pub entity: String,
    pub state: Option<String>,
    pub overseas: bool,
    pub stamp: String,
    pub verdict: String,
    pub verdict_label: String,
    pub evidence: Vec<Evidence>,
    pub contacts: usize,
    pub picks: Vec<Contact>,
    pub mail_to: String,
    pub address_found: Option<bool>,
    pub address: Option<Vec<String>>,
    pub moved: Option<String>,
    pub overdue: bool,
    pub score: i64,
    pub want: String,
    pub alternates: Vec<String>,
    pub reasons: Vec<String>,
    pub away: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Hidden {
    pub call: String,
    pub until: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Counts {
    pub paper_states: i64,
    pub paper_countries: i64,
    pub paper_states_waiting: i64,
    pub paper_countries_waiting: i64,
    pub bureau: i64,
    pub suspected: i64,
    pub confirmed_no: i64,
    pub overseas_confirmed: i64,
    pub unlooked: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Send_ {
    pub new_state: Vec<Row>,
    pub new_country: Vec<Row>,
    pub others: Vec<Row>,
    pub envelope: Vec<Row>,
    pub hidden: Vec<Hidden>,
    pub counts: Counts,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Fetch {
    pub available: bool,
    pub why: Option<String>,
    pub pages: bool,
    pub left: i64,
    pub stopped: Option<String>,
    pub on: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Overview {
    pub today: String,
    pub states: i64,
    pub countries: i64,
    pub to_write: i64,
    pub written: i64,
    pub mailed: i64,
    pub answered: i64,
    pub owed: i64,
    pub received: i64,
    pub need_us: i64,
    pub need_intl: i64,
    pub stock_us: Option<i64>,
    pub stock_intl: Option<i64>,
    pub postage_us: i64,
    pub postage_intl: i64,
    pub check: i64,
    pub overdue: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Card {
    pub id: i64,
    pub call: String,
    pub name: String,
    pub place: String,
    pub state: String,
    pub entity: String,
    pub route: String,
    pub via: String,
    /// Who the card is addressed to: the station, or its manager.
    pub mail_to: String,
    pub reason: String,
    pub note: String,
    pub queued_at: Option<String>,
    pub written_at: Option<String>,
    pub sent_at: Option<String>,
    pub rcvd_at: Option<String>,
    pub postage_cents: Option<i64>,
    pub stamp: String,
    pub contacts: Vec<Contact>,
    pub waiting_days: Option<i64>,
    pub overdue: bool,
    /// Their card came and ours is still to go.
    pub owed: bool,
    pub no_reply: bool,
    pub busted: bool,
    pub away: Option<String>,
    pub verdict_label: String,
    /// The contacts their card confirms.
    pub theirs: Vec<Contact>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MarkRow {
    pub call: String,
    pub mark: String,
    pub reason: String,
    pub date: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct History {
    pub at: String,
    pub kind: String,
    pub words: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Station {
    #[serde(flatten)]
    pub row: Row,
    pub mark: Option<MarkRow>,
    pub all_contacts: Vec<Contact>,
    pub cards: Vec<Card>,
    pub files: Vec<File>,
    pub history: Vec<History>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SheetBox {
    pub no: u32,
    pub label: String,
    pub value: String,
    pub ticks: Vec<Tick>,
    pub lines: Vec<String>,
    pub missing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Sheet {
    pub card_id: i64,
    /// Contact rows the card has.
    pub rows: usize,
    pub call: String,
    pub to: String,
    /// Whoever the address is for, when there is one.
    pub name: Option<String>,
    pub boxes: Vec<SheetBox>,
    pub address: Vec<String>,
    pub stamp: String,
    pub problems: Vec<String>,
    pub remarks: Vec<String>,
    pub remark: String,
    pub contacts: Vec<Contact>,
    pub others: Vec<Contact>,
    pub written: bool,
    pub state: String,
    pub qrz_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Sheets {
    pub layout_damaged: bool,
    pub sheets: Vec<Sheet>,
    /// All there are: one sheet holds 200.
    pub total: usize,
    pub my_call: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct File {
    pub original: Option<String>,
    pub crop_damaged: bool,
    pub id: String,
    pub call: String,
    pub kind: String,
    pub source: String,
    pub mime: String,
    pub name: String,
    pub note: String,
    pub uploaded_at: String,
    pub qso_id: Option<i64>,
    pub contact: Option<Contact>,
    pub pair_id: Option<String>,
    pub rotate: i64,
    pub crop: Option<Crop>,
    pub candidates: Vec<Contact>,
    pub legacy: bool,
    pub state: Option<String>,
    pub country: Option<String>,
    pub year: Option<String>,
    pub url: String,
    pub thumb_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Files {
    pub files: Vec<File>,
    pub total: usize,
    pub deleted: Vec<File>,
    pub unmatched: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Uploaded {
    pub file: Option<File>,
    pub duplicate: bool,
    pub received: bool,
    pub mark_cleared: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Rate {
    pub name: String,
    pub settled: i64,
    pub answered: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Year {
    pub year: String,
    pub mailed: i64,
    pub cents: i64,
    pub received: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stats {
    pub years: Vec<Year>,
    pub overall: Rate,
    pub median_days: Option<i64>,
    pub by_country: Vec<Rate>,
    pub by_verdict: Vec<Rate>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StateGot {
    pub state: String,
    pub name: String,
    pub call: Option<String>,
    pub date: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CountryGot {
    pub entity: String,
    pub call: String,
    pub date: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Awards {
    pub states: Vec<StateGot>,
    pub countries: Vec<CountryGot>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Field {
    pub no: u32,
    pub label: String,
    pub value: String,
    pub format: String,
    pub preprinted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Layout {
    pub width_in: f64,
    pub height_in: f64,
    pub contact_rows: u32,
    pub address_lines: u32,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub stock_us: Option<i64>,
    pub stock_intl: Option<i64>,
    pub postage_us: i64,
    pub postage_intl: i64,
    pub layout: Layout,
    pub layout_damaged: bool,
    pub fetch: bool,
    pub fetching: Fetch,
}

const P: &str = "/api/qsl/desk";

pub async fn get_<T: DeserializeOwned>(what: &str) -> ApiResult<T> {
    get(&format!("{P}/{what}")).await
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Tick {
    pub key: String,
    pub label: String,
    pub on: bool,
}

pub async fn put_(what: &str, b: &Value) -> ApiResult<Value> {
    put(&format!("{P}/{what}"), b).await
}
pub async fn post_(what: &str, b: &Value) -> ApiResult<Value> {
    post(&format!("{P}/{what}"), b).await
}
pub async fn delete_(what: &str) -> ApiResult<Value> {
    delete(&format!("{P}/{what}")).await
}
pub async fn station(call: &str) -> ApiResult<Station> {
    get_(&format!("station?call={}", enc(call))).await
}
pub async fn upload(pairs: &[(&str, String)], bytes: &js_sys::ArrayBuffer) -> ApiResult<Uploaded> {
    post_buffer(&format!("{P}/files{}", query(pairs)), bytes).await
}
/// A HEIC as it came, kept beside the picture made from it.
pub async fn put_original(id: &str, heic: &js_sys::ArrayBuffer) -> ApiResult<Value> {
    put_buffer(&format!("{P}/file/{id}/original"), heic).await
}
/// The small JPEG the gallery shows.
pub async fn put_thumb(id: &str, jpeg: &web_sys::Blob) -> ApiResult<()> {
    let unreachable = || ApiError {
        status: 0,
        message: "Could not reach the w1giv server.".into(),
        body: None,
    };
    let res = gloo_net::http::RequestBuilder::new(&format!("{P}/file/{id}/thumb"))
        .method(gloo_net::http::Method::PUT)
        .header("X-W1GIV", "1")
        .header("Content-Type", "image/jpeg")
        .body(jpeg)
        .map_err(|_| unreachable())?
        .send()
        .await
        .map_err(|_| unreachable())?;
    if res.ok() { Ok(()) } else { Err(unreachable()) }
}
