//! A reverse proxy to the TypeScript server: every route this server does not have yet goes there, the body streamed
//! both ways, the status and every header (the `X-W1GIV` request header included) kept.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode, Uri, header};
use http_body_util::BodyExt;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use std::time::Duration;

/// The client that talks to the TypeScript server.
#[derive(Clone)]
pub struct Proxy {
    base: String,
    client: Client<HttpConnector, Body>,
    end: Duration,
}

/// How long a request passed on may wait for the answer to begin. A client that has left cannot be told from one that
/// waits (it may have shut only its sending side), so without an end a server that hangs keeps every such request.
const FORWARD_END: Duration = Duration::from_secs(15 * 60);

/// Headers that belong to one connection, not to the message (RFC 9110 7.6.1).
const HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "upgrade",
];

fn strip_hop(h: &mut HeaderMap) {
    // names listed in Connection are hop-by-hop too
    let listed: Vec<String> = h
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| {
            v.split(',')
                .map(|s| s.trim().to_lowercase())
                .collect::<Vec<_>>()
        })
        .filter(|n| !KEPT.contains(&n.as_str()))
        .collect();
    for n in HOP.iter().map(|s| s.to_string()).chain(listed) {
        if let Ok(name) = HeaderName::from_bytes(n.as_bytes()) {
            h.remove(name);
        }
    }
    h.remove(header::TRANSFER_ENCODING);
}

/// What a `Connection` header may never take away: what the guard reads, and what frames the body.
const KEPT: [&str; 5] = [
    "host",
    "origin",
    "x-w1giv",
    "sec-fetch-site",
    "content-length",
];

/// The header of the internal routes. The TypeScript server allows them from loopback only, and everything passed on
/// reaches it from loopback, so it is taken off every request passed on (this server's own calls do not use `forward`).
pub const INTERNAL: &str = "x-w1giv-internal";

impl Proxy {
    pub fn new(base: &str) -> Self {
        let mut c = HttpConnector::new();
        c.set_nodelay(true);
        Proxy {
            base: base.trim_end_matches('/').to_string(),
            // A connection per request. Node closes one that was idle for some seconds, and a request sent on it at that
            // moment is lost (a POST is never repeated): a Halt must not depend on that. Over loopback this costs nothing.
            client: Client::builder(TokioExecutor::new())
                .pool_max_idle_per_host(0)
                .build(c),
            end: FORWARD_END,
        }
    }

