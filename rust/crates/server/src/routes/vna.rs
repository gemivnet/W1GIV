//! NanoVNA scans (`src/features/vna/index.ts`): the routes that only read or write the database. The analysis itself is
//! in `w1giv_core::vna`.
//!
//! Native: `GET /api/vna/profiles`, `PUT`/`DELETE /api/vna/profiles/:antenna`, `GET /api/vna/scans`,
//! `GET /api/vna/scans/:id` and `/:id.s1p`, `DELETE /api/vna/scans/:id`, `POST /api/vna/scans/:id/baseline`,
//! `POST /api/vna/import`.
//!
//! The TypeScript server's, because they use what it holds in memory (the job, the helper on the shack PC, the
//! calibration under way) or the WSJT-X link: `status`, `agent`, `agent/result`, `calibrate`, `calibrate/cancel`,
//! `measure`, `job`, `live`. It keeps no copy of any `vna_*` table in memory, so a write here is seen there at once.
//!
//! A request that cannot be answered exactly as the TypeScript would (stored data of an unusual shape, a time only
//! JavaScript's looser date reader takes, a body this does not read the same way) is passed on; a write does so inside
//! its transaction, which is then rolled back, so nothing is written first.

use super::Req;
use super::write::Out;
use crate::db::has_table;
use crate::respond::Reply;
use crate::state::AppState;
use axum::http::Method;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};
use std::sync::Arc;
use w1giv_core::jsutil;
use w1giv_core::log::{JsDate, iso_from_ms, parse_js_date};
use w1giv_core::vna::analysis::{self, Run, ScanHead, SweepData};
use w1giv_core::vna::cal::{self, CalTerms, Grid, Scan};
use w1giv_core::vna::import::{self, NewSweep};
use w1giv_core::vna::js::{self, J, get, obj};
use w1giv_core::vna::profiles::{self, BANDS, Profile};
use w1giv_core::vna::{Stop, inherited_key, rf};

/// Why a route has no answer of its own.
#[derive(Debug)]
pub enum Fail {
    /// Answer with this status and message.
    Refuse(u16, String),
    /// The TypeScript server's.
    Forward,
}
impl From<Stop> for Fail {
    fn from(s: Stop) -> Fail {
        match s {
            Stop::Refused(m) => Fail::Refuse(422, m),
            Stop::Unsupported => Fail::Forward,
        }
    }
}
// a database this code cannot read (a table not there, a value of another type) is the TypeScript server's to report
impl From<rusqlite::Error> for Fail {
    fn from(_: rusqlite::Error) -> Fail {
        Fail::Forward
    }
}
impl From<serde_json::Error> for Fail {
    fn from(_: serde_json::Error) -> Fail {
        Fail::Forward
    }
}
type R<T> = Result<T, Fail>;

fn no_scan() -> Fail {
    Fail::Refuse(404, "no such scan".into())
}
fn refuse<T>(m: impl Into<String>) -> R<T> {
    Err(Fail::Refuse(422, m.into()))
}

