//! `src/features/reminders.ts`, whole: it keeps choices in the log and reads the calendar. Notifications are shown by
//! the browser from `GET /api/reminders` while a page is open; no server loop sends anything. A request this cannot
//! answer exactly goes to the TypeScript server before anything is written.

use super::Req;
use super::nets::upcoming_events;
use super::sats::strict_time;
use super::write::{Out, WRITE_LOCK};
use crate::db::{has_table, query_get};
use crate::respond::Reply;
use crate::sats::clock_ms;
use crate::state::AppState;
use axum::http::Method;
use rusqlite::{Connection, TransactionBehavior, types::ValueRef};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::log::{iso_from_ms, js_key_order, js_string};

const BUSY: &str = "the log is in use by another program; try again in a moment";

pub fn is_path(p: &str) -> bool {
    matches!(p, "/api/reminders" | "/api/reminders/settings")
}

/// `/api/reminders/nets/<[\w-]+>`.
fn net_key(p: &str) -> Option<&str> {
    let k = p.strip_prefix("/api/reminders/nets/")?;
    (!k.is_empty()
        && k.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
    .then_some(k)
}

fn sat_id(p: &str) -> Option<i64> {
    let i = p.strip_prefix("/api/reminders/sats/")?;
    (!i.is_empty() && i.len() < 16 && i.bytes().all(|c| c.is_ascii_digit()))
        .then(|| i.parse().ok())
        .flatten()
}

pub fn is_write(req: &Req) -> bool {
    let p = req.path.as_str();
    (req.method == Method::PUT && net_key(p).is_some())
        || (req.method == Method::POST && p == "/api/reminders/sats")
        || (req.method == Method::DELETE && sat_id(p).is_some())
}

fn val(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => serde_json::to_value(Num(f)).unwrap_or(Value::Null),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
    }
}

/// `satReminders`: the passes still to come, soonest first.
fn sat_reminders(c: &Connection, from: i64) -> rusqlite::Result<Vec<Map<String, Value>>> {
    let mut st = c.prepare(
        "SELECT id, norad, sat, aos, los, lead_min FROM reminders_sats WHERE los >= ? ORDER BY aos",
    )?;
    st.query_map([iso_from_ms(from)], |r| {
        let mut m = Map::new();
        for (i, k) in ["id", "norad", "sat", "aos", "los", "leadMin"]
            .into_iter()
            .enumerate()
        {
            m.insert(k.into(), val(r.get_ref(i)?));
        }
        Ok(m)
    })?
    .collect()
}

fn net_leads(c: &Connection) -> rusqlite::Result<Vec<(String, Value)>> {
    c.prepare("SELECT key, lead_min FROM reminders_nets")?
        .query_map([], |r| Ok((r.get(0)?, val(r.get_ref(1)?))))?
        .collect()
}

fn text<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
    m.get(k).and_then(Value::as_str).unwrap_or("")
}

/// `upcoming`: everything with a reminder that starts in the next hours, soonest first.
fn upcoming(app: &AppState, c: &Connection, q: &[(String, String)]) -> Option<Reply> {
    let h = query_get(q, "hours").map_or(0.0, |v| jsutil::number(&v));
    let hours = if h.is_nan() || h == 0.0 { 36.0 } else { h }.min(24.0 * 14.0);
    if hours < -24.0 * 400.0 {
        return None;
    }
    let now = clock_ms(app);
    let end = now as f64 + hours * 3_600_000.0;
    let events = upcoming_events(app, c, now, end as i64)?;
    let leads: HashMap<String, Value> = net_leads(c).ok()?.into_iter().collect();
    let mut out: Vec<Map<String, Value>> = vec![];
    for e in &events {
        let kind = text(e, "kind");
        let start = text(e, "start");
        if start.is_empty() || (kind != "net" && kind != "sked") {
            continue;
        }
        let t = w1giv_core::adif::iso_ms(start)?;
        if t < now || t as f64 > end {
            continue;
        }
        let lead = if text(e, "source") == "mine" {
            e.get("reminderMin")
        } else {
            leads.get(text(e, "ref"))
        };
        let Some(lead) = lead.filter(|v| !v.is_null()) else {
            continue;
        };
        let detail: Vec<String> = ["freq", "mode", "tone"]
            .into_iter()
            .filter_map(|k| e.get(k).filter(|v| w1giv_core::log::js_truthy(v)))
            .map(js_string)
            .collect();
        let mut m = Map::new();
        m.insert(
            "id".into(),
            format!(
                "{}:{}:{}",
                text(e, "source"),
                text(e, "ref"),
                text(e, "occurrence")
            )
            .into(),
        );
        m.insert("kind".into(), kind.into());
        m.insert(
            "title".into(),
            e.get("title").cloned().unwrap_or(Value::Null),
        );
        m.insert("at".into(), start.into());
        m.insert("leadMin".into(), lead.clone());
        m.insert("detail".into(), detail.join(" ").into());
        m.insert("link".into(), "/nets".into());
        out.push(m);
    }
    for s in sat_reminders(c, now).ok()? {
        let (aos, los) = (text(&s, "aos"), text(&s, "los"));
        if w1giv_core::adif::iso_ms(aos).is_some_and(|t| t as f64 > end) {
            continue;
        }
        let mut m = Map::new();
        let norad = js_string(s.get("norad").unwrap_or(&Value::Null));
        m.insert("id".into(), format!("sat:{norad}:{aos}").into());
        m.insert("kind".into(), "sat".into());
        m.insert("title".into(), format!("{} pass", text(&s, "sat")).into());
        m.insert("at".into(), aos.into());
        m.insert(
            "leadMin".into(),
            s.get("leadMin").cloned().unwrap_or(Value::Null),
        );
        m.insert(
            "detail".into(),
            format!("until {} UTC", jsutil::slice16(los, 11, 16)).into(),
        );
        m.insert("link".into(), "/satellites".into());
        out.push(m);
    }
    out.sort_by(|a, b| jsutil::locale_compare(text(a, "at"), text(b, "at")));
    Some(Reply::json(200, &json!(out)))
}

