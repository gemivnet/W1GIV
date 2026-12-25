//! The reads of the nets feature (`src/features/nets.ts`): the directory, the owner's own nets and skeds, check-ins, the
//! hamfest list, "up next" and the calendar. The tables are filled by the TypeScript server (the sheets' fetch, the writes);
//! this only reads them. What it cannot answer exactly as the TypeScript server does, it passes on: satellite passes in the
//! calendar while the TypeScript server keeps them (this one does not own the unit `sats`), a time zone it does not know, a
//! limit that is not a whole number.

use crate::db::{has_table, query_get};
use crate::respond::Reply;
use crate::routes::Req;
use crate::routes::feature::{Cx, R, Stop, ok, write};
use crate::routes::write::Out;
use crate::state::AppState;
use axum::http::Method;
use chrono_tz::Tz;
use rusqlite::OptionalExtension;
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use w1giv_core::jsutil;
use w1giv_core::log::js_string;
use w1giv_core::nets::{self as n, Rule};

type Obj = Map<String, Value>;

fn val(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => serde_json::to_value(jsutil::Num(f)).unwrap_or(Value::Null),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
    }
}

/// A row as an object, columns in table order (`SELECT *`).
fn row_obj(r: &rusqlite::Row<'_>) -> rusqlite::Result<Obj> {
    let mut m = Obj::new();
    for (i, name) in r.as_ref().column_names().enumerate() {
        m.insert(name.to_string(), val(r.get_ref(i)?));
    }
    Ok(m)
}

fn rows(c: &Connection, sql: &str, p: impl rusqlite::Params) -> rusqlite::Result<Vec<Obj>> {
    c.prepare(sql)?.query_map(p, row_obj)?.collect()
}

fn s<'a>(o: &'a Obj, k: &str) -> &'a str {
    o.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

/// `Date.parse` of the stamps the log holds (ISO with a zone, a bare date-time, a date).
fn date_parse(t: &str) -> Option<i64> {
    w1giv_core::adif::iso_ms(t).or_else(|| {
        if n::is_date(t) {
            Some(n::utc_of(t))
        } else {
            None
        }
    })
}

/// What the zones of this server are: the calendar's (the server's `TZ`, else UTC) and the sheets' (`W1GIV_DIRECTORY_TZ`,
/// else the calendar's). None when a name is set that this server's table does not know (the TypeScript server's `Intl` may).
struct Zones {
    cal: Tz,
    cal_name: String,
    dir: Tz,
}

fn zones(app: &AppState) -> Option<Zones> {
    let pick = |v: Option<String>, fallback: (Tz, String)| -> Option<(Tz, String)> {
        match v.filter(|v| !v.is_empty()) {
            None => Some(fallback),
            Some(name) => n::zone(&name).map(|z| (z, name)),
        }
    };
    let utc = (n::zone("Etc/UTC")?, "Etc/UTC".to_string());
    let cal = pick(app.settings.get("TZ"), utc)?;
    let dir = pick(
        app.settings.var("W1GIV_DIRECTORY_TZ").map(String::from),
        cal.clone(),
    )?;
    Some(Zones {
        cal: cal.0,
        cal_name: cal.1,
        dir: dir.0,
    })
}

// ── the directory ───────────────────────────────────────────────────────────────────────────────────────────────

struct Net {
    key: String,
    day: String,
    time: String,
    name: String,
    sponsor: String,
    location: String,
    typ: String,
    freqs: Vec<Obj>,
    info: String,
    last_checked: String,
    rule: Rule,
    flagged: bool,
}

fn all_nets(c: &Connection) -> Option<Vec<Net>> {
    let mut out = vec![];
    for r in rows(c, "SELECT * FROM nets_directory ORDER BY row", [])
        .ok()?
        .iter()
    {
        let freqs: Value = serde_json::from_str(s(r, "freqs")).ok()?;
        let rule = Rule::from_json(&serde_json::from_str::<Value>(s(r, "rule")).ok()?)?;
        out.push(Net {
            key: s(r, "key").into(),
            day: s(r, "day").into(),
            time: s(r, "time").into(),
            name: s(r, "name").into(),
            sponsor: s(r, "sponsor").into(),
            location: s(r, "location").into(),
            typ: s(r, "type").into(),
            freqs: freqs
                .as_array()?
                .iter()
                .map(|f| f.as_object().cloned())
                .collect::<Option<_>>()?,
            info: s(r, "info").into(),
            last_checked: s(r, "last_checked").into(),
            rule,
            flagged: r.get("flagged").and_then(|v| v.as_i64()).unwrap_or(0) != 0,
        });
    }
    Some(out)
}

fn net_time(x: &Net) -> Option<String> {
    x.rule
        .time()
        .map(String::from)
        .or_else(|| n::parse_time(Some(&x.time)))
}

struct Entry {
    json: Obj,
    freq_text: Vec<(String, String)>,
    links: Vec<String>,
    bands: Vec<String>,
}

fn entry(x: &Net, followed: &HashSet<String>) -> Entry {
    let mut freqs = vec![];
    let mut texts = vec![];
    let mut bands: Vec<String> = vec![];
    for f in &x.freqs {
        let text = n::freq_text(s(f, "freq"), s(f, "offset"), s(f, "pl"));
        let band = w1giv_core::qso::band_from_freq(Some(jsutil::trim(s(f, "freq"))));
        let mut m = f.clone();
        m.insert("text".into(), text.clone().into());
        if let Some(b) = band {
            m.insert("band".into(), b.into());
            if !bands.iter().any(|x| x == b) {
                bands.push(b.into());
            }
        }
        texts.push((text, s(f, "label").to_string()));
        freqs.push(Value::Object(m));
    }
    let mut links: Vec<String> = vec![];
    for l in std::iter::once(x.info.as_str())
        .chain(x.freqs.iter().map(|f| s(f, "link")))
        .filter_map(n::link_of)
    {
        if !links.contains(&l) {
            links.push(l);
        }
    }
    let mut m = Obj::new();
    m.insert("key".into(), x.key.clone().into());
    m.insert("name".into(), x.name.clone().into());
    m.insert("day".into(), x.day.clone().into());
    m.insert("time".into(), x.time.clone().into());
    m.insert(
        "at".into(),
        net_time(x).map(Value::String).unwrap_or(Value::Null),
    );
    m.insert("sponsor".into(), x.sponsor.clone().into());
    m.insert("location".into(), x.location.clone().into());
    m.insert("type".into(), x.typ.clone().into());
    m.insert("freqs".into(), Value::Array(freqs));
    m.insert("bands".into(), json!(bands));
    m.insert("info".into(), x.info.clone().into());
    m.insert("links".into(), json!(links));
    m.insert("lastChecked".into(), x.last_checked.clone().into());
    m.insert("schedule".into(), x.rule.kind().into());
    m.insert("flagged".into(), x.flagged.into());
    m.insert("following".into(), followed.contains(&x.key).into());
    Entry {
        json: m,
        freq_text: texts,
        links,
        bands,
    }
}

