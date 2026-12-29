//! The contest log: `src/features/contest.ts` (rules and scoring in `w1giv_core::contest`). Without the unit `spots`
//! the band map stays with the TypeScript server, which holds the live spots.

use super::Req;
use super::feature::{Cx, R, Stop, bad, body_object, id_of, ok, read, write};
use super::write::{Out, WRITE_LOCK};
use crate::db::{self, QsoRow};
use crate::log::{AddOpts, AddResult, next_id_sql, query_maps, sources_of, use_id};
use crate::respond::Reply;
use crate::state::AppState;
use axum::http::Method;
use rusqlite::{OptionalExtension, Row as SqlRow, params};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};
use w1giv_core::config::{Station, StationKind};
use w1giv_core::contest::{
    self as core, ContestDef, ContestQso, Fields, Here, Input, Refused, Session,
};
use w1giv_core::contests::Contest;
use w1giv_core::jsutil;
use w1giv_core::log::{is_index_key, iso_from_ms, js_string};
use w1giv_core::qso::core as qso_core;

const BASE: &str = "/api/contest/";

/// (session id, what follows it) of `/api/contest/sessions/<id>…`.
fn session_path(p: &str) -> Option<(i64, &str)> {
    let rest = p.strip_prefix("/api/contest/sessions/")?;
    let end = rest.find('/').unwrap_or(rest.len());
    Some((id_of(&rest[..end])?, &rest[end..]))
}

fn qso_path(rest: &str) -> Option<i64> {
    id_of(rest.strip_prefix("/qsos/")?)
}

pub fn is_band_map(app: &AppState, p: &str) -> bool {
    session_path(p).is_some_and(|(_, r)| r == "/bandmap") && crate::owns::owns(app, "spots")
}

pub fn is_read(p: &str) -> bool {
    matches!(
        p,
        "/api/contest/defs"
            | "/api/contest/suggest"
            | "/api/contest/match"
            | "/api/contest/sessions"
    ) || session_path(p).is_some_and(|(_, r)| matches!(r, "" | "/check" | "/cabrillo"))
}

pub fn is_write(req: &Req) -> bool {
    let p = req.path.as_str();
    if !p.starts_with(BASE) {
        return false;
    }
    if req.method == Method::POST {
        return p == "/api/contest/sessions" || session_path(p).is_some_and(|(_, r)| r == "/qsos");
    }
    (req.method == Method::PUT || req.method == Method::DELETE)
        && session_path(p).is_some_and(|(_, r)| r.is_empty() || qso_path(r).is_some())
}

// ── reading ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// Stored JSON as written by this program; anything else (or a key JavaScript would move) is the TypeScript server's.
fn stored<T: DeserializeOwned>(text: &str) -> R<T> {
    serde_json::from_str(text).map_err(|_| Stop::Forward)
}

fn fields(text: &str) -> R<Fields> {
    let f: Fields = stored(text)?;
    if f.keys().any(|k| is_index_key(k)) {
        return Err(Stop::Forward);
    }
    Ok(f)
}

struct Raw {
    session: Session,
    sent: String,
    category: String,
}

fn raw_session(r: &SqlRow) -> rusqlite::Result<Raw> {
    Ok(Raw {
        session: Session {
            id: r.get("id")?,
            def: r.get("def")?,
            title: r.get("title")?,
            cabrillo: r.get("cabrillo")?,
            station: r.get("station")?,
            callsign: r.get("callsign")?,
            sent: Fields::new(),
            category: Fields::new(),
            started_at: r.get("started_at")?,
            ended_at: r.get("ended_at")?,
            from: r.get("from_at")?,
            to: r.get("to_at")?,
        },
        sent: r.get("sent")?,
        category: r.get("category")?,
    })
}

impl Raw {
    fn read(self) -> R<Session> {
        Ok(Session {
            sent: fields(&self.sent)?,
            category: fields(&self.category)?,
            ..self.session
        })
    }
}

fn get_session(c: &rusqlite::Connection, id: i64) -> R<Option<Session>> {
    c.query_row(
        "SELECT * FROM contest_sessions WHERE id = ?",
        [id],
        raw_session,
    )
    .optional()?
    .map(Raw::read)
    .transpose()
}

fn id_session(cx: &Cx, id: i64) -> R<Session> {
    match get_session(cx.c(), id)? {
        Some(s) => Ok(s),
        None => bad("no such contest session"),
    }
}

fn def_of(s: &Session) -> R<&'static ContestDef> {
    core::contest_def(&s.def).ok_or(Stop::Forward)
}

fn scored(cx: &Cx, s: &Session) -> R<Vec<ContestQso>> {
    let d = def_of(s)?;
    let mut st = cx.c().prepare(
        "SELECT c.*, (m.id IS NOT NULL AND json_extract(iif(json_valid(m.fields), m.fields, NULL), '$.APP_W1GIV_BUSTED') IS NULL) AS kept FROM contest_qsos c
    LEFT JOIN qsos m ON m.id = COALESCE(c.qso_id, (SELECT x.id FROM qsos x WHERE x.call = c.call AND x.band = c.band AND ABS(strftime('%s', x.ts) - strftime('%s', c.ts)) <= 120 LIMIT 1)) WHERE c.session = ? ORDER BY c.ts, c.id",
    )?;
    let mut q = st.query([s.id])?;
    let mut rows = vec![];
    while let Some(r) = q.next()? {
        let ts: String = r.get("ts")?;
        // a time that does not read is left to JavaScript's own reader
        w1giv_core::adif::iso_ms(&ts).ok_or(Stop::Forward)?;
        rows.push(core::Row {
            id: r.get("id")?,
            ts,
            call: r.get("call")?,
            band: r.get("band")?,
            mode: r.get("mode")?,
            freq: r.get("freq")?,
            sent: fields(&r.get::<_, String>("sent")?)?,
            rcvd: fields(&r.get::<_, String>("rcvd")?)?,
            qso_id: r.get("qso_id")?,
            kept: r.get::<_, i64>("kept")? != 0,
        });
    }
    let cty = cx.app.cty(cx.c());
    Ok(core::scored(
        &|call| cty.resolve(call),
        d,
        s,
        &rows,
        cx.log.now_ms,
    ))
}

