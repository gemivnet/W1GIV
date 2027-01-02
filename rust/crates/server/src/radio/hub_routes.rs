//! The routes of `src/features/wsjtx.ts`, of the Digital page that need the live link, and the PSK Reporter switch. Each
//! is carried out on a thread of its own. **Halt** reads its body only for a moment and waits for nothing else.

use super::hub::Hub;
use super::hub_app::iso;
use super::hub_state::{Asked as AskedFor, Inner, NOT_LISTENING};
use super::rig_lease::lk;
use crate::digital::{self, advice, pending, with_log};
use crate::respond::{Asked, Reply, finish};
use axum::body::Body;
use axum::http::{Method, Request};
use axum::response::Response;
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::wsjtx::answer::Click;
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::configure::configure_from;
use w1giv_core::wsjtx::link::STALE_MS;
use w1giv_core::wsjtx::slot::band_of;
use w1giv_core::wsjtx::status::{free_text_check, swr_setting};
use w1giv_core::wsjtx::types::Asked as AskedTo;
use w1giv_core::wsjtx::{Outgoing, cq, queue};

const HALTED_SINCE: &str = "Halt was pressed: click again";
const NONE_HEARD: &str = "no WSJT-X has been heard from: set its UDP Server to this server";
const BUSY: &str = "the log is in use by another program; try again in a moment";
/// How long a Halt's body is waited for; without it, everything is halted.
const HALT_BODY_WAIT_MS: f64 = 500.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Route {
    Json,
    Watching,
    Who,
    Advice,
    Review,
    PskGet,
    Reply,
    Audio,
    RestartRig,
    Start,
    Tries,
    Swr,
    Configure,
    Clear,
    Replay,
    Location,
    Configuration,
    Halt,
    Unqueue,
    Press,
    StopCq,
    Freetext,
    Boost,
    PskSet,
    LogByHand,
    Discard(i64),
}

pub fn route(method: &Method, path: &str) -> Option<Route> {
    let get = *method == Method::GET || *method == Method::HEAD;
    let post = *method == Method::POST;
    if *method == Method::DELETE {
        let id = path.strip_prefix("/api/wsjtx/pending/")?;
        return (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .then(|| Route::Discard(id.parse().unwrap_or(-1)));
    }
    Some(match path {
        "/api/wsjtx" if get => Route::Json,
        "/api/wsjtx/watching" if post => Route::Watching,
        "/api/who" if get => Route::Who,
        "/api/digital/advice" if get => Route::Advice,
        "/api/digital/review" if get => Route::Review,
        "/api/psk/upload" if get => Route::PskGet,
        "/api/wsjtx/reply" if post => Route::Reply,
        "/api/wsjtx/audio" if post => Route::Audio,
        "/api/wsjtx/restart-rig" if post => Route::RestartRig,
        "/api/wsjtx/start" if post => Route::Start,
        "/api/wsjtx/tries" if post => Route::Tries,
        "/api/wsjtx/swr" if post => Route::Swr,
        "/api/wsjtx/configure" if post => Route::Configure,
        "/api/wsjtx/clear" if post => Route::Clear,
        "/api/wsjtx/replay" if post => Route::Replay,
        "/api/wsjtx/location" if post => Route::Location,
        "/api/wsjtx/configuration" if post => Route::Configuration,
        "/api/wsjtx/halt" if post => Route::Halt,
        "/api/wsjtx/unqueue" if post => Route::Unqueue,
        "/api/wsjtx/press" if post => Route::Press,
        "/api/wsjtx/stop-cq" if post => Route::StopCq,
        "/api/wsjtx/freetext" if post => Route::Freetext,
        "/api/wsjtx/boost" if post => Route::Boost,
        "/api/psk/upload" if post => Route::PskSet,
        "/api/digital/log" if post => Route::LogByHand,
        _ => return None,
    })
}

/// A refusal or a failure.
pub enum No {
    /// 422: the page is told why.
    Refused(String),
    Status(u16, String),
}

type R = Result<Value, No>;

fn refused<T>(m: impl Into<String>) -> Result<T, No> {
    Err(No::Refused(m.into()))
}

fn failed<T>(m: impl Into<String>) -> Result<T, No> {
    Err(No::Status(500, m.into()))
}

fn from_log(e: digital::Fail) -> No {
    if e.is_busy() {
        No::Status(503, BUSY.into())
    } else {
        No::Status(500, e.to_string())
    }
}

fn reply(r: R) -> Reply {
    match r {
        Ok(v) => Reply::json(200, &v),
        Err(No::Refused(m)) => Reply::json(422, &json!({ "error": m })),
        Err(No::Status(s, m)) => Reply::json(s, &json!({ "error": m })),
    }
}

/// `Number(v)`; a field that is not there is NaN.
fn number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => jsutil::number(s),
        Some(v @ Value::Array(_)) => jsutil::number(&w1giv_core::log::js_string(v)),
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// `String(v ?? '')`.
fn string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => w1giv_core::log::js_string(v),
    }
}

