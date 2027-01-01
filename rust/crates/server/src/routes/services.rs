//! GET /api/qrz, /api/clublog, /api/hamqth and /api/wrl: each log service's status page (linked, counts, last run, what
//! is waiting), from the state table and the records of what was sent. Never the key or token itself.
//!
//! `running` is read from the lock row the TypeScript server's runs keep in the state table (held for the whole run).

use crate::db::{self, QsoRow, has_table};
use crate::respond::Reply;
use crate::routes::otherlogs;
use crate::state::AppState;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use w1giv_core::config::Station;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::qso::upload_problem;
use w1giv_core::records::{
    Card, Row, clublog_fields, hamqth_hash_of, qrz_adif, sha1_hex, wrl_sent,
};

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `JSON.parse` then `JSON.stringify` keeps a number as JavaScript shows it (1.0 is 1).
fn norm(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            if f.is_finite() && f == f.trunc() && f.abs() < 9e15 {
                json!(f as i64)
            } else {
                serde_json::to_value(Num(f)).unwrap_or(Value::Null)
            }
        }
        Value::Array(a) => Value::Array(a.into_iter().map(norm).collect()),
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (k, norm(v))).collect()),
        other => other,
    }
}

/// `parse<T>(k)`: the state value as JSON, or null. None for text this server does not read, which TypeScript may
/// (the request is forwarded, never answered with nothing in its place).
fn parse_state(c: &Connection, k: &str) -> Option<Value> {
    match db::get_state(c, k).filter(|v| !v.is_empty()) {
        Some(v) => serde_json::from_str::<Value>(&v).ok().map(norm),
        None => Some(Value::Null),
    }
}

/// The lock row of a run in progress (held under 120 minutes).
fn busy(c: &Connection, name: &str) -> bool {
    let Some(v) = db::get_state(c, &format!("lock.{name}")).filter(|v| !v.is_empty()) else {
        return false;
    };
    db::js_value(&v).is_some_and(|row| crate::locks::live(&row, 120, now_ms()))
}

/// A hold in the future, else null.
fn hold(c: &Connection, k: &str) -> Value {
    match db::get_state(c, k) {
        Some(h) if !h.is_empty() && w1giv_core::adif::iso_ms(&h).is_some_and(|t| t > now_ms()) => {
            json!(h)
        }
        _ => Value::Null,
    }
}

fn last4(s: &str) -> String {
    let u: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&u[u.len().saturating_sub(4)..])
}

fn scrypt_hex(pass: &[u8], salt: &[u8]) -> String {
    let mut out = [0u8; 16];
    let params = scrypt::Params::new(14, 8, 1, 16).expect("scrypt parameters");
    if scrypt::scrypt(pass, salt, &params, &mut out).is_err() {
        return String::new();
    }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn calls(stations: &[Station]) -> Vec<String> {
    let mut seen: Vec<String> = vec![];
    for s in stations {
        let c = s.callsign.to_uppercase();
        if !seen.contains(&c) {
            seen.push(c);
        }
    }
    seen
}

struct Full {
    row: QsoRow,
    card: Option<Card>,
}

/// `logRows(log)` in the order of the plan (by time).
fn log_rows(c: &Connection) -> Option<Vec<Full>> {
    let rows = db::qsos(c, &db::QsoFilter::default()).ok()?;
    let mut order: Vec<QsoRow> = rows;
    order.sort_by(|a, b| a.ts.cmp(&b.ts));
    let has = has_table(c, "qsl_cards");
    let mut cards: HashMap<i64, Card> = HashMap::new();
    if has {
        let mut st = c
            .prepare("SELECT qso_id, sent_at, rcvd_at FROM qsl_cards")
            .ok()?;
        for x in st
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Card {
                        sent_at: r.get_ref(1).map(db::text)?,
                        rcvd_at: r.get_ref(2).map(db::text)?,
                    },
                ))
            })
            .ok()?
        {
            let (id, card) = x.ok()?;
            cards.insert(id, card);
        }
    }
    Some(
        order
            .into_iter()
            .map(|row| Full {
                card: has.then(|| cards.get(&row.id).cloned().unwrap_or_default()),
                row,
            })
            .collect(),
    )
}

fn off(r: &QsoRow, stations: &[Station]) -> bool {
    r.is_busted() || r.station == "unassigned" || !stations.iter().any(|s| s.id == r.station)
}

