//! The routes this server answers when it runs the radios (the unit `radio`). Each is carried out on a thread of its
//! own: a radio that does not answer holds nothing else up, and Halt, Stop and unkeying always find a thread.

use super::{
    Fail, R, bad, db, real_ms, rig_doppler, rig_memjob, rig_noise, rig_noise_read, rig_scanner,
    rig_set, rig_tune_jobs, rig_vna_jobs, rig_watch,
};
use crate::respond::{Asked, Reply, SECURITY_HEADERS, finish};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{Method, Request};
use axum::response::Response;
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};
use w1giv_core::log::iso_from_ms;
use w1giv_core::radio::noise::scan_plan;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Route {
    StreamAll,
    State(Who),
    Stream(Who),
    Morse(Who),
    Set(Who),
    Memory(Who),
    RigWrite,
    TuneAutoGet,
    TuneAutoSet,
    Tuner,
    Tune,
    Scanner,
    Available,
    ScanStart,
    ScanAct(&'static str),
    Hits,
    Track,
    Arm,
    Offset,
    TrackStop,
    Noise,
    NoiseDetail(i64),
    NoiseDelete(i64),
    NoiseScan,
    NoiseStop,
    Import,
    Quick,
    Audio,
    AudioLive,
    MemJob(i64),
    MemWrite(i64),
    MemRead(i64),
    MemImport(i64),
    VnaStatus,
    VnaAgent,
    VnaResult,
    Calibrate,
    CancelCal,
    Measure,
    VnaJob,
    Live,
}

/// A rig as a path names it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Who {
    Active,
    Id(i64),
}

fn digits(s: &str) -> Option<i64> {
    (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse().unwrap_or(-1))
}

pub fn route(method: &Method, path: &str) -> Option<Route> {
    let get = *method == Method::GET || *method == Method::HEAD;
    let post = *method == Method::POST;
    let put = *method == Method::PUT;
    let del = *method == Method::DELETE;
    if crate::routes::rigs::radio_route(method, path) {
        return Some(Route::RigWrite);
    }
    let rest = path.strip_prefix("/api/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    let who = |s: &str| {
        if s == "active" {
            Some(Who::Active)
        } else {
            digits(s).map(Who::Id)
        }
    };
    Some(match parts.as_slice() {
        ["rigs", "stream"] if get => Route::StreamAll,
        ["rigs", r, "state"] if get => Route::State(who(r)?),
        ["rigs", r, "stream"] if get => Route::Stream(who(r)?),
        ["rigs", r, "morse"] if post => Route::Morse(who(r)?),
        ["rigs", r, "set"] if post => Route::Set(who(r)?),
        ["rigs", r, "memory"] if post => Route::Memory(who(r)?),
        ["rigs", r, "radio"] if get => Route::MemJob(digits(r)?),
        ["rigs", r, "radio", "write"] if post => Route::MemWrite(digits(r)?),
        ["rigs", r, "radio", "read"] if post => Route::MemRead(digits(r)?),
        ["rigs", r, "radio", "import"] if post => Route::MemImport(digits(r)?),
        ["tune"] if post => Route::Tune,
        ["tune", "tuner"] if post => Route::Tuner,
        ["tune", "auto"] if get => Route::TuneAutoGet,
        ["tune", "auto"] if post => Route::TuneAutoSet,
        ["scanner"] if get => Route::Scanner,
        ["scanner", "available"] if get => Route::Available,
        ["scanner", "start"] if post => Route::ScanStart,
        ["scanner", w] if post => Route::ScanAct(
            ["stop", "pause", "resume", "skip", "lockout"]
                .into_iter()
                .find(|x| x == w)?,
        ),
        ["scanner", "hits"] if del => Route::Hits,
        ["sats", "track"] if get => Route::Track,
        ["sats", "track"] if post => Route::Arm,
        ["sats", "track"] if put => Route::Offset,
        ["sats", "track", "stop"] if post => Route::TrackStop,
        ["noise"] if get => Route::Noise,
        ["noise", "scans", i] if get => Route::NoiseDetail(digits(i)?),
        ["noise", "scans", i] if del => Route::NoiseDelete(digits(i)?),
        ["noise", "scan"] if post => Route::NoiseScan,
        ["noise", "scan", "stop"] if post => Route::NoiseStop,
        ["noise", "import"] if post => Route::Import,
        ["noise", "quick"] if post => Route::Quick,
        ["noise", "audio"] if post => Route::Audio,
        ["noise", "audio"] if get => Route::AudioLive,
        ["vna", "status"] if get => Route::VnaStatus,
        ["vna", "agent"] if post => Route::VnaAgent,
        ["vna", "agent", "result"] if post => Route::VnaResult,
        ["vna", "calibrate"] if post => Route::Calibrate,
        ["vna", "calibrate", "cancel"] if post => Route::CancelCal,
        ["vna", "measure"] if post => Route::Measure,
        ["vna", "job"] if get => Route::VnaJob,
        ["vna", "live"] if post => Route::Live,
        _ => return None,
    })
}