/// The body as an object, as `obj(c)` of the TypeScript.
fn body_object(ct: Option<&str>, bytes: &[u8]) -> Result<Map<String, Value>, Reply> {
    match crate::routes::write::body_of(ct, bytes) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Ok(Map::new()),
        Err(crate::routes::write::Out::Reply(r, _)) => Err(r),
        Err(crate::routes::write::Out::Forward) => {
            Err(Reply::json(400, &json!({ "error": "send JSON" })))
        }
    }
}

pub async fn serve(hub: Arc<Hub>, req: Request<Body>, route: Route) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    if route == Route::Halt {
        return halt(hub, asked, req).await;
    }
    let query: HashMap<String, String> = req
        .uri()
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes()).fold(HashMap::new(), |mut m, (k, v)| {
                m.entry(k.into_owned()).or_insert(v.into_owned());
                m
            })
        })
        .unwrap_or_default();
    // a Halt pressed from here on stops what this request would key
    let seen = hub.presses();
    hub.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let ct = req
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let writes = *req.method() == Method::POST;
    let (parts, body) = req.into_parts();
    let (bytes, held) = if writes {
        match crate::serving::read_write_body(&hub.app, &parts.headers, body).await {
            Ok((b, h)) => (b, Some(h)),
            Err(refused) => return *refused,
        }
    } else {
        (vec![], None)
    };
    // the Digital page's log takes a body that cannot be read as no call
    let b = if !writes {
        Map::new()
    } else if route == Route::LogByHand {
        body_object(ct.as_deref(), &bytes).unwrap_or_default()
    } else {
        match body_object(ct.as_deref(), &bytes) {
            Ok(b) => b,
            Err(r) => return finish(&asked, r),
        }
    };
    if route == Route::Audio {
        let v = number(b.get("volume"));
        if !(0.0..=1.0).contains(&v) {
            return finish(&asked, reply(refused("volume: 0 to 1")));
        }
        let hold = b.get("hold").and_then(Value::as_bool);
        let slot = b.get("slot") == Some(&Value::Bool(true));
        hub.with(|i, _cx, _fx| i.app_slot = slot);
        let v = hub.audio_poll(v, 3500, hold).await;
        return finish(&asked, reply(Ok(v)));
    }
    // on its own thread: what was accepted is carried out though its sender goes away
    let (tx, rx) = tokio::sync::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("wsjtx-route".into())
        .spawn(move || {
            let _held = held;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                hub.answer_route(route, &query, &b, seen)
            }));
            let _ = tx.send(r);
        });
    let r = match (spawned, rx.await) {
        (Ok(_), Ok(Ok(r))) => r,
        _ => failed("the request could not be carried out"),
    };
    finish(&asked, reply(r))
}