fn followed_keys(c: &Connection) -> Option<HashSet<String>> {
    Some(
        rows(c, "SELECT key FROM nets_follows", [])
            .ok()?
            .iter()
            .map(|r| s(r, "key").to_string())
            .collect(),
    )
}

/// `sourceState`.
fn source_state(app: &AppState, c: &Connection, source: &str) -> Option<Value> {
    let env = if source == "directory" {
        "W1GIV_NET_DIRECTORY_CSV"
    } else {
        "W1GIV_HAMFEST_CSV"
    };
    let r = rows(c, "SELECT * FROM nets_sources WHERE source = ?", [source]).ok()?;
    let r = r.first();
    let g = |k: &str| r.and_then(|r| r.get(k)).cloned().unwrap_or(Value::Null);
    Some(json!({
        "configured": app.settings.get(env).is_some_and(|v| !v.is_empty()),
        "attemptedAt": g("attempted_at"), "okAt": g("ok_at"), "error": g("error"), "rows": g("rows"), "updated": g("updated"),
    }))
}

fn directory(c: &Connection, q: &[(String, String)]) -> Option<Value> {
    let followed = followed_keys(c)?;
    let mut list: Vec<(Net, Entry)> = all_nets(c)?
        .into_iter()
        .map(|x| {
            let e = entry(&x, &followed);
            (x, e)
        })
        .collect();
    let text = query_get(q, "q").map(|t| jsutil::trim(&t).to_lowercase());
    if let Some(t) = text.filter(|t| !t.is_empty()) {
        list.retain(|(x, e)| {
            let mut parts = vec![
                x.name.clone(),
                x.sponsor.clone(),
                x.location.clone(),
                x.typ.clone(),
                x.day.clone(),
                x.info.clone(),
            ];
            parts.extend(
                x.freqs
                    .iter()
                    .map(|f| format!("{} {} {}", s(f, "freq"), s(f, "label"), s(f, "location"))),
            );
            let _ = e;
            parts.join(" ").to_lowercase().contains(&t)
        });
    }
    if let Some(day) = query_get(q, "day").filter(|d| !d.is_empty()) {
        let d: i64 = if day.len() == 1 && day.as_bytes()[0].is_ascii_digit() {
            (day.as_bytes()[0] - b'0') as i64
        } else {
            let three: String = day.to_lowercase().chars().take(3).collect();
            ["sun", "mon", "tue", "wed", "thu", "fri", "sat"]
                .iter()
                .position(|x| *x == three)
                .map(|i| i as i64)
                .unwrap_or(-1)
        };
        if d >= 0 {
            list.retain(|(x, _)| n::rule_weekday(&x.rule, d));
        }
    }
    if let Some(band) = query_get(q, "band").filter(|b| !b.is_empty()) {
        let b = band.to_lowercase();
        list.retain(|(_, e)| e.bands.iter().any(|x| x.to_lowercase() == b));
    }
    Some(Value::Array(
        list.into_iter()
            .map(|(_, e)| Value::Object(e.json))
            .collect(),
    ))
}

// ── hamfests ────────────────────────────────────────────────────────────────────────────────────────────────────

struct Hamfest {
    key: String,
    state: String,
    date_text: String,
    start: Option<String>,
    end: Option<String>,
    time: String,
    name: String,
    location: String,
    address: String,
    price: String,
    website: String,
    comment: String,
    cancelled: bool,
}

fn hamfest_list(c: &Connection) -> Option<Vec<Hamfest>> {
    let opt = |r: &Obj, k: &str| r.get(k).and_then(|v| v.as_str()).map(String::from);
    Some(
        rows(
            c,
            "SELECT * FROM nets_hamfests ORDER BY start IS NULL, start, row",
            [],
        )
        .ok()?
        .iter()
        .map(|r| Hamfest {
            key: s(r, "key").into(),
            state: s(r, "state").into(),
            date_text: s(r, "date_text").into(),
            start: opt(r, "start"),
            end: opt(r, "end"),
            time: s(r, "time").into(),
            name: s(r, "name").into(),
            location: s(r, "location").into(),
            address: s(r, "address").into(),
            price: s(r, "price").into(),
            website: s(r, "website").into(),
            comment: s(r, "comment").into(),
            cancelled: r.get("cancelled").and_then(|v| v.as_i64()).unwrap_or(0) != 0,
        })
        .collect(),
    )
}

fn hamfest_json(h: &Hamfest) -> Value {
    let mut m = Obj::new();
    let opt = |v: &Option<String>| v.clone().map(Value::String).unwrap_or(Value::Null);
    m.insert("key".into(), h.key.clone().into());
    m.insert("state".into(), h.state.clone().into());
    m.insert("dateText".into(), h.date_text.clone().into());
    m.insert("start".into(), opt(&h.start));
    m.insert("end".into(), opt(&h.end));
    m.insert("time".into(), h.time.clone().into());
    m.insert("name".into(), h.name.clone().into());
    m.insert("location".into(), h.location.clone().into());
    m.insert("address".into(), h.address.clone().into());
    m.insert("price".into(), h.price.clone().into());
    m.insert("website".into(), h.website.clone().into());
    if let Some(l) = n::link_of(&h.website) {
        m.insert("link".into(), l.into());
    }
    m.insert("comment".into(), h.comment.clone().into());
    m.insert("cancelled".into(), h.cancelled.into());
    Value::Object(m)
}

// ── the owner's nets ────────────────────────────────────────────────────────────────────────────────────────────

struct Mine {
    id: i64,
    kind: String,
    name: String,
    recurrence: String,
    time: String,
    duration_min: Option<i64>,
    following: bool,
    created_at: String,
    json: Obj,
}

