//! GET /api/part97, /api/part97/section/:num, /api/part97/search: 47 CFR Part 97 as cached by the TypeScript server's
//! weekly refresh (tables `part97_*`). Reads only; the refresh (a fetch from the eCFR) stays with the TypeScript server.

use super::Req;
use crate::db::{self, has_table, query_get};
use crate::respond::Reply;
use crate::state::AppState;
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

/// Station notes per section (`PART97_NOTES`, `src/features/part97-notes.ts`, dumped to JSON by hand).
static NOTES: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("part97_notes.json")).unwrap_or_default());

static RESERVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\[Reserved\]$").unwrap());
static DIGIT_FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d").unwrap());

fn meta(c: &Connection, key: &str) -> Value {
    c.query_row("SELECT value FROM part97_meta WHERE key = ?", [key], |r| {
        r.get_ref(0).map(db::text)
    })
    .ok()
    .flatten()
    .map(Value::String)
    .unwrap_or(Value::Null)
}

fn ecfr_url(num: &str) -> String {
    if DIGIT_FIRST.is_match(num) {
        format!("https://www.ecfr.gov/current/title-47/section-{num}")
    } else {
        "https://www.ecfr.gov/current/title-47/part-97".into()
    }
}

fn tables(c: &Connection) -> bool {
    ["part97_meta", "part97_subparts", "part97_sections"]
        .iter()
        .all(|t| has_table(c, t))
}