/// The Halt button: every WSJT-X, whichever the page shows, and also when none is there.
async fn halt(hub: Arc<Hub>, asked: Asked, req: Request<Body>) -> Response {
    // counted on the headers: the body says only how much to stop, and may be slow
    hub.press_halt();
    let wait = super::env_ms(&hub.app, "W1GIV_HALT_BODY_WAIT_MS", HALT_BODY_WAIT_MS, 1.0);
    let body = tokio::time::timeout(wait, axum::body::to_bytes(req.into_body(), 64 * 1024))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let said = jsutil::js_value(&String::from_utf8_lossy(&body));
    let auto_only = said.as_ref().is_some_and(|v| v["autoOnly"] == true);
    let by: String = said
        .as_ref()
        .and_then(|v| v["by"].as_str())
        .unwrap_or("")
        .chars()
        .take(40)
        .collect();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (h, by2) = (hub.clone(), by.clone());
    let spawned = std::thread::Builder::new()
        .name("wsjtx-halt".into())
        .spawn(move || {
            let _ = tx.send(halted(&h, auto_only, &by2));
        });
    let done = match spawned {
        Ok(_) => rx
            .await
            .unwrap_or_else(|_| failed("the Halt could not be carried out")),
        // no thread to be had: here and now
        Err(_) => halted(&hub, auto_only, &by),
    };
    finish(&asked, reply(done))
}

fn halted(hub: &Hub, auto_only: bool, by: &str) -> R {
    let h = hub.halt_by(auto_only, by);
    if let Err(e) = &h.sent {
        return failed(e.clone());
    }
    let nothing = h.none && !hub.halt_ends(&h, auto_only).or_else(refused)?;
    // as in the TypeScript server: what the server itself had on the air is answered for first
    if h.flooded && (nothing || !h.none) {
        return refused(
            "some programs that say they are WSJT-X could not be sent the Halt (there are too many), and yours may be one of them. If the radio is transmitting, stop it at the radio",
        );
    }
    if nothing {
        if h.elsewhere {
            return refused(
                "no WSJT-X is linked now. The Halt was sent to where one was last heard, but nothing says that it arrived. If the radio is transmitting, stop it at the radio",
            );
        }
        return refused(
            "no WSJT-X is linked now, so the Halt reached none; nothing the server had planned will be sent. If the radio is transmitting, stop it at the radio",
        );
    }
    Ok(json!({ "ok": true }))
}

/// The instance asked for, else the one heard from last.
fn target(i: &Inner, b: &Map<String, Value>) -> Result<usize, No> {
    i.pick(b.get("id").and_then(Value::as_str))
        .map_or_else(|| refused(NONE_HEARD), Ok)
}

fn linked(i: &Inner) -> Result<(), No> {
    if i.sock.is_some() {
        Ok(())
    } else {
        failed(NOT_LISTENING)
    }
}

