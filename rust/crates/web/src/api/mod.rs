//! Typed client for the W1GIV backend (port of web/src/api.ts). Same origin; every write carries X-W1GIV: 1, which the
//! server's guard (src/server.ts) requires and another web page cannot send without a CORS preflight.
use crate::util::enc;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub mod awards;
pub mod contest;
pub mod digital;
pub mod logentry;
pub mod logsvc;
pub mod lookup;
pub mod memories;
pub mod modeinfo;
pub mod models;
pub mod nets;
pub mod noise;
pub mod part97;
pub mod perf;
pub mod profiles;
pub mod psk;
pub mod qrz;
pub mod qsl;
pub mod qsl_desk;
pub mod reminders;
pub mod rigs;
pub mod sats;
pub mod scanner;
pub mod setup;
pub mod solar;
pub mod spots;
pub mod sstv;
pub mod stream;
pub mod tune;
pub mod vna;
pub mod wsjtx;
pub use models::*;

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    pub body: Option<Value>,
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
pub type ApiResult<T> = Result<T, ApiError>;

pub struct Reply {
    pub status: u16,
    pub ok: bool,
    pub text: String,
    pub total: Option<i64>,
}

/// fetch() that turns a network failure into an ApiError with status 0 and a plain message (a write says nothing was saved).
pub async fn net_fetch(
    method: &str,
    path: &str,
    body: Option<(String, String)>,
) -> ApiResult<Reply> {
    let write = !matches!(method, "GET" | "HEAD");
    let mut req = gloo_net::http::RequestBuilder::new(path).method(match method {
        "POST" => gloo_net::http::Method::POST,
        "PUT" => gloo_net::http::Method::PUT,
        "DELETE" => gloo_net::http::Method::DELETE,
        "PATCH" => gloo_net::http::Method::PATCH,
        _ => gloo_net::http::Method::GET,
    });
    if write {
        req = req.header("X-W1GIV", "1");
    }
    let unreachable = || ApiError {
        status: 0,
        message: if write {
            "Could not reach the w1giv server. Nothing was saved.".into()
        } else {
            "Could not reach the w1giv server.".into()
        },
        body: None,
    };
    let built = match body {
        Some((ct, text)) => req
            .header("Content-Type", &ct)
            .body(text)
            .map_err(|_| unreachable())?,
        None => req.build().map_err(|_| unreachable())?,
    };
    let res = built.send().await.map_err(|_| unreachable())?;
    let total = res
        .headers()
        .get("X-Total-Count")
        .and_then(|v| v.parse().ok());
    let text = res.text().await.map_err(|_| unreachable())?;
    Ok(Reply {
        status: res.status(),
        ok: res.ok(),
        text,
        total,
    })
}

fn fail(r: &Reply) -> ApiError {
    let body: Option<Value> = serde_json::from_str(&r.text).ok();
    let message = body
        .as_ref()
        .and_then(|b| b.get("error"))
        .and_then(|e| e.as_str())
        .map(String::from)
        .unwrap_or_else(|| format!("HTTP {}", r.status));
    ApiError {
        status: r.status,
        message,
        body,
    }
}

pub async fn request_raw(
    method: &str,
    path: &str,
    body: Option<(String, String)>,
) -> ApiResult<Reply> {
    let r = net_fetch(method, path, body).await?;
    if !r.ok {
        return Err(fail(&r));
    }
    Ok(r)
}
pub fn decode_pub<T: DeserializeOwned>(r: &Reply) -> ApiResult<T> {
    decode(r)
}
fn decode<T: DeserializeOwned>(r: &Reply) -> ApiResult<T> {
    serde_json::from_str(&r.text).map_err(|e| ApiError {
        status: r.status,
        message: format!("unexpected answer: {e}"),
        body: None,
    })
}
pub async fn get<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    decode(&request_raw("GET", path, None).await?)
}
pub async fn get_text(path: &str) -> ApiResult<String> {
    Ok(request_raw("GET", path, None).await?.text)
}
pub async fn send<T: DeserializeOwned>(
    method: &str,
    path: &str,
    body: &impl Serialize,
) -> ApiResult<T> {
    decode(
        &request_raw(
            method,
            path,
            Some((
                "application/json".into(),
                serde_json::to_string(body).unwrap_or_default(),
            )),
        )
        .await?,
    )
}
pub async fn post<T: DeserializeOwned>(path: &str, body: &impl Serialize) -> ApiResult<T> {
    send("POST", path, body).await
}
pub async fn put<T: DeserializeOwned>(path: &str, body: &impl Serialize) -> ApiResult<T> {
    send("PUT", path, body).await
}
pub async fn post_empty<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    decode(&request_raw("POST", path, None).await?)
}
pub async fn delete<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    decode(&request_raw("DELETE", path, None).await?)
}

