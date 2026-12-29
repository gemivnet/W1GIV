//! The routes that change the log: logging by hand, edits, deletes, busted marks, restores, imports and undoing an
//! import. Ports of `src/features/logentry.ts` and the matching routes of `src/server.ts`. Each answers exactly as the
//! TypeScript does, and after a change tells the TypeScript server (which still owns the uploads) to start them.
//!
//! A request this module cannot answer exactly (a time text only JavaScript's looser date reader takes, a body of an
//! unusual shape) is handed back (`Out::Forward`) and goes to the TypeScript server unchanged.

use super::Req;
use super::qsos::{export_records, qso_json};
use crate::db::{self, QsoFilter, qso_ids};
use crate::entry::{Checked, check_entry, t};
use crate::importer::{UndoError, imports, undo_import};
use crate::log::{AddOpts, Log, LogError, QsoEdit, qrz_from_of};
use crate::respond::Reply;
use crate::state::AppState;
use axum::http::Method;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use w1giv_core::adif::{AdifRecord, parse_adif, write_adif};
use w1giv_core::config::Station;
use w1giv_core::log::{JsDate, js_string, js_truthy, parse_js_date};
use w1giv_core::qso::upload_problem;
use w1giv_core::stations::{assign_station, new_qso_problems};

/// What a write route made of a request.
pub enum Out {
    /// Answer with this; `kick` when the change should start the uploads.
    Reply(Reply, bool),
    /// Not answered here: pass the request on to the TypeScript server.
    Forward,
}

const BUSY: &str = "the log is in use by another program; try again in a moment";
/// The largest body the TypeScript server reads.
pub const MAX_BODY: usize = 20 * 1024 * 1024;

fn error(status: u16, m: impl Into<String>) -> Out {
    Out::Reply(Reply::json(status, &json!({ "error": m.into() })), false)
}

fn id_of(s: &str) -> Option<i64> {
    // digits past an i64 name nothing, as the number JavaScript makes of them does
    (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse().unwrap_or(i64::MAX))
}

/// Which write route a request is (so the guard runs before it and the body is read).
pub fn is_write(req: &Req) -> bool {
    let p = req.path.as_str();
    let m = &req.method;
    let rest = |pre: &str| p.strip_prefix(pre);
    if super::vna::is_write(req) {
        return true;
    }
    (*m == Method::POST
        && (matches!(
            p,
            "/api/logentry"
                | "/api/logentry/check"
                | "/api/logentry/export"
                | "/api/import"
                | "/api/qsos"
        ) || rest("/api/logentry/imports/")
            .is_some_and(|r| r.strip_suffix("/undo").is_some_and(|i| id_of(i).is_some()))
            || rest("/api/qsos/restore/").is_some_and(|i| id_of(i).is_some())
            || rest("/api/qsos/").is_some_and(|r| {
                r.strip_suffix("/unbust")
                    .is_some_and(|i| id_of(i).is_some())
            })))
        || ((*m == Method::PUT || *m == Method::DELETE)
            && rest("/api/qsos/").is_some_and(|i| id_of(i).is_some()))
        || (*m == Method::PUT && rest("/api/logentry/").is_some_and(|i| id_of(i).is_some()))
}

/// The GET routes of the log entry page.
pub fn is_read(req: &Req) -> bool {
    let p = req.path.as_str();
    req.method == Method::GET
        && (matches!(p, "/api/logentry/ids" | "/api/logentry/imports")
            || p.strip_prefix("/api/logentry/neighbors/")
                .is_some_and(|i| id_of(i).is_some()))
}

fn is_json(ct: Option<&str>) -> bool {
    ct.unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
}

/// What a body that does not parse is answered: 400, except a number too large for a double (`1e400`), which
/// JavaScript reads as Infinity: that request goes to the TypeScript server.
fn bad_json(e: &serde_json::Error) -> Out {
    if e.to_string().contains("number out of range") {
        Out::Forward
    } else {
        error(400, "send JSON")
    }
}