fn mine(c: &Connection) -> Option<Vec<Mine>> {
    Some(
        rows(c, "SELECT * FROM nets_mine ORDER BY kind, name", [])
            .ok()?
            .into_iter()
            .map(|r| {
                let kind = if s(&r, "kind") == "sked" {
                    "sked"
                } else {
                    "net"
                };
                let g = |k: &str| r.get(k).cloned().unwrap_or(Value::Null);
                let following = r.get("following").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
                let mut m = Obj::new();
                m.insert("id".into(), g("id"));
                m.insert("kind".into(), kind.into());
                for (k, col) in [
                    ("name", "name"),
                    ("freq", "freq"),
                    ("mode", "mode"),
                    ("tone", "tone"),
                    ("recurrence", "recurrence"),
                    ("time", "time"),
                    ("durationMin", "duration_min"),
                    ("ncs", "ncs"),
                    ("reminderMin", "reminder_min"),
                    ("notes", "notes"),
                    ("status", "status"),
                ] {
                    m.insert(k.into(), g(col));
                }
                m.insert("following".into(), following.into());
                m.insert("createdAt".into(), g("created_at"));
                m.insert("updatedAt".into(), g("updated_at"));
                m.insert(
                    "rule".into(),
                    n::parse_rule(s(&r, "recurrence")).kind().into(),
                );
                Mine {
                    id: r.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
                    kind: kind.into(),
                    name: s(&r, "name").into(),
                    recurrence: s(&r, "recurrence").into(),
                    time: s(&r, "time").into(),
                    duration_min: r.get("duration_min").and_then(|v| v.as_i64()),
                    following,
                    created_at: s(&r, "created_at").into(),
                    json: m,
                }
            })
            .collect(),
    )
}

// ── the calendar ────────────────────────────────────────────────────────────────────────────────────────────────

struct Series {
    source: &'static str,
    reference: String,
    kind: String,
    title: String,
    rule: Rule,
    time: Option<String>,
    tz: Tz,
    duration_min: Option<i64>,
    since: String,
    base: Obj,
}

fn series(app: &AppState, c: &Connection, z: &Zones, all: bool) -> Option<Vec<Series>> {
    let _ = app;
    let mut out = vec![];
    let follows: HashMap<String, String> = rows(c, "SELECT key, followed_at FROM nets_follows", [])
        .ok()?
        .iter()
        .map(|r| (s(r, "key").to_string(), s(r, "followed_at").to_string()))
        .collect();
    let followed: HashSet<String> = follows.keys().cloned().collect();
    for x in all_nets(c)? {
        if !followed.contains(&x.key) && !(all && net_time(&x).is_some()) {
            continue;
        }
        let e = entry(&x, &followed);
        let mut b = Obj::new();
        b.insert("following".into(), followed.contains(&x.key).into());
        if let Some((t, _)) = e.freq_text.first() {
            b.insert("freq".into(), t.clone().into());
        }
        b.insert(
            "freqs".into(),
            json!(
                e.freq_text
                    .iter()
                    .map(|(t, l)| if l.is_empty() {
                        t.clone()
                    } else {
                        format!("{t} ({l})")
                    })
                    .collect::<Vec<_>>()
            ),
        );
        b.insert("sponsor".into(), x.sponsor.clone().into());
        b.insert("location".into(), x.location.clone().into());
        b.insert("type".into(), x.typ.clone().into());
        b.insert("info".into(), x.info.clone().into());
        b.insert("links".into(), json!(e.links));
        b.insert("schedule".into(), x.day.clone().into());
        out.push(Series {
            source: "directory",
            reference: x.key.clone(),
            kind: "net".into(),
            title: x.name.clone(),
            time: net_time(&x),
            rule: x.rule,
            tz: z.dir,
            duration_min: None,
            since: follows.get(&x.key).cloned().unwrap_or_default(),
            base: b,
        });
    }
    for m in mine(c)? {
        if !m.following {
            continue;
        }
        let mut b = Obj::new();
        let g = |k: &str| m.json.get(k).cloned().unwrap_or(Value::Null);
        b.insert("following".into(), true.into());
        for k in [
            "freq",
            "mode",
            "tone",
            "ncs",
            "reminderMin",
            "notes",
            "status",
        ] {
            b.insert(k.into(), g(k));
        }
        b.insert("schedule".into(), m.recurrence.clone().into());
        out.push(Series {
            source: "mine",
            reference: m.id.to_string(),
            kind: m.kind.clone(),
            title: m.name.clone(),
            rule: n::parse_rule(&m.recurrence),
            time: (!m.time.is_empty()).then(|| m.time.clone()),
            tz: z.cal,
            duration_min: m.duration_min,
            since: m.created_at.clone(),
            base: b,
        });
    }
    Some(out)
}

/// One series' occurrences between two calendar-zone dates, as calendar events.
fn series_events(sr: &Series, from: &str, to: &str, zone: Tz) -> Vec<Obj> {
    // expand a day wider in the series' own zone, then keep what lands inside the range in the calendar zone
    n::expand(
        &sr.rule,
        sr.time.as_deref(),
        &n::add_days(from, -1),
        &n::add_days(to, 1),
        sr.tz,
    )
    .into_iter()
    .filter_map(|o| {
        let date = match o.start {
            Some(t) => n::local_date(t, zone),
            None => o.date.clone(),
        };
        if date.as_str() < from || date.as_str() > to {
            return None;
        }
        let time = o.start.map(|t| n::local_time(t, zone));
        let start = o.start.map(w1giv_core::log::iso_from_ms);
        let end = match (o.start, sr.duration_min) {
            (Some(t), Some(d)) if d != 0 => Some(w1giv_core::log::iso_from_ms(t + d * 60_000)),
            _ => None,
        };
        let occurrence = start.clone().unwrap_or_else(|| o.date.clone());
        let mut e = sr.base.clone();
        let id = format!("{}:{}:{}", sr.source, sr.reference, occurrence);
        e.insert("id".into(), id.into());
        e.insert("kind".into(), sr.kind.clone().into());
        e.insert("source".into(), sr.source.into());
        e.insert("ref".into(), sr.reference.clone().into());
        e.insert("title".into(), sr.title.clone().into());
        e.insert("date".into(), date.into());
        e.insert(
            "time".into(),
            time.map(Value::String).unwrap_or(Value::Null),
        );
        e.insert(
            "start".into(),
            start.map(Value::String).unwrap_or(Value::Null),
        );
        e.insert("end".into(), end.map(Value::String).unwrap_or(Value::Null));
        e.insert("occurrence".into(), occurrence.into());
        Some(e)
    })
    .collect()
}