impl Hub {
    /// Every route but Halt and the audio poll. Blocking.
    fn answer_route(
        self: &Arc<Self>,
        route: Route,
        q: &HashMap<String, String>,
        b: &Map<String, Value>,
        seen: u64,
    ) -> R {
        let q = |k: &str| q.get(k).map(String::as_str);
        match route {
            Route::Json => {
                let since = q("since").map_or(0.0, jsutil::number);
                Ok(self.json(if since.is_nan() { 0.0 } else { since }))
            }
            Route::Watching => {
                let now = self.now();
                lk(&self.inner).page_at = now;
                Ok(json!({ "ok": true }))
            }
            Route::Who => Ok(self.who_list(q("calls").unwrap_or(""))),
            Route::Advice => self.advice_route(q("id"), q("need").unwrap_or("")),
            Route::Review => {
                let days = advice::days_of(q("days"));
                let view = self.view(None);
                let now = super::clock_ms(&self.app);
                with_log(&self.app, now, |cx| {
                    advice::review(cx, view.instance.as_ref(), days)
                })
                .map_err(from_log)
            }
            Route::PskGet => Ok(self.psk_status()),
            Route::PskSet => self
                .psk_set(b.get("on") == Some(&Value::Bool(true)))
                .map_err(|e| No::Status(500, e.message())),
            Route::LogByHand => self.log_by_hand(&string(b.get("call"))),
            Route::Discard(id) => self.discard(id),
            Route::Reply => self.reply_click(b, seen),
            Route::Freetext => self.free_text(b, seen),
            Route::RestartRig => self.restart_rig(),
            Route::Start => self.start_wsjtx(),
            Route::Tries => {
                let n = number(b.get("tries"));
                if !(n.fract() == 0.0 && (0.0..=20.0).contains(&n)) {
                    return refused("tries: 0 (keep calling) to 20");
                }
                let key = if b.get("first") == Some(&Value::Bool(true)) {
                    "wsjtx.tries.first"
                } else {
                    "wsjtx.tries"
                };
                self.set_state(key, &jsutil::number_to_string(n))?;
                Ok(json!({ "tries": Num(n) }))
            }
            Route::Swr => {
                let (warn, stop) = (number(b.get("warn")), number(b.get("stop")));
                let v = swr_setting(warn, stop).map_err(|e| No::Refused(e.into()))?;
                self.set_state("wsjtx.swr", &v)?;
                Ok(json!({ "warn": Num(warn), "stop": Num(stop) }))
            }
            Route::Boost => {
                let on = b.get("on") != Some(&Value::Bool(false));
                self.set_state("wsjtx.boost", if on { "1" } else { "0" })?;
                Ok(json!({ "on": on }))
            }
            Route::Configure => {
                let (cf, sent) = self.with(|i, cx, _| {
                    let k = target(i, b)?;
                    let cf =
                        configure_from(b, i.slots[k].inst.status.as_ref()).map_err(No::Refused)?;
                    linked(i)?;
                    let o = Outgoing::Configure(cf.clone());
                    let sent = i.send(cx, k, &o);
                    Ok::<_, No>((cf, sent))
                })?;
                sent.or_else(failed)?;
                let sent = serde_json::to_value(&cf).unwrap_or(Value::Null);
                Ok(json!({ "ok": true, "sent": sent }))
            }
            Route::Clear => {
                let w = match b.get("window") {
                    None | Some(Value::Null) => 0.0,
                    v => number(v),
                };
                self.packet_route(b, |i, k| {
                    if ![0.0, 1.0, 2.0].contains(&w) {
                        return refused("window: 0 band activity, 1 Rx frequency, 2 both");
                    }
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let bytes = codec::clear(&i.slots[k].inst.id, w as u8);
                    i.send_bytes(k, &bytes).or_else(failed)?;
                    if w != 1.0 {
                        i.slots[k].inst.decodes.clear();
                    }
                    Ok(())
                })
            }
            Route::Replay => self.packet_route(b, |i, k| {
                let bytes = codec::replay(&i.slots[k].inst.id);
                i.send_bytes(k, &bytes).or_else(failed)
            }),
            Route::Location => {
                let grid = jsutil::trim(&string(b.get("grid"))).to_string();
                self.packet_route(b, |i, k| {
                    if !grid_ok(&grid) {
                        return refused("grid must be 4 or 6 characters, like FN42 or FN42ab");
                    }
                    let g = grid[..4].to_uppercase() + &grid[4..].to_lowercase();
                    let bytes = codec::location(&i.slots[k].inst.id, &g);
                    i.send_bytes(k, &bytes).or_else(failed)
                })
            }
            Route::Configuration => {
                let name = jsutil::trim(&string(b.get("name"))).to_string();
                self.packet_route(b, |i, k| {
                    if name.is_empty() || jsutil::len16(&name) > 60 {
                        return refused("name the WSJT-X configuration to switch to");
                    }
                    let bytes = codec::switch_config(&i.slots[k].inst.id, &name);
                    i.send_bytes(k, &bytes).or_else(failed)
                })
            }
            Route::Unqueue => self.with(|i, cx, _| {
                let k = target(i, b)?;
                let was = i.slots[k].inst.queued.take();
                let mut a = i.action(Some(k), cx.now, "unqueue");
                a.call = was.map_or_else(String::new, |q| q.call);
                i.acted.push(a);
                Ok(json!({ "ok": true }))
            }),
            // a press the page sent nothing for: kept, and nothing else
            Route::Press => {
                let text =
                    |k: &str, n: usize| -> String { string(b.get(k)).chars().take(n).collect() };
                self.with(|i, cx, _| {
                    let k = i.pick(b.get("id").and_then(Value::as_str));
                    let mut a = i.action(k, cx.now, "lost");
                    a.call = text("call", 20);
                    a.message = text("message", 60);
                    a.result = text("why", 120);
                    i.acted.push(a);
                });
                Ok(json!({ "ok": true }))
            }
            Route::StopCq => {
                let contact = self.with(|i, cx, _| {
                    let k = target(i, b)?;
                    let a = i.action(Some(k), cx.now, "stop-cq");
                    i.acted.push(a);
                    i.halt_by = "Stop CQ".into();
                    let r = i.stop_cq(cx, k).or_else(failed);
                    i.halt_by.clear();
                    r
                })?;
                Ok(json!({ "ok": true, "contact": contact }))
            }
            Route::Halt | Route::Audio => failed("not a plain route"),
        }
    }

