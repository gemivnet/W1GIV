//! SSTV on the Digital page (`src/features/sstv/index.ts`): switching over and back, the picture coming in, the station
//! app's polls and audio, where things stand. Sending, stopping and unkeying are [`super::sstv_send`]; the routes
//! [`super::sstv_routes`].
//!
//! Safety: a picture goes out only from Send, only while SSTV is on, only where the license class may send image
//! (47 CFR 97.305(c)), and only when the radio says it is receiving. Sending holds the rig ("the SSTV sender"). The
//! station app keys the radio and plays the picture; the server unkeys over its own link on Stop, Halt, an app gone
//! quiet or a picture past its length, and keeps the rig until the radio confirms it receives.
//!
//! Locks: [`Sstv::st`] is held only for sums, so Halt and Stop never wait; [`Sstv::rx`] is the decoder's, and only the
//! audio, the page and a finished picture take it.

use super::rig_doppler;
use super::rig_lease::{Lease, lk};
use super::rig_set::set_rig;
use super::rig_watch::watcher;
use super::sstv_send;
use super::{Done, Fail, R, active_rig, bad, clock_ms, db, state_get, state_set, target};
use crate::sats::{all_passes, observer};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, Num};
use w1giv_core::log::iso_from_ms;
use w1giv_core::privileges::{ClassSetting, class_setting, sstv_send_refusal};
use w1giv_core::qso::band_from_freq;
use w1giv_core::sstv::decode::{Decoder, Event, Picture};
use w1giv_core::sstv::modes::{Mode, image_seconds, modes};
use w1giv_core::sstv::{RATE, base64_node, png::png};

/// SSTV calling frequencies of the ARRL band plan, kHz, USB.
pub const SSTV_KHZ: [(&str, u32); 5] = [
    ("80M", 3845),
    ("40M", 7171),
    ("20M", 14230),
    ("15M", 21340),
    ("10M", 28680),
];
/// The ISS, and its SSTV downlinks.
pub const ISS_NORAD: i64 = 25544;
pub const ISS_HZ: [u32; 2] = [437_550_000, 145_800_000];
/// Audio or a poll from the station app counts as live this long; an app quiet this long ends its picture.
pub const LIVE_MS: f64 = 10_000.0;
/// A queued picture the station app has not taken by then is dropped.
pub const PICKUP_MS: f64 = 15_000.0;
const HOLD_TEXT: &str = "SSTV is on: WSJT-X will not transmit until Back to FT8";
pub const FEATURE: &str = "sstv";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SendState {
    Queued,
    Playing,
    Done,
    Stopped,
    Error,
}

impl SendState {
    pub fn word(self) -> &'static str {
        match self {
            SendState::Queued => "queued",
            SendState::Playing => "playing",
            SendState::Done => "done",
            SendState::Stopped => "stopped",
            SendState::Error => "error",
        }
    }
}

/// One picture going out.
pub struct Send {
    pub id: i64,
    pub mode: &'static Mode,
    pub seconds: f64,
    pub wav: Arc<Vec<u8>>,
    pub to: Option<String>,
    pub kind: String,
    pub freq: f64,
    pub radio_mode: String,
    pub rig: i64,
    pub state: SendState,
    pub error: Option<String>,
    pub queued_at: f64,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub last_poll: f64,
    /// The job has been handed to the station app: it is never handed out again.
    pub offered: bool,
    pub image_id: i64,
    /// The rig, until the picture is over and the radio confirms it receives.
    pub lease: Option<Lease>,
    /// Set once the radio is back on receive, or is being unkeyed until it is.
    pub ended: Arc<Done>,
}

impl Send {
    pub fn active(&self) -> bool {
        matches!(self.state, SendState::Queued | SendState::Playing)
    }
}

#[derive(Default)]
pub struct Agent {
    pub at: Option<f64>,
    pub listening: bool,
    pub can_play: bool,
    pub device: String,
    pub error: String,
    pub audio_at: Option<f64>,
    /// The picture it says it is playing.
    pub playing: Option<f64>,
}

/// A picture ended here that the station app may still play.
#[derive(Debug, Clone, Copy)]
pub struct Cancelled {
    pub rig: i64,
    /// It ended before the app said it was playing: the app may key after our unkey.
    pub late: bool,
}

/// A picture ended by the server that the station app was handed and has not said is over.
#[derive(Debug, Clone, Copy)]
pub struct Pending {
    pub id: i64,
    pub rig: i64,
    pub answered: bool,
    /// The radio has said it receives: only the app's answer is waited for.
    pub off: bool,
    /// It has since said its key command got no answer: the radio may yet key, so the rescue gets it.
    pub lost: bool,
}