fn value<T: serde::Serialize>(v: &T) -> R<Value> {
    serde_json::to_value(v).map_err(|_| Stop::Forward)
}

fn list_sessions(cx: &Cx) -> R<Reply> {
    let mut st = cx.c().prepare("SELECT s.*, (SELECT COUNT(*) FROM contest_qsos q WHERE q.session = s.id) AS n FROM contest_sessions s ORDER BY started_at DESC")?;
    let rows = st
        .query_map([], |r| Ok((raw_session(r)?, r.get::<_, i64>("n")?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = vec![];
    for (raw, n) in rows {
        let mut v = value(&raw.read()?)?;
        v["qsos"] = json!(n);
        out.push(v);
    }
    Ok(ok(Value::Array(out)))
}

fn view(cx: &Cx, s: &Session) -> R<Reply> {
    let d = def_of(s)?;
    let mut list = scored(cx, s)?;
    let worked: Vec<String> = list
        .iter()
        .flat_map(|q| &q.mults)
        .map(|m| core::mult_label(m))
        .collect();
    let needed = d.mult_list.map(|all| {
        all.iter()
            .filter(|m| !worked.iter().any(|w| w == *m))
            .collect::<Vec<_>>()
    });
    let stats = core::stats(d, &list, cx.clock);
    let next = core::next_serial(list.iter().map(|q| &q.sent), serial_used(cx, s.id), None);
    list.reverse();
    let mut m = Map::new();
    m.insert("session".into(), value(s)?);
    m.insert("def".into(), value(&core::def_json(d))?);
    m.insert("stats".into(), value(&stats)?);
    m.insert("nextSerial".into(), value(&jsutil::Num(next))?);
    m.insert("needed".into(), value(&needed)?);
    m.insert("qsos".into(), value(&list)?);
    Ok(ok(Value::Object(m)))
}

/// Spots on one band against this contest log (`bandMap`), with the unit `spots`.
fn band_map(cx: &Cx, id: i64, query: &[(String, String)]) -> R<Reply> {
    let s = id_session(cx, id)?;
    let band = db::query_get(query, "band").unwrap_or_default();
    let band = core::up(&core::one_line(&band));
    let d = def_of(&s)?;
    let list = scored(cx, &s)?;
    let cty = cx.app.cty(cx.c());
    let spots = crate::spots::current(cx.app);
    let out = core::band_map(&|call| cty.resolve(call), d, &s, &list, &band, &spots);
    Ok(ok(Value::Array(out)))
}

fn check(cx: &Cx, id: i64, query: &[(String, String)]) -> R<Reply> {
    let s = id_session(cx, id)?;
    let d = def_of(&s)?;
    let get = |k: &str| db::query_get(query, k);
    let call = get("call").unwrap_or_default();
    let typed_text = get("rcvd").unwrap_or_default();
    // the call and the typed exchange are cut and matched by UTF-16 unit
    if !call.is_ascii() || !typed_text.chars().all(|c| (c as u32) < 0x10000) {
        return Err(Stop::Forward);
    }
    let typed = if typed_text.is_empty() {
        Map::new()
    } else {
        match db::js_value(&typed_text).ok_or(Stop::Forward)? {
            Value::Object(m) => m,
            _ => Map::new(),
        }
    };
    if !typed
        .values()
        .all(|v| js_string(v).chars().all(|c| (c as u32) < 0x10000))
    {
        return Err(Stop::Forward);
    }
    let band = core::up_line(&get("band").unwrap_or_default());
    let mode = get("mode").unwrap_or_else(|| "CW".into());
    let freq =
        Some(jsutil::number(&get("freq").unwrap_or_default())).filter(|f| *f != 0.0 && !f.is_nan());
    let list = scored(cx, &s)?;
    let c = core::up_line(&call);
    let history: Option<String> = cx
        .c()
        .query_row(
            "SELECT q.rcvd FROM contest_qsos q JOIN contest_sessions s ON s.id = q.session WHERE s.def = ? AND q.call = ? ORDER BY q.ts DESC LIMIT 1",
            params![d.id, c],
            |r| r.get(0),
        )
        .optional()?;
    let history = history.map(|t| fields(&t)).transpose()?;
    let cty = cx.app.cty(cx.c());
    let asked = core::Asked {
        call: &call,
        band: &band,
        mode: &mode,
        typed: &typed,
        freq,
    };
    let out = core::check(
        &|call| cty.resolve(call),
        d,
        &s,
        &list,
        history.as_ref(),
        &asked,
        cx.log.now_ms,
    );
    Ok(ok(value(&out)?))
}

fn session_modes(cx: &Cx, id: i64) -> R<Vec<String>> {
    let mut st = cx
        .c()
        .prepare("SELECT mode FROM contest_qsos WHERE session = ?")?;
    Ok(st
        .query_map([id], |r| r.get(0))?
        .collect::<Result<Vec<String>, _>>()?)
}

/// The automatic CONTEST name for the session as it stands.
fn name_of(cx: &Cx, s: &Session, d: &ContestDef, extra: Option<core::Fam>) -> R<String> {
    core::contest_name(s, d, &session_modes(cx, s.id)?, extra).ok_or(Stop::Forward)
}

fn kind_of(st: Option<&Station>) -> &'static str {
    match st.map(|s| s.kind) {
        Some(StationKind::Mobile) => "MOBILE",
        Some(StationKind::Portable) => "PORTABLE",
        _ => "FIXED",
    }
}

fn cabrillo(cx: &Cx, id: i64) -> R<Reply> {
    let s = id_session(cx, id)?;
    let file = format!("{}-{}.log", s.callsign.replace('/', "-"), s.cabrillo);
    // what Node takes in a header
    if !file.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Err(Stop::Forward);
    }
    let d = def_of(&s)?;
    let list = scored(cx, &s)?;
    let name = name_of(cx, &s, d, None)?;
    let st = cx.stations.iter().find(|x| x.id == s.station);
    let profile = st.map(|x| core::Profile {
        grid: &x.grid,
        state: x.state.as_deref(),
        dxcc: Some(x.dxcc.0),
        kind: kind_of(Some(x)),
    });
    let cty = cx.app.cty(cx.c());
    let text = core::cabrillo(
        &|call| cty.resolve(call),
        d,
        &s,
        &list,
        &name,
        profile.as_ref(),
        cx.clock,
    )
    .ok_or(Stop::Forward)?;
    Ok(Reply::text(200, text, "text/plain").header(
        "content-disposition",
        &format!("attachment; filename=\"{file}\""),
    ))
}

// ── the contest's times, from the calendar ────────────────────────────────────────────────────────────────────────

/// When each session last asked the calendar (`ASKED`): at most every 10 minutes.
static ASKED: LazyLock<Mutex<HashMap<Asked, Instant>>> = LazyLock::new(Default::default);
/// The log (by its path), the session's id and when it started.
type Asked = (PathBuf, i64, String);

fn set_window(app: &AppState, s: &Session, list: &[Contest]) -> Option<Session> {
    let ms = w1giv_core::adif::iso_ms;
    let at = ms(&s.started_at)?;
    let mut c: Vec<&Contest> = list
        .iter()
        .filter(|x| {
            x.title == s.title
                && x.start
                    .as_deref()
                    .and_then(ms)
                    .is_some_and(|t| t - at < 6 * 86_400_000)
                && x.end.as_deref().and_then(ms).is_some_and(|t| t > at)
        })
        .collect();
    c.sort_by(|a, b| {
        jsutil::locale_compare(
            a.start.as_deref().unwrap_or(""),
            b.start.as_deref().unwrap_or(""),
        )
    });
    static AND: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i-u)\band\b").unwrap());
    // one run in several parts, or several runs a week, is kept open
    let [only] = c[..] else { return None };
    if AND.is_match(&only.when) {
        return None;
    }
    let (start, end) = (only.start.as_deref()?, only.end.as_deref()?);
    // the calendar writes the last minute (2359Z)
    let end = iso_from_ms(ms(end)? + if end.contains(":59:") { 60_000 } else { 0 });
    let db = app.db.open_write()?;
    db.execute(
        "UPDATE contest_sessions SET from_at = ?, to_at = ? WHERE id = ? AND started_at = ?",
        params![start, end, s.id, s.started_at],
    )
    .ok()?;
    get_session(&db, s.id).ok().flatten()
}

