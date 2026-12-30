//! `pull`, `upload`, `stuckUploads` and `lotwSync` of `src/sync.ts`.

use super::report::{Creds, SyncError, fetch_report};
use super::tqsl::{CertInfo, list_certificates, sign_and_upload};
use super::{Cfg, head, now_iso, now_ms, tail};
use crate::db::{self, QsoFilter, QsoRow};
use crate::log::Log;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;
use w1giv_core::adif::{AdifRecord, iso_ms};
use w1giv_core::config::Station;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::log::{JsDate, iso_from_ms, parse_js_date};
use w1giv_core::qso::upload_problem;
use w1giv_core::stations::{base_call, local_day};

/// How long LoTW gets to show an upload before the QSO goes back in the queue.
pub const STUCK_HOURS: i64 = 72;

/// `PullSummary`.
#[derive(Debug, Clone, Default)]
pub struct PullSummary {
    pub qsos: usize,
    pub qsls: usize,
    pub new_to_log: usize,
    pub new_qsls: usize,
}

impl PullSummary {
    pub fn json(&self) -> Value {
        json!({ "qsos": self.qsos, "qsls": self.qsls, "newToLog": self.new_to_log, "newQsls": self.new_qsls })
    }
}

/// `clock()`: now, or `W1GIV_FAKE_NOW`.
fn clock_ms() -> i64 {
    std::env::var("W1GIV_FAKE_NOW")
        .ok()
        .filter(|v| !v.is_empty())
        .and_then(|v| w1giv_core::adif::iso_ms(&v))
        .unwrap_or_else(now_ms)
}

/// Whether LoTW may be asked for what came after `mark` ("YYYY-MM-DD HH:MM:SS", or the date alone): a real time, no
/// later than a day from `now`. A later one would end all downloads until that day, without a word.
fn usable_mark(mark: &str, now: i64) -> bool {
    static SHAPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\d{4}-\d{2}-\d{2}( \d{2}:\d{2}:\d{2})?$").expect("a fixed pattern")
    });
    let full = if mark.len() == 10 {
        format!("{mark} 00:00:00")
    } else {
        mark.to_string()
    };
    SHAPE.is_match(mark)
        && chrono::NaiveDateTime::parse_from_str(&full, "%Y-%m-%d %H:%M:%S")
            .is_ok_and(|t| t.and_utc().timestamp_millis() <= now + 86_400_000)
}

/// `pull`.
pub fn pull(cfg: &Cfg, log: &Log) -> Result<PullSummary, SyncError> {
    let (Some(username), Some(password)) = (cfg.username.as_deref(), cfg.password.as_deref())
    else {
        return Err(SyncError(
            "LOTW_USERNAME / LOTW_PASSWORD are not set".into(),
        ));
    };
    let creds = Creds {
        username,
        password,
        base_url: &cfg.base_url,
    };
    let mut sum = PullSummary::default();
    let asked = now_iso();
    for kind in ["qsos", "qsls"] {
        let key = format!("lotw.{kind}.since");
        // a mark kept before it was checked is judged too: a full download, not silence until its date
        let since = log.get_state(&key).filter(|w| usable_mark(w, clock_ms()));
        let r = fetch_report(&creds, kind, since.as_deref())?;
        log.c.execute_batch("BEGIN IMMEDIATE")?;
        let mut run = || -> Result<(), SyncError> {
            for rec in &r.records {
                let Some((created, new_qsl)) = log.apply_lotw_record(rec)? else {
                    continue;
                };
                if created {
                    sum.new_to_log += 1;
                }
                if new_qsl {
                    sum.new_qsls += 1;
                }
            }
            match &r.watermark {
                Some(w) if usable_mark(w, clock_ms()) => log.set_state(&key, w)?,
                Some(_) => {
                    let said = format!(
                        "LoTW's {kind} download gave a date for the next one that is no date or lies ahead: the one before is kept"
                    );
                    log.event("pull", false, &said, None)?;
                }
                None => {}
            }
            log.c.execute_batch("COMMIT")?;
            Ok(())
        };
        if let Err(e) = run() {
            let _ = log.c.execute_batch("ROLLBACK");
            return Err(e);
        }
        if kind == "qsos" {
            sum.qsos = r.records.len();
        } else {
            sum.qsls = r.records.len();
        }
    }
    log.set_state(PULLED, &asked)?;
    prune_unanswered(log)?;
    log.event(
        "pull",
        true,
        &format!(
            "LoTW: {} QSOs and {} QSLs downloaded, {} new to the log, {} new confirmations",
            sum.qsos, sum.qsls, sum.new_to_log, sum.new_qsls
        ),
        Some(&sum.json()),
    )?;
    Ok(sum)
}

