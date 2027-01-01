//! The saved messages (`digital/messages.ts`): reading them back, the search, and the grid a station last sent over
//! the air. Writing them is in [`super::record`].

use super::{Ctx, Fail, R, lock, number, record, row, rows, text};
use rusqlite::{Row, params};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Instant;
use w1giv_core::digital::{grid4, words};
use w1giv_core::jsutil::{self, Num};

/// A saved message.
#[derive(Debug, Clone)]
pub struct Saved {
    pub at: i64,
    pub band: String,
    pub mode: String,
    pub snr: f64,
    pub df: f64,
    pub message: String,
    pub call: Option<String>,
}

const COLS: &str = "at, band, mode, snr, df, message, call";

fn saved(r: &Row<'_>) -> rusqlite::Result<Saved> {
    Ok(Saved {
        at: super::int(r, 0)?,
        band: text(r, 1)?,
        mode: text(r, 2)?,
        snr: number(r, 3)?.unwrap_or(0.0),
        df: number(r, 4)?.unwrap_or(0.0),
        message: text(r, 5)?,
        call: super::maybe_text(r, 6)?,
    })
}

impl Saved {
    /// The API's row, its time as ISO text.
    fn json(&self) -> R<Value> {
        let at = w1giv_core::log::iso_from_ms(self.at);
        if at.is_empty() {
            return Err(Fail::Unreadable(
                "a saved message has no usable time".into(),
            ));
        }
        Ok(json!({
            "at": at, "band": self.band, "mode": self.mode, "snr": Num(self.snr), "df": Num(self.df),
            "message": self.message, "call": self.call,
        }))
    }
}

/// Messages found, and the moment the text search got back to (None: nothing was left out).
pub struct Found {
    pub rows: Vec<Saved>,
    pub searched_to: Option<i64>,
}

/// `/[A-Z0-9/]{3,13}/` and a call.
fn is_a_call(s: &str) -> bool {
    (3..=13).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'/')
        && w1giv_core::digital::messages::is_call(s)
}

/// Saved messages with a call or any text in them, newest first. A text search reads the newest days first and stops
/// after `cap_ms`. The waiting messages are to be written first ([`record::flush`]).
pub fn search(cx: &Ctx, q: &str, limit: i64, cap_ms: u64) -> R<Found> {
    let s = jsutil::slice16(&jsutil::trim(q).to_uppercase(), 0, 40);
    let done = |rows| {
        Ok(Found {
            rows,
            searched_to: None,
        })
    };
    if s.is_empty() {
        return done(rows(
            cx.c,
            &format!("SELECT {COLS} FROM digital_messages ORDER BY at DESC LIMIT ?"),
            [limit],
            saved,
        )?);
    }
    if is_a_call(&s) {
        let found = rows(
            cx.c,
            &format!(
                "SELECT {COLS} FROM (SELECT * FROM (SELECT {COLS} FROM digital_messages WHERE call = ? ORDER BY at DESC LIMIT ?)\n      UNION SELECT * FROM (SELECT {COLS} FROM digital_messages WHERE to_call = ? ORDER BY at DESC LIMIT ?)) ORDER BY at DESC LIMIT ?"
            ),
            params![s, limit, s, limit, limit],
            saved,
        )?;
        if !found.is_empty() {
            return done(found);
        }
    }
    let day = 86_400_000;
    let started = Instant::now();
    let mut like = String::from("%");
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            like.push('\\');
        }
        like.push(c);
    }
    like.push('%');
    let oldest = row(
        cx.c,
        "SELECT MIN(at) AS at FROM digital_messages",
        [],
        |r| number(r, 0),
    )?
    .flatten()
    .map_or(cx.now, |v| v as i64);
    let mut out: Vec<Saved> = vec![];
    let mut hi = cx.now + day;
    let sql = format!(
        "SELECT {COLS} FROM digital_messages WHERE at >= ? AND at < ? AND message LIKE ? ESCAPE '\\' ORDER BY at DESC LIMIT ?"
    );
    while hi > oldest && (out.len() as i64) < limit && started.elapsed().as_millis() < cap_ms.into()
    {
        out.extend(rows(
            cx.c,
            &sql,
            params![hi - day, hi, like, limit - out.len() as i64],
            saved,
        )?);
        hi -= day;
    }
    let searched_to = (hi > oldest && (out.len() as i64) < limit).then_some(hi);
    Ok(Found {
        rows: out,
        searched_to,
    })
}