#[derive(Clone, Copy)]
struct Plan {
    current: i64,
    send: i64,
    problems: i64,
    held: i64,
}

type Prev = HashMap<i64, HashMap<String, String>>;

fn prev_of(c: &Connection, table: &str) -> Option<Prev> {
    let mut st = c.prepare(&format!("SELECT * FROM {table}")).ok()?;
    let names: Vec<String> = st.column_names().map(String::from).collect();
    let rows = st
        .query_map([], |r| {
            let mut m = HashMap::new();
            for (i, n) in names.iter().enumerate() {
                if let Some(v) = db::text(r.get_ref(i)?) {
                    m.insert(n.clone(), v);
                }
            }
            Ok((r.get::<_, i64>("qso_id")?, m))
        })
        .ok()?;
    rows.collect::<Result<_, _>>().ok()
}

/// The counts last worked out, by service, with a digest of what they came from.
pub(crate) type Kept = std::sync::Mutex<HashMap<&'static str, (u64, PlanCounts)>>;
pub(crate) struct PlanCounts(Plan);

/// [`plan`], worked out again only when something it reads has changed: it writes and hashes the record of every
/// contact. Ten minutes at most, as a contact dated ahead becomes one to send by the clock alone.
fn plan_kept(
    a: &AppState,
    c: &Connection,
    stations: &[Station],
    kind: &'static str,
) -> Option<Plan> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let own = format!("SELECT * FROM {kind}_qsos");
    crate::routes::desk::data::digest(
        c,
        &mut h,
        &[
            "SELECT * FROM qsos",
            &own,
            "SELECT qso_id, sent_at, rcvd_at FROM qsl_cards",
            "SELECT k, v FROM state WHERE k LIKE 'wrl.logbook.%'",
        ],
    );
    format!("{stations:?}").hash(&mut h);
    (now_ms() / 600_000).hash(&mut h);
    let from = h.finish();
    let kept = |m: &Kept| {
        let g = m.lock().unwrap_or_else(|e| e.into_inner());
        g.get(kind).filter(|k| k.0 == from).map(|k| k.1.0)
    };
    if let Some(p) = kept(&a.plans_kept) {
        return Some(p);
    }
    let p = plan(c, stations, &log_rows(c)?, kind)?;
    a.plans_kept
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(kind, (from, PlanCounts(p)));
    Some(p)
}

/// `plan(cfg, log)` of the three services, counted. `kind`: "clublog", "hamqth" or "wrl".
fn plan(c: &Connection, stations: &[Station], rows: &[Full], kind: &str) -> Option<Plan> {
    let prev = prev_of(c, &format!("{kind}_qsos"))?;
    let mut p = Plan {
        current: 0,
        send: 0,
        problems: 0,
        held: 0,
    };
    let now = now_ms();
    for f in rows {
        let r = &f.row;
        if !r.readable() || off(r, stations) {
            continue;
        }
        let st = stations.iter().find(|s| s.id == r.station)?;
        let row = Row {
            fields: &r.fields,
            defaults: &r.defaults,
            band: &r.band,
            mode: &r.mode,
            call: &r.call,
        };
        let pv = prev.get(&r.id);
        let mut hash_only = false;
        let same = match kind {
            "clublog" => {
                let hash = sha1_hex(&qrz_adif(
                    &clublog_fields(
                        &row,
                        r.lotw_qsl,
                        r.lotw_qsl_date.as_deref(),
                        &st.callsign,
                        f.card.as_ref(),
                    )
                    .ok()?,
                ));
                hash_only = pv.is_some_and(|p| p.get("hash") == Some(&hash));
                pv.is_some_and(|p| {
                    p.get("hash") == Some(&hash)
                        && p.get("call").map(String::as_str)
                            == Some(st.callsign.to_uppercase().as_str())
                })
            }
            "hamqth" => {
                let hash = hamqth_hash_of(
                    &row,
                    r.lotw_qsl,
                    r.lotw_qsl_date.as_deref(),
                    &st.callsign,
                    f.card.as_ref(),
                )
                .ok()?;
                pv.is_some_and(|p| {
                    p.get("hash") == Some(&hash)
                        && p.get("call").map(String::as_str)
                            == Some(st.callsign.to_uppercase().as_str())
                })
            }
            _ => {
                let sent = wrl_sent(&row, &st.callsign).ok()?;
                let book = db::get_state(c, &format!("wrl.logbook.{}", r.station));
                pv.is_some_and(|p| {
                    p.get("sent") == Some(&sent)
                        && p.get("book")
                            .filter(|b| !b.is_empty())
                            .is_none_or(|b| Some(b) == book.as_ref())
                })
            }
        };
        let bad = upload_problem(&r.full_fields(), now);
        if bad.is_some() {
            // Club Log holds a refused record by its hash alone; the others by the whole record
            let eq = if kind == "clublog" { hash_only } else { same };
            if eq && pv.is_some_and(|p| p.get("status").map(String::as_str) == Some("error")) {
                p.held += 1;
            } else {
                p.problems += 1;
            }
            continue;
        }
        if same {
            p.current += 1;
        } else {
            p.send += 1;
        }
    }
    Some(p)
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0)
}