fn list(c: &Connection) -> rusqlite::Result<Value> {
    let mut st = c.prepare("SELECT id, title FROM part97_subparts ORDER BY ord")?;
    let subs: Vec<(String, String)> = st
        .query_map([], |r| {
            Ok((
                r.get_ref(0).map(db::text)?.unwrap_or_default(),
                r.get_ref(1).map(db::text)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut st = c.prepare("SELECT num, subpart, heading FROM part97_sections ORDER BY ord")?;
    let secs: Vec<(String, String, String)> = st
        .query_map([], |r| {
            Ok((
                r.get_ref(0).map(db::text)?.unwrap_or_default(),
                r.get_ref(1).map(db::text)?.unwrap_or_default(),
                r.get_ref(2).map(db::text)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<_, _>>()?;
    let subparts: Vec<Value> = subs
        .iter()
        .map(|(id, title)| {
            let sections: Vec<Value> = secs
                .iter()
                .filter(|s| &s.1 == id)
                .map(|s| json!({ "num": s.0, "heading": s.2, "reserved": RESERVED.is_match(&s.2) }))
                .collect();
            json!({ "id": id, "title": title, "sections": sections })
        })
        .collect();
    Ok(json!({
        "asOf": meta(c, "as_of"), "fetchedAt": meta(c, "fetched_at"), "error": meta(c, "error"),
        "source": "eCFR, ecfr.gov (47 CFR Part 97)", "subparts": subparts,
    }))
}

fn section(c: &Connection, num: &str) -> rusqlite::Result<Option<Value>> {
    let row = c.query_row(
        "SELECT s.num, s.heading, s.blocks, s.citation, s.subpart, p.title AS subpart_title FROM part97_sections s JOIN part97_subparts p ON p.id = s.subpart WHERE s.num = ?",
        [num],
        |r| {
            let t = |i: usize| r.get_ref(i).map(db::text).map(|v| v.unwrap_or_default());
            Ok((t(0)?, t(1)?, t(2)?, t(3)?, t(4)?, t(5)?))
        },
    );
    let (n, heading, blocks, citation, subpart, subpart_title) = match row {
        Ok(r) => r,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };
    let blocks: Value = db::js_value(&blocks).unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("num".into(), json!(n));
    m.insert("heading".into(), json!(heading));
    m.insert(
        "subpart".into(),
        json!({ "id": subpart, "title": subpart_title }),
    );
    m.insert("reserved".into(), json!(RESERVED.is_match(&heading)));
    m.insert("blocks".into(), blocks);
    m.insert("citation".into(), json!(citation));
    m.insert(
        "note".into(),
        json!(NOTES.get(&n).cloned().unwrap_or_default()),
    );
    m.insert("ecfrUrl".into(), json!(ecfr_url(&n)));
    m.insert("asOf".into(), meta(c, "as_of"));
    m.insert("fetchedAt".into(), meta(c, "fetched_at"));
    Ok(Some(Value::Object(m)))
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `searchPart97`: every term in the text or number, scored by number match, heading hits and how often the terms occur.
fn search(c: &Connection, q: &str) -> rusqlite::Result<Vec<Value>> {
    let ql = q.to_lowercase();
    let terms: Vec<&str> = ql.split_whitespace().collect();
    let qt = w1giv_core::jsutil::trim(q);
    if terms.is_empty() || utf16(qt).len() < 2 {
        return Ok(vec![]);
    }
    let mut st = c.prepare("SELECT num, heading, text FROM part97_sections ORDER BY ord")?;
    let rows: Vec<(String, String, String)> = st
        .query_map([], |r| {
            Ok((
                r.get_ref(0).map(db::text)?.unwrap_or_default(),
                r.get_ref(1).map(db::text)?.unwrap_or_default(),
                r.get_ref(2).map(db::text)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut hits: Vec<(i64, Value)> = vec![];
    for (num, heading, text) in rows {
        let low = text.to_lowercase();
        if !terms.iter().all(|t| low.contains(t) || num.contains(t)) {
            continue;
        }
        let head = heading.to_lowercase();
        let base = if num == qt {
            100
        } else if num.starts_with(qt) {
            50
        } else {
            0
        };
        let score = base
            + terms.iter().filter(|t| head.contains(*t)).count() as i64 * 10
            + terms
                .iter()
                .map(|t| (low.matches(t).count() as i64).min(5))
                .sum::<i64>();
        let lu = utf16(&low);
        let tu = utf16(&text);
        let first = utf16(terms[0]);
        let at: i64 = lu
            .windows(first.len().max(1))
            .position(|w| w == first.as_slice())
            .map(|p| p as i64)
            .unwrap_or(-1);
        let from = (at - 60).max(0);
        let snippet = if at < 0 {
            String::new()
        } else {
            let end = ((at + 100) as usize).min(tu.len());
            let body = String::from_utf16_lossy(&tu[(from as usize).min(tu.len())..end]);
            format!(
                "{}{}{}",
                if from > 0 { "..." } else { "" },
                w1giv_core::jsutil::trim(&body),
                if ((at + 100) as usize) < tu.len() {
                    "..."
                } else {
                    ""
                }
            )
        };
        hits.push((
            score,
            json!({ "num": num, "heading": heading, "snippet": snippet }),
        ));
    }
    hits.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok(hits.into_iter().map(|h| h.1).collect())
}

pub async fn part97(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let path = req.path.clone();
    let q = query_get(&req.query, "q").unwrap_or_default();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let c = a.db.ready()?;
        if !tables(&c) {
            return None;
        }
        if path == "/api/part97" {
            return Some(Reply::json(200, &list(&c).ok()?));
        }
        if path == "/api/part97/search" {
            return Some(Reply::json(
                200,
                &json!({ "q": q, "results": search(&c, &q).ok()? }),
            ));
        }
        let raw = path.strip_prefix("/api/part97/section/")?;
        // a number that does not decode is looked up as sent
        let decoded = crate::routes::decode_component(raw).unwrap_or_else(|| raw.to_string());
        let num = decoded.as_str();
        Some(match section(&c, num).ok()? {
            Some(v) => Reply::json(200, &v),
            None => Reply::json(
                404,
                &json!({ "error": format!("no section {num} in the cached Part 97") }),
            ),
        })
    })
    .await
    .ok()?
}
