//! The database-only routes of the radio pages (`src/features/rigs/index.ts`): the inventory's reads, antennas, sweeps,
//! the memory library, CHIRP, and virtual banks (`rigs/vbanks.rs`).
//!
//! Stays with the TypeScript server: everything that talks to a radio, touches its rig watchers or the lease (state,
//! stream, set, memory, morse), and adding, changing, deleting, activating or importing rigs (a watcher or an address
//! check goes with those).
//!
//! A write runs alone and inside one `BEGIN IMMEDIATE`. The TypeScript routes that have no transaction keep what they
//! wrote before an error, so here an error commits too; what the TypeScript does in a transaction is a savepoint.

mod vbanks;

use super::Req;
use crate::db::{has_table, query_get};
use crate::respond::{Asked, Reply, finish};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{Method, Request};
use axum::response::Response;
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use w1giv_core::config::Station;
use w1giv_core::jsutil::{self, len16};
use w1giv_core::log::{iso_from_ms, js_string};
use w1giv_core::rigs::chirp;
use w1giv_core::rigs::fit::{self, Fit, FitRig, Profile};
use w1giv_core::rigs::lab;
use w1giv_core::rigs::memory::{self, Entry};
use w1giv_core::rigs::{
    MAX_SAFE, Refusal, cut, js_number, name_text, ns, num, stringify, text, truthy_f, unusual,
};

/// Why a request is not answered 200.
#[derive(Debug)]
enum E {
    Bad(String),
    Missing,
    /// Not answered here: nothing is kept and the TypeScript server gets the request.
    Forward,
    Sql(rusqlite::Error),
}

impl From<rusqlite::Error> for E {
    fn from(e: rusqlite::Error) -> E {
        E::Sql(e)
    }
}

impl From<Refusal> for E {
    fn from(r: Refusal) -> E {
        match r {
            Refusal::Bad(m) => E::Bad(m),
            Refusal::Forward => E::Forward,
        }
    }
}

type R<T> = Result<T, E>;

fn bad<T>(m: impl Into<String>) -> R<T> {
    Err(E::Bad(m.into()))
}

const BUSY: &str = "the log is in use by another program; try again in a moment";
const FAILED: &str = "the request failed inside the server; see its log";

fn error(status: u16, m: &str) -> Reply {
    reply(status, &json!({ "error": m }))
}

fn reply(status: u16, v: &Value) -> Reply {
    Reply {
        status,
        headers: vec![],
        content_type: "application/json; charset=utf-8".into(),
        body: stringify(v).into_bytes(),
    }
}

