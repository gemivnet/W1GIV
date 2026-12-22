//! The routes of the Digital page that only read or write the log: the saved messages (`digital/index.ts`) and the
//! QSOs held for review (`wsjtx.ts`, `/api/wsjtx/pending*`). `/api/digital/advice`, `/review` and `/log` need the
//! live WSJT-X link and are forwarded (their answers are in [`crate::digital::advice`], for the hub to serve);
//! so is DELETE of a held QSO, which the TypeScript server remembers so as not to log the contact by itself.

use super::Req;
use super::write::{Out, body_of};
use crate::digital::{self, pending};
use crate::respond::Reply;
use crate::state::AppState;
use axum::http::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::jsutil;

const BUSY: &str = "the log is in use by another program; try again in a moment";

pub fn is_read(path: &str) -> bool {
    matches!(path, "/api/digital/messages" | "/api/wsjtx/pending")
}

pub fn is_write(req: &Req) -> bool {
    req.method == Method::POST
        && matches!(
            req.path.as_str(),
            "/api/wsjtx/pending/retry" | "/api/wsjtx/pending/log"
        )
}

fn first<'a>(req: &'a Req, k: &str) -> Option<&'a str> {
    req.query
        .iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
}

/// None: the TypeScript server answers (it words the errors).
pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let now = digital::now_ms();
    if req.path == "/api/wsjtx/pending" {
        let a = app.clone();
        return tokio::task::spawn_blocking(move || {
            let c = a.db.ready()?;
            if !pending::has_kind(&c).ok()? {
                return None;
            }
            let list = pending::pending_list(&c).ok()?;
            Some(Reply::json(200, &json!({ "pending": list })))
        })
        .await
        .ok()?;
    }
    let q = first(req, "q").unwrap_or("").to_string();
    let limit = digital::messages::limit_of(first(req, "limit"));
    let key = jsutil::to_json(&json!([q, limit])).ok()?;
    let a = app.clone();
    let body = app
        .digital
        .searches
        .get(key, Duration::from_millis(2000), move || {
            digital::with_log(&a, now, |cx| digital::messages::answer(cx, &q, limit))
                .ok()
                .and_then(|v| jsutil::to_json(&v).ok())
                .map(String::into_bytes)
                .ok_or(None)
        })
        .await
        .ok()?;
    let mut reply = Reply::json(200, &Value::Null);
    reply.body = body.as_ref().clone();
    Some(reply)
}

/// `Number(v)` of a JSON value.
fn number_of(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => jsutil::number(s),
        Value::Array(_) => jsutil::number(&w1giv_core::log::js_string(v)),
        Value::Object(_) => f64::NAN,
    }
}

pub async fn write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: &[u8]) -> Out {
    let b = match body_of(ct.as_deref(), body) {
        Ok(b) => b,
        Err(out) => return out,
    };
    let id = b.as_object().and_then(|o| o.get("id")).map(number_of);
    let anyway = req.path == "/api/wsjtx/pending/log";
    let refuse = |status, m: &str| Out::Reply(Reply::json(status, &json!({ "error": m })), false);
    if anyway && !id.is_some_and(|n| n.fract() == 0.0 && n >= 1.0) {
        return refuse(422, "id: the held QSO to log");
    }
    let budget = app
        .settings
        .var("W1GIV_WRITE_BUDGET_MS")
        .and_then(|v| v.parse().ok())
        .map_or(Duration::from_secs(30), Duration::from_millis);
    let until = Instant::now() + budget;
    let a = app.clone();
    let done = tokio::task::spawn_blocking(move || {
        // everything is read before anything is written: what cannot be read goes to the TypeScript server
        let c = a.db.ready()?;
        if !pending::has_kind(&c).ok()? || pending::to_retry(&c, id).is_err() {
            return None;
        }
        Some(pending::retry_pending(
            &a,
            digital::now_ms(),
            id,
            anyway,
            until,
        ))
    })
    .await;
    match done {
        Ok(Some(Ok(r))) if anyway && r.logged == 0 => refuse(
            422,
            "the log did not take it: check the station profile for its grid and call",
        ),
        Ok(Some(Ok(r))) => Out::Reply(
            Reply::json(200, &json!({ "logged": r.logged, "still": r.still })),
            r.logged > 0,
        ),
        Ok(Some(Err(e))) if e.is_busy() => refuse(503, BUSY),
        Ok(Some(Err(e))) => refuse(500, &e.to_string()),
        Ok(None) => Out::Forward,
        Err(_) => refuse(500, "the request could not be carried out"),
    }
}
