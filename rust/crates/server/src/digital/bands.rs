//! The last hour by band, the session so far, and needed stations that got away: the reads of the log in
//! `digital/bands.ts`. (The clear spots of that file come from the hub: [`super::view::View::quiet`].)
// (The choice of a clear spot, the rest of the TypeScript's bands.ts, is in core/src/wsjtx/spot.rs.)

use super::awards::{cty, state_of, why_for, worked_on_band};
use super::{Ctx, Fail, R, lock, number, record, row, rows, text};
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use w1giv_core::awards::{Hint, award_scope, us_state};
use w1giv_core::digital::iso_seconds;
use w1giv_core::digital::rank::{Kind, award_weight};
use w1giv_core::geo::{grid_to_lat_lon, path_to};
use w1giv_core::jsutil::{self, Num, number_to_string};
use w1giv_core::spots::{BAND_ORDER, split_call};

const HOUR: i64 = 3_600_000;

fn order(b: &str) -> usize {
    let up = b.to_uppercase();
    BAND_ORDER.iter().position(|x| *x == up).unwrap_or(99)
}

/// `toLocaleString('en-US')` of a whole number.
fn thousands(n: i64) -> String {
    let d = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[derive(Default)]
struct Band {
    hear: HashSet<String>,
    heard: i64,
    far: Option<(i64, String)>,
}

pub fn bands_now(cx: &Ctx, me: &str) -> R<Value> {
    let home = cx.live().and_then(|s| grid_to_lat_lon(&s.grid));
    let mut by: indexmap::IndexMap<String, Band> = indexmap::IndexMap::new();
    let reports = rows(
        cx.c,
        "SELECT DISTINCT rx_call, rx_grid, band FROM psk_reports WHERE call = ? AND at >= ? AND band != ''",
        params![me, (cx.now - HOUR).div_euclid(1000)],
        |r| Ok((text(r, 0)?, text(r, 1)?, text(r, 2)?)),
    )?;
    for (rx, grid, band) in reports {
        let x = by.entry(band.to_uppercase()).or_default();
        x.hear.insert(rx.clone());
        let mi = match (home, grid_to_lat_lon(&grid)) {
            (Some(h), Some(p)) => jsutil::round(path_to(h, p).km * 0.621371) as i64,
            _ => 0,
        };
        if mi > x.far.as_ref().map_or(0, |f| f.0) {
            x.far = Some((mi, rx));
        }
    }
    let heard = rows(
        cx.c,
        "SELECT band, COUNT(DISTINCT call) n FROM perf_rx WHERE at >= ? GROUP BY +band",
        [cx.now - HOUR],
        |r| Ok((text(r, 0)?, super::int(r, 1)?)),
    )?;
    for (band, n) in heard {
        by.entry(band.to_uppercase()).or_default().heard = n;
    }
    let mut all: Vec<(String, Band)> = by.into_iter().collect();
    all.sort_by_key(|(b, _)| order(b));
    Ok(Value::Array(
        all.into_iter()
            .map(|(band, x)| {
                let far = x
                    .far
                    .map(|(mi, call)| format!("{} miles ({call})", thousands(mi)));
                let line = format!(
                    "{} hear you, you hear {}{}",
                    x.hear.len(),
                    x.heard,
                    far.as_ref()
                        .map_or(String::new(), |f| format!(", farthest {f}"))
                );
                json!({ "band": band, "hearYou": x.hear.len(), "youHear": x.heard, "far": far, "text": line })
            })
            .collect(),
    ))
}

const IDLE_MS: i64 = 2 * HOUR;

struct Qso {
    call: String,
    station: String,
    fields: String,
}

/// The session under way: it began after the last 2 hours with no transmission and no contact. Null when there is none.
pub fn session_now(cx: &Ctx) -> R<Value> {
    let (home, scope) = award_scope(cx.stations, None, &cx.today());
    let from = cx.now - 3 * 86_400_000;
    let mut ts: Vec<i64> = rows(
        cx.c,
        "SELECT start t FROM perf_tx WHERE start >= ? AND start <= ?",
        params![from, cx.now],
        |r| super::int(r, 0),
    )?;
    ts.extend(
        rows(
            cx.c,
            "SELECT ts FROM qsos WHERE station = ? AND ts >= ?",
            params![
                home.as_deref().unwrap_or(""),
                w1giv_core::log::iso_from_ms(from)
            ],
            |r| text(r, 0),
        )?
        .iter()
        .filter_map(|t| w1giv_core::adif::iso_ms(t))
        .filter(|&t| t <= cx.now),
    );
    ts.sort_unstable_by(|a, b| b.cmp(a));
    let Some(&newest) = ts.first().filter(|&&t| cx.now - t <= IDLE_MS) else {
        return Ok(Value::Null);
    };
    let mut since = newest;
    for &t in &ts {
        if since - t > IDLE_MS {
            break;
        }
        since = t;
    }
    let iso = iso_seconds(since);
    let all = rows(
        cx.c,
        "SELECT call, station, fields FROM qsos WHERE ts >= ? AND coalesce(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y' ORDER BY ts",
        [&iso],
        |r| {
            Ok(Qso {
                call: text(r, 0)?,
                station: text(r, 1)?,
                fields: text(r, 2)?,
            })
        },
    )?;
    let qsos: Vec<Qso> = all
        .into_iter()
        .filter(|r| home.as_deref() == Some(r.station.as_str()))
        .collect();
    let (n, a) = row(
        cx.c,
        // stations, not tries: one called three times is one station
        "SELECT COUNT(*) n, coalesce(SUM(a), 0) a FROM (SELECT MAX(answered) a FROM digital_tries WHERE id >= ? AND cold = 1 GROUP BY call)",
        [since],
        |r| Ok((super::int(r, 0)?, super::int(r, 1)?)),
    )?
    .unwrap_or_default();
    // measured to now while operating, to the last activity once it has stopped; no rate from under 10 minutes
    let end = if cx.now - newest <= 5 * 60_000 {
        cx.now
    } else {
        newest
    };
    let per_hour = if end - since < 10 * 60_000 {
        0.0
    } else {
        jsutil::round(qsos.len() as f64 / ((end - since) as f64 / HOUR as f64) * 10.0) / 10.0
    };
    Ok(json!({
        "since": w1giv_core::log::iso_from_ms(since), "qsos": qsos.len(), "perHour": Num(per_hour),
        "called": n, "unanswered": n - a, "newOnes": new_in(cx, &qsos, &iso, &scope.dxcc.stations, &scope.was.stations)?,
    }))
}

/// The entity and state a contact counts as.
fn keys(cx: &Ctx, call: &str, fields: &str) -> R<(Option<String>, Option<String>)> {
    let f = crate::db::js_value(fields)
        .filter(|v| !v.is_null())
        .ok_or_else(|| Fail::Unreadable("a QSO's fields cannot be read".into()))?;
    let get = |k: &str| {
        f.get(k)
            .filter(|v| !v.is_null())
            .map(w1giv_core::log::js_string)
    };
    let mut d = get("DXCC").map_or(f64::NAN, |v| jsutil::number(&v));
    if d == 0.0 || d.is_nan() {
        d = cty(cx).resolve(call).map_or(0.0, |r| r.dxcc);
    }
    let us = [291.0, 6.0, 110.0].contains(&d);
    let state = if us {
        match us_state(get("STATE").as_deref()) {
            Some(s) => Some(s),
            None => {
                let dxcc = number_to_string(d);
                let grid = get("GRIDSQUARE");
                state_of(
                    cx,
                    call,
                    &Hint {
                        dxcc: Some(&dxcc),
                        location: None,
                        grid: grid.as_deref(),
                    },
                )?
            }
        }
    } else {
        None
    };
    Ok((
        (d != 0.0 && !d.is_nan()).then(|| format!("d{}", number_to_string(d))),
        state.map(|s| format!("s{s}")),
    ))
}

/// Countries and states first worked since `iso`.
fn new_in(cx: &Ctx, qsos: &[Qso], iso: &str, dxcc: &[String], was: &[String]) -> R<i64> {
    if qsos.is_empty() {
        return Ok(0);
    }
    let calls: Vec<&str> = qsos.iter().map(|q| q.call.as_str()).collect();
    let key = format!("{iso}|{}", calls.join(","));
    if let Some((k, n)) = &*lock(&cx.state().new_ones)
        && *k == key
    {
        return Ok(*n);
    }
    let mut had: HashSet<String> = HashSet::new();
    let mut seen: HashMap<(String, String), (Option<String>, Option<String>)> = HashMap::new();
    for (ids, entity) in [(dxcc, true), (was, false)] {
        if ids.is_empty() {
            continue;
        }
        let marks = vec!["?"; ids.len()].join(",");
        let mut args = vec![iso.to_string()];
        args.extend(ids.iter().cloned());
        let earlier = rows(
            cx.c,
            &format!(
                "SELECT call, fields FROM qsos WHERE ts < ? AND station IN ({marks}) AND coalesce(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y'"
            ),
            rusqlite::params_from_iter(args),
            |r| Ok((text(r, 0)?, text(r, 1)?)),
        )?;
        for (call, fields) in earlier {
            // the same contacts usually count for both
            let v = match seen.get(&(call.clone(), fields.clone())) {
                Some(v) => v.clone(),
                None => {
                    let v = keys(cx, &call, &fields)?;
                    seen.insert((call, fields), v.clone());
                    v
                }
            };
            had.extend(if entity { v.0 } else { v.1 });
        }
    }
    let mut fresh: HashSet<String> = HashSet::new();
    for q in qsos {
        let (d, s) = keys(cx, &q.call, &q.fields)?;
        fresh.extend([d, s].into_iter().flatten().filter(|v| !had.contains(v)));
    }
    let n = fresh.len() as i64;
    *lock(&cx.state().new_ones) = Some((key, n));
    Ok(n)
}

struct Item {
    call: String,
    entity: String,
    why: String,
    band: String,
    times: i64,
    last: i64,
    w: f64,
}

/// Needed stations decoded at least twice since `days` ago and still not worked on that band.
pub fn review(cx: &Ctx, me: &str, days: f64) -> R<Value> {
    record::flush_messages(cx.app);
    let from = cx.now as f64 - days * 86_400_000.0;
    let found = rows(
        cx.c,
        "SELECT call, band, COUNT(DISTINCT at) n, MAX(at) last FROM digital_messages WHERE at >= ? AND call IS NOT NULL GROUP BY call, band HAVING n >= 2",
        [from],
        |r| {
            Ok((
                text(r, 0)?,
                text(r, 1)?,
                super::int(r, 2)?,
                super::int(r, 3)?,
            ))
        },
    )?;
    let mut items: Vec<Item> = vec![];
    let cty_ = cty(cx);
    for (call, band, n, last) in found {
        if split_call(&call).0 == split_call(me).0 || worked_on_band(cx, &call, &band)? {
            continue;
        }
        let why = why_for(cx, &call, &band, None)?;
        let why: Vec<_> = why
            .iter()
            .filter(|x| x.kind != Kind::Call)
            .cloned()
            .collect();
        let Some(first) = why.first() else { continue };
        items.push(Item {
            entity: cty_.resolve(&call).map_or(String::new(), |r| r.entity),
            why: first.text.clone(),
            times: n,
            last,
            w: award_weight(&why),
            call,
            band,
        });
    }
    items.sort_by(|a, b| b.w.total_cmp(&a.w).then_with(|| b.times.cmp(&a.times)));
    // one line per country or state on a band, not one per station
    let mut seen = HashSet::new();
    items.retain(|i| seen.insert(format!("{}|{}", i.why, i.band)));
    items.truncate(100);
    let mut out = vec![];
    for i in items {
        let h = row(
            cx.c,
            "SELECT snr, MAX(at) at FROM psk_reports WHERE call = ? AND rx_call = ? AND at >= ? AND upper(band) = ?",
            params![me, i.call, (from / 1000.0).floor() as i64, i.band],
            |r| Ok((number(r, 0)?, number(r, 1)?)),
        )?;
        let hears = match h {
            Some((snr, Some(at))) if at != 0.0 => Some(format!(
                "heard you{}",
                snr.map_or(String::new(), |s| format!(" at {}", number_to_string(s)))
            )),
            _ => None,
        };
        out.push(json!({
            "call": i.call, "entity": i.entity, "why": i.why, "band": i.band, "times": i.times,
            "hears": hears, "usually": usual_hours(cx, &i.call, &i.band)?, "last": w1giv_core::log::iso_from_ms(i.last),
        }));
    }
    Ok(json!({ "from": w1giv_core::log::iso_from_ms(from as i64), "items": out }))
}

/// The hours (UTC) a station has been decoded in on three days or more: "13 to 15 UTC". None while that is too thin.
pub fn usual_hours(cx: &Ctx, call: &str, band: &str) -> R<Option<String>> {
    let hours = rows(
        cx.c,
        "SELECT DISTINCT at / 3600000 AS h FROM digital_messages WHERE call = ? AND at >= ? AND band = ?",
        params![call, cx.now - 90 * 86_400_000, band],
        |r| super::int(r, 0),
    )?;
    let mut days: [HashSet<i64>; 24] = std::array::from_fn(|_| HashSet::new());
    for h in hours {
        days[h.rem_euclid(24) as usize].insert(h.div_euclid(24));
    }
    let on: Vec<bool> = days.iter().map(|d| d.len() >= 3).collect();
    if !on.iter().any(|&x| x) {
        return Ok(None);
    }
    if on.iter().all(|&x| x) {
        return Ok(Some("at any hour".into()));
    }
    let p = |x: usize| format!("{:02}", x % 24);
    let mut spans = vec![];
    for h in 0..24 {
        if !on[h] || on[(h + 23) % 24] {
            continue;
        }
        let mut e = h;
        while on[(e + 1) % 24] {
            e += 1;
        }
        spans.push(format!("{} to {}", p(h), p(e + 1)));
    }
    Ok(Some(format!("{} UTC", spans.join(", "))))
}
