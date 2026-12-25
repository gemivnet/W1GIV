//! SSTV sending (`startSend`, `finish`, `stopSend`, `watchdog`, `agentPoll` of `src/features/sstv/index.ts`): one
//! picture at a time, each on a person's Send. The station app keys the radio and plays it.
//!
//! What holds however it ends (done, Stop, Halt, an app gone quiet, too long, the server stopping or dying, a panic):
//! the server unkeys over its own link and reads it back; the rig's lease is given back only when the radio says it
//! receives, and until then it is tried again and again. The rig and picture are noted in the log (`sstv.keyed`), so a
//! server that died goes on unkeying at its next start.
//!
//! Where this differs from the TypeScript, on purpose: a Halt or Stop while a picture is being prepared stops it; the
//! job is handed to the station app once; nothing keys without the operator's acceptance, with the radio known to be
//! off, while held, while the two servers disagree or while stopping; and an app that plays a picture this server no
//! longer sends is told to stop (and the radio unkeyed, when it may have keyed after our unkey).

use super::rig_lease::{Lease, lk};
use super::rig_tune_jobs::{held_besides, keying, keying_over, rescue_picture};
use super::rig_vfo::{read_live, says_receiving, unkey_confirmed};
use super::rig_watch::radio_on;
use super::sstv::{
    self, Cancelled, LIVE_MS, PICKUP_MS, Pending, Send, SendState, State, halted, now, on_state,
};
use super::{Done, Fail, JobLink, R, acknowledged, acquire, bad, fresh_link, may_transmit, quiet};
use crate::state::AppState;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, Num};
use w1giv_core::log::{iso_from_ms, js_string};
use w1giv_core::rigs::js_number;
use w1giv_core::sstv::encode::{EncodeOpts, Rgb, encode, fit, transmission_seconds, wav};
use w1giv_core::sstv::modes::mode_by_id;
use w1giv_core::sstv::{RATE, base64_node, png::png};
use w1giv_core::station::falsy;
use w1giv_core::stations::live_station;

const OWNER: &str = "the SSTV sender";
/// The station app keys only after this much silence at the start of the file.
const LEAD_MS: f64 = 300.0;
const BUSY_LOG: &str = "the log is busy";
/// What the station app's error says when its `T 1` was never answered. The radio may still carry it out, so nothing
/// the radio says now settles it: the rig goes to the rescue.
const LOST_KEY: &str = "key command got no answer";
/// A write of this module's own: waited for a while, and given up with a note.
pub fn note_write(app: &AppState, f: impl Fn(&Connection) -> rusqlite::Result<usize>) {
    let until = Instant::now() + Duration::from_secs(30);
    let done = crate::digital::write_until(app, until, |c| Ok(f(c)?));
    if !matches!(done, Ok(Some(_))) {
        tracing::error!("sstv: the log did not take a write: {done:?}");
    }
}

pub fn event(app: &AppState, ok: bool, summary: String) {
    let at = iso_from_ms(super::real_ms());
    note_write(app, move |c| {
        c.execute(
            "INSERT INTO events (at, kind, ok, summary, detail) VALUES (?, 'sstv', ?, ?, NULL)",
            rusqlite::params![at, i64::from(ok), summary],
        )
    });
}

fn thread(name: &str, f: impl FnOnce() + std::marker::Send + 'static) {
    // one that does not start drops `f`: a keyed radio stays noted in the log for the next start
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        tracing::error!("sstv: the {name} thread did not start: {e}");
    }
}

// ── off the air ──────────────────────────────────────────────────────────────────────────────────────────────────

/// How long after the radio said it receives it is asked again: the app unkeys over the same rigctld about a second
/// later, which the radio's word could be mistaken for.
const AGAIN: Duration = Duration::from_millis(1200);
const ON_AFTER: &str = "The radio is transmitting after the picture ended. If that is not you, switch it off at the radio.";

/// How long a picture ended here waits for the app to say it has ended it too: the app's own rule (10 s without the
/// server ends a picture) is covered.
const ANSWER_MS: u64 = 10_000;
/// How often the radio is read meanwhile.
const LOOK: Duration = Duration::from_millis(500);