fn checkins_for(c: &Connection, source: &str, reference: &str) -> Option<Vec<Obj>> {
    rows(
        c,
        "SELECT * FROM nets_checkins WHERE source = ? AND ref = ? ORDER BY at",
        [source, reference],
    )
    .ok()
}

/// "14 of last 16": check-ins among the last 16 past occurrences (looking back up to 26 weeks), counting only occurrences
/// since the net was added or followed (or since the first check-in, if that is earlier). None: a stamp that is no date.
fn checkin_stats(sr: &Series, list: &[Obj], now: i64, zone: Tz) -> Option<Value> {
    let today = n::local_date(now, zone);
    let mut stamps: Vec<String> = vec![sr.since.clone()];
    stamps.extend(list.iter().map(|c| s(c, "occurrence").to_string()));
    stamps.extend(list.iter().map(|c| s(c, "at").to_string()));
    // the default sort: by UTF-16 code units
    stamps.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let since_day = n::local_date(date_parse(&stamps[0])?, zone);
    let mut past: Vec<Obj> = series_events(sr, &n::add_days(&today, -182), &today, zone)
        .into_iter()
        .filter(|e| {
            s(e, "date") >= since_day.as_str()
                && match e.get("start").and_then(|v| v.as_str()) {
                    Some(st) => date_parse(st).is_some_and(|t| t <= now),
                    None => s(e, "date") <= today.as_str(),
                }
        })
        .collect();
    if past.len() > 16 {
        past.drain(..past.len() - 16);
    }
    let occ: HashSet<&str> = list.iter().map(|c| s(c, "occurrence")).collect();
    Some(json!({
        "count": past.iter().filter(|e| occ.contains(s(e, "occurrence"))).count(),
        "of": past.len(),
        "last": list.last().map(|c| c.get("at").cloned().unwrap_or(Value::Null)).unwrap_or(Value::Null),
    }))
}