/// `c.body()`: the JSON when the client sent JSON, else the text. Err: the 400 for JSON that is not.
pub(crate) fn body_of(ct: Option<&str>, body: &[u8]) -> Result<Value, Out> {
    let text = String::from_utf8_lossy(body);
    if is_json(ct) {
        w1giv_core::jsutil::from_js::<Value>(if text.is_empty() { "null" } else { &text })
            .map_err(|e| bad_json(&e))
    } else {
        Ok(Value::String(text.into_owned()))
    }
}

fn object(v: &Value) -> Value {
    if v.is_object() || v.is_array() {
        v.clone()
    } else {
        json!({})
    }
}

fn busy_or(e: &LogError) -> Out {
    let m = e.message();
    if m.contains("database is locked") || m.contains("database table is locked") {
        error(503, BUSY)
    } else {
        error(500, m)
    }
}

fn fate(st: &Station, qrz: &std::collections::HashMap<String, String>) -> String {
    let lotw = if st.upload {
        "goes to LoTW with the next upload"
    } else {
        "stays off LoTW (this station does not upload)"
    };
    format!(
        "It {lotw}{}.",
        if qrz.get(&st.id).is_some_and(|k| !k.is_empty()) {
            " and to QRZ"
        } else {
            ""
        }
    )
}

fn kind_text(s: &Station) -> &'static str {
    match s.kind {
        w1giv_core::config::StationKind::Fixed => "fixed",
        w1giv_core::config::StationKind::Portable => "portable",
        w1giv_core::config::StationKind::Mobile => "mobile",
    }
}

fn check_json(
    log: &Log,
    r: &Checked,
    qrz: &std::collections::HashMap<String, String>,
    now: i64,
) -> Map<String, Value> {
    let d = r
        .station
        .map(|s| log.defaults_of(&r.rec, &s.id))
        .unwrap_or_default();
    let mut m = Map::new();
    m.insert("problems".into(), json!(r.problems));
    m.insert("warnings".into(), json!(r.warnings));
    m.insert(
        "rec".into(),
        serde_json::to_value(&r.rec).unwrap_or(Value::Null),
    );
    m.insert(
        "station".into(),
        r.station
            .map(|s| {
                json!({
                    "id": s.id, "name": s.name, "callsign": s.callsign,
                    "grid": r.rec.get("MY_GRIDSQUARE").unwrap_or(&s.grid),
                    "kind": kind_text(s), "archive": s.archive, "upload": s.upload,
                })
            })
            .unwrap_or(Value::Null),
    );
    m.insert(
        "fate".into(),
        json!(
            r.station
                .filter(|s| !s.archive)
                .map(|s| fate(s, qrz))
                .unwrap_or_default()
        ),
    );
    m.insert(
        "choices".into(),
        Value::Array(
            r.choices
                .iter()
                .map(
                    |s| json!({ "id": s.id, "name": s.name, "grid": s.grid, "kind": kind_text(s) }),
                )
                .collect(),
        ),
    );
    m.insert(
        "defaults".into(),
        json!({ "rig": d.get("MY_RIG").cloned().unwrap_or_default(), "antenna": d.get("MY_ANTENNA").cloned().unwrap_or_default() }),
    );
    m.insert(
        "duplicates".into(),
        Value::Array(
            r.duplicates
                .iter()
                .map(|q| qso_json(q, Some(qrz), now))
                .collect(),
        ),
    );
    m
}

/// The ids a Logbook filter matches, and the position of one in them.
fn filter_of(app: &AppState, req: &Req, stations: &[Station]) -> QsoFilter {
    let linked = app.qrz_logbooks();
    QsoFilter::from_query(&req.query, stations, &|id| linked.contains_key(id))
}