/// The session with its contest's times, once the calendar has them; never waited on for more than 2 s.
async fn windowed(app: &Arc<AppState>, s: Session) -> Session {
    let set = |v: &Option<String>| v.as_deref().is_some_and(|x| !x.is_empty());
    if set(&s.from) || set(&s.ended_at) {
        return s;
    }
    {
        let mut asked = ASKED.lock().unwrap();
        let key = (app.db.path.clone(), s.id, s.started_at.clone());
        if asked
            .get(&key)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(600))
        {
            return s;
        }
        asked.insert(key, Instant::now());
    }
    let (a, old) = (app.clone(), s.clone());
    let got = tokio::spawn(async move {
        let Some(Ok(list)) = super::contests::list(&a).await else {
            return old;
        };
        let _held = WRITE_LOCK.lock().await;
        let (b, o) = (a.clone(), old.clone());
        tokio::task::spawn_blocking(move || set_window(&b, &o, &list))
            .await
            .ok()
            .flatten()
            .unwrap_or(old)
    });
    match tokio::time::timeout(Duration::from_secs(2), got).await {
        Ok(Ok(x)) => x,
        _ => s,
    }
}

/// Major contests on now or starting within a day, with the definition that fits each.
async fn suggest(app: &Arc<AppState>) -> Option<Reply> {
    let now = super::contests::clock_ms(app);
    let list = match super::contests::list(app).await? {
        Ok(l) => l,
        Err(_) => return Some(ok(json!([]))),
    };
    let ms = w1giv_core::adif::iso_ms;
    let mut out: Vec<(String, Map<String, Value>, u32)> = vec![];
    for c in list {
        let Some(start) = c.start.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        let soon = ms(start).is_some_and(|t| t - now < 86_400_000);
        let live = c
            .end
            .as_deref()
            .filter(|e| !e.is_empty())
            .is_none_or(|e| ms(e).is_some_and(|t| t > now));
        if !(c.major && soon && live) {
            continue;
        }
        if let Some(had) = out.iter_mut().find(|x| x.0 == c.title) {
            had.2 += 1;
            continue;
        }
        // the mode the title names, else the only one the rules allow (CWT is CW)
        let d = core::def_for_title(&c.title);
        let mode = core::fam_for_title(&c.title)
            .or_else(|| d.filter(|d| d.fams.len() == 1).map(|d| d.fams[0]));
        let mut m = Map::new();
        m.insert("title".into(), json!(c.title));
        m.insert("start".into(), json!(start));
        if let Some(e) = &c.end {
            m.insert("end".into(), json!(e));
        }
        m.insert("def".into(), json!(d.map_or("GENERIC", |d| d.id)));
        if let Some(f) = mode {
            m.insert("mode".into(), json!(f.as_str()));
        }
        out.push((c.title, m, 1));
    }
    Some(ok(Value::Array(
        out.into_iter()
            .map(|(_, mut m, n)| {
                m.insert("sessions".into(), json!(n));
                Value::Object(m)
            })
            .collect(),
    )))
}