/// A radio the station app may have keyed, with its lease. Dropped before it was dealt with (a panic), it goes to the
/// rescue.
struct Keyed {
    app: Arc<AppState>,
    rig: i64,
    lease: Option<Lease>,
    ended: Arc<Done>,
    /// After a picture that ran to its end, and an app that is sure of it, the app has seen the radio receive: what
    /// transmits then is the operator, at the microphone. Said, but no rescue. Else the answer is read twice, and a
    /// radio that does not confirm goes to the rescue.
    finished: bool,
    /// The picture, when the app was handed it and has not said it is over: it may still key. The radio is kept and
    /// read until the app answers, [`ANSWER_MS`] at most.
    unanswered: Option<i64>,
    /// Its key command got no answer ([`LOST_KEY`]).
    lost: bool,
    settled: bool,
}

impl Keyed {
    /// Unkey and read it back. False when the radio did not confirm it.
    fn unkey(mut self) -> bool {
        let off = fresh_link(&self.app, self.rig).is_ok_and(|c| {
            let off = unkey_confirmed(&c)
                && (self.finished || {
                    std::thread::sleep(AGAIN);
                    says_receiving(&c)
                });
            c.close();
            off
        });
        let mut over = off || self.finished;
        // what was heard of our own picture is forgotten now, not after the wait below
        sstv::reset_decoder(&self.app);
        if over && let Some(id) = self.unanswered {
            // whoever waits for this picture's end has it now: the radio receives
            if let Some(p) = lk(&self.app.radio.sstv.st)
                .pending
                .as_mut()
                .filter(|p| p.id == id)
            {
                p.off = true;
            }
            self.ended.set();
            over = self.wait_for_app(id);
        }
        self.settle(over);
        off
    }

    /// Whether picture `id`, still waited for, has the radio's word that it receives.
    fn off(&self, id: i64, off: bool) {
        if let Some(p) = lk(&self.app.radio.sstv.st)
            .pending
            .as_mut()
            .filter(|p| p.id == id)
        {
            p.off = off;
        }
    }

    /// Read the radio until the app has answered for picture `id`, unkeying whenever it does not say it receives.
    /// False when it would not stop transmitting.
    fn wait_for_app(&self, id: i64) -> bool {
        let end = Instant::now() + Duration::from_millis(ANSWER_MS);
        let waiting = || {
            lk(&self.app.radio.sstv.st)
                .pending
                .as_ref()
                .is_some_and(|p| p.id == id && !p.answered)
        };
        let receiving = || {
            let off = fresh_link(&self.app, self.rig).is_ok_and(|c| {
                // no longer the radio's word before anything slow: Halt's answer goes by it
                let off = says_receiving(&c) || {
                    self.off(id, false);
                    unkey_confirmed(&c)
                };
                c.close();
                off
            });
            self.off(id, off);
            off
        };
        let mut look = Instant::now() + LOOK;
        while waiting() && Instant::now() < end && !self.app.radio.stopping() {
            std::thread::sleep(Duration::from_millis(20));
            if Instant::now() < look {
                continue;
            }
            if !receiving() {
                return false;
            }
            look = Instant::now() + LOOK;
        }
        if self.app.radio.stopping() {
            return true;
        }
        // an app that answers may have just sent its `T 0`, which Hamlib's memory answers for half a second
        std::thread::sleep(AGAIN);
        receiving()
    }

    fn settle(&mut self, over: bool) {
        self.settled = true;
        let waited = self.unanswered.take();
        // the picture is done with; true when the app has said meanwhile that its key command was lost
        let forget = |app: &AppState| {
            let mut st = lk(&app.radio.sstv.st);
            st.pending
                .take_if(|p| Some(p.id) == waited)
                .is_some_and(|p| p.lost)
        };
        let lost = self.lost
            || lk(&self.app.radio.sstv.st)
                .pending
                .as_ref()
                .is_some_and(|p| Some(p.id) == waited && p.lost);
        if over && !lost {
            // (a server that stops before the app has answered keeps the note: the next start looks again)
            let unsaid = waited.is_some()
                && self.app.radio.stopping()
                && lk(&self.app.radio.sstv.st)
                    .pending
                    .as_ref()
                    .is_some_and(|p| !p.answered);
            // the note goes before the rig is free: another job's note is never the one cleared
            if !unsaid {
                note_over(&self.app, self.rig, waited);
            }
            drop(self.lease.take());
            // after the rig is free, so whoever waits for this finds it free
            if forget(&self.app) {
                // said between the look above and here
                let at = self.app.radio.cached(self.rig).and_then(|t| t.rigctld());
                rescue_picture(&self.app, self.rig, at, None, true);
            }
        } else {
            // the lease goes to the rescue: the rig is never free in between
            let at = self.app.radio.cached(self.rig).and_then(|t| t.rigctld());
            rescue_picture(&self.app, self.rig, at, self.lease.take(), lost);
            forget(&self.app);
            // the rescue has it now (and keeps the note until the radio receives)
            note_over(&self.app, self.rig, None);
        }
    }
}

