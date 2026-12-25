//! QRZ Logbook: GET /api/qrz (per station: linked, counts, last run) and POST /api/qrz/sync (web/src/api/qrz.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct BookRun {
    pub station: String,
    pub ok: bool,
    pub uploaded: i64,
    pub duplicates: i64,
    pub errors: i64,
    pub left: i64,
    pub confirmed: i64,
    pub matched: i64,
    pub unmatched: i64,
    pub error: Option<String>,
    pub at: Option<String>,
    pub deleted: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Run {
    pub ok: bool,
    pub books: Vec<BookRun>,
    pub started: String,
    pub finished: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub total: i64,
    pub new: i64,
    pub uploaded: i64,
    pub confirmed: i64,
    pub error: i64,
    pub skip: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BookInfo {
    pub callsign: Option<String>,
    pub count: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QrzStation {
    pub station: String,
    pub name: String,
    pub callsign: String,
    pub archive: bool,
    pub linked: bool,
    pub key_hint: Option<String>,
    pub counts: Counts,
    pub book: Option<BookInfo>,
    pub last_run: Option<BookRun>,
    pub last_error: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QrzState {
    pub running: bool,
    pub last_run: Option<Run>,
    pub stations: Vec<QrzStation>,
}
pub async fn state() -> ApiResult<QrzState> {
    get("/api/qrz").await
}
/// Ok(Some(run)) when it finished quickly, Ok(None) on 202 (still running: poll state()).
pub async fn sync() -> ApiResult<Option<Run>> {
    let r = request_raw("POST", "/api/qrz/sync", None).await?;
    if r.status == 202 {
        return Ok(None);
    }
    Ok(Some(decode(&r)?))
}
/// One run in a sentence: "12 uploaded, 3 new confirmations".
pub fn run_line(r: &Run) -> String {
    let sum = |f: fn(&BookRun) -> i64| r.books.iter().map(f).sum::<i64>();
    let mut parts = vec![
        format!("{} uploaded", sum(|b| b.uploaded) + sum(|b| b.duplicates)),
        format!("{} new confirmations", sum(|b| b.confirmed)),
    ];
    if sum(|b| b.errors) > 0 {
        parts.push(format!("{} refused", sum(|b| b.errors)));
    }
    if sum(|b| b.left) > 0 {
        parts.push(format!("{} left for the next run", sum(|b| b.left)));
    }
    if sum(|b| b.unmatched) > 0 {
        parts.push(format!(
            "{} QRZ records not in the log",
            sum(|b| b.unmatched)
        ));
    }
    let deleted = sum(|b| b.deleted.unwrap_or(0));
    if deleted > 0 {
        parts.push(format!("{deleted} deleted"));
    }
    let stopped: Vec<String> = r
        .books
        .iter()
        .filter_map(|b| b.error.as_ref().map(|e| format!("{}: {e}", b.station)))
        .collect();
    format!(
        "QRZ sync {}: {}.{}",
        if r.ok { "finished" } else { "had a problem" },
        parts.join(", "),
        if stopped.is_empty() {
            String::new()
        } else {
            format!(" {}.", stopped.join(". "))
        }
    )
}