#[derive(Default)]
pub struct State {
    pub pending: Option<Pending>,
    pub agent: Agent,
    pub send: Option<Send>,
    pub cancelled: HashMap<i64, Cancelled>,
    pub last_id: i64,
    /// The receive audio taken in the last minute: when, and how many samples.
    taken: VecDeque<(Instant, usize)>,
    /// The picture whose lost key command was last dealt with: the app repeats its report with every poll.
    pub lost_seen: Option<i64>,
}

/// What the decoder said during one push.
enum Heard {
    Start,
    Done(Box<Picture>),
    Call(String),
}

pub struct Rx {
    dec: Decoder,
    heard: Arc<Mutex<Vec<Heard>>>,
    live_at: Option<String>,
    live_freq: Option<f64>,
    live_id: Option<i64>,
}

fn decoder() -> (Decoder, Arc<Mutex<Vec<Heard>>>) {
    let heard: Arc<Mutex<Vec<Heard>>> = Arc::default();
    let h = heard.clone();
    let dec = Decoder::with_events(move |e| {
        let e = match e {
            Event::Start(_) => Heard::Start,
            Event::Done(p) => Heard::Done(Box::new(p.clone())),
            Event::Id(_, call) => Heard::Call(call.to_string()),
            Event::Progress(_) => return,
        };
        lk(&h).push(e);
    });
    (dec, heard)
}

impl Default for Rx {
    fn default() -> Rx {
        let (dec, heard) = decoder();
        Rx {
            dec,
            heard,
            live_at: None,
            live_freq: None,
            live_id: None,
        }
    }
}

#[derive(Default)]
pub struct Sstv {
    pub st: Mutex<State>,
    rx: Mutex<Rx>,
    /// Switching over, back and preparing a picture take turns. Never taken by Halt or Stop.
    pub switching: Mutex<()>,
    /// Halts and Stops pressed: a picture being prepared when one is pressed is not sent.
    pub stops: AtomicU64,
    /// The watchdog runs.
    pub started: AtomicBool,
}

pub fn now(app: &AppState) -> f64 {
    clock_ms(app) as f64
}

pub fn license(app: &AppState) -> ClassSetting {
    match app.settings.checked_now("W1GIV_LICENSE_CLASS") {
        Ok(v) => class_setting(v.as_deref()),
        Err(_) => class_setting(Some("cannot be read")),
    }
}

/// `sendRefusal`.
pub fn refusal(app: &AppState, freq: f64, mode: &str) -> Option<String> {
    sstv_send_refusal(license(app), freq, mode)
}

/// What is stored of SSTV being on. None: off (what does not parse counts as off, as the TypeScript reads it).
pub fn on_state(app: &AppState) -> R<Option<Value>> {
    let text = state_get(app, "sstv.on")?.filter(|t| !t.is_empty());
    Ok(text
        .and_then(|t| jsutil::js_value(&t))
        .filter(|v| v.is_object()))
}

/// The tracker listening for SSTV, as the page shows it.
fn iss_track(app: &AppState) -> Option<Value> {
    rig_doppler::current(app)
        .map(|t| t.json())
        .filter(|t| t["listen"]["by"] == FEATURE)
}

fn tracking(track: &Value) -> bool {
    matches!(track["status"].as_str(), Some("waiting" | "tracking"))
}

/// Decoding runs while SSTV is on or the ISS is listened to, and never during our own picture.
pub fn listening(app: &AppState) -> bool {
    if lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .is_some_and(Send::active)
    {
        return false;
    }
    on_state(app).ok().flatten().is_some() || iss_track(app).is_some_and(|t| tracking(&t))
}

fn rig_freq(app: &AppState) -> Option<f64> {
    let id = active_rig(app).ok().flatten()?;
    watcher(app, id).state()["freq"].as_f64()
}

/// Pictures are kept for ever and arrive on their own, so they stop while there is still room for the log.
const MIN_FREE: u64 = 1 << 30;

fn low_disk(app: &AppState) -> bool {
    let min = app
        .settings
        .var("W1GIV_SSTV_MIN_FREE_BYTES")
        .and_then(|v| v.parse().ok())
        .unwrap_or(MIN_FREE);
    crate::routes::basic::free_bytes(crate::db::dir_of(&app.db.path)).is_some_and(|free| free < min)
}