/// Clear the restart note of `rig`, unless a picture the app was handed is still on it (`own`: the one just ended).
fn note_over(app: &AppState, rig: i64, own: Option<i64>) {
    let busy = {
        let st = lk(&app.radio.sstv.st);
        st.send
            .as_ref()
            .is_some_and(|s| s.active() && s.offered && s.rig == rig)
            || st
                .pending
                .as_ref()
                .is_some_and(|p| p.rig == rig && Some(p.id) != own)
    };
    if !busy {
        keying_over(app, rig);
    }
}

impl Drop for Keyed {
    fn drop(&mut self) {
        if !self.settled {
            self.settle(false);
        }
        self.ended.set();
    }
}

/// What is left to do once a picture is marked ended, none of it under the lock.
struct Ending {
    rig: i64,
    lease: Option<Lease>,
    /// The station app was given the picture: the radio may be on the air because of it.
    given: bool,
    ended: Arc<Done>,
    image_id: i64,
    state: SendState,
    /// Done, with nothing the app was unsure of.
    sure: bool,
    /// The app was given it and has not said it is over.
    unanswered: Option<i64>,
    lost: bool,
    summary: String,
}

/// Who says a picture is over.
#[derive(Clone, Copy, PartialEq)]
enum By {
    /// The server: Stop, Halt, the watchdog. The app may not know yet.
    Server,
    /// The station app. `waited`: it reads PTT only after Hamlib's memory of its own `T 0` is gone.
    App { waited: bool },
}

/// Mark the picture ended. Only sums: a Halt never waits here.
fn mark(st: &mut State, at: f64, state: SendState, why: Option<&str>, by: By) -> Option<Ending> {
    let s = st.send.as_mut().filter(|s| s.active())?;
    let never_began = s.started_at.is_none() && s.offered;
    s.state = state;
    s.ended_at = Some(at);
    if let Some(w) = why.filter(|w| !w.is_empty()) {
        s.error = Some(w.to_string());
    }
    if state != SendState::Done {
        st.cancelled.insert(
            s.id,
            Cancelled {
                rig: s.rig,
                late: never_began,
            },
        );
    }
    let unanswered = (by == By::Server && s.offered).then_some(s.id);
    if let Some(id) = unanswered {
        st.pending = Some(Pending {
            id,
            rig: s.rig,
            answered: false,
            off: false,
            lost: false,
        });
    }
    let summary = if state == SendState::Done {
        let to =
            s.to.as_ref()
                .map_or_else(String::new, |t| format!(" to {t}"));
        format!("Sent {}{to}", s.mode.name)
    } else {
        format!(
            "{} picture {}: {}",
            s.mode.name,
            state.word(),
            why.unwrap_or("")
        )
    };
    Some(Ending {
        rig: s.rig,
        lease: s.lease.take(),
        given: s.offered,
        ended: s.ended.clone(),
        image_id: s.image_id,
        state,
        sure: state == SendState::Done
            && why.is_none_or(str::is_empty)
            && by == By::App { waited: true },
        unanswered,
        lost: false,
        summary,
    })
}

