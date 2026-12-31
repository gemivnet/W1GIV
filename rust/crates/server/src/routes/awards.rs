//! /api/awards, /api/awards/detail, /api/awards/place, /api/awards/missing, /api/grids, /api/maps and /api/dxcc: read
//! from the log with the ported award rules (`w1giv_core::awards`, `maps`, `dxcc`).
//!
//! Left to the TypeScript server without the unit `spots`: /api/awards/detail for the live station (its answer lists
//! the spots that would fill the square, kept in that server's memory). /api/maps with a heard layer brings `heard_daily` up to date first
//! (`crate::heard`).

use super::Req;
use crate::db::{self, has_table, parse_record, query_get};
use crate::respond::Reply;
use crate::state::AppState;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use w1giv_core::awards::{self, AwardContacts, AwardKind, AwardRow, Hint, Place, Via, via_of};
use w1giv_core::config::Station;
use w1giv_core::dxcc::Cty;
use w1giv_core::jsutil::{self, Num, locale_compare};
use w1giv_core::maps::{Kind, Shapes, home_call, place_contact, place_heard};

pub(crate) fn award_rows(c: &Connection) -> rusqlite::Result<Vec<AwardRow>> {
    let mut st = c.prepare(
        "SELECT q.id, q.station, q.call, q.band, q.mode, q.mode_group, q.ts, q.lotw_qsl, (q.qrz_confirmed_at IS NOT NULL OR q.qrz_status = 'confirmed') qrz_qsl, q.fields, q.defaults,
           CASE WHEN q.lotw_qsl = 1 THEN (SELECT l.fields FROM lotw_records l WHERE l.qso_id = q.id AND l.qsl_rcvd = 'Y' ORDER BY l.seen_at DESC LIMIT 1) END qslf
         FROM qsos q",
    )?;
    let t = |r: &rusqlite::Row, i: usize| r.get_ref(i).map(db::text).map(|v| v.unwrap_or_default());
    let rows = st.query_map([], |r| {
        Ok(AwardRow {
            id: r.get(0)?,
            station: t(r, 1)?,
            call: t(r, 2)?,
            band: t(r, 3)?,
            mode: t(r, 4)?,
            mode_group: t(r, 5)?,
            ts: t(r, 6)?,
            lotw_qsl: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
            qrz_qsl: r.get::<_, Option<i64>>(8)?.unwrap_or(0) == 1,
            fields: parse_record(&t(r, 9)?).map_err(corrupt)?,
            defaults: parse_record(&t(r, 10)?).map_err(corrupt)?,
            qslf: r
                .get_ref(11)
                .map(db::text)?
                .map(|s| parse_record(&s))
                .transpose()
                .map_err(corrupt)?,
        })
    })?;
    rows.collect()
}

fn corrupt(e: db::CorruptJson) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(e))
}