fn hamfest_events(list: &[Hamfest], from: &str, to: &str) -> Vec<Obj> {
    list.iter()
        .filter_map(|h| {
            let (start, end) = (h.start.as_deref()?, h.end.as_deref()?);
            if start.is_empty() || end.is_empty() || end < from || start > to {
                return None;
            }
            let mut m = Obj::new();
            m.insert("id".into(), format!("hamfest:{}", h.key).into());
            m.insert("kind".into(), "hamfest".into());
            m.insert("source".into(), "hamfest".into());
            m.insert("ref".into(), h.key.clone().into());
            m.insert("title".into(), h.name.clone().into());
            m.insert("date".into(), start.into());
            if end != start {
                m.insert("endDate".into(), end.into());
            }
            m.insert(
                "time".into(),
                n::first_time(&h.time)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            m.insert("start".into(), Value::Null);
            m.insert("end".into(), Value::Null);
            m.insert("occurrence".into(), start.into());
            m.insert("location".into(), h.location.clone().into());
            m.insert("address".into(), h.address.clone().into());
            m.insert("price".into(), h.price.clone().into());
            m.insert("timeText".into(), h.time.clone().into());
            m.insert(
                "links".into(),
                json!(n::link_of(&h.website).into_iter().collect::<Vec<_>>()),
            );
            m.insert("cancelled".into(), h.cancelled.into());
            m.insert("info".into(), h.comment.clone().into());
            m.insert("schedule".into(), h.date_text.clone().into());
            Some(m)
        })
        .collect()
}

fn contest_events(
    items: &[w1giv_core::contests::Contest],
    from: &str,
    to: &str,
    zone: Tz,
) -> Option<Vec<Obj>> {
    let mut out = vec![];
    for cn in items.iter().filter(|c| c.major) {
        let Some(start) = &cn.start else { continue };
        let st = date_parse(start)?;
        let en = match &cn.end {
            Some(e) => date_parse(e)?,
            None => st,
        };
        let date = n::local_date(st, zone);
        let end_date = n::local_date(st.max(en - 1), zone);
        if end_date.as_str() < from || date.as_str() > to {
            continue;
        }
        let mut m = Obj::new();
        m.insert(
            "id".into(),
            format!("contest:{}:{}", cn.title, start).into(),
        );
        m.insert("kind".into(), "contest".into());
        m.insert("source".into(), "contest".into());
        m.insert(
            "ref".into(),
            if cn.link.is_empty() {
                cn.title.clone()
            } else {
                cn.link.clone()
            }
            .into(),
        );
        m.insert("title".into(), cn.title.clone().into());
        m.insert("date".into(), date.clone().into());
        if end_date != date {
            m.insert("endDate".into(), end_date.into());
        }
        m.insert("time".into(), n::local_time(st, zone).into());
        m.insert(
            "endTime".into(),
            if cn.end.is_some() {
                n::local_time(en, zone).into()
            } else {
                Value::Null
            },
        );
        m.insert("start".into(), start.clone().into());
        m.insert(
            "end".into(),
            cn.end.clone().map(Value::String).unwrap_or(Value::Null),
        );
        m.insert("occurrence".into(), start.clone().into());
        m.insert(
            "links".into(),
            json!(if cn.link.is_empty() {
                vec![]
            } else {
                vec![cn.link.clone()]
            }),
        );
        m.insert("timeText".into(), cn.when.clone().into());
        out.push(m);
    }
    Some(out)
}

fn order(e: &Obj) -> String {
    let time = e.get("time").and_then(|v| v.as_str()).unwrap_or("  ");
    let kind = if matches!(s(e, "kind"), "hamfest" | "contest") {
        0
    } else {
        1
    };
    format!("{} {} {} {}", s(e, "date"), time, kind, s(e, "title"))
}

/// The part of the calendar that reads the log, before the contests are asked for.
struct Half {
    from: String,
    to: String,
    today: String,
    zone: Tz,
    zone_name: String,
    events: Vec<Obj>,
    directory: Value,
    hamfests: Value,
}

fn calendar_half(app: &AppState, c: &Connection, q: &[(String, String)], now: i64) -> Option<Half> {
    let z = zones(app)?;
    let today = n::local_date(now, z.cal);
    let opt_date = |k: &str| query_get(q, k).filter(|v| !v.is_empty() && n::is_date(v));
    let mut from = opt_date("from");
    let mut to = opt_date("to");
    let f = match from.take() {
        Some(f) => f,
        None => {
            if query_get(q, "view").as_deref() == Some("month") {
                let f = format!("{}01", &today[..8]);
                if to.is_none() {
                    let next = n::add_days(&f, 40);
                    to = Some(n::add_days(&format!("{}01", &next[..8]), -1));
                }
                f
            } else {
                n::add_days(&today, -((n::weekday(&today) + 6) % 7))
            }
        }
    };
    let mut t = to.unwrap_or_else(|| n::add_days(&f, 6));
    let mut f = f;
    if t < f {
        std::mem::swap(&mut f, &mut t);
    }
    if n::day_diff(&f, &t) > 400 {
        t = n::add_days(&f, 400);
    }
    let mut events: Vec<Obj> = vec![];
    for sr in series(app, c, &z, false)? {
        let list = checkins_for(c, sr.source, &sr.reference)?;
        let mut by_occ: HashMap<String, &Obj> = HashMap::new();
        for ck in &list {
            by_occ.insert(s(ck, "occurrence").to_string(), ck);
        }
        let stats = if sr.kind == "net" {
            Some(checkin_stats(&sr, &list, now, z.cal)?)
        } else {
            None
        };
        for mut e in series_events(&sr, &f, &t, z.cal) {
            if let Some(st) = &stats {
                e.insert("checkins".into(), st.clone());
            }
            let got = by_occ
                .get(s(&e, "occurrence"))
                .map(|o| Value::Object((*o).clone()));
            e.insert("checkedIn".into(), got.unwrap_or(Value::Null));
            events.push(e);
        }
    }
    events.extend(hamfest_events(&hamfest_list(c)?, &f, &t));
    Some(Half {
        from: f,
        to: t,
        today,
        zone: z.cal,
        zone_name: z.cal_name,
        events,
        directory: source_state(app, c, "directory")?,
        hamfests: source_state(app, c, "hamfests")?,
    })
}

/// The calendar shows satellite passes for the ones with a reminder, and for all the good ones with `passes=good`. They
/// are predicted from orbital elements by the server that owns the unit `sats`.
fn wants_passes(c: &Connection, q: &[(String, String)]) -> bool {
    if query_get(q, "passes").as_deref() == Some("good") {
        return true;
    }
    has_table(c, "reminders_sats")
        && c.query_row("SELECT COUNT(*) FROM reminders_sats", [], |r| {
            r.get::<_, i64>(0)
        })
        .map(|n| n > 0)
        .unwrap_or(false)
}

/// `calendarPasses`: the reminded passes (within 2 minutes), and with `passes=good` every good one, as events.
fn pass_events(
    app: &AppState,
    c: &Connection,
    q: &[(String, String)],
    half: &Half,
    now: i64,
) -> Option<Vec<Obj>> {
    let good = query_get(q, "passes").as_deref() == Some("good");
    let picked: Vec<(i64, Option<i64>)> = if has_table(c, "reminders_sats") {
        c.prepare("SELECT norad, aos FROM reminders_sats")
            .ok()?
            .query_map([], |r| {
                Ok((r.get(0)?, w1giv_core::adif::iso_ms(&r.get::<_, String>(1)?)))
            })
            .ok()?
            .collect::<rusqlite::Result<_>>()
            .ok()?
    } else {
        vec![]
    };
    if !good && picked.is_empty() {
        return Some(vec![]);
    }
    if !has_table(c, "sats_tle") {
        return None;
    }
    let Some((_, obs)) = crate::sats::observer(app)? else {
        return Some(vec![]);
    };
    let mut out = vec![];
    for p in crate::sats::all_passes(app, c, obs, 72.0, now)? {
        let (start, end) = (p.aos_ms(), p.los_ms());
        let near = picked.iter().any(|(norad, aos)| {
            *norad == p.norad && aos.is_some_and(|a| (a - start).abs() < 120_000)
        });
        let is_good = p.max_el.0 >= 30.0 && p.active && matches!(p.kind, "FM" | "Linear");
        if !(good && is_good || near) {
            continue;
        }
        let date = n::local_date(start, half.zone);
        if date < half.from || date > half.to {
            continue;
        }
        let deg = |v: f64| jsutil::number_to_string(jsutil::round(v));
        let mut m = Obj::new();
        m.insert("id".into(), format!("sat:{}", p.id).into());
        m.insert("kind".into(), "sat".into());
        m.insert("source".into(), "sats".into());
        m.insert("ref".into(), p.norad.to_string().into());
        m.insert("title".into(), format!("{} pass", p.sat).into());
        m.insert("date".into(), date.into());
        m.insert("time".into(), n::local_time(start, half.zone).into());
        m.insert("endTime".into(), n::local_time(end, half.zone).into());
        m.insert("start".into(), p.aos.clone().into());
        m.insert("end".into(), p.los.clone().into());
        m.insert("occurrence".into(), p.aos.clone().into());
        m.insert("mode".into(), p.mode.clone().into());
        m.insert(
            "timeText".into(),
            format!(
                "Max {}°, AOS az {}°, LOS az {}°",
                deg(p.max_el.0),
                deg(p.aos_az.0),
                deg(p.los_az.0)
            )
            .into(),
        );
        m.insert("links".into(), json!([]));
        out.push(m);
    }
    Some(out)
}

/// The nets, skeds and hamfests of the calendar between the day of `now` and the day of `end`, in the calendar's order
/// (what reminders look through).
pub(crate) fn upcoming_events(
    app: &AppState,
    c: &Connection,
    now: i64,
    end: i64,
) -> Option<Vec<Obj>> {
    const TABLES: [&str; 6] = [
        "nets_directory",
        "nets_hamfests",
        "nets_sources",
        "nets_mine",
        "nets_follows",
        "nets_checkins",
    ];
    if TABLES.iter().any(|t| !has_table(c, t)) {
        return None;
    }
    let z = zones(app)?;
    let q = vec![
        ("from".to_string(), n::local_date(now, z.cal)),
        ("to".to_string(), n::local_date(end, z.cal)),
    ];
    if q.iter().any(|(_, d)| !n::is_date(d)) {
        return None;
    }
    let mut events = calendar_half(app, c, &q, now)?.events;
    events.sort_by(|x, y| jsutil::locale_compare(&order(x), &order(y)));
    Some(events)
}

pub fn is_path(p: &str) -> bool {
    matches!(
        p,
        "/api/nets/directory"
            | "/api/nets/mine"
            | "/api/nets/checkins"
            | "/api/hamfests"
            | "/api/nets/next"
            | "/api/nets/calendar"
    )
}

fn clock(app: &AppState) -> i64 {
    super::contests::clock_ms(app)
}

pub async fn nets(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let path = req.path.clone();
    let q = req.query.clone();
    let a = app.clone();
    let tables = [
        "nets_directory",
        "nets_hamfests",
        "nets_sources",
        "nets_mine",
        "nets_follows",
        "nets_checkins",
    ];
    let half = tokio::task::spawn_blocking(move || -> Option<Result<Reply, (Half, Vec<Obj>)>> {
        let c = a.db.ready()?;
        if tables.iter().any(|t| !has_table(&c, t)) {
            return None;
        }
        let now = clock(&a);
        match path.as_str() {
            "/api/nets/directory" => {
                let list = directory(&c, &q)?;
                Some(Ok(Reply::json(200, &json!({ "nets": list, "source": source_state(&a, &c, "directory")? }))))
            }
            "/api/nets/mine" => Some(Ok(Reply::json(
                200,
                &Value::Array(mine(&c)?.into_iter().map(|m| Value::Object(m.json)).collect()),
            ))),
            "/api/nets/checkins" => {
                // `Math.min(Number(limit ?? 100) || 100, 1000)`; a limit that is not a whole number is for the TypeScript server
                let raw = query_get(&q, "limit");
                let l = raw.as_deref().map(jsutil::number).unwrap_or(100.0);
                let l = if l.is_nan() || l == 0.0 { 100.0 } else { l };
                let l = l.min(1000.0);
                if l != l.trunc() {
                    return None;
                }
                let l = l as i64;
                let list = match (query_get(&q, "source").filter(|v| !v.is_empty()), query_get(&q, "ref").filter(|v| !v.is_empty())) {
                    (Some(sv), Some(rv)) => rows(
                        &c,
                        "SELECT * FROM nets_checkins WHERE source = ? AND ref = ? ORDER BY at DESC LIMIT ?",
                        rusqlite::params![sv, rv, l],
                    ),
                    _ => rows(&c, "SELECT * FROM nets_checkins ORDER BY at DESC LIMIT ?", [l]),
                }
                .ok()?;
                Some(Ok(Reply::json(200, &Value::Array(list.into_iter().map(Value::Object).collect()))))
            }
            "/api/hamfests" => {
                let z = zones(&a)?;
                let up = matches!(query_get(&q, "upcoming").as_deref(), Some("1" | "true"));
                let today = n::local_date(now, z.dir);
                let list: Vec<Value> = hamfest_list(&c)?
                    .iter()
                    .filter(|h| !up || h.end.as_deref().is_some_and(|e| e >= today.as_str()))
                    .map(hamfest_json)
                    .collect();
                Some(Ok(Reply::json(200, &json!({ "hamfests": list, "source": source_state(&a, &c, "hamfests")? }))))
            }
            "/api/nets/next" => {
                let z = zones(&a)?;
                // `Number(limit ?? 3) || 3`
                let raw = query_get(&q, "limit").map(|v| jsutil::number(&v)).unwrap_or(3.0);
                let limit = if raw.is_nan() || raw == 0.0 { 3.0 } else { raw };
                let all = query_get(&q, "all").as_deref() == Some("1");
                let today = n::local_date(now, z.cal);
                let mut out: Vec<Obj> = vec![];
                for sr in series(&a, &c, &z, all)? {
                    for e in series_events(&sr, &today, &n::add_days(&today, if all { 2 } else { 14 }), z.cal) {
                        let keep = match e.get("start").and_then(|v| v.as_str()) {
                            Some(st) => date_parse(st)? >= now - 30 * 60_000,
                            None => s(&e, "date") > today.as_str(),
                        };
                        if keep {
                            out.push(e);
                        }
                    }
                }
                let key = |e: &Obj| match e.get("start").and_then(|v| v.as_str()) {
                    Some(st) => st.to_string(),
                    None => format!("{}T23:59", s(e, "date")),
                };
                out.sort_by(|x, y| jsutil::locale_compare(&key(x), &key(y)));
                let mut seen: BTreeSet<String> = BTreeSet::new();
                let list: Vec<Obj> = if all {
                    out.into_iter()
                        .filter(|e| seen.insert(format!("{}:{}", s(e, "source"), s(e, "ref"))))
                        .collect()
                } else {
                    out
                };
                let take = limit.clamp(1.0, 50.0).trunc() as usize;
                Some(Ok(Reply::json(
                    200,
                    &Value::Array(list.into_iter().take(take).map(Value::Object).collect()),
                )))
            }
            "/api/nets/calendar" => {
                let want = wants_passes(&c, &q);
                if want && !crate::owns::owns(&a, "sats") {
                    return None;
                }
                let half = calendar_half(&a, &c, &q, now)?;
                let passes = if want {
                    pass_events(&a, &c, &q, &half, now)?
                } else {
                    vec![]
                };
                Some(Err((half, passes)))
            }
            _ => None,
        }
    })
    .await
    .ok()??;
    let (mut half, passes) = match half {
        Ok(r) => return Some(r),
        Err(h) => h,
    };
    // the contests: the major ones of the feed, or why there are none
    let mut error: Option<String> = None;
    match super::contests::list(app).await? {
        Ok(items) => half
            .events
            .extend(contest_events(&items, &half.from, &half.to, half.zone)?),
        Err(e) => error = Some(e),
    }
    half.events.extend(passes);
    half.events
        .sort_by(|x, y| jsutil::locale_compare(&order(x), &order(y)));
    let mut m = Obj::new();
    m.insert("from".into(), half.from.into());
    m.insert("to".into(), half.to.into());
    m.insert("today".into(), half.today.into());
    m.insert("zone".into(), half.zone_name.into());
    m.insert(
        "events".into(),
        Value::Array(half.events.into_iter().map(Value::Object).collect()),
    );
    if let Some(e) = error {
        m.insert("contestsError".into(), e.into());
    }
    m.insert("directory".into(), half.directory);
    m.insert("hamfests".into(), half.hamfests);
    let _ = half.zone;
    Some(Reply::json(200, &Value::Object(m)))
}

// ── the changes ─────────────────────────────────────────────────────────────────────────────────────────────────

/// What a change is about.
#[derive(Debug, Clone)]
enum Change {
    Follow(String),
    Unfollow(String),
    Add,
    Save(i64),
    Remove(i64),
    CheckIn,
}

fn change(method: &Method, p: &str) -> Option<Change> {
    let key = |p: &str| {
        let k = p
            .strip_prefix("/api/nets/directory/")?
            .strip_suffix("/follow")?;
        (!k.is_empty()
            && k.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
        .then(|| k.to_string())
    };
    let id = |p: &str| super::feature::id_of(p.strip_prefix("/api/nets/mine/")?);
    match *method {
        Method::POST if p == "/api/nets/mine" => Some(Change::Add),
        Method::POST if p == "/api/nets/checkins" => Some(Change::CheckIn),
        Method::POST => key(p).map(Change::Follow),
        Method::PUT => id(p).map(Change::Save),
        Method::DELETE => key(p)
            .map(Change::Unfollow)
            .or_else(|| id(p).map(Change::Remove)),
        _ => None,
    }
}

pub fn is_write(req: &Req) -> bool {
    change(&req.method, &req.path).is_some()
}

/// `String(v ?? '').trim().slice(0, max)`.
fn str_of(v: Option<&Value>, max: usize) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => jsutil::slice16(jsutil::trim(&js_string(v)), 0, max),
    }
}