fn is_json(ct: Option<&str>) -> bool {
    ct.unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
}

/// `ctx.body()`: a JSON body parsed, anything else as its text. Err is the 400 the server answers.
fn body_value(ct: Option<&str>, bytes: &[u8]) -> Result<Value, Reply> {
    let t = String::from_utf8_lossy(bytes);
    if !is_json(ct) {
        return Ok(Value::String(t.into_owned()));
    }
    serde_json::from_str(if t.is_empty() { "null" } else { &t })
        .map_err(|_| error(400, "send JSON"))
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn ok(v: Value) -> Reply {
    Reply {
        status: 200,
        headers: vec![],
        content_type: "application/json; charset=utf-8".into(),
        body: w1giv_core::rigs::stringify(&v).into_bytes(),
    }
}

fn say(status: u16, v: Value) -> Reply {
    Reply { status, ..ok(v) }
}

fn error(status: u16, m: &str) -> Reply {
    say(status, json!({ "error": m }))
}

/// What a route answers when it is not carried out: each part of the TypeScript has its own numbers.
fn failed(route: Route, f: Fail) -> Reply {
    use Route as T;
    let m = f.message();
    if matches!(f, Fail::Missing) {
        return error(404, "not found");
    }
    let status = match route {
        T::State(_)
        | T::Stream(_)
        | T::Morse(_)
        | T::Set(_)
        | T::Memory(_)
        | T::RigWrite
        | T::StreamAll => match &f {
            Fail::OnAir(_) => 409,
            Fail::Bad(_) | Fail::Refused(_) => 400,
            Fail::Busy(owner) => return say(422, json!({ "error": m, "busy": owner })),
            Fail::Rig(e) => return say(503, json!({ "error": m, "offline": e.code.is_none() })),
            _ => 500,
        },
        T::Tune | T::Tuner | T::TuneAutoGet | T::TuneAutoSet => match &f {
            Fail::Bad(_) | Fail::Refused(_) | Fail::OnAir(_) | Fail::Busy(_) => 400,
            _ => 502,
        },
        _ => match &f {
            Fail::Bad(_) | Fail::Refused(_) | Fail::OnAir(_) | Fail::Busy(_) => 422,
            _ => 500,
        },
    };
    error(status, &m)
}

/// The rig meant, when where to reach it is already known without the log.
fn known_rig(app: &AppState, who: Who) -> Option<i64> {
    let id = match who {
        Who::Active => app.radio.cached_active()?,
        Who::Id(id) => id,
    };
    let reachable = app.radio.cached(id).and_then(|t| t.rigctld()).is_some();
    (reachable || rig_set::unstopped(app).contains(&id)).then_some(id)
}

/// `resolveId`.
fn resolve(app: &AppState, who: Who) -> R<i64> {
    match who {
        Who::Active => super::active_rig(app)?.ok_or(Fail::Missing),
        Who::Id(id) => {
            let found = db(app)?
                .query_row("SELECT 1 FROM rigs_rigs WHERE id = ?", [id], |_| Ok(()))
                .optional()?;
            found.map(|_| id).ok_or(Fail::Missing)
        }
    }
}

fn now() -> String {
    iso_from_ms(real_ms())
}

/// `staticState`: what is known of a rig that no watcher connects to.
fn static_state(app: &AppState, id: i64) -> R<Option<Value>> {
    let Some(t) = super::target(app, id)? else {
        return Ok(None);
    };
    let status = match t.control.as_str() {
        "manual" => "manual",
        "none" => "none",
        _ if w1giv_core::radio::parse_address(&t.address).is_none() => "unconfigured",
        _ => return Ok(None),
    };
    Ok(Some(json!({ "id": id, "status": status, "at": now() })))
}

fn state(app: &Arc<AppState>, id: i64) -> R<Value> {
    match static_state(app, id)? {
        Some(s) => Ok(s),
        None => Ok(rig_watch::watcher(app, id).touch(app)),
    }
}

/// The answer to a route that is not a stream. `seen`: the halt count when the request arrived.
fn answer(
    app: &Arc<AppState>,
    route: Route,
    query: &HashMap<String, String>,
    b: Value,
    seen: u64,
) -> R<Value> {
    use Route as T;
    let text = matches!(b, Value::String(_));
    // `parseJsonBody` of the rigs routes: a body of another type is still read as JSON
    let parsed = |b: Value| -> R<Value> {
        match b {
            Value::String(s) => serde_json::from_str(if s.is_empty() { "null" } else { &s })
                .or_else(|_| bad("expected a JSON body")),
            v => Ok(v),
        }
    };
    let q = |k: &str| query.get(k).map(String::as_str);
    let waited = |b: Value| {
        if matches!(b, Value::String(_)) {
            Map::new()
        } else {
            object(b)
        }
    };
    Ok(match route {
        T::State(w) => state(app, resolve(app, w)?)?,
        T::Morse(w) => {
            // read before anything else: stopping CW must not need the log
            let b = object(parsed(b)?);
            let known = (b.get("stop") == Some(&Value::Bool(true)))
                .then(|| known_rig(app, w))
                .flatten();
            let id = match known {
                Some(id) => id,
                None => resolve(app, w)?,
            };
            rig_set::send_morse(app, id, &b, seen)?
        }
        T::Set(w) => {
            let id = resolve(app, w)?;
            rig_set::set_rig_when_clear(
                app,
                id,
                &object(parsed(b)?),
                Duration::from_secs(45),
                Duration::from_millis(400),
            )?
        }
        T::Memory(w) => rig_set::tune_memory(app, resolve(app, w)?, &object(parsed(b)?))?,
        T::TuneAutoGet => rig_tune_jobs::get_auto(app)?,
        T::TuneAutoSet => rig_tune_jobs::set_auto(app, &b)?,
        T::Tuner => rig_tune_jobs::tuner(app, seen, None)?,
        T::Tune => rig_tune_jobs::tune(app, &waited(b), seen)?,
        T::Scanner => rig_scanner::overview(app)?,
        T::Available => rig_scanner::availability(app)?,
        T::ScanStart => rig_scanner::start(app, &waited(b))?,
        T::ScanAct(what) => rig_scanner::act(app, what, &waited(b))?,
        T::Hits => rig_scanner::clear_hits(app)?,
        T::Track => json!({ "track": rig_doppler::current(app).map(|t| t.json()) }),
        T::Arm => rig_doppler::arm(app, &waited(b))?,
        T::Offset => {
            let Some(t) = rig_doppler::current(app) else {
                return bad("nothing is armed");
            };
            if let Some(hz) = waited(b).get("offsetHz") {
                t.set_offset(app, hz)?;
            }
            t.json()
        }
        T::TrackStop => {
            let Some(t) = rig_doppler::current(app) else {
                return bad("nothing is armed");
            };
            t.ask_stop();
            t.wait(Duration::from_secs(120));
            t.json()
        }
        T::Noise => rig_noise_read::page(app, q("days"), q("band"))?,
        T::NoiseDetail(id) => {
            rig_noise_read::detail(app, id)?.ok_or_else(|| Fail::Bad("no such scan".into()))?
        }
        T::NoiseDelete(id) => rig_noise_read::delete(app, id)?,
        T::NoiseScan => rig_noise::start_scan(app, scan_plan(), "full", None)?,
        T::NoiseStop => rig_noise::stop_scan(app)?,
        T::Import => rig_noise_read::import(app, &b)?,
        T::Quick => rig_noise_read::quick(app, &if b.is_null() { json!({}) } else { b })?,
        T::Audio => {
            if text {
                return bad("a JSON body");
            }
            let tx = app.radio.hub().is_some_and(|h| h.transmitting());
            let took = app.radio.audio.ingest(&object(b), tx, real_ms());
            if let Some(s) = rig_noise::current(app).filter(|s| s.running()) {
                s.settle(app);
            }
            json!({ "took": took, "pollMs": 1000 })
        }
        T::AudioLive => {
            let minutes = q("minutes").map_or(f64::NAN, w1giv_core::jsutil::number);
            let minutes = if minutes == 0.0 || minutes.is_nan() {
                10.0
            } else {
                minutes
            };
            app.radio.audio.live(minutes.clamp(1.0, 30.0), real_ms())
        }
        T::MemJob(id) => rig_memjob::get(app, id)?,
        T::MemWrite(id) => rig_memjob::start_write(app, id, &waited(b))?,
        T::MemRead(id) => rig_memjob::start_read(app, id, &waited(b))?,
        T::MemImport(id) => rig_memjob::import_read(app, id, &waited(b))?,
        T::VnaStatus => rig_vna_jobs::status(app)?,
        T::VnaAgent => rig_vna_jobs::agent(app, &waited(b)),
        T::VnaResult => rig_vna_jobs::agent_result(app, &waited(b)),
        T::Calibrate => rig_vna_jobs::calibrate(app, &waited(b))?,
        T::CancelCal => rig_vna_jobs::cancel_cal(app)?,
        T::Measure => rig_vna_jobs::measure(app, &waited(b))?,
        T::VnaJob => rig_vna_jobs::job(app),
        T::Live => rig_vna_jobs::live(app, &waited(b))?,
        T::RigWrite | T::Stream(_) | T::StreamAll => {
            return Err(Fail::Other("not a plain route".into()));
        }
    })
}

/// Run `f` on a thread of its own.
async fn on_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("radio".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

pub async fn serve(app: Arc<AppState>, req: Request<Body>, route: Route) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    if route == Route::RigWrite {
        return rig_write(app, req).await;
    }
    // a halt from here on stops what this request would key
    let seen = app.radio.gate.seen();
    let query: HashMap<String, String> = req
        .uri()
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let head = *req.method() == Method::HEAD;
    if let Route::Stream(_) | Route::StreamAll = route {
        return stream(app, asked, route, head).await;
    }
    let reads = matches!(*req.method(), Method::GET | Method::HEAD | Method::DELETE);
    let ct = req
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let (parts, body) = req.into_parts();
    let (bytes, held) = if reads {
        (vec![], None)
    } else {
        match crate::serving::read_write_body(&app, &parts.headers, body).await {
            Ok((b, h)) => (b, Some(h)),
            Err(refused) => return *refused,
        }
    };
    let lenient = matches!(route, Route::Tune | Route::Tuner | Route::TuneAutoSet);
    let b = if reads || route == Route::Tuner {
        Value::Null
    } else {
        match body_value(ct.as_deref(), &bytes) {
            Ok(v) => v,
            Err(_) if lenient => Value::Null,
            Err(r) => return finish(&asked, r),
        }
    };
    let done = on_thread(move || {
        let _held = held;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            answer(&app, route, &query, b, seen)
        }))
    })
    .await;
    let reply = match done {
        Some(Ok(Ok(v))) => ok(v),
        Some(Ok(Err(Fail::Bad(m)))) if matches!(route, Route::NoiseDetail(_)) => error(404, &m),
        Some(Ok(Err(Fail::Bad(m)))) if route == Route::Audio => error(400, &m),
        Some(Ok(Err(f))) => failed(route, f),
        _ => error(500, "the request could not be carried out"),
    };
    finish(&asked, reply)
}