fn settings(app: &AppState, c: &Connection) -> Option<Reply> {
    let nets: Map<String, Value> = js_key_order(net_leads(c).ok()?).into_iter().collect();
    let sats = sat_reminders(c, clock_ms(app)).ok()?;
    Some(Reply::json(200, &json!({ "nets": nets, "sats": sats })))
}

pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let (a, path, q) = (app.clone(), req.path.clone(), req.query.clone());
    tokio::task::spawn_blocking(move || {
        let c = a.db.ready()?;
        if ["reminders_nets", "reminders_sats"]
            .iter()
            .any(|t| !has_table(&c, t))
        {
            return None;
        }
        match path.as_str() {
            "/api/reminders" => upcoming(&a, &c, &q),
            "/api/reminders/settings" => settings(&a, &c),
            _ => None,
        }
    })
    .await
    .ok()?
}

/// `lead`: None for "no reminder", Err for what is refused.
fn lead(v: Option<&Value>, default: f64) -> Result<Option<i64>, ()> {
    let n = match v {
        Some(Value::Null) => return Ok(None),
        None => default,
        Some(v) => number_of(v),
    };
    if n == n.trunc() && (0.0..=1440.0).contains(&n) {
        Ok(Some(n as i64))
    } else {
        Err(())
    }
}

/// JavaScript's `Number(v)` of a JSON value.
fn number_of(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => jsutil::number(s),
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        other => jsutil::number(&js_string(other)),
    }
}

fn reply(code: u16, v: Value) -> Out {
    Out::Reply(Reply::json(code, &v), false)
}

/// The body as `c.body()` gives it. None: JSON this server cannot read the same way (or `null`, where the TypeScript
/// fails): the TypeScript server answers it.
fn body_of(ct: Option<&str>, body: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(body);
    let json = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    if !json {
        return Some(Value::String(text.into_owned()));
    }
    let v: Value = serde_json::from_str(&text).ok()?;
    (!v.is_null()).then_some(v)
}

/// What to write, checked before the log is touched.
enum Change {
    Net(String, Option<i64>),
    Add {
        norad: f64,
        sat: String,
        aos: i64,
        los: i64,
        lead: i64,
    },
    Delete(i64),
}

