//! The station app's side of the server's API. Every call carries `X-W1GIV: 1` (the server refuses changes without
//! it) and, once paired, the station's token.
use anyhow::{Result, anyhow};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug)]
pub struct ServerError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ServerError {}

/// The HTTP status of an error from [`Client`], when it came from the server's answer.
pub fn status_of(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<ServerError>().map(|s| s.status)
}

/// What a call posts: nothing (a GET), a JSON value, or JSON text built by the caller.
pub enum Body {
    None,
    Json(Value),
    Raw(String),
}

#[derive(Clone)]
pub struct Client {
    pub server: String,
    token: Option<String>,
    http: reqwest::Client,
}

impl Client {
    pub fn new(server: &str, token: Option<&str>) -> Client {
        // no proxy, as Node's fetch: the server is on the LAN
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("http client");
        Client {
            server: server.trim_end_matches('/').to_string(),
            token: token.map(str::to_string),
            http,
        }
    }

    fn headers(&self, json: bool) -> reqwest::header::HeaderMap {
        use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
        let mut h = HeaderMap::new();
        h.insert("X-W1GIV", HeaderValue::from_static("1"));
        if json {
            h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        h.insert(USER_AGENT, HeaderValue::from_static("w1giv-station"));
        if let Some(t) = &self.token
            && let Ok(v) = HeaderValue::from_str(&format!("Bearer {t}"))
        {
            h.insert(AUTHORIZATION, v);
        }
        h
    }

    /// GET (no body) or POST; the JSON answer, `Null` when the answer is empty or not JSON.
    pub async fn call_value(&self, path: &str, body: Body, timeout_ms: u64) -> Result<Value> {
        let url = format!("{}{}", self.server, path);
        let req = match body {
            Body::None => self.http.get(&url),
            Body::Json(v) => self.http.post(&url).body(serde_json::to_string(&v)?),
            Body::Raw(s) => self.http.post(&url).body(s),
        };
        let res = req
            .headers(self.headers(true))
            .timeout(Duration::from_millis(timeout_ms))
            .send()
            .await
            .map_err(|e| anyhow!("{}", describe(&e)))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| anyhow!("{}", describe(&e)))?;
        let j: Value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        if !status.is_success() {
            let message = j
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
            return Err(ServerError {
                status: status.as_u16(),
                message,
            }
            .into());
        }
        Ok(j)
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Body,
        timeout_ms: u64,
    ) -> Result<T> {
        Ok(serde_json::from_value(
            self.call_value(path, body, timeout_ms).await?,
        )?)
    }

    /// A file from the server (an SSTV picture as WAV).
    pub async fn bytes(&self, path: &str, timeout_ms: u64) -> Result<Vec<u8>> {
        let res = self
            .http
            .get(format!("{}{}", self.server, path))
            .headers(self.headers(false))
            .timeout(Duration::from_millis(timeout_ms))
            .send()
            .await
            .map_err(|e| anyhow!("{}", describe(&e)))?;
        if !res.status().is_success() {
            return Err(ServerError {
                status: res.status().as_u16(),
                message: format!("HTTP {}", res.status().as_u16()),
            }
            .into());
        }
        Ok(res
            .bytes()
            .await
            .map_err(|e| anyhow!("{}", describe(&e)))?
            .to_vec())
    }
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout".to_string()
    } else {
        format!("fetch failed: {e}")
    }
}
