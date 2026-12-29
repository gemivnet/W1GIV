//! GET /api/qsos, /api/qsos.adi and /api/qsos/:id.
//!
//! When Club Log, HamQTH or World Radio League is linked, each QSO also carries its state there, worked out from record
//! hashes by the TypeScript server: those requests are passed on to it (the proxy), so the answer is always exact.

use super::{Req, otherlogs};
use crate::db::{self, QsoFilter, QsoRow, count_qsos, has_table, qsos};
use crate::respond::Reply;
use crate::state::AppState;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use w1giv_core::adif::{AdifRecord, write_adif};
use w1giv_core::qso::upload_problem;

/// `qsoJson` of `src/server.ts`. `linked`: station ids with a QRZ logbook; None shows QRZ state without it.
pub fn qso_json(r: &QsoRow, linked: Option<&HashMap<String, String>>, now_ms: i64) -> Value {
    let fields = r.full_fields();
    let mut m = Map::new();
    m.insert("id".into(), json!(r.id));
    m.insert("station".into(), json!(r.station));
    m.insert("call".into(), json!(r.call));
    m.insert("band".into(), json!(r.band));
    m.insert("mode".into(), json!(r.mode));
    if !r.submode.is_empty() {
        m.insert("submode".into(), json!(r.submode));
    }
    m.insert("time".into(), json!(r.ts));
    if let Some(f) = &r.freq {
        m.insert("freq".into(), json!(f));
    }
    m.insert("source".into(), json!(r.source));
    m.insert("updated".into(), json!(r.updated_at));
    let mut lotw = Map::new();
    lotw.insert("status".into(), json!(r.lotw_status));
    if let Some(v) = &r.lotw_uploaded_at {
        lotw.insert("uploadedAt".into(), json!(v));
    }
    lotw.insert("confirmed".into(), json!(r.lotw_qsl == 1));
    if let Some(v) = &r.lotw_qsl_date {
        lotw.insert("confirmedOn".into(), json!(v));
    }
    lotw.insert("sent".into(), json!(r.is_sent()));
    // why it stays off LoTW
    if r.lotw_status == "not_for_upload"
        && !r.is_busted()
        && let Some(p) = upload_problem(&fields, now_ms)
    {
        lotw.insert("problem".into(), json!(p));
    }
    m.insert("lotw".into(), Value::Object(lotw));
    let mut qrz = Map::new();
    qrz.insert(
        "status".into(),
        json!(r.qrz_status.clone().unwrap_or_else(|| "new".into())),
    );
    if let Some(l) = linked {
        qrz.insert(
            "linked".into(),
            json!(l.contains_key(&r.station) && !l[&r.station].is_empty()),
        );
    }
    for (k, v) in [
        ("logid", &r.qrz_logid),
        ("uploadedAt", &r.qrz_uploaded_at),
        ("confirmedOn", &r.qrz_confirmed_at),
        ("error", &r.qrz_error),
    ] {
        if let Some(v) = v {
            qrz.insert(k.into(), json!(v));
        }
    }
    m.insert("qrz".into(), Value::Object(qrz));
    m.insert(
        "fields".into(),
        serde_json::to_value(&fields).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// ADIF QSL_SENT_VIA / QSL_RCVD_VIA for a card route.
fn via(route: &str) -> &'static str {
    match route {
        "direct" => "D",
        "bureau" => "B",
        "manager" => "M",
        _ => "",
    }
}

/// `YYYYMMDD` of an ISO date.
fn ymd(iso: Option<&str>) -> String {
    iso.map(|s| s.chars().take(10).collect::<String>().replace('-', ""))
        .unwrap_or_default()
}

struct Card {
    route: String,
    queued_at: Option<String>,
    sent_at: Option<String>,
    rcvd_at: Option<String>,
    rcvd_route: Option<String>,
}

/// `exportRecords` of `src/server.ts`: the ADIF of rows for an export. LoTW state goes in LOTW_QSL_SENT / LOTW_QSL_RCVD
/// (and dates); QSL_SENT / QSL_RCVD say what happened to paper cards, and a QSL_RCVD that came from LoTW's own report
/// is left out. Internal fields (APP_W1GIV_*) only with `internal`.
pub fn export_records(
    c: &Connection,
    rows: &[QsoRow],
    internal: bool,
) -> rusqlite::Result<Vec<AdifRecord>> {
    if !rows.iter().all(QsoRow::readable) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut cards: HashMap<i64, Card> = HashMap::new();
    if has_table(c, "qsl_cards") {
        let mut st = c.prepare(
            "SELECT qso_id, route, queued_at, sent_at, rcvd_at, rcvd_route FROM qsl_cards",
        )?;
        let it = st.query_map([], |r| {
            let t = |i: usize| r.get_ref(i).map(db::text);
            Ok((
                r.get::<_, i64>(0)?,
                Card {
                    route: t(1)?.unwrap_or_default(),
                    queued_at: t(2)?,
                    sent_at: t(3)?,
                    rcvd_at: t(4)?,
                    rcvd_route: t(5)?,
                },
            ))
        })?;
        for x in it {
            let (id, card) = x?;
            cards.insert(id, card);
        }
    }
    // contacts that share a card (the card manager's `qsl_card_qsos`) say what that card says
    if has_table(c, "qsl_cards") && has_table(c, "qsl_card_qsos") {
        let mut st = c.prepare(
            "SELECT e.qso_id, c.route, c.queued_at, c.sent_at, c.rcvd_at, c.rcvd_route, m.call, q.call FROM qsl_card_qsos e JOIN qsl_cards c ON c.id = e.card_id JOIN qsos m ON m.id = c.qso_id JOIN qsos q ON q.id = e.qso_id ORDER BY c.id DESC",
        )?;
        let it = st.query_map([], |r| {
            let t = |i: usize| r.get_ref(i).map(db::text);
            let base = |i: usize| {
                t(i).map(|s| {
                    crate::routes::lookup::home_call(&s.unwrap_or_default().to_uppercase())
                })
            };
            Ok((
                r.get::<_, i64>(0)?,
                base(6)? == base(7)?,
                Card {
                    route: t(1)?.unwrap_or_default(),
                    queued_at: t(2)?,
                    sent_at: t(3)?,
                    rcvd_at: t(4)?,
                    rcvd_route: t(5)?,
                },
            ))
        })?;
        for (id, same, card) in it.filter_map(Result::ok) {
            if same {
                cards.entry(id).or_insert(card);
            }
        }
    }
    let from_lotw: HashSet<i64> = {
        let mut st = c.prepare("SELECT DISTINCT qso_id FROM lotw_records")?;
        st.query_map([], |r| r.get::<_, Option<i64>>(0))?
            .filter_map(|x| x.ok().flatten())
            .collect()
    };
    let mut out = vec![];
    for r in rows {
        let mut f = r.full_fields();
        if !internal {
            f.retain(|k, _| !k.starts_with("APP_W1GIV_"));
        }
        if from_lotw.contains(&r.id) {
            f.shift_remove("QSL_RCVD");
            f.shift_remove("QSLRDATE");
        }
        if let Some(card) = cards.get(&r.id) {
            // `if (c.sent_at)`: an empty string is no date either
            if card.sent_at.as_deref().is_some_and(|s| !s.is_empty()) {
                f.insert("QSL_SENT".into(), "Y".into());
                f.insert("QSLSDATE".into(), ymd(card.sent_at.as_deref()));
                f.insert("QSL_SENT_VIA".into(), via(&card.route).into());
            } else if card.queued_at.as_deref().is_some_and(|s| !s.is_empty()) {
                f.insert("QSL_SENT".into(), "Q".into());
                f.shift_remove("QSLSDATE");
            }
            if card.rcvd_at.as_deref().is_some_and(|s| !s.is_empty()) {
                f.insert("QSL_RCVD".into(), "Y".into());
                f.insert("QSLRDATE".into(), ymd(card.rcvd_at.as_deref()));
                f.insert(
                    "QSL_RCVD_VIA".into(),
                    via(card.rcvd_route.as_deref().unwrap_or(&card.route)).into(),
                );
            }
        }
        let sent = r.lotw_status == "uploaded"
            || r.lotw_status == "in_lotw"
            || r.lotw_uploaded_at.as_deref().is_some_and(|s| !s.is_empty());
        if sent {
            f.insert("LOTW_QSL_SENT".into(), "Y".into());
            if let Some(u) = r.lotw_uploaded_at.as_deref().filter(|s| !s.is_empty()) {
                f.insert("LOTW_QSLSDATE".into(), ymd(Some(u)));
            }
            f.insert(
                "LOTW_QSL_RCVD".into(),
                if r.lotw_qsl == 1 { "Y" } else { "N" }.into(),
            );
            if r.lotw_qsl == 1
                && let Some(d) = r.lotw_qsl_date.as_deref().filter(|s| !s.is_empty())
            {
                f.insert(
                    "LOTW_QSLRDATE".into(),
                    d.replace('-', "").chars().take(8).collect(),
                );
            }
        } else if r.lotw_status == "new" {
            f.insert("LOTW_QSL_SENT".into(), "R".into());
        } else {
            f.insert("LOTW_QSL_SENT".into(), "N".into());
        }
        out.push(f);
    }
    Ok(out)
}

/// A count in a query: Ok(None) when it is not there; anything but digits is refused (400).
fn count_of(q: &[(String, String)], k: &str) -> Result<Option<i64>, Reply> {
    match db::query_get(q, k).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) if (1..=9).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit()) => {
            Ok(v.parse().ok())
        }
        Some(_) => Err(Reply::json(
            400,
            &json!({ "error": format!("{k} must be a whole number") }),
        )),
    }
}

