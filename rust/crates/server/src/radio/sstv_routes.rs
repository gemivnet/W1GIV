//! The routes of SSTV (`/api/sstv*`) and of the station app (`/api/station/*`) when this server runs the radios. Each is
//! carried out on a thread of its own; Halt's and Stop's read no body and no settings before the picture is stopped.

use super::station::{self, Answer, BUSY, NOT_PAIRED};
use super::{Fail, R, sstv, sstv_send, sstv_store};
use crate::respond::{Asked, Reply, finish};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{Method, Request};
use axum::response::Response;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Status,
    On,
    Off,
    Live,
    Images,
    Picture(i64),
    Qso(i64),
    Photos,
    AddPhoto,
    Photo(i64),
    DeletePhoto(i64),
    Send,
    Stop,
    Iss,
    IssStop,
    Agent,
    AgentAudio,
    Wav(i64),
    PairCode,
    Pair,
    Hello,
    Beat,
    Agents,
    Change(i64),
    /// The id as a number and as the path had it (the event names it so).
    Unpair(i64, String),
}

fn digits(s: &str) -> Option<i64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().unwrap_or(i64::MAX))
}

pub fn route(method: &Method, path: &str) -> Option<Route> {
    use Route as T;
    let get = *method == Method::GET || *method == Method::HEAD;
    let post = *method == Method::POST;
    let delete = *method == Method::DELETE;
    Some(match path {
        "/api/sstv" if get => T::Status,
        "/api/sstv/on" if post => T::On,
        "/api/sstv/off" if post => T::Off,
        "/api/sstv/live.png" if get => T::Live,
        "/api/sstv/images" if get => T::Images,
        "/api/sstv/photos" if get => T::Photos,
        "/api/sstv/photos" if post => T::AddPhoto,
        "/api/sstv/send" if post => T::Send,
        "/api/sstv/stop" if post => T::Stop,
        "/api/sstv/iss" if post => T::Iss,
        "/api/sstv/iss/stop" if post => T::IssStop,
        "/api/sstv/agent" if post => T::Agent,
        "/api/sstv/agent/audio" if post => T::AgentAudio,
        "/api/station/pair-code" if post => T::PairCode,
        "/api/station/pair" if post => T::Pair,
        "/api/station/hello" if post => T::Hello,
        "/api/station/beat" if post => T::Beat,
        "/api/station/agents" if get => T::Agents,
        p => {
            if let Some(id) = p.strip_prefix("/api/sstv/agent/wav/") {
                return get.then(|| digits(id)).flatten().map(T::Wav);
            }
            if let Some(rest) = p.strip_prefix("/api/sstv/images/") {
                if get && let Some(id) = rest.strip_suffix(".png") {
                    return digits(id).map(T::Picture);
                }
                return post
                    .then(|| rest.strip_suffix("/qso").and_then(digits))
                    .flatten()
                    .map(T::Qso);
            }
            if let Some(id) = p.strip_prefix("/api/sstv/photos/").and_then(digits) {
                return match () {
                    () if get => Some(T::Photo(id)),
                    () if delete => Some(T::DeletePhoto(id)),
                    () => None,
                };
            }
            let said = p.strip_prefix("/api/station/agents/")?;
            let id = digits(said)?;
            return match () {
                () if *method == Method::PUT => Some(T::Change(id)),
                () if delete => Some(T::Unpair(id, said.to_string())),
                () => None,
            };
        }
    })
}

fn say(status: u16, v: &Value) -> Reply {
    Reply {
        status,
        headers: vec![],
        content_type: "application/json; charset=utf-8".into(),
        body: w1giv_core::rigs::stringify(v).into_bytes(),
    }
}

fn error(status: u16, m: &str) -> Reply {
    say(status, &json!({ "error": m }))
}

fn bytes(content_type: &str, body: Vec<u8>, cache: &str) -> Reply {
    Reply {
        status: 200,
        headers: vec![("cache-control".into(), cache.into())],
        content_type: content_type.into(),
        body,
    }
}

