//! Station profiles from the page, for the server that runs alone: `src/features/profiles.ts`. The same checks and
//! words, `stations.yaml` changed with its comments kept, the file before it kept as `stations.yaml.prev`, the log
//! re-sorted onto the new profiles and TQSL's station locations written.

use super::yaml_edit::{self, Edit, Field, Scalar};
use crate::log::{Log, qrz_from_of};
use crate::lotw::now_ms;
use crate::respond::Reply;
use crate::routes::write::Out;
use crate::state::AppState;
use axum::http::Method;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::LazyLock;
use w1giv_core::StationKind;
use w1giv_core::config::{Station, parse_stations, real_day};
use w1giv_core::jsutil;

static ONE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/api/stations/([a-z0-9-]+)$").unwrap());
static GRID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?i-u:[A-R]{2}[0-9]{2}([A-X]{2})?)$").unwrap());

pub fn is_write(method: &Method, p: &str) -> bool {
    method == Method::POST && p == "/api/stations"
        || (method == Method::PUT || method == Method::DELETE) && ONE.is_match(p)
}

/// Why a request ends: the page's mistake (422), or this server's trouble.
enum No {
    Bad(String),
    Failed(u16, String),
}

fn bad<T>(e: impl Into<String>) -> Result<T, No> {
    Err(No::Bad(e.into()))
}

fn failed(what: &str) -> impl Fn(std::io::Error) -> No + '_ {
    move |e| No::Failed(500, format!("{what}: {e}"))
}

pub async fn write(
    app: std::sync::Arc<AppState>,
    method: Method,
    path: String,
    ct: Option<String>,
    body: Vec<u8>,
) -> Out {
    let _held = crate::routes::write::WRITE_LOCK.lock().await;
    let done = tokio::task::spawn_blocking(move || {
        let id = ONE.captures(&path).map(|m| m[1].to_string());
        let body = if method == Method::DELETE {
            Map::new()
        } else {
            object(ct.as_deref(), &body)?
        };
        match id {
            None => create(&app, &body),
            Some(id) if method == Method::PUT => update(&app, &id, &body),
            Some(id) => delete(&app, &id),
        }
    })
    .await
    .unwrap_or_else(|_| Err(No::Failed(500, "the write stopped".into())));
    let (status, v) = match done {
        Ok(v) => (200, v),
        Err(No::Bad(e)) => (422, json!({ "error": e })),
        Err(No::Failed(status, e)) => (status, json!({ "error": e })),
    };
    Out::Reply(Reply::json(status, &v), false)
}

fn object(ct: Option<&str>, body: &[u8]) -> Result<Map<String, Value>, No> {
    let json_type = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    if !json_type || body.is_empty() {
        return Ok(Map::new());
    }
    match jsutil::from_js::<Value>(&String::from_utf8_lossy(body)) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Ok(Map::new()),
        Err(_) => Err(No::Failed(400, "send JSON".into())),
    }
}

/// `String(v).trim().slice(0, max)` of a key that is there.
fn str_of(b: &Map<String, Value>, k: &str, max: usize) -> Result<Option<String>, No> {
    let Some(v) = b.get(k) else { return Ok(None) };
    let s = match v {
        Value::Null => String::new(),
        v => w1giv_core::log::js_string(v),
    };
    let units: Vec<u16> = jsutil::trim(&s).encode_utf16().collect();
    String::from_utf16(&units[..units.len().min(max)])
        .map(Some)
        .or_else(|_| bad(format!("{k} is too long")))
}

fn number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        v => jsutil::number(&w1giv_core::log::js_string(v)),
    }
}

fn fmt_grid(g: &str) -> String {
    let head: String = g.chars().take(4).collect();
    let tail: String = g.chars().skip(4).collect();
    format!("{}{}", head.to_uppercase(), tail.to_lowercase())
}

fn text(v: Option<String>) -> Option<Scalar> {
    v.filter(|v| !v.is_empty()).map(Scalar::Text)
}