    /// Something done to one instance, answered `{ok: true}`.
    fn packet_route(
        &self,
        b: &Map<String, Value>,
        f: impl FnOnce(&mut Inner, usize) -> Result<(), No>,
    ) -> R {
        self.with(|i, _, _| {
            let k = target(i, b)?;
            f(i, k)
        })?;
        Ok(json!({ "ok": true }))
    }

    fn set_state(&self, k: &str, v: &str) -> Result<(), No> {
        super::state_set(&self.app, k, v).map_err(|e| No::Status(500, e.message()))?;
        self.refresh_env();
        Ok(())
    }

    fn who_list(self: &Arc<Self>, calls: &str) -> Value {
        let upper = calls.to_uppercase();
        let ok = |c: &&str| {
            (3..=15).contains(&c.len())
                && c.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
        };
        let mut out = Map::new();
        for c in upper.split(',').map(jsutil::trim).filter(ok).take(300) {
            if !out.contains_key(c)
                && let Some(w) = self.who_for(c)
            {
                let grid: Option<String> = self.app.db.ready().and_then(|db| {
                    db.query_row(
                        "SELECT json_extract(fields, '$.GRIDSQUARE') FROM qsos WHERE call = ? ORDER BY ts DESC LIMIT 1",
                        [c],
                        |r| r.get(0),
                    )
                    .ok()
                    .flatten()
                });
                let w = w.heard_in(grid.as_deref());
                out.insert(c.into(), serde_json::to_value(&w).unwrap_or(Value::Null));
            }
        }
        Value::Object(out)
    }

    fn advice_route(&self, id: Option<&str>, need: &str) -> R {
        let id = id.filter(|s| !s.is_empty());
        let view = self.view(id);
        let only = advice::only_of(need);
        let now = super::clock_ms(&self.app);
        with_log(&self.app, now, |cx| advice::advice(cx, &view, &only)).map_err(from_log)
    }

    fn log_by_hand(&self, call: &str) -> R {
        let born = self.look(|i, _| i.pick(None).map(|k| i.slots[k].inst.born));
        let view = self.view(None);
        let now = super::clock_ms(&self.app);
        let done = with_log(&self.app, now, |cx| {
            advice::log_call(cx, view.instance.as_ref(), call, |adif| {
                born.and_then(|born| self.taken(born, adif))
            })
        })
        .map_err(from_log)?;
        done.map_err(|r| No::Status(r.status, r.message))
    }