/// GET /api/logentry/ids, /neighbors/:id and /imports.
pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let p = req.path.clone();
    let q = Req {
        method: req.method.clone(),
        path: req.path.clone(),
        query: req.query.clone(),
    };
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        if p == "/api/logentry/imports" {
            let tz = a.tz();
            let log = Log::new(&c, &stations, tz.as_deref(), now_ms(), qrz_from_of(a.settings.var("QRZ_FROM")));
            return Some(Reply::json(200, &json!({ "imports": imports(&log, 10).ok()? })));
        }
        let ids = qso_ids(&c, &filter_of(&a, &q, &stations)).ok()?;
        if p == "/api/logentry/ids" {
            return Some(Reply::json(200, &json!({ "ids": ids })));
        }
        let id = id_of(p.strip_prefix("/api/logentry/neighbors/")?)?;
        let i = ids.iter().position(|x| *x == id);
        Some(Reply::json(
            200,
            &json!({
                "newer": match i { Some(i) if i > 0 => json!(ids[i - 1]), _ => Value::Null },
                "older": match i { Some(i) if i + 1 < ids.len() => json!(ids[i + 1]), _ => Value::Null },
                "index": i.map(|i| i as i64).unwrap_or(-1),
                "total": ids.len(),
            }),
        ))
    })
    .await
    .ok()?
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The clock of the log entry form: `clock()`, which is `W1GIV_FAKE_NOW` when that is set.
fn clock_ms(app: &AppState) -> i64 {
    match app.settings.var("W1GIV_FAKE_NOW").filter(|v| !v.is_empty()) {
        Some(t) => w1giv_core::adif::iso_ms(t).unwrap_or_else(now_ms),
        None => now_ms(),
    }
}

/// One write at a time in this process: a request's read, check and write must not interleave with another's.
pub static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether a route reads and then writes on what it read, so one transaction holds the write lock from its first
/// read to its last write. (An import does not hold the lock for the file: it takes it chunk by chunk, so other
/// writes run between chunks, and undoing one takes its own locks.)
fn wants_tx(req: &Req) -> bool {
    let p = req.path.as_str();
    !(p == "/api/logentry/check"
        || p == "/api/logentry/export"
        || p == "/api/import"
        || p == "/api/qsos" && req.method == Method::POST
        || p.starts_with("/api/logentry/imports/"))
}

/// An import: its chunks take the write lock one at a time (`importer::gated`).
fn is_import(req: &Req) -> bool {
    req.path == "/api/import" || req.path == "/api/qsos" && req.method == Method::POST
}

/// The longest a request waits for the log, the lock of this process and SQLite's together (`W1GIV_WRITE_BUDGET_MS`
/// shortens it, for tests).
fn budget(app: &AppState) -> std::time::Duration {
    app.settings
        .var("W1GIV_WRITE_BUDGET_MS")
        .and_then(|v| v.parse().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or(std::time::Duration::from_secs(30))
}

/// Whether the body alone settles that the request is the TypeScript server's (a number too large for a double, or a
/// body that is no object where the route wants one), so no transaction is taken for it.
fn forwards_early(app: &AppState, req: &Req, ct: Option<&str>, body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body);
    let parsed = if is_json(ct) || req.path.starts_with("/api/qsos/") {
        Some(w1giv_core::jsutil::from_js::<Value>(if text.is_empty() {
            "null"
        } else {
            &text
        }))
    } else {
        None
    };
    match parsed {
        Some(Err(e)) => matches!(bad_json(&e), Out::Forward),
        // an edit that is nothing: refused in TypeScript's own words, while it is there to say them
        Some(Ok(Value::Null)) => {
            !app.only && req.method == Method::PUT && req.path.starts_with("/api/qsos/")
        }
        _ => false,
    }
}

/// Whether a route changes nothing, so it need not wait for the others.
fn reads_only(req: &Req) -> bool {
    matches!(
        req.path.as_str(),
        "/api/logentry/check" | "/api/logentry/export"
    )
}

const FAILED: &str = "the request failed inside the server; see its log";

/// An edit of a QSO whose time this server does not read.
fn loose_time(app: &AppState, req: &Req, body: &[u8]) -> bool {
    req.method == Method::PUT
        && (req.path.starts_with("/api/qsos/") || req.path.starts_with("/api/logentry/"))
        && serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|v| v.get("time")?.as_str().map(String::from))
            .is_some_and(|t| matches!(parse_js_date(&t, app.tz().as_deref()), JsDate::Unsupported))
}