/// `fieldsFrom`: the keys of a profile from a request, checked; `old` fills what the request leaves out.
fn fields_from(
    b: &Map<String, Value>,
    old: Option<&Station>,
    default_call: &str,
) -> Result<Vec<Field>, No> {
    let old_kind = old.map(|o| match o.kind {
        StationKind::Fixed => "fixed",
        StationKind::Portable => "portable",
        StationKind::Mobile => "mobile",
    });
    let kind = str_of(b, "kind", 60)?
        .or(old_kind.map(String::from))
        .unwrap_or_else(|| "fixed".into())
        .to_lowercase();
    if !["fixed", "portable", "mobile"].contains(&kind.as_str()) {
        return bad("kind is fixed, portable or mobile");
    }
    let grid = str_of(b, "grid", 6)?
        .or_else(|| old.map(|o| o.grid.clone()))
        .unwrap_or_default();
    if !GRID.is_match(&grid) {
        return bad(if kind == "mobile" {
            "give a starting grid (it changes as you move)"
        } else {
            "grid must be a 4 or 6 character locator"
        });
    }
    let callsign = str_of(b, "callsign", 20)?
        .or_else(|| old.map(|o| o.callsign.clone()))
        .unwrap_or_else(|| default_call.to_string())
        .to_uppercase();
    static CALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Z0-9]{3,}(/[A-Z0-9]{1,4})?$").unwrap());
    if !CALL.is_match(&callsign) || !callsign.bytes().any(|c| c.is_ascii_digit()) {
        return bad("callsign looks wrong");
    }
    let day = |k: &str, was: Option<&Option<String>>| -> Result<String, No> {
        Ok(str_of(b, k, 60)?
            .or_else(|| was.cloned().flatten())
            .unwrap_or_default())
    };
    let from = day("from", old.map(|o| &o.from))?;
    let to = day("to", old.map(|o| &o.to))?;
    for d in [&from, &to] {
        if !d.is_empty() && !real_day(d) {
            return bad(format!("{d} is not a real day; dates are YYYY-MM-DD"));
        }
    }
    if !from.is_empty() && !to.is_empty() && to < from {
        return bad("the last day is before the first");
    }
    if kind == "portable" && from.is_empty() {
        return bad("a portable outing needs its first day (from)");
    }
    let dxcc = match b.get("dxcc") {
        None | Some(Value::Null) => old.map_or(291.0, |o| o.dxcc.0),
        Some(v) => number(v),
    };
    if !(dxcc.fract() == 0.0 && (1.0..=600.0).contains(&dxcc)) {
        return bad("dxcc is an entity number (291 is the USA)");
    }
    let state = str_of(b, "state", 2)?
        .or_else(|| old.and_then(|o| o.state.clone()))
        .unwrap_or_default()
        .to_uppercase();
    let us = dxcc == 291.0;
    let cq = |s: &str| w1giv_core::dxcc::us_cq_zone(s).map(f64::from);
    // A zone follows the state and grid unless it was typed.
    let zone = |k: &str, old_v: Option<f64>, old_derived: Option<f64>, derived: Option<f64>| {
        if b.get(k).and_then(Value::as_str) == Some("") {
            return derived;
        }
        let v = b.get(k).map_or(old_v, |v| Some(number(v)));
        match v {
            Some(v) if v != 0.0 && v.fract() == 0.0 => {
                if Some(v) == old_v && old_v == old_derived {
                    derived
                } else {
                    Some(v)
                }
            }
            _ => derived,
        }
    };
    let cq_zone = zone(
        "cqZone",
        old.and_then(|o| o.cq_zone.map(|n| n.0)),
        old.filter(|_| us)
            .and_then(|o| o.state.as_deref())
            .filter(|s| !s.is_empty())
            .and_then(cq),
        (us && !state.is_empty() && kind != "mobile")
            .then_some(state.as_str())
            .and_then(cq),
    );
    let itu_zone = zone(
        "ituZone",
        old.and_then(|o| o.itu_zone.map(|n| n.0)),
        old.filter(|_| us)
            .and_then(|o| crate::lotw::upload::us_itu_zone(&o.grid)),
        (us && kind != "mobile")
            .then_some(grid.as_str())
            .and_then(crate::lotw::upload::us_itu_zone),
    );
    let archive = match b.get("archive") {
        Some(v) => v == &Value::Bool(true),
        None => old.is_some_and(|o| o.archive),
    };
    let name = str_of(b, "name", 60)?
        .or_else(|| old.map(|o| o.name.clone()))
        .unwrap_or_default();
    let kept = |k: &str, was: Option<&Option<String>>, max| -> Result<Option<String>, No> {
        Ok(str_of(b, k, max)?.or_else(|| was.cloned().flatten()))
    };
    let county = kept("county", old.map(|o| &o.county), 40)?;
    let rig = kept("rig", old.map(|o| &o.rig), 60)?;
    let antenna = kept("antenna", old.map(|o| &o.antenna), 60)?;
    let upload = (!archive).then(|| match b.get("upload") {
        Some(v) => v == &Value::Bool(true),
        None => old.is_none_or(|o| o.upload),
    });
    let mut location =
        kept("tqslLocation", old.map(|o| &o.tqsl_location), 60)?.filter(|l| !l.is_empty());
    let grid = fmt_grid(&grid);
    if upload == Some(true) && location.is_none() {
        let place = if kind == "mobile" { "mobile" } else { &grid };
        let day = if kind == "portable" && !from.is_empty() {
            format!(" {from}")
        } else {
            String::new()
        };
        location = Some(format!("{callsign} {place}{day}"));
    }
    let n = |v: Option<f64>| v.map(|v| Scalar::Number(v as i64));
    Ok(vec![
        ("kind", text(Some(kind).filter(|k| k != "fixed"))),
        ("name", text(Some(name))),
        ("callsign", Some(Scalar::Text(callsign))),
        ("grid", Some(Scalar::Text(grid))),
        ("from", text(Some(from))),
        ("to", text(Some(to))),
        ("dxcc", n(Some(dxcc))),
        ("state", text(Some(state))),
        ("county", text(county)),
        ("cq_zone", n(cq_zone)),
        ("itu_zone", n(itu_zone)),
        ("rig", text(rig)),
        ("antenna", text(antenna)),
        ("upload", upload.map(Scalar::Bool)),
        ("archive", Some(archive).filter(|a| *a).map(Scalar::Bool)),
        ("tqsl_location", text(location)),
    ])
}

