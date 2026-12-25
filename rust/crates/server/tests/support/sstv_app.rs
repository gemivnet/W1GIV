//! The station app and the page, as the SSTV and station tests play them: requests with a token, a picture to send,
//! audio to hear.
#![allow(dead_code)]

use super::sides::{Side, mask};
use base64::Engine;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// A request with what the station app sends: its token. The answer's status and bytes.
pub async fn raw(
    s: &Side,
    token: Option<&str>,
    method: &str,
    path: &str,
    kind: &str,
    body: Vec<u8>,
) -> (u16, String, Vec<u8>) {
    let mut r = s
        .client
        .request(method.parse().unwrap(), format!("{}{path}", s.base))
        .header("x-w1giv", "1")
        .header("content-type", kind)
        .body(body);
    if let Some(t) = token {
        r = r.header("authorization", format!("Bearer {t}"));
    }
    let r = r
        .send()
        .await
        .unwrap_or_else(|e| panic!("{method} {path}: {e}"));
    let status = r.status().as_u16();
    let kind = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    (status, kind, r.bytes().await.unwrap().to_vec())
}

pub async fn call(
    s: &Side,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let body = body.map_or_else(Vec::new, |b| b.to_string().into_bytes());
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let (status, _, b) = raw(s, token, method, path, "application/json", body.clone()).await;
        let v: Value = serde_json::from_slice(&b)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&b).into_owned()));
        // one test process has one write lock for all its servers, and a loaded disk is slow: asked again, as the
        // page would be
        if status != 503 || Instant::now() > end {
            return (status, v);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub async fn get(s: &Side, path: &str) -> Value {
    let (c, v) = call(s, None, "GET", path, None).await;
    assert_eq!(c, 200, "{path}: {v}");
    v
}

pub async fn post(s: &Side, path: &str, body: Value) -> (u16, Value) {
    call(s, None, "POST", path, Some(body)).await
}

/// A paired station app on this server.
pub struct App {
    pub token: String,
}

impl App {
    pub async fn pair(s: &Side) -> App {
        // a released app: its "done" is taken for the radio's word
        App::pair_as(s, "1.14.12").await
    }

    pub async fn pair_as(s: &Side, version: &str) -> App {
        let (c, code) = post(s, "/api/station/pair-code", json!({})).await;
        assert_eq!(c, 200, "{code}");
        let (c, v) = post(
            s,
            "/api/station/pair",
            json!({ "code": code["code"], "name": "Shack", "platform": "linux", "host": "shack", "version": version }),
        )
        .await;
        assert_eq!(c, 200, "{v}");
        App {
            token: v["token"].as_str().unwrap().into(),
        }
    }

    pub async fn poll(&self, s: &Side, body: Value) -> (u16, Value) {
        call(s, Some(&self.token), "POST", "/api/sstv/agent", Some(body)).await
    }

    /// A poll that says it is there and can play; `playing`: the picture and what it says of it.
    pub async fn says(&self, s: &Side, playing: Option<(i64, &str)>) -> Value {
        let mut b = json!({ "listening": true, "canPlay": true, "device": "USB Audio CODEC" });
        if let Some((id, state)) = playing {
            b["playing"] = json!({ "id": id, "state": state });
        }
        let (c, v) = self.poll(s, b).await;
        assert_eq!(c, 200, "{v}");
        v
    }

    pub async fn audio(&self, s: &Side, pcm: &[i16]) -> (u16, Value) {
        let b: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
        call(
            s,
            Some(&self.token),
            "POST",
            "/api/sstv/agent/audio",
            Some(json!({ "rate": 12000, "pcm": b64(&b) })),
        )
        .await
    }
}

/// A small picture to send, as the page sends it.
pub fn card(mode: &str) -> Value {
    let rgb: Vec<u8> = (0..16 * 16 * 3).map(|i| (i * 7 % 251) as u8).collect();
    json!({ "mode": mode, "width": 16, "height": 16, "rgb": b64(&rgb), "to": " k1abc ", "kind": "reply" })
}

/// Waits until the page's status says so.
pub async fn until(s: &Side, what: &str, f: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let v = get(s, "/api/sstv").await;
        if f(&v) {
            return v;
        }
        assert!(Instant::now() < end, "waited for {what}: {v}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// The rig is free again.
pub async fn free(s: &Side) -> Value {
    until(s, "the rig to be free", |v| v["held"].is_null()).await
}

/// Ids, times and durations that differ between two runs.
pub fn steady(v: &Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    // each server has a WSJT-X port of its own
                    if k == "udp" && x.get("port").is_some() {
                        x["port"] = json!("*");
                    } else if matches!(k.as_str(), "elapsedS" | "pairedAt" | "lastSeen" | "uptime")
                    {
                        *x = json!("*");
                    } else {
                        walk(x);
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(walk),
            _ => {}
        }
    }
    let mut v = mask(v);
    walk(&mut v);
    v
}