/// None when a cached lookup is text this server does not read and TypeScript may: the request is forwarded.
pub(crate) fn places(c: &Connection) -> Option<HashMap<String, Place>> {
    if !has_table(c, "lookup_cache") {
        return Some(HashMap::new());
    }
    let Ok(mut st) =
        c.prepare("SELECT call, data FROM lookup_cache WHERE found = 1 AND data IS NOT NULL")
    else {
        return Some(HashMap::new());
    };
    let rows: Vec<(String, String)> = st
        .query_map([], |r| {
            Ok((
                r.get_ref(0).map(db::text)?.unwrap_or_default(),
                r.get_ref(1).map(db::text)?.unwrap_or_default(),
            ))
        })
        .map(|it| it.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    let readable = |d: &String| serde_json::from_str::<serde::de::IgnoredAny>(d).is_ok();
    let whole = |d: &String| {
        !d.contains("\\ud") || w1giv_core::jsutil::from_js::<serde_json::Value>(d).is_ok()
    };
    (rows.iter().all(|(_, d)| !readable(d) || whole(d))).then(|| awards::build_places(&rows))
}

struct Ctx {
    stations: Vec<Station>,
    rows: Vec<AwardRow>,
    cty: Arc<Cty>,
    places: Arc<HashMap<String, Place>>,
    today: String,
    conn: Connection,
}

impl Ctx {
    fn new(a: &AppState) -> Option<Ctx> {
        let stations = a.stations()?;
        let conn = a.db.ready()?;
        let rows = award_rows(&conn).ok()?;
        let cty = a.cty(&conn);
        // parsing every kept lookup took most of an answer: read again only when one was added
        let places = crate::spots::cached_places(a, &conn)?;
        Some(Ctx {
            stations,
            rows,
            cty,
            places,
            today: a.today(),
            conn,
        })
    }
    fn contacts(&self, station: Option<&str>, via: Via) -> AwardContacts {
        awards::award_contacts(
            &self.rows,
            &self.stations,
            station,
            via,
            Some(&self.cty),
            &self.places,
            &self.today,
        )
    }
}

/// `awardsNow`: the live station's DXCC entities and states worked, and confirmed on both LoTW and QRZ, for the band
/// activity flags of the WSJT-X page.
pub(crate) fn live_sets(a: &AppState) -> Option<Value> {
    let ctx = Ctx::new(a)?;
    let id = w1giv_core::stations::live_station(&ctx.stations, &ctx.today).map(|s| s.id.clone());
    let of = |via| awards::awards(&ctx.contacts(id.as_deref(), via), Some(&ctx.cty));
    let (lotw, qrz) = (of(Via::Lotw), of(Via::Qrz));
    let set = |list: &str, key: &str, part: &str| {
        let confirmed = |v: &Value| -> Vec<Value> {
            v[part][list]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| e["confirmed"] == true)
                .map(|e| e[key].clone())
                .collect()
        };
        let both = confirmed(&qrz);
        let worked: Vec<Value> = lotw[part][list]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| e[key].clone())
            .collect();
        let done: Vec<Value> = confirmed(&lotw)
            .into_iter()
            .filter(|x| both.contains(x))
            .collect();
        json!({ "worked": worked, "confirmed": done })
    };
    Some(json!({
        "dxcc": set("entities", "dxcc", "dxcc"),
        "states": set("states", "state", "was"),
    }))
}

fn opt(q: &[(String, String)], k: &str) -> Option<String> {
    query_get(q, k).filter(|v| !v.is_empty())
}

pub async fn awards_routes(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let (path, q) = (req.path.clone(), req.query.clone());
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let ctx = Ctx::new(&a)?;
        let station = opt(&q, "station");
        match path.as_str() {
            "/api/awards" => {
                let via = via_of(query_get(&q, "via").as_deref());
                let ac = ctx.contacts(station.as_deref(), via);
                Some(Reply::json(200, &awards::awards(&ac, Some(&ctx.cty))))
            }
            "/api/awards/missing" => {
                let ac = ctx.contacts(station.as_deref(), Via::Lotw);
                Some(Reply::json(
                    200,
                    &awards::award_missing(&ac, Some(&ctx.cty)),
                ))
            }
            "/api/awards/place" => {
                let call = jsutil::trim(&query_get(&q, "call").unwrap_or_default()).to_uppercase();
                if call.is_empty() {
                    return Some(Reply::json(400, &json!({ "error": "send call" })));
                }
                let grid = query_get(&q, "grid");
                let w = awards::state_of(
                    Some(&ctx.cty),
                    &ctx.places,
                    &call,
                    &Hint {
                        dxcc: None,
                        location: None,
                        grid: grid.as_deref(),
                    },
                );
                Some(Reply::json(200, &w.to_json()))
            }
            "/api/awards/detail" => {
                let kind = match query_get(&q, "kind").as_deref() {
                    Some("dxcc") => AwardKind::Dxcc,
                    Some("state") => AwardKind::State,
                    Some("zone") => AwardKind::Zone,
                    Some("grid") => AwardKind::Grid,
                    _ => {
                        return Some(Reply::json(
                            400,
                            &json!({ "error": "send kind (dxcc, state, zone or grid) and key" }),
                        ));
                    }
                };
                let key = query_get(&q, "key").unwrap_or_default();
                if key.is_empty() {
                    return Some(Reply::json(
                        400,
                        &json!({ "error": "send kind (dxcc, state, zone or grid) and key" }),
                    ));
                }
                let via = via_of(query_get(&q, "via").as_deref());
                let live = awards::award_scope(&ctx.stations, None, &ctx.today).0;
                let ac = ctx.contacts(station.as_deref(), via);
                let is_live = ac.home == live;
                let band = opt(&q, "band");
                // the live station's answer carries the spots, which are here only with the unit `spots`
                let on_air = match is_live {
                    false => vec![],
                    true if crate::owns::owns(&a, "spots") => {
                        super::spots::with_spots(&a, &ctx.conn, |list, worked, look| {
                            w1giv_core::spots::spots_filling(
                                list,
                                worked,
                                look,
                                query_get(&q, "kind").as_deref().unwrap_or(""),
                                &key,
                                band.as_deref(),
                            )
                        })?
                    }
                    true => return None,
                };
                let behind = awards::award_behind(&ac, kind, &key, band.as_deref());
                let kind_s = query_get(&q, "kind").unwrap_or_default();
                let mut m = Map::new();
                m.insert("kind".into(), json!(kind_s));
                m.insert("key".into(), json!(key));
                for (k, v) in behind.as_object()? {
                    m.insert(k.clone(), v.clone());
                }
                m.insert("live".into(), json!(is_live));
                m.insert("spots".into(), Value::Array(on_air));
                Some(Reply::json(200, &Value::Object(m)))
            }
            "/api/grids" => grids(&ctx, station.as_deref()),
            "/api/maps" => maps(&a, &ctx, &q),
            _ => None,
        }
    })
    .await
    .ok()?
}