/// One post holds what the app's 10 s tap held; over a minute, no more than 1.5 times real time (a backlog after a
/// stall fits).
const MAX_POST: usize = 15 * RATE;
const WINDOW: Duration = Duration::from_secs(60);
const MAX_WINDOW: usize = 90 * RATE;

fn too_much(taken: &mut VecDeque<(Instant, usize)>, samples: usize) -> bool {
    if samples > MAX_POST {
        return true;
    }
    let now = Instant::now();
    while taken
        .front()
        .is_some_and(|x| now.duration_since(x.0) >= WINDOW)
    {
        taken.pop_front();
    }
    if taken.iter().map(|x| x.1).sum::<usize>() + samples > MAX_WINDOW {
        return true;
    }
    taken.push_back((now, samples));
    false
}

/// Act on what the decoder said, in order. `rx` stays locked, so that two pictures are written in turn.
fn heard(app: &AppState, rx: &mut Rx) {
    let said: Vec<Heard> = lk(&rx.heard).drain(..).collect();
    for e in said {
        match e {
            Heard::Start => {
                rx.live_at = Some(iso_from_ms(clock_ms(app)));
                rx.live_freq = rig_freq(app);
                rx.live_id = None;
            }
            Heard::Done(p) => rx.live_id = save_received(app, rx, &p),
            Heard::Call(call) => {
                if let Some(id) = rx.live_id {
                    sstv_send::note_write(app, move |c| {
                        c.execute(
                            "UPDATE sstv_images SET call = ? WHERE id = ?",
                            rusqlite::params![call, id],
                        )
                    });
                }
            }
        }
    }
}

/// A received picture into the gallery. Pictures are kept for ever, so a busy log is waited for.
fn save_received(app: &AppState, rx: &Rx, p: &Picture) -> Option<i64> {
    if low_disk(app) {
        return None;
    }
    let m = p.mode;
    let at = rx
        .live_at
        .clone()
        .unwrap_or_else(|| iso_from_ms(clock_ms(app)));
    let picture = png(m.width, m.height, &p.rgb, Some(p.lines));
    let shift = jsutil::round(p.shift * 10.0) / 10.0;
    let until = Instant::now() + Duration::from_secs(30);
    let done = crate::digital::write_until(app, until, |c| {
        c.execute(
            "INSERT INTO sstv_images (at, dir, mode, freq, call, width, height, lines, partial, shift, png) VALUES (?, 'rx', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![at, m.id, rx.live_freq, p.call, m.width as i64, m.height as i64, p.lines as i64, i64::from(p.partial), shift, picture],
        )?;
        Ok(c.last_insert_rowid())
    });
    match done {
        Ok(Some(id)) => Some(id),
        e => {
            tracing::error!("sstv: a received picture could not be written: {e:?}");
            None
        }
    }
}

/// The decoder, taken; one that panicked is made anew (its audio is lost, nothing else).
fn with_decoder(app: &AppState, f: impl FnOnce(&mut Decoder)) {
    let mut rx: MutexGuard<'_, Rx> = lk(&app.radio.sstv.rx);
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut rx.dec))).is_err() {
        tracing::error!("sstv: the decoder failed and was started again");
        let (dec, h) = decoder();
        rx.dec = dec;
        rx.heard = h;
    }
    heard(app, &mut rx);
}

/// Forget the audio heard (our own transmission, another frequency); a picture coming in is kept as far as it came.
pub fn reset_decoder(app: &AppState) {
    with_decoder(app, Decoder::reset);
}

// ── switching ────────────────────────────────────────────────────────────────────────────────────────────────────

fn band_of(hz: f64) -> Option<String> {
    band_from_freq(Some(&jsutil::number_to_string(hz / 1e6))).map(|b| b.to_string())
}

/// `rigOrBad`.
pub fn rig_or_bad(app: &AppState) -> R<i64> {
    let Some(id) = active_rig(app)? else {
        return bad("no active radio: pick one on the Rigs page");
    };
    if target(app, id)?.is_none_or(|t| t.control != "rigctld") {
        return bad("the active radio is not computer controlled");
    }
    Ok(id)
}