    /// DELETE of a held QSO, remembered so as not to log the contact by itself.
    fn discard(&self, id: i64) -> R {
        let app = &self.app;
        let c = app.db.ready().ok_or_else(|| No::Status(503, BUSY.into()))?;
        let row: Option<(String, String)> = c
            .query_row(
                "SELECT call, adif FROM wsjtx_pending WHERE id = ?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| from_log(e.into()))?;
        if let Some((call, adif)) = row
            && let Some(rec) = jsutil::js_value(&adif)
        {
            let band = rec["BAND"].as_str().unwrap_or("");
            pending::discarded(app, &call, band, super::clock_ms(app));
        }
        let done = digital::write(app, |c| {
            c.execute("DELETE FROM wsjtx_pending WHERE id = ?", [id])?;
            Ok(())
        })
        .map_err(from_log)?;
        match done {
            Some(()) => Ok(json!({ "ok": true })),
            None => Err(No::Status(503, BUSY.into())),
        }
    }

    /// [`Hub::answer_click`], kept with the station it named and what came of it.
    fn reply_click(&self, b: &Map<String, Value>, seen: u64) -> R {
        let (mut a, call) = self.look(|i, cx| {
            let k = i.pick(b.get("id").and_then(Value::as_str));
            let seq = number(b.get("seq"));
            #[allow(clippy::cast_precision_loss)]
            let call = k.and_then(|k| {
                let d = i.slots[k]
                    .inst
                    .decodes
                    .iter()
                    .find(|x| x.seq as f64 == seq)?;
                d.call.clone()
            });
            (i.action(k, cx.now, "click"), call)
        });
        let r = self.answer_click(b, seen);
        a.call = call.unwrap_or_default();
        a.message = string(b.get("message")).chars().take(60).collect();
        a.result = match &r {
            Ok(v) if v["queued"].is_object() => match v["queued"]["with"].as_str() {
                Some(w) => format!("queued: they work {w}"),
                None => "queued: after the contact under way".into(),
            },
            Ok(v) if v["next"] == true => "goes out in the next slot".into(),
            Ok(_) => "sent".into(),
            Err(No::Refused(m)) => format!("refused: {m}"),
            Err(No::Status(_, m)) => format!("failed: {m}"),
        };
        digital::record::record_action(&self.app, a);
        r
    }

    /// Answer a decode, as a double-click on it in WSJT-X would.
    fn answer_click(&self, b: &Map<String, Value>, seen: u64) -> R {
        // an acceptance or a class changed a moment ago counts for this click
        self.refresh_env();
        let seq = number(b.get("seq"));
        let queue = b.get("queue") == Some(&Value::Bool(true));
        let (done, waited) = mpsc::channel();
        let (next, clicked) = self.with(|i, cx, _fx| {
            let k = target(i, b)?;
            let inst = &i.slots[k].inst;
            #[allow(clippy::cast_precision_loss)]
            let Some(d) = inst.decodes.iter().find(|x| x.seq as f64 == seq).cloned() else {
                return refused("that decode is gone (WSJT-X cleared its band activity)");
            };
            // the numbers start again when the server restarts
            if let Some(m) = b.get("message").and_then(Value::as_str)
                && jsutil::trim(m) != jsutil::trim(&d.d.message)
            {
                return refused("the list has changed since: click the station again");
            }
            let dial = inst.status.as_ref().map_or(0.0, |s| s.dial_hz);
            if let Some(band) = d.band.as_deref().filter(|x| !x.is_empty())
                && dial != 0.0
                && band != band_of(dial)
            {
                return refused(format!(
                    "that was heard on {}, and the radio has moved",
                    band.to_lowercase()
                ));
            }
            if let Some(why) = i.no_tx(cx) {
                return refused(format!("transmitting is held: {why}"));
            }
            if i.presses() != seen {
                return refused(HALTED_SINCE);
            }
            if d.call.as_ref().is_none_or(String::is_empty) {
                return refused("that message names no station to answer");
            }
            linked(i)?;
            let next = i.next_slot(k, &d, cx.now);
            Ok((next, i.click(cx, k, &d, queue, done)))
        })?;
        match clicked {
            Click::Queued { with } => {
                Ok(json!({ "ok": true, "next": false, "queued": { "with": with } }))
            }
            Click::Send => {
                // answered once it has gone, or once it waits for the next slot
                if let Ok(Err(e)) = waited.recv_timeout(Duration::from_secs(10)) {
                    return failed(e);
                }
                Ok(json!({ "ok": true, "next": next }))
            }
        }
    }

    fn free_text(&self, b: &Map<String, Value>, seen: u64) -> R {
        self.refresh_env();
        let raw = string(b.get("text"));
        let send = b.get("send") == Some(&Value::Bool(true));
        let (done, waited) = mpsc::channel();
        let called = self.with(|i, cx, _fx| {
            let k = target(i, b)?;
            let text = free_text_check(&raw).map_err(No::Refused)?;
            if send && let Some(why) = i.no_tx(cx) {
                return refused(format!("transmitting is held: {why}"));
            }
            // the page's CQ waits for that message to end
            let waits = text.starts_with("CQ ") && i.helper_on(cx.now);
            if send
                && !waits
                && let Some(mid) = queue::sending_to(&i.slots[k].inst)
            {
                return refused(format!(
                    "Not sent: your message to {mid} is going out now, and this would replace it. Send it once this transmission ends."
                ));
            }
            linked(i)?;
            if send && i.presses() != seen {
                return refused(HALTED_SINCE);
            }
            if send {
                i.clicked(cx, k);
            }
            if send {
                let mut a = i.action(Some(k), cx.now, if text.starts_with("CQ ") { "cq" } else { "text" });
                a.message = text.clone();
                i.acted.push(a);
            }
            if send && text.starts_with("CQ ") {
                i.slots[k].inst.run = None;
                i.call_cq(cx, k, text, None, Some(done));
                return Ok(true);
            }
            if send {
                i.slots[k].inst.asked = Some(AskedTo {
                    cq: false,
                    call: None,
                    at: cx.now,
                });
            }
            let o = Outgoing::FreeText { text, send };
            let out = i.send(cx, k, &o);
            if send {
                i.settle_call(&out, true);
                if out.is_err() {
                    i.slots[k].inst.asked = None;
                }
            }
            out.or_else(failed)?;
            if send {
                cq::mark_site_cq(&mut i.slots[k].inst, None);
                i.slots[k].inst.run = None;
            }
            Ok(false)
        })?;
        if !called {
            return Ok(json!({ "ok": true }));
        }
        let got = waited.recv_timeout(Duration::from_secs(10));
        if let Ok(Err(e)) = got {
            return failed(e);
        }
        let Ok(Ok(Some(Value::Object(r)))) = got else {
            return refused("The CQ was not sent: something else was clicked first.");
        };
        let mut m = Map::new();
        m.insert("ok".into(), true.into());
        m.extend(r);
        Ok(Value::Object(m))
    }

    fn helper_near(i: &Inner, now: f64) -> bool {
        i.audio.at.is_some_and(|at| now - at < 40_000.0)
    }

    fn restart_rig(&self) -> R {
        self.with(|i, cx, _| {
            if !Hub::helper_near(i, cx.now) {
                return refused(
                    "the PC helper is not running, so the radio link cannot be restarted from here",
                );
            }
            // stopping rigctld under a transmission could leave the radio keyed with nothing left to unkey it
            let on = i.listed().into_iter().any(|k| {
                i.slots[k]
                    .inst
                    .status
                    .as_ref()
                    .is_some_and(|s| s.transmitting || s.tx_enabled)
            });
            if on {
                return refused(
                    "WSJT-X is transmitting or has Enable Tx on: press Halt Tx first, then restart the radio link",
                );
            }
            i.restart_rig_at = Some(cx.now);
            i.restart_rig = AskedFor {
                requested: Some(iso(cx.now)),
                taken: None,
            };
            Ok(json!({ "ok": true, "requestedAt": i.restart_rig.requested, "takenAt": null }))
        })
    }

    fn start_wsjtx(&self) -> R {
        self.with(|i, cx, _| {
            if !Hub::helper_near(i, cx.now) {
                return refused(
                    "the station app is not running, so WSJT-X cannot be started from here: start it on the computer next to the radio",
                );
            }
            if i.listed()
                .into_iter()
                .any(|k| cx.now - i.slots[k].inst.last_seen < STALE_MS)
            {
                return refused("WSJT-X is running and sending: nothing to start");
            }
            i.start_wsjtx_at = Some(cx.now);
            i.start_wsjtx = AskedFor {
                requested: Some(iso(cx.now)),
                taken: None,
            };
            Ok(json!({ "ok": true, "requestedAt": i.start_wsjtx.requested, "takenAt": null }))
        })
    }
}

/// `^[A-R]{2}\d{2}([A-X]{2})?$`, any case.
fn grid_ok(g: &str) -> bool {
    let b = g.to_ascii_uppercase().into_bytes();
    let field = |x: &u8| (b'A'..=b'R').contains(x);
    let sub = |x: &u8| (b'A'..=b'X').contains(x);
    (b.len() == 4 || b.len() == 6)
        && b[..2].iter().all(field)
        && b[2..4].iter().all(u8::is_ascii_digit)
        && b[4..].iter().all(sub)
}