fn failure(e: &E) -> Reply {
    match e {
        E::Bad(m) => error(400, m),
        E::Missing => error(404, "not found"),
        E::Forward => error(500, FAILED),
        E::Sql(e) => {
            let m = match e {
                rusqlite::Error::SqliteFailure(_, Some(m)) => m.clone(),
                e => e.to_string(),
            };
            if ["CHECK constraint", "FOREIGN KEY", "UNIQUE constraint"]
                .iter()
                .any(|k| m.contains(k))
            {
                error(400, &m)
            } else if m.contains("database is locked") || m.contains("database table is locked") {
                error(503, BUSY)
            } else {
                error(500, &m)
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now() -> String {
    iso_from_ms(now_ms())
}

fn savepoint<T>(c: &Connection, f: impl FnOnce() -> R<T>) -> R<T> {
    c.execute_batch("SAVEPOINT rigs")?;
    match f() {
        Ok(v) => {
            c.execute_batch("RELEASE rigs")?;
            Ok(v)
        }
        Err(e) => {
            c.execute_batch("ROLLBACK TO rigs; RELEASE rigs")?;
            Err(e)
        }
    }
}

// ── for the radio unit (`radio/`) ───────────────────────────────────────────────────────────────────────────────

/// One channel of a radio's plan, as a memory write takes it (`planFor` of radio-memories.ts).
pub(crate) struct PlanEntry {
    pub channel: f64,
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub offset: f64,
    pub tone_mode: String,
    pub tone: Option<f64>,
    pub notes: String,
    pub duplex: String,
    pub dtcs: Option<f64>,
    pub dtcs_polarity: String,
    pub cross_mode: String,
    pub rx_only: bool,
}

fn say(e: E) -> String {
    match e {
        E::Bad(m) => m,
        E::Missing => "not found".into(),
        E::Forward => FAILED.into(),
        E::Sql(e) => e.to_string(),
    }
}

pub(crate) fn channel_plan(
    app: &AppState,
    c: &Connection,
    rig: f64,
) -> Result<Vec<PlanEntry>, String> {
    let stations = app.stations().unwrap_or_default();
    let mut out: Vec<PlanEntry> = list_memories(app, c, &stations)
        .map_err(say)?
        .iter()
        .flat_map(|l| {
            l.radios.iter().filter(|r| r.rig == rig).map(|r| {
                let e = &l.m.e;
                // a radio whose memories hold no tone (or not this one) gets the channel without it
                let none = r.fit.no_tone;
                PlanEntry {
                    channel: r.channel,
                    name: r.shown.clone(),
                    freq: e.freq,
                    mode: e.mode.clone(),
                    offset: e.offset,
                    tone_mode: if none {
                        String::new()
                    } else {
                        e.tone_mode.clone()
                    },
                    tone: if none { None } else { e.tone },
                    notes: e.notes.clone(),
                    duplex: e.duplex.clone(),
                    dtcs: if none { None } else { e.dtcs },
                    dtcs_polarity: e.dtcs_polarity.clone(),
                    cross_mode: if none {
                        String::new()
                    } else {
                        e.cross_mode.clone()
                    },
                    rx_only: r.fit.rx_only,
                }
            })
        })
        .collect();
    out.sort_by(|a, b| a.channel.total_cmp(&b.channel));
    Ok(out)
}

/// Add an entry read from a radio to the library and put it on that channel of the radio's plan.
pub(crate) fn import_channel(
    app: &AppState,
    c: &Connection,
    b: &Map<String, Value>,
    rig: f64,
    channel: f64,
) -> Result<(), String> {
    let stations = app.stations().unwrap_or_default();
    let m = save_memory(app, c, &stations, b, None).map_err(say)?;
    let id = m
        .get("id")
        .and_then(Value::as_f64)
        .ok_or_else(|| FAILED.to_string())?;
    assign(
        c,
        id,
        rig,
        Some(channel),
        With {
            name: None,
            settings: None,
            read: None,
        },
    )
    .map_err(say)?;
    Ok(())
}

// ── cells ───────────────────────────────────────────────────────────────────────────────────────────────────────

fn number_at(r: &Row<'_>, i: usize) -> R<Option<f64>> {
    match r.get_ref(i)? {
        ValueRef::Null => Ok(None),
        // node:sqlite refuses to read a larger integer
        ValueRef::Integer(n) if (n as f64).abs() <= MAX_SAFE => Ok(Some(n as f64)),
        ValueRef::Real(f) if f.is_finite() => Ok(Some(f)),
        _ => Err(E::Forward),
    }
}

fn number_of(r: &Row<'_>, i: usize) -> R<f64> {
    number_at(r, i)?.ok_or(E::Forward)
}

fn string_at(r: &Row<'_>, i: usize) -> R<Option<String>> {
    match r.get_ref(i)? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(t) => Ok(Some(String::from_utf8_lossy(t).into_owned())),
        _ => Err(E::Forward),
    }
}

fn string_of(r: &Row<'_>, i: usize) -> R<String> {
    string_at(r, i)?.ok_or(E::Forward)
}

/// `JSON.parse` of a stored column; what does not parse is the TypeScript server's to report.
fn parsed(t: &str) -> R<Value> {
    serde_json::from_str(t).map_err(|_| E::Forward)
}

/// Rows of a query, each mapped by `f`.
fn rows<T>(
    c: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    mut f: impl FnMut(&Row<'_>) -> R<T>,
) -> R<Vec<T>> {
    let mut st = c.prepare(sql)?;
    let mut q = st.query(args)?;
    let mut out = vec![];
    while let Some(r) = q.next()? {
        out.push(f(r)?);
    }
    Ok(out)
}

/// Whether the tables are as the TypeScript's `ensureRigColumns` leaves them. Until it has run once (on the first rig
/// request it answers), requests go there.
fn ready(c: &Connection) -> bool {
    [
        "SELECT coverage, profile, hardware, firmware, firmware_date, bootloader, serial, cable, service_notes FROM rigs_rigs",
        "SELECT ctone, dtcs, rx_dtcs, dtcs_polarity, cross_mode, duplex, data_mode, filter, tstep, skip, dv_code, urcall, rpt1call, rpt2call, lat, lon, site, verified, verified_rig, verified_at FROM rigs_memories",
        "SELECT name, settings FROM rigs_memory_slots",
        "SELECT id FROM rigs_antennas",
        "SELECT id FROM rigs_sweeps",
        "SELECT id FROM rigs_vbanks",
    ]
    .iter()
    .all(|sql| c.prepare(sql).is_ok())
}

// ── inventory ───────────────────────────────────────────────────────────────────────────────────────────────────

type Counts = HashMap<String, (f64, Option<String>)>;

fn rig_counts(c: &Connection) -> R<Counts> {
    let got = rows(
        c,
        "SELECT UPPER(COALESCE(json_extract(iif(json_valid(fields), fields, NULL), '$.MY_RIG'), json_extract(iif(json_valid(defaults), defaults, NULL), '$.MY_RIG'))) AS rig, COUNT(*) AS n, MAX(ts) AS last FROM qsos GROUP BY 1",
        [],
        |r| Ok((string_at(r, 0)?, number_of(r, 1)?, string_at(r, 2)?)),
    )?;
    Ok(got
        .into_iter()
        .filter_map(|(rig, n, last)| Some((rig.filter(|x| !x.is_empty())?, (n, last))))
        .collect())
}

/// `listRigs`, or one rig: `(id, its JSON)`.
fn rigs_json(c: &Connection, only: Option<f64>) -> R<Vec<Value>> {
    let counts = rig_counts(c)?;
    let sql = format!(
        "SELECT r.id, r.name, r.maker, r.model, r.kind, r.bands, r.modes, r.max_power, r.control, r.rigctld, r.hamlib_model, r.civ, r.notes, r.channels, r.active, r.sort, r.coverage, r.profile, r.hardware, r.firmware, r.firmware_date, r.bootloader, r.serial, r.cable, r.service_notes, r.preset_antenna, a.name, r.preset_power FROM rigs_rigs r LEFT JOIN rigs_antennas a ON a.id = r.preset_antenna {} ORDER BY r.sort, r.id",
        if only.is_some() { "WHERE r.id = ?" } else { "" }
    );
    rows(c, &sql, rusqlite::params_from_iter(only), |r| {
        let s = |i| string_of(r, i);
        let or_empty = |i| Ok::<_, E>(string_at(r, i)?.unwrap_or_default());
        let (name, maker, model) = (s(1)?, s(2)?, s(3)?);
        let mut keys: Vec<String> = [name.clone(), model.clone(), format!("{maker} {model}")]
            .iter()
            .map(|k| jsutil::trim(k).to_uppercase())
            .filter(|k| !k.is_empty())
            .collect();
        let mut seen = HashSet::new();
        keys.retain(|k| seen.insert(k.clone()));
        let mut count = 0.0;
        let mut last: Option<String> = None;
        for k in keys {
            if let Some((n, l)) = counts.get(&k) {
                count += n;
                if last.as_ref().is_none_or(|x| x.is_empty())
                    || l.as_ref().is_some_and(|l| Some(l) > last.as_ref())
                {
                    last = l.clone();
                }
            }
        }
        Ok(json!({
            "id": number_of(r, 0)?, "name": name, "maker": maker, "model": model, "kind": s(4)?,
            "bands": parsed(&s(5)?)?, "modes": parsed(&s(6)?)?, "maxPower": number_at(r, 7)?,
            "control": s(8)?, "rigctld": s(9)?, "hamlibModel": number_at(r, 10)?, "civ": s(11)?,
            "notes": s(12)?, "channels": number_at(r, 13)?, "active": number_at(r, 14)? == Some(1.0),
            "sort": number_at(r, 15)?, "coverage": or_empty(16)?,
            "profile": fit::stored_profile(&or_empty(17)?)?.json(),
            "hardware": or_empty(18)?, "firmware": or_empty(19)?, "firmwareDate": or_empty(20)?,
            "bootloader": or_empty(21)?, "serial": or_empty(22)?, "cable": or_empty(23)?,
            "serviceNotes": or_empty(24)?,
            "preset": { "antennaId": number_at(r, 25)?, "antenna": string_at(r, 26)?, "power": number_at(r, 27)? },
            "qsos": { "count": count, "last": last },
        }))
    })
}

/// What fitting an entry needs of a radio.
struct RigFit {
    fit: FitRig,
    channels: Option<f64>,
}

fn fit_rigs(c: &Connection, only: Option<f64>) -> R<Vec<(f64, RigFit)>> {
    let sql = format!(
        "SELECT id, kind, modes, coverage, profile, channels FROM rigs_rigs {}",
        if only.is_some() { "WHERE id = ?" } else { "" }
    );
    rows(c, &sql, rusqlite::params_from_iter(only), |r| {
        let modes = match parsed(&string_of(r, 2)?)? {
            Value::Array(a) => a
                .iter()
                .map(|x| x.as_str().map(String::from).ok_or(E::Forward))
                .collect::<R<Vec<_>>>()?,
            _ => return Err(E::Forward),
        };
        Ok((
            number_of(r, 0)?,
            RigFit {
                fit: FitRig {
                    modes,
                    // text this does not read would filter nothing: the TypeScript server reads it its own way
                    coverage: fit::ranges(&string_at(r, 3)?.unwrap_or_default())
                        .map_err(|_| E::Forward)?,
                    profile: fit::stored_profile(&string_at(r, 4)?.unwrap_or_default())?,
                    kind: string_of(r, 1)?,
                },
                channels: number_at(r, 5)?,
            },
        ))
    })
}

fn rig_fit_info(c: &Connection, rig: f64) -> R<RigFit> {
    match fit_rigs(c, Some(rig))?.pop() {
        Some((_, r)) => Ok(r),
        None => bad(format!("no rig {}", ns(rig))),
    }
}

// ── antennas and sweeps ─────────────────────────────────────────────────────────────────────────────────────────

struct Antenna {
    id: f64,
    name: String,
    kind: String,
    bands: String,
    status: String,
    notes: String,
    sort: f64,
    sweeps: f64,
}

fn antennas(c: &Connection, only: Option<f64>) -> R<Vec<Antenna>> {
    let sql = format!(
        "SELECT a.id, a.name, a.type, a.bands, a.status, a.notes, a.sort, (SELECT COUNT(*) FROM rigs_sweeps s WHERE s.antenna_id = a.id) FROM rigs_antennas a {} ORDER BY a.sort, a.id",
        if only.is_some() { "WHERE a.id = ?" } else { "" }
    );
    rows(c, &sql, rusqlite::params_from_iter(only), |r| {
        Ok(Antenna {
            id: number_of(r, 0)?,
            name: string_of(r, 1)?,
            kind: string_of(r, 2)?,
            bands: string_of(r, 3)?,
            status: string_of(r, 4)?,
            notes: string_of(r, 5)?,
            sort: number_of(r, 6)?,
            sweeps: number_of(r, 7)?,
        })
    })
}

fn antenna_json(a: &Antenna) -> R<Value> {
    Ok(
        json!({ "id": a.id, "name": a.name, "type": a.kind, "bands": parsed(&a.bands)?, "status": a.status, "notes": a.notes, "sort": a.sort, "sweeps": a.sweeps }),
    )
}

/// `list(v)`: a list or comma separated text, trimmed, without repeats, at most 60.
fn list(v: &Value) -> Vec<String> {
    let parts: Vec<String> = match v {
        Value::Null => return vec![],
        Value::String(s) if s.is_empty() => return vec![],
        Value::Array(a) => a.iter().map(js_string).collect(),
        other => js_string(other)
            .split([',', ';'])
            .map(String::from)
            .collect(),
    };
    let mut seen = HashSet::new();
    let mut out: Vec<String> = parts
        .iter()
        .map(|x| jsutil::trim(x).to_string())
        .filter(|x| !x.is_empty() && seen.insert(x.clone()))
        .collect();
    out.truncate(60);
    out
}

fn save_antenna(c: &Connection, b: &Map<String, Value>, id: Option<f64>) -> R<Value> {
    let base = match id {
        Some(i) => Some(antennas(c, Some(i))?.pop().ok_or(E::Missing)?),
        None => None,
    };
    let g = |k: &str| b.get(k);
    let base_text = |f: fn(&Antenna) -> &String| base.as_ref().map(|a| f(a).clone());
    let name = match g("name") {
        Some(v) => name_text(Some(v), 120)?,
        None => base_text(|a| &a.name).unwrap_or_default(),
    };
    if name.is_empty() {
        return bad("name is required");
    }
    let kind = match g("type") {
        Some(v) => text(Some(v), 120),
        None => base_text(|a| &a.kind).unwrap_or_default(),
    };
    let bands = stringify(&match g("bands") {
        Some(v) => json!(list(v)),
        None => parsed(&base_text(|a| &a.bands).unwrap_or_else(|| "[]".into()))?,
    });
    let status = match g("status") {
        Some(v) if !(v.is_null() || v.as_str() == Some("")) => {
            let s = jsutil::trim(&js_string(v)).to_lowercase();
            if !["up", "stored", "planned", "retired"].contains(&s.as_str()) {
                return bad("status must be one of up, stored, planned, retired");
            }
            s
        }
        Some(_) => "up".into(),
        None => base_text(|a| &a.status).unwrap_or_else(|| "up".into()),
    };
    let notes = match g("notes") {
        Some(v) => text(Some(v), 4000),
        None => base_text(|a| &a.notes).unwrap_or_default(),
    };
    let t = now();
    let sent_sort = match g("sort") {
        Some(v) => Some(num(Some(v))?.unwrap_or(0.0).trunc()),
        None => None,
    };
    if sent_sort.is_some_and(|s| s.abs() > 1e9) {
        return bad("sort must be from -1000000000 to 1000000000");
    }
    let id = match (&base, id) {
        (Some(a), Some(i)) => {
            c.execute(
                "UPDATE rigs_antennas SET name=?, type=?, bands=?, status=?, notes=?, sort=?, updated_at=? WHERE id=?",
                params![name, kind, bands, status, notes, sent_sort.unwrap_or(a.sort), t, i],
            )?;
            i
        }
        _ => {
            let sort = match sent_sort {
                Some(s) => s,
                None => c.query_row(
                    "SELECT COALESCE(MAX(sort), 0) + 1 AS s FROM rigs_antennas",
                    [],
                    |r| {
                        r.get::<_, f64>(0)
                            .or_else(|_| r.get::<_, i64>(0).map(|n| n as f64))
                    },
                )?,
            };
            c.execute(
                "INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)",
                params![name, kind, bands, status, notes, sort, t, t],
            )?;
            c.last_insert_rowid() as f64
        }
    };
    antenna_json(&antennas(c, Some(id))?.pop().ok_or(E::Forward)?)
}

fn delete(c: &Connection, sql: &str, id: f64) -> R<Value> {
    if c.execute(sql, params![id])? == 0 {
        return Err(E::Missing);
    }
    Ok(json!({ "ok": true }))
}

fn sweeps(c: &Connection, antenna: Option<f64>) -> R<Vec<(f64, Value)>> {
    let sql = format!(
        "SELECT id, antenna_id, taken, label, filename, points FROM rigs_sweeps {} ORDER BY taken, id",
        if antenna.is_some() {
            "WHERE antenna_id = ?"
        } else {
            ""
        }
    );
    rows(c, &sql, rusqlite::params_from_iter(antenna), |r| {
        let id = number_of(r, 0)?;
        Ok((
            id,
            json!({ "id": id, "antennaId": number_of(r, 1)?, "taken": string_of(r, 2)?, "label": string_of(r, 3)?, "filename": string_of(r, 4)?, "points": parsed(&string_of(r, 5)?)? }),
        ))
    })
}

fn add_sweep(c: &Connection, antenna: f64, body: &str, q: &[(String, String)]) -> R<Value> {
    if c.query_row(
        "SELECT 1 FROM rigs_antennas WHERE id = ?",
        params![antenna],
        |_| Ok(()),
    )
    .optional()?
    .is_none()
    {
        return Err(E::Missing);
    }
    let points = lab::parse_s1p(body, 201);
    if points.len() < 2 {
        return bad("no S11 data found: expected a Touchstone .s1p file");
    }
    let top = chirp::MAX_HZ / 1e6;
    if points.iter().any(|p| !(0.0..=top).contains(&p.0)) {
        return bad("a point of this sweep is not a radio frequency (up to 300 GHz)");
    }
    if points.iter().any(|p| !p.1.is_finite()) {
        return Err(E::Forward);
    }
    let taken = query_get(q, "taken").filter(|t| {
        let b = t.as_bytes();
        b.len() >= 10
            && b[..10].iter().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    *c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            })
    });
    let taken = taken.unwrap_or_else(now);
    let mut label = cut(jsutil::trim(&query_get(q, "label").unwrap_or_default()), 60);
    if label.is_empty() {
        label = lab::day_label(&taken).ok_or(E::Forward)?;
    }
    let file = cut(jsutil::trim(&query_get(q, "name").unwrap_or_default()), 200);
    let points = stringify(&json!(
        points.iter().map(|p| json!([p.0, p.1])).collect::<Vec<_>>()
    ));
    c.execute(
        "INSERT INTO rigs_sweeps (antenna_id, taken, label, filename, points, raw, created_at) VALUES (?,?,?,?,?,?,?)",
        params![antenna, taken, label, file, points, cut(body, 2_000_000), now()],
    )?;
    let id = c.last_insert_rowid() as f64;
    sweeps(c, Some(antenna))?
        .into_iter()
        .find(|s| s.0 == id)
        .map(|s| s.1)
        .ok_or(E::Forward)
}

// ── the memory library ──────────────────────────────────────────────────────────────────────────────────────────

const COLS: &str = "name, freq_hz, mode, offset_hz, tone_mode, tone, grp, notes, ctone, dtcs, rx_dtcs, dtcs_polarity, cross_mode, duplex, data_mode, filter, tstep, skip, dv_code, urcall, rpt1call, rpt2call, lat, lon, site";

struct Mem {
    id: f64,
    e: Entry,
    verified: String,
    verified_rig: Option<f64>,
    verified_at: Option<String>,
}

fn memories(c: &Connection, only: Option<f64>) -> R<Vec<Mem>> {
    let sql = format!(
        "SELECT {COLS}, verified, verified_rig, verified_at, id FROM rigs_memories {} ORDER BY grp, freq_hz, id",
        if only.is_some() { "WHERE id = ?" } else { "" }
    );
    rows(c, &sql, rusqlite::params_from_iter(only), |r| {
        let s = |i| string_of(r, i);
        let n = |i| number_at(r, i);
        Ok(Mem {
            e: Entry {
                name: s(0)?,
                freq: number_of(r, 1)?,
                mode: s(2)?,
                offset: number_of(r, 3)?,
                tone_mode: s(4)?,
                tone: n(5)?,
                group: s(6)?,
                notes: s(7)?,
                ctone: n(8)?,
                dtcs: n(9)?,
                rx_dtcs: n(10)?,
                dtcs_polarity: s(11)?,
                cross_mode: s(12)?,
                duplex: s(13)?,
                data_mode: n(14)? == Some(1.0),
                filter: n(15)?,
                tstep: n(16)?,
                skip: s(17)?,
                dv_code: n(18)?,
                urcall: s(19)?,
                rpt1call: s(20)?,
                rpt2call: s(21)?,
                lat: n(22)?,
                lon: n(23)?,
                site: s(24)?,
            },
            verified: s(25)?,
            verified_rig: n(26)?,
            verified_at: string_at(r, 27)?,
            id: number_of(r, 28)?,
        })
    })
}

fn memory_by_id(c: &Connection, id: f64) -> R<Option<Mem>> {
    Ok(memories(c, Some(id))?.pop())
}

fn fit_of(rig: &FitRig, e: &Entry) -> Fit {
    fit::fit_for(
        rig,
        &fit::FitEntry {
            freq: e.freq,
            mode: &e.mode,
            offset: e.offset,
            tone: e.tone,
            ctone: e.ctone,
            notes: &e.notes,
            tone_mode: &e.tone_mode,
            cross_mode: &e.cross_mode,
            duplex: &e.duplex,
        },
    )
}

/// An entry on a radio's channel (`ChannelJson`).
#[derive(Clone)]
struct Slot {
    rig: f64,
    channel: f64,
    label: String,
    name: String,
    shown: String,
    settings: Value,
    vbank: Option<String>,
    fit: Fit,
    /// `shown` is a short name cut in the middle of a character: JavaScript writes the half in its JSON.
    split: bool,
}

/// Whether shortening `from` to `to` cut a character in two (a half pair, which Rust text cannot hold).
fn cut_in_two(to: &str, from: &str) -> bool {
    to.contains('\u{FFFD}') && !from.contains('\u{FFFD}')
}

impl Slot {
    fn json(&self) -> R<Value> {
        if self.split {
            return Err(E::Forward);
        }
        Ok(json!({
            "rig": self.rig, "channel": self.channel, "label": self.label, "name": self.name, "shown": self.shown,
            "settings": self.settings, "vbank": self.vbank, "rxOnly": self.fit.rx_only, "noTone": self.fit.no_tone,
            "misfit": self.fit.refuse, "warnings": self.fit.warnings,
        }))
    }
}

struct Listed {
    m: Mem,
    place: Option<(f64, f64)>,
    heard: Value,
    radios: Vec<Slot>,
}

impl Listed {
    fn json(&self) -> R<Value> {
        let (m, e) = (&self.m, &self.m.e);
        let verified = if m.verified == "rx" || m.verified == "txrx" {
            json!({ "state": m.verified, "rig": m.verified_rig, "at": m.verified_at.clone().unwrap_or_default() })
        } else {
            Value::Null
        };
        let mut o = Map::new();
        for (k, v) in [
            ("id", json!(m.id)),
            ("name", json!(e.name)),
            ("freq", json!(e.freq)),
            ("mode", json!(e.mode)),
            ("offset", json!(e.offset)),
            ("toneMode", json!(e.tone_mode)),
            ("tone", json!(e.tone)),
            ("group", json!(e.group)),
            ("category", json!(e.group)),
            ("notes", json!(e.notes)),
            ("ctone", json!(e.ctone)),
            ("dtcs", json!(e.dtcs)),
            ("rxDtcs", json!(e.rx_dtcs)),
            ("dtcsPolarity", json!(e.dtcs_polarity)),
            ("crossMode", json!(e.cross_mode)),
            ("duplex", json!(e.duplex)),
            ("dataMode", json!(e.data_mode)),
            ("filter", json!(e.filter)),
            ("tstep", json!(e.tstep)),
            ("skip", json!(e.skip)),
            ("dvCode", json!(e.dv_code)),
            ("urcall", json!(e.urcall)),
            ("rpt1call", json!(e.rpt1call)),
            ("rpt2call", json!(e.rpt2call)),
            ("lat", json!(e.lat)),
            ("lon", json!(e.lon)),
            ("site", json!(e.site)),
            ("verified", verified),
            ("distanceMi", json!(self.place.map(|p| p.0))),
            ("bearing", json!(self.place.map(|p| p.1))),
            ("heard", self.heard.clone()),
            (
                "radios",
                Value::Array(self.radios.iter().map(Slot::json).collect::<R<_>>()?),
            ),
        ] {
            o.insert(k.into(), v);
        }
        Ok(Value::Object(o))
    }
}

/// `settingsOf`: a stored object, else nothing. Text this does not read is not nothing (a move would erase it):
/// the TypeScript server's.
fn settings_of(t: &str) -> R<Value> {
    let v = parsed(t)?;
    Ok(if v.is_object() { v } else { json!({}) })
}

/// The scanner's latest stop per frequency, when its table exists.
fn last_heard(c: &Connection) -> R<Vec<(f64, Value)>> {
    if !has_table(c, "scanner_hits") {
        return Ok(vec![]);
    }
    rows(
        c,
        "SELECT freq_hz, at, rig, seconds, peak_db FROM scanner_hits h WHERE at = (SELECT MAX(at) FROM scanner_hits WHERE freq_hz = h.freq_hz)",
        [],
        |r| {
            Ok((
                number_of(r, 0)?,
                json!({ "at": string_at(r, 1)?, "rig": number_at(r, 2)?, "seconds": number_at(r, 3)?, "peakDb": number_at(r, 4)? }),
            ))
        },
    )
}

/// `listMemories`.
fn list_memories(app: &AppState, c: &Connection, stations: &[Station]) -> R<Vec<Listed>> {
    let rigs: Vec<(f64, RigFit)> = fit_rigs(c, None)?;
    let by_rig: HashMap<u64, &RigFit> = rigs.iter().map(|(i, r)| (i.to_bits(), r)).collect();
    let mut by: HashMap<u64, Vec<(f64, f64, String, String)>> = HashMap::new();
    for (mem, rig, ch, name, settings) in rows(
        c,
        "SELECT memory_id, rig_id, channel, name, settings FROM rigs_memory_slots ORDER BY rig_id, channel",
        [],
        |r| {
            Ok((
                number_of(r, 0)?,
                number_of(r, 1)?,
                number_of(r, 2)?,
                string_of(r, 3)?,
                string_of(r, 4)?,
            ))
        },
    )? {
        by.entry(mem.to_bits())
            .or_default()
            .push((rig, ch, name, settings));
    }
    let heard: HashMap<u64, Value> = last_heard(c)?
        .into_iter()
        .map(|(f, v)| (f.to_bits(), v))
        .collect();
    let home = fit::home_point(app.settings.get("W1GIV_HOME_LATLON").as_deref(), stations);
    let banks = vbanks::rows_of(c, None)?;
    memories(c, None)?
        .into_iter()
        .map(|m| -> R<Listed> {
            let at =
                m.e.lat
                    .zip(m.e.lon)
                    .map(|(lat, lon)| w1giv_core::geo::LatLon { lat, lon });
            let radios = by
                .get(&m.id.to_bits())
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(|(rig, ch, name, settings)| -> R<Slot> {
                    let info = by_rig.get(&rig.to_bits());
                    let f = info.map(|i| fit_of(&i.fit, &m.e)).unwrap_or_default();
                    let len = info
                        .and_then(|i| i.fit.profile.name_len)
                        .filter(|n| truthy_f(*n));
                    let shown = if !name.is_empty() {
                        name.clone()
                    } else {
                        match len {
                            Some(n) => fit::short_name(&m.e.name, n, &HashSet::new()),
                            None => m.e.name.clone(),
                        }
                    };
                    Ok(Slot {
                        split: name.is_empty() && cut_in_two(&shown, &m.e.name),
                        rig: *rig,
                        channel: *ch,
                        label: info
                            .map(|i| fit::channel_label(&i.fit.profile, *ch))
                            .unwrap_or_else(|| ns(*ch)),
                        name: name.clone(),
                        shown,
                        settings: settings_of(settings)?,
                        vbank: banks
                            .iter()
                            .find(|b| b.rig == *rig && *ch >= b.bank.first && *ch <= b.bank.last)
                            .map(|b| b.bank.name.clone()),
                        fit: f,
                    })
                })
                .collect::<R<_>>()?;
            Ok(Listed {
                place: fit::from_home(home, at),
                heard: heard
                    .get(&m.e.freq.to_bits())
                    .cloned()
                    .unwrap_or(Value::Null),
                radios,
                m,
            })
        })
        .collect()
}

fn listed(app: &AppState, c: &Connection, stations: &[Station], id: f64) -> R<Listed> {
    list_memories(app, c, stations)?
        .into_iter()
        .find(|x| x.m.id == id)
        .ok_or(E::Forward)
}

fn mem_values(e: &Entry) -> [rusqlite::types::Value; 25] {
    use rusqlite::types::Value as V;
    let s = |x: &str| V::Text(x.to_string());
    // node:sqlite binds every number as a double; -0 (a minus offset of nothing) is stored there as 0
    let n = |x: Option<f64>| x.map_or(V::Null, |x| V::Real(x + 0.0));
    [
        s(&e.name),
        n(Some(e.freq)),
        s(&e.mode),
        n(Some(e.offset)),
        s(&e.tone_mode),
        n(e.tone),
        s(&e.group),
        s(&e.notes),
        n(e.ctone),
        n(e.dtcs),
        n(e.rx_dtcs),
        s(&e.dtcs_polarity),
        s(&e.cross_mode),
        s(&e.duplex),
        n(Some(if e.data_mode { 1.0 } else { 0.0 })),
        n(e.filter),
        n(e.tstep),
        s(&e.skip),
        n(e.dv_code),
        s(&e.urcall),
        s(&e.rpt1call),
        s(&e.rpt2call),
        n(e.lat),
        n(e.lon),
        s(&e.site),
    ]
}

fn insert_memory(c: &Connection, mut e: Entry) -> R<f64> {
    use rusqlite::types::Value as V;
    let t = now();
    if e.duplex.is_empty() {
        e.duplex = if chirp::is_rx_only(&e.notes, "") {
            "off"
        } else if e.offset > 0.0 {
            "+"
        } else if e.offset < 0.0 {
            "-"
        } else {
            ""
        }
        .into();
    }
    let mut v = mem_values(&e).to_vec();
    v.push(V::Text(t.clone()));
    v.push(V::Text(t));
    let marks = vec!["?"; 25].join(",");
    c.execute(
        &format!("INSERT INTO rigs_memories ({COLS}, created_at, updated_at) VALUES ({marks},?,?)"),
        rusqlite::params_from_iter(v),
    )?;
    Ok(c.last_insert_rowid() as f64)
}

fn save_memory(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    b: &Map<String, Value>,
    id: Option<f64>,
) -> R<Value> {
    use rusqlite::types::Value as V;
    let base = match id {
        Some(i) => Some(memory_by_id(c, i)?.ok_or(E::Missing)?),
        None => None,
    };
    let e = memory::fields(b, base.as_ref().map(|m| &m.e))?;
    let id = match id {
        Some(i) => {
            let set: Vec<String> = COLS.split(", ").map(|c| format!("{c}=?")).collect();
            let mut v = mem_values(&e).to_vec();
            v.push(V::Text(now()));
            v.push(V::Real(i));
            c.execute(
                &format!(
                    "UPDATE rigs_memories SET {}, updated_at=? WHERE id=?",
                    set.join(", ")
                ),
                rusqlite::params_from_iter(v),
            )?;
            i
        }
        None => insert_memory(c, e)?,
    };
    listed(app, c, stations, id)?.json()
}

fn set_verified(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    id: f64,
    b: &Map<String, Value>,
) -> R<Value> {
    let m = memory_by_id(c, id)?.ok_or(E::Missing)?;
    let state = memory::pick(b.get("state"), &["", "rx", "txrx"], "state", false)?;
    let rig = num(b.get("rig"))?;
    if let Some(rig) = rig {
        let kind: Option<String> = c
            .query_row(
                "SELECT kind FROM rigs_rigs WHERE id = ?",
                params![rig],
                |r| r.get(0),
            )
            .optional()?;
        let Some(kind) = kind else {
            return bad(format!("no rig {}", ns(rig)));
        };
        if state == "txrx" && kind == "receiver" {
            return bad("a receiver cannot have worked it: mark it heard");
        }
    }
    let e = &m.e;
    if state == "txrx" && chirp::no_transmit(e.freq, e.offset, &e.notes, &e.duplex) {
        return bad(format!(
            "{} is not a frequency you may transmit on: mark it heard",
            e.name
        ));
    }
    let marked = !state.is_empty();
    c.execute(
        "UPDATE rigs_memories SET verified = ?, verified_rig = ?, verified_at = ?, updated_at = ? WHERE id = ?",
        params![state, rig.filter(|_| marked), marked.then(now), now(), id],
    )?;
    listed(app, c, stations, id)?.json()
}

/// What an assignment was asked with: `name` already through `str()`, `settings` as sent (absent is not null).
#[derive(Default)]
struct With<'a> {
    name: Option<String>,
    settings: Option<&'a Value>,
    /// Settings already read against this radio (CHIRP's power level).
    read: Option<Vec<(String, String)>>,
}

/// `assignSlot` without its answer: the channel the entry went on.
fn assign(
    c: &Connection,
    memory_id: f64,
    rig: f64,
    channel: Option<f64>,
    with: With<'_>,
) -> R<f64> {
    let mem = memory_by_id(c, memory_id)?.ok_or(E::Missing)?;
    let info = rig_fit_info(c, rig)?;
    let p: &Profile = &info.fit.profile;
    let f = fit_of(&info.fit, &mem.e);
    if let Some(why) = f.refuse {
        return bad(format!("{} does not fit this radio: {why}", mem.e.name));
    }
    let have: Option<(f64, String, String)> = rows(
        c,
        "SELECT channel, name, settings FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?",
        params![rig, memory_id],
        |r| Ok((number_of(r, 0)?, string_of(r, 1)?, string_of(r, 2)?)),
    )?
    .pop();
    let taken: HashSet<u64> = rows(
        c,
        "SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND memory_id != ?",
        params![rig, memory_id],
        |r| number_of(r, 0),
    )?
    .into_iter()
    .map(f64::to_bits)
    .collect();
    let mut ch = channel.or(have.as_ref().map(|h| h.0)).unwrap_or(1.0);
    match channel {
        None => {
            if have.is_none() {
                while taken.contains(&ch.to_bits()) {
                    ch += 1.0;
                }
            }
        }
        Some(_) => {
            if !(ch == ch.trunc() && (1.0..=MAX_SAFE).contains(&ch)) {
                return bad(format!(
                    "channel {} is not a channel number: channels start at 1",
                    ns(ch)
                ));
            }
            if taken.contains(&ch.to_bits()) {
                return bad(format!(
                    "channel {} is already used on that radio",
                    fit::channel_label(p, ch)
                ));
            }
        }
    }
    let channels = info.channels;
    if ch.is_nan() || ch < 1.0 || channels.is_some_and(|n| truthy_f(n) && ch > n) {
        return bad(format!(
            "channel {} is outside the radio's {} channels",
            ns(ch),
            channels.map_or_else(|| "null".into(), ns)
        ));
    }
    let others: HashSet<String> = rows(
        c,
        "SELECT UPPER(name) n FROM rigs_memory_slots WHERE rig_id = ? AND memory_id != ? AND name != ''",
        params![rig, memory_id],
        |r| string_of(r, 0),
    )?
    .into_iter()
    // a half character is stored as U+FFFD, which the JavaScript half it compares never equals
    .filter(|n: &String| !cut_in_two(n, &mem.e.name))
    .collect();
    let mut name = with.name.clone().unwrap_or_default();
    let len = p.name_len;
    if !name.is_empty()
        && let Some(n) = len
        && len16(&name) as f64 > n
    {
        return bad(format!(
            "the channel name \"{name}\" is longer than the {} characters the radio shows",
            ns(n)
        ));
    }
    if name.is_empty() && with.name.is_none() {
        let prev = have.as_ref().map(|h| h.1.clone()).unwrap_or_default();
        name = if !prev.is_empty() {
            prev
        } else {
            match len.filter(|n| truthy_f(*n)) {
                Some(n) if len16(&mem.e.name) as f64 > n => {
                    fit::short_name(&mem.e.name, n, &others)
                }
                _ => String::new(),
            }
        };
    }
    let as_json = |v: Vec<(String, String)>| {
        Value::Object(v.into_iter().map(|(k, v)| (k, json!(v))).collect())
    };
    let settings = match (with.read, with.settings) {
        (Some(v), _) => as_json(v),
        (None, Some(v)) => as_json(fit::channel_settings(v, p)?),
        (None, None) => match &have {
            Some(h) => settings_of(&h.2)?,
            None => json!({}),
        },
    };
    c.execute(
        "DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?",
        params![rig, memory_id],
    )?;
    c.execute(
        "INSERT INTO rigs_memory_slots (memory_id, rig_id, channel, name, settings) VALUES (?, ?, ?, ?, ?)",
        params![memory_id, rig, ch, name, stringify(&settings)],
    )?;
    Ok(ch)
}

fn slot_json(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    memory_id: f64,
    rig: f64,
) -> R<Value> {
    listed(app, c, stations, memory_id)?
        .radios
        .iter()
        .find(|s| s.rig == rig)
        .ok_or(E::Forward)?
        .json()
}

fn plan_group(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    rig: f64,
    group: &str,
) -> R<Value> {
    if rigs_json(c, Some(rig))?.is_empty() {
        return Err(E::Missing);
    }
    let info = rig_fit_info(c, rig)?;
    let (mut added, mut already) = (0, 0);
    let (mut outside, mut mode, mut full): (Vec<String>, Vec<String>, Vec<String>) =
        Default::default();
    let entries: Vec<Listed> = list_memories(app, c, stations)?
        .into_iter()
        .filter(|m| m.m.e.group == group)
        .collect();
    if entries.is_empty() {
        return bad(format!(
            "no entries in the category {}",
            if group.is_empty() {
                "Uncategorized"
            } else {
                group
            }
        ));
    }
    savepoint(c, || {
        for m in &entries {
            if m.radios.iter().any(|s| s.rig == rig) {
                already += 1;
                continue;
            }
            if let Some(why) = fit_of(&info.fit, &m.m.e).refuse {
                if why.contains("receive") {
                    outside.push(m.m.e.name.clone());
                } else {
                    mode.push(m.m.e.name.clone());
                }
                continue;
            }
            let taken: i64 = c.query_row(
                "SELECT COUNT(*) n FROM rigs_memory_slots WHERE rig_id = ?",
                params![rig],
                |r| r.get(0),
            )?;
            if info
                .channels
                .is_some_and(|n| truthy_f(n) && taken as f64 >= n)
            {
                full.push(m.m.e.name.clone());
                continue;
            }
            assign(c, m.m.id, rig, None, With::default())?;
            added += 1;
        }
        Ok(())
    })?;
    Ok(
        json!({ "added": added, "already": already, "outside": outside, "mode": mode, "full": full }),
    )
}

// ── CHIRP ───────────────────────────────────────────────────────────────────────────────────────────────────────

fn row_entry(m: &chirp::Row, group: &str) -> Entry {
    Entry {
        name: m.name.clone(),
        freq: m.freq,
        mode: m.mode.clone(),
        offset: m.offset,
        tone_mode: m.tone_mode.clone(),
        tone: m.tone,
        group: if group.is_empty() {
            m.group.clone()
        } else {
            group.to_string()
        },
        notes: m.notes.clone(),
        ctone: m.ctone,
        dtcs: m.dtcs,
        rx_dtcs: m.rx_dtcs,
        dtcs_polarity: m.dtcs_polarity.clone(),
        cross_mode: m.cross_mode.clone(),
        duplex: m.duplex.clone(),
        data_mode: false,
        filter: None,
        tstep: m.tstep,
        skip: m.skip.clone(),
        dv_code: m.dv_code,
        urcall: m.urcall.clone(),
        rpt1call: m.rpt1call.clone(),
        rpt2call: m.rpt2call.clone(),
        lat: None,
        lon: None,
        site: String::new(),
    }
}

fn import_chirp(c: &Connection, body: &str, group: &str, rig: Option<f64>) -> R<Value> {
    // a rig that is not there refuses the whole import, before a row is kept
    if let Some(rig) = rig {
        rig_fit_info(c, rig)?;
    }
    let mut rejected = vec![];
    let got = chirp::parse(body, &mut rejected);
    if got.iter().any(chirp::Row::odd_numbers) {
        return Err(E::Forward);
    }
    let mut existing: HashSet<String> =
        rows(c, "SELECT name, freq_hz FROM rigs_memories", [], |r| {
            Ok(format!(
                "{}|{}",
                string_of(r, 0)?.to_uppercase(),
                ns(number_of(r, 1)?)
            ))
        })?
        .into_iter()
        .collect();
    let (mut added, mut skipped) = (0, 0);
    let mut placed: Vec<(f64, &chirp::Row)> = vec![];
    for m in &got {
        let key = format!("{}|{}", m.name.to_uppercase(), ns(m.freq));
        if existing.contains(&key) {
            skipped += 1;
            continue;
        }
        if let Some(why) = memory::problem(m.freq, &m.mode, m.offset, &m.notes, &m.duplex) {
            rejected.push(format!("{}: {why}", m.name));
            continue;
        }
        existing.insert(key);
        placed.push((insert_memory(c, row_entry(m, group))?, m));
        added += 1;
    }
    let mut moved = vec![];
    if let Some(rig) = rig {
        // rows with a usable Location first, so a row without one cannot take a channel another row asked for
        let mut later = vec![];
        let info = rig_fit_info(c, rig)?;
        let p = &info.fit.profile;
        let settings = |m: &chirp::Row| {
            let level = fit::watts_level(m.power.as_deref(), p)?;
            fit::channel_settings(&json!({ "power": level }), p).ok()
        };
        let with = |m: &chirp::Row| With {
            read: settings(m),
            ..With::default()
        };
        for (id, m) in &placed {
            if let Some(loc) = m.location.filter(|l| *l >= 1.0) {
                match assign(c, *id, rig, Some(loc), with(m)) {
                    Ok(_) => continue,
                    Err(E::Bad(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            later.push((*id, *m));
        }
        for (id, m) in later {
            match assign(c, id, rig, None, with(m)) {
                Ok(ch) => {
                    moved.push(json!({ "name": m.name, "location": m.location, "channel": ch }))
                }
                Err(E::Bad(why)) => rejected.push(format!(
                    "{}: in the library, not on the radio: {why}",
                    m.name
                )),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(
        json!({ "rows": got.len(), "added": added, "skipped": skipped, "rejected": rejected, "moved": moved }),
    )
}

fn export_chirp(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    rig: Option<f64>,
    group: &str,
) -> R<String> {
    let mut mems = list_memories(app, c, stations)?;
    if !group.is_empty() {
        mems.retain(|m| m.m.e.group == group);
    }
    let out = |m: &Listed, location: f64, name: &str| {
        let e = &m.m.e;
        chirp::Out {
            location,
            name: name.to_string(),
            freq: e.freq,
            mode: e.mode.clone(),
            offset: e.offset,
            tone_mode: e.tone_mode.clone(),
            tone: e.tone,
            ctone: e.ctone,
            notes: e.notes.clone(),
            dtcs: e.dtcs,
            rx_dtcs: e.rx_dtcs,
            dtcs_polarity: e.dtcs_polarity.clone(),
            cross_mode: e.cross_mode.clone(),
            duplex: e.duplex.clone(),
            tstep: e.tstep,
            skip: e.skip.clone(),
            dv_code: e.dv_code,
            urcall: e.urcall.clone(),
            rpt1call: e.rpt1call.clone(),
            rpt2call: e.rpt2call.clone(),
            rx_only: false,
            no_tone: false,
            power: None,
        }
    };
    let Some(rig) = rig else {
        let lines: Vec<chirp::Out> = mems
            .iter()
            .enumerate()
            .map(|(i, m)| out(m, i as f64 + 1.0, &m.m.e.name))
            .collect();
        return Ok(chirp::write(&lines, None));
    };
    let info = rig_fit_info(c, rig)?;
    let mut lines = vec![];
    for m in &mems {
        for r in m.radios.iter().filter(|r| r.rig == rig) {
            let mut o = out(m, r.channel, &r.shown);
            o.rx_only = r.fit.rx_only;
            let level = match r.settings.get("power") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                Some(_) => return Err(E::Forward),
            };
            o.power = fit::level_watts(level, &info.fit.profile.powers);
            // a tone the radio does not have would make CHIRP refuse the row: the channel goes in without it
            if r.fit.no_tone {
                o.no_tone = true;
                o.tone_mode.clear();
                o.cross_mode.clear();
                (o.tone, o.ctone, o.dtcs, o.rx_dtcs) = (None, None, None, None);
            }
            lines.push(o);
        }
    }
    lines.sort_by(|a, b| a.location.total_cmp(&b.location));
    let watts: Option<f64> = rows(
        c,
        "SELECT max_power FROM rigs_rigs WHERE id = ?",
        params![rig],
        |r| number_at(r, 0),
    )?
    .pop()
    .flatten();
    Ok(chirp::write(&lines, watts))
}

// ── routes ──────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
enum Route {
    Rigs,
    Active,
    Rig(f64),
    Antennas,
    Antenna(f64),
    AntennaSweeps(f64),
    Sweeps,
    SweepFile(f64),
    Sweep(f64),
    Memories,
    Memory(f64),
    MemoryRadios(f64),
    MemoryVbanks(f64),
    MemoryRadio(f64, f64),
    Verified(f64),
    Plan,
    Import,
    Csv,
    Vbanks,
    Vbank(f64),
    VbankOrder(f64),
    RigVbanks(f64),
    Seed(f64),
    Layout(f64),
    /// The writes of a radio itself: native only with the `radio` unit, since they touch its watcher.
    RigAdd,
    RigPut(f64),
    RigDelete(f64),
    Activate(f64),
    RigImport,
}

/// The writes of a radio itself, which this server takes only when it runs the radios (`radio/rig_routes.rs`).
pub(crate) fn radio_route(method: &Method, path: &str) -> bool {
    radio_write(method, path).is_some()
}

fn radio_write(method: &Method, path: &str) -> Option<Route> {
    let post = *method == Method::POST;
    let rest = path.strip_prefix("/api/rigs")?;
    if rest.is_empty() {
        return post.then_some(Route::RigAdd);
    }
    match rest
        .strip_prefix('/')?
        .split('/')
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["import"] if post => Some(Route::RigImport),
        [r] if *method == Method::PUT => Some(Route::RigPut(id_of(r)?)),
        [r] if *method == Method::DELETE => Some(Route::RigDelete(id_of(r)?)),
        [r, "activate"] if post => Some(Route::Activate(id_of(r)?)),
        _ => None,
    }
}

/// The address a rig may be saved with, and the rest of `rigFields` and `saveRig`.
fn save_rig(c: &Connection, b: &Map<String, Value>, id: Option<f64>) -> R<Value> {
    use rusqlite::types::Value as V;
    let base: Option<Value> = match id {
        Some(i) => Some(rigs_json(c, Some(i))?.pop().ok_or(E::Missing)?),
        None => None,
    };
    // the stored texts as they are
    let stored: Option<(String, String, String)> = match id {
        Some(i) => c
            .query_row(
                "SELECT bands, modes, profile FROM rigs_rigs WHERE id = ?",
                [i],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    ))
                },
            )
            .optional()?,
        None => None,
    };
    let was = |k: &str| base.as_ref().map(|x| x[k].clone()).unwrap_or(Value::Null);
    let g = |k: &str| b.get(k);
    let preset = object(g("preset").cloned().unwrap_or(Value::Null));
    let words = |k: &str, max: usize, at: &str| match g(k) {
        Some(v) => text(Some(v), max),
        None => was(at).as_str().unwrap_or_default().to_string(),
    };
    let number = |k: &str, at: &str| -> R<Option<f64>> {
        Ok(match g(k) {
            Some(v) => num(Some(v))?,
            None => was(at).as_f64(),
        })
    };
    let one_of = |v: &Value, opts: &[&str], dflt: &str, what: &str| -> R<String> {
        if v.is_null() || v.as_str() == Some("") {
            return Ok(dflt.into());
        }
        let s = jsutil::trim(&js_string(v)).to_lowercase();
        if !opts.contains(&s.as_str()) {
            return bad(format!("{what} must be one of {}", opts.join(", ")));
        }
        Ok(s)
    };
    let name = match g("name") {
        Some(v) => name_text(Some(v), 120)?,
        None => was("name").as_str().unwrap_or_default().to_string(),
    };
    if name.is_empty() {
        return bad("name is required");
    }
    let control = match g("control") {
        Some(v) => one_of(v, &["rigctld", "manual", "none"], "manual", "control")?,
        None => was("control").as_str().unwrap_or("manual").to_string(),
    };
    let rigctld = words("rigctld", 200, "rigctld");
    if !rigctld.is_empty() && w1giv_core::radio::parse_address(&rigctld).is_none() {
        return bad("rigctld must be host or host:port");
    }
    if g("rigctld").is_some()
        && !rigctld.is_empty()
        && let Some(e) = w1giv_core::radio::address_error(&rigctld)
    {
        return bad(e);
    }
    let hamlib = number("hamlibModel", "hamlibModel")?.map(f64::trunc);
    let kind = match g("kind") {
        Some(v) => one_of(
            v,
            &["transceiver", "receiver", "accessory"],
            "transceiver",
            "kind",
        )?,
        None => was("kind").as_str().unwrap_or("transceiver").to_string(),
    };
    let bands = match g("bands") {
        Some(v) => stringify(&json!(list(v))),
        None => stringify(&parsed(stored.as_ref().map_or("[]", |s| &s.0))?),
    };
    let modes = match g("modes") {
        Some(v) => stringify(&json!(
            list(v).iter().map(|m| m.to_uppercase()).collect::<Vec<_>>()
        )),
        None => stringify(&parsed(stored.as_ref().map_or("[]", |s| &s.1))?),
    };
    let max_power = number("maxPower", "maxPower")?;
    let channels = number("channels", "channels")?;
    let coverage = match g("coverage") {
        Some(v) => fit::ranges(&text(Some(v), 200))
            .map_err(|p| {
                E::Bad(format!(
                    "coverage: \"{p}\" is not a range in MHz like 0.03-199.999"
                ))
            })?
            .into_iter()
            .map(|(lo, hi)| format!("{}-{}", ns(lo / 1e6), ns(hi / 1e6)))
            .collect::<Vec<_>>()
            .join(", "),
        None => was("coverage").as_str().unwrap_or_default().to_string(),
    };
    // a stored profile that cannot be read is left to the TypeScript server (`Forward`)
    let had = fit::stored_profile(stored.as_ref().map_or("", |s| &s.2))?;
    let sent = g("profile").filter(|v| !v.is_null());
    let profile = stringify(&match sent {
        Some(v) => fit::read_profile(v, &had)?.json(),
        None => had.json(),
    });
    if sent.is_some()
        && fit::stored_profile(&profile)
            .map(|p| stringify(&p.json()))
            .ok()
            .as_deref()
            != Some(&profile)
    {
        return bad(
            "this profile would not read back as sent: shorten its lists (transmit ranges take 300 characters) and make each range at least 1 Hz wide",
        );
    }
    let sort = match g("sort") {
        Some(v) => num(Some(v))?.unwrap_or(0.0).trunc(),
        None => was("sort").as_f64().unwrap_or(0.0),
    };
    let preset_antenna = match preset.get("antennaId") {
        Some(v) => num(Some(v))?,
        None => base
            .as_ref()
            .and_then(|x| x["preset"]["antennaId"].as_f64()),
    };
    let preset_power = match preset.get("power") {
        Some(v) => num(Some(v))?,
        None => base.as_ref().and_then(|x| x["preset"]["power"].as_f64()),
    };
    let text_fields = [
        words("maker", 80, "maker"),
        words("model", 80, "model"),
        words("civ", 200, "civ"),
        words("notes", 4000, "notes"),
        words("hardware", 120, "hardware"),
        words("firmware", 200, "firmware"),
        words("firmwareDate", 40, "firmwareDate"),
        words("bootloader", 120, "bootloader"),
        words("serial", 80, "serial"),
        words("cable", 300, "cable"),
        words("serviceNotes", 4000, "serviceNotes"),
    ];
    let [
        maker,
        model,
        civ,
        notes,
        hardware,
        firmware,
        firmware_date,
        bootloader,
        serial,
        cable,
        service_notes,
    ] = text_fields;
    if let Some(a) = preset_antenna
        && c.query_row("SELECT 1 FROM rigs_antennas WHERE id = ?", [a], |_| Ok(()))
            .optional()?
            .is_none()
    {
        return bad(format!("no antenna {}", ns(a)));
    }
    let real = |v: Option<f64>| v.map_or(V::Null, V::Real);
    let t = now();
    let sort = match (&base, g("sort")) {
        (None, None) => c.query_row(
            "SELECT COALESCE(MAX(sort), 0) + 1 AS s FROM rigs_rigs",
            [],
            |r| {
                r.get::<_, f64>(0)
                    .or_else(|_| r.get::<_, i64>(0).map(|n| n as f64))
            },
        )?,
        _ => sort,
    };
    let mut v = vec![
        V::Text(name),
        V::Text(maker),
        V::Text(model),
        V::Text(kind),
        V::Text(bands),
        V::Text(modes),
        real(max_power),
        V::Text(control),
        V::Text(rigctld),
        real(hamlib),
        V::Text(civ),
        V::Text(notes),
        real(channels),
        V::Text(coverage),
        V::Text(profile),
        V::Text(hardware),
        V::Text(firmware),
        V::Text(firmware_date),
        V::Text(bootloader),
        V::Text(serial),
        V::Text(cable),
        V::Text(service_notes),
        V::Real(sort),
        real(preset_antenna),
        real(preset_power),
        V::Text(t.clone()),
    ];
    const RIG_COLS: &str = "name, maker, model, kind, bands, modes, max_power, control, rigctld, hamlib_model, civ, notes, channels, coverage, profile, hardware, firmware, firmware_date, bootloader, serial, cable, service_notes, sort, preset_antenna, preset_power";
    let rid = match id {
        Some(i) => {
            let set: Vec<String> = RIG_COLS.split(", ").map(|c| format!("{c}=?")).collect();
            v.push(V::Real(i));
            c.execute(
                &format!(
                    "UPDATE rigs_rigs SET {}, updated_at=? WHERE id=?",
                    set.join(", ")
                ),
                rusqlite::params_from_iter(v),
            )?;
            i
        }
        None => {
            v.push(V::Text(t));
            let marks = vec!["?"; 27].join(",");
            c.execute(
                &format!(
                    "INSERT INTO rigs_rigs ({RIG_COLS}, created_at, updated_at) VALUES ({marks})"
                ),
                rusqlite::params_from_iter(v),
            )?;
            c.last_insert_rowid() as f64
        }
    };
    if g("active") == Some(&Value::Bool(true)) {
        activate(c, rid)?;
    }
    rigs_json(c, Some(rid))?.pop().ok_or(E::Forward)
}

fn activate(c: &Connection, id: f64) -> R<()> {
    if c.query_row("SELECT 1 FROM rigs_rigs WHERE id = ?", [id], |_| Ok(()))
        .optional()?
        .is_none()
    {
        return Err(E::Missing);
    }
    savepoint(c, || {
        c.execute("UPDATE rigs_rigs SET active = 0 WHERE active = 1", [])?;
        c.execute("UPDATE rigs_rigs SET active = 1 WHERE id = ?", [id])?;
        Ok(())
    })
}

fn named(c: &Connection, sql: &str, name: &str) -> R<Option<f64>> {
    Ok(c.query_row(sql, [name], |r| r.get::<_, i64>(0))
        .optional()?
        .map(|i| i as f64))
}

/// `importInventory`.
fn import_inventory(c: &Connection, body: Value) -> R<Value> {
    let doc = match body {
        Value::Array(a) => object(json!({ "rigs": a })),
        v => object(v),
    };
    let as_list = |what: &str| -> R<Vec<Map<String, Value>>> {
        match doc.get(what) {
            None => Ok(vec![]),
            Some(Value::Array(a)) => Ok(a.iter().cloned().map(object).collect()),
            Some(_) => bad(format!("{what} must be a list")),
        }
    };
    let (ants, rigs_in, mems) = (as_list("antennas")?, as_list("rigs")?, as_list("memories")?);
    if ants.is_empty() && rigs_in.is_empty() && mems.is_empty() {
        return bad("nothing to import: send a list of rigs or { antennas, rigs, memories }");
    }
    savepoint(c, || {
        let mut n = [0u32; 7];
        for a in &ants {
            let hit = named(
                c,
                "SELECT id FROM rigs_antennas WHERE LOWER(name) = LOWER(?)",
                &name_text(a.get("name"), 500)?,
            )?;
            save_antenna(c, a, hit)?;
            n[usize::from(hit.is_some())] += 1;
        }
        for r in &rigs_in {
            let p = object(r.get("preset").cloned().unwrap_or(Value::Null));
            let mut b = r.clone();
            if let Some(Value::String(wanted)) = p.get("antenna")
                && !p.contains_key("antennaId")
            {
                let Some(a) = named(
                    c,
                    "SELECT id FROM rigs_antennas WHERE LOWER(name) = LOWER(?)",
                    jsutil::trim(wanted),
                )?
                else {
                    return bad(format!(
                        "rig {}: no antenna named {wanted}",
                        text(r.get("name"), 500)
                    ));
                };
                let mut preset = p.clone();
                preset.insert("antennaId".into(), json!(a as i64));
                b.insert("preset".into(), Value::Object(preset));
            }
            let hit = named(
                c,
                "SELECT id FROM rigs_rigs WHERE LOWER(name) = LOWER(?)",
                &name_text(r.get("name"), 500)?,
            )?;
            save_rig(c, &b, hit)?;
            n[2 + usize::from(hit.is_some())] += 1;
        }
        for m in &mems {
            let e = memory::fields(m, None)?;
            let hit: Option<(f64, Option<f64>)> = c
                .query_row(
                    "SELECT id, lat FROM rigs_memories WHERE LOWER(name) = LOWER(?) AND freq_hz = ?",
                    params![e.name, e.freq],
                    |r| Ok((r.get::<_, i64>(0)? as f64, r.get(1)?)),
                )
                .optional()?;
            match hit {
                Some((id, None)) if e.lat.is_some() => {
                    c.execute(
                        "UPDATE rigs_memories SET lat = ?, lon = ?, site = ?, updated_at = ? WHERE id = ?",
                        params![e.lat, e.lon, e.site, now(), id],
                    )?;
                    n[6] += 1;
                }
                Some(_) => n[5] += 1,
                None => {
                    insert_memory(c, e)?;
                    n[4] += 1;
                }
            }
        }
        Ok(json!({
            "antennas": { "added": n[0], "updated": n[1] },
            "rigs": { "added": n[2], "updated": n[3] },
            "memories": { "added": n[4], "skipped": n[5], "located": n[6] },
        }))
    })
}

fn id_of(s: &str) -> Option<f64> {
    (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| jsutil::number(s))
}

/// The route a method and path name, among those this server answers.
fn route(method: &Method, path: &str) -> Option<Route> {
    let get = *method == Method::GET || *method == Method::HEAD;
    let post = *method == Method::POST;
    let put = *method == Method::PUT;
    let del = *method == Method::DELETE;
    let rest = path.strip_prefix("/api/rigs")?;
    if rest.is_empty() {
        return get.then_some(Route::Rigs);
    }
    let parts: Vec<&str> = rest.strip_prefix('/')?.split('/').collect();
    let r = match parts.as_slice() {
        ["active"] if get => Route::Active,
        ["antennas"] if get || post => Route::Antennas,
        ["antennas", a] if put || del => Route::Antenna(id_of(a)?),
        ["antennas", a, "sweeps"] if post => Route::AntennaSweeps(id_of(a)?),
        ["sweeps"] if get => Route::Sweeps,
        ["sweeps", s] => match s.strip_suffix(".s1p") {
            Some(s) if get => Route::SweepFile(id_of(s)?),
            None if del => Route::Sweep(id_of(s)?),
            _ => return None,
        },
        ["memories"] if get || post => Route::Memories,
        ["memories.csv"] if get => Route::Csv,
        ["memories", "plan"] if post => Route::Plan,
        ["memories", "import"] if post => Route::Import,
        ["memories", m] if put || del => Route::Memory(id_of(m)?),
        ["memories", m, "radios"] if post => Route::MemoryRadios(id_of(m)?),
        ["memories", m, "vbanks"] if get => Route::MemoryVbanks(id_of(m)?),
        ["memories", m, "radios", r] if put || del => Route::MemoryRadio(id_of(m)?, id_of(r)?),
        ["memories", m, "verified"] if put => Route::Verified(id_of(m)?),
        ["vbanks"] if get => Route::Vbanks,
        ["vbanks", v] if put || del => Route::Vbank(id_of(v)?),
        ["vbanks", v, "order"] if post => Route::VbankOrder(id_of(v)?),
        [r, "vbanks"] if post => Route::RigVbanks(id_of(r)?),
        [r, "vbanks", "seed"] if post => Route::Seed(id_of(r)?),
        [r, "vbanks", "layout"] if post => Route::Layout(id_of(r)?),
        [r] if get => Route::Rig(id_of(r)?),
        _ => return None,
    };
    Some(r)
}

/// A GET of this module.
pub fn is_read(method: &Method, path: &str) -> bool {
    (*method == Method::GET || *method == Method::HEAD) && route(method, path).is_some()
}

/// A request of this module that changes the log.
pub fn is_write(req: &Req) -> bool {
    req.method != Method::GET
        && req.method != Method::HEAD
        && route(&req.method, &req.path).is_some()
}

/// `Number(q.get(k)) || undefined`
fn query_number(q: &[(String, String)], k: &str) -> Option<f64> {
    query_get(q, k)
        .map(|v| jsutil::number(&v))
        .filter(|n| truthy_f(*n))
}

fn answer_read(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    r: Route,
    q: &[(String, String)],
    headers: &mut Vec<(String, String)>,
) -> R<Reply> {
    let ok = |v: Value| Ok(reply(200, &v));
    match r {
        Route::Rigs => ok(Value::Array(rigs_json(c, None)?)),
        Route::Active | Route::Rig(_) => {
            let id = match r {
                Route::Rig(id) => id,
                _ => rows(
                    c,
                    "SELECT id FROM rigs_rigs WHERE active = 1 ORDER BY id LIMIT 1",
                    [],
                    |r| number_of(r, 0),
                )?
                .pop()
                .filter(|i| truthy_f(*i))
                .ok_or(E::Missing)?,
            };
            ok(rigs_json(c, Some(id))?.pop().ok_or(E::Missing)?)
        }
        Route::Antennas => ok(Value::Array(
            antennas(c, None)?
                .iter()
                .map(antenna_json)
                .collect::<R<_>>()?,
        )),
        Route::Sweeps => ok(Value::Array(
            sweeps(c, query_number(q, "antenna"))?
                .into_iter()
                .map(|s| s.1)
                .collect(),
        )),
        Route::SweepFile(id) => {
            let raw = rows(
                c,
                "SELECT raw FROM rigs_sweeps WHERE id = ?",
                params![id],
                |r| string_of(r, 0),
            )?
            .pop()
            .ok_or(E::Missing)?;
            Ok(Reply::text(200, raw, "text/plain"))
        }
        // is there anything at all? (the side list asks; an older server answers with everything, which says it too)
        Route::Memories if query_get(q, "some").as_deref() == Some("1") => {
            let some: bool =
                c.query_row("SELECT EXISTS (SELECT 1 FROM rigs_memories)", [], |r| {
                    r.get(0)
                })?;
            ok(Value::Array(if some { vec![json!({})] } else { vec![] }))
        }
        Route::Memories => ok(Value::Array(
            list_memories(app, c, stations)?
                .iter()
                .map(Listed::json)
                .collect::<R<_>>()?,
        )),
        Route::MemoryVbanks(id) => {
            let name = query_get(q, "name").unwrap_or_default();
            ok(vbanks::choices(app, c, stations, id, &name)?)
        }
        Route::Csv => {
            let rig = query_number(q, "rig");
            let name = match rig {
                Some(rig) => {
                    let name = rigs_json(c, Some(rig))?
                        .pop()
                        .and_then(|v| v["name"].as_str().map(String::from))
                        .unwrap_or_else(|| "radio".into());
                    let mut out = String::new();
                    let mut run = false;
                    for ch in name.chars() {
                        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
                            out.push(ch);
                            run = false;
                        } else {
                            if !run {
                                out.push('-');
                            }
                            run = true;
                        }
                    }
                    out
                }
                None => "w1giv-memories".into(),
            };
            // set before the export, so a refusal carries it too
            headers.push((
                "content-disposition".into(),
                format!("attachment; filename=\"{name}.csv\""),
            ));
            let group = query_get(q, "group").unwrap_or_default();
            Ok(Reply::text(
                200,
                export_chirp(app, c, stations, rig, &group)?,
                "text/csv",
            ))
        }
        Route::Vbanks => ok(Value::Array(
            vbanks::list(c, query_number(q, "rig"))?
                .iter()
                .map(vbanks::Json::json)
                .collect(),
        )),
        _ => Err(E::Forward),
    }
}

/// A read of this module, or None to pass it on.
pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let r = route(&req.method, &req.path)?;
    let a = app.clone();
    let q = req.query.clone();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        if !ready(&c) {
            return None;
        }
        // One snapshot for all the SELECTs of an answer; the connection goes when it is made, and the snapshot with it
        let _snapshot = c.unchecked_transaction().ok()?;
        let mut headers = vec![];
        let mut out = match answer_read(&a, &c, &stations, r, &q, &mut headers) {
            Ok(out) => out,
            // a read can always be asked again of the TypeScript server
            Err(E::Forward | E::Sql(_)) => return None,
            Err(e) => failure(&e),
        };
        out.headers.extend(headers);
        Some(out)
    })
    .await
    .ok()?
}