/// A write request, answered here or handed back.
pub async fn write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: Vec<u8>) -> Out {
    // a time only JavaScript's looser reader takes: with no TypeScript server to hand it to, it is refused in words
    if app.only && loose_time(app, req, &body) {
        return error(422, "time: not a date (use the form 2026-06-01T12:00:00Z)");
    }
    let a = app.clone();
    let q = Req {
        method: req.method.clone(),
        path: req.path.clone(),
        query: req.query.clone(),
    };
    let started = std::time::Instant::now();
    let budget = budget(app);
    if wants_tx(&q) && forwards_early(app, &q, ct.as_deref(), &body) {
        return Out::Forward;
    }
    let _held = if reads_only(&q) || is_import(&q) {
        None
    } else {
        match tokio::time::timeout(budget, WRITE_LOCK.lock()).await {
            Ok(g) => Some(g),
            Err(_) => return error(503, BUSY),
        }
    };
    let gated = is_import(&q);
    tokio::task::spawn_blocking(move || -> Out {
        let Some(stations) = a.stations() else {
            return Out::Forward;
        };
        let Some(c) = a.db.open_write() else {
            return Out::Forward;
        };
        // what is left of the request's time for SQLite's own wait
        let _ = c.busy_timeout(
            budget
                .saturating_sub(started.elapsed())
                .max(std::time::Duration::from_millis(1)),
        );
        let tz = a.tz();
        let log = Log::new(
            &c,
            &stations,
            tz.as_deref(),
            now_ms(),
            qrz_from_of(a.settings.var("QRZ_FROM")),
        );
        let tx = if wants_tx(&q) {
            match log.begin() {
                Ok(t) => Some(t),
                Err(e) => return busy_or(&e),
            }
        } else {
            None
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let go = || run(&a, &log, &q, ct.as_deref(), &body);
            if gated {
                crate::importer::gated(go)
            } else {
                go()
            }
        }));
        match r {
            Ok(out) => {
                if let Some(tx) = tx {
                    if matches!(out, Out::Forward) {
                        log.abort(tx);
                    } else if let Err(e) = log.commit(tx) {
                        log.abort(tx);
                        return busy_or(&e);
                    }
                }
                out
            }
            Err(_) => {
                crate::importer::ungate();
                // once anything may have been written, the request must not run again in TypeScript
                let wrote = c.total_changes() > 0;
                if let Some(tx) = tx {
                    log.abort(tx);
                }
                eprintln!("write route {} {} panicked", q.method, q.path);
                if wrote {
                    error(500, FAILED)
                } else {
                    Out::Forward
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| error(500, FAILED))
}

fn query_param(req: &Req, k: &str) -> Option<String> {
    db::query_get(&req.query, k)
}

fn run(app: &AppState, log: &Log, req: &Req, ct: Option<&str>, body: &[u8]) -> Out {
    let p = req.path.as_str();
    if p.starts_with("/api/vna/") {
        return super::vna::write(log.c, req, ct, body, log.tz);
    }
    let qrz = app.qrz_logbooks();
    let ok = |v: Value| Out::Reply(Reply::json(200, &v), true);
    match (req.method.as_str(), p) {
        ("POST", "/api/logentry/check") => {
            let b = match body_of(ct, body) {
                Ok(b) => b,
                Err(o) => return o,
            };
            let e = object(&b);
            let l = Log::new(
                log.c,
                log.stations,
                log.tz,
                clock_ms(app),
                log.qrz_from.clone(),
            );
            match check_entry(&l, &e) {
                Ok(r) => Out::Reply(
                    Reply::json(200, &Value::Object(check_json(&l, &r, &qrz, now_ms()))),
                    false,
                ),
                Err(e) => busy_or(&e),
            }
        }
        ("POST", "/api/logentry") => {
            let b = match body_of(ct, body) {
                Ok(b) => b,
                Err(o) => return o,
            };
            let e = object(&b);
            let l = Log::new(
                log.c,
                log.stations,
                log.tz,
                clock_ms(app),
                log.qrz_from.clone(),
            );
            let r = match check_entry(&l, &e) {
                Ok(r) => r,
                Err(e) => return busy_or(&e),
            };
            let body_json = |l: &Log, r: &Checked| check_json(l, r, &qrz, now_ms());
            if !r.problems.is_empty() {
                let mut m = Map::new();
                m.insert("error".into(), json!(r.problems.join(" ")));
                m.extend(body_json(&l, &r));
                return Out::Reply(Reply::json(422, &Value::Object(m)), false);
            }
            let st = r
                .station
                .expect("a checked entry without problems has a station");
            // the page showed one station and the dates now say another (a profile edited, midnight passed)
            if let Some(shown) = e.get("station").filter(|v| js_truthy(v))
                && *shown != json!(st.id)
            {
                let mut m = Map::new();
                m.insert(
                    "error".into(),
                    json!(format!(
                        "This would now be logged to {}. Check it and save again.",
                        st.name
                    )),
                );
                m.extend(body_json(&l, &r));
                return Out::Reply(Reply::json(409, &Value::Object(m)), false);
            }
            if !r.duplicates.is_empty() && e.get("duplicateOk") != Some(&Value::Bool(true)) {
                let mut m = Map::new();
                m.insert(
                    "error".into(),
                    json!(format!(
                        "{} is already in the log around that time.",
                        r.rec.get("CALL").cloned().unwrap_or_default()
                    )),
                );
                m.insert("duplicate".into(), json!(true));
                m.extend(body_json(&l, &r));
                return Out::Reply(Reply::json(409, &Value::Object(m)), false);
            }
            // never merged silently: a likely duplicate was just refused or confirmed as a second contact
            let source = if t(&e, "when").to_lowercase() == "now" {
                "operate"
            } else {
                "manual"
            };
            let a = match log.add_qso(
                &r.rec,
                source,
                AddOpts {
                    lotw_status: None,
                    no_merge: true,
                },
            ) {
                Ok(a) => a,
                Err(e) => return busy_or(&e),
            };
            let Some(a) = a.filter(|a| a.station == st.id) else {
                return error(500, "the QSO could not be saved");
            };
            let b = body_json(&l, &r);
            let Ok(Some(row)) = log.qso(a.id) else {
                return error(500, "the QSO could not be saved");
            };
            ok(
                json!({ "id": a.id, "qso": qso_json(&row, Some(&qrz), now_ms()), "station": b["station"], "fate": b["fate"] }),
            )
        }
        ("PUT", _) if p.starts_with("/api/logentry/") => {
            let Some(id) = id_of(&p["/api/logentry/".len()..]) else {
                return Out::Forward;
            };
            let b = match body_of(ct, body) {
                Ok(b) => b,
                Err(o) => return o,
            };
            let b = if b.is_object() { b } else { json!({}) };
            edit_route(log, &qrz, id, &b, true)
        }
        ("POST", "/api/logentry/export") => {
            let b = match body_of(ct, body) {
                Ok(b) => b,
                Err(o) => return o,
            };
            let list: Vec<i64> = b
                .get("ids")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            let n = match x {
                                Value::Number(n) => n.as_f64()?,
                                Value::String(s) => w1giv_core::jsutil::number(s),
                                Value::Null => 0.0,
                                Value::Bool(b) => f64::from(u8::from(*b)),
                                // Number([5]) is 5, Number([]) 0, Number({}) NaN: through the text
                                other => w1giv_core::jsutil::number(&js_string(other)),
                            };
                            (n == n.trunc() && n > 0.0 && n < 9e15).then_some(n as i64)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if list.is_empty() {
                return Out::Reply(Reply::json(400, &json!({ "error": "send { ids }" })), false);
            }
            let rows = match db::qsos(log.c, &QsoFilter::default()) {
                Ok(r) => r
                    .into_iter()
                    .filter(|r| list.contains(&r.id))
                    .collect::<Vec<_>>(),
                Err(e) => return error(500, e.to_string()),
            };
            match export_records(log.c, &rows, false) {
                Ok(recs) => Out::Reply(
                    Reply::text(200, write_adif(&recs, "w1giv"), "text/plain"),
                    false,
                ),
                Err(e) => error(500, e.to_string()),
            }
        }
        ("POST", _) if p.starts_with("/api/logentry/imports/") => {
            let Some(id) = id_of(p["/api/logentry/imports/".len()..].trim_end_matches("/undo"))
            else {
                return Out::Forward;
            };
            match undo_import(log, id) {
                Ok(r) => ok(r),
                Err(UndoError::Busy(m)) => {
                    Out::Reply(Reply::json(409, &json!({ "error": m })), false)
                }
                Err(UndoError::Other(m)) => {
                    Out::Reply(Reply::json(422, &json!({ "error": m })), false)
                }
            }
        }
        ("POST", _) if p.starts_with("/api/qsos/restore/") => {
            let Some(id) = id_of(&p["/api/qsos/restore/".len()..]) else {
                return Out::Forward;
            };
            match log.restore_qso(id) {
                Ok(id) => ok(json!({ "id": id })),
                Err(e) => failure(&e),
            }
        }
        ("POST", _) if p.starts_with("/api/qsos/") && p.ends_with("/unbust") => {
            let Some(id) = id_of(&p["/api/qsos/".len()..p.len() - "/unbust".len()]) else {
                return Out::Forward;
            };
            match log.unbust(id) {
                Ok(()) => ok(json!({ "id": id })),
                Err(e) => failure(&e),
            }
        }
        ("PUT" | "DELETE", _) if p.starts_with("/api/qsos/") => {
            let Some(id) = id_of(&p["/api/qsos/".len()..]) else {
                return Out::Forward;
            };
            match log.qso(id) {
                Ok(Some(_)) => {}
                Ok(None) => return error(404, "not found"),
                Err(e) => return busy_or(&e),
            }
            if req.method == Method::DELETE {
                let call = query_param(req, "call").map(Value::String);
                let updated = query_param(req, "updated").map(Value::String);
                return match log
                    .expect(id, call.as_ref(), updated.as_ref())
                    .and_then(|_| log.delete_qso(id))
                {
                    Ok((deleted, busted, undo)) => ok(match undo {
                        Some(u) => json!({ "deleted": deleted, "busted": busted, "undo": u }),
                        None => json!({ "deleted": deleted, "busted": busted }),
                    }),
                    Err(e) => failure(&e),
                };
            }
            let text = String::from_utf8_lossy(body);
            let b = match w1giv_core::jsutil::from_js::<Value>(if text.is_empty() {
                "{}"
            } else {
                &text
            }) {
                Ok(b) => b,
                Err(e) => return bad_json(&e),
            };
            // TypeScript reads nothing from a list, a number or a text: an edit that changes no field
            if b.is_null() {
                if !app.only {
                    return Out::Forward;
                }
                return error(422, "send JSON");
            }
            let b = if b.is_object() { b } else { json!({}) };
            edit_route(log, &qrz, id, &b, false)
        }
        ("POST", "/api/import") => {
            let name: String = query_param(req, "name")
                .unwrap_or_else(|| "upload.adi".into())
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ' '))
                .take(80)
                .collect();
            let name = if name.is_empty() {
                "upload.adi".to_string()
            } else {
                name
            };
            match crate::importer::import_adif(log, body, &format!("import:{name}")) {
                Ok(v) => ok(v),
                Err(e) => busy_or(&e),
            }
        }
        ("POST", "/api/qsos") => post_qsos(log, ct, body),
        _ => Out::Forward,
    }
}