/// Everything a route needs of its request.
struct Asking {
    query: HashMap<String, String>,
    content_type: String,
    authorization: Option<String>,
    body: Vec<u8>,
    /// The Halts and Stops pressed when the request came in.
    seen: u64,
}

impl Asking {
    fn q(&self, k: &str) -> Option<&str> {
        self.query.get(k).map(String::as_str)
    }

    fn mime(&self) -> String {
        self.content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_lowercase()
    }

    /// `obj(c)`: a JSON object, and nothing for anything else. Err is the 400 for JSON that is none.
    fn object(&self) -> Result<Map<String, Value>, Reply> {
        if self.mime() != "application/json" {
            return Ok(Map::new());
        }
        let text = String::from_utf8_lossy(&self.body);
        let v: Value = serde_json::from_str(if text.is_empty() { "null" } else { &text })
            .map_err(|_| error(400, "send JSON"))?;
        Ok(match v {
            Value::Object(m) => m,
            _ => Map::new(),
        })
    }
}

/// A station route's answer, or what went wrong.
fn answered(r: R<Answer>) -> Reply {
    match r {
        Ok((status, v)) => say(status, &v),
        Err(f) => failed(f, 500),
    }
}

fn failed(f: Fail, status: u16) -> Reply {
    let m = f.message();
    error(if m == BUSY { 503 } else { status }, &m)
}

/// An SSTV route the page is told the reason of (`wrap`).
fn wrapped(r: R<Value>) -> Reply {
    match r {
        Ok(v) => say(200, &v),
        Err(f) => failed(f, 422),
    }
}

/// Who a request of the station app is from, or the answer to send instead.
fn agent(app: &AppState, a: &Asking, why: &str) -> Result<station::Agent, Reply> {
    match station::agent_of(app, a.authorization.as_deref()) {
        Ok(Some(x)) => Ok(x),
        Ok(None) => Err(error(401, why)),
        Err(f) => Err(failed(f, 500)),
    }
}

fn answer(app: &Arc<AppState>, route: Route, a: &Asking) -> Result<Reply, Reply> {
    use Route as T;
    const PAIR_FIRST: &str = "pair the station app first";
    let plain = |f: Fail| failed(f, 500);
    Ok(match route {
        T::Status => say(200, &sstv::status(app).map_err(plain)?),
        T::On => wrapped(sstv::switch_on(app, &a.object()?)),
        T::Off => wrapped(sstv::switch_off(app)),
        T::Live => match sstv::live_png(app) {
            Some(p) => bytes("image/png", p, "no-store"),
            None => error(404, "no picture coming in"),
        },
        T::Images => say(
            200,
            &sstv_store::images(app, a.q("dir"), a.q("limit"), a.q("before")).map_err(plain)?,
        ),
        T::Picture(id) => match sstv_store::picture(app, id).map_err(plain)? {
            Some(p) => bytes("image/png", p, "private, max-age=86400"),
            None => error(404, "no such picture"),
        },
        T::Qso(id) => match sstv_store::link_qso(app, id, &a.object()?) {
            Ok(Some(())) => say(200, &json!({ "ok": true })),
            Ok(None) => error(404, "no such picture"),
            Err(f) => failed(f, 422),
        },
        T::Photos => say(200, &sstv_store::photos(app).map_err(plain)?),
        T::AddPhoto => {
            let mime = a.mime();
            if !sstv_store::PHOTO_TYPES.contains(&mime.as_str()) {
                error(422, "a JPEG, PNG, WebP or GIF picture")
            } else if a.body.len() > sstv_store::PHOTO_MAX {
                error(422, "body too large")
            } else {
                wrapped(sstv_store::add_photo(app, &mime, a.q("name"), &a.body))
            }
        }
        T::Photo(id) => match sstv_store::photo(app, id).map_err(plain)? {
            Some((mime, data)) => bytes(&mime, data, "private, max-age=86400"),
            None => error(404, "no such photo"),
        },
        T::DeletePhoto(id) => {
            if sstv_store::delete_photo(app, id).map_err(plain)? {
                say(200, &json!({ "ok": true }))
            } else {
                error(404, "no such photo")
            }
        }
        T::Send => wrapped(sstv_send::start_send(app, &a.object()?, a.seen)),
        T::Stop => {
            let stopped = sstv_send::stop(app, "Stop pressed");
            if stopped {
                sstv_send::wait_ended(app);
            }
            say(200, &json!({ "stopped": stopped }))
        }
        T::Iss => wrapped(sstv::iss(app, &a.object()?)),
        T::IssStop => wrapped(sstv::iss_stop(app)),
        T::Agent => {
            let who = agent(app, a, PAIR_FIRST)?;
            let waited = who
                .version
                .as_deref()
                .is_some_and(w1giv_core::station::waits_after_unkey);
            say(200, &sstv_send::agent_poll(app, &a.object()?, waited))
        }
        T::AgentAudio => {
            agent(app, a, PAIR_FIRST)?;
            say(200, &json!({ "took": sstv::audio(app, &a.object()?) }))
        }
        T::Wav(id) => {
            agent(app, a, PAIR_FIRST)?;
            match sstv_send::waiting_wav(app, id) {
                Some(w) => bytes("audio/wav", w.to_vec(), "no-store"),
                None => error(404, "no such picture waiting"),
            }
        }
        T::PairCode => answered(station::pair_code(app)),
        T::Pair => answered(station::pair(app, &a.object()?)),
        T::Hello => {
            let who = agent(app, a, NOT_PAIRED)?;
            answered(station::hello(app, &who, a.object()?))
        }
        T::Beat => {
            agent(app, a, NOT_PAIRED)?;
            say(200, &json!({ "ok": true }))
        }
        T::Agents => answered(station::agents(app)),
        T::Change(id) => answered(station::change(app, id, &a.object()?)),
        T::Unpair(id, said) => answered(station::unpair(app, id, &said)),
    })
}