/// `gridContacts`: the contacts a grid count uses; station "all" takes every one in the log.
fn grid_contacts(ctx: &Ctx, station: Option<&str>) -> Vec<awards::AwardContact> {
    if station != Some("all") {
        return ctx
            .contacts(station, Via::Both)
            .contacts
            .into_iter()
            .filter(|c| c.use_vucc)
            .collect();
    }
    all_own(ctx)
}

fn all_own(ctx: &Ctx) -> Vec<awards::AwardContact> {
    let mut seen: indexmap::IndexMap<i64, awards::AwardContact> = indexmap::IndexMap::new();
    let ids: Vec<Option<&str>> = std::iter::once(None)
        .chain(ctx.stations.iter().map(|s| Some(s.id.as_str())))
        .collect();
    for s in ids {
        for c in ctx.contacts(s, Via::Both).contacts {
            if c.own {
                seen.insert(c.id, c);
            }
        }
    }
    seen.into_values().collect()
}

fn grids(ctx: &Ctx, station: Option<&str>) -> Option<Reply> {
    let contacts = grid_contacts(ctx, station);
    let mut sorted: Vec<&awards::AwardContact> = contacts.iter().collect();
    sorted.sort_by(|a, b| locale_compare(&b.ts, &a.ts));
    let mut by: indexmap::IndexMap<String, (bool, Vec<Value>)> = indexmap::IndexMap::new();
    for c in sorted {
        let Some(g) = &c.grid else { continue };
        let e = by.entry(g.clone()).or_insert((false, vec![]));
        e.0 |= c.qsl;
        e.1.push(json!({ "id": c.id, "call": c.call, "band": c.band.to_uppercase(), "mode": c.mode, "at": c.ts, "confirmed": c.qsl }));
    }
    let home = ctx
        .contacts(
            if station == Some("all") {
                None
            } else {
                station
            },
            Via::Lotw,
        )
        .home;
    let home_grid = home
        .and_then(|h| ctx.stations.iter().find(|s| s.id == h))
        .map(|s| s.grid.chars().take(4).collect::<String>().to_uppercase());
    let grids: Vec<Value> = by
        .into_iter()
        .map(|(g, (c, l))| json!({ "grid": g, "confirmed": c, "contacts": l }))
        .collect();
    Some(Reply::json(
        200,
        &json!({ "home": home_grid, "grids": grids, "total": contacts.len(), "noGrid": contacts.iter().filter(|c| c.grid.is_none()).count() }),
    ))
}