fn is_json(ct: Option<&str>) -> bool {
    ct.unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
}

/// `JSON.parse`, where this server reads the text as the TypeScript does.
fn json_text(t: &str, message: &str) -> R<Value> {
    match serde_json::from_str::<Value>(t) {
        Ok(v) if unusual(&v) => Err(E::Forward),
        Ok(v) => Ok(v),
        Err(e) => {
            let m = e.to_string();
            // what JavaScript reads and serde does not: huge numbers, deep nesting, lone surrogates
            let surrogate = t.as_bytes().windows(4).any(|w| {
                w[0] == b'\\'
                    && w[1] == b'u'
                    && matches!(w[2], b'd' | b'D')
                    && !matches!(w[3], b'0'..=b'7')
            });
            if m.contains("number out of range") || m.contains("recursion limit") || surrogate {
                Err(E::Forward)
            } else {
                bad(message)
            }
        }
    }
}

/// `c.body()`: the JSON when the client sent JSON, else the text.
fn body_of(ct: Option<&str>, body: &[u8]) -> R<Value> {
    let t = String::from_utf8_lossy(body);
    if is_json(ct) {
        json_text(if t.is_empty() { "null" } else { &t }, "send JSON")
    } else if t.contains('\0') {
        Err(E::Forward)
    } else {
        Ok(Value::String(t.into_owned()))
    }
}