/// GET /api/digital/messages: `limit` and `q` as the address has them. Writes what waits, then searches.
pub fn answer(cx: &Ctx, q: &str, limit: i64) -> R<Value> {
    record::flush_messages(cx.app);
    let found = search(cx, q, limit, CAP_MS)?;
    let rows = found.rows.iter().map(Saved::json).collect::<R<Vec<_>>>()?;
    Ok(json!({
        "rows": rows, "complete": found.searched_to.is_none(),
        "searchedTo": found.searched_to.map(w1giv_core::log::iso_from_ms),
    }))
}

/// How long a text search may take.
pub const CAP_MS: u64 = 8000;

/// The `limit` of the address: 1 to 1000, 100 when it says none.
pub fn limit_of(v: Option<&str>) -> i64 {
    let n = jsutil::number(v.unwrap_or(""));
    let n = if n == 0.0 || n.is_nan() { 100.0 } else { n };
    n.floor().clamp(1.0, 1000.0) as i64
}

/// The grid each station last sent, asked again after five minutes.
#[derive(Default)]
pub struct Grids(HashMap<String, (Option<String>, i64, i64)>);

/// The last word of a message when it is a grid (RR73 has a grid's shape and is none).
pub(crate) fn grid_word(message: &str) -> Option<String> {
    let last = words(message).pop()?.to_uppercase();
    (last != "RR73" && grid4(&last)).then_some(last)
}

fn newest_grid(cx: &Ctx, call: &str) -> R<(Option<String>, i64)> {
    let c = call.to_uppercase();
    if let Some((g, at, t)) = lock(&cx.state().grids).0.get(&c)
        && cx.now - t < 300_000
    {
        return Ok((g.clone(), *at));
    }
    let mut found = (None, 0);
    let mut st = cx.c.prepare_cached(
        "SELECT message, at FROM digital_messages WHERE call = ? ORDER BY at DESC LIMIT 300",
    )?;
    let mut q = st.query([&c])?;
    while let Some(r) = q.next()? {
        if let Some(g) = grid_word(&text(r, 0)?) {
            found = (Some(g), super::int(r, 1)?);
            break;
        }
    }
    let mut m = lock(&cx.state().grids);
    if m.0.len() > 5000 {
        m.0.clear();
    }
    m.0.insert(c, (found.0.clone(), found.1, cx.now));
    Ok(found)
}

/// The grid a station last sent over the air (a CQ or a call with its grid); grids for awards come only from here.
pub fn last_grid(cx: &Ctx, call: &str) -> R<Option<String>> {
    Ok(newest_grid(cx, call)?.0)
}

/// The grid a station sent over the air in the last `max_age_ms` (any band).
pub fn recent_grid(cx: &Ctx, call: &str, max_age_ms: i64) -> R<Option<String>> {
    let (g, at) = newest_grid(cx, call)?;
    Ok(g.filter(|_| cx.now - at <= max_age_ms))
}

/// The grid a station sent over the air in the `ms` up to `at` (ms), on any band: the same grids that let it be
/// called at all (`no_grid`). Writes what waits first.
pub fn grid_sent(cx: &Ctx, call: &str, at: i64, ms: i64) -> R<Option<String>> {
    record::flush_messages(cx.app);
    let found = rows(
        cx.c,
        "SELECT message FROM digital_messages WHERE call = ? AND at <= ? AND at >= ? ORDER BY at DESC",
        params![call.to_uppercase(), at + 60_000, at - ms],
        |r| text(r, 0),
    )?;
    Ok(found.iter().find_map(|m| grid_word(m)))
}