    /// Another end time, in milliseconds (tests).
    pub fn ending_after(mut self, ms: Option<u64>) -> Self {
        if let Some(ms) = ms.filter(|ms| *ms > 0) {
            self.end = Duration::from_millis(ms);
        }
        self
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// The address on the TypeScript server for a path of a request: the base's scheme and authority, then the path and
    /// query as their own part, never joined as text (the target `*` would otherwise read as part of the host). None
    /// for a target that does not start with `/`.
    pub fn address(&self, path_and_query: &str) -> Option<Uri> {
        if !path_and_query.starts_with('/') {
            return None;
        }
        let mut parts = self.base.parse::<Uri>().ok()?.into_parts();
        parts.path_and_query = Some(path_and_query.parse().ok()?);
        Uri::from_parts(parts).ok()
    }

    /// Tell the TypeScript server a QSO changed, so its uploads start (`POST /api/internal/kick-uploads`). Never fails
    /// the caller: a server that does not answer will upload at its next scheduled run.
    pub async fn kick_uploads(&self, token: &str) {
        let Some(uri) = self.address("/api/internal/kick-uploads") else {
            return;
        };
        let Ok(req) = Request::builder()
            .method("POST")
            .uri(uri)
            .header("x-w1giv-internal", token)
            .header(header::CONTENT_LENGTH, "0")
            .body(Body::empty())
        else {
            return;
        };
        match tokio::time::timeout(std::time::Duration::from_secs(5), self.client.request(req))
            .await
        {
            Ok(Ok(res)) if res.status().is_success() => {}
            Ok(Ok(res)) => tracing::warn!("kick-uploads answered {}", res.status()),
            Ok(Err(e)) => tracing::warn!("kick-uploads failed: {e}"),
            Err(_) => tracing::warn!("kick-uploads timed out"),
        }
    }

    /// `POST <path and query>` with the shared token (an internal route of the TypeScript server). False when it did
    /// not take it.
    pub async fn post_internal(&self, path_and_query: &str, token: &str) -> bool {
        let Some(uri) = self.address(path_and_query) else {
            return false;
        };
        let Ok(req) = Request::builder()
            .method("POST")
            .uri(uri)
            .header("x-w1giv-internal", token)
            .header(header::CONTENT_LENGTH, "0")
            .body(Body::empty())
        else {
            return false;
        };
        matches!(
            tokio::time::timeout(Duration::from_secs(5), self.client.request(req)).await,
            Ok(Ok(res)) if res.status().is_success()
        )
    }

    /// `GET <path and query>` on the TypeScript server, as its JSON. None when it does not answer with one.
    pub async fn get_json(&self, path_and_query: &str) -> Option<serde_json::Value> {
        let req = Request::builder()
            .method("GET")
            .uri(self.address(path_and_query)?)
            .body(Body::empty())
            .ok()?;
        let res = tokio::time::timeout(Duration::from_secs(60), self.client.request(req))
            .await
            .ok()?
            .ok()?;
        if !res.status().is_success() {
            return None;
        }
        let body = res.into_body().collect().await.ok()?.to_bytes();
        serde_json::from_slice(&body).ok()
    }

    /// Send the request on and give back the answer as it is.
    pub async fn forward(&self, req: Request<Body>) -> Response<Body> {
        // the server that runs alone has nothing behind it
        if self.base.is_empty() {
            return crate::alone::refuse::answer(req).await;
        }
        let (mut parts, body) = req.into_parts();
        let pq = parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        let Some(uri) = self.address(pq) else {
            return bad_gateway("bad address");
        };
        parts.uri = uri;
        strip_hop(&mut parts.headers);
        parts.headers.remove(INTERNAL);
        let has_len = parts.headers.contains_key(header::CONTENT_LENGTH);
        let req = Request::from_parts(parts, body);
        let answer = tokio::time::timeout(self.end, self.client.request(req)).await;
        let Ok(answer) = answer else {
            return bad_gateway("the W1GIV server behind this one did not answer in time");
        };
        match answer {
            Ok(res) => {
                let (mut p, b) = res.into_parts();
                strip_hop(&mut p.headers);
                if !has_len && p.headers.get(header::CONTENT_LENGTH).is_none() {
                    // streamed (chunked) answers stay chunked
                }
                Response::from_parts(
                    p,
                    Body::new(b.map_err(|e| std::io::Error::other(e.to_string()))),
                )
            }
            Err(e) if crate::serving::timed_out(&e) => crate::serving::too_slow(),
            Err(e) if crate::serving::grew_too_big(&e) => crate::serving::too_big(),
            Err(e) => bad_gateway(&format!(
                "the W1GIV server behind this one did not answer: {e}"
            )),
        }
    }
}

/// This server's own 502, with the headers every answer of the two servers carries.
fn bad_gateway(msg: &str) -> Response<Body> {
    let body =
        w1giv_core::jsutil::to_json(&serde_json::json!({ "error": msg })).unwrap_or_default();
    let mut res = Response::new(Body::from(body));
    *res.status_mut() = StatusCode::BAD_GATEWAY;
    for (k, v) in crate::respond::SECURITY_HEADERS {
        res.headers_mut()
            .insert(HeaderName::from_static(k), HeaderValue::from_static(v));
    }
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_target_never_becomes_part_of_the_address() {
        let p = Proxy::new("http://127.0.0.1:18901/");
        for bad in [
            "*",
            "",
            "evil.example:80",
            "@evil.example",
            ":9/x",
            "http://evil.example/",
        ] {
            assert_eq!(p.address(bad), None, "{bad:?}");
        }
        for (pq, path) in [
            ("/api/x?a=1", "/api/x"),
            ("//evil.example/x", "//evil.example/x"),
            ("/@evil.example", "/@evil.example"),
        ] {
            let u = p.address(pq).unwrap();
            assert_eq!(u.host(), Some("127.0.0.1"), "{pq}");
            assert_eq!(u.port_u16(), Some(18901), "{pq}");
            assert_eq!(u.path(), path);
        }
    }

    #[test]
    fn a_connection_header_cannot_take_the_guarded_headers_away() {
        let mut h = HeaderMap::new();
        for (k, v) in [
            ("host", "w1giv.example"),
            ("origin", "http://evil.example"),
            ("x-w1giv", "1"),
            ("sec-fetch-site", "cross-site"),
            ("content-length", "3"),
            ("x-hop", "1"),
            (
                "connection",
                "host, Origin, x-w1giv, sec-fetch-site, content-length, x-hop",
            ),
        ] {
            h.insert(HeaderName::from_static(k), HeaderValue::from_static(v));
        }
        strip_hop(&mut h);
        for k in KEPT {
            assert!(h.contains_key(k), "{k}");
        }
        assert!(!h.contains_key("x-hop") && !h.contains_key("connection"));
    }
}