fn json_reply(status: u16, v: &J) -> Reply {
    Reply::text(status, v.text(), "application/json")
}
fn error_reply(status: u16, m: String) -> Reply {
    json_reply(status, &obj([("error", J::Str(m))]))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// An id of the path (`\d+`), short enough that JavaScript's number and SQLite's are the same.
fn id_of(s: &str) -> Option<i64> {
    // digits past an i64 name nothing, as the number JavaScript makes of them does
    (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse().unwrap_or(i64::MAX))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Read {
    Profiles,
    Scans,
    Scan(i64),
    S1p(i64),
}

fn read_of(p: &str) -> Option<Read> {
    match p {
        "/api/vna/profiles" => Some(Read::Profiles),
        "/api/vna/scans" => Some(Read::Scans),
        _ => {
            let rest = p.strip_prefix("/api/vna/scans/")?;
            match rest.strip_suffix(".s1p") {
                Some(i) => id_of(i).map(Read::S1p),
                None => id_of(rest).map(Read::Scan),
            }
        }
    }
}

pub fn is_read_path(p: &str) -> bool {
    read_of(p).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    SaveProfile(i64),
    DropProfile(i64),
    DropScan(i64),
    Baseline(i64),
    Import,
}

fn change_of(req: &Req) -> Option<Change> {
    let p = req.path.as_str();
    let id = |pre: &str| p.strip_prefix(pre).and_then(id_of);
    match req.method {
        Method::PUT => id("/api/vna/profiles/").map(Change::SaveProfile),
        Method::DELETE => id("/api/vna/profiles/")
            .map(Change::DropProfile)
            .or_else(|| id("/api/vna/scans/").map(Change::DropScan)),
        Method::POST if p == "/api/vna/import" => Some(Change::Import),
        Method::POST => p
            .strip_prefix("/api/vna/scans/")?
            .strip_suffix("/baseline")
            .and_then(id_of)
            .map(Change::Baseline),
        _ => None,
    }
}

pub fn is_write(req: &Req) -> bool {
    change_of(req).is_some()
}

// ── for the radio unit (`radio/rig_vna_jobs.rs`) ────────────────────────────────────────────────────────────────

fn say(f: Fail) -> String {
    match f {
        Fail::Refuse(_, m) => m,
        Fail::Forward => "the log holds something this server does not read".into(),
    }
}

pub(crate) fn radio_profile(c: &Connection, antenna: i64) -> Result<Option<Profile>, String> {
    profile_of(c, antenna).map_err(say)
}

pub(crate) fn radio_antenna_name(c: &Connection, antenna: i64) -> Result<Option<String>, String> {
    antenna_name(c, antenna).map_err(say)
}

pub(crate) fn radio_terms(
    c: &Connection,
    sweep: (f64, f64, f64),
    f: &[f64],
) -> Result<Option<(CalTerms, String, &'static str)>, String> {
    terms_for(c, sweep, f).map_err(say)
}

/// A measurement taken now from the site, saved in one transaction. The caller holds the write lock.
pub(crate) fn radio_save_scan(
    c: &Connection,
    antenna: i64,
    location: &str,
    note: &str,
    meta: J,
    sweeps: Vec<(String, Scan)>,
) -> Result<J, (u16, String)> {
    let went = |e: rusqlite::Error| (500, e.to_string());
    // it reads, then writes: the write lock at once
    let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)
        .map_err(went)?;
    let saved = save_scan(
        &tx,
        NewScan {
            antenna,
            taken: iso_from_ms(now_ms()),
            location: location.into(),
            source: "scan".into(),
            note: note.into(),
            spots: J::Arr(vec![]),
            meta,
            key: None,
            sweeps: sweeps
                .into_iter()
                .map(|(n, s)| NewSweep::from_scan(n, s))
                .collect(),
        },
    )
    .map_err(|f| match f {
        Fail::Refuse(s, m) => (s, m),
        Fail::Forward => (500, say(Fail::Forward)),
    })?;
    tx.commit().map_err(went)?;
    Ok(saved)
}

// ── what is stored ──────────────────────────────────────────────────────────────────────────────────────────────

fn antenna_name(c: &Connection, id: i64) -> R<Option<String>> {
    Ok(
        c.query_row("SELECT name FROM rigs_antennas WHERE id = ?", [id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?,
    )
}

fn antenna_exists(c: &Connection, id: i64) -> R<bool> {
    Ok(
        c.query_row("SELECT 1 FROM rigs_antennas WHERE id = ?", [id], |_| Ok(()))
            .optional()?
            .is_some(),
    )
}

/// `getProfile`: None when there is none or the stored one does not pass the checks.
fn profile_of(c: &Connection, antenna: i64) -> R<Option<Profile>> {
    let text: Option<String> = c
        .query_row(
            "SELECT profile FROM vna_profiles WHERE antenna_id = ?",
            [antenna],
            |r| r.get(0),
        )
        .optional()?;
    let Some(text) = text else { return Ok(None) };
    let v: Value = serde_json::from_str(&text)?;
    match profiles::normalize(&v, &profiles::hf_wire()) {
        Ok(p) => Ok(Some(p)),
        Err(Stop::Refused(_)) => Ok(None),
        Err(Stop::Unsupported) => Err(Fail::Forward),
    }
}

struct Loaded {
    run: Run,
    antenna: i64,
    meta: J,
    spots: J,
}

/// `loadRun`.
fn load_run(c: &Connection, id: i64) -> R<Loaded> {
    type Row = (i64, String, String, String, String, String, String);
    let row: Option<Row> = c
        .query_row(
            "SELECT antenna_id, taken, location, source, note, spots, meta FROM vna_scans WHERE id = ?",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let (antenna, taken, location, source, note, spots_text, meta_text) =
        row.ok_or_else(no_scan)?;
    let mut sweeps: Vec<SweepData> = vec![];
    let mut q = c.prepare("SELECT name, data FROM vna_sweeps WHERE scan_id = ? ORDER BY rowid")?;
    let mut rows = q.query([id])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let data: String = r.get(1)?;
        sweeps.push(analysis::sweep_data(&name, &serde_json::from_str(&data)?)?);
    }
    let spots: Value = serde_json::from_str(&spots_text)?;
    let meta: Value = serde_json::from_str(&meta_text)?;
    Ok(Loaded {
        run: Run {
            id,
            taken,
            location,
            source,
            note,
            sweeps: analysis::in_key_order(sweeps),
            spots: analysis::spots(&spots)?,
            z0: 50.0,
        },
        antenna,
        meta: J::from_value(&meta),
        spots: J::from_value(&spots),
    })
}

/// The baseline of one antenna at one place: the pinned scan, else the oldest from there.
fn baseline_id(c: &Connection, antenna: i64, location: &str) -> R<Option<i64>> {
    let pin: Option<i64> = c
        .query_row(
            "SELECT scan_id FROM vna_baselines WHERE antenna_id = ? AND location = ?",
            params![antenna, location],
            |r| r.get(0),
        )
        .optional()?;
    if pin.is_some() {
        return Ok(pin);
    }
    Ok(c.query_row(
        "SELECT id FROM vna_scans WHERE antenna_id = ? AND location = ? ORDER BY taken, id LIMIT 1",
        params![antenna, location],
        |r| r.get(0),
    )
    .optional()?)
}

/// `GET /api/vna/scans/:id`, as text.
fn analyse(c: &Connection, id: i64) -> R<String> {
    let scan = load_run(c, id)?;
    let profile = match profile_of(c, scan.antenna)? {
        Some(p) => p,
        None => profiles::hf_wire(),
    };
    let mut refs: Vec<(&str, Run)> = vec![];
    let base = baseline_id(c, scan.antenna, &scan.run.location)?;
    if let Some(b) = base.filter(|b| *b != id) {
        refs.push(("baseline", load_run(c, b)?.run));
    }
    let previous: Option<i64> = c
        .query_row(
            "SELECT id FROM vna_scans WHERE antenna_id = ? AND location = ? AND (taken < ? OR (taken = ? AND id < ?)) ORDER BY taken DESC, id DESC LIMIT 1",
            params![scan.antenna, scan.run.location, scan.run.taken, scan.run.taken, id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(p) = previous.filter(|p| Some(*p) != base) {
        refs.push(("previous", load_run(c, p)?.run));
    }
    let name = antenna_name(c, scan.antenna)?.unwrap_or_default();
    let head = ScanHead {
        antenna_id: scan.antenna,
        antenna: &name,
        meta: scan.meta,
        spots: scan.spots,
    };
    Ok(analysis::report(head, &scan.run, &refs, &profile)?.text())
}

fn touchstone(c: &Connection, id: i64) -> R<String> {
    let scan = load_run(c, id)?;
    let name = antenna_name(c, scan.antenna)?.unwrap_or_else(|| "antenna".into());
    Ok(analysis::touchstone(&name, &scan.run))
}

/// `Date.parse`: None is NaN.
fn date(text: &str, tz: Option<&str>) -> R<Option<i64>> {
    match parse_js_date(text, tz) {
        JsDate::Ms(t) => Ok(Some(t)),
        JsDate::Invalid => Ok(None),
        JsDate::Unsupported => Err(Fail::Forward),
    }
}

/// A calibration holds about a day.
const CAL_HOURS: i64 = 24;

/// How far a scan can be trusted: ("fresh", "old" or "none", when the calibration was taken).
fn scan_trust(taken: &str, meta: &str, tz: Option<&str>) -> R<(&'static str, Option<String>)> {
    let meta: Value = serde_json::from_str(meta)?;
    if meta.is_null() {
        return Err(Fail::Forward);
    }
    let parts: Vec<&Value> = match get(&meta, "calibration") {
        Some(Value::Object(m)) => m.values().collect(),
        Some(Value::Array(a)) => a.iter().collect(),
        _ => vec![],
    };
    let mut whens = vec![];
    for x in parts {
        let when = js::string_or(get(x, "when"), "")?;
        if date(&when, tz)?.is_some() {
            whens.push(when);
        }
    }
    whens.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let Some(first) = whens.into_iter().next() else {
        return Ok(("none", None));
    };
    let old = match (date(taken, tz)?, date(&first, tz)?) {
        (Some(t), Some(w)) => t - w > CAL_HOURS * 3_600_000,
        _ => false,
    };
    Ok((if old { "old" } else { "fresh" }, Some(first)))
}

/// `GET /api/vna/scans`.
fn list_scans(c: &Connection, antenna: Option<f64>, tz: Option<&str>) -> R<String> {
    struct Row {
        id: i64,
        antenna: i64,
        taken: String,
        location: String,
        source: String,
        note: String,
        meta: String,
    }
    let sql = format!(
        "SELECT id, antenna_id, taken, location, source, note, meta FROM vna_scans {}ORDER BY taken, id",
        if antenna.is_some() {
            "WHERE antenna_id = ?1 "
        } else {
            ""
        }
    );
    let mut q = c.prepare(&sql)?;
    let read = |r: &rusqlite::Row<'_>| {
        Ok(Row {
            id: r.get(0)?,
            antenna: r.get(1)?,
            taken: r.get(2)?,
            location: r.get(3)?,
            source: r.get(4)?,
            note: r.get(5)?,
            meta: r.get(6)?,
        })
    };
    let rows: Vec<Row> = match antenna {
        Some(a) => q.query_map([a], read)?.collect::<Result<_, _>>()?,
        None => q.query_map([], read)?.collect::<Result<_, _>>()?,
    };
    let pinned: std::collections::HashSet<i64> = c
        .prepare("SELECT scan_id FROM vna_baselines")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    // a setup change of this antenna after a scan (Performance's timeline) means the scan shows the one before
    let changes: Vec<(i64, String)> = if has_table(c, "perf_variants") {
        c.prepare("SELECT antenna_id, effective FROM perf_variants WHERE antenna_id IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    } else {
        vec![]
    };
    let mut bases: std::collections::HashMap<(i64, String), Option<i64>> = Default::default();
    let mut out = vec![];
    for r in rows {
        let (trust, cal_taken) = scan_trust(&r.taken, &r.meta, tz)?;
        let mut since: Vec<&String> = vec![];
        for (antenna, effective) in &changes {
            if *antenna != r.antenna {
                continue;
            }
            if let (Some(e), Some(t)) = (date(effective, tz)?, date(&r.taken, tz)?)
                && e > t
            {
                since.push(effective);
            }
        }
        since.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let key = (r.antenna, r.location.clone());
        let base = match bases.get(&key) {
            Some(b) => *b,
            None => {
                let b = baseline_id(c, r.antenna, &r.location)?;
                bases.insert(key, b);
                b
            }
        };
        out.push(obj([
            ("cal", J::from(trust)),
            ("calTaken", J::from(cal_taken)),
            ("changedSince", J::from(since.last().map(|s| s.as_str()))),
            ("id", J::from(r.id)),
            ("antennaId", J::from(r.antenna)),
            ("taken", J::from(r.taken)),
            ("location", J::from(r.location)),
            ("source", J::from(r.source)),
            ("note", J::from(r.note)),
            ("baseline", J::Bool(base == Some(r.id))),
            ("pinned", J::Bool(pinned.contains(&r.id))),
        ]));
    }
    Ok(J::Arr(out).text())
}

/// `GET /api/vna/profiles`.
fn list_profiles(c: &Connection) -> R<String> {
    let templates = profiles::TEMPLATE_NAMES
        .iter()
        .filter_map(|k| Some((k.to_string(), J::from(profiles::template(k)?.0))))
        .collect();
    let coax = rf::COAX
        .iter()
        .map(|x| {
            (
                x.key.to_string(),
                obj([
                    ("label", J::from(x.label)),
                    ("vf", J::Num(x.vf)),
                    ("z0", J::Num(x.z0)),
                ]),
            )
        })
        .collect();
    let ids: Vec<i64> = c
        .prepare("SELECT antenna_id FROM vna_profiles")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut list = vec![];
    for id in ids {
        if let Some(p) = profile_of(c, id)? {
            list.push(obj([("antennaId", J::from(id)), ("profile", p.json())]));
        }
    }
    Ok(obj([
        ("templates", J::Obj(templates)),
        ("coax", J::Obj(coax)),
        (
            "bands",
            J::Arr(BANDS.iter().map(|b| J::from(b.0)).collect()),
        ),
        ("profiles", J::Arr(list)),
    ])
    .text())
}

fn answer_read(c: &Connection, what: Read, req: &Req, tz: Option<&str>) -> Option<Reply> {
    let ok = |t: String| Reply::text(200, t, "application/json");
    let out = match what {
        Read::Profiles => list_profiles(c).map(ok),
        Read::Scans => {
            // Number(antenna) || undefined
            let a = crate::db::query_get(&req.query, "antenna")
                .map(|v| jsutil::number(&v))
                .filter(|n| *n != 0.0 && !n.is_nan());
            list_scans(c, a, tz).map(ok)
        }
        Read::Scan(id) => analyse(c, id).map(ok),
        Read::S1p(id) => touchstone(c, id).map(|t| Reply::text(200, t, "text/plain")),
    };
    match out {
        Ok(r) => Some(r),
        Err(Fail::Refuse(s, m)) => Some(error_reply(s, m)),
        Err(Fail::Forward) => None,
    }
}

pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let what = read_of(&req.path)?;
    let a = app.clone();
    let q = Req {
        method: req.method.clone(),
        path: req.path.clone(),
        query: req.query.clone(),
    };
    tokio::task::spawn_blocking(move || {
        let c = a.db.ready()?;
        // One snapshot for the scan and what it is compared with. It only reads (the connection refuses writes), so it
        // does not take the write lock, which would hold up every writer while a long analysis is worked out.
        c.execute_batch("PRAGMA query_only = ON").ok()?;
        let _snapshot = c.unchecked_transaction().ok()?;
        answer_read(&c, what, &q, a.tz().as_deref())
    })
    .await
    .ok()?
}

// ── changes ─────────────────────────────────────────────────────────────────────────────────────────────────────

fn is_json(ct: Option<&str>) -> bool {
    ct.unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
}

/// `c.body()`: the JSON when the client sent JSON, else the text. JSON this does not take is the TypeScript's to judge.
fn body_of(ct: Option<&str>, body: &[u8]) -> R<Value> {
    let text = String::from_utf8_lossy(body);
    if is_json(ct) {
        Ok(serde_json::from_str(if text.is_empty() {
            "null"
        } else {
            &text
        })?)
    } else {
        Ok(Value::String(text.into_owned()))
    }
}

/// `obj(c)`: an object (or array) from either form of body.
fn object_body(ct: Option<&str>, body: &[u8]) -> R<Value> {
    let v = match body_of(ct, body)? {
        Value::String(s) => match serde_json::from_str(if s.is_empty() { "{}" } else { &s }) {
            Ok(v) => v,
            // an escape JavaScript may read and this does not: not refused in its words
            Err(e) if s.contains("\\u") => return Err(e.into()),
            Err(_) => return refuse("expected a JSON body"),
        },
        v => v,
    };
    Ok(if v.is_object() || v.is_array() {
        v
    } else {
        Value::Object(Map::new())
    })
}

fn save_profile(c: &Connection, antenna: i64, body: &Value) -> R<J> {
    if !antenna_exists(c, antenna)? {
        return Err(Fail::Refuse(404, "no such antenna".into()));
    }
    let asked = get(body, "template");
    let template = match asked.and_then(Value::as_str) {
        Some(t) if inherited_key(t) => return Err(Fail::Forward),
        Some(t) => profiles::template(t),
        None => None,
    };
    if asked.is_some() && template.is_none() {
        return refuse(format!("no template {}", js::string(asked)?));
    }
    let p = match template {
        Some((_, v)) => profiles::normalize(&v, &profiles::hf_wire())?,
        None => {
            let raw = get(body, "profile")
                .filter(|v| !v.is_null())
                .unwrap_or(body);
            let fallback = match profile_of(c, antenna)? {
                Some(p) => p,
                None => profiles::hf_wire(),
            };
            profiles::normalize(raw, &fallback)?
        }
    };
    c.execute(
        "INSERT INTO vna_profiles (antenna_id, profile, updated_at) VALUES (?,?,?) ON CONFLICT(antenna_id) DO UPDATE SET profile = excluded.profile, updated_at = excluded.updated_at",
        params![antenna, p.json().text(), iso_from_ms(now_ms())],
    )?;
    Ok(obj([
        ("antennaId", J::from(antenna)),
        ("profile", p.json()),
    ]))
}

fn terms_of(text: &str) -> R<CalTerms> {
    let v: Value = serde_json::from_str(text)?;
    let list = |k: &str| -> R<Vec<f64>> {
        v.get(k)
            .and_then(Value::as_array)
            .ok_or(Fail::Forward)?
            .iter()
            .map(|x| x.as_f64().filter(|n| n.is_finite()).ok_or(Fail::Forward))
            .collect()
    };
    let t = CalTerms {
        f: list("f")?,
        e00re: list("e00re")?,
        e00im: list("e00im")?,
        e11re: list("e11re")?,
        e11im: list("e11im")?,
        dere: list("dere")?,
        deim: list("deim")?,
    };
    let n = t.f.len();
    if n == 0
        || [&t.e00re, &t.e00im, &t.e11re, &t.e11im, &t.dere, &t.deim]
            .iter()
            .any(|x| x.len() != n)
    {
        return Err(Fail::Forward);
    }
    Ok(t)
}

/// `termsFor`: the same grid, else the finest calibrated grid that spans the sweep (interpolated).
fn terms_for(
    c: &Connection,
    (start, stop, points): (f64, f64, f64),
    f: &[f64],
) -> R<Option<(CalTerms, String, &'static str)>> {
    let exact: Option<(String, String)> = c
        .query_row(
            "SELECT terms, taken FROM vna_cal WHERE grid = ?",
            [profiles::grid_key(start, stop, points)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((terms, taken)) = &exact {
        let t = terms_of(terms)?;
        if cal::exact_fit(&t, f) {
            return Ok(Some((t, taken.clone(), "exact")));
        }
    }
    let rows: Vec<(f64, f64, f64, String, String)> = c
        .prepare("SELECT start, stop, points, terms, taken FROM vna_cal ORDER BY start, stop")?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    let grids: Vec<Grid> = rows
        .iter()
        .map(|r| Grid {
            start: r.0,
            stop: r.1,
            points: r.2,
        })
        .collect();
    Ok(match cal::covering(&grids, start, stop, f) {
        Some(i) => {
            let t = cal::interp_terms(&terms_of(&rows[i].3)?, f);
            Some((t, rows[i].4.clone(), "interpolated"))
        }
        None => None,
    })
}

struct NewScan {
    antenna: i64,
    taken: String,
    location: String,
    source: String,
    note: String,
    spots: J,
    meta: J,
    key: Option<String>,
    sweeps: Vec<NewSweep>,
}

fn id_answer(id: i64, duplicate: bool) -> J {
    let mut v = vec![("id".to_string(), J::from(id))];
    if duplicate {
        v.push(("duplicate".to_string(), J::Bool(true)));
    }
    J::Obj(v)
}

fn save_scan(c: &Connection, s: NewScan) -> R<J> {
    if !antenna_exists(c, s.antenna)? {
        return Err(Fail::Refuse(404, "no such antenna".into()));
    }
    if s.sweeps.is_empty() {
        return refuse("a scan needs at least one sweep");
    }
    // text with a NUL in it is not stored alike by the two
    let texts = [&s.taken, &s.location, &s.note];
    if texts.iter().any(|t| t.contains('\0'))
        || s.key.as_ref().is_some_and(|k| k.contains('\0'))
        || s.sweeps.iter().any(|w| w.name.contains('\0'))
    {
        return Err(Fail::Forward);
    }
    // a second sweep of one name, or a second empty import key, breaks a constraint: the TypeScript says so
    c.execute(
        "INSERT INTO vna_scans (antenna_id, taken, location, source, note, spots, meta, import_key, created_at) VALUES (?,?,?,?,?,?,?,?,?)",
        params![s.antenna, s.taken, s.location, s.source, s.note, s.spots.text(), s.meta.text(), s.key, iso_from_ms(now_ms())],
    )?;
    let id = c.last_insert_rowid();
    let mut insert = c.prepare("INSERT INTO vna_sweeps (scan_id, name, data) VALUES (?,?,?)")?;
    for w in &s.sweeps {
        insert.execute(params![id, w.name, w.data()])?;
    }
    Ok(id_answer(id, false))
}

fn duplicate(c: &Connection, key: Option<&str>) -> R<Option<i64>> {
    match key.filter(|k| !k.is_empty()) {
        Some(k) => Ok(c
            .query_row("SELECT id FROM vna_scans WHERE import_key = ?", [k], |r| {
                r.get(0)
            })
            .optional()?),
        None => Ok(None),
    }
}

/// `when(t)`: the text when it starts like a date and reads as one, else now.
fn when(t: Option<&str>, tz: Option<&str>) -> R<String> {
    if let Some(t) = t {
        let b = t.as_bytes();
        let shape = b.len() >= 10
            && b[..10].iter().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    *c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            });
        if shape && date(t, tz)?.is_some() {
            return Ok(t.to_string());
        }
    }
    Ok(iso_from_ms(now_ms()))
}

fn empty_object() -> J {
    J::Obj(vec![])
}

// A full measurement is a few thousand points; the analysis of far more would hold the server for a long time.
const MAX_IMPORT: usize = 10_000;

fn too_many() -> String {
    format!("at most {MAX_IMPORT} points in one import")
}

/// The points of a capture or a saved scan, by the longest list of each sweep.
fn points_in(sweeps: &[Value]) -> usize {
    sweeps
        .iter()
        .map(|w| {
            ["f", "freq_hz", "re", "im", "rl", "rlLo", "rlHi"]
                .iter()
                .filter_map(|k| get(w, k).and_then(Value::as_array).map(Vec::len))
                .fold(1, usize::max)
        })
        .sum()
}

/// `importScan`.
fn import_scan(c: &Connection, body: &Value, query: &[(String, String)], tz: Option<&str>) -> R<J> {
    let q = |k: &str| crate::db::query_get(query, k);
    let antenna = match q("antenna") {
        Some(a) => jsutil::number(&a),
        None => js::number(get(body, "antennaId"))?,
    };
    if !(antenna.is_finite() && antenna == antenna.trunc() && antenna >= 1.0) {
        return refuse("which antenna? (?antenna=)");
    }
    if antenna >= 9e15 {
        return Err(Fail::Forward);
    }
    let antenna = antenna as i64;
    let place = js::cut(
        &jsutil::trim(&q("location").unwrap_or_default()).to_lowercase(),
        30,
    )?;
    let note = js::cut(&q("note").unwrap_or_default(), 200)?;
    let or = |a: &str, b: &str| if a.is_empty() { b } else { a }.to_string();

    if let Value::String(text) = body {
        let s = import::read_touchstone(text)?;
        if s.f.len() < 2 {
            return refuse("no S11 data found: expected a Touchstone .s1p file");
        }
        if s.f.len() > MAX_IMPORT {
            return refuse(too_many());
        }
        let mut name = q("name").unwrap_or_else(|| "imported".into());
        let n = name.len();
        if n >= 4
            && name.is_char_boundary(n - 4)
            && (name[n - 4..].eq_ignore_ascii_case(".s1p")
                || name[n - 4..].eq_ignore_ascii_case(".s2p"))
        {
            name.truncate(n - 4);
        }
        let name = or(&js::cut(&name, 40)?, "imported");
        return save_scan(
            c,
            NewScan {
                antenna,
                taken: when(Some(&q("taken").unwrap_or_default()), tz)?,
                location: or(&place, "shack"),
                source: "file".into(),
                note: or(&note, &name),
                spots: J::Arr(vec![]),
                meta: empty_object(),
                key: None,
                sweeps: vec![NewSweep::from_scan(name, s)],
            },
        );
    }

    let text_of = |k: &str| get(body, k).and_then(Value::as_str);
    let sweeps_in = get(body, "sweeps").and_then(Value::as_array);
    if sweeps_in.is_some_and(|l| points_in(l) > MAX_IMPORT) {
        return refuse(too_many());
    }
    // the Mac capture kit: {kind: 'scan', label, time, raw, sweeps: [{name, start_hz, stop_hz, points, freq_hz, re, im}]}
    if text_of("kind") == Some("scan")
        && let Some(list) = sweeps_in
    {
        let label = js::string_or(get(body, "label"), "")?;
        let key = format!("capture:{}:{label}", js::string_or(get(body, "time"), "")?);
        if let Some(id) = duplicate(c, Some(&key))? {
            return Ok(id_answer(id, true));
        }
        let raw = get(body, "raw") != Some(&Value::Bool(false));
        let mut calibration: Vec<(String, J)> = vec![];
        let mut sweeps = vec![];
        for w in list {
            if !w.is_object() {
                return Err(Fail::Forward);
            }
            let mut s = Scan {
                f: import::required_list(w, "freq_hz")?,
                re: import::required_list(w, "re")?,
                im: import::required_list(w, "im")?,
            };
            let name = js::string(get(w, "name"))?;
            if inherited_key(&name) {
                return Err(Fail::Forward);
            }
            if raw {
                let grid = (
                    js::number(get(w, "start_hz"))?,
                    js::number(get(w, "stop_hz"))?,
                    js::number(get(w, "points"))?,
                );
                let Some((terms, taken, how)) = terms_for(c, grid, &s.f)? else {
                    return refuse(format!(
                        "sweep {name}: no calibration covers it here; calibrate first"
                    ));
                };
                if s.re.len() != s.f.len() || s.im.len() != s.f.len() {
                    return Err(Fail::Forward);
                }
                calibration.push((
                    name.clone(),
                    obj([("when", J::from(taken)), ("how", J::from(how))]),
                ));
                s = cal::correct(&s, &terms);
            }
            sweeps.push(NewSweep::from_scan(name, s));
        }
        let mut meta = vec![];
        if let Some(d) = get(body, "device") {
            meta.push(("device".to_string(), J::from_value(d)));
        }
        meta.push((
            "calibration".to_string(),
            if raw {
                J::Obj(w1giv_core::log::js_key_order(calibration))
            } else {
                J::from("NanoVNA's own calibration")
            },
        ));
        let location = if place.is_empty() {
            import::infer_location(&label)
                .unwrap_or("shack")
                .to_string()
        } else {
            place
        };
        return save_scan(
            c,
            NewScan {
                antenna,
                taken: when(text_of("time"), tz)?,
                location,
                source: "field".into(),
                note: or(&note, &label),
                spots: J::Arr(vec![]),
                meta: J::Obj(meta),
                key: Some(key),
                sweeps,
            },
        );
    }
    // a scan saved by the desktop tool (or exported from here)
    if let Some(list) = sweeps_in {
        let key = match text_of("importKey") {
            Some(k) => Some(js::cut(k, 120)?),
            None => None,
        };
        if let Some(id) = duplicate(c, key.as_deref())? {
            return Ok(id_answer(id, true));
        }
        let mut sweeps = vec![];
        for w in list {
            if !w.is_object() {
                return Err(Fail::Forward);
            }
            let arr = |k: &str| import::number_list(get(w, k));
            let f = match arr("f")? {
                Some(f) if !f.is_empty() => f,
                _ => return refuse("a sweep without frequencies"),
            };
            sweeps.push(NewSweep {
                name: js::cut(&js::string_or(get(w, "name"), "sweep")?, 40)?,
                f,
                re: arr("re")?,
                im: arr("im")?,
                rl: arr("rl")?,
                rl_lo: arr("rlLo")?,
                rl_hi: arr("rlHi")?,
            });
        }
        let mut spots = vec![];
        for s in get(body, "spots")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(z) = get(s, "z").and_then(Value::as_array) else {
                return Err(Fail::Forward);
            };
            spots.push(obj([
                ("f", J::Num(js::number(get(s, "f"))?)),
                (
                    "z",
                    J::Arr(vec![
                        J::Num(js::number(z.first())?),
                        J::Num(js::number(z.get(1))?),
                    ]),
                ),
                ("label", J::from(js::string_or(get(s, "label"), "")?)),
            ]));
        }
        let source = js::string(get(body, "source"))?;
        let source = if ["scan", "tool", "file", "screenshot", "field"].contains(&source.as_str()) {
            source
        } else {
            "file".into()
        };
        let location = if place.is_empty() {
            js::cut(
                &js::string_or(get(body, "location"), "shack")?.to_lowercase(),
                30,
            )?
        } else {
            place
        };
        return save_scan(
            c,
            NewScan {
                antenna,
                taken: when(text_of("taken"), tz)?,
                location,
                source,
                note: js::cut(&js::string_or(get(body, "note"), &note)?, 300)?,
                spots: J::Arr(spots),
                meta: get(body, "meta")
                    .filter(|m| !m.is_null())
                    .map_or_else(empty_object, J::from_value),
                key,
                sweeps,
            },
        );
    }
    refuse("not a scan: send a .s1p file, a field capture or a saved scan")
}

/// The id, antenna and place of a scan.
fn scan_row(c: &Connection, id: i64) -> R<(i64, String)> {
    c.query_row(
        "SELECT antenna_id, location FROM vna_scans WHERE id = ?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(no_scan)
}

fn change(
    c: &Connection,
    what: Change,
    req: &Req,
    ct: Option<&str>,
    body: &[u8],
    tz: Option<&str>,
) -> R<J> {
    let done = || obj([("ok", J::Bool(true))]);
    match what {
        Change::SaveProfile(id) => save_profile(c, id, &object_body(ct, body)?),
        Change::DropProfile(id) => {
            c.execute("DELETE FROM vna_profiles WHERE antenna_id = ?", [id])?;
            Ok(done())
        }
        Change::DropScan(id) => {
            scan_row(c, id)?;
            c.execute("DELETE FROM vna_baselines WHERE scan_id = ?", [id])?;
            c.execute("DELETE FROM vna_sweeps WHERE scan_id = ?", [id])?;
            c.execute("DELETE FROM vna_scans WHERE id = ?", [id])?;
            Ok(done())
        }
        Change::Baseline(id) => {
            let (antenna, location) = scan_row(c, id)?;
            c.execute(
                "INSERT INTO vna_baselines (antenna_id, location, scan_id) VALUES (?,?,?) ON CONFLICT(antenna_id, location) DO UPDATE SET scan_id = excluded.scan_id",
                params![antenna, location, id],
            )?;
            Ok(done())
        }
        Change::Import => {
            let mut v = body_of(ct, body)?;
            if let Value::String(s) = &v
                && jsutil::trim_start(s).starts_with('{')
            {
                v = serde_json::from_str(s)?;
            }
            import_scan(c, &v, &req.query, tz)
        }
    }
}

/// A change, inside the write route's transaction (`write::write`): forwarding rolls back whatever was done.
pub fn write(c: &Connection, req: &Req, ct: Option<&str>, body: &[u8], tz: Option<&str>) -> Out {
    let Some(what) = change_of(req) else {
        return Out::Forward;
    };
    match change(c, what, req, ct, body, tz) {
        Ok(v) => Out::Reply(json_reply(200, &v), false),
        Err(Fail::Refuse(s, m)) => Out::Reply(error_reply(s, m), false),
        Err(Fail::Forward) => Out::Forward,
    }
}

/// What the two GETs of one scan answer, for the differential test: (analysis, `.s1p`). None: passed on.
pub fn scan_texts(c: &Connection, id: i64) -> Option<(String, String)> {
    Some((analyse(c, id).ok()?, touchstone(c, id).ok()?))
}

/// What a change answers, for the differential test: (status, body), in its own transaction. None: passed on.
pub fn change_text(
    c: &Connection,
    req: &Req,
    ct: Option<&str>,
    body: &[u8],
) -> Option<(u16, String)> {
    c.execute_batch("BEGIN IMMEDIATE").ok()?;
    let out = write(c, req, ct, body, Some("UTC"));
    let (end, answer) = match out {
        Out::Reply(r, _) => (
            if r.status == 200 {
                "COMMIT"
            } else {
                "ROLLBACK"
            },
            Some((r.status, String::from_utf8_lossy(&r.body).into_owned())),
        ),
        Out::Forward => ("ROLLBACK", None),
    };
    c.execute_batch(end).ok()?;
    answer
}