/// `?a=1&b=2` from pairs, skipping empty values.
pub fn query(pairs: &[(&str, String)]) -> String {
    let q: Vec<String> = pairs
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect();
    if q.is_empty() {
        String::new()
    } else {
        format!("?{}", q.join("&"))
    }
}

pub async fn status() -> ApiResult<Status> {
    get("/api/status").await
}
pub async fn stations() -> ApiResult<Vec<Station>> {
    get("/api/stations").await
}
pub async fn facets() -> ApiResult<Facets> {
    get("/api/facets").await
}
pub async fn qsos(pairs: &[(&str, String)]) -> ApiResult<(Vec<Qso>, i64)> {
    let r = request_raw("GET", &format!("/api/qsos{}", query(pairs)), None).await?;
    let rows: Vec<Qso> = decode(&r)?;
    let total = r.total.unwrap_or(rows.len() as i64);
    Ok((rows, total))
}
pub async fn qso(id: i64) -> ApiResult<Qso> {
    get(&format!("/api/qsos/{id}")).await
}
pub async fn awards(station: &str) -> ApiResult<Awards> {
    get(&format!(
        "/api/awards{}",
        query(&[("station", station.to_string())])
    ))
    .await
}
pub async fn contests() -> ApiResult<Vec<Contest>> {
    get("/api/contests").await
}
pub async fn sync(upload: bool) -> ApiResult<Value> {
    post_empty(&format!("/api/sync?upload={upload}")).await
}

/// ARRL DXCC endorsements: every 50 to 250, every 25 to 300, then every 5.
pub fn next_endorsement(confirmed: i64) -> i64 {
    if confirmed < 250 {
        confirmed / 50 * 50 + 50
    } else if confirmed < 300 {
        confirmed / 25 * 25 + 25
    } else {
        confirmed / 5 * 5 + 5
    }
}

#[allow(unused)]
fn _keep(_: BTreeMap<String, Value>) {
    let _ = json!(null);
}
pub async fn awards_full(station: &str, via: &str) -> ApiResult<Awards> {
    get(&format!(
        "/api/awards{}",
        query(&[("station", station.to_string()), ("via", via.to_string())])
    ))
    .await
}

/// Send raw bytes (an ADIF file): the body goes as it is, so byte lengths in the file stay true.
async fn send_buffer<T: DeserializeOwned>(
    method: gloo_net::http::Method,
    path: &str,
    buf: &js_sys::ArrayBuffer,
) -> ApiResult<T> {
    let unreachable = || ApiError {
        status: 0,
        message: "Could not reach the w1giv server. Nothing was saved.".into(),
        body: None,
    };
    let req = gloo_net::http::RequestBuilder::new(path)
        .method(method)
        .header("X-W1GIV", "1")
        .header("Content-Type", "application/octet-stream")
        .body(buf)
        .map_err(|_| unreachable())?;
    let res = req.send().await.map_err(|_| unreachable())?;
    let text = res.text().await.map_err(|_| unreachable())?;
    let r = Reply {
        status: res.status(),
        ok: res.ok(),
        text,
        total: None,
    };
    if !r.ok {
        return Err(fail(&r));
    }
    decode(&r)
}
pub async fn post_buffer<T: DeserializeOwned>(
    path: &str,
    buf: &js_sys::ArrayBuffer,
) -> ApiResult<T> {
    send_buffer(gloo_net::http::Method::POST, path, buf).await
}
pub async fn put_buffer<T: DeserializeOwned>(
    path: &str,
    buf: &js_sys::ArrayBuffer,
) -> ApiResult<T> {
    send_buffer(gloo_net::http::Method::PUT, path, buf).await
}