/// `parseJsonBody`.
fn json_body(ct: Option<&str>, body: &[u8]) -> R<Value> {
    match body_of(ct, body)? {
        Value::String(s) => json_text(
            if s.is_empty() { "null" } else { &s },
            "expected a JSON body",
        ),
        v => Ok(v),
    }
}

/// `obj(v)`
fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// A channel as sent: a number, or the radio's own label.
fn channel_arg(c: &Connection, rig: f64, v: Option<&Value>) -> R<Option<f64>> {
    let n = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.is_empty() => return Ok(None),
        Some(v @ Value::Number(_)) => js_number(v),
        Some(v) => {
            let info = rig_fit_info(c, rig)?;
            let s = js_string(v);
            match fit::channel_from_label(&info.fit.profile, &s) {
                Some(n) => n,
                None => return bad(format!("{s} is not one of the radio's channels")),
            }
        }
    };
    // a number past what can be stored is refused where the channel is checked
    Ok(Some(n))
}

struct Write {
    route: Route,
    method: Method,
    query: Vec<(String, String)>,
    ct: Option<String>,
    body: Vec<u8>,
}

/// The body of a write, read before any transaction.
enum Input {
    None,
    Json(Value),
    Text(String),
}

fn input(w: &Write) -> R<Input> {
    let ct = w.ct.as_deref();
    Ok(match w.route {
        _ if w.method == Method::DELETE => Input::None,
        Route::Seed(_) | Route::Activate(_) => Input::None,
        Route::AntennaSweeps(_) | Route::Import => {
            let key = if w.route == Route::Import {
                ("csv", 5_000_000)
            } else {
                ("s1p", 2_000_000)
            };
            Input::Text(match body_of(ct, &w.body)? {
                Value::String(s) if s.contains('\0') => return Err(E::Forward),
                Value::String(s) => s,
                v => text(object(v).get(key.0), key.1),
            })
        }
        _ => Input::Json(json_body(ct, &w.body)?),
    })
}