pub async fn list(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let adi = req.path.ends_with(".adi");
    let (limit, offset) = match (
        count_of(&req.query, "limit"),
        count_of(&req.query, "offset"),
    ) {
        (Ok(l), Ok(o)) => (l, o),
        (Err(r), _) | (_, Err(r)) => return Some(r),
    };
    let a = app.clone();
    let q = req.query.clone();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let stations = a.stations()?;
        let linked = a.qrz_logbooks();
        let c = a.db.ready()?;
        let mut f = QsoFilter::from_query(&q, &stations, &|id| linked.contains_key(id));
        let total_filter = f.clone();
        f.limit = limit.or(if adi { None } else { Some(500) });
        f.offset = offset;
        let rows = qsos(&c, &f).ok()?;
        if !rows.iter().all(QsoRow::readable) {
            return None;
        }
        if adi {
            let internal = db::query_get(&q, "internal").as_deref() == Some("1");
            let recs = export_records(&c, &rows, internal).ok()?;
            return Some(
                Reply::text(200, write_adif(&recs, "w1giv"), "text/plain").header(
                    "Content-Disposition",
                    &format!("attachment; filename=\"w1giv-{}-qsos.adi\"", rows.len()),
                ),
            );
        }
        let total = count_qsos(&c, &total_filter).ok()?;
        let now = now_ms();
        let lk = otherlogs::linked(&a);
        let st = otherlogs::states(&c, &stations, &rows, lk, lk)?;
        let body: Vec<Value> = rows
            .iter()
            .map(|r| {
                let mut v = qso_json(r, Some(&linked), now);
                let [cl, hq, wrl] = st.get(&r.id).cloned().unwrap_or([None, None, None]);
                if let Some(m) = v.as_object_mut() {
                    for (k, x) in [("clublog", cl), ("hamqth", hq), ("wrl", wrl)] {
                        if let Some(x) = x {
                            m.insert(k.into(), x);
                        }
                    }
                }
                v
            })
            .collect();
        Some(Reply::json(200, &Value::Array(body)).header("X-Total-Count", &total.to_string()))
    })
    .await
    .ok()?
}

pub async fn one(app: &Arc<AppState>, id: i64) -> Option<Reply> {
    let a = app.clone();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let linked = a.qrz_logbooks();
        let stations = a.stations()?;
        let c = a.db.ready()?;
        Some(match db::qso(&c, id).ok()? {
            Some(r) if !r.readable() => return None,
            Some(r) => {
                let lk = otherlogs::linked(&a);
                let all = otherlogs::Linked {
                    clublog: true,
                    hamqth: true,
                    wrl: true,
                };
                let st = otherlogs::states(&c, &stations, std::slice::from_ref(&r), all, lk)?;
                let [cl, hq, wrl] = st.get(&r.id)?.clone();
                let mut v = qso_json(&r, Some(&linked), now_ms());
                let m = v.as_object_mut()?;
                for (k, x) in [("clublog", cl), ("hamqth", hq), ("wrl", wrl)] {
                    if let Some(x) = x {
                        m.insert(k.into(), x);
                    }
                }
                Reply::json(200, &v)
            }
            None => Reply::json(404, &json!({ "error": "not found" })),
        })
    })
    .await
    .ok()?
}