pub async fn route_read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let p = req.path.as_str();
    let query = req.query.clone();
    match p {
        "/api/contest/defs" => {
            let defs: Vec<core::DefJson> = core::CONTESTS.iter().map(core::def_json).collect();
            Some(ok(serde_json::to_value(defs).ok()?))
        }
        "/api/contest/suggest" => suggest(app).await,
        "/api/contest/match" => {
            let raw = db::query_get(&query, "title").unwrap_or_default();
            if raw.chars().any(|c| c as u32 >= 0x10000) {
                return None;
            }
            let title = jsutil::slice16(jsutil::trim(&raw), 0, 120);
            let (def, mode) = core::match_title(&title);
            let mut m = Map::new();
            m.insert("title".into(), json!(title));
            m.insert("def".into(), json!(def));
            if let Some(f) = mode {
                m.insert("mode".into(), json!(f.as_str()));
            }
            Some(ok(Value::Object(m)))
        }
        "/api/contest/sessions" => read(app, list_sessions).await,
        _ => {
            let (id, rest) = session_path(p)?;
            match rest {
                "/check" => read(app, move |cx| check(cx, id, &query)).await,
                "/cabrillo" => read(app, move |cx| cabrillo(cx, id)).await,
                "/bandmap" => read(app, move |cx| band_map(cx, id, &query)).await,
                "" => {
                    let a = app.clone();
                    let s = tokio::task::spawn_blocking(move || {
                        let c = a.db.ready()?;
                        get_session(&c, id).ok()
                    })
                    .await
                    .ok()??;
                    let Some(s) = s else {
                        return Some(Reply::json(
                            422,
                            &json!({ "error": "no such contest session" }),
                        ));
                    };
                    def_of(&s).ok()?;
                    let s = windowed(app, s).await;
                    read(app, move |cx| view(cx, &s)).await
                }
                _ => None,
            }
        }
    }
}

// ── changing ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// A typed Cabrillo CONTEST name, checked; None means the automatic one.
fn custom_name(v: Option<&Value>) -> R<Option<String>> {
    let n = core::upv(v);
    if n.is_empty() {
        return Ok(None);
    }
    if !core::cabrillo_name_ok(&n) {
        return bad(
            "the Cabrillo contest name is letters, digits and hyphens, at most 32 characters (like OH-QSO-PARTY)",
        );
    }
    Ok(Some(n))
}

fn to_text<T: serde::Serialize>(v: &T) -> R<String> {
    jsutil::to_json(v).map_err(|_| Stop::Forward)
}

fn create(cx: &Cx, b: &Map<String, Value>) -> R<Session> {
    let name = match b.get("def") {
        None => "undefined".to_string(),
        Some(v) => js_string(v),
    };
    let Some(d) = core::contest_def(&core::text(b.get("def"))) else {
        let ids: Vec<&str> = core::CONTESTS.iter().map(|c| c.id).collect();
        return bad(format!(
            "unknown contest: {name}; one of {}",
            ids.join(", ")
        ));
    };
    let Some(st) = w1giv_core::stations::live_station(cx.stations, &cx.today()) else {
        return bad("no live station profile to log from");
    };
    let fam = core::fam_of_category(&core::text(b.get("category").and_then(|c| c.get("mode"))));
    let now = cx.log.now_iso();
    let title = match b.get("title").filter(|v| !v.is_null()) {
        Some(v) => js_string(v),
        None => d.name.to_string(),
    };
    let custom = custom_name(b.get("cabrillo"))?;
    cx.c().execute(
        &format!(
            "INSERT INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, created_at)
    VALUES ({}, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            next_id_sql("contest_sessions")
        ),
        params![
            d.id,
            jsutil::slice16(&title, 0, 100),
            core::cabrillo_name(d, fam, custom.as_deref(), cx.clock),
            st.id,
            st.callsign.to_uppercase(),
            to_text(&core::session_sent(d, b.get("sent")))?,
            to_text(&core::category(b.get("category")))?,
            now,
            now
        ],
    )?;
    let made = use_id(cx.c(), "contest_sessions", cx.c().last_insert_rowid())?;
    get_session(cx.c(), made)?.ok_or(Stop::Forward)
}

fn update(cx: &Cx, id: i64, ct: Option<&str>, body: &[u8]) -> R<Reply> {
    id_session(cx, id)?;
    let b = body_object(ct, body)?;
    let s = id_session(cx, id)?;
    let d = def_of(&s)?;
    let sent = match b.get("sent") {
        Some(v) => core::session_sent(d, Some(v)),
        None => s.sent.clone(),
    };
    let category = match b.get("category") {
        Some(v) => core::category(Some(v)),
        None => s.category.clone(),
    };
    let ended = match b.get("end") {
        Some(Value::Bool(true)) => Some(cx.log.now_iso()),
        Some(Value::Bool(false)) => None,
        _ => s.ended_at.clone(),
    };
    // a typed name stays; '' goes back to the automatic one
    let mut name = s.cabrillo.clone();
    if b.contains_key("cabrillo") {
        name = custom_name(b.get("cabrillo"))?.unwrap_or_else(|| d.cabrillo.to_string());
    }
    if core::auto_names(d).contains(&name) {
        let as_if = Session {
            category: category.clone(),
            cabrillo: d.cabrillo.to_string(),
            ..s.clone()
        };
        name = name_of(cx, &as_if, d, None)?;
    }
    let title = match b.get("title") {
        Some(v) => jsutil::slice16(&core::text(Some(v)), 0, 100),
        None => s.title.clone(),
    };
    cx.c().execute(
        "UPDATE contest_sessions SET title = ?, cabrillo = ?, sent = ?, category = ?, ended_at = ? WHERE id = ?",
        params![title, name, to_text(&sent)?, to_text(&category)?, ended, id],
    )?;
    Ok(ok(value(&id_session(cx, id)?)?))
}

fn delete_session(cx: &Cx, id: i64) -> R<Reply> {
    let s = id_session(cx, id)?;
    cx.c()
        .execute("DELETE FROM contest_qsos WHERE session = ?", [s.id])?;
    cx.c()
        .execute("DELETE FROM contest_sessions WHERE id = ?", [s.id])?;
    cx.c()
        .execute("DELETE FROM state WHERE k = ?", [serial_key(s.id)])?;
    Ok(ok(
        json!({ "deleted": s.id, "note": "the main logbook keeps its copies of these QSOs" }),
    ))
}

/// A mobile's current position only fits a QSO made just now.
const NOW_WINDOW_MS: i64 = 15 * 60_000;

/// `positionOf`: where the profile is now.
fn position_of(cx: &Cx, st: &Station) -> R<Here> {
    if st.kind == StationKind::Mobile
        && let Some(raw) = cx
            .log
            .get_state(&format!("station.{}.position", st.id))
            .filter(|r| !r.is_empty())
    {
        let m: Map<String, Value> = stored(&raw)?;
        let g = |k: &str| match m.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            _ => Err(Stop::Forward),
        };
        return Ok(Here {
            grid: g("grid")?,
            state: g("state")?,
            county: g("county")?,
        });
    }
    Ok(Here {
        grid: Some(st.grid.clone()),
        state: st.state.clone(),
        county: st.county.clone(),
    })
}