fn run(app: &AppState, c: &Connection, stations: &[Station], w: &Write, input: Input) -> R<Value> {
    let (json, body) = match input {
        Input::Json(v) => (v, String::new()),
        Input::Text(t) => (Value::Null, t),
        Input::None => (Value::Null, String::new()),
    };
    let whole = if w.route == Route::RigImport {
        json.clone()
    } else {
        Value::Null
    };
    let b = object(json);
    let q = &w.query;
    // a query value with NUL would be cut where node:sqlite reads it
    if q.iter().any(|(_, v)| v.contains('\0')) {
        return Err(E::Forward);
    }
    let del = w.method == Method::DELETE;
    let required_rig = || match num(b.get("rig"))? {
        Some(r) => Ok(r),
        None => bad("rig is required"),
    };
    let name =
        || -> R<Option<String>> { Ok(b.get("name").map(|v| name_text(Some(v), 64)).transpose()?) };
    match w.route {
        Route::RigAdd => save_rig(c, &b, None),
        Route::RigPut(id) => save_rig(c, &b, Some(id)),
        Route::RigDelete(id) => delete(c, "DELETE FROM rigs_rigs WHERE id = ?", id),
        Route::Activate(id) => {
            activate(c, id)?;
            rigs_json(c, Some(id))?.pop().ok_or(E::Forward)
        }
        Route::RigImport => import_inventory(c, whole),
        Route::Antennas => save_antenna(c, &b, None),
        Route::Antenna(id) if del => delete(c, "DELETE FROM rigs_antennas WHERE id = ?", id),
        Route::Antenna(id) => save_antenna(c, &b, Some(id)),
        Route::AntennaSweeps(id) => add_sweep(c, id, &body, q),
        Route::Sweep(id) => delete(c, "DELETE FROM rigs_sweeps WHERE id = ?", id),
        Route::Memories => save_memory(app, c, stations, &b, None),
        Route::Memory(id) if del => delete(c, "DELETE FROM rigs_memories WHERE id = ?", id),
        Route::Memory(id) => save_memory(app, c, stations, &b, Some(id)),
        Route::MemoryRadios(id) => {
            let rig = required_rig()?;
            let vbank = b
                .get("vbank")
                .filter(|v| !(v.is_null() || v.as_str() == Some("")));
            if let Some(v) = vbank {
                return vbanks::assign_to(
                    app,
                    c,
                    stations,
                    id,
                    rig,
                    &text(Some(v), 40),
                    b.get("makeRoom") == Some(&Value::Bool(true)),
                    With {
                        name: name()?,
                        settings: b.get("settings"),
                        read: None,
                    },
                );
            }
            let ch = channel_arg(c, rig, b.get("channel"))?;
            assign(
                c,
                id,
                rig,
                ch,
                With {
                    name: name()?,
                    settings: b.get("settings"),
                    read: None,
                },
            )?;
            slot_json(app, c, stations, id, rig)
        }
        Route::MemoryRadio(id, rig) if del => {
            c.execute(
                "DELETE FROM rigs_memory_slots WHERE memory_id = ? AND rig_id = ?",
                params![id, rig],
            )?;
            Ok(json!({ "ok": true }))
        }
        Route::MemoryRadio(id, rig) => {
            if c.query_row(
                "SELECT 1 FROM rigs_memory_slots WHERE memory_id = ? AND rig_id = ?",
                params![id, rig],
                |_| Ok(()),
            )
            .optional()?
            .is_none()
            {
                return Err(E::Missing);
            }
            let ch = channel_arg(c, rig, b.get("channel"))?;
            assign(
                c,
                id,
                rig,
                ch,
                With {
                    name: name()?,
                    settings: b.get("settings"),
                    read: None,
                },
            )?;
            slot_json(app, c, stations, id, rig)
        }
        Route::Verified(id) => set_verified(app, c, stations, id, &b),
        Route::Plan => {
            let rig = required_rig()?;
            plan_group(app, c, stations, rig, &text(b.get("group"), 60))
        }
        Route::Import => {
            let rig = match query_get(q, "rig").filter(|r| !r.is_empty()) {
                Some(raw) => {
                    let n = jsutil::number(&raw);
                    if n.is_nan() || n <= 0.0 {
                        return bad(format!("no rig {raw}"));
                    }
                    Some(n)
                }
                None => None,
            };
            import_chirp(c, &body, &query_get(q, "group").unwrap_or_default(), rig)
        }
        Route::Vbank(id) if del => vbanks::delete(c, id),
        Route::Vbank(id) => vbanks::save(c, &b, None, Some(id)).map(|v| v.json()),
        Route::VbankOrder(id) => vbanks::reorder(c, id, b.get("ids")),
        Route::RigVbanks(rig) => vbanks::save(c, &b, Some(rig), None).map(|v| v.json()),
        Route::Seed(rig) => vbanks::seed(c, rig),
        Route::Layout(rig) => vbanks::layout(
            c,
            rig,
            b.get("spare").map(js_number),
            b.get("apply") == Some(&Value::Bool(true)),
        ),
        _ => Err(E::Forward),
    }
}