fn header(req: &Request<Body>, k: &str) -> Option<String> {
    req.headers()
        .get(k)
        .map(|v| v.as_bytes().iter().map(|&b| b as char).collect())
}

pub async fn serve(app: Arc<AppState>, req: Request<Body>, route: Route) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    // taken before anything is waited for: a Halt from here on stops what this request would send
    let seen = app.radio.sstv.stops_seen();
    let query = req
        .uri()
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    // (a closure holding the request across the body's await would make the future unsendable)
    let content_type = header(&req, "content-type").unwrap_or_default();
    let authorization = header(&req, "authorization");
    let reads = matches!(*req.method(), Method::GET | Method::HEAD | Method::DELETE)
        || matches!(
            route,
            Route::Stop | Route::Off | Route::Beat | Route::PairCode
        );
    let (parts, body) = req.into_parts();
    let (body, held) = if reads {
        (vec![], None)
    } else {
        match crate::serving::read_write_body(&app, &parts.headers, body).await {
            Ok((b, h)) => (b, Some(h)),
            Err(refused) => return *refused,
        }
    };
    let asking = Asking {
        query,
        content_type,
        authorization,
        body,
        seen,
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("radio".into())
        .spawn(move || {
            let _held = held;
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                answer(&app, route, &asking).unwrap_or_else(|r| r)
            }));
            let _ = tx.send(done);
        });
    let reply = match (spawned.is_ok(), rx.await) {
        (true, Ok(Ok(r))) => r,
        _ => error(500, "the request could not be carried out"),
    };
    finish(&asked, reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_as_the_typescript_matches_them() {
        let get = |p| route(&Method::GET, p);
        assert_eq!(get("/api/sstv/images/12.png"), Some(Route::Picture(12)));
        assert_eq!(get("/api/sstv/images/x.png"), None);
        assert_eq!(get("/api/sstv/agent/wav/3"), Some(Route::Wav(3)));
        assert_eq!(get("/api/sstv/agent/wav/3/"), None);
        assert_eq!(
            route(&Method::POST, "/api/sstv/images/4/qso"),
            Some(Route::Qso(4))
        );
        assert_eq!(
            route(&Method::DELETE, "/api/station/agents/007"),
            Some(Route::Unpair(7, "007".into()))
        );
        assert_eq!(route(&Method::GET, "/api/station/pair"), None);
    }
}
