//! What the server that runs alone answers where the front door would have passed a request on. There is nothing
//! behind it, so the answer is its own: a route that exists and cannot be answered exactly (something stored or sent
//! that this server does not read as JavaScript does) is refused in words, with nothing written; anything else is
//! `not found`, as the TypeScript server answers a path it has no route for.

use crate::respond::{Asked, Reply, finish};
use axum::body::Body;
use axum::http::{Method, Request, Response};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const REFUSAL: &str =
    "this server cannot read something this request needs exactly; nothing was changed";

/// The routes `createApp` of `src/server.ts` matches itself.
const SERVER_ROUTES: &[(&str, &str)] = &[
    ("GET", r"^/healthz$"),
    ("GET", r"^/licenses(/w1giv)?$"),
    (
        "GET",
        r"^/api/(version|status|stations|facets|awards|contests|qrz|clublog|hamqth|wrl)$",
    ),
    ("GET", r"^/api/qsos(\.adi)?$"),
    ("GET", r"^/api/qsos/[0-9]+$"),
    ("PUT", r"^/api/qsos/[0-9]+$"),
    ("DELETE", r"^/api/qsos/[0-9]+$"),
    ("POST", r"^/api/qsos/restore/[0-9]+$"),
    ("POST", r"^/api/qsos/[0-9]+/unbust$"),
    ("POST", r"^/api/(import|qsos|sync)$"),
    ("POST", r"^/api/(qrz|clublog|hamqth|wrl)/sync$"),
];

static ROUTES: LazyLock<Vec<(String, Regex)>> = LazyLock::new(|| {
    let v: Value = serde_json::from_str(include_str!("schema.json")).unwrap_or_default();
    let features = v["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r[0].as_str()?.to_string(), Regex::new(r[1].as_str()?).ok()?)));
    SERVER_ROUTES
        .iter()
        .filter_map(|(m, p)| Some((m.to_string(), Regex::new(p).ok()?)))
        .chain(features)
        .collect()
});

/// Whether the TypeScript server has a route for this.
pub fn known(method: &Method, path: &str) -> bool {
    let m = if method == Method::HEAD {
        "GET"
    } else {
        method.as_str()
    };
    ROUTES.iter().any(|(rm, re)| rm == m && re.is_match(path))
}

/// A body sent as JSON that is none.
async fn not_json(parts: &axum::http::request::Parts, body: Body) -> bool {
    let says_json = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        });
    if !says_json || !(parts.method == Method::POST || parts.method == Method::PUT) {
        return false;
    }
    match axum::body::to_bytes(body, crate::routes::write::MAX_BODY).await {
        Ok(b) => !b.is_empty() && serde_json::from_slice::<serde::de::IgnoredAny>(&b).is_err(),
        Err(_) => false,
    }
}

/// The answer in place of passing the request on.
pub async fn answer(req: Request<Body>) -> Response<Body> {
    let asked = Asked::from_parts(req.method(), req.headers());
    let (parts, body) = req.into_parts();
    let reply = if known(&parts.method, parts.uri.path()) {
        if not_json(&parts, body).await {
            // what `jsonBody` of the TypeScript server says
            Reply::json(400, &json!({ "error": "send JSON" }))
        } else {
            tracing::warn!("refused: {} {}", parts.method, parts.uri.path());
            Reply::json(500, &json!({ "error": REFUSAL }))
        }
    } else {
        Reply::json(404, &json!({ "error": "not found" }))
    };
    finish(&asked, reply)
}