/// How a write ended.
enum Done {
    Reply(Reply),
    Forward,
}

fn budget(app: &AppState) -> std::time::Duration {
    app.settings
        .var("W1GIV_WRITE_BUDGET_MS")
        .and_then(|v| v.parse().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or(std::time::Duration::from_secs(30))
}

async fn carry_out(app: &Arc<AppState>, w: Write) -> Done {
    let started = std::time::Instant::now();
    let budget = budget(app);
    let Ok(_held) = tokio::time::timeout(budget, super::write::WRITE_LOCK.lock()).await else {
        return Done::Reply(error(503, BUSY));
    };
    let a = app.clone();
    tokio::task::spawn_blocking(move || -> Done {
        let Some(stations) = a.stations() else {
            return Done::Forward;
        };
        let Some(c) = a.db.open_write() else {
            return Done::Forward;
        };
        if !ready(&c) {
            return Done::Forward;
        }
        let input = match input(&w) {
            Ok(i) => i,
            Err(E::Forward) => return Done::Forward,
            Err(e) => return Done::Reply(failure(&e)),
        };
        let _ = c.busy_timeout(
            budget
                .saturating_sub(started.elapsed())
                .max(std::time::Duration::from_millis(1)),
        );
        if let Err(e) = c.execute_batch("BEGIN IMMEDIATE") {
            return Done::Reply(failure(&E::Sql(e)));
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&a, &c, &stations, &w, input)
        }));
        let rollback = || {
            let _ = c.execute_batch("ROLLBACK");
        };
        match r {
            Ok(Err(E::Forward)) => {
                rollback();
                Done::Forward
            }
            Ok(r) => {
                if let Err(e) = c.execute_batch("COMMIT") {
                    rollback();
                    return Done::Reply(failure(&E::Sql(e)));
                }
                Done::Reply(match r {
                    Ok(v) => reply(200, &v),
                    Err(e) => failure(&e),
                })
            }
            Err(_) => {
                rollback();
                eprintln!("rigs write {} panicked", w.method);
                Done::Reply(error(500, FAILED))
            }
        }
    })
    .await
    .unwrap_or_else(|_| Done::Reply(error(500, FAILED)))
}

