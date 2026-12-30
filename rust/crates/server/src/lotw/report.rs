//! `src/lotw/report.ts`: the `lotwreport.adi` download and its checks.

use regex::Regex;
use std::sync::LazyLock;
use w1giv_core::adif::{AdifRecord, parse_adif};
use w1giv_core::jsutil;

pub struct ReportResult {
    pub records: Vec<AdifRecord>,
    pub watermark: Option<String>,
}

/// What can go wrong; `Display` is the message the TypeScript's error has.
#[derive(Debug)]
pub struct SyncError(pub String);

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> Self {
        SyncError(e.to_string())
    }
}

impl From<crate::log::LogError> for SyncError {
    fn from(e: crate::log::LogError) -> Self {
        SyncError(e.message())
    }
}

/// How `fetch` words a failure to connect, and a timeout (the retry check reads these words).
pub fn net_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout".into()
    } else {
        "fetch failed".into()
    }
}

pub struct Creds<'a> {
    pub username: &'a str,
    pub password: &'a str,
    pub base_url: &'a str,
}

pub fn fetch_report(c: &Creds, kind: &str, since: Option<&str>) -> Result<ReportResult, SyncError> {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("login", c.username)
        .append_pair("password", c.password)
        .append_pair("qso_query", "1")
        .append_pair("qso_qsl", if kind == "qsls" { "yes" } else { "no" })
        .append_pair("qso_qsldetail", "yes")
        .append_pair("qso_mydetail", "yes")
        .append_pair("qso_withown", "yes");
    let since = since.unwrap_or("1900-01-01");
    q.append_pair(
        if kind == "qsls" {
            "qso_qslsince"
        } else {
            "qso_qsorxsince"
        },
        since,
    );
    let url = format!("{}/lotwuser/lotwreport.adi?{}", c.base_url, q.finish());
    let time = std::time::Duration::from_secs(600);
    let client = crate::http::secret_blocking()
        .timeout(time)
        // the password is in the query: a redirect must not carry it on as a Referer (`fetch` sends none)
        .build()
        .map_err(|e| SyncError(e.to_string()))?;
    let res = client
        .get(&url)
        .header("User-Agent", "w1giv-station-manager")
        .send()
        .map_err(|e| SyncError(net_error(&e)))?;
    if !res.status().is_success() {
        return Err(SyncError(format!(
            "LoTW report HTTP {}",
            res.status().as_u16()
        )));
    }
    let body = crate::http::read_blocking(res, crate::http::LOG, time)
        .map_err(|e| SyncError(e.words(net_error)))?;
    parse_report(&body)
}

static EOH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<eoh>").unwrap());
static AUTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)password incorrect|username/password").unwrap());

pub fn parse_report(body: &[u8]) -> Result<ReportResult, SyncError> {
    // the Latin-1 view of the bytes, as `toString('latin1')`
    let text: String = body.iter().map(|&b| b as char).collect();
    if !EOH.is_match(&text) {
        if AUTH.is_match(&text) {
            return Err(SyncError("LoTW rejected the username/password".into()));
        }
        return Err(SyncError(
            "LoTW returned something that is not an ADIF report".into(),
        ));
    }
    let file = parse_adif(body);
    let records: Vec<AdifRecord> = file
        .records
        .into_iter()
        .filter(|r| r.get("CALL").is_some_and(|c| !c.is_empty()))
        .collect();
    // Number(header ?? NaN): an empty text is 0
    let declared = file
        .header
        .get("APP_LOTW_NUMREC")
        .map(|s| jsutil::number(s))
        .unwrap_or(f64::NAN);
    if declared.is_finite() && declared != records.len() as f64 {
        return Err(SyncError(format!(
            "LoTW report truncated: header says {} records, got {}",
            jsutil::number_to_string(declared),
            records.len()
        )));
    }
    let watermark = file
        .header
        .get("APP_LOTW_LASTQSL")
        .or_else(|| file.header.get("APP_LOTW_LASTQSORX"))
        .map(|s| jsutil::trim(s).to_string())
        .filter(|s| !s.is_empty());
    Ok(ReportResult { records, watermark })
}