/// `intOrNull`: Err is NaN.
fn int_or_null(v: Option<&Value>) -> Result<Option<i64>, ()> {
    let n = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.is_empty() => return Ok(None),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(v) => jsutil::number(&js_string(v)),
    };
    // (past 1e15 a number of minutes means nothing: refused like a negative one)
    if (0.0..=1e15).contains(&n) {
        Ok(Some((n + 0.5).floor() as i64))
    } else {
        Err(())
    }
}

/// `checkIn` and `mineValues` refusals: 422 with the list.
fn problems(list: Vec<String>) -> Reply {
    Reply::json(422, &json!({ "error": list.join("; "), "problems": list }))
}

struct Values {
    text: [String; 4],
    recurrence: String,
    time: String,
    duration_min: Option<i64>,
    ncs: String,
    reminder_min: Option<i64>,
    notes: String,
    status: String,
    following: bool,
    kind: String,
}

/// `mineValues`: what is stored, or what is wrong. An update changes only the fields it sends.
fn mine_values(b: &Obj, prev: Option<&Obj>) -> Result<Values, Vec<String>> {
    let pick = |k: &str, fallback: Value| -> Value {
        match b.get(k) {
            Some(v) => v.clone(),
            None => prev.map_or(fallback, |p| p.get(k).cloned().unwrap_or(Value::Null)),
        }
    };
    let text = |k: &str, max: usize| str_of(Some(&pick(k, "".into())), max);
    let mut bad = vec![];
    let kind = str_of(Some(&pick("kind", "net".into())), 500);
    if kind != "net" && kind != "sked" {
        bad.push("kind must be net or sked".to_string());
    }
    let name = text("name", 120);
    if name.is_empty() {
        bad.push("name is required".into());
    }
    let recurrence = text("recurrence", 120);
    if recurrence.is_empty() {
        bad.push(
            "recurrence is required (e.g. \"Tuesday\", \"1st & 3rd Sunday\", or a date for a sked)"
                .into(),
        );
    } else if n::parse_rule(&recurrence).kind() == "unparsed" {
        bad.push(format!("recurrence \"{recurrence}\" is not understood"));
    }
    let raw_time = text("time", 20);
    let time = if raw_time.is_empty() {
        Some(String::new())
    } else {
        n::parse_time(Some(&raw_time))
    };
    if time.is_none() {
        bad.push(format!(
            "time \"{raw_time}\" is not a time (use 20:00 or 8:00PM)"
        ));
    }
    let duration = int_or_null(Some(&pick("durationMin", Value::Null)));
    let reminder = int_or_null(Some(&pick("reminderMin", Value::Null)));
    if duration.is_err() {
        bad.push("durationMin must be a whole number of minutes".into());
    }
    if reminder.is_err() {
        bad.push("reminderMin must be a whole number of minutes".into());
    }
    let status = text("status", 20).to_lowercase();
    if !status.is_empty() && !["proposed", "confirmed", "cancelled"].contains(&status.as_str()) {
        bad.push("status must be proposed, confirmed or cancelled".into());
    }
    if !bad.is_empty() {
        return Err(bad);
    }
    let following = pick("following", true.into());
    let following = !(following == Value::Bool(false)
        || following.as_str() == Some("false")
        || following.as_f64() == Some(0.0));
    Ok(Values {
        text: [name, text("freq", 60), text("mode", 30), text("tone", 30)],
        recurrence,
        time: time.unwrap_or_default(),
        duration_min: duration.unwrap_or_default(),
        ncs: text("ncs", 60).to_uppercase(),
        reminder_min: reminder.unwrap_or_default(),
        notes: text("notes", 2000),
        status,
        following,
        kind,
    })
}