/// Save, delete or activate a radio (the database half), then stop the watcher of a deleted one.
async fn rig_write(app: Arc<AppState>, req: Request<Body>) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    let gone = (method == Method::DELETE)
        .then(|| path.rsplit('/').next().and_then(digits))
        .flatten();
    let query = req
        .uri()
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let r = crate::routes::Req {
        method,
        path,
        query,
    };
    let res = crate::routes::rigs::serve_write(&app, req, r).await;
    if let Some(id) = gone
        && res.status().is_success()
    {
        app.radio.forget(id);
        on_thread(move || {
            let w = super::rig_lease::lk(&app.radio.watchers).get(&id).cloned();
            if let Some(w) = w {
                w.stop();
            }
        })
        .await;
    }
    res
}

// ── streams ─────────────────────────────────────────────────────────────────────────────────────────────────────

type Sender = tokio::sync::mpsc::Sender<String>;

/// What a client may be behind by before it is dropped.
const QUEUE: usize = 32;

/// One of the streams being served (each has a thread): there are only so many.
struct Open(Arc<AppState>);

impl Open {
    fn take(app: &Arc<AppState>) -> Option<Self> {
        let most = super::env_ms(app, "W1GIV_RADIO_STREAMS", 32.0, 1.0).as_millis() as usize;
        let open = Self(app.clone());
        // (dropped, and so counted down again, when it is one too many)
        (app.radio.streams.fetch_add(1, Ordering::SeqCst) < most).then_some(open)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.radio.streams.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Server-sent events: the same state twice in a row is sent once.
struct Events {
    out: Sender,
    last: String,
    pinged: Instant,
}

impl Events {
    /// False once the client is gone.
    fn send(&mut self, v: &Value) -> bool {
        let s = w1giv_core::rigs::stringify(v);
        if s == self.last {
            return !self.out.is_closed();
        }
        // a client that does not read is dropped: nothing waits for it
        let ok = self.out.try_send(format!("data: {s}\n\n")).is_ok();
        self.last = s;
        ok
    }

    fn alive(&mut self) -> bool {
        if self.pinged.elapsed() >= Duration::from_secs(15) {
            self.pinged = Instant::now();
            return self.out.try_send(": keepalive\n\n".into()).is_ok();
        }
        !self.out.is_closed()
    }
}

/// One rig's state; "active" follows the active rig when it changes.
fn stream_one(app: &Arc<AppState>, who: Who, events: &mut Events) {
    let (tx, rx) = std_mpsc::sync_channel::<Value>(QUEUE);
    let behind = Arc::new(AtomicBool::new(false));
    let mut cur: Option<Option<i64>> = None;
    let mut sub: Option<(Arc<rig_watch::Watcher>, u64)> = None;
    let mut checked = Instant::now();
    loop {
        if cur.is_none() || checked.elapsed() >= Duration::from_secs(2) {
            checked = Instant::now();
            let id = match who {
                Who::Active => super::active_rig(app).ok().flatten(),
                Who::Id(i) => Some(i),
            };
            if cur != Some(id) || id.is_none() {
                if let Some((w, s)) = sub.take() {
                    w.unsubscribe(s);
                }
                while rx.try_recv().is_ok() {}
                cur = Some(id);
                match id.filter(|i| matches!(super::target(app, *i), Ok(Some(_)))) {
                    Some(id) => {
                        let w = rig_watch::watcher(app, id);
                        let (tx, behind) = (tx.clone(), behind.clone());
                        let s = w.subscribe(
                            app,
                            Arc::new(move |v: &Value| {
                                if tx.try_send(v.clone()).is_err() {
                                    behind.store(true, Ordering::SeqCst);
                                }
                            }),
                        );
                        sub = Some((w, s));
                    }
                    None => {
                        let why = if who == Who::Active {
                            "no active rig"
                        } else {
                            "rig not found"
                        };
                        if !events
                            .send(&json!({ "id": 0, "status": "none", "error": why, "at": now() }))
                        {
                            break;
                        }
                        // asked again in 2 s
                        cur = Some(None);
                    }
                }
            }
        }
        if let Ok(v) = rx.recv_timeout(Duration::from_millis(100))
            && !events.send(&v)
        {
            break;
        }
        if app.radio.stopping() || !events.alive() || behind.load(Ordering::SeqCst) {
            break;
        }
    }
    if let Some((w, s)) = sub {
        w.unsubscribe(s);
    }
}

/// Every rig's state as one object keyed by id.
fn stream_all(app: &Arc<AppState>, events: &mut Events) {
    let mut subs: HashMap<i64, (Arc<rig_watch::Watcher>, u64)> = HashMap::new();
    let every = rig_watch::poll_ms(app) / 2;
    loop {
        let ids: Vec<i64> = db(app)
            .and_then(|c| {
                let mut q = c.prepare("SELECT id FROM rigs_rigs")?;
                Ok(q.query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap_or_else(|_| subs.keys().copied().collect());
        let mut out = std::collections::BTreeMap::new();
        for id in &ids {
            match static_state(app, *id) {
                Ok(Some(mut st)) => {
                    if let Some((w, s)) = subs.remove(id) {
                        w.unsubscribe(s);
                    }
                    st["at"] = json!("");
                    out.insert(*id, st);
                }
                _ => {
                    let (w, _) = subs.entry(*id).or_insert_with(|| {
                        let w = rig_watch::watcher(app, *id);
                        let s = w.subscribe(app, Arc::new(|_: &Value| ()));
                        (w, s)
                    });
                    out.insert(*id, w.state());
                }
            }
        }
        subs.retain(|id, (w, s)| {
            let kept = ids.contains(id);
            if !kept {
                w.unsubscribe(*s);
            }
            kept
        });
        // the keys in number order, as JavaScript keeps them
        let all: Map<String, Value> = out.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        if !events.send(&Value::Object(all)) {
            break;
        }
        let next = Instant::now() + every;
        while Instant::now() < next && !app.radio.stopping() && !events.out.is_closed() {
            std::thread::sleep(Duration::from_millis(20));
        }
        if app.radio.stopping() || !events.alive() {
            break;
        }
    }
    for (w, s) in subs.into_values() {
        w.unsubscribe(s);
    }
}

async fn stream(app: Arc<AppState>, asked: Asked, route: Route, head: bool) -> Response {
    if let Route::Stream(Who::Id(id)) = route {
        let a = app.clone();
        if let Some(Err(f)) = on_thread(move || resolve(&a, Who::Id(id))).await {
            return finish(&asked, failed(route, f));
        }
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(QUEUE);
    if !head {
        let Some(open) = Open::take(&app) else {
            return finish(&asked, error(503, "too many open radio streams"));
        };
        let _ = tx.try_send("retry: 3000\n\n".into());
        std::thread::spawn(move || {
            let _open = open;
            let mut events = Events {
                out: tx,
                last: String::new(),
                pinged: Instant::now(),
            };
            match route {
                Route::Stream(who) => stream_one(&app, who, &mut events),
                _ => stream_all(&app, &mut events),
            }
        });
    }
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|s| (Ok::<_, std::convert::Infallible>(bytes::Bytes::from(s)), rx))
    });
    let mut res = Response::builder()
        .status(200)
        .header("content-type", "text/event-stream; charset=utf-8")
        .header("cache-control", "no-cache, no-transform")
        .header("x-accel-buffering", "no");
    for (k, v) in SECURITY_HEADERS {
        res = res.header(k, v);
    }
    res.body(Body::from_stream(body)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_does_not_read_is_dropped() {
        let (out, _unread) = tokio::sync::mpsc::channel::<String>(2);
        // a thread of its own, so a send that waited would show as a failure here and not as a hang
        let (done, sent) = std_mpsc::channel();
        std::thread::spawn(move || {
            let mut events = Events {
                out,
                last: String::new(),
                pinged: Instant::now(),
            };
            let all: Vec<bool> = (0..3).map(|n| events.send(&json!(n))).collect();
            let _ = done.send(all);
        });
        let all = sent
            .recv_timeout(Duration::from_secs(20))
            .expect("waited for a client that does not read");
        assert_eq!(all, [true, true, false]);
    }
}