// A POST to LoTW that no answer came back for (the server stopped, the connection broke) may have arrived. What it
// held is not sent again for an hour, and then only once a download made after it has not shown it.
const UNANSWERED: &str = "lotw.unanswered";
const PULLED: &str = "lotw.pulled";
pub const UNANSWERED_WAIT_MS: i64 = 3_600_000;
/// The same, shortened for tests.
fn wait_ms() -> i64 {
    std::env::var("W1GIV_UNANSWERED_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(UNANSWERED_WAIT_MS)
}

/// How far ahead of this clock a kept time may be before it is taken for a wrong clock's.
const AHEAD_MS: i64 = 2 * 60_000;
/// The start of every `meaning` and event about contacts that wait (`WAITING_WORDS`).
pub const WAITING_WORDS: &str = "waiting for LoTW to show them";

fn date_ms(text: &str, tz: Option<&str>) -> Option<i64> {
    match parse_js_date(text, tz) {
        JsDate::Ms(ms) => Some(ms),
        _ => None,
    }
}

/// QSO id to the time of the POST that had it and got no answer. What does not read as a time is dropped, and a time
/// from a clock that ran ahead counts from now, so nothing waits for that clock's date.
fn unanswered(log: &Log) -> Map<String, Value> {
    let Some(Value::Object(kept)) = log.get_state(UNANSWERED).and_then(|v| db::js_value(&v)) else {
        return Map::new();
    };
    let now = now_ms();
    let mut out = Map::new();
    let mut changed = false;
    for (id, at) in kept {
        match at.as_str().and_then(|a| date_ms(a, log.tz)) {
            None => changed = true,
            Some(t) if t > now + AHEAD_MS => {
                out.insert(id, json!(iso_from_ms(now)));
                changed = true;
            }
            Some(_) => {
                out.insert(id, at);
            }
        }
    }
    if changed {
        // a busy log: the next look writes it
        let _ = save_unanswered(log, &out);
    }
    out
}

/// Take out what needs no waiting any more: a contact LoTW has shown (or that was marked uploaded), one that is gone.
fn prune_unanswered(log: &Log) -> Result<(), SyncError> {
    let mut m = unanswered(log);
    let mut n = resent(log);
    let before = m.len();
    let mut gone = vec![];
    for id in m.keys() {
        let q = match id.parse::<i64>() {
            Ok(n) => log.qso(n)?,
            Err(_) => None,
        };
        if !q.is_some_and(|q| q.lotw_status == "new" && !q.is_busted()) {
            gone.push(id.clone());
        }
    }
    for id in gone {
        m.shift_remove(&id);
    }
    if m.len() != before {
        save_unanswered(log, &m)?;
    }
    let counted = n.len();
    n.retain(|id, _| m.contains_key(id));
    if n.len() != counted {
        save_by_id(log, RESENT, &n)?;
    }
    Ok(())
}

/// When the sync should look again at contacts that wait.
pub struct Waiting {
    /// Until the first of them may go.
    pub in_ms: i64,
    /// One could have gone already and did not.
    pub due: bool,
    pub count: usize,
}

/// `waitingRetry`: none when nothing waits.
pub fn waiting_retry(log: &Log) -> Option<Waiting> {
    let now = now_ms();
    let n = resent(log);
    // what has had its tries goes at the nightly run: no retry is set for it
    let sent: Vec<i64> = unanswered(log)
        .iter()
        .filter(|(id, _)| {
            id.parse().ok().is_some_and(|i| {
                tries(&n, i) < RESENDS
                    && log
                        .qso(i)
                        .ok()
                        .flatten()
                        .is_some_and(|q| q.lotw_status == "new")
            })
        })
        .filter_map(|(_, at)| date_ms(at.as_str()?, log.tz))
        .collect();
    if sent.is_empty() {
        return None;
    }
    let later = sent
        .iter()
        .map(|t| t + wait_ms() - now)
        .filter(|ms| *ms > 0)
        .min();
    Some(Waiting {
        in_ms: later.map_or(wait_ms(), |ms| ms + wait_ms().min(1000)),
        due: later.is_none(),
        count: sent.len(),
    })
}

fn save_unanswered(log: &Log, m: &Map<String, Value>) -> Result<(), SyncError> {
    save_by_id(log, UNANSWERED, m)
}

/// An object keyed by QSO id in the state table; no row when it is empty.
fn save_by_id(log: &Log, key: &str, m: &Map<String, Value>) -> Result<(), SyncError> {
    if m.is_empty() {
        log.c.execute("DELETE FROM state WHERE k = ?", [key])?;
    } else {
        // the ids in their order, as the TypeScript server writes an object with numbers for keys
        let mut by_id: Vec<(&String, &Value)> = m.iter().collect();
        by_id.sort_by_key(|(id, _)| id.parse::<i64>().unwrap_or(i64::MAX));
        let m: Map<String, Value> = by_id
            .into_iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        log.set_state(key, &jsutil::to_json(&Value::Object(m)).unwrap_or_default())?;
    }
    Ok(())
}

/// Who started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The nightly schedule, or its catch-up after a restart.
    Nightly,
    /// A retry, the inbox, a certificate: nobody asked for it by hand.
    Auto,
    Hand,
}

/// QSO id to how often a POST of it was made again by itself (not by hand, not the nightly run) after one that got no
/// answer, since the last nightly run.
const RESENT: &str = "lotw.resent";
/// So many and no more, until the next nightly run: LoTW may have each of them.
const RESENDS: i64 = 2;

