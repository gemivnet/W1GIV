//! The satellite routes of `src/features/sats.ts`. The list of satellites and one satellite's Doppler need only the log,
//! so they are always answered here. The passes are computed once and kept, and where the sampling grid starts can move
//! an AOS or LOS by a second, so they are answered here only when this server owns the unit `sats` (and so keeps the
//! computed passes); else the TypeScript server's copy answers. Doppler tracking (`/api/sats/track`, `doppler.ts`)
//! commands the radio and is not here.

use super::Req;
use crate::db::{has_table, query_get};
use crate::respond::Reply;
use crate::sats::{active, all_passes, clock_ms, load_tle_at, load_transmitters, meta, observer};
use crate::state::AppState;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::sats::{
    Pass, doppler, downlink, iso, look, primary_transmitter, sat_info, twoline2satrec, uplink,
};

/// `/api/sats/<digits>/doppler`.
fn doppler_of(p: &str) -> Option<&str> {
    let n = p.strip_prefix("/api/sats/")?.strip_suffix("/doppler")?;
    (!n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())).then_some(n)
}

fn is_passes(p: &str) -> bool {
    matches!(
        p,
        "/api/sats/passes" | "/api/sats/next" | "/api/sats/passes/track"
    )
}

pub fn is_path(app: &AppState, p: &str) -> bool {
    p == "/api/sats" || doppler_of(p).is_some() || (is_passes(p) && crate::owns::owns(app, "sats"))
}