pub fn switch_on(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    if app.radio.stopping() {
        return Err(Fail::Refused("the server is stopping".into()));
    }
    let _turn = lk(&app.radio.sstv.switching);
    let id = rig_or_bad(app)?;
    let state = watcher(app, id).touch(app);
    let cur = state["freq"].as_f64().filter(|f| *f != 0.0);
    let prev = on_state(app)?;
    let asked = b
        .get("band")
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty());
    let band = match asked {
        Some(x) => x.to_uppercase(),
        None => cur
            .map(|f| band_of(f).unwrap_or_default())
            .unwrap_or_default(),
    };
    let Some(&(_, khz)) = SSTV_KHZ.iter().find(|x| x.0 == band) else {
        let what = if band.is_empty() {
            "The radio is not on an amateur band".to_string()
        } else {
            format!("No SSTV frequency on {}", band.to_lowercase())
        };
        let list: Vec<String> = SSTV_KHZ.iter().map(|x| x.0.to_lowercase()).collect();
        return bad(format!("{what}: pick {}.", list.join(", ")));
    };
    if prev.is_none() && (cur.is_none() || state["status"] != "online") {
        return bad("the radio does not answer, so nothing was changed");
    }
    if lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .is_some_and(Send::active)
    {
        return bad("a picture is going out: stop it first");
    }
    let Some(hub) = app.radio.wsjtx() else {
        return bad("the WSJT-X link is not running");
    };
    hub.with(|i, cx, _| i.job_took_radio(cx));
    hub.hold_feature(FEATURE, HOLD_TEXT);
    let freq = u64::from(khz) * 1000;
    let since = prev
        .as_ref()
        .and_then(|p| p.get("since"))
        .filter(|s| !s.is_null())
        .cloned()
        .unwrap_or_else(|| json!(iso_from_ms(clock_ms(app))));
    let back = prev
        .as_ref()
        .and_then(|p| p.get("back"))
        .filter(|s| !s.is_null())
        .cloned()
        .unwrap_or_else(
            || json!({ "freq": cur.map(Num), "mode": state["mode"].as_str().unwrap_or("PKTUSB") }),
        );
    let on = json!({ "since": since, "band": band, "freq": freq, "back": back });
    let set: Map<String, Value> = [("freq", json!(freq)), ("mode", json!("PKTUSB"))]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let done = set_rig(app, id, &set, None)
        .and_then(|_| state_set(app, "sstv.on", &w1giv_core::rigs::stringify(&on)));
    if let Err(e) = done {
        if prev.is_none() {
            hub.release_feature(FEATURE);
        }
        return bad(format!(
            "the radio could not be set to {} MHz: {}",
            jsutil::number_to_string(f64::from(khz) / 1000.0),
            e.message()
        ));
    }
    reset_decoder(app);
    sstv_send::event(
        app,
        true,
        format!(
            "SSTV on, {} MHz",
            jsutil::to_fixed(f64::from(khz) / 1000.0, 3)
        ),
    );
    Ok(json!({ "on": on }))
}

fn release_hold(app: &AppState) {
    if let Some(h) = app.radio.wsjtx() {
        h.release_feature(FEATURE);
    }
}

pub fn switch_off(app: &Arc<AppState>) -> R<Value> {
    // first, and whatever else is going on: a picture going out is stopped
    let going = lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .is_some_and(Send::active);
    if on_state(app)?.is_some() && going {
        sstv_send::stop(app, "Back to FT8 pressed");
        sstv_send::wait_ended(app);
    }
    let _turn = lk(&app.radio.sstv.switching);
    // one that was being prepared while we waited
    if lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .is_some_and(Send::active)
    {
        sstv_send::stop(app, "Back to FT8 pressed");
        sstv_send::wait_ended(app);
    }
    let Some(s) = on_state(app)? else {
        release_hold(app);
        return Ok(json!({ "back": null }));
    };
    // a picture ended a moment ago may still hold the rig until the station app has answered
    sstv_send::wait_free(app);
    let id = rig_or_bad(app)?;
    let back = s.get("back").cloned().unwrap_or(Value::Null);
    let mhz = jsutil::to_fixed(back["freq"].as_f64().unwrap_or(f64::NAN) / 1e6, 3);
    let set: Map<String, Value> = ["freq", "mode"]
        .into_iter()
        .filter_map(|k| back.get(k).map(|v| (k.to_string(), v.clone())))
        .collect();
    if let Err(e) = set_rig(app, id, &set, None) {
        return bad(format!(
            "the radio could not be put back to {mhz} MHz, so SSTV stays on: {}",
            e.message()
        ));
    }
    state_set(app, "sstv.on", "")?;
    release_hold(app);
    reset_decoder(app);
    sstv_send::event(app, true, format!("Back to FT8, {mhz} MHz"));
    Ok(json!({ "back": back }))
}