fn here_at(cx: &Cx, st: &Station, ts: &str) -> R<(Here, Option<String>)> {
    let at = w1giv_core::adif::iso_ms(ts).ok_or(Stop::Forward)?;
    if st.kind != StationKind::Mobile || cx.clock - at <= NOW_WINDOW_MS {
        return Ok((position_of(cx, st)?, None));
    }
    Ok((
        Here {
            grid: Some(st.grid.clone()),
            state: st.state.clone(),
            county: st.county.clone(),
        },
        Some(format!(
            "logged more than 15 minutes back: MY_GRIDSQUARE is the profile's {}, not the current position; correct it in the log if you were elsewhere",
            st.grid
        )),
    ))
}

fn input(
    cx: &Cx,
    d: &ContestDef,
    s: &Session,
    b: &Map<String, Value>,
    serial: f64,
    keep: Option<&str>,
) -> R<Input> {
    let cty = cx.app.cty(cx.c());
    core::qso_input(
        d,
        s,
        b,
        serial,
        &|call| cty.resolve(call),
        keep,
        cx.clock,
        &|ts| far_from(cx, s, ts, 0, None),
    )
    .map_err(|e| match e {
        Refused::Bad(m) => Stop::Bad(m),
        Refused::Ask(m) => Stop::Ask(m),
        Refused::Unsupported => Stop::Forward,
    })
}

/// How far from the rest of its contest log a typed date may be without a second look.
const FAR_MS: i64 = 7 * 86_400_000;

/// `farFrom`: a typed time that looks like a wrong date, when the contest's own times are not known.
fn far_from(cx: &Cx, s: &Session, ts: &str, but: i64, also: Option<&str>) -> Option<String> {
    if s.from.as_deref().is_some_and(|f| !f.is_empty()) {
        return None;
    }
    let mut st = cx
        .c()
        .prepare("SELECT ts FROM contest_qsos WHERE session = ? AND id != ?")
        .ok()?;
    let mut others = st
        .query_map([s.id, but], |r| r.get::<_, String>(0))
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    others.extend(also.map(String::from));
    let ms = w1giv_core::adif::iso_ms;
    let t = ms(ts)?;
    let far = |x: &String| ms(x).is_some_and(|x| (x - t).abs() > FAR_MS);
    (!others.is_empty() && others.iter().all(far)).then(|| {
        format!(
            "{} is more than a week from the other QSOs in this contest log",
            core::stamp(ts)
        )
    })
}

// The highest serial a session ever gave out is kept, so deleting or fixing that QSO does not free its number.
fn serial_key(session: i64) -> String {
    format!("contest.serial.{session}")
}

fn serial_used(cx: &Cx, session: i64) -> f64 {
    let n = cx
        .log
        .get_state(&serial_key(session))
        .map_or(0.0, |v| jsutil::number(&v));
    if n.is_nan() { 0.0 } else { n }
}

fn use_serials(cx: &Cx, s: &Session, sent: &[&Fields]) -> R<()> {
    let max = core::highest_serial(sent.iter().copied(), Some(def_of(s)?));
    if max > serial_used(cx, s.id) && max <= 9_007_199_254_740_991.0 {
        cx.log
            .set_state(&serial_key(s.id), &jsutil::number_to_string(max))?;
    }
    Ok(())
}

fn station_of<'a>(cx: &Cx<'a>, s: &Session) -> R<&'a Station> {
    match cx.stations.iter().find(|x| x.id == s.station) {
        Some(st) => Ok(st),
        None => bad(format!(
            "station {} is no longer in stations.yaml",
            s.station
        )),
    }
}

type Record = w1giv_core::adif::AdifRecord;

fn record(d: &ContestDef, s: &Session, st: &Station, here: &Here, q: &Input) -> R<Record> {
    let rec = core::adif_for(d, s, &st.grid, st.kind == StationKind::Mobile, here, q)
        .ok_or(Stop::Forward)?;
    Ok(rec.into_iter().collect())
}

fn add(cx: &Cx, rec: &Record) -> R<Option<AddResult>> {
    Ok(cx.log.add_qso(rec, "contest", AddOpts::default())?)
}

fn scored_one(cx: &Cx, s: &Session, id: i64) -> R<Value> {
    let q = scored(cx, s)?
        .into_iter()
        .find(|x| x.id == id)
        .ok_or(Stop::Forward)?;
    value(&q)
}