fn failure(e: &LogError) -> Out {
    match e {
        LogError::Unsupported => Out::Forward,
        LogError::LosesConfirmation(m) => Out::Reply(
            Reply::json(409, &json!({ "error": m, "losesConfirmation": true })),
            false,
        ),
        LogError::Conflict(m) => Out::Reply(Reply::json(409, &json!({ "error": m })), false),
        LogError::Other(m) => Out::Reply(Reply::json(422, &json!({ "error": m })), false),
    }
}

/// PUT /api/logentry/:id (`full`: every field) and PUT /api/qsos/:id (the fields the QSO page has had since the start).
fn edit_route(
    log: &Log,
    qrz: &std::collections::HashMap<String, String>,
    id: i64,
    b: &Value,
    full: bool,
) -> Out {
    match log.qso(id) {
        Ok(Some(_)) => {}
        Ok(None) => return error(404, "not found"),
        Err(e) => return busy_or(&e),
    }
    let get = |k: &str| match b.get(k) {
        None | Some(Value::Null) => None,
        Some(v) => Some(js_string(v)),
    };
    let edit = QsoEdit {
        call: get("call"),
        band: get("band"),
        mode: get("mode"),
        submode: get("submode"),
        freq: get("freq"),
        time: get("time"),
        rst_sent: get("rstSent"),
        rst_rcvd: get("rstRcvd"),
        grid: get("grid"),
        name: get("name"),
        qth: get("qth"),
        comment: get("comment"),
        notes: get("notes"),
        state: if full { get("state") } else { None },
        power: if full { get("power") } else { None },
        rig: if full { get("rig") } else { None },
        antenna: if full { get("antenna") } else { None },
        lose_confirmation: b.get("loseConfirmation") == Some(&Value::Bool(true)),
    };
    let ex = b.get("expect").filter(|v| js_truthy(v));
    let r = log
        .expect(
            id,
            ex.and_then(|e| e.get("call")),
            ex.and_then(|e| e.get("updated")),
        )
        .and_then(|_| log.edit_qso(id, &edit));
    match r {
        Ok((nid, busted)) => {
            let Ok(Some(row)) = log.qso(nid) else {
                return error(500, "no such QSO");
            };
            let mut m = Map::new();
            m.insert("id".into(), json!(nid));
            if let Some(b) = busted {
                m.insert("busted".into(), json!(b));
            }
            m.insert("qso".into(), qso_json(&row, Some(qrz), now_ms()));
            Out::Reply(Reply::json(200, &Value::Object(m)), true)
        }
        Err(e) => failure(&e),
    }
}