// ── the ISS ──────────────────────────────────────────────────────────────────────────────────────────────────────

pub fn iss(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    let hz = match b.get("hz") {
        None => f64::from(ISS_HZ[0]),
        Some(v) => w1giv_core::rigs::js_number(v),
    };
    if !ISS_HZ.iter().any(|x| f64::from(*x) == hz) {
        return bad(format!("hz: one of {}, {}", ISS_HZ[0], ISS_HZ[1]));
    }
    if lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .is_some_and(Send::active)
    {
        return bad("a picture is going out: stop it first");
    }
    let ask: Map<String, Value> = [
        ("norad", json!(ISS_NORAD)),
        ("listenHz", json!(Num(hz))),
        ("listenMode", json!("FM")),
        ("by", json!(FEATURE)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let track = rig_doppler::arm(app, &ask)?;
    reset_decoder(app);
    Ok(json!({ "track": track }))
}

pub fn iss_stop(app: &Arc<AppState>) -> R<Value> {
    let t = rig_doppler::current(app).filter(|t| {
        let j = t.json();
        j["listen"]["by"] == FEATURE && tracking(&j)
    });
    let Some(t) = t else {
        return bad("not listening to the ISS");
    };
    t.ask_stop();
    t.wait(Duration::from_secs(120));
    Ok(json!({ "track": t.json() }))
}

fn iss_next(app: &AppState, now: i64) -> Value {
    let Some(Some((_, obs))) = observer(app) else {
        return Value::Null;
    };
    let Ok(c) = db(app) else {
        return Value::Null;
    };
    all_passes(app, &c, obs, 48.0, now - 15 * 60_000)
        .unwrap_or_default()
        .iter()
        .find(|p| {
            p.norad == ISS_NORAD && w1giv_core::adif::iso_ms(&p.los).is_some_and(|l| l > now)
        })
        .map_or(Value::Null, |p| {
            let at = |t: &str| iso_from_ms(w1giv_core::adif::iso_ms(t).unwrap_or(0));
            json!({ "aos": at(&p.aos), "los": at(&p.los), "maxEl": Num(jsutil::round(serde_json::to_value(p.max_el).ok().and_then(|v| v.as_f64()).unwrap_or(0.0))) })
        })
}

// ── where things stand ───────────────────────────────────────────────────────────────────────────────────────────

pub fn status(app: &Arc<AppState>) -> R<Value> {
    let on = on_state(app)?;
    let t = now(app);
    let id = active_rig(app)?;
    let rig = id.map(|id| watcher(app, id).state());
    let bands: Vec<Value> = SSTV_KHZ
        .iter()
        .map(|&(band, khz)| {
            let freq = u64::from(khz) * 1000;
            json!({ "band": band, "freq": freq, "refused": refusal(app, freq as f64, "PKTUSB") })
        })
        .collect();
    let rig = rig.filter(|s| s["status"] == "online").and_then(|s| {
        let freq = s["freq"].as_f64().filter(|f| *f != 0.0)?;
        let band = band_of(freq);
        Some(json!({
            "freq": Num(freq),
            "mode": s["mode"],
            "band": band,
            "refused": refusal(app, freq, s["mode"].as_str().unwrap_or("USB")),
        }))
    });
    let listening = listening(app);
    let live = {
        let rx = lk(&app.radio.sstv.rx);
        rx.dec.current().filter(|p| !p.done).map(|p| {
            json!({
                "mode": p.mode.id,
                "name": p.mode.name,
                "width": p.mode.width,
                "height": p.mode.height,
                "lines": p.lines,
                "at": rx.live_at,
                "shift": Num(jsutil::round(p.shift)),
                "seconds": Num(image_seconds(p.mode)),
            })
        })
    };
    let last = lk(&app.radio.sstv.rx).live_id;
    let (station, send) = {
        let st = lk(&app.radio.sstv.st);
        let a = &st.agent;
        let near = |x: Option<f64>| x.is_some_and(|x| t - x < LIVE_MS);
        let filled = |s: &str| (!s.is_empty()).then(|| s.to_string());
        let station = json!({
            "online": near(a.at),
            "audio": near(a.audio_at),
            "listening": a.listening,
            "canPlay": a.can_play,
            "device": filled(&a.device),
            "error": filled(&a.error),
        });
        let send = st.send.as_ref().map(|s| {
            let elapsed = s.started_at.map_or(0.0, |from| {
                jsutil::round((s.ended_at.unwrap_or(t) - from) / 100.0) / 10.0
            });
            #[allow(clippy::cast_possible_truncation)]
            let ended = s.ended_at.map(|e| iso_from_ms(e as i64));
            json!({
                "id": s.id,
                "mode": s.mode.id,
                "name": s.mode.name,
                "to": s.to,
                "kind": s.kind,
                "state": s.state.word(),
                "seconds": Num(s.seconds),
                "error": s.error,
                "imageId": s.image_id,
                "elapsedS": Num(elapsed),
                "endedAt": ended,
            })
        });
        (station, send)
    };
    let iss = json!({
        "track": iss_track(app),
        "next": iss_next(app, clock_ms(app)),
        "freqs": ISS_HZ,
    });
    let list: Vec<Value> = modes()
        .iter()
        .map(|m| {
            json!({ "id": m.id, "name": m.name, "width": m.width, "height": m.height, "seconds": Num(jsutil::round(image_seconds(m))), "send": m.send })
        })
        .collect();
    Ok(json!({
        "on": on,
        "held": id.and_then(|id| app.radio.holder(id)),
        "bands": bands,
        "rig": rig,
        "station": station,
        "listening": listening,
        "live": live,
        "last": last,
        "send": send,
        "iss": iss,
        "modes": list,
        "license": license(app).class().map(|c| c.value()),
        "notice": low_disk(app).then_some("Less than 1 GB is free on the disk with the log, so received pictures are not being saved."),
    }))
}

/// The picture coming in, as far as it has come.
pub fn live_png(app: &AppState) -> Option<Vec<u8>> {
    let rx = lk(&app.radio.sstv.rx);
    rx.dec
        .current()
        .filter(|p| !p.done && p.lines > 0)
        .map(|p| png(p.mode.width, p.mode.height, &p.rgb, Some(p.lines)))
}

// ── the station app's audio ──────────────────────────────────────────────────────────────────────────────────────

/// Receive audio, 12 kHz mono 16-bit, base64. Returns the samples taken.
pub fn audio(app: &AppState, b: &Map<String, Value>) -> usize {
    lk(&app.radio.sstv.st).agent.audio_at = Some(now(app));
    let rate = b.get("rate").map_or(f64::NAN, w1giv_core::rigs::js_number);
    let Some(pcm) = b.get("pcm").and_then(Value::as_str) else {
        return 0;
    };
    if rate != RATE as f64 || !listening(app) {
        return 0;
    }
    let bytes = base64_node(pcm);
    let pcm: Vec<i16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect();
    if too_much(&mut lk(&app.radio.sstv.st).taken, pcm.len()) {
        return 0;
    }
    with_decoder(app, |d| d.push(&pcm));
    pcm.len()
}

// ── start and stop ───────────────────────────────────────────────────────────────────────────────────────────────

/// Before the WSJT-X link hears anything: SSTV stays on across a restart, Halt reaches a picture, and the watchdog
/// runs. (A picture the last run left keyed is unkeyed by the tune's `resume_unkeying`, which reads the same note.)
pub fn start(app: &Arc<AppState>) {
    let Some(hub) = app.radio.wsjtx() else { return };
    // what cannot be read may be on: WSJT-X is held until Back to FT8
    if on_state(app).map_or(true, |s| s.is_some()) {
        hub.hold_feature(FEATURE, HOLD_TEXT);
    }
    let weak = Arc::downgrade(app);
    hub.on_halt(Arc::new(move |why| {
        if let Some(app) = weak.upgrade() {
            sstv_send::stop(&app, why);
        }
    }));
    let weak = Arc::downgrade(app);
    let watch = std::thread::Builder::new()
        .name("sstv-watchdog".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let Some(app) = weak.upgrade() else { return };
                if app.radio.stopping() {
                    return;
                }
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    sstv_send::watchdog(&app);
                }))
                .is_err()
                {
                    tracing::error!("sstv: the watchdog failed");
                }
            }
        });
    // without it nothing is sent
    app.radio
        .sstv
        .started
        .store(watch.is_ok(), Ordering::SeqCst);
}

/// `Fail` of a picture that is being prepared when Halt or Stop is pressed.
pub fn halted<T>() -> R<T> {
    Err(Fail::Refused(
        "transmitting was stopped before the picture went out".into(),
    ))
}

impl Sstv {
    /// The Halts and Stops pressed so far.
    pub fn stops_seen(&self) -> u64 {
        self.stops.load(Ordering::SeqCst)
    }
}