fn mine_one(c: &Connection, id: i64) -> R<Option<Obj>> {
    Ok(mine(c)
        .ok_or(Stop::Forward)?
        .into_iter()
        .find(|m| m.id == id)
        .map(|m| m.json))
}

fn save_mine(cx: &Cx, v: &Values, id: Option<i64>) -> R<Reply> {
    let now = w1giv_core::log::iso_from_ms(cx.clock);
    let [name, freq, mode, tone] = &v.text;
    let following = i64::from(v.following);
    let id = match id {
        None => {
            cx.c().execute(
                "INSERT INTO nets_mine (kind, name, freq, mode, tone, recurrence, time, duration_min, ncs, reminder_min, notes, status, following, updated_at, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![v.kind, name, freq, mode, tone, v.recurrence, v.time, v.duration_min, v.ncs, v.reminder_min, v.notes, v.status, following, now, now],
            )?;
            cx.c().last_insert_rowid()
        }
        Some(id) => {
            cx.c().execute(
                "UPDATE nets_mine SET kind = ?, name = ?, freq = ?, mode = ?, tone = ?, recurrence = ?, time = ?, duration_min = ?, ncs = ?,
                 reminder_min = ?, notes = ?, status = ?, following = ?, updated_at = ? WHERE id = ?",
                rusqlite::params![v.kind, name, freq, mode, tone, v.recurrence, v.time, v.duration_min, v.ncs, v.reminder_min, v.notes, v.status, following, now, id],
            )?;
            id
        }
    };
    Ok(ok(Value::Object(
        mine_one(cx.c(), id)?.ok_or(Stop::Forward)?,
    )))
}

