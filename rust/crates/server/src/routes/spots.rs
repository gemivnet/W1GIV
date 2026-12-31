//! `/api/spots`, `/status`, `/bands`, `/heard` and `POST /api/spots/self` (`src/features/spots.ts`), with the unit
//! `spots`; without it they are the TypeScript server's, which holds the buffer. A GET this server cannot answer
//! exactly is forwarded: the TypeScript server then answers from its copy of the buffer, a few seconds old.

use super::Req;
use super::write::{MAX_BODY, Out, WRITE_LOCK};
use crate::respond::Reply;
use crate::spots::{self, mem};
use crate::state::AppState;
use axum::http::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use w1giv_core::dxcc::Cty;
use w1giv_core::geo::grid_to_lat_lon;
use w1giv_core::jsutil;
use w1giv_core::log::js_string;
use w1giv_core::qso::band_from_freq;
use w1giv_core::spots::{self as core, Look, Spot};
use w1giv_core::stations::live_station;

const BUSY: &str = "the log is in use by another program; try again in a moment";
const GAP_MS: i64 = 15 * 60_000;

pub fn is_path(app: &AppState, p: &str) -> bool {
    matches!(
        p,
        "/api/spots" | "/api/spots/status" | "/api/spots/bands" | "/api/spots/heard"
    ) && crate::owns::owns(app, "spots")
}

/// The buffer pruned and the marks for it, for an answer made from both. None: the TypeScript server's.
pub fn with_spots<T>(
    app: &AppState,
    c: &rusqlite::Connection,
    f: impl FnOnce(&[Spot], &core::Worked, &Look) -> T,
) -> Option<T> {
    spots::prune(app);
    let (worked, needs) = spots::refresh(app, c, false)?;
    let cty: Arc<Cty> = app.cty(c);
    let places = spots::cached_places(app, c)?;
    let list = mem(app).buffer.list();
    let look = Look {
        cty: &cty,
        places: &places,
        needs: &needs,
    };
    Some(f(&list, &worked, &look))
}

pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let (path, q) = (req.path.clone(), req.query.clone());
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        match path.as_str() {
            "/api/spots/status" => {
                let m = mem(&a);
                let s = &m.status;
                let last = [&s.cluster, &s.rbn, &s.pota, &s.hamalert]
                    .iter()
                    .filter_map(|x| x.last_spot.clone())
                    .filter(|x| !x.is_empty())
                    .max();
                let out = serde_json::to_value(StatusOut {
                    sources: s,
                    spots: m.buffer.len(),
                    last_spot: last,
                });
                Some(Reply::json(200, &out.ok()?))
            }
            "/api/spots/heard" => {
                let stations = a.stations()?;
                let home = live_station(&stations, &a.today())
                    .and_then(|s| grid_to_lat_lon(&s.grid));
                let m = mem(&a);
                // (the real clock, as there)
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64);
                let bands = core::heard(&m.heard, home, now);
                Some(Reply::json(
                    200,
                    &json!({ "enabled": m.status.rbn.enabled, "connected": m.status.rbn.connected, "minutes": 30, "bands": bands }),
                ))
            }
            _ => {
                let c = a.db.ready()?;
                let out = with_spots(&a, &c, |list, worked, look| match path.as_str() {
                    "/api/spots" => Value::Array(core::query_spots(list, worked, look, &q)),
                    _ => core::band_counts(list, worked, look, &q),
                })?;
                Some(Reply::json(200, &out))
            }
        }
    })
    .await
    .ok()?
}

#[derive(serde::Serialize)]
struct StatusOut<'a> {
    sources: &'a spots::Sources,
    spots: usize,
    #[serde(rename = "lastSpot")]
    last_spot: Option<String>,
}

// ── a spot of our own signal ──────────────────────────────────────────────────────────────────────────────────────

pub fn is_write(app: &AppState, req: &Req) -> bool {
    req.method == Method::POST && req.path == "/api/spots/self" && crate::owns::owns(app, "spots")
}