/// A time `Date.parse` and this server read the same way: a date, or a date and time with a zone. None: leave it to
/// the TypeScript server.
pub(crate) fn strict_time(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    let shape = |from: usize, pat: &[u8]| {
        b.len() >= from + pat.len()
            && pat.iter().enumerate().all(|(i, p)| match p {
                b'9' => b[from + i].is_ascii_digit(),
                p => b[from + i] == *p,
            })
    };
    if !shape(0, b"9999-99-99") {
        return None;
    }
    if b.len() == 10 {
        let d = chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()?;
        return Some(d.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis());
    }
    if !shape(10, b"T99:99") || b[11..13] >= b"24"[..] {
        return None;
    }
    let mut i = 16;
    let mut full = t[..16].to_string();
    if shape(16, b":99") {
        if b[17..19] >= b"60"[..] {
            return None;
        }
        full += &t[16..19];
        i = 19;
        if shape(19, b".9") {
            let n = b[20..].iter().take_while(|c| c.is_ascii_digit()).count();
            if n > 3 {
                return None;
            }
            full += &t[19..20 + n];
            i = 20 + n;
        }
    } else {
        full += ":00";
    }
    let zone = &t[i..];
    if !(zone == "Z" || (zone.len() == 6 && (shape(i, b"+99:99") || shape(i, b"-99:99")))) {
        return None;
    }
    full += zone;
    chrono::DateTime::parse_from_rfc3339(&full)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// `satsStatus`, as the first keys of an answer.
fn status(c: &Connection) -> Map<String, Value> {
    let (te, xe) = (meta(c, "tle_error"), meta(c, "tx_error"));
    let both: Vec<&str> = [&te, &xe]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let mut m = Map::new();
    m.insert("tleUpdated".into(), json!(meta(c, "tle_fetched")));
    m.insert("txUpdated".into(), json!(meta(c, "tx_fetched")));
    m.insert(
        "error".into(),
        json!((!both.is_empty()).then(|| both.join("; "))),
    );
    m.insert("tleError".into(), json!(te));
    m.insert("txError".into(), json!(xe));
    m
}

fn pass_value(p: &Pass) -> Value {
    serde_json::to_value(p).unwrap_or(Value::Null)
}

fn ok(m: Map<String, Value>) -> Option<Reply> {
    Some(Reply::json(200, &Value::Object(m)))
}

fn error(code: u16, m: &str) -> Option<Reply> {
    Some(Reply::json(code, &json!({ "error": m })))
}

/// `Number(q.get(k) ?? dflt)`.
fn number(q: &[(String, String)], k: &str, dflt: f64) -> f64 {
    query_get(q, k).map(|v| jsutil::number(&v)).unwrap_or(dflt)
}

/// `n || dflt`.
fn or(n: f64, dflt: f64) -> f64 {
    if n.is_nan() || n == 0.0 { dflt } else { n }
}

fn kinds(q: &[(String, String)]) -> Option<Vec<String>> {
    query_get(q, "kinds").map(|k| k.split(',').map(String::from).collect())
}

fn passes(app: &AppState, c: &Connection, q: &[(String, String)]) -> Option<Reply> {
    let hours = or(number(q, "hours", 24.0), 24.0).clamp(1.0, 48.0);
    let min_el = or(number(q, "minEl", 0.0), 0.0).clamp(0.0, 90.0);
    let norad = query_get(q, "norad").filter(|v| !v.is_empty());
    let now = clock_ms(app);
    let mut m = status(c);
    let Some((grid, obs)) = observer(app)? else {
        m.insert("grid".into(), Value::Null);
        m.insert("now".into(), iso(now as f64).into());
        m.insert("passes".into(), json!([]));
        return ok(m);
    };
    let kinds = kinds(q);
    let only_active = query_get(q, "active").as_deref() == Some("1");
    let bare = query_get(q, "track").as_deref() == Some("0");
    let list: Vec<Value> = all_passes(app, c, obs, hours, now)?
        .iter()
        .filter(|p| {
            p.max_el.0 >= min_el
                && norad.as_ref().is_none_or(|n| p.norad.to_string() == *n)
                && kinds.as_ref().is_none_or(|k| k.iter().any(|x| x == p.kind))
                && (!only_active || p.active)
        })
        .map(|p| pass_value(&if bare { p.bare() } else { p.clone() }))
        .collect();
    m.insert("grid".into(), grid.into());
    m.insert("now".into(), iso(now as f64).into());
    m.insert("passes".into(), Value::Array(list));
    ok(m)
}

fn next(app: &AppState, c: &Connection, q: &[(String, String)]) -> Option<Reply> {
    let kinds = kinds(q);
    let min_el = or(number(q, "minEl", 15.0), 0.0);
    let any = query_get(q, "active").as_deref() == Some("0");
    let found = match observer(app)? {
        Some((_, obs)) => all_passes(app, c, obs, 24.0, clock_ms(app))?
            .into_iter()
            .find(|p| {
                p.max_el.0 >= min_el
                    && kinds.as_ref().is_none_or(|k| k.iter().any(|x| x == p.kind))
                    && (any || p.active)
            }),
        None => None,
    };
    Some(Reply::json(
        200,
        &json!({ "pass": found.map(|p| pass_value(&p.bare())) }),
    ))
}

fn track(app: &AppState, c: &Connection, q: &[(String, String)]) -> Option<Reply> {
    let obs = observer(app)?;
    let norad = query_get(q, "norad");
    let aos = query_get(q, "aos").unwrap_or_default();
    if aos.is_empty() {
        return error(400, "send norad and aos");
    }
    let at = strict_time(&aos)?;
    let found = match obs {
        Some((_, obs)) => all_passes(app, c, obs, 48.0, clock_ms(app))?
            .into_iter()
            .find(|p| Some(p.norad.to_string()) == norad && (p.aos_ms() - at).abs() < 120_000),
        None => None,
    };
    match found {
        Some(p) => Some(Reply::json(200, &json!({ "id": p.id, "track": p.track }))),
        None => error(404, "no such pass"),
    }
}

#[derive(Serialize)]
struct Tuned {
    #[serde(rename = "nominalHz")]
    nominal_hz: Num,
    hz: Num,
    mode: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Live {
    norad: i64,
    sat: Value,
    at: String,
    az: Num,
    el: Num,
    range_km: Num,
    /// Unrounded, written as JavaScript writes it.
    range_rate: Box<RawValue>,
    uplink: Option<Tuned>,
    downlink: Option<Tuned>,
}

fn live(app: &AppState, c: &Connection, norad: &str, q: &[(String, String)]) -> Option<Reply> {
    let Some((_, obs)) = observer(app)? else {
        return error(
            409,
            "No live (non-archive) station with a grid in stations.yaml",
        );
    };
    let Some(t) = load_tle_at(c, clock_ms(app))?
        .into_iter()
        .find(|x| x.norad.to_string() == norad)
    else {
        return error(404, &format!("No elements for NORAD {norad}"));
    };
    let at = match query_get(q, "at").filter(|v| !v.is_empty()) {
        Some(v) => strict_time(&v)?,
        None => clock_ms(app),
    };
    // far outside the life of any element set the integrator takes very long: left to the TypeScript server
    if !(-631_152_000_000..4_102_444_800_000).contains(&at) {
        return None;
    }
    let mut rec = twoline2satrec(&t.line1, &t.line2);
    let Some(l) = look(&mut rec, obs, at) else {
        return error(422, "SGP4 could not propagate these elements (decayed?)");
    };
    let txs = load_transmitters(c)?.remove(&t.norad).unwrap_or_default();
    let info = sat_info(&t, &txs, &active(app))?;
    let p = primary_transmitter(&txs);
    let tuned = |side: Option<w1giv_core::sats::LinkInfo>, up: bool| {
        side.map(|s| Tuned {
            nominal_hz: Num(s.hz),
            hz: Num(jsutil::round(doppler(s.hz, l.range_rate, up))),
            mode: s.mode,
        })
    };
    let rate = if l.range_rate.is_finite() {
        jsutil::number_to_string(l.range_rate + 0.0)
    } else {
        "null".into()
    };
    let out = Live {
        norad: t.norad,
        sat: info["sat"].clone(),
        at: iso(at as f64),
        az: Num(jsutil::round(l.az * 10.0) / 10.0),
        el: Num(jsutil::round(l.el * 10.0) / 10.0),
        range_km: Num(jsutil::round(l.range_km)),
        range_rate: RawValue::from_string(rate).ok()?,
        uplink: tuned(p.and_then(uplink), true),
        downlink: tuned(p.and_then(downlink), false),
    };
    let mut r = Reply::json(200, &Value::Null);
    r.body = w1giv_core::jsutil::to_json_vec(&out).ok()?;
    Some(r)
}

fn list(app: &AppState, c: &Connection) -> Option<Reply> {
    let txs = load_transmitters(c)?;
    let act = active(app);
    let mut m = status(c);
    let grid = observer(app)?.map(|(g, _)| g);
    let sats: Vec<Value> = load_tle_at(c, clock_ms(app))?
        .iter()
        .map(|t| sat_info(t, txs.get(&t.norad).map_or(&[][..], Vec::as_slice), &act))
        .collect::<Option<_>>()?;
    m.insert("grid".into(), json!(grid));
    m.insert("sats".into(), Value::Array(sats));
    ok(m)
}

pub async fn sats(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    if !is_path(app, &req.path) {
        return None;
    }
    let (a, path, q) = (app.clone(), req.path.clone(), req.query.clone());
    tokio::task::spawn_blocking(move || {
        let c = a.db.ready()?;
        if ["sats_tle", "sats_tx", "sats_meta"]
            .iter()
            .any(|t| !has_table(&c, t))
        {
            return None;
        }
        match path.as_str() {
            "/api/sats" => list(&a, &c),
            "/api/sats/passes" => passes(&a, &c, &q),
            "/api/sats/next" => next(&a, &c, &q),
            "/api/sats/passes/track" => track(&a, &c, &q),
            p => live(&a, &c, doppler_of(p)?, &q),
        }
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_times_both_read_alike() {
        assert_eq!(strict_time("2026-12-08T12:00:00Z"), Some(1_796_731_200_000));
        assert_eq!(
            strict_time("2026-12-08T05:00-07:00"),
            Some(1_796_731_200_000)
        );
        assert_eq!(strict_time("2026-12-08"), Some(1_796_688_000_000));
        assert_eq!(
            strict_time("2026-12-08T12:00:00.5Z"),
            Some(1_796_731_200_500)
        );
        for t in [
            "2026-12-08T12:00:00",
            "2026-12-08 12:00:00Z",
            "2026-02-30",
            "2026-12-08T24:00:00Z",
            "2026-12-08T23:59:60Z",
            "5",
            "tomorrow",
            "2026-12-08T12:00:00+0000",
        ] {
            assert_eq!(strict_time(t), None, "{t}");
        }
    }
}
