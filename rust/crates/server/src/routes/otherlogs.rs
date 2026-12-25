//! What each QSO's page says about Club Log, HamQTH and World Radio League: whether the QSO is new, current, changed or
//! held back, from the records kept of what was sent (`clublog_qsos`, `hamqth_qsos`, `wrl_qsos`) and the record hash a
//! QSO would give now (`w1giv_core::records`). A port of `clublogForRows`, `hamqthForRows` and `wrlForRows`.

use crate::db::{self, QsoRow, has_table};
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use w1giv_core::config::Station;
use w1giv_core::jsutil::Num;
use w1giv_core::records::{
    Card, Row, clublog_fields, hamqth_hash_of, qrz_adif, sha1_hex, wrl_sent,
};

/// Which of the three are linked (a token, a login, a key set).
#[derive(Debug, Clone, Copy)]
pub struct Linked {
    pub clublog: bool,
    pub hamqth: bool,
    pub wrl: bool,
}

pub fn linked(app: &crate::state::AppState) -> Linked {
    let t = |k: &str| {
        app.settings
            .get(k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    Linked {
        clublog: t("CLUBLOG_TOKEN").is_some(),
        wrl: t("WRL_API_KEY").is_some(),
        hamqth: t("HAMQTH_API_KEY").is_some()
            || (t("HAMQTH_USERNAME").is_some()
                && app
                    .settings
                    .get("HAMQTH_PASSWORD")
                    .is_some_and(|p| !p.is_empty())),
    }
}

/// A column as JSON in its own storage class (an integer id stays a number).
fn jv(v: ValueRef<'_>) -> Option<Value> {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => None,
        ValueRef::Integer(i) => Some(json!(i)),
        ValueRef::Real(f) => serde_json::to_value(Num(f)).ok(),
        ValueRef::Text(t) => Some(json!(String::from_utf8_lossy(t))),
    }
}

fn put(m: &mut Map<String, Value>, k: &str, v: Option<Value>) {
    if let Some(v) = v {
        m.insert(k.into(), v);
    }
}

/// Why a QSO stays off all three, or None.
fn off_reason(r: &QsoRow, stations: &[Station]) -> Option<&'static str> {
    if r.is_busted() {
        Some("A busted call is never sent")
    } else if r.station == "unassigned" || !stations.iter().any(|x| x.id == r.station) {
        Some("It belongs to no station profile")
    } else {
        None
    }
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// The three states of each QSO: (Club Log, HamQTH, World Radio League), each only when asked for.
pub fn states(
    c: &Connection,
    stations: &[Station],
    rows: &[QsoRow],
    want: Linked,
    lk: Linked,
) -> Option<HashMap<i64, [Option<Value>; 3]>> {
    let mut out: HashMap<i64, [Option<Value>; 3]> = HashMap::new();
    if rows.is_empty() {
        return Some(out);
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let ph = marks(ids.len());
    let sql = |t: &str| format!("SELECT * FROM {t} WHERE qso_id IN ({ph})");
    let has_cards = has_table(c, "qsl_cards");
    let mut cards: HashMap<i64, Card> = HashMap::new();
    if has_cards {
        let mut st = c
            .prepare(&format!(
                "SELECT qso_id, sent_at, rcvd_at FROM qsl_cards WHERE qso_id IN ({ph})"
            ))
            .ok()?;
        let it = st
            .query_map(rusqlite::params_from_iter(ids.iter()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Card {
                        sent_at: r.get_ref(1).map(db::text)?,
                        rcvd_at: r.get_ref(2).map(db::text)?,
                    },
                ))
            })
            .ok()?;
        for x in it {
            let (id, card) = x.ok()?;
            cards.insert(id, card);
        }
    }
    // previous records, as plain maps of column to JSON
    let prev = |table: &str| -> Option<HashMap<i64, HashMap<String, Value>>> {
        if !has_table(c, table) {
            return None;
        }
        let mut st = c.prepare(&sql(table)).ok()?;
        let names: Vec<String> = st.column_names().map(|x| x.to_string()).collect();
        let rows = st
            .query_map(rusqlite::params_from_iter(ids.iter()), |r| {
                let mut m = HashMap::new();
                for (i, n) in names.iter().enumerate() {
                    if let Some(v) = jv(r.get_ref(i)?) {
                        m.insert(n.clone(), v);
                    }
                }
                Ok((r.get::<_, i64>("qso_id")?, m))
            })
            .ok()?;
        rows.collect::<Result<HashMap<_, _>, _>>().ok()
    };
    let pc = if want.clublog {
        Some(prev("clublog_qsos")?)
    } else {
        None
    };
    let ph_ = if want.hamqth {
        Some(prev("hamqth_qsos")?)
    } else {
        None
    };
    let pw = if want.wrl {
        Some(prev("wrl_qsos")?)
    } else {
        None
    };
    let text =
        |m: &HashMap<String, Value>, k: &str| m.get(k).and_then(|v| v.as_str()).map(String::from);
    for r in rows {
        let off = off_reason(r, stations);
        let st = stations.iter().find(|x| x.id == r.station);
        let row = Row {
            fields: &r.fields,
            defaults: &r.defaults,
            band: &r.band,
            mode: &r.mode,
            call: &r.call,
        };
        let card = if has_cards {
            Some(cards.get(&r.id).cloned().unwrap_or_default())
        } else {
            None
        };
        let mut triple: [Option<Value>; 3] = [None, None, None];
        if let Some(pc) = &pc {
            let p = pc.get(&r.id);
            let mut m = Map::new();
            m.insert("linked".into(), json!(lk.clublog));
            put(&mut m, "qsoid", p.and_then(|p| p.get("qsoid").cloned()));
            put(
                &mut m,
                "uploadedAt",
                p.and_then(|p| p.get("uploaded_at").cloned()),
            );
            put(
                &mut m,
                "matchedAt",
                p.and_then(|p| p.get("matched_at").cloned()),
            );
            if let Some(why) = off {
                m.insert("status".into(), json!("skip"));
                m.insert("why".into(), json!(why));
            } else if let Some(p) = p {
                let st = st?;
                let adif = qrz_adif(
                    &clublog_fields(
                        &row,
                        r.lotw_qsl,
                        r.lotw_qsl_date.as_deref(),
                        &st.callsign,
                        card.as_ref(),
                    )
                    .ok()?,
                );
                let (hash, call) = (sha1_hex(&adif), st.callsign.to_uppercase());
                if text(p, "hash").as_deref() != Some(hash.as_str())
                    || text(p, "call").as_deref() != Some(call.as_str())
                {
                    m.insert("status".into(), json!("changed"));
                    put(&mut m, "error", p.get("error").cloned());
                } else {
                    put(&mut m, "status", p.get("status").cloned());
                    put(&mut m, "error", p.get("error").cloned());
                    put(&mut m, "warning", p.get("warning").cloned());
                }
            } else {
                m.insert("status".into(), json!("new"));
            }
            triple[0] = Some(Value::Object(m));
        }
        if let Some(ph) = &ph_ {
            let p = ph.get(&r.id);
            let mut m = Map::new();
            m.insert("linked".into(), json!(lk.hamqth));
            put(
                &mut m,
                "uploadedAt",
                p.and_then(|p| p.get("uploaded_at").cloned()),
            );
            put(
                &mut m,
                "matchedAt",
                p.and_then(|p| p.get("matched_at").cloned()),
            );
            put(&mut m, "error", p.and_then(|p| p.get("error").cloned()));
            if let Some(why) = off {
                m.insert("status".into(), json!("skip"));
                m.insert("why".into(), json!(why));
            } else if let Some(p) = p {
                let st = st?;
                let hash = hamqth_hash_of(
                    &row,
                    r.lotw_qsl,
                    r.lotw_qsl_date.as_deref(),
                    &st.callsign,
                    card.as_ref(),
                )
                .ok()?;
                let call = st.callsign.to_uppercase();
                if text(p, "hash").as_deref() == Some(hash.as_str())
                    && text(p, "call").as_deref() == Some(call.as_str())
                {
                    put(&mut m, "status", p.get("status").cloned());
                } else {
                    m.insert("status".into(), json!("changed"));
                }
            } else {
                m.insert("status".into(), json!("new"));
            }
            triple[1] = Some(Value::Object(m));
        }
        if let Some(pw) = &pw {
            let p = pw.get(&r.id);
            let mut m = Map::new();
            m.insert("linked".into(), json!(lk.wrl));
            put(
                &mut m,
                "uploadedAt",
                p.and_then(|p| p.get("uploaded_at").cloned()),
            );
            put(&mut m, "error", p.and_then(|p| p.get("error").cloned()));
            if let Some(why) = off {
                m.insert("status".into(), json!("skip"));
                m.insert("why".into(), json!(why));
            } else if let Some(p) = p {
                let st = st?;
                let sent = wrl_sent(&row, &st.callsign).ok()?;
                let book = db::get_state(c, &format!("wrl.logbook.{}", r.station));
                let p_book = text(p, "book").filter(|b| !b.is_empty());
                let same = text(p, "sent").as_deref() == Some(sent.as_str())
                    && p_book.as_ref().is_none_or(|b| Some(b) == book.as_ref());
                if same {
                    put(&mut m, "status", p.get("status").cloned());
                } else {
                    m.insert("status".into(), json!("changed"));
                }
            } else {
                m.insert("status".into(), json!("new"));
            }
            triple[2] = Some(Value::Object(m));
        }
        out.insert(r.id, triple);
    }
    Some(out)
}