/// The file as it is, and `callsign:` of it.
fn read(app: &AppState) -> Result<(Option<String>, String, Option<String>), No> {
    let had = match std::fs::read_to_string(&app.stations_path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(failed("stations.yaml cannot be read")(e)),
    };
    // without the byte order mark: the lines are edited by their columns
    let source = had
        .as_deref()
        .map_or("stations: []\n", |t| t.trim_start_matches('\u{feff}'))
        .to_string();
    let doc: yaml_serde::Value = yaml_serde::from_str(&source)
        .or_else(|e| bad(format!("stations.yaml does not parse: {e}")))?;
    let call = match doc.get("callsign") {
        Some(yaml_serde::Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    Ok((had, source, call))
}

fn profiles(source: &str) -> Result<Vec<Station>, No> {
    parse_stations(source).map_err(|e| {
        let e = e.0;
        if e.starts_with("stations[") || e.contains("duplicate station") {
            No::Bad(e)
        } else {
            No::Failed(500, e)
        }
    })
}

fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_file_name(format!(
        "{}.{}.{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        now_ms()
    ));
    let done = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

fn sidecar(path: &Path, more: &str) -> std::path::PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(more);
    s.into()
}

fn connection(app: &AppState) -> Result<rusqlite::Connection, No> {
    app.db.open_write().ok_or_else(|| {
        No::Failed(
            503,
            "the log is in use by another program; try again in a moment".into(),
        )
    })
}

/// `save`: the edit made and checked, the file replaced, the log re-sorted; on failure the previous file is back.
fn save(
    app: &AppState,
    c: &rusqlite::Connection,
    had: Option<&str>,
    source: &str,
    edit: &Edit,
) -> Result<Vec<Station>, No> {
    let next_text = yaml_edit::apply(source, edit).or_else(bad)?;
    let next = profiles(&next_text)?;
    let path = &app.stations_path;
    if had.is_some() {
        std::fs::copy(path, sidecar(path, ".prev"))
            .map_err(failed("stations.yaml.prev cannot be written"))?;
    }
    replace(path, &next_text).map_err(failed("stations.yaml cannot be written"))?;
    let tz = app.tz();
    let log = Log::new(
        c,
        &next,
        tz.as_deref(),
        now_ms(),
        qrz_from_of(app.settings.var("QRZ_FROM")),
    );
    if let Err(e) = log.reassign() {
        let back = match had {
            Some(t) => replace(path, t),
            None => std::fs::remove_file(path),
        };
        back.map_err(failed("the previous stations.yaml could not be put back"))?;
        return bad(format!(
            "profiles not saved: re-sorting the log failed ({}); the previous stations.yaml is back",
            e.message()
        ));
    }
    let cfg = crate::lotw::Cfg::load(app);
    if let Err(e) = crate::lotw::tqsl::write_station_data(&cfg, &next, &[]) {
        // uploads write it again first
        tracing::warn!("station_data: {}", e.0);
    }
    Ok(next)
}

fn current(source: &str, had: &Option<String>) -> Result<Vec<Station>, No> {
    if had.is_none() {
        return Ok(vec![]);
    }
    profiles(source)
}

/// With contacts in the log and no profile in the file (gone, empty, or an empty list) nothing is saved: the file
/// written would hold the new profile alone and every contact would lose its station. The TypeScript server writes it.
fn refuse_lost(app: &AppState, c: &rusqlite::Connection, stations: &[Station]) -> Result<(), No> {
    if !stations.is_empty() {
        return Ok(());
    }
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
        .map_err(|e| No::Failed(500, e.to_string()))?;
    if n == 0 {
        return Ok(());
    }
    bad(format!(
        "{} Put the file back and save again.",
        super::profiles_lost(&app.stations_path, n)
    ))
}

fn one(next: Vec<Station>, id: &str) -> Result<Value, No> {
    let s = next
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| No::Failed(500, "the profile was not saved".into()))?;
    serde_json::to_value(s).map_err(|e| No::Failed(500, e.to_string()))
}