fn parse(req: &Req, ct: Option<&str>, body: &[u8]) -> Result<Change, Out> {
    let p = req.path.as_str();
    if req.method == Method::DELETE {
        return sat_id(p).map(Change::Delete).ok_or(Out::Forward);
    }
    let b = body_of(ct, body).ok_or(Out::Forward)?;
    if let Some(key) = net_key(p) {
        let m = lead(b.get("leadMin"), 10.0).map_err(|()| {
            reply(
                422,
                json!({ "error": "leadMin must be whole minutes, 0 to 1440, or null" }),
            )
        })?;
        return Ok(Change::Net(key.to_string(), m));
    }
    let refused = || {
        reply(
            422,
            json!({ "error": "need norad, sat, aos, los (ISO) and leadMin" }),
        )
    };
    let m = lead(b.get("leadMin"), 5.0);
    let norad = b.get("norad").map_or(f64::NAN, number_of);
    let time = |k: &str| match b.get(k) {
        None | Some(Value::Null) => Err(refused()),
        Some(v) => {
            let s = js_string(v);
            if s.is_empty() {
                Err(refused())
            } else {
                // `Date.parse` reads far more than this server does: anything else is for it to judge
                strict_time(&s).ok_or(Out::Forward)
            }
        }
    };
    let (Ok(Some(lead)), true) = (m, norad == norad.trunc()) else {
        return Err(refused());
    };
    let sat = match b.get("sat") {
        Some(Value::String(s)) if !s.is_empty() => s,
        _ => return Err(refused()),
    };
    let (aos, los) = (time("aos")?, time("los")?);
    // 60 UTF-16 units; half a character at the end is left to the TypeScript server
    let cut = jsutil::slice16(sat, 0, 60);
    if !sat.starts_with(&cut) || norad.abs() >= 9e15 {
        return Err(Out::Forward);
    }
    Ok(Change::Add {
        norad,
        sat: cut,
        aos,
        los,
        lead,
    })
}

fn apply(app: &AppState, c: &Connection, change: &Change) -> rusqlite::Result<Value> {
    match change {
        Change::Net(key, m) => {
            match m {
                None => c.execute("DELETE FROM reminders_nets WHERE key = ?", [key])?,
                Some(m) => c.execute(
                    "INSERT INTO reminders_nets (key, lead_min) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET lead_min = excluded.lead_min",
                    rusqlite::params![key, m],
                )?,
            };
            Ok(json!({ "key": key, "leadMin": m }))
        }
        Change::Add {
            norad,
            sat,
            aos,
            los,
            lead,
        } => {
            // the same pass predicted from newer elements (AOS a few seconds off) replaces the old reminder
            let iso_aos = iso_from_ms(*aos);
            let old: Vec<(i64, String)> = c
                .prepare("SELECT id, aos FROM reminders_sats WHERE norad = ?")?
                .query_map([norad], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (id, at) in old {
                if at != iso_aos
                    && w1giv_core::adif::iso_ms(&at).is_some_and(|t| (t - aos).abs() < 120_000)
                {
                    c.execute("DELETE FROM reminders_sats WHERE id = ?", [id])?;
                }
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            c.execute(
                "INSERT INTO reminders_sats (norad, sat, aos, los, lead_min, created_at) VALUES (?, ?, ?, ?, ?, ?)
                 ON CONFLICT (norad, aos) DO UPDATE SET lead_min = excluded.lead_min",
                rusqlite::params![norad, sat, iso_aos, iso_from_ms(*los), lead, iso_from_ms(now)],
            )?;
            let want = serde_json::to_value(Num(*norad)).unwrap_or(Value::Null);
            Ok(sat_reminders(c, clock_ms(app))?
                .into_iter()
                .find(|s| s.get("norad") == Some(&want) && text(s, "aos") == iso_aos)
                // the route returns null there, which is sent as { ok: true }
                .map_or_else(|| json!({ "ok": true }), Value::Object))
        }
        Change::Delete(id) => {
            c.execute("DELETE FROM reminders_sats WHERE id = ?", [id])?;
            Ok(json!({ "deleted": id }))
        }
    }
}

/// PUT /api/reminders/nets/:key, POST /api/reminders/sats, DELETE /api/reminders/sats/:id.
pub async fn write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: Vec<u8>) -> Out {
    let change = match parse(req, ct.as_deref(), &body) {
        Ok(c) => c,
        Err(out) => return out,
    };
    let _held = WRITE_LOCK.lock().await;
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let Some(mut c) = a.db.open_write() else {
            return Out::Forward;
        };
        if ["reminders_nets", "reminders_sats"]
            .iter()
            .any(|t| !has_table(&c, t))
        {
            return Out::Forward;
        }
        let done = (|| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let v = apply(&a, &tx, &change)?;
            tx.commit()?;
            Ok::<_, rusqlite::Error>(v)
        })();
        match done {
            Ok(v) => reply(200, v),
            Err(e) => {
                let m = e.to_string();
                if m.contains("database is locked") || m.contains("database table is locked") {
                    reply(503, json!({ "error": BUSY }))
                } else {
                    reply(500, json!({ "error": m }))
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| reply(500, json!({ "error": "the write stopped" })))
}