fn reply(status: u16, v: Value) -> Out {
    Out::Reply(Reply::json(status, &v), false)
}

fn not_connected(why: Option<String>) -> Out {
    let why = why.filter(|w| !w.is_empty());
    let why = why.map_or(String::new(), |w| format!(": {w}"));
    reply(
        503,
        json!({ "error": format!("the DX cluster is not connected{why}") }),
    )
}

fn set_state(c: &rusqlite::Connection, k: &str, v: &str) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        [k, v],
    )
}

/// JSON with each number too large for a double written as the text "Infinity": JavaScript reads `1e400` as
/// Infinity and serde refuses it. `Number` and `String` of that text give what they give of the number.
fn finite(text: &str) -> String {
    let b = text.as_bytes();
    let (mut out, mut done, mut i) = (String::new(), 0, 0);
    let mut quoted = false;
    while i < b.len() {
        match b[i] {
            b'\\' if quoted => i += 1,
            b'"' => quoted = !quoted,
            b'-' | b'0'..=b'9' if !quoted => {
                let len = b[i..]
                    .iter()
                    .take_while(|c| matches!(c, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'))
                    .count();
                if let Ok(n) = text[i..i + len].parse::<f64>()
                    && n.is_infinite()
                {
                    out.push_str(&text[done..i]);
                    out.push_str(if n < 0.0 {
                        "\"-Infinity\""
                    } else {
                        "\"Infinity\""
                    });
                    done = i + len;
                }
                i += len;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&text[done..]);
    out
}

/// A read or a write of the log alone in this process, waiting at most `budget` for another program.
async fn with_log<T: Send + 'static>(
    app: &Arc<AppState>,
    f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Option<T> {
    let budget = app
        .settings
        .var("W1GIV_WRITE_BUDGET_MS")
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(30));
    let _held = tokio::time::timeout(budget, WRITE_LOCK.lock()).await.ok()?;
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let c = a.db.open_write()?;
        c.busy_timeout(budget).ok()?;
        f(&c).ok()
    })
    .await
    .ok()?
}

/// The route of the "Spot me" button, its checks in the TypeScript's order. What it sends is public and cannot be
/// taken back: it is written to the one connection that is logged in, once, and never again. The 15 minutes are
/// stamped before it goes out, and put back only when the line never left this server. Whatever the cluster answers,
/// and when the connection closes, they stay: a spot is never sent again on a guess. If putting them back fails (the
/// log busy) the answer is 503 and the stamp stays.
pub async fn write(app: &Arc<AppState>, ct: Option<String>, body: Vec<u8>) -> Out {
    debug_assert!(body.len() <= MAX_BODY);
    let text = String::from_utf8_lossy(&body);
    let json_type = ct
        .as_deref()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    let b: Value = if json_type {
        let text = if text.is_empty() { "null" } else { &text };
        match crate::db::js_value(text).or_else(|| crate::db::js_value(&finite(text))) {
            Some(v) => v,
            None => return reply(400, json!({ "error": "send JSON" })),
        }
    } else {
        Value::Null
    };
    // (`writable`: the log free for a change before the handler runs)
    let free = with_log(app, |c| c.execute_batch("BEGIN IMMEDIATE; COMMIT")).await;
    if free.is_none() {
        return reply(503, json!({ "error": BUSY }));
    }
    let freq = b.get("freq").map_or(f64::NAN, w1giv_core::rigs::js_number);
    let band = freq
        .is_finite()
        .then(|| band_from_freq(Some(&jsutil::number_to_string(freq / 1e6))))
        .flatten();
    let Some(band) = band else {
        return reply(400, json!({ "error": "freq: not on an amateur band" }));
    };
    let mode: String = b
        .get("mode")
        .filter(|m| !m.is_null())
        .map(js_string)
        .unwrap_or_default()
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .take(8)
        .collect();
    let mode = if mode.is_empty() { "FT8".into() } else { mode };
    let Some(stations) = app.stations() else {
        return Out::Forward;
    };
    let Some(st) = live_station(&stations, &app.today()) else {
        return reply(400, json!({ "error": "no live station" }));
    };
    let writer = match spots::writer(app) {
        Ok(w) => w,
        Err(why) => return not_connected(why),
    };
    let key = format!("spots.self.{band}");
    // read, compared and stamped in one transaction: two presses send one
    let (k, a) = (key.clone(), app.clone());
    let noted = with_log(app, move |c| {
        let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
        let last = crate::db::get_state(&tx, &k).map_or(0.0, |v| jsutil::number(&v));
        let now = crate::routes::contests::clock_ms(&a);
        if (now as f64 - last) < GAP_MS as f64 {
            return Ok(Err(GAP_MS as f64 - (now as f64 - last)));
        }
        set_state(&tx, &k, &now.to_string())?;
        tx.commit()?;
        Ok(Ok(last))
    })
    .await;
    let last = match noted {
        None => return reply(503, json!({ "error": BUSY })),
        Some(Err(left)) => {
            let min = jsutil::number_to_string((left / 60_000.0).ceil());
            let band = band.to_lowercase();
            return reply(
                429,
                json!({ "error": format!("already sent a spot on {band}: again in {min} min") }),
            );
        }
        Some(Ok(last)) => last,
    };
    let line = core::self_spot_line(freq, &st.callsign, &mode, &st.grid);
    let me = core::split_call(&st.callsign).0;
    let mut heard: Vec<String> = vec![];
    let mut listening = spots::listen(app);
    let ms = |name, dflt| Duration::from_millis(spots::env_ms(app, name, dflt));
    let until = tokio::time::Instant::now() + ms("W1GIV_SPOTS_ANSWER_MS", 8_000);
    let (written, was_written) = tokio::sync::oneshot::channel();
    let queued = writer
        .send(spots::Outgoing {
            line: line.clone(),
            written,
        })
        .is_ok();
    // "gone": the line certainly never left. "closed": it may or may not have.
    let fate = if !queued {
        "gone"
    } else {
        match tokio::time::timeout_at(until, was_written).await {
            Ok(Ok(true)) => "sent",
            // the connection ended with the line still waiting
            Ok(Err(_)) => "gone",
            Ok(Ok(false)) | Err(_) => "closed",
        }
    };
    let result = if fate != "sent" {
        fate
    } else {
        let (mut until, mut refused) = (until, false);
        loop {
            let l = match tokio::time::timeout_at(until, listening.lines.recv()).await {
                Err(_) if refused => break "refused",
                Err(_) => break "quiet",
                Ok(Some(Some(l))) => l,
                Ok(_) => break "closed",
            };
            let ours = core::parse_dx_line(&l, core::Source::Cluster, 0, &|_| None)
                .is_some_and(|s| core::split_call(&s.call).0 == me);
            if ours {
                break "echo";
            }
            if core::is_somebodys(&l) {
                continue;
            }
            let t = jsutil::trim(&l);
            if !t.is_empty() {
                heard.push(t.to_string());
                if heard.len() > 3 {
                    heard.remove(0);
                }
            }
            // a welcome text can hold these words too: our own spot coming back still settles it
            if !refused && core::is_refusal(&l) {
                refused = true;
                until = tokio::time::Instant::now() + ms("W1GIV_SPOTS_REFUSAL_MS", 3_000);
            }
        }
    };
    drop(listening);
    if result == "gone" {
        let back = jsutil::number_to_string(last); // nothing went out
        let saved = with_log(app, move |c| set_state(c, &key, &back)).await;
        if saved.is_none() {
            return reply(503, json!({ "error": BUSY }));
        }
        return not_connected(mem(app).status.cluster.last_error.clone());
    }
    if result == "closed" {
        return reply(
            503,
            json!({ "error": "the DX cluster closed the connection: the spot may not have gone out" }),
        );
    }
    reply(
        200,
        json!({ "sent": line, "result": result, "reply": heard }),
    )
}