fn log_qso(cx: &Cx, id: i64, ct: Option<&str>, body: &[u8]) -> R<Reply> {
    let mut s = id_session(cx, id)?;
    let b = body_object(ct, body)?;
    let d = def_of(&s)?;
    let mut st = cx
        .c()
        .prepare("SELECT sent FROM contest_qsos WHERE session = ?")?;
    let sent = st
        .query_map([s.id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .map(|t| fields(t))
        .collect::<R<Vec<_>>>()?;
    let next = core::next_serial(sent.iter(), serial_used(cx, s.id), Some(d));
    let q = input(cx, d, &s, &b, next, None)?;
    // the automatic CONTEST name follows the mode actually worked
    let name = name_of(cx, &s, d, Some(core::fam_of(&q.mode)))?;
    if name != s.cabrillo {
        cx.c().execute(
            "UPDATE contest_sessions SET cabrillo = ? WHERE id = ?",
            params![name, s.id],
        )?;
        s.cabrillo = name;
    }
    let station = station_of(cx, &s)?;
    let (here, note) = here_at(cx, station, &q.ts)?;
    let rec = record(d, &s, station, &here, &q)?;
    let problems =
        w1giv_core::stations::new_qso_problems(cx.stations, std::slice::from_ref(&rec), cx.log.tz);
    if let Some(p) = problems.into_iter().next() {
        return bad(p.reason);
    }
    let added = add(cx, &rec)?;
    if added.as_ref().is_some_and(|a| a.created) {
        cx.kick.set(true);
    }
    cx.c().execute(
        &format!(
            "INSERT INTO contest_qsos (id, session, ts, call, band, mode, freq, sent, rcvd, qso_id, created_main) VALUES ({}, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            next_id_sql("contest_qsos")
        ),
        params![
            s.id,
            q.ts,
            q.call,
            q.band,
            q.mode,
            q.freq,
            to_text(&q.sent)?,
            to_text(&q.rcvd)?,
            added.as_ref().map(|a| a.id),
            i64::from(added.as_ref().is_some_and(|a| a.created))
        ],
    )?;
    let made = use_id(cx.c(), "contest_qsos", cx.c().last_insert_rowid())?;
    use_serials(cx, &s, &[&q.sent])?;
    let mut out = scored_one(cx, &s, made)?;
    if let Some(n) = note {
        out["note"] = json!(n);
    }
    Ok(ok(out))
}

/// A row of `contest_qsos` as a change reads it.
struct Row {
    id: i64,
    ts: String,
    call: String,
    band: String,
    mode: String,
    freq: Option<f64>,
    sent: String,
    rcvd: String,
    qso_id: Option<i64>,
    created_main: i64,
}

fn row(cx: &Cx, s: &Session, qid: i64) -> R<Row> {
    let r = cx
        .c()
        .query_row(
            "SELECT * FROM contest_qsos WHERE id = ? AND session = ?",
            [qid, s.id],
            |r| {
                Ok(Row {
                    id: r.get("id")?,
                    ts: r.get("ts")?,
                    call: r.get("call")?,
                    band: r.get("band")?,
                    mode: r.get("mode")?,
                    freq: r.get("freq")?,
                    sent: r.get("sent")?,
                    rcvd: r.get("rcvd")?,
                    qso_id: r.get("qso_id")?,
                    created_main: r.get("created_main")?,
                })
            },
        )
        .optional()?;
    match r {
        Some(r) => Ok(r),
        None => bad("no such QSO in this session"),
    }
}

impl Row {
    fn main_id(&self) -> Option<i64> {
        self.qso_id.filter(|i| *i != 0)
    }
}

fn unsent(cx: &Cx, id: Option<i64>) -> R<bool> {
    let Some(id) = id.filter(|i| *i != 0) else {
        return Ok(false);
    };
    Ok(cx.log.qso(id)?.is_some_and(|r| !r.is_sent()))
}

/// Does anything besides this contest row hold the main-log row?
fn shared(cx: &Cx, row: &Row) -> R<bool> {
    let Some(id) = row.main_id() else {
        return Ok(false);
    };
    let other = cx
        .c()
        .query_row(
            "SELECT 1 FROM contest_qsos WHERE qso_id = ? AND id != ?",
            [id, row.id],
            |_| Ok(()),
        )
        .optional()?;
    let main = cx.log.qso(id)?;
    Ok(other.is_some() || main.is_some_and(|m| sources_of(&m).iter().any(|x| x != "contest")))
}

/// Let go of the main-log row: another contest row that references it takes over as its maker.
fn detach(cx: &Cx, row: &Row) -> R<()> {
    let Some(id) = row.main_id().filter(|_| row.created_main != 0) else {
        return Ok(());
    };
    cx.c().execute(
        "UPDATE contest_qsos SET created_main = 1 WHERE id = (SELECT id FROM contest_qsos WHERE qso_id = ? AND id != ? ORDER BY id LIMIT 1)",
        [id, row.id],
    )?;
    Ok(())
}

/// Remove the main-log copy if this log made it and nothing else holds it; true when it was deleted.
fn drop_main(cx: &Cx, row: &Row) -> R<bool> {
    let Some(id) = row.main_id().filter(|_| row.created_main != 0) else {
        return Ok(false);
    };
    if shared(cx, row)? {
        detach(cx, row)?;
        return Ok(false);
    }
    if !unsent(cx, Some(id))? || cx.log.qso(id)?.is_none_or(|r| r.source != "contest") {
        return Ok(false);
    }
    cx.log.drop_qso(id)?; // its paper card with it
    Ok(true)
}

fn delete_qso(cx: &Cx, id: i64, qid: i64) -> R<Reply> {
    let s = id_session(cx, id)?;
    let row = row(cx, &s, qid)?;
    use_serials(cx, &s, &[&fields(&row.sent)?])?;
    let gone = drop_main(cx, &row)?;
    cx.c()
        .execute("DELETE FROM contest_qsos WHERE id = ?", [qid])?;
    let main_log = if row.main_id().is_none() {
        "none"
    } else if gone {
        "deleted"
    } else if unsent(cx, row.qso_id)? {
        "kept: another log holds this QSO"
    } else {
        "kept: already uploaded to LoTW"
    };
    Ok(ok(json!({ "deleted": qid, "mainLog": main_log })))
}

const MY_KEYS: [&str; 3] = ["MY_GRIDSQUARE", "MY_STATE", "MY_CNTY"];

fn edit_qso(cx: &Cx, id: i64, qid: i64, ct: Option<&str>, body: &[u8]) -> R<Reply> {
    let s = id_session(cx, id)?;
    let b = body_object(ct, body)?;
    let d = def_of(&s)?;
    let row = row(cx, &s, qid)?;
    let old = fields(&row.sent)?;
    let mut merged = Map::new();
    merged.insert("call".into(), json!(row.call));
    merged.insert("band".into(), json!(row.band));
    merged.insert("mode".into(), json!(row.mode));
    merged.insert("freq".into(), value(&row.freq)?);
    merged.insert("ts".into(), json!(row.ts));
    merged.insert("rcvd".into(), value(&fields(&row.rcvd)?)?);
    for (k, v) in &b {
        merged.insert(k.clone(), v.clone());
    }
    let mut sent = value(&old)?;
    if let (Value::Object(into), Some(Value::Object(from))) = (&mut sent, b.get("sent")) {
        for (k, v) in from {
            into.insert(k.clone(), v.clone());
        }
    }
    merged.insert("sent".into(), sent);
    merged.insert("force".into(), json!(true));
    let q = input(cx, d, &s, &merged, 0.0, Some(&row.mode))?;
    if b.get("ts").is_some_and(w1giv_core::log::js_truthy)
        && b.get("force") != Some(&Value::Bool(true))
        && q.ts != row.ts
        && let Some(far) = far_from(cx, &s, &q.ts, qid, Some(&row.ts))
    {
        return Err(Stop::Ask(format!("{far}: check the date")));
    }
    let station = station_of(cx, &s)?;
    let main: Option<QsoRow> = match row.main_id() {
        Some(i) => cx.log.qso(i)?,
        None => None,
    };
    let (here, _) = here_at(cx, station, &q.ts)?;
    let mut rec = record(d, &s, station, &here, &q)?;
    if let Some(m) = &main {
        // where the QSO was made from stays as first logged
        let mf: Fields = stored(&m.fields)?;
        for k in MY_KEYS {
            match mf.get(k).filter(|v| !v.is_empty()) {
                Some(v) => {
                    rec.insert(k.into(), v.clone());
                }
                None => {
                    rec.shift_remove(k);
                }
            }
        }
    }
    let core_changed = main.is_none()
        || q.call != row.call
        || q.band != row.band
        || q.mode != row.mode
        || q.ts != row.ts;
    let mut qso_id = row.qso_id;
    let mut created = row.created_main;
    let main_log = match &main {
        None => {
            let a = add(cx, &rec)?;
            qso_id = a.as_ref().map(|a| a.id);
            created = i64::from(a.is_some_and(|a| a.created));
            "added"
        }
        Some(main) if row.created_main != 0 && !shared(cx, &row)? && unsent(cx, Some(main.id))? => {
            let links = cx.log.links(main.id)?; // a paper card stays with the contact
            // what the contest did not write (a comment, a name, the power, what a lookup filled in) stays with it
            let old_q = Input {
                call: row.call.clone(),
                band: row.band.clone(),
                mode: row.mode.clone(),
                freq: row.freq,
                ts: row.ts.clone(),
                sent: old.clone(),
                rcvd: fields(&row.rcvd)?,
            };
            let (old_here, _) = here_at(cx, station, &row.ts)?;
            let wrote = record(d, &s, station, &old_here, &old_q)?;
            let was: Fields = stored(&main.fields)?;
            let kept = kept_fields(&was, &wrote, &rec, q.call != row.call);
            let mut full = kept.clone();
            full.extend(rec.clone());
            full.extend(fixed_since(&was, &wrote, &rec, q.call != row.call));
            let before = query_maps(
                cx.c(),
                "SELECT * FROM qsos WHERE id = ?",
                &[rusqlite::types::Value::Integer(main.id)],
            )?
            .into_iter()
            .next();
            drop_main(cx, &row)?;
            let cards = |l: &Value| l["cards"].as_array().is_some_and(|c| !c.is_empty());
            if let Some(c) = qso_core(&full) {
                let at = w1giv_core::stations::assign_station(&full, cx.stations, cx.log.tz);
                if let Some(into) = cx.log.find_match(&c, &at, false)?
                    && cards(&links)
                    && cards(&cx.log.links(into.id)?)
                {
                    return bad(format!(
                        "not changed: both this QSO and the one it would join ({}, QSO {} in the logbook) have a paper QSL card. Delete one of the two cards first",
                        into.call, into.id
                    ));
                }
            }
            let a = add(cx, &full)?;
            qso_id = a.as_ref().map(|a| a.id);
            created = i64::from(a.as_ref().is_some_and(|a| a.created));
            if let Some(a) = &a {
                let mut moved = links.clone();
                for k in ["contest", "lotw", "imports"] {
                    moved[k] = json!([]);
                }
                cx.log.relink(a.id, &moved)?;
                if !a.created {
                    cx.log.keep_text(a.id, &kept)?;
                }
            }
            let new_call = if q.call != row.call {
                format!(" to {}", q.call)
            } else {
                String::new()
            };
            let written = a.map_or_else(|| "undefined".to_string(), |a| a.id.to_string());
            cx.log.event(
                "contest",
                true,
                &format!(
                    "contest QSO {} corrected{new_call}: main-log QSO {} written again as {written}",
                    row.call, main.id
                ),
                Some(&json!({ "id": main.id, "row": before, "links": links })),
            )?;
            "rewritten"
        }
        Some(main) if !core_changed => {
            if unsent(cx, Some(main.id))? {
                "unchanged: another log holds this QSO"
            } else {
                "unchanged: already uploaded (LoTW does not carry the exchange)"
            }
        }
        Some(main) => {
            let ours = row.created_main != 0 && !shared(cx, &row)?;
            let sent_already = !unsent(cx, Some(main.id))?;
            match add(cx, &rec)?.filter(|a| a.id != main.id) {
                Some(a) => {
                    detach(cx, &row)?;
                    qso_id = Some(a.id);
                    created = i64::from(a.created);
                    if sent_already && ours {
                        cx.log.mark_busted(main.id, Some(a.id))?;
                        "corrected: added as a new QSO for LoTW; the uploaded one is marked APP_W1GIV_BUSTED"
                    } else {
                        cx.log.event(
                            "contest",
                            true,
                            &format!(
                                "contest QSO {} corrected to {}; the main-log QSO {} is kept because another log has it",
                                row.call, q.call, main.id
                            ),
                            None,
                        )?;
                        "corrected: added as a new QSO; the old main-log row is kept because another log has it"
                    }
                }
                None => "unchanged: the corrected QSO is the same main-log contact",
            }
        }
    };
    cx.c().execute(
        "UPDATE contest_qsos SET ts = ?, call = ?, band = ?, mode = ?, freq = ?, sent = ?, rcvd = ?, qso_id = ?, created_main = ? WHERE id = ?",
        params![q.ts, q.call, q.band, q.mode, q.freq, to_text(&q.sent)?, to_text(&q.rcvd)?, qso_id, created, qid],
    )?;
    use_serials(cx, &s, &[&old, &q.sent])?;
    let qso = scored_one(cx, &s, qid)?;
    Ok(ok(json!({ "qso": qso, "mainLog": main_log })))
}

/// Fields of a main-log record that describe the other station: they do not move to a corrected call.
const THEIRS: [&str; 65] = [
    "ADDRESS",
    "ADDRESS_INTL",
    "AGE",
    "ARRL_SECT",
    "CHECK",
    "CLASS",
    "CNTY",
    "CONT",
    "CONTACTED_OP",
    "COUNTRY",
    "COUNTRY_INTL",
    "CQZ",
    "DARC_DOK",
    "DISTANCE",
    "DXCC",
    "EMAIL",
    "EQ_CALL",
    "FISTS",
    "GRIDSQUARE",
    "IOTA",
    "IOTA_ISLAND_ID",
    "ITUZ",
    "LAT",
    "LON",
    "NAME",
    "NAME_INTL",
    "PFX",
    "POTA_REF",
    "PRECEDENCE",
    "QSL_VIA",
    "QTH",
    "QTH_INTL",
    "RIG",
    "RIG_INTL",
    "RX_PWR",
    "SIG",
    "SIG_INFO",
    "SKCC",
    "SOTA_REF",
    "SRX",
    "SRX_STRING",
    "STATE",
    "TEN_TEN",
    "USACA_COUNTIES",
    "VUCC_GRIDS",
    "WEB",
    "WWFF_REF",
    "QSL_SENT",
    "QSLSDATE",
    "QSL_SENT_VIA",
    "QSL_RCVD",
    "QSLRDATE",
    "QSL_RCVD_VIA",
    "EQSL_QSL_SENT",
    "EQSL_QSLSDATE",
    "EQSL_QSL_RCVD",
    "EQSL_QSLRDATE",
    "LOTW_QSL_SENT",
    "LOTW_QSLSDATE",
    "LOTW_QSL_RCVD",
    "LOTW_QSLRDATE",
    "CREDIT_GRANTED",
    "CREDIT_SUBMITTED",
    "AWARD_GRANTED",
    "AWARD_SUBMITTED",
];

/// What the contest itself decides: a correction on the QSO page does not hold against a fix in the contest log.
const CONTEST_OWN: [&str; 13] = [
    "CALL",
    "QSO_DATE",
    "TIME_ON",
    "BAND",
    "FREQ",
    "MODE",
    "SUBMODE",
    "CONTEST_ID",
    "STATION_CALLSIGN",
    "STX",
    "STX_STRING",
    "SRX",
    "SRX_STRING",
];

/// `fixedSince`: what the contest wrote, was corrected on the QSO page since, and this contest fix does not touch.
fn fixed_since(was: &Fields, wrote: &Record, now: &Record, new_call: bool) -> Record {
    was.iter()
        .filter(|(k, v)| {
            let k = k.as_str();
            wrote
                .get(k)
                .is_some_and(|w| w != *v && now.get(k) == Some(w))
                && !CONTEST_OWN.contains(&k)
                && !k.starts_with("MY_")
                && !(new_call && THEIRS.contains(&k))
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `keptFields`: what a rewritten main-log record keeps of the old one.
fn kept_fields(was: &Fields, wrote: &Record, now: &Record, new_call: bool) -> Record {
    // what only fitted the old mode, band or time goes with it
    let at = |r: &dyn Fn(&str) -> Option<String>| {
        let part = |k: &str| r(k).unwrap_or_else(|| "undefined".into());
        format!("{} {}", part("QSO_DATE"), part("TIME_ON"))
    };
    let new_at = at(&|k| now.get(k).cloned()) != at(&|k| was.get(k).cloned());
    let new_band = now.get("BAND").cloned().unwrap_or_default()
        != core::up_line(was.get("BAND").map_or("", String::as_str));
    let new_mode = now.get("MODE") != was.get("MODE");
    let stale = |k: &str| {
        (k == "SUBMODE" && new_mode)
            || (["FREQ", "FREQ_RX", "BAND_RX"].contains(&k) && new_band)
            || (["QSO_DATE_OFF", "TIME_OFF"].contains(&k) && new_at)
    };
    was.iter()
        .filter(|(k, v)| {
            let k = k.as_str();
            !now.contains_key(k)
                && wrote.get(k) != Some(*v)
                && !(new_call && THEIRS.contains(&k))
                && !stale(k)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// A change, answered here or handed back.
pub async fn route_write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: Vec<u8>) -> Out {
    let post = req.method == Method::POST;
    let delete = req.method == Method::DELETE;
    if req.path == "/api/contest/sessions" {
        let made: Arc<OnceLock<Session>> = Arc::new(OnceLock::new());
        let slot = made.clone();
        let out = write(app, move |cx| {
            let s = create(cx, &body_object(ct.as_deref(), &body)?)?;
            let v = value(&s)?;
            let _ = slot.set(s);
            Ok(ok(v))
        })
        .await;
        return match (out, made.get()) {
            (Out::Reply(r, kick), Some(s)) if r.status == 200 => {
                let s = windowed(app, s.clone()).await;
                match serde_json::to_value(&s) {
                    Ok(v) => Out::Reply(ok(v), kick),
                    Err(_) => Out::Reply(r, kick),
                }
            }
            (out, _) => out,
        };
    }
    let Some((id, rest)) = session_path(&req.path) else {
        return Out::Forward;
    };
    match qso_path(rest) {
        Some(qid) if delete => write(app, move |cx| delete_qso(cx, id, qid)).await,
        Some(qid) => write(app, move |cx| edit_qso(cx, id, qid, ct.as_deref(), &body)).await,
        None if post => write(app, move |cx| log_qso(cx, id, ct.as_deref(), &body)).await,
        None if delete => {
            let out = write(app, move |cx| delete_session(cx, id)).await;
            // only once it is gone for good
            if matches!(&out, Out::Reply(r, _) if r.status == 200) {
                let path = &app.db.path;
                ASKED
                    .lock()
                    .unwrap()
                    .retain(|k, _| !(k.0 == *path && k.1 == id));
            }
            out
        }
        None => write(app, move |cx| update(cx, id, ct.as_deref(), &body)).await,
    }
}
