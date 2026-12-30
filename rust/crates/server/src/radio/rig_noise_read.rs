//! What the Noise page reads back, the Mac sweep import and the quick check (`src/features/noise.ts`).

use super::rig_noise::{current, start_scan};
use super::{R, bad, clock_ms, db};
use crate::state::AppState;
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;
use w1giv_core::perf::Variant;
use w1giv_core::radio::noise::{
    HAM, P372, SCAN_MODE, SCAN_PASSBAND, pct, ref_db, scan_plan, segments,
};
use w1giv_core::rigs::js_number;

const ROUNDS: usize = 3;

fn cell(r: &Row<'_>, name: &str) -> rusqlite::Result<Value> {
    Ok(super::column(r.get_ref(name)?))
}

fn float(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<f64>> {
    Ok(match r.get_ref(i)? {
        ValueRef::Integer(v) => Some(v as f64),
        ValueRef::Real(v) => Some(v),
        _ => None,
    })
}

fn scan_json(r: &Row<'_>) -> rusqlite::Result<Value> {
    let bypassed = match r.get_ref("bypassed")? {
        ValueRef::Null => Value::Null,
        v => Value::Bool(
            matches!(v, ValueRef::Integer(1)) || matches!(v, ValueRef::Real(x) if x == 1.0),
        ),
    };
    // unreadable is an error, as in TypeScript, never "nothing to put back"
    let restore = match r
        .get::<_, Option<String>>("restore")?
        .filter(|s| !s.is_empty())
    {
        Some(s) => w1giv_core::jsutil::js_value(&s).ok_or(rusqlite::Error::InvalidQuery)?,
        None => Value::Null,
    };
    let kind = match cell(r, "kind")? {
        Value::Null => json!("full"),
        k => k,
    };
    Ok(json!({
        "id": cell(r, "id")?, "started": cell(r, "started")?, "finished": cell(r, "finished")?, "status": cell(r, "status")?,
        "total": cell(r, "total")?, "done": cell(r, "done")?, "mode": cell(r, "mode")?, "passband": cell(r, "passband")?,
        "agc": cell(r, "agc")?, "nb": cell(r, "nb")?, "preampBefore": cell(r, "preamp_before")?, "attBefore": cell(r, "att_before")?,
        "tunerBefore": cell(r, "tuner_before")?, "bypassed": bypassed, "rf": cell(r, "rf")?, "kind": kind,
        "label": cell(r, "label")?, "error": cell(r, "error")?, "restore": restore,
    }))
}

fn scans(c: &Connection, sql: &str) -> rusqlite::Result<Vec<Value>> {
    let mut q = c.prepare(sql)?;
    q.query_map([], scan_json)?.collect()
}

fn list_scans(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    scans(
        c,
        "SELECT * FROM noise_scans WHERE coalesce(kind, 'full') = 'full' ORDER BY id DESC LIMIT 50",
    )
}

/// (hz, db) of a scan, by frequency.
fn points(c: &Connection, id: i64, extra: &str) -> rusqlite::Result<Vec<(f64, f64)>> {
    let mut q = c.prepare(&format!(
        "SELECT hz, db FROM noise_points WHERE scan = ? {extra} ORDER BY hz"
    ))?;
    q.query_map([id], |r| {
        Ok((float(r, 0)?.unwrap_or(0.0), float(r, 1)?.unwrap_or(0.0)))
    })?
    .collect()
}

fn refs(mid: f64) -> Value {
    let m: Map<String, Value> = P372
        .iter()
        .map(|e| (e.0.to_string(), json!(ref_db(e.2, e.3, mid, SCAN_PASSBAND))))
        .collect();
    Value::Object(m)
}

/// A band's noise floor from a scan: the 25th percentile of its readings. (band, fields)
fn band_floors(points: &[(f64, f64)]) -> Vec<(&'static str, Map<String, Value>)> {
    HAM.iter()
        .filter_map(|&(band, from, to)| {
            let xs: Vec<f64> = points.iter().filter(|p| p.0 >= from && p.0 <= to).map(|p| p.1).collect();
            if xs.is_empty() {
                return None;
            }
            let v = json!({ "band": band, "from": from, "to": to, "n": xs.len(), "floor": pct(&xs, 25.0), "median": pct(&xs, 50.0), "refs": refs((from + to) / 2.0) });
            Some((band, v.as_object().cloned().unwrap_or_default()))
        })
        .collect()
}

fn segs(points: &[(f64, f64)]) -> Value {
    Value::Array(
        segments(points, 500_000.0)
            .into_iter()
            .map(|(from, to, floor)| json!({ "from": from, "to": to, "floor": floor }))
            .collect(),
    )
}

pub fn detail(app: &AppState, id: i64) -> R<Option<Value>> {
    let c = db(app)?;
    let scan = c
        .query_row("SELECT * FROM noise_scans WHERE id = ?", [id], scan_json)
        .optional()?;
    let Some(scan) = scan else { return Ok(None) };
    let mut q = c.prepare("SELECT hz, db, audio FROM noise_points WHERE scan = ? ORDER BY hz")?;
    let rows: Vec<(f64, f64, Option<f64>)> = q
        .query_map([id], |r| {
            Ok((
                float(r, 0)?.unwrap_or(0.0),
                float(r, 1)?.unwrap_or(0.0),
                float(r, 2)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let all: Vec<(f64, f64)> = rows.iter().map(|p| (p.0, p.1)).collect();
    let heard: Vec<(f64, f64)> = rows.iter().filter_map(|p| Some((p.0, p.2?))).collect();
    let af: HashMap<&str, Value> = band_floors(&heard)
        .into_iter()
        .map(|(b, m)| (b, m["floor"].clone()))
        .collect();
    let bands: Vec<Value> = band_floors(&all)
        .into_iter()
        .map(|(b, mut m)| {
            m.insert(
                "audioFloor".into(),
                af.get(b).cloned().unwrap_or(Value::Null),
            );
            Value::Object(m)
        })
        .collect();
    let pts: Vec<Value> = rows
        .iter()
        .map(|p| json!({ "hz": p.0, "db": p.1, "audio": p.2 }))
        .collect();
    Ok(Some(json!({
        "scan": scan, "points": pts, "bands": bands, "segments": segs(&all),
        "audio": { "n": heard.len(), "segments": segs(&heard) },
    })))
}

pub fn delete(app: &AppState, id: i64) -> R<Value> {
    if current(app).is_some_and(|s| s.id() == id && s.running()) {
        return bad("stop the scan first");
    }
    let c = db(app)?;
    c.execute("DELETE FROM noise_points WHERE scan = ?", [id])?;
    c.execute("DELETE FROM noise_scans WHERE id = ?", [id])?;
    Ok(json!({ "scans": list_scans(&c)? }))
}

/// The antenna setup (Performance variant) in use at a time.
fn setup_at<'a>(vs: &'a [Variant], at: f64, band: &str, station: &str) -> Option<&'a Variant> {
    let ms = |s: &str| w1giv_core::adif::iso_ms(s).map_or(f64::NAN, |v| v as f64);
    let mut fit: Vec<&Variant> = vs
        .iter()
        .filter(|x| {
            (x.station.is_empty() || station.is_empty() || x.station == station)
                && (x.bands.is_empty() || x.bands.iter().any(|b| b == band))
                && ms(&x.effective) <= at
                && x.until
                    .as_deref()
                    .filter(|u| !u.is_empty())
                    .is_none_or(|u| at < ms(u))
        })
        .collect();
    fit.sort_by(|a, b| ms(&b.effective).total_cmp(&ms(&a.effective)));
    fit.first().copied()
}

struct LogRow {
    at: f64,
    station: String,
    hz: f64,
    band: String,
    mode: String,
    db: f64,
    preamp: Option<f64>,
    att: Option<f64>,
    audio: Option<f64>,
}

impl LogRow {
    fn json(&self) -> Value {
        json!({ "at": self.at, "station": self.station, "hz": self.hz, "band": self.band, "mode": self.mode, "db": self.db, "preamp": self.preamp, "att": self.att, "audio": self.audio })
    }
}

/// The log per band: the median over `days`, and per antenna setup.
fn log_summary(app: &AppState, c: &Connection, days: f64, band: Option<&str>) -> R<Value> {
    let since = clock_ms(app) as f64 - days * 86_400_000.0;
    let mut q = c.prepare("SELECT at, station, hz, band, mode, db, preamp, att, audio FROM noise_log WHERE at >= ? ORDER BY at")?;
    let rows: Vec<LogRow> = q
        .query_map([since], |r| {
            Ok(LogRow {
                at: float(r, 0)?.unwrap_or(0.0),
                station: r.get(1)?,
                hz: float(r, 2)?.unwrap_or(0.0),
                band: r.get(3)?,
                mode: r.get(4)?,
                db: float(r, 5)?.unwrap_or(0.0),
                preamp: float(r, 6)?,
                att: float(r, 7)?,
                audio: float(r, 8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let vs = crate::routes::perf::variants(c)?;
    let off = |v: Option<f64>| v.is_none_or(|v| v == 0.0);
    let plain: Vec<&LogRow> = rows
        .iter()
        .filter(|r| off(r.preamp) && off(r.att))
        .collect();
    let bands: Vec<Value> = HAM
        .iter()
        .filter_map(|&(band, _, _)| {
            let xs: Vec<&&LogRow> = plain.iter().filter(|r| r.band == band).collect();
            let last = *xs.last()?;
            // by setup id, in the order first seen
            let mut by: Vec<(i64, String, Vec<f64>, f64, f64)> = vec![];
            for r in &xs {
                let Some(v) = setup_at(&vs, r.at, &r.band, &r.station) else { continue };
                match by.iter_mut().find(|e| e.0 == v.id) {
                    Some(e) => {
                        e.2.push(r.db);
                        e.4 = r.at;
                    }
                    None => by.push((v.id, v.name.clone(), vec![r.db], r.at, r.at)),
                }
            }
            let dbs: Vec<f64> = xs.iter().map(|r| r.db).collect();
            let audio: Vec<f64> = xs.iter().filter_map(|r| r.audio).collect();
            let setups: Vec<Value> = by
                .into_iter()
                .map(|(id, name, dbs, from, to)| json!({ "id": id, "name": name, "n": dbs.len(), "median": pct(&dbs, 50.0), "from": iso_from_ms(from as i64), "to": iso_from_ms(to as i64) }))
                .collect();
            Some(json!({ "band": band, "n": xs.len(), "median": pct(&dbs, 50.0), "last": last.json(), "audio": pct(&audio, 50.0), "refs": refs(last.hz), "setups": setups }))
        })
        .collect();
    let mut out = Map::new();
    out.insert("days".into(), json!(days));
    out.insert("count".into(), json!(rows.len()));
    out.insert("skipped".into(), json!(rows.len() - plain.len()));
    out.insert("bands".into(), Value::Array(bands));
    if let Some(want) = band {
        let want = want.to_uppercase();
        let series: Vec<Value> = rows
            .iter()
            .filter(|r| r.band == want)
            .map(|r| json!({ "at": r.at, "db": r.db, "audio": r.audio, "preamp": r.preamp, "att": r.att, "setup": setup_at(&vs, r.at, &r.band, &r.station).map(|v| &v.name) }))
            .collect();
        out.insert("series".into(), Value::Array(series));
    }
    Ok(Value::Object(out))
}

fn full_scan_hum(c: &Connection, id: i64) -> rusqlite::Result<Option<f64>> {
    let pts = points(c, id, "AND hz BETWEEN 8000000 AND 16000000")?;
    let floors: Vec<f64> = segments(&pts, 500_000.0).iter().map(|s| s.2).collect();
    Ok(if pts.len() >= 20 {
        pct(&floors, 50.0)
    } else {
        None
    })
}

/// The quiet and the loud reference: the finished full scans with the lowest and the highest hum.
fn references(
    c: &Connection,
    quiet: Option<i64>,
    loud: Option<i64>,
) -> rusqlite::Result<Option<(i64, i64)>> {
    let mut q = c.prepare("SELECT id FROM noise_scans WHERE coalesce(kind, 'full') = 'full' AND status = 'done' ORDER BY id")?;
    let ids: Vec<i64> = q
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut full = vec![];
    for id in ids {
        if let Some(h) = full_scan_hum(c, id)? {
            full.push((id, h));
        }
    }
    if full.len() < 2 {
        return Ok(None);
    }
    let pick = |rev: bool| {
        let mut s = full.clone();
        s.sort_by(|a, b| {
            if rev {
                b.1.total_cmp(&a.1)
            } else {
                a.1.total_cmp(&b.1)
            }
        });
        s[0].0
    };
    let (q, l) = (
        quiet.unwrap_or_else(|| pick(false)),
        loud.unwrap_or_else(|| pick(true)),
    );
    Ok((q != l).then_some((q, l)))
}

/// Where the loud scan is furthest above the quiet one: (hz, quiet, loud).
fn hot_spots(c: &Connection, quiet: i64, loud: i64) -> rusqlite::Result<Vec<(f64, f64, f64)>> {
    let q: BTreeMap<u64, f64> = points(c, quiet, "")?
        .into_iter()
        .map(|p| (p.0.to_bits(), p.1))
        .collect();
    let both: Vec<(f64, f64, f64)> = points(c, loud, "")?
        .into_iter()
        .filter_map(|(hz, db)| Some((hz, *q.get(&hz.to_bits())?, db)))
        .collect();
    let mut smooth: Vec<(f64, f64, f64, f64)> = both
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let d: Vec<f64> = both[i.saturating_sub(2)..(i + 3).min(both.len())]
                .iter()
                .map(|x| x.2 - x.1)
                .collect();
            (p.0, p.1, p.2, pct(&d, 50.0).unwrap_or(0.0))
        })
        .collect();
    smooth.retain(|x| x.3 >= 10.0 && x.1 <= -40.0);
    smooth.sort_by(|a, b| b.3.total_cmp(&a.3));
    let mut out: Vec<(f64, f64, f64)> = vec![];
    for p in smooth {
        if out.len() >= 8 {
            break;
        }
        if out.iter().all(|o| (o.0 - p.0).abs() >= 300_000.0) {
            out.push((p.0, p.1, p.2));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

fn quick_view(c: &Connection) -> rusqlite::Result<Value> {
    let found = references(c, None, None)?;
    let spots = match found {
        Some((q, l)) => hot_spots(c, q, l)?,
        None => vec![],
    };
    let mut checks = vec![];
    for r in scans(
        c,
        "SELECT * FROM noise_scans WHERE kind = 'quick' ORDER BY id DESC LIMIT 40",
    )? {
        let id = r["id"].as_i64().unwrap_or(0);
        let pts: HashMap<u64, f64> = points(c, id, "")?
            .into_iter()
            .map(|p| (p.0.to_bits(), p.1))
            .collect();
        let (mut per, mut above, mut share) = (vec![], vec![], vec![]);
        for &(hz, quiet, loud) in &spots {
            let Some(&db) = pts.get(&hz.to_bits()) else {
                continue;
            };
            let s = ((db - quiet) / (loud - quiet).max(1.0)).clamp(0.0, 1.0);
            above.push(db - quiet);
            share.push(s);
            per.push(json!({ "hz": hz, "db": db, "above": db - quiet, "share": s }));
        }
        let mut m = r.as_object().cloned().unwrap_or_default();
        m.insert("spots".into(), Value::Array(per));
        m.insert("above".into(), json!(pct(&above, 50.0)));
        m.insert("share".into(), json!(pct(&share, 50.0)));
        checks.push(Value::Object(m));
    }
    Ok(json!({
        "references": found.map(|(q, l)| json!({ "quiet": q, "loud": l })),
        "spots": spots.iter().map(|s| json!({ "hz": s.0, "quiet": s.1, "loud": s.2 })).collect::<Vec<_>>(),
        "checks": checks,
    }))
}

/// `GET /api/noise`.
pub fn page(app: &AppState, days: Option<&str>, band: Option<&str>) -> R<Value> {
    let c = db(app)?;
    let d = days.map_or(f64::NAN, jsutil::number);
    let d = if d == 0.0 || d.is_nan() { 7.0 } else { d };
    Ok(json!({
        "scan": current(app).map(|s| s.json()),
        "scans": list_scans(&c)?,
        "steps": scan_plan().len(),
        "quick": quick_view(&c)?,
        "refs": P372.iter().map(|e| json!({ "key": e.0, "label": e.1 })).collect::<Vec<_>>(),
        "log": log_summary(app, &c, d.clamp(1.0, 90.0), band.filter(|b| !b.is_empty()))?,
    }))
}

/// An honest sweep is 1,367 steps: no upload needs more than this, and every point is a write.
const MAX_IMPORT: usize = 10_000;

/// A full sweep made away from the server (the Mac script). The same sweep sent twice is kept once.
pub fn import(app: &AppState, b: &Value) -> R<Value> {
    let empty = Map::new();
    let x = b.as_object().unwrap_or(&empty);
    // (a bare date is midnight UTC, as `Date.parse` reads it)
    let date = |s: &str| {
        (s.len() == 10)
            .then(|| w1giv_core::adif::iso_ms(&format!("{s}T00:00:00")))
            .flatten()
    };
    let time = |k: &str| {
        x.get(k)
            .and_then(Value::as_str)
            .and_then(|s| w1giv_core::adif::iso_ms(s).or_else(|| date(s)))
            .map(iso_from_ms)
    };
    let (Some(started), Some(finished)) = (time("started"), time("finished")) else {
        return bad("started and finished: ISO times");
    };
    let pts = x
        .get("points")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if pts.len() > MAX_IMPORT {
        return bad(format!("points: at most {MAX_IMPORT}"));
    }
    let good: Vec<(f64, f64)> = pts
        .iter()
        .filter_map(|p| {
            let hz = p
                .get("hz")?
                .as_f64()
                .filter(|h| h.fract() == 0.0 && (100_000.0..=60_000_000.0).contains(h))?;
            let db = p
                .get("db")?
                .as_f64()
                .filter(|d| (-80.0..=80.0).contains(d))?;
            Some((hz, db))
        })
        .collect();
    if good.len() < 20 || good.len() != pts.len() {
        return bad("points: [{hz, db}], at least 20, every one in range");
    }
    let label = x
        .get("label")
        .and_then(Value::as_str)
        .map(jsutil::trim)
        .filter(|l| !l.is_empty())
        .map_or("From the Mac".into(), |l| jsutil::slice16(l, 0, 80));
    let num = |k: &str| x.get(k).and_then(Value::as_f64);
    let text = |k: &str, n: usize| {
        x.get(k)
            .and_then(Value::as_str)
            .map(|s| jsutil::slice16(s, 0, n))
    };
    let _writing = crate::routes::write::WRITE_LOCK.blocking_lock();
    let c = db(app)?;
    // all or nothing, and one write to disk instead of one a point; dropped uncommitted, it rolls back
    let c = rusqlite::Transaction::new_unchecked(&c, rusqlite::TransactionBehavior::Immediate)?;
    let old: Option<i64> = c
        .query_row(
            "SELECT id FROM noise_scans WHERE started = ? AND kind = 'full' AND rig IS NULL",
            [&started],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = old {
        return Ok(json!({ "id": id, "points": good.len(), "again": true }));
    }
    let bypassed = match x.get("bypassed") {
        Some(Value::Bool(b)) => Some(i64::from(*b)),
        _ => None,
    };
    c.execute(
        "INSERT INTO noise_scans (started, finished, rig, status, total, done, mode, passband, agc, nb, preamp_before, att_before, tuner_before, bypassed, rf, kind, label) VALUES (?, ?, NULL, 'done', ?, ?, ?, ?, NULL, NULL, ?, ?, ?, ?, NULL, 'full', ?)",
        params![
            started,
            finished,
            good.len() as i64,
            good.len() as i64,
            text("mode", 12).unwrap_or_else(|| SCAN_MODE.into()),
            num("passband").unwrap_or(SCAN_PASSBAND),
            num("preampBefore"),
            num("attBefore"),
            text("tunerBefore", 4),
            bypassed,
            label
        ],
    )?;
    let id = c.last_insert_rowid();
    for (hz, db) in &good {
        c.execute(
            "INSERT INTO noise_points (scan, hz, db) VALUES (?, ?, ?) ON CONFLICT (scan, hz) DO UPDATE SET db = min(db, excluded.db)",
            params![id, hz, db],
        )?;
    }
    c.commit()?;
    Ok(json!({ "id": id, "points": good.len(), "again": false }))
}

/// `POST /api/noise/quick`: the hot spots, read three times each (the lowest kept).
pub fn quick(app: &Arc<AppState>, b: &Value) -> R<Value> {
    let num = |k: &str| {
        let n = b.get(k).map_or(f64::NAN, js_number);
        (n.fract() == 0.0 && n > 0.0).then_some(n as i64)
    };
    let c = db(app)?;
    let Some((q, l)) = references(&c, num("quiet"), num("loud"))? else {
        return bad("run a full scan with the noise and one without it first");
    };
    let spots = hot_spots(&c, q, l)?;
    if spots.is_empty() {
        return bad("those two scans do not differ anywhere: no spots to check");
    }
    let plan: Vec<f64> = (0..ROUNDS)
        .flat_map(|_| spots.iter().map(|s| s.0))
        .collect();
    let label = b
        .get("label")
        .and_then(Value::as_str)
        .map(|l| jsutil::slice16(jsutil::trim(l), 0, 80))
        .filter(|l| !l.is_empty());
    start_scan(app, plan, "quick", label)
}