/// Unkey (at once, on a thread of its own) and write it down (on another: a busy log stands in nobody's way).
fn end(app: &Arc<AppState>, e: Ending) {
    if e.given {
        let keyed = Keyed {
            app: app.clone(),
            rig: e.rig,
            lease: e.lease,
            ended: e.ended,
            finished: e.sure,
            unanswered: e.unanswered,
            lost: e.lost,
            settled: false,
        };
        let a = app.clone();
        thread("sstv-unkey", move || {
            let finished = keyed.finished;
            if !keyed.unkey() {
                if finished {
                    if let Some(h) = a.radio.hub() {
                        h.note(ON_AFTER, Some("bad"));
                    }
                    event(&a, false, ON_AFTER.into());
                } else {
                    event(
                        &a,
                        false,
                        "The radio did not confirm it went back to receive after a picture".into(),
                    );
                }
            }
        });
    } else {
        // the app never had it, so it has keyed nothing: the rig is simply free again
        drop(e.lease);
        e.ended.set();
        let a = app.clone();
        thread("sstv-free", move || sstv::reset_decoder(&a));
    }
    let a = app.clone();
    let (state, image_id, summary) = (e.state, e.image_id, e.summary);
    thread("sstv-log", move || {
        let word = if state == SendState::Done {
            "sent"
        } else {
            state.word()
        };
        note_write(&a, |c| {
            c.execute(
                "UPDATE sstv_images SET state = ? WHERE id = ?",
                rusqlite::params![word, image_id],
            )
        });
        event(&a, state == SendState::Done, summary);
    });
}

/// `stopSend`: the picture out now, if any, ends at once. Waits for nothing. Also stops one still being prepared.
pub fn stop(app: &Arc<AppState>, why: &str) -> bool {
    // first: a picture being prepared sees it when it comes to go out
    app.radio.sstv.stops.fetch_add(1, Ordering::SeqCst);
    let at = now(app);
    let ending = mark(
        &mut lk(&app.radio.sstv.st),
        at,
        SendState::Stopped,
        Some(why),
        By::Server,
    );
    let stopped = ending.is_some();
    if let Some(e) = ending {
        end(app, e);
    }
    stopped
}

/// Wait until the radio is back on receive (or in the rescue's hands).
pub fn wait_ended(app: &AppState) {
    let ended = lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .filter(|s| !s.active())
        .map(|s| s.ended.clone());
    if let Some(d) = ended {
        d.wait(Duration::from_secs(60));
    }
}

/// Wait until a picture ended here has let go of the rig: the station app has said it is over, or has had its time.
pub fn wait_free(app: &AppState) {
    let end = Instant::now() + Duration::from_millis(ANSWER_MS + 5_000);
    while lk(&app.radio.sstv.st).pending.is_some() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// For Halt's answer (`hub.haltEnds` of the TypeScript): may a picture still be on the air? True while a rig is held
/// for one and this server has not had the radio's word that it receives. A rig held only until the station app says it
/// has ended the picture does not count. (A radio that would not stop is the rescue's: [`super::unconfirmed`].)
pub fn picture_on_air(app: &AppState) -> bool {
    app.radio.leases.held_by(OWNER)
        && !lk(&app.radio.sstv.st)
            .pending
            .is_some_and(|p| p.off && !p.lost)
}

/// `rig` is held only until the station app has answered: the radio has said it receives, and no key command is lost.
pub(super) fn only_waits_for_app(app: &AppState, rig: i64) -> bool {
    lk(&app.radio.sstv.st)
        .pending
        .is_some_and(|p| p.rig == rig && p.off && !p.lost)
}

/// The server is stopping.
pub fn shutdown(app: &Arc<AppState>, within: Duration) {
    stop(app, "the server is stopping");
    let ended = lk(&app.radio.sstv.st)
        .send
        .as_ref()
        .map(|s| s.ended.clone());
    if let Some(d) = ended {
        d.wait(within);
    }
}

/// A picture the app never took, an app gone quiet in the middle of one, a picture far past its length.
pub fn watchdog(app: &Arc<AppState>) {
    let t = now(app);
    let ending = {
        let mut st = lk(&app.radio.sstv.st);
        let why = st.send.as_ref().and_then(|s| match s.state {
            SendState::Queued if t - s.queued_at > PICKUP_MS => {
                Some("the station app did not take the picture")
            }
            SendState::Playing if t - s.last_poll > LIVE_MS => {
                Some("the station app stopped answering in the middle of the picture")
            }
            SendState::Playing
                if s.started_at
                    .is_some_and(|from| t - from > (s.seconds + 20.0) * 1000.0) =>
            {
                Some("the picture ran past its length")
            }
            _ => None,
        });
        why.and_then(|w| mark(&mut st, t, SendState::Error, Some(w), By::Server))
    };
    if let Some(e) = ending {
        end(app, e);
    }
}

// ── sending ──────────────────────────────────────────────────────────────────────────────────────────────────────

fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

/// `^[A-Z0-9/]{3,12}$` of the trimmed call, upper case.
fn peer(v: Option<&Value>) -> Option<String> {
    let t = jsutil::trim(v?.as_str()?);
    ((3..=12).contains(&t.len()) && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'/'))
        .then(|| t.to_ascii_uppercase())
}