const JS_PROTO: [&str; 12] = [
    "constructor",
    "toString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

fn maps(a: &AppState, ctx: &Ctx, q: &[(String, String)]) -> Option<Reply> {
    let kind_s = opt(q, "kind").unwrap_or_else(|| "grid".into());
    let Some(kind) = Kind::parse(&kind_s) else {
        return Some(Reply::json(
            400,
            &json!({ "error": "kind is one of grid, dxcc, cq, itu, state" }),
        ));
    };
    let station = opt(q, "station");
    let heard: Vec<String> = opt(q, "heard")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let srcs: Vec<&String> = if station.is_none() {
        heard.iter().filter(|s| *s == "rx" || *s == "tx").collect()
    } else {
        vec![]
    };
    // a heard layer writes `heard_daily` first: whatever would forward the request is found before that
    let writer = if srcs.is_empty() {
        None
    } else {
        let c = a.db.open_write()?;
        if !has_table(&c, "heard_daily") {
            return None;
        }
        let from = crate::heard::start_day(&c)?;
        Some((c, from))
    };
    let shapes: Arc<Shapes> = a.shapes()?;
    if !has_table(&ctx.conn, "clublog_qsos") {
        return None;
    }
    // via: 'all' and 'clublog' are the map's own; otherwise the Awards page's word, 'both' by default
    let via_q = query_get(q, "via").filter(|v| !v.is_empty());
    let via_s = match via_q.as_deref() {
        Some("all") => "all",
        Some("clublog") => "clublog",
        v => match via_of(Some(v.unwrap_or("both"))) {
            Via::Lotw => "lotw",
            Via::Qrz => "qrz",
            Via::Both => "both",
        },
    };
    let span = opt(q, "span")
        .filter(|s| {
            ["1d", "7d", "90d", "all"].contains(&s.as_str()) || JS_PROTO.contains(&s.as_str())
        })
        .unwrap_or_else(|| "7d".into());
    let cty = &ctx.cty;
    let mut contacts = if kind == Kind::Grid {
        grid_contacts(ctx, station.as_deref())
    } else if station.as_deref() != Some("all") {
        ctx.contacts(station.as_deref(), Via::Both).contacts
    } else {
        all_own(ctx)
    };
    let matched: std::collections::HashSet<i64> = {
        let mut st = ctx
            .conn
            .prepare("SELECT qso_id FROM clublog_qsos WHERE matched_at IS NOT NULL")
            .ok()?;
        st.query_map([], |r| r.get::<_, i64>(0))
            .ok()?
            .filter_map(|x| x.ok())
            .collect()
    };
    contacts.sort_by(|a, b| locale_compare(&b.ts, &a.ts));
    let counts = |c: &awards::AwardContact| match kind {
        Kind::Grid => true,
        Kind::Dxcc => c.use_dxcc,
        Kind::State => {
            c.use_was
                && (awards::US_ENTITIES.contains(&c.dxcc.as_deref().unwrap_or(""))
                    || c.dxcc.as_deref() == Some("1"))
        }
        _ => c.use_waz,
    };
    let mut regions: indexmap::IndexMap<String, Vec<Value>> = indexmap::IndexMap::new();
    let (mut unplaced, mut total) = (0, 0);
    for c in &contacts {
        if !counts(c) {
            continue;
        }
        total += 1;
        let Some((id, p_conf)) = place_contact(kind, c, Some(cty), &shapes) else {
            unplaced += 1;
            continue;
        };
        let by = |who_lotw: bool| {
            let mut m = c.clone();
            m.qsl = if who_lotw { c.lotw } else { c.qrz };
            m.zone_qsl = c.zone_qsl && m.qsl;
            place_contact(kind, &m, Some(cty), &shapes).is_some_and(|p| p.1)
        };
        let lotw = p_conf && by(true);
        let qrz = p_conf && by(false);
        let clublog = matched.contains(&c.id) && {
            let mut m = c.clone();
            m.qsl = true;
            m.zone_qsl = true;
            place_contact(kind, &m, Some(cty), &shapes).is_some_and(|p| p.1)
        };
        let confirmed = match via_s {
            "lotw" => lotw,
            "qrz" => qrz,
            "all" => lotw && qrz,
            "clublog" => clublog,
            _ => p_conf,
        };
        regions.entry(id).or_default().push(json!({ "id": c.id, "call": c.call, "band": c.band.to_uppercase(), "mode": c.mode, "at": c.ts, "confirmed": confirmed, "lotw": lotw, "qrz": qrz, "clublog": clublog }));
    }
    let mut heard_by: HashMap<String, Map<String, Value>> = HashMap::new();
    if let Some((mut c, from)) = writer {
        let now = now_ms();
        let due = {
            let mut t = a.heard_refreshed.lock().unwrap();
            let due = now - *t >= 60_000;
            if due {
                *t = now;
            }
            due
        };
        // past this point the answer is this server's: nothing is forwarded after a write
        if due && let Err(e) = crate::heard::refresh(&mut c, from, now) {
            return Some(heard_failed(&e));
        }
        let since = match span.as_str() {
            "1d" => now - 86_400_000,
            "7d" => now - 7 * 86_400_000,
            "90d" => now - 90 * 86_400_000,
            _ => 0,
        };
        let band = opt(q, "band").map(|b| b.to_uppercase());
        let found = heard_layers(ctx, &shapes, kind, &srcs, since, band.as_deref());
        match found {
            Ok(layers) => {
                for (src, id, v) in layers {
                    regions.entry(id.clone()).or_default();
                    heard_by.entry(id).or_default().insert(src, v);
                }
            }
            Err(e) => return Some(heard_failed(&e)),
        }
    }
    // names, and where a DXCC entity too small for an outline is drawn as a dot
    let mut names: Vec<(String, String)> = vec![];
    let mut at: HashMap<String, (f64, f64)> = HashMap::new();
    if kind == Kind::Dxcc {
        let mut seen = std::collections::HashSet::new();
        for e in cty.entities.iter().filter(|e| !e.wae) {
            if seen.insert(e.dxcc.to_bits()) {
                names.push((jsutil::number_to_string(e.dxcc), e.name.clone()));
                at.insert(jsutil::number_to_string(e.dxcc), (e.lon, e.lat));
            }
        }
        // object keys that are integers list in ascending order
        names.sort_by(|a, b| {
            jsutil::number(&a.0)
                .partial_cmp(&jsutil::number(&b.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    if kind == Kind::State {
        names = w1giv_core::maps::state_names();
    }
    let mut names_obj = Map::new();
    for (k, v) in names {
        names_obj.insert(k, json!(v));
    }
    let regions_json: Vec<Value> = regions
        .into_iter()
        .map(|(id, contacts)| {
            let mut m = Map::new();
            let dot = (kind == Kind::Dxcc).then(|| at.get(&id)).flatten().copied();
            let heard = heard_by.remove(&id).unwrap_or_default();
            m.insert("id".into(), json!(id));
            m.insert("contacts".into(), Value::Array(contacts));
            m.insert("heard".into(), Value::Object(heard));
            if let Some((lon, lat)) = dot {
                m.insert("at".into(), json!([Num(lon), Num(lat)]));
            }
            Value::Object(m)
        })
        .collect();
    let home = home_of(ctx, &shapes, kind, station.as_deref());
    Some(Reply::json(
        200,
        &json!({ "kind": kind_s, "home": home, "regions": regions_json, "names": Value::Object(names_obj), "unplaced": unplaced, "total": total, "heard": srcs, "span": span }),
    ))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn heard_failed(e: &rusqlite::Error) -> Reply {
    let m = e.to_string();
    if m.contains("database is locked") || m.contains("database table is locked") {
        let busy = "the log is in use by another program; try again in a moment";
        Reply::json(503, &json!({ "error": busy }))
    } else {
        Reply::json(500, &json!({ "error": m }))
    }
}

/// Calls shown per region (the most recently heard); `n` counts them all.
const CALLS_SHOWN: usize = 12;

struct HeardCall {
    call: String,
    bands: Vec<String>,
    last: f64,
    best: Option<f64>,
    n: f64,
    grid: String,
    grid_at: f64,
}

/// Every call heard since a moment from one source, in the order first seen (`heardCalls`).
fn heard_calls(
    c: &Connection,
    src: &str,
    since: i64,
    band: Option<&str>,
) -> rusqlite::Result<indexmap::IndexMap<String, HeardCall>> {
    let mut m: indexmap::IndexMap<String, HeardCall> = indexmap::IndexMap::new();
    let sql = format!(
        "SELECT band, call, grid, n, best, last FROM heard_daily WHERE src = ? AND last >= ?{}",
        if band.is_some() { " AND band = ?" } else { "" }
    );
    let mut args: Vec<rusqlite::types::Value> = vec![src.to_string().into(), since.into()];
    args.extend(band.map(|b| b.to_string().into()));
    let mut st = c.prepare(&sql)?;
    let mut rows = st.query(rusqlite::params_from_iter(args))?;
    let t = |r: &rusqlite::Row, i: usize| -> rusqlite::Result<String> {
        Ok(db::text(r.get_ref(i)?).unwrap_or_default())
    };
    while let Some(r) = rows.next()? {
        let (band, call, grid) = (t(r, 0)?, t(r, 1)?, t(r, 2)?);
        let n: f64 = r.get::<_, Option<f64>>(3)?.unwrap_or(0.0);
        let best: Option<f64> = r.get(4)?;
        let last: f64 = r.get::<_, Option<f64>>(5)?.unwrap_or(0.0);
        let h = m.entry(call.clone()).or_insert_with(|| HeardCall {
            call,
            bands: vec![],
            last: 0.0,
            best: None,
            n: 0.0,
            grid: String::new(),
            grid_at: 0.0,
        });
        if !h.bands.contains(&band) {
            h.bands.push(band);
        }
        h.n += n;
        h.last = h.last.max(last);
        if let Some(b) = best {
            h.best = Some(h.best.map_or(b, |x| x.max(b)));
        }
        if !grid.is_empty() && last >= h.grid_at {
            h.grid = grid;
            h.grid_at = last;
        }
    }
    Ok(m)
}

/// The heard layers: (source, region, `{n, calls}`), regions in the order first met.
fn heard_layers(
    ctx: &Ctx,
    shapes: &Shapes,
    kind: Kind,
    srcs: &[&String],
    since: i64,
    band: Option<&str>,
) -> rusqlite::Result<Vec<(String, String, Value)>> {
    let mut out = vec![];
    let mut done: Vec<&str> = vec![];
    for src in srcs {
        if done.contains(&src.as_str()) {
            continue;
        }
        done.push(src);
        let calls = heard_calls(&ctx.conn, src, since, band)?;
        // a call heard without a grid that day: the grid it sent on another day, else the lookup's
        let mut other = ctx.conn.prepare(
            "SELECT grid FROM heard_daily WHERE call = ? AND grid <> '' ORDER BY last DESC LIMIT 1",
        )?;
        let mut per: indexmap::IndexMap<String, Vec<HeardCall>> = indexmap::IndexMap::new();
        for h in calls.into_values() {
            let grid = if !h.grid.is_empty() {
                h.grid.clone()
            } else if kind == Kind::Dxcc {
                String::new()
            } else {
                let mut rows = other.query([&h.call])?;
                match rows.next()? {
                    Some(r) => db::text(r.get_ref(0)?).unwrap_or_default(),
                    None => ctx
                        .places
                        .get(&home_call(&h.call))
                        .and_then(|p| p.grid.clone())
                        .unwrap_or_default(),
                }
            };
            let id = place_heard(kind, &h.call, &grid, Some(&ctx.cty), &ctx.places, shapes);
            if let Some(id) = id.filter(|i| !i.is_empty()) {
                per.entry(id).or_default().push(h);
            }
        }
        for (id, mut list) in per {
            let n = list.len();
            list.sort_by(|a, b| {
                b.last
                    .partial_cmp(&a.last)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let calls: Vec<Value> = list
                .iter()
                .take(CALLS_SHOWN)
                .map(|h| json!({ "call": h.call, "bands": h.bands, "last": Num(h.last), "best": h.best.map(Num), "n": Num(h.n) }))
                .collect();
            out.push((src.to_string(), id, json!({ "n": n, "calls": calls })));
        }
    }
    Ok(out)
}

/// The station's own region on this map: from its profile, else its grid.
fn home_of(ctx: &Ctx, shapes: &Shapes, kind: Kind, station: Option<&str>) -> Option<String> {
    let want = match station {
        Some(s) if s != "all" => Some(s.to_string()),
        _ => awards::award_scope(&ctx.stations, None, &ctx.today).0,
    };
    let live = ctx.stations.iter().find(|s| Some(&s.id) == want.as_ref())?;
    let g = live.grid.to_uppercase();
    let truthy = |n: Num| n.0 != 0.0 && !n.0.is_nan();
    match kind {
        Kind::Grid => Some(g.chars().take(4).collect::<String>()).filter(|s| !s.is_empty()),
        Kind::Dxcc => truthy(live.dxcc).then(|| jsutil::number_to_string(live.dxcc.0)),
        Kind::Cq => match live.cq_zone {
            Some(z) if truthy(z) => Some(jsutil::number_to_string(z.0)),
            _ => (!g.is_empty())
                .then(|| shapes.grid_region(Kind::Cq, &g))
                .flatten(),
        },
        Kind::Itu => match live.itu_zone {
            Some(z) if truthy(z) => Some(jsutil::number_to_string(z.0)),
            _ => (!g.is_empty())
                .then(|| shapes.grid_region(Kind::Itu, &g))
                .flatten(),
        },
        Kind::State => match awards::us_state(live.state.as_deref()) {
            Some(st) => Some(format!("US-{st}")),
            None => (!g.is_empty())
                .then(|| shapes.grid_region(Kind::State, &g))
                .flatten(),
        },
    }
}

/// /api/dxcc and /api/dxcc/:call.
pub async fn dxcc(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let path = req.path.clone();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let c = a.db.ready()?;
        let cty = a.cty(&c);
        let row = if has_table(&c, "dxcc_cty") {
            c.query_row("SELECT url, fetched_at, checked_at FROM dxcc_cty WHERE id = 1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).ok()
        } else {
            None
        };
        let info = match &row {
            Some((url, f, ch)) => json!({ "source": "cty.csv", "url": url, "fetchedAt": f, "checkedAt": ch, "entities": cty.size() }),
            None => json!({ "source": "built-in", "entities": cty.size() }),
        };
        if path == "/api/dxcc" {
            return Some(Reply::json(200, &info));
        }
        let decoded = crate::routes::decode_component(path.strip_prefix("/api/dxcc/")?);
        let call = decoded.map_or_else(String::new, |c| jsutil::trim(&c.to_uppercase()).to_string());
        if call.is_empty() || call.len() > 20 || !call.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/') {
            return Some(Reply::json(400, &json!({ "error": "bad callsign" })));
        }
        Some(match cty.resolve(&call) {
            None => {
                let why = if call.ends_with("/MM") || call.ends_with("/AM") { "maritime and aeronautical mobile are in no DXCC entity" } else { "no DXCC entity matches" };
                Reply::json(404, &json!({ "error": format!("{call}: {why}") }))
            }
            Some(r) => {
                let mut v = r.to_json();
                v.as_object_mut()?.insert("source".into(), info);
                Reply::json(200, &v)
            }
        })
    })
    .await
    .ok()?
}

#[cfg(test)]
mod stored {
    use super::*;

    #[test]
    fn a_lookup_with_a_cut_emoji_is_not_left_out_of_the_places() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            r#"CREATE TABLE lookup_cache (call TEXT, found INTEGER, data TEXT);
               INSERT INTO lookup_cache VALUES ('K1ABC', 1, '{"fields":{"state":"CO"}}');"#,
        )
        .unwrap();
        assert!(places(&c).is_some_and(|p| p.contains_key("K1ABC")));
        // half an emoji beside them does not hide the state, as in TypeScript
        c.execute(
            "UPDATE lookup_cache SET data = ?1",
            [r#"{"fields":{"state":"CO","name":"x\ud83c"}}"#],
        )
        .unwrap();
        let p = places(&c).unwrap();
        assert_eq!(p["K1ABC"].state.as_deref(), Some("CO"));
    }
}