fn resent(log: &Log) -> Map<String, Value> {
    match log.get_state(RESENT).and_then(|v| db::js_value(&v)) {
        Some(Value::Object(m)) => m.into_iter().filter(|(_, v)| v.is_number()).collect(),
        _ => Map::new(),
    }
}

fn tries(m: &Map<String, Value>, id: i64) -> i64 {
    m.get(&id.to_string())
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as i64
}

fn utc(ms: i64) -> String {
    let t = iso_from_ms(ms);
    format!("{} {} UTC", &t[..10], &t[11..16])
}

/// What sends a contact that has had its tries, posted last at `at`.
fn nightly_after(cfg: &Cfg, at: i64, tz: Option<&str>) -> String {
    let now = now_ms();
    let open = at + wait_ms();
    let next = now + super::schedule::ms_until(&cfg.sync_at, now, tz);
    // a nightly run within the hour cannot send it: it gives the tries back, and the first sync after the hour does
    if next < open {
        format!("sent again by the first sync after {}", utc(open))
    } else {
        format!("sent again by the nightly sync at {}", utc(next))
    }
}

/// Where the date of the nightly slot whose run cleared the counts is kept.
const RESENT_SLOT: &str = "lotw.resent.slot";

/// The first nightly run of a slot gives the tries back. A later one for the same slot (the server was stopped in it
/// and caught up again) is like any other run that starts by itself, or stops would post every hour.
fn first_of_slot(cfg: &Cfg, log: &Log) -> Result<bool, SyncError> {
    // a minute on: a timer that fires a moment early is still its own slot
    let slot = iso_from_ms(super::schedule::last_slot(
        &cfg.sync_at,
        now_ms() + 60_000,
        log.tz,
    ));
    if log.get_state(RESENT_SLOT).as_deref() == Some(slot.as_str()) {
        return Ok(false);
    }
    // the slot last: when only one of the two gets written, the tries are given back again, not lost for a night
    save_by_id(log, RESENT, &Map::new())?;
    log.set_state(RESENT_SLOT, &slot)?;
    Ok(true)
}

/// Contacts wait and all of them have had their tries: a sync before the nightly one only looks.
pub fn only_capped(log: &Log) -> bool {
    let at = unanswered(log);
    let n = resent(log);
    let filter = QsoFilter {
        lotw_status: Some("new".into()),
        ..Default::default()
    };
    let Ok(queued) = db::qsos(log.c, &filter) else {
        return false;
    };
    let mut queued = queued.iter().filter(|r| !r.is_busted()).peekable();
    queued.peek().is_some()
        && queued.all(|r| at.contains_key(&r.id.to_string()) && tries(&n, r.id) >= RESENDS)
}

/// When each QSO that still has to wait was sent.
fn still_waiting(log: &Log) -> HashMap<i64, String> {
    let pulled = log.get_state(PULLED).and_then(|v| iso_ms(&v));
    unanswered(log)
        .into_iter()
        .filter_map(|(id, at)| {
            let at = at.as_str()?.to_string();
            let sent = date_ms(&at, log.tz)?;
            let wait = now_ms() - sent < wait_ms() || pulled.is_none_or(|p| p <= sent);
            let id = id.parse().ok()?;
            wait.then_some((id, at))
        })
        .collect()
}

/// `UploadSummary`.
#[derive(Debug, Clone)]
pub struct UploadSummary {
    pub station: String,
    pub count: usize,
    pub ok: bool,
    pub sent: bool,
    pub meaning: String,
    pub code: Option<i32>,
}

impl UploadSummary {
    fn new(station: &str, count: usize, ok: bool, meaning: &str) -> Self {
        UploadSummary {
            station: station.into(),
            count,
            ok,
            sent: false,
            meaning: meaning.into(),
            code: None,
        }
    }
    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("station".into(), json!(self.station));
        m.insert("count".into(), json!(self.count));
        m.insert("ok".into(), json!(self.ok));
        m.insert("sent".into(), json!(self.sent));
        m.insert("meaning".into(), json!(self.meaning));
        if let Some(c) = self.code {
            m.insert("code".into(), json!(c));
        }
        Value::Object(m)
    }
}

static TRANSIENT_ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)fetch failed|ETIMEDOUT|ECONNRESET|ECONNREFUSED|ENOTFOUND|EAI_AGAIN|timed? ?out|aborted|socket hang up|LoTW busy").unwrap()
});

/// `transientFailure` of an error.
pub fn transient_error(msg: &str) -> bool {
    TRANSIENT_ERROR.is_match(msg)
}

/// `transientFailure` of a result: an upload that failed with "no connection" or "LoTW busy".
pub fn transient_uploads(uploads: &[UploadSummary]) -> bool {
    uploads
        .iter()
        .any(|u| !u.ok && matches!(u.code, Some(11) | Some(13)))
}