/// `checkIn`: one check-in for an occurrence; a second call adds the heard list and notes to it.
fn check_in(cx: &Cx, b: &Obj) -> R<Reply> {
    let source = str_of(b.get("source"), 500);
    let reference = str_of(b.get("ref"), 500);
    let now = w1giv_core::log::iso_from_ms(cx.clock);
    let mut occurrence = str_of(b.get("occurrence"), 40);
    if occurrence.is_empty() {
        occurrence = now.clone();
    }
    let mut bad = vec![];
    if source != "directory" && source != "mine" {
        bad.push("source must be directory or mine".to_string());
    }
    if reference.is_empty() {
        bad.push("ref is required".into());
    }
    let mut name = str_of(b.get("name"), 200);
    if source == "directory" && !reference.is_empty() {
        let found: Option<String> = cx
            .c()
            .query_row(
                "SELECT name FROM nets_directory WHERE key = ?",
                [&reference],
                |r| r.get(0),
            )
            .optional()?;
        match found {
            Some(n) => name = n,
            None => bad.push("no such directory net".into()),
        }
    }
    if source == "mine" && !reference.is_empty() {
        let n = jsutil::number(&reference);
        let found = if n == n.trunc() && n.abs() < 1e15 {
            mine_one(cx.c(), n as i64)?
        } else {
            None
        };
        match found {
            Some(m) => name = s(&m, "name").to_string(),
            None => bad.push("no such net".into()),
        }
    }
    if !bad.is_empty() {
        return Ok(problems(bad));
    }
    let heard = str_of(b.get("heard"), 20_000);
    let notes = str_of(b.get("notes"), 2000);
    let prev = rows(
        cx.c(),
        "SELECT * FROM nets_checkins WHERE source = ? AND ref = ? AND occurrence = ? ORDER BY id DESC LIMIT 1",
        [&source, &reference, &occurrence],
    )?
    .pop();
    let id = match prev {
        Some(p) => {
            let id = p.get("id").and_then(Value::as_i64).ok_or(Stop::Forward)?;
            let heard = if heard.is_empty() {
                s(&p, "heard").to_string()
            } else {
                heard
            };
            let notes = if notes.is_empty() {
                s(&p, "notes").to_string()
            } else {
                notes
            };
            cx.c().execute(
                "UPDATE nets_checkins SET heard = ?, notes = ? WHERE id = ?",
                rusqlite::params![heard, notes, id],
            )?;
            id
        }
        None => {
            cx.c().execute(
                "INSERT INTO nets_checkins (at, source, ref, name, occurrence, heard, notes) VALUES (?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![now, source, reference, name, occurrence, heard, notes],
            )?;
            cx.c().last_insert_rowid()
        }
    };
    let row = rows(cx.c(), "SELECT * FROM nets_checkins WHERE id = ?", [id])?
        .pop()
        .ok_or(Stop::Forward)?;
    Ok(ok(Value::Object(row)))
}

/// `ctx.body()` and `obj()`: an object, or nothing. A body this server cannot read goes to the TypeScript server, as
/// does a NUL (node cuts stored text there).
fn body_obj(ct: Option<&str>, body: &[u8]) -> R<Obj> {
    let json_type = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    if !json_type || body.is_empty() {
        return Ok(Obj::new());
    }
    let text = String::from_utf8_lossy(body);
    let v: Value = serde_json::from_str(&text).map_err(|_| Stop::Forward)?;
    if text.contains("\\u0000") {
        return Err(Stop::Forward);
    }
    Ok(match v {
        Value::Object(m) => m,
        _ => Obj::new(),
    })
}

/// A change of the nets pages, answered here or handed back.
pub async fn route_write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: Vec<u8>) -> Out {
    let Some(what) = change(&req.method, &req.path) else {
        return Out::Forward;
    };
    write(app, move |cx| {
        let c = cx.c();
        let body = || body_obj(ct.as_deref(), &body);
        match what {
            Change::Follow(key) => {
                let name: Option<String> = c
                    .query_row("SELECT name FROM nets_directory WHERE key = ?", [&key], |r| r.get(0))
                    .optional()?;
                let Some(name) = name else {
                    return Ok(Reply::json(404, &json!({ "error": "no such directory net" })));
                };
                c.execute(
                    "INSERT INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?) ON CONFLICT(key) DO NOTHING",
                    rusqlite::params![key, name, w1giv_core::log::iso_from_ms(cx.clock)],
                )?;
                Ok(ok(json!({ "key": key, "following": true })))
            }
            Change::Unfollow(key) => {
                c.execute("DELETE FROM nets_follows WHERE key = ?", [&key])?;
                Ok(ok(json!({ "key": key, "following": false })))
            }
            Change::Add => match mine_values(&body()?, None) {
                Ok(v) => save_mine(cx, &v, None),
                Err(p) => Ok(problems(p)),
            },
            Change::Save(id) => {
                let Some(prev) = mine_one(c, id)? else {
                    return Ok(Reply::json(404, &json!({ "error": "no such net" })));
                };
                match mine_values(&body()?, Some(&prev)) {
                    Ok(v) => save_mine(cx, &v, Some(id)),
                    Err(p) => Ok(problems(p)),
                }
            }
            Change::Remove(id) => {
                let n = c.execute("DELETE FROM nets_mine WHERE id = ?", [id])?;
                Ok(if n > 0 {
                    ok(json!({ "deleted": id }))
                } else {
                    Reply::json(404, &json!({ "error": "no such net" }))
                })
            }
            Change::CheckIn => check_in(cx, &body()?),
        }
    })
    .await
}