pub async fn status(app: &Arc<AppState>, path: &str) -> Option<Reply> {
    let a = app.clone();
    let path = path.to_string();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        let t = |k: &str| a.settings.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let v = match path.as_str() {
            "/api/qrz" => qrz(&a, &c, &stations)?,
            "/api/clublog" => {
                let token = t("CLUBLOG_TOKEN");
                let mut counts = json!({ "total": 0, "uploaded": 0, "waiting": 0, "error": 0, "matched": 0 });
                if token.is_some() {
                    let p = plan_kept(&a, &c, &stations, "clublog")?;
                    let n = |w: &str| count(&c, &format!("SELECT COUNT(*) FROM clublog_qsos WHERE status = '{w}'"));
                    counts = json!({ "total": p.current + p.send + p.problems + p.held, "uploaded": n("uploaded"), "waiting": p.send, "error": n("error"),
                        "matched": count(&c, "SELECT COUNT(matched_at) FROM clublog_qsos") });
                }
                let refused = token.as_ref().is_some_and(|tk| db::get_state(&c, "clublog.refused_token").as_deref() == Some(&hex(&Sha256::digest(tk.as_bytes()))[..12]));
                json!({
                    "linked": token.is_some(), "tokenHint": token.as_ref().map(|k| format!("…{}", last4(k))), "running": busy(&c, "clublog"), "calls": calls(&stations),
                    "lastRun": parse_state(&c, "clublog.last")?, "counts": counts, "pendingDeletes": count(&c, "SELECT COUNT(*) FROM clublog_deletes"),
                    "holdUntil": hold(&c, "clublog.hold_until"), "tokenRefused": refused,
                })
            }
            "/api/hamqth" => {
                let lk = otherlogs::linked(&a);
                let key = t("HAMQTH_API_KEY");
                let user = t("HAMQTH_USERNAME");
                let login = if let Some(k) = &key {
                    Some((format!("API key …{}", last4(k)), k.clone(), None))
                } else if lk.hamqth {
                    let u = user.clone()?;
                    Some((u.to_uppercase(), format!("{u}\0{}", a.settings.get("HAMQTH_PASSWORD").unwrap_or_default()), Some(u.to_uppercase())))
                } else {
                    None
                };
                let mut counts = json!({ "total": 0, "uploaded": 0, "waiting": 0, "error": 0, "matched": 0 });
                if login.is_some() {
                    let p = plan_kept(&a, &c, &stations, "hamqth")?;
                    counts = json!({
                        "total": p.current + p.send + p.problems + p.held,
                        "uploaded": count(&c, "SELECT COUNT(*) FROM hamqth_qsos WHERE status = 'uploaded'"), "waiting": p.send,
                        "error": count(&c, "SELECT COUNT(*) FROM hamqth_qsos WHERE status = 'error'"), "matched": count(&c, "SELECT COUNT(*) FROM hamqth_qsos WHERE matched_at IS NOT NULL"),
                    });
                }
                let refused = match (&login, db::get_state(&c, "hamqth.refused").filter(|v| !v.is_empty())) {
                    (Some((_, text, upper)), Some(was)) => was == scrypt_hex(text.as_bytes(), format!("w1giv hamqth {}", upper.clone().unwrap_or_default()).as_bytes()),
                    _ => false,
                };
                json!({
                    "linked": login.is_some(), "login": login.as_ref().map(|l| l.0.clone()), "running": busy(&c, "hamqth"), "calls": calls(&stations),
                    "lastRun": parse_state(&c, "hamqth.last")?, "counts": counts, "holdUntil": hold(&c, "hamqth.hold_until"), "loginRefused": refused,
                })
            }
            _ => {
                let key = t("WRL_API_KEY");
                let mut counts = json!({ "total": 0, "uploaded": 0, "waiting": 0, "error": 0 });
                if key.is_some() {
                    let p = plan_kept(&a, &c, &stations, "wrl")?;
                    counts = json!({
                        "total": p.current + p.send + p.problems + p.held, "uploaded": count(&c, "SELECT COUNT(*) FROM wrl_qsos WHERE status = 'uploaded'"),
                        "waiting": p.send, "error": count(&c, "SELECT COUNT(*) FROM wrl_qsos WHERE status = 'error'"),
                    });
                }
                let refused = match (&key, db::get_state(&c, "wrl.refused").filter(|v| !v.is_empty())) {
                    (Some(k), Some(was)) => was == scrypt_hex(k.as_bytes(), b"w1giv wrl"),
                    _ => false,
                };
                json!({
                    "linked": key.is_some(), "running": busy(&c, "wrl"), "lastRun": parse_state(&c, "wrl.last")?, "counts": counts,
                    "holdUntil": hold(&c, "wrl.hold_until"), "keyRefused": refused,
                })
            }
        };
        Some(Reply::json(200, &v))
    })
    .await
    .ok()?
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn qrz(a: &AppState, c: &Connection, stations: &[Station]) -> Option<Value> {
    let keys = a.qrz_logbooks();
    let mut st = c
        .prepare(
            "SELECT station, COUNT(*) total, SUM(qrz_status = 'new') new, SUM(qrz_status = 'uploaded') uploaded, SUM(qrz_status = 'confirmed') confirmed,
               SUM(qrz_status = 'error') error, SUM(qrz_status = 'skip') skip FROM qsos GROUP BY station",
        )
        .ok()?;
    let mut sums: HashMap<String, [i64; 6]> = HashMap::new();
    let it = st
        .query_map([], |r| {
            let g = |i: usize| r.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0));
            Ok((
                r.get_ref(0).map(db::text)?.unwrap_or_default(),
                [g(1)?, g(2)?, g(3)?, g(4)?, g(5)?, g(6)?],
            ))
        })
        .ok()?;
    for x in it {
        let (k, v) = x.ok()?;
        sums.insert(k, v);
    }
    let has_deletes = has_table(c, "qrz_deletes");
    let mut list = vec![];
    for s in stations {
        let z = sums.get(&s.id).copied().unwrap_or([0; 6]);
        let last = parse_state(c, &format!("qrz.{}.last", s.id))?;
        let pending = if has_deletes {
            c.query_row(
                "SELECT COUNT(*) FROM qrz_deletes WHERE station = ?",
                [&s.id],
                |r| r.get::<_, i64>(0),
            )
            .ok()?
        } else {
            return None;
        };
        let key = keys.get(&s.id).filter(|k| !k.is_empty());
        let mut m = Map::new();
        m.insert("station".into(), json!(s.id));
        m.insert("name".into(), json!(s.name));
        m.insert("callsign".into(), json!(s.callsign));
        m.insert("archive".into(), json!(s.archive));
        m.insert("linked".into(), json!(key.is_some()));
        m.insert(
            "keyHint".into(),
            key.map(|k| json!(format!("…{}", last4(k))))
                .unwrap_or(Value::Null),
        );
        m.insert("counts".into(), json!({ "total": z[0], "new": z[1], "uploaded": z[2], "confirmed": z[3], "error": z[4], "skip": z[5] }));
        m.insert("pendingDeletes".into(), json!(pending));
        m.insert(
            "book".into(),
            parse_state(c, &format!("qrz.{}.book", s.id))?,
        );
        m.insert(
            "since".into(),
            db::get_state(c, &format!("qrz.{}.since3", s.id))
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        m.insert("lastRun".into(), last.clone());
        m.insert(
            "lastError".into(),
            last.get("error")
                .filter(|e| !e.is_null())
                .cloned()
                .unwrap_or(Value::Null),
        );
        list.push(Value::Object(m));
    }
    let _ = jsutil::trim("");
    Some(
        json!({ "running": busy(c, "qrz"), "lastRun": parse_state(c, "qrz.last")?, "stations": list }),
    )
}