/// A profile's dates are local days; certificate dates are UTC days.
fn in_range(ts: &str, from: Option<&str>, to: Option<&str>, utc: bool, tz: Option<&str>) -> bool {
    let day = if utc {
        head(ts, 10)
    } else {
        local_day(ts, tz).unwrap_or_default()
    };
    from.is_none_or(|f| f.is_empty() || day.as_str() >= f)
        && to.is_none_or(|t| t.is_empty() || day.as_str() <= t)
}

fn valid_date(d: Option<&str>) -> Option<&str> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());
    d.filter(|d| RE.is_match(d) && !d.starts_with("0000"))
}

/// `certificateFor`.
pub fn certificate_for<'a>(certs: &'a [CertInfo], call: &str) -> Option<&'a CertInfo> {
    let active: Vec<&CertInfo> = certs.iter().filter(|c| c.status == "active").collect();
    let up = call.to_uppercase();
    active
        .iter()
        .find(|c| c.call.to_uppercase() == up)
        .or_else(|| {
            active
                .iter()
                .find(|c| c.call.to_uppercase() == base_call(&up))
        })
        .copied()
}

/// The ids of the rows in a signed log about to be posted; None when it does not read as exactly some of them.
fn signed_rows(gz: &[u8], rows: &[QsoRow]) -> Option<Vec<i64>> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_string(&mut text)
        .ok()?;
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<Rec_Type:8>tCONTACT").unwrap());
    let mut ids = vec![];
    // one pattern per field, built once: a log can hold thousands of contacts
    static FIELDS: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
        ["CALL", "BAND", "QSO_DATE", "QSO_TIME"]
            .map(|k| (k, Regex::new(&format!(r"(?i)<{k}:(\d+)(?::\w)?>")).unwrap()))
            .into()
    });
    for c in SPLIT.split(&text).skip(1) {
        let get = |k: &str| -> String {
            let re = &FIELDS.iter().find(|(name, _)| *name == k).unwrap().1;
            match re.captures(c) {
                Some(m) => {
                    let end = m.get(0).unwrap().end();
                    let n: usize = m[1].parse().unwrap_or(0);
                    c.chars()
                        .skip(c[..end].chars().count())
                        .take(n)
                        .collect::<String>()
                        .to_uppercase()
                }
                None => String::new(),
            }
        };
        let (call, band, date, time) = (get("CALL"), get("BAND"), get("QSO_DATE"), get("QSO_TIME"));
        let ts = format!("{date}T{time}");
        let hits: Vec<&QsoRow> = rows
            .iter()
            .filter(|r| r.call == call && r.band == band && r.ts == ts)
            .collect();
        if hits.len() != 1 {
            return None;
        }
        ids.push(hits[0].id);
    }
    (!ids.is_empty()).then_some(ids)
}

fn us_cq_zone(state: &str) -> Option<f64> {
    let s = jsutil::trim(state).to_uppercase();
    let z = match s.as_str() {
        "WA" | "OR" | "CA" | "NV" | "ID" | "UT" | "AZ" => 3,
        "MT" | "WY" | "CO" | "NM" | "ND" | "SD" | "NE" | "KS" | "OK" | "TX" | "MN" | "IA"
        | "MO" | "AR" | "LA" | "WI" | "IL" | "MI" | "IN" | "OH" | "KY" | "TN" | "MS" | "AL" => 4,
        "ME" | "NH" | "VT" | "MA" | "RI" | "CT" | "NY" | "NJ" | "PA" | "DE" | "MD" | "DC"
        | "VA" | "WV" | "NC" | "SC" | "GA" | "FL" => 5,
        "AK" => 1,
        "HI" => 31,
        _ => return None,
    };
    Some(f64::from(z))
}

pub(crate) fn us_itu_zone(grid: &str) -> Option<f64> {
    let ll = w1giv_core::geo::grid_to_lat_lon(grid)?;
    Some(if ll.lon < -110.0 {
        6.0
    } else if ll.lon < -90.0 {
        7.0
    } else {
        8.0
    })
}

struct Group {
    loc: Station,
    mobile: bool,
    rows: Vec<QsoRow>,
}