/// `startSend`. `seen`: the Halts and Stops pressed when the request came in.
pub fn start_send(app: &Arc<AppState>, b: &Map<String, Value>, seen: u64) -> R<Value> {
    let sstv = &app.radio.sstv;
    if app.radio.stopping() {
        return Err(Fail::Refused("the server is stopping".into()));
    }
    let _turn = lk(&sstv.switching);
    if !sstv.started.load(Ordering::SeqCst) {
        return bad("the radio is not running yet: try again in a moment");
    }
    if on_state(app)?.is_none() {
        return bad("Switch to SSTV first");
    }
    if !acknowledged(app) {
        return bad(
            "accept the operator warning first (Settings, Setup): nothing transmits before that",
        );
    }
    if app.radio.stopping() {
        return bad("the server is stopping");
    }
    {
        let st = lk(&sstv.st);
        if st.send.as_ref().is_some_and(Send::active) {
            return bad("a picture is already going out");
        }
        // a late key or unkey of that one must never meet this one
        if st.pending.is_some() {
            return bad(
                "the station app is still finishing the last picture: try again in a moment",
            );
        }
    }
    let Some(m) = mode_by_id(&text(b.get("mode"))) else {
        return bad(format!(
            "unknown mode {}",
            b.get("mode").map_or_else(|| "undefined".into(), js_string)
        ));
    };
    if !m.send {
        return bad(format!(
            "{} is receive only here: over three minutes of full carrier",
            m.name
        ));
    }
    let num = |k: &str| b.get(k).map_or(f64::NAN, js_number);
    let (width, height) = (num("width"), num("height"));
    let size = |v: f64, most: f64| v.fract() == 0.0 && v >= 16.0 && v <= most;
    if !(size(width, 800.0) && size(height, 616.0)) {
        return bad("width and height: the picture size, up to 800 x 616");
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (width, height) = (width as usize, height as usize);
    let data = base64_node(&text(b.get("rgb")));
    if data.len() != width * height * 3 {
        return bad(format!(
            "rgb: {} bytes of RGB expected, got {}",
            width * height * 3,
            data.len()
        ));
    }
    let to = peer(b.get("to"));
    let kind = text(b.get("kind"));
    let kind = if ["cq", "reply", "73", "photo"].contains(&kind.as_str()) {
        kind
    } else {
        "photo".into()
    };
    {
        let st = lk(&sstv.st);
        let a = &st.agent;
        if a.at.is_none_or(|at| now(app) - at > LIVE_MS) {
            return bad("the station app is not connected, so nothing can be sent");
        }
        if !a.can_play {
            return bad(
                "the station app is too old to send SSTV: it updates itself when the station is idle",
            );
        }
        if a.playing.is_some() {
            return bad(
                "the station app is still finishing the last picture: try again in a moment",
            );
        }
    }
    if let Some(why) = app.radio.hub().and_then(|h| h.held_reason(false)) {
        return bad(format!("transmitting is held: {why}"));
    }
    let id = sstv::rig_or_bad(app)?;
    may_transmit(app)?;
    radio_on(app, id)?;
    // the rig for the whole picture: nothing retunes or keys meanwhile, and WSJT-X is held
    let lease = acquire(app, id, OWNER)?;
    // and again now that the rig is ours: the analyzer may have held transmitting after the first look, having found
    // nobody on the radio
    if let Some(why) = held_besides(app, OWNER) {
        return bad(format!("transmitting is held: {why}"));
    }
    quiet(app, id)?;
    let live = {
        let j = JobLink::new(app, id);
        let live = j.link().and_then(|c| Ok(read_live(&*c)?));
        j.close();
        live?
    };
    match live.ptt.as_deref() {
        None => {
            return bad("could not tell whether the radio is transmitting, so nothing was sent");
        }
        Some("0") => {}
        Some(_) => return bad("the radio is transmitting: wait until it stops"),
    }
    if let Some(why) = sstv::refusal(app, live.freq, live.mode.as_deref().unwrap_or("USB")) {
        return bad(why);
    }
    let radio_mode = live.mode.clone().unwrap_or_default();
    if !matches!(radio_mode.as_str(), "USB" | "PKTUSB") && !radio_mode.contains("FM") {
        return bad(format!(
            "the radio is in {}: SSTV goes out in USB (data), or FM on VHF",
            live.mode.as_deref().unwrap_or("an unknown mode")
        ));
    }
    // the FSK ID: the call of the station profile in use now
    let call = app
        .stations()
        .and_then(|s| live_station(&s, &app.today()).map(|x| x.callsign.clone()))
        .unwrap_or_default();
    let pic = fit(
        &Rgb {
            width,
            height,
            data,
        },
        m.width,
        m.height,
    );
    let opts = EncodeOpts {
        lead_ms: LEAD_MS,
        ..EncodeOpts::default()
    };
    let pcm = encode(m, &pic, &call, &opts);
    let seconds = jsutil::round((transmission_seconds(m, &call) + LEAD_MS / 1000.0) * 10.0) / 10.0;
    let file = Arc::new(wav(&pcm, RATE));
    let picture = png(m.width, m.height, &pic.data, None);
    if sstv.stops_seen() != seen || app.radio.stopping() {
        return halted();
    }
    let at = iso_from_ms(super::clock_ms(app));
    let image_id = super::station::write(app, |c| {
        c.execute(
            "INSERT INTO sstv_images (at, dir, mode, freq, call, peer, width, height, lines, partial, kind, state, png) VALUES (?, 'tx', ?, ?, ?, ?, ?, ?, ?, 0, ?, 'queued', ?)",
            rusqlite::params![
                at, m.id, live.freq, (!call.is_empty()).then_some(&call), to,
                m.width as i64, m.height as i64, m.height as i64, kind, picture
            ],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    // the picture's number follows its row, so a report kept over a restart never names a new picture
    let number = {
        let mut st = lk(&sstv.st);
        st.last_id = image_id.max(st.last_id + 1);
        st.last_id
    };
    let t = now(app);
    let published = {
        let mut st = lk(&sstv.st);
        // under the lock Stop takes after counting: a press is seen here, or it sees the picture
        let ok = sstv.stops_seen() == seen && !app.radio.stopping();
        if ok {
            st.send = Some(Send {
                id: number,
                mode: m,
                seconds,
                wav: file,
                to: to.clone(),
                kind,
                freq: live.freq,
                radio_mode,
                rig: id,
                state: SendState::Queued,
                error: None,
                queued_at: t,
                started_at: None,
                ended_at: None,
                last_poll: t,
                offered: false,
                image_id,
                lease: Some(lease),
                ended: Arc::default(),
            });
        }
        ok
    };
    if !published {
        note_write(app, |c| {
            c.execute(
                "UPDATE sstv_images SET state = 'stopped' WHERE id = ?",
                [image_id],
            )
        });
        return halted();
    }
    sstv::reset_decoder(app);
    let to = to.map_or_else(String::new, |t| format!(" to {t}"));
    event(
        app,
        true,
        format!(
            "Sending {}{to} on {} MHz",
            m.name,
            jsutil::to_fixed(live.freq / 1e6, 3)
        ),
    );
    Ok(json!({ "id": number, "seconds": Num(seconds), "imageId": image_id }))
}

// ── the station app ──────────────────────────────────────────────────────────────────────────────────────────────

/// The file of the picture waiting to be played.
pub fn waiting_wav(app: &Arc<AppState>, id: i64) -> Option<Arc<Vec<u8>>> {
    may_transmit(app).ok()?;
    let st = lk(&app.radio.sstv.st);
    st.send
        .as_ref()
        .filter(|s| s.id == id && s.state == SendState::Queued)
        .map(|s| s.wav.clone())
}

/// Why a queued picture may not go out after all (asked before the lock: it reads the log).
fn no_longer(app: &Arc<AppState>) -> Option<(i64, String)> {
    let (id, freq, mode, rig) = {
        let st = lk(&app.radio.sstv.st);
        let s = st
            .send
            .as_ref()
            .filter(|s| s.state == SendState::Queued && !s.offered)?;
        (s.id, s.freq, s.radio_mode.clone(), s.rig)
    };
    may_transmit(app)
        .and_then(|()| radio_on(app, rig))
        .err()
        .map(|e| e.message())
        .or_else(|| sstv::refusal(app, freq, &mode))
        .map(|why| (id, why))
}

/// `agentPoll`.
pub fn agent_poll(app: &Arc<AppState>, b: &Map<String, Value>, waited: bool) -> Value {
    let refused = no_longer(app);
    let t = now(app);
    let playing = b.get("playing").filter(|p| p.is_object());
    let word = |k: &str| playing.and_then(|p| p.get(k)).and_then(Value::as_str);
    let id = playing.and_then(|p| p.get("id")).and_then(Value::as_f64);
    let (mut began, mut ending, mut stale) = (None, None, None);
    let by = By::App { waited };
    let (listening_needed, unanswered);
    let mut given = None;
    let mut orphan = None;
    let (mut job, cancel) = {
        let mut st = lk(&app.radio.sstv.st);
        let a = &mut st.agent;
        a.at = Some(t);
        a.listening = !falsy(b.get("listening"));
        a.can_play = b.get("canPlay") == Some(&Value::Bool(true));
        let said = |k: &str, n: usize| {
            b.get(k)
                .and_then(Value::as_str)
                .map_or_else(String::new, |s| jsutil::slice16(s, 0, n))
        };
        a.device = said("device", 80);
        a.error = said("error", 200);
        a.playing = (word("state") == Some("playing")).then_some(()).and(id);
        let agent_playing = a.playing;
        if matches!(word("state"), Some("done" | "stopped" | "error")) {
            #[allow(clippy::cast_precision_loss)]
            if let Some(p) = st.pending.as_mut().filter(|p| Some(p.id as f64) == id) {
                p.answered = true;
            }
        }
        #[allow(clippy::cast_precision_loss)]
        let mine = st.send.as_ref().is_some_and(|s| Some(s.id as f64) == id);
        if mine {
            let s = st.send.as_mut().expect("just seen");
            s.last_poll = t;
            match word("state") {
                Some("playing") if s.state == SendState::Queued => {
                    s.state = SendState::Playing;
                    s.started_at = Some(t);
                    began = Some(s.image_id);
                }
                Some("done") => {
                    let unsure = word("error")
                        .filter(|e| !e.is_empty())
                        .map(|e| jsutil::slice16(e, 0, 200));
                    ending = mark(&mut st, t, SendState::Done, unsure.as_deref(), by);
                }
                Some(w @ ("stopped" | "error")) => {
                    let why = word("error").map_or_else(
                        || "stopped by the station app".to_string(),
                        |e| jsutil::slice16(e, 0, 200),
                    );
                    let state = if w == "error" {
                        SendState::Error
                    } else {
                        SendState::Stopped
                    };
                    ending = mark(&mut st, t, state, Some(&why), by);
                }
                _ => {}
            }
        }
        if matches!(word("state"), Some("done" | "stopped" | "error"))
            && word("error").is_some_and(|e| e.contains(LOST_KEY))
        {
            #[allow(clippy::cast_precision_loss)]
            let picture = st
                .send
                .as_ref()
                .filter(|s| Some(s.id as f64) == id)
                .map(|s| (s.id, s.rig));
            if let Some((picture, rig)) = picture
                && st.lost_seen != Some(picture)
            {
                st.lost_seen = Some(picture);
                // this report ends it, or it is ended and still being dealt with, or it was let go of already
                if let Some(e) = ending.as_mut() {
                    e.lost = true;
                } else if let Some(p) = st.pending.as_mut().filter(|p| p.id == picture) {
                    p.lost = true;
                } else {
                    orphan = Some(rig);
                }
            }
        }
        // the job, once: never to an app that says it plays something, never again
        let mut job = None;
        if let Some(s) = st
            .send
            .as_mut()
            .filter(|s| s.state == SendState::Queued && !s.offered && agent_playing.is_none())
            && refused.is_none()
        {
            s.offered = true;
            given = Some(s.rig);
            job = Some((s.id, s.seconds));
        }
        // (only the picture that was asked about, and never over an ending just read)
        if job.is_none()
            && ending.is_none()
            && let Some((asked, why)) = &refused
            && st
                .send
                .as_ref()
                .is_some_and(|s| s.id == *asked && !s.offered)
        {
            ending = mark(&mut st, t, SendState::Error, Some(why), By::Server);
        }
        let mut cancel = None;
        if let Some(p) = agent_playing {
            #[allow(clippy::cast_precision_loss)]
            let current = st
                .send
                .as_ref()
                .is_some_and(|s| s.active() && s.id as f64 == p);
            if !current {
                cancel = Some(p);
                // one still waited for is read and unkeyed already: a second unkey could outlast it, and cut the next
                #[allow(clippy::cast_precision_loss)]
                let waited = st.pending.is_some_and(|x| x.id as f64 == p);
                #[allow(clippy::cast_possible_truncation)]
                if !waited
                    && let Some(c) = st.cancelled.get_mut(&(p as i64))
                    && c.late
                {
                    c.late = false;
                    stale = Some(c.rig);
                }
            }
        }
        listening_needed = !st.send.as_ref().is_some_and(Send::active);
        unanswered = st.pending.is_some();
        (job, cancel)
    };
    // written before the app hears of the job: a server that dies from here on unkeys when it starts again
    // No note, no job.
    if let Some(rig) = given
        && keying(app, rig).is_err()
    {
        job = None;
        let mut st = lk(&app.radio.sstv.st);
        if let Some(s) = st.send.as_mut().filter(|s| s.active()) {
            // it never left here: nothing to unkey
            s.offered = false;
            ending = mark(&mut st, t, SendState::Error, Some(BUSY_LOG), By::Server);
        }
    }
    if let Some(e) = ending {
        end(app, e);
    }
    if let Some(rig) = orphan {
        let a = app.clone();
        thread("sstv-rescue", move || {
            let at = a.radio.cached(rig).and_then(|t| t.rigctld());
            rescue_picture(&a, rig, at, None, true);
        });
    }
    // off the request: a busy log never keeps the app waiting for its answer, which would end a healthy picture
    if let Some(image) = began {
        let a = app.clone();
        thread("sstv-log", move || {
            note_write(&a, |c| {
                c.execute(
                    "UPDATE sstv_images SET state = 'playing' WHERE id = ? AND state = 'queued'",
                    [image],
                )
            });
        });
    }
    if let Some(rig) = stale {
        // it may have keyed after our unkey: off once more
        if let Err(e) = keying(app, rig) {
            tracing::warn!("sstv: the radio was not noted: {}", e.message());
        }
        let keyed = Keyed {
            app: app.clone(),
            rig,
            lease: acquire(app, rig, OWNER).ok(),
            ended: Arc::default(),
            finished: false,
            unanswered: None,
            lost: false,
            settled: false,
        };
        thread("sstv-unkey", move || {
            keyed.unkey();
        });
    }
    let listen = listening_needed && sstv::listening(app);
    // soon again while there is something the app has to answer
    let active = !listening_needed || unanswered;
    let mut out = Map::new();
    out.insert("listen".into(), json!(listen));
    out.insert(
        "pollMs".into(),
        json!(if active || listen { 1000 } else { 3000 }),
    );
    if let Some((id, seconds)) = job {
        out.insert("job".into(), json!({ "id": id, "seconds": Num(seconds) }));
    }
    if let Some(c) = cancel {
        out.insert("cancel".into(), json!(Num(c)));
    }
    Value::Object(out)
}

/// For the test of the guard above: what a panic in the unkey thread leaves behind, a radio that may be keyed with
/// nobody having dealt with it. It can only unkey.
#[doc(hidden)]
pub fn abandon(app: &Arc<AppState>, rig: i64) {
    drop(Keyed {
        app: app.clone(),
        rig,
        lease: None,
        ended: Arc::default(),
        finished: false,
        unanswered: None,
        lost: false,
        settled: false,
    });
}