/// A write of this module, from the request as it came (the guard has passed it): its body read, then answered or passed on unchanged.
pub async fn serve_write(app: &Arc<AppState>, req: Request<Body>, r: Req) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    let too_big = || {
        let mut res = finish(&asked, error(413, "body too large"));
        res.headers_mut()
            .insert("connection", axum::http::HeaderValue::from_static("close"));
        res
    };
    let declared = req
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > super::write::MAX_BODY) {
        return too_big();
    }
    let ct = req
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let radio = || {
        crate::owns::configured(app, "radio")
            .then(|| radio_write(&r.method, &r.path))
            .flatten()
    };
    let Some(route) = route(&r.method, &r.path).or_else(radio) else {
        return app.proxy.forward(req).await;
    };
    let (parts, body) = req.into_parts();
    let (bytes, held) = match crate::serving::read_write_body(app, &parts.headers, body).await {
        Ok(x) => x,
        Err(refused) => return *refused,
    };
    let w = Write {
        route,
        method: r.method,
        query: r.query,
        ct,
        body: bytes.clone(),
    };
    // on its own task: a write that was accepted is carried out, and counted, though its sender goes away
    let a = app.clone();
    let written = tokio::spawn(async move { (carry_out(&a, w).await, held) }).await;
    let Ok((done, _held)) = written else {
        return finish(&asked, error(500, "the request could not be carried out"));
    };
    match done {
        Done::Reply(reply) => finish(&asked, reply),
        Done::Forward => {
            app.proxy
                .forward(Request::from_parts(parts, Body::from(bytes)))
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stays_with_the_typescript_server() {
        for (m, p) in [
            (Method::GET, "/api/rigs/1/state"),
            (Method::GET, "/api/rigs/active/state"),
            (Method::GET, "/api/rigs/stream"),
            (Method::GET, "/api/rigs/1/stream"),
            (Method::POST, "/api/rigs"),
            (Method::PUT, "/api/rigs/1"),
            (Method::DELETE, "/api/rigs/1"),
            (Method::POST, "/api/rigs/1/activate"),
            (Method::POST, "/api/rigs/1/set"),
            (Method::POST, "/api/rigs/active/memory"),
            (Method::POST, "/api/rigs/1/morse"),
            (Method::POST, "/api/rigs/import"),
        ] {
            assert_eq!(route(&m, p), None, "{m} {p}");
        }
        assert_eq!(route(&Method::GET, "/api/rigs/7"), Some(Route::Rig(7.0)));
        assert_eq!(
            route(&Method::DELETE, "/api/rigs/memories/2/radios/3"),
            Some(Route::MemoryRadio(2.0, 3.0))
        );
    }
}