/// `mobileGroups`: a mobile profile's queued QSOs by where they were made.
fn mobile_groups(log: &Log, st: &Station, rows: &[QsoRow]) -> Result<Vec<Group>, SyncError> {
    static GRID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^[A-R]{2}\d{2}([A-X]{2})?$").unwrap());
    static ST_PRE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[A-Z]{2},").unwrap());
    let mut by: Vec<(String, Group)> = vec![];
    let (mut missing, mut no_state) = (0, 0);
    for r in rows {
        let f = r.full_fields();
        let grid =
            jsutil::trim(f.get("MY_GRIDSQUARE").map(String::as_str).unwrap_or("")).to_string();
        if !GRID.is_match(&grid) {
            missing += 1;
            continue;
        }
        let cnty = f.get("MY_CNTY").map(String::as_str).unwrap_or("");
        let st_txt =
            jsutil::trim(f.get("MY_STATE").map(String::as_str).unwrap_or("")).to_uppercase();
        let state: Option<String> = if !st_txt.is_empty() {
            Some(st_txt)
        } else if ST_PRE.is_match(cnty) {
            Some(head(cnty, 2).to_uppercase())
        } else {
            None
        };
        let county = jsutil::trim(&ST_PRE.replace(cnty, "")).to_string();
        let county = (!county.is_empty()).then_some(county);
        let us = st.dxcc.0 == 291.0;
        if us && state.is_none() {
            no_state += 1;
            continue;
        }
        let g = format!(
            "{}{}",
            head(&grid, 4).to_uppercase(),
            grid.chars()
                .skip(4)
                .take(2)
                .collect::<String>()
                .to_lowercase()
        );
        let key = format!(
            "{g}|{}|{}",
            state.as_deref().unwrap_or(""),
            county.as_deref().unwrap_or("")
        );
        if !by.iter().any(|(k, _)| *k == key) {
            let name = [
                Some(
                    st.tqsl_location
                        .clone()
                        .unwrap_or_else(|| format!("{} mobile", st.callsign)),
                ),
                Some(g.clone()),
                state.clone(),
                county.clone(),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
            let cq = if us {
                state.as_deref().and_then(us_cq_zone)
            } else {
                None
            }
            .map(Num)
            .or(st.cq_zone);
            let itu = if us { us_itu_zone(&g) } else { None }
                .map(Num)
                .or(st.itu_zone);
            let mut loc = st.clone();
            loc.grid = g.clone();
            loc.state = state.clone();
            loc.county = county.clone();
            loc.cq_zone = cq;
            loc.itu_zone = itu;
            loc.tqsl_location = Some(name);
            by.push((
                key.clone(),
                Group {
                    loc,
                    mobile: true,
                    rows: vec![],
                },
            ));
        }
        by.iter_mut()
            .find(|(k, _)| *k == key)
            .unwrap()
            .1
            .rows
            .push(r.clone());
    }
    if missing > 0 {
        log.event(
            "upload",
            false,
            &format!(
                "{}: {missing} mobile QSOs have no MY_GRIDSQUARE and stay queued",
                st.id
            ),
            None,
        )?;
    }
    if no_state > 0 {
        log.event(
            "upload",
            false,
            &format!(
                "{}: {no_state} mobile QSOs have no MY_STATE (TQSL needs the state of a US location) and stay queued",
                st.id
            ),
            None,
        )?;
    }
    Ok(by.into_iter().map(|(_, g)| g).collect())
}

/// `upload`.
pub fn upload(
    cfg: &Cfg,
    log: &Log,
    stations: &[Station],
    by: By,
) -> Result<Vec<UploadSummary>, SyncError> {
    upload_or_count(cfg, log, stations, by, false)
}

/// `upload`; with `dry` only what would be sent is counted (`w1giv upload --dry-run`).
pub fn upload_or_count(
    cfg: &Cfg,
    log: &Log,
    stations: &[Station],
    by: By,
    dry: bool,
) -> Result<Vec<UploadSummary>, SyncError> {
    // never without the sync lock: what it guards is that nothing is sent twice
    let path = log.c.path().unwrap_or("").to_string();
    let _lock = match crate::locks::held_id(&path, "sync") {
        Some(_) => None,
        None => {
            if !log.try_lock("sync", 120)? {
                return Err(SyncError(
                    "another sync is running (lock in the state table)".into(),
                ));
            }
            Some(crate::locks::Guard::new(log.c, "sync"))
        }
    };
    let mut out: Vec<UploadSummary> = vec![];
    let certs = if dry { vec![] } else { list_certificates(cfg)? };
    if !dry {
        prune_unanswered(log)?;
    }
    let tz = log.tz;
    for st in stations.iter().filter(|s| s.upload || s.archive) {
        let all: Vec<QsoRow> = db::qsos(
            log.c,
            &QsoFilter {
                station: Some(st.id.clone()),
                lotw_status: Some("new".into()),
                ..Default::default()
            },
        )?
        .into_iter()
        .filter(|r| !r.is_busted() && r.readable())
        .collect();
        let mut wrong: Vec<(i64, String, String)> = vec![];
        for r in &all {
            if let Some(why) = upload_problem(&r.full_fields(), now_ms()) {
                wrong.push((r.id, r.call.clone(), why));
            }
        }
        if !wrong.is_empty() && !dry {
            log.event(
                "upload",
                false,
                &format!(
                    "{}: {} QSOs do not add up and are not sent to LoTW, for example {}: {}",
                    st.id,
                    wrong.len(),
                    wrong[0].1,
                    wrong[0].2
                ),
                Some(&json!({ "wrong": wrong.iter().take(20).map(|(id, call, why)| json!({ "id": id, "call": call, "why": why })).collect::<Vec<_>>() })),
            )?;
        }
        let mut queued: Vec<QsoRow> = all
            .into_iter()
            .filter(|r| !wrong.iter().any(|w| w.0 == r.id))
            .collect();
        let waits = still_waiting(log);
        let at = unanswered(log);
        let count = resent(log);
        let capped = |id: i64| at.contains_key(&id.to_string()) && tries(&count, id) >= RESENDS;
        let held: Vec<i64> = queued
            .iter()
            .map(|r| r.id)
            .filter(|id| waits.contains_key(id) || (by == By::Auto && capped(*id)))
            .collect();
        queued.retain(|r| !held.contains(&r.id));
        for night in [false, true] {
            let these: Vec<i64> = held
                .iter()
                .copied()
                .filter(|id| capped(*id) == night)
                .collect();
            if these.is_empty() {
                continue;
            }
            let last = these
                .iter()
                .filter_map(|id| at.get(&id.to_string())?.as_str())
                .max()
                .and_then(|a| date_ms(a, tz))
                .unwrap_or_default();
            let then = if night {
                nightly_after(cfg, last, tz)
            } else {
                format!(
                    "sent again by the first sync after {}",
                    utc(last + wait_ms())
                )
            };
            let meaning = format!("{WAITING_WORDS}; sent {}, {then}", utc(last));
            if !dry {
                log.event(
                    "upload",
                    true,
                    &format!("{}: {} QSOs {meaning}", st.id, these.len()),
                    None,
                )?;
            }
            // no failure: nothing is wrong that a person could put right, and a retry or the nightly run sends them
            out.push(UploadSummary::new(&st.id, these.len(), true, &meaning));
        }
        if queued.is_empty() {
            continue;
        }
        let has_loc = st.tqsl_location.as_deref().is_some_and(|l| !l.is_empty());
        if !st.upload && !has_loc {
            log.event(
                "upload",
                false,
                &format!(
                    "{}: {} QSOs queued on an archived profile with no tqsl_location stay queued",
                    st.id,
                    queued.len()
                ),
                None,
            )?;
            out.push(UploadSummary::new(
                &st.id,
                queued.len(),
                false,
                "archive without a TQSL location",
            ));
            continue;
        }
        let rows: Vec<QsoRow> = queued
            .iter()
            .filter(|r| in_range(&r.ts, st.from.as_deref(), st.to.as_deref(), false, tz))
            .cloned()
            .collect();
        if rows.len() < queued.len() {
            log.event(
                "upload",
                false,
                &format!(
                    "{}: {} QSOs are assigned here but dated outside {} to {} and stay queued; fix the profile dates or the QSOs",
                    st.id,
                    queued.len() - rows.len(),
                    st.from.as_deref().filter(|s| !s.is_empty()).unwrap_or("open"),
                    st.to.as_deref().filter(|s| !s.is_empty()).unwrap_or("open")
                ),
                None,
            )?;
        }
        if rows.is_empty() {
            out.push(UploadSummary::new(
                &st.id,
                queued.len(),
                false,
                "dated outside the profile",
            ));
            continue;
        }
        if dry {
            out.push(UploadSummary::new(&st.id, rows.len(), true, "dry run"));
            continue;
        }
        let Some(cert) = certificate_for(&certs, &st.callsign) else {
            log.event(
                "upload",
                true,
                &format!(
                    "{}: {} QSOs waiting for an active {} (or {}) certificate",
                    st.id,
                    rows.len(),
                    st.callsign,
                    base_call(&st.callsign)
                ),
                None,
            )?;
            out.push(UploadSummary::new(
                &st.id,
                rows.len(),
                true,
                "waiting for certificate",
            ));
            continue;
        };
        let (qf, qt) = (
            valid_date(cert.qso_from.as_deref()),
            valid_date(cert.qso_to.as_deref()),
        );
        let covered: Vec<QsoRow> = rows
            .iter()
            .filter(|r| in_range(&r.ts, qf, qt, true, tz))
            .cloned()
            .collect();
        if covered.len() < rows.len() {
            log.event(
                "upload",
                false,
                &format!(
                    "{}: {} QSOs fall outside the certificate's QSO dates ({} to {}) and stay queued",
                    st.id,
                    rows.len() - covered.len(),
                    cert.qso_from.as_deref().unwrap_or("undefined"),
                    cert.qso_to.as_deref().filter(|s| !s.is_empty()).unwrap_or("open")
                ),
                None,
            )?;
        }
        if covered.is_empty() {
            out.push(UploadSummary::new(
                &st.id,
                rows.len(),
                false,
                "outside certificate dates",
            ));
            continue;
        }
        let groups: Vec<Group> = if st.kind == w1giv_core::config::StationKind::Mobile {
            mobile_groups(log, st, &covered)?
        } else {
            vec![Group {
                loc: st.clone(),
                mobile: false,
                rows: covered,
            }]
        };
        for g in groups {
            let mut loc = g.loc.clone();
            loc.callsign = cert.call.clone();
            loc.upload = true;
            let mut changed = String::new();
            let mut signed: Option<Vec<i64>> = None;
            let mut marked: Vec<i64> = vec![];
            // what was so before the POST, for the contacts that had one without an answer already
            let mut was_at = Map::new();
            let mut was_tries = Map::new();
            let records: Vec<AdifRecord> = g.rows.iter().map(|r| r.full_fields()).collect();
            let rows_ref = &g.rows;
            let mut before = |gz: &[u8]| -> Result<(), String> {
                signed = signed_rows(gz, rows_ref);
                // one transaction: nothing else is written between these checks and the mark, and nothing but the POST follows
                let tx = log.begin().map_err(|e| e.message())?;
                let check = (|| -> Result<Vec<i64>, String> {
                    if crate::locks::stopping() {
                        return Err("stopped, nothing sent: the server is stopping".into());
                    }
                    if !crate::locks::renew_mine(log.c, "sync") {
                        return Err(
                            "stopped, nothing sent: this sync lost its lock, another may be at work"
                                .into(),
                        );
                    }
                    let other = rows_ref.iter().find(|r| match log.qso(r.id) {
                        Ok(Some(cur)) => {
                            cur.lotw_status != "new"
                                || cur.is_busted()
                                || cur.call != r.call
                                || cur.band != r.band
                                || cur.mode != r.mode
                                || cur.submode != r.submode
                                || cur.ts != r.ts
                                || cur.station != r.station
                        }
                        _ => true,
                    });
                    if let Some(o) = other {
                        return Err(format!(
                            "stopped, nothing sent: QSO {} ({}) changed while it was being signed",
                            o.id, o.call
                        ));
                    }
                    let ids: Vec<i64> = signed
                        .clone()
                        .unwrap_or_else(|| rows_ref.iter().map(|r| r.id).collect());
                    log.mark_attempted(&ids).map_err(|e| e.message())?;
                    let mut m = unanswered(log);
                    let mut n = resent(log);
                    was_at = m.clone();
                    was_tries = n.clone();
                    let sent_at = now_iso();
                    for id in &ids {
                        if by == By::Auto && m.contains_key(&id.to_string()) {
                            n.insert(id.to_string(), json!(tries(&n, *id) + 1));
                        }
                        m.insert(id.to_string(), Value::String(sent_at.clone()));
                    }
                    save_unanswered(log, &m).map_err(|e| e.0)?;
                    save_by_id(log, RESENT, &n).map_err(|e| e.0)?;
                    Ok(ids)
                })();
                match check.and_then(|ids| log.commit(tx).map(|()| ids).map_err(|e| e.message())) {
                    Ok(ids) => {
                        marked = ids;
                        Ok(())
                    }
                    Err(e) => {
                        log.abort(tx);
                        if e.starts_with("stopped, nothing sent") {
                            changed = e.clone();
                        }
                        Err(e)
                    }
                }
            };
            let mut res = sign_and_upload(cfg, stations, &loc, &records, &mut before)?;
            if !changed.is_empty() {
                res.meaning = changed.clone();
            }
            let now = now_iso();
            let mut went: Vec<i64> = match res.code {
                0 => g.rows.iter().map(|r| r.id).collect(),
                9 => signed.clone().unwrap_or_default(),
                _ => vec![],
            };
            went.sort_unstable();
            went.dedup();
            let tx = log.begin()?;
            let written = (|| -> Result<(), SyncError> {
                // only a row still waiting: one LoTW has meanwhile shown stays in_lotw. (The busted copy a correction
                // made of a row while it was going out was taken out of the queue by that correction, and it is what
                // LoTW got.)
                if res.ok {
                    for id in &went {
                        if log.qso(*id)?.is_some_and(|r| {
                            r.lotw_status == "new"
                                || (r.lotw_status == "not_for_upload" && r.is_busted())
                        }) {
                            log.set_lotw(*id, Some("uploaded"), Some(&now), None, None)?;
                        }
                    }
                }
                // answered one way or the other: nothing left to wait for
                if !marked.is_empty() && (res.ok || res.refused) {
                    let mut m = unanswered(log);
                    let mut n = resent(log);
                    // a refusal (never reached, 503, 4xx, not accepted) says nothing about an earlier POST: that one
                    // stays as it was
                    for id in marked.iter().map(i64::to_string) {
                        match was_at.get(&id) {
                            Some(before) if !res.ok => {
                                m.insert(id.clone(), before.clone());
                                match was_tries.get(&id) {
                                    Some(t) => n.insert(id, t.clone()),
                                    None => n.remove(&id),
                                };
                            }
                            _ => {
                                m.remove(&id);
                                n.remove(&id);
                            }
                        }
                    }
                    save_unanswered(log, &m)?;
                    save_by_id(log, RESENT, &n)?;
                }
                log.commit(tx)?;
                Ok(())
            })();
            if written.is_err() {
                log.abort(tx);
            }
            written?;
            // no answer and no tries left: say when it goes instead
            if !marked.is_empty() && !res.ok && !res.refused {
                let n = resent(log);
                if marked.iter().any(|id| tries(&n, *id) >= RESENDS) {
                    res.meaning = format!("{}; {}", res.meaning, nightly_after(cfg, now_ms(), tz));
                }
            }
            let left = if res.code == 8 || res.code == 9 {
                g.rows.len() - went.len()
            } else {
                0
            };
            let ok = res.ok && res.code != 8;
            let label = if g.mobile {
                format!("{} {}", st.id, g.loc.grid)
            } else {
                st.id.clone()
            };
            log.event(
                "upload",
                ok && left == 0,
                &format!(
                    "{label}: {} QSOs, TQSL {}{}{}",
                    g.rows.len(),
                    res.meaning,
                    if left > 0 {
                        format!("; {left} stay queued")
                    } else {
                        String::new()
                    },
                    if cert.call != st.callsign {
                        format!(" (signed as {})", cert.call)
                    } else {
                        String::new()
                    }
                ),
                Some(&json!({ "code": res.code, "output": tail(&res.output, 4000) })),
            )?;
            out.push(UploadSummary {
                station: st.id.clone(),
                count: g.rows.len(),
                ok,
                sent: res.ok && (res.code == 0 || res.code == 9),
                meaning: if g.mobile {
                    format!("{}: {}", g.loc.grid, res.meaning)
                } else {
                    res.meaning.clone()
                },
                code: Some(res.code),
            });
        }
    }
    Ok(out)
}

/// `stuckUploads`.
pub fn stuck_uploads(log: &Log, hours: i64) -> Result<i64, SyncError> {
    let cutoff = iso_from_ms(log.now_ms - hours * 3_600_000);
    Ok(log.c.query_row(
        "SELECT COUNT(*) n FROM qsos WHERE lotw_status = 'uploaded' AND lotw_uploaded_at < ? AND COALESCE(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y'",
        [cutoff],
        |r| r.get(0),
    )?)
}

/// The summary of one LoTW run.
pub struct LotwRun {
    pub pull: PullSummary,
    pub uploads: Vec<UploadSummary>,
    pub confirm: Option<PullSummary>,
    pub stuck: i64,
    pub ok: bool,
}

impl LotwRun {
    pub fn json(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("pull".into(), self.pull.json());
        m.insert(
            "uploads".into(),
            Value::Array(self.uploads.iter().map(UploadSummary::json).collect()),
        );
        if let Some(c) = &self.confirm {
            m.insert("confirm".into(), c.json());
        }
        m.insert("stuck".into(), json!(self.stuck));
        m.insert("ok".into(), json!(self.ok));
        m
    }
}

/// `lotwSync`. `confirm_delay`: how long to wait for LoTW before the confirm pull.
#[allow(clippy::too_many_arguments)]
pub fn lotw_sync(
    cfg: &Cfg,
    stations: &[Station],
    c: &rusqlite::Connection,
    tz: Option<&str>,
    qrz_from: &str,
    upload_opt: Option<bool>,
    by: By,
    confirm_delay: std::time::Duration,
) -> Result<LotwRun, SyncError> {
    let mk = || Log::new(c, stations, tz, now_ms(), qrz_from.to_string());
    let body = || -> Result<LotwRun, SyncError> {
        // the nightly run: what had its tries since the last one has them again
        let by = if by == By::Nightly && !first_of_slot(cfg, &mk())? {
            By::Auto
        } else {
            by
        };
        let first = pull(cfg, &mk())?;
        let mut uploads = vec![];
        let mut confirm = None;
        let can_upload = upload_opt != Some(false) && cfg.key_password.is_some();
        if can_upload {
            uploads = upload(cfg, &mk(), stations, by)?;
            if uploads.iter().any(|u| u.sent) && !crate::locks::stopping() {
                std::thread::sleep(confirm_delay);
                confirm = Some(pull(cfg, &mk())?);
            }
        }
        let log = mk();
        let stuck = stuck_uploads(&log, STUCK_HOURS)?;
        if stuck > 0 {
            let requeued = log.requeue_stuck(STUCK_HOURS)?;
            log.event(
                "check",
                false,
                &format!(
                    "{stuck} uploaded QSOs still not in LoTW after {STUCK_HOURS} hours; {requeued} queued for upload again"
                ),
                None,
            )?;
        }
        let ok = uploads.iter().all(|u| u.ok) && stuck == 0;
        Ok(LotwRun {
            pull: first,
            uploads,
            confirm,
            stuck,
            ok,
        })
    };
    match body() {
        Ok(r) => Ok(r),
        Err(e) => {
            let _ = mk().event("sync", false, &e.0, None);
            Err(e)
        }
    }
}

#[cfg(test)]
mod mark_tests {
    use super::usable_mark;

    #[test]
    fn only_a_past_or_near_date_moves_the_download_mark() {
        let now = w1giv_core::adif::iso_ms("2026-12-10T12:00:00Z").unwrap();
        for good in ["2026-12-09 23:59:59", "2026-12-11 11:00:00", "1900-01-01"] {
            assert!(usable_mark(good, now), "{good}");
        }
        for bad in [
            "2026-12-11 13:00:00",
            "2999-01-01 00:00:00",
            "2026-13-01 00:00:00",
            "2026-1-1",
            "soon",
            "",
        ] {
            assert!(!usable_mark(bad, now), "{bad}");
        }
    }
}