fn create(app: &AppState, b: &Map<String, Value>) -> Result<Value, No> {
    let (had, source, call) = read(app)?;
    let stations = current(&source, &had)?;
    let c = connection(app)?;
    refuse_lost(app, &c, &stations)?;
    let default_call = call
        .or_else(|| stations.first().map(|s| s.callsign.clone()))
        .unwrap_or_default();
    let mut fields = fields_from(b, None, &default_call)?;
    let get = |k: &str| {
        fields
            .iter()
            .find(|(key, _)| *key == k)
            .and_then(|(_, v)| match v {
                Some(Scalar::Text(s)) => Some(s.clone()),
                _ => None,
            })
    };
    let given = match b.get("id") {
        None | Some(Value::Null) => String::new(),
        Some(v) => w1giv_core::log::js_string(v),
    };
    let base = [given, get("name").unwrap_or_default()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| {
            format!(
                "{}-{}",
                get("kind").unwrap_or_else(|| "home".into()),
                get("grid").unwrap_or_default()
            )
        });
    let mut id = slug(&base);
    if id.is_empty() {
        return bad("give the profile a name");
    }
    static TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-[0-9]+$").unwrap());
    let mut n = 2;
    while stations.iter().any(|s| s.id == id) {
        id = format!("{}-{n}", TAIL.replace(&id, ""));
        n += 1;
    }
    for (k, v) in &mut fields {
        if *k == "callsign" && matches!(v, Some(Scalar::Text(c)) if *c == default_call) {
            *v = None;
        }
    }
    fields.insert(0, ("id", Some(Scalar::Text(id.clone()))));
    one(
        save(app, &c, had.as_deref(), &source, &Edit::Add(fields))?,
        &id,
    )
}

fn slug(s: &str) -> String {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
    let s = OTHER.replace_all(&s.to_lowercase(), "-").into_owned();
    let s = s.strip_prefix('-').unwrap_or(&s);
    let s = s.strip_suffix('-').unwrap_or(s);
    s.chars().take(30).collect()
}

fn update(app: &AppState, id: &str, b: &Map<String, Value>) -> Result<Value, No> {
    let (had, source, call) = read(app)?;
    let stations = current(&source, &had)?;
    let c = connection(app)?;
    refuse_lost(app, &c, &stations)?;
    let Some(n) = stations.iter().position(|s| s.id == id) else {
        return bad(format!("no profile {id}"));
    };
    let default_call = call.unwrap_or_default();
    let mut fields = fields_from(b, Some(&stations[n]), &default_call)?;
    for (k, v) in &mut fields {
        if *k == "callsign"
            && !default_call.is_empty()
            && matches!(v, Some(Scalar::Text(c)) if *c == default_call)
        {
            *v = None;
        }
    }
    one(
        save(app, &c, had.as_deref(), &source, &Edit::Change(n, fields))?,
        id,
    )
}

fn delete(app: &AppState, id: &str) -> Result<Value, No> {
    let (had, source, _) = read(app)?;
    let stations = current(&source, &had)?;
    let c = connection(app)?;
    refuse_lost(app, &c, &stations)?;
    let Some(n) = stations.iter().position(|s| s.id == id) else {
        return bad(format!("no profile {id}"));
    };
    let count: i64 = c
        .query_row("SELECT COUNT(*) FROM qsos WHERE station = ?", [id], |r| {
            r.get(0)
        })
        .map_err(|e| No::Failed(500, e.to_string()))?;
    if count > 0 {
        return bad(format!("{count} QSOs belong to {id}; archive it instead"));
    }
    save(app, &c, had.as_deref(), &source, &Edit::Remove(n))?;
    Ok(json!({ "deleted": id }))
}