/// POST /api/qsos: contacts as ADIF or JSON, refused whole when one cannot be logged.
fn post_qsos(log: &Log, ct: Option<&str>, body: &[u8]) -> Out {
    let text = String::from_utf8_lossy(body).into_owned();
    let adif = if is_json(ct) {
        let parsed = match w1giv_core::jsutil::from_js::<Value>(&text) {
            Ok(v) => v,
            Err(e) => return bad_json(&e),
        };
        let items = match parsed {
            Value::Array(a) => a,
            other => vec![other],
        };
        let mut list: Vec<AdifRecord> = vec![];
        for it in items {
            let Value::Object(m) = it else {
                return Out::Forward;
            };
            list.push(
                m.iter()
                    .map(|(k, v)| (k.to_uppercase(), js_string(v)))
                    .collect(),
            );
        }
        write_adif(&list, "w1giv")
    } else {
        text
    };
    let records = parse_adif(adif.as_bytes()).records;
    let mut refused: Vec<Value> = new_qso_problems(log.stations, &records, log.tz)
        .into_iter()
        .map(|p| serde_json::to_value(p).unwrap_or(Value::Null))
        .collect();
    if refused.is_empty() {
        for (index, r) in records.iter().enumerate() {
            let id = assign_station(r, log.stations, log.tz);
            let Some(st) = log.stations.iter().find(|s| s.id == id) else {
                continue;
            };
            let mut rec = AdifRecord::new();
            rec.insert("STATION_CALLSIGN".into(), st.callsign.clone());
            for (k, v) in r {
                rec.insert(k.clone(), v.clone());
            }
            if let Some(reason) = upload_problem(&rec, now_ms()) {
                let mut m = Map::new();
                m.insert("index".into(), json!(index));
                if let Some(c) = r.get("CALL") {
                    m.insert("call".into(), json!(c));
                }
                m.insert("reason".into(), json!(reason));
                refused.push(Value::Object(m));
            }
        }
    }
    if !refused.is_empty() {
        return Out::Reply(
            Reply::json(
                422,
                &json!({ "error": "nothing was logged", "refused": refused }),
            ),
            false,
        );
    }
    match crate::importer::import_adif(log, adif.as_bytes(), "api") {
        Ok(v) => Out::Reply(Reply::json(200, &v), true),
        Err(e) => busy_or(&e),
    }
}
