//! Logging by hand, imports and exports (web/src/api.ts: checkEntry, addEntry, imports, undoImport, restoreQso, qsoIds, ...).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct EntryStation {
    pub id: String,
    pub name: String,
    pub callsign: String,
    pub grid: String,
    pub kind: String,
    pub archive: bool,
    pub upload: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub grid: String,
    pub kind: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub rig: String,
    pub antenna: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct EntryCheck {
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    pub station: Option<EntryStation>,
    pub fate: String,
    pub choices: Vec<Choice>,
    pub defaults: Defaults,
    pub duplicates: Vec<Qso>,
    pub duplicate: bool,
    /// The normalised record the server would store (CALL, BAND, MODE ...).
    pub rec: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Added {
    pub id: i64,
    pub qso: Qso,
    pub station: Option<EntryStation>,
    pub fate: String,
}
pub async fn check_entry(e: &Value) -> ApiResult<EntryCheck> {
    post("/api/logentry/check", e).await
}
pub async fn add_entry(e: &Value) -> ApiResult<Added> {
    post("/api/logentry", e).await
}
pub async fn restore(undo: i64) -> ApiResult<Value> {
    post_empty(&format!("/api/qsos/restore/{undo}")).await
}
pub async fn qso_ids(pairs: &[(&str, String)]) -> ApiResult<Vec<i64>> {
    let v: Value = get(&format!("/api/logentry/ids{}", query(pairs))).await?;
    Ok(v.get("ids")
        .and_then(|i| i.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default())
}
pub async fn export_ids(ids: &[i64]) -> ApiResult<String> {
    Ok(request_raw(
        "POST",
        "/api/logentry/export",
        Some(("application/json".into(), json!({ "ids": ids }).to_string())),
    )
    .await?
    .text)
}
pub fn adif_url(pairs: &[(&str, String)]) -> String {
    let p: Vec<(&str, String)> = pairs
        .iter()
        .filter(|(k, _)| *k != "limit" && *k != "offset")
        .cloned()
        .collect();
    format!("/api/qsos.adi{}", query(&p))
}
pub async fn held_count() -> i64 {
    match get::<Value>("/api/wsjtx/pending").await {
        Ok(v) => v
            .get("pending")
            .and_then(|p| p.as_array())
            .map(|a| a.len() as i64)
            .unwrap_or(0),
        Err(_) => 0,
    }
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Held {
    pub call: String,
    pub why: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Imported {
    pub added: i64,
    pub merged: i64,
    pub skipped: i64,
    pub records: i64,
    pub held: Vec<Held>,
    pub held_count: i64,
}
pub async fn import_adif(name: &str, buf: &js_sys::ArrayBuffer) -> ApiResult<Imported> {
    post_buffer(&format!("/api/import?name={}", enc(name)), buf).await
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub id: i64,
    pub call: String,
    pub reason: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UndoInfo {
    pub remove: i64,
    pub kept: Vec<Kept>,
    pub gone: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportRecord {
    pub id: i64,
    pub at: String,
    pub file: String,
    pub records: i64,
    pub added: i64,
    pub merged: i64,
    pub skipped: i64,
    pub filled: i64,
    pub by_station: BTreeMap<String, i64>,
    pub undone_at: Option<String>,
    pub undo: UndoInfo,
}
pub async fn imports() -> ApiResult<Vec<ImportRecord>> {
    let v: Value = get("/api/logentry/imports").await?;
    Ok(serde_json::from_value(v.get("imports").cloned().unwrap_or(json!([]))).unwrap_or_default())
}
pub async fn undo_import(id: i64) -> ApiResult<ImportRecord> {
    post_empty(&format!("/api/logentry/imports/{id}/undo")).await
}
/// A QSO's neighbours in the list it was opened from.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Neighbors {
    pub newer: Option<i64>,
    pub older: Option<i64>,
    pub index: i64,
    pub total: i64,
}
pub async fn neighbors(id: i64, pairs: &[(&str, String)]) -> ApiResult<Neighbors> {
    get(&format!("/api/logentry/neighbors/{id}{}", query(pairs))).await
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Edited {
    pub id: i64,
    pub busted: Option<i64>,
    pub qso: Qso,
}
/// An unsent QSO changes in place; a sent one whose call, band, mode or time changes comes back as a new id (the old one busted).
pub async fn edit_qso(q: &Qso, e: &serde_json::Map<String, Value>) -> ApiResult<Edited> {
    let mut b = e.clone();
    b.insert(
        "expect".into(),
        json!({ "call": q.call, "updated": q.updated }),
    );
    put(&format!("/api/logentry/{}", q.id), &Value::Object(b)).await
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Deleted {
    pub deleted: bool,
    pub busted: bool,
    pub undo: Option<i64>,
}
pub async fn delete_qso(q: &Qso) -> ApiResult<Deleted> {
    delete(&format!(
        "/api/qsos/{}{}",
        q.id,
        query(&[
            ("call", q.call.clone()),
            ("updated", q.updated.clone().unwrap_or_default())
        ])
    ))
    .await
}
pub async fn unbust(id: i64) -> ApiResult<Value> {
    post_empty(&format!("/api/qsos/{id}/unbust")).await
}
