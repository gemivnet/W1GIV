//! The unit `radio` (`W1GIV_RUST_OWNS`). Its "rigs" half is everything that sends commands to a radio over rigctld, plus
//! the NanoVNA measuring. The ports of `src/features/rigs/` (the client, the lease, the watchers, set and read, morse,
//! memory channels), `tune.ts`, `scanner.ts`, `noise.ts`, `noiseaudio.ts`, `doppler.ts`, `radio-memories.ts` and
//! `vna/`. Rules every part keeps: rust/PLAN.md, "The radio unit".
//!
//! The rest of the unit is the WSJT-X link ([`hub`]), SSTV ([`sstv`], `sstv_send.rs`) and the station app's routes
//! ([`station`]). What this half needs of the link comes through [`Hub`], which [`hub::Hub`] is; `lib.rs` installs it
//! ([`hub::install`]), and tests may give [`Radio::provide_hub`] a stand-in first.

pub mod hub;
pub mod hub_answer;
pub mod hub_app;
pub mod hub_jobs;
pub mod hub_json;
pub mod hub_log;
pub mod hub_psk;
pub mod hub_routes;
pub mod hub_rules;
pub mod hub_state;
pub mod hub_trait;
pub mod hub_who;
pub mod rig_client;
pub mod rig_doppler;
pub mod rig_lease;
pub mod rig_memjob;
pub mod rig_noise;
pub mod rig_noise_audio;
pub mod rig_noise_read;
pub mod rig_routes;
pub mod rig_scanner;
pub mod rig_set;
pub mod rig_tune;
pub mod rig_tune_jobs;
pub mod rig_vfo;
pub mod rig_vna;
pub mod rig_vna_jobs;
pub mod rig_watch;
pub mod sstv;
pub mod sstv_routes;
pub mod sstv_send;
mod sstv_store;
pub mod station;

use crate::state::AppState;
use rig_client::{RigClient, RigErr};
use rig_lease::{Fifo, Gate, Lease, Leases, lk};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::radio::parse_address;

/// What the WSJT-X link says about the instance that is running (seen in the last 15 s).
#[derive(Debug, Clone)]
pub struct WsjtxStatus {
    pub mode: String,
    pub dial_hz: f64,
    pub transmitting: bool,
}

/// What this half asks of the other (`wsjtx.ts`, `boost.ts`, SSTV): the `rigHooks` of the TypeScript and the few things
/// the jobs do to WSJT-X. The hub must provide all of it.
///
/// No method may need a lock that its caller holds, and none may wait for the radio or the log: they are called from
/// Halt, from unkeying threads and from jobs that hold a rig.
pub trait Hub: Send + Sync {
    /// The Settings page saved something: what must not wait for the next look is read now.
    fn settings_saved(&self) {}
    /// Why transmitting is held now (the analyzer, SSTV, a job with the radio), or None. `for_wsjtx` false leaves out
    /// the holds that keep only WSJT-X quiet.
    fn held_reason(&self, for_wsjtx: bool) -> Option<String>;
    /// Stop WSJT-X before the dial of `rig` moves (nothing to do for a rig that is not the active one), and wait until
    /// it says Enable Tx is off. Err with who is still transmitting when it does not.
    fn quiet(&self, rig: i64) -> Result<(), String>;
    /// The operator asked for a power himself.
    fn power_set(&self, rig: i64);
    fn status(&self) -> Option<WsjtxStatus>;
    /// Two computers say they are WSJT-X now: nothing is keyed on what either of them says.
    fn crowded(&self) -> bool {
        false
    }
    /// Whether any WSJT-X instance says it is transmitting.
    fn transmitting(&self) -> bool;
    /// Why the server must not be restarted for a setting now (`stationIdle` of `src/idle.ts`, the part that only the
    /// process holding the link knows), or None.
    fn on_air(&self) -> Option<&'static str> {
        self.transmitting().then_some("WSJT-X is transmitting")
    }
    /// Turn auto transmit off on every instance that has it on (before a tune carrier or the tuner).
    fn halt_auto(&self);
    /// Hold transmitting for `ms` (the analyzer is measuring), and let go again.
    fn hold_tx(&self, reason: &str, ms: u64);
    fn release_tx(&self);
    /// Say something on the Digital page.
    fn note(&self, text: &str, level: Option<&str>);
    /// Counts the clicks that call someone now (`hub.calls`): the last-resort unkey of a CW stop never cuts a call
    /// started after the Halt.
    fn calls(&self) -> u64;
}

/// Why a request is not carried out.
#[derive(Debug, Clone)]
pub enum Fail {
    /// The request is refused: the feature's own 4xx.
    Bad(String),
    /// Refused only because the radio is on the air.
    OnAir(String),
    /// Refused because the operator warning is not accepted or the radio is known to be off (new here).
    Refused(String),
    Missing,
    /// Another job has the rig.
    Busy(String),
    Rig(RigErr),
    /// HTTP 500 with the message.
    Other(String),
}

impl Fail {
    pub fn message(&self) -> String {
        match self {
            Fail::Bad(m) | Fail::OnAir(m) | Fail::Refused(m) | Fail::Other(m) => m.clone(),
            Fail::Missing => "not found".into(),
            Fail::Busy(who) => format!("busy: {who} is using this rig; stop it first"),
            Fail::Rig(e) => e.message.clone(),
        }
    }
}

impl From<RigErr> for Fail {
    fn from(e: RigErr) -> Fail {
        Fail::Rig(e)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Fail {
        Fail::Other(match e {
            rusqlite::Error::SqliteFailure(_, Some(m)) => m,
            e => e.to_string(),
        })
    }
}

pub type R<T> = Result<T, Fail>;

pub fn bad<T>(m: impl Into<String>) -> R<T> {
    Err(Fail::Bad(m.into()))
}

/// Where a rig is reached, as last read from the log. Kept in memory so that an unkey never waits for the database.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub id: i64,
    pub address: String,
    pub max_power: Option<f64>,
    pub control: String,
    pub model: String,
}

impl Target {
    /// The rigctld this rig is reached at, when it is computer controlled and has a usable address.
    pub fn rigctld(&self) -> Option<(String, u32)> {
        (self.control == "rigctld")
            .then(|| parse_address(&self.address))
            .flatten()
    }
}

/// The state of this half of the unit.
#[derive(Default)]
pub struct Radio {
    /// Bumped by every halt.
    pub gate: Gate,
    pub leases: Leases,
    targets: Mutex<HashMap<i64, Target>>,
    active: Mutex<Option<i64>>,
    pub(crate) watchers: Mutex<HashMap<i64, Arc<rig_watch::Watcher>>>,
    pub(crate) rig_locks: Mutex<HashMap<i64, Arc<Fifo>>>,
    /// Rigs W1GIV put on a memory channel.
    pub(crate) in_memory: Mutex<HashSet<i64>>,
    pub(crate) morse: Mutex<HashMap<i64, rig_set::Morse>>,
    /// The list of rigs sent CW is read from and written to the log under this; true once it has been read.
    pub(crate) keyers: Mutex<bool>,
    pub(crate) power_ask: Mutex<HashMap<i64, u64>>,
    hub: Mutex<Option<Arc<dyn Hub>>>,
    /// The link to WSJT-X, when this server has one.
    wsjtx: Mutex<Option<Arc<hub::Hub>>>,
    /// SSTV: the picture going out and the one coming in.
    pub sstv: sstv::Sstv,
    pub(crate) stopping: AtomicBool,
    /// Radio streams being served now.
    pub(crate) streams: std::sync::atomic::AtomicUsize,
    pub(crate) scan: Mutex<Option<Arc<rig_scanner::Scanner>>>,
    pub(crate) noise: Mutex<Option<Arc<rig_noise::NoiseScan>>>,
    pub(crate) audio: rig_noise_audio::Audio,
    pub(crate) track: Mutex<Option<Arc<rig_doppler::Tracker>>>,
    /// Arming one tracker waits for the one before it.
    pub(crate) arming: Mutex<()>,
    pub(crate) memjobs: Mutex<HashMap<i64, Arc<Mutex<rig_memjob::Job>>>>,
    pub tune: rig_tune_jobs::TuneState,
    pub(crate) vna: rig_vna_jobs::VnaState,
}

impl Radio {
    pub fn provide_hub(&self, hub: Arc<dyn Hub>) {
        *lk(&self.hub) = Some(hub);
    }

    pub fn hub(&self) -> Option<Arc<dyn Hub>> {
        lk(&self.hub).clone()
    }

    pub fn provide_wsjtx(&self, hub: Arc<hub::Hub>) {
        *lk(&self.wsjtx) = Some(hub);
    }

    pub fn wsjtx(&self) -> Option<Arc<hub::Hub>> {
        lk(&self.wsjtx).clone()
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub fn holder(&self, rig: i64) -> Option<String> {
        let at = self.cached(rig).and_then(|t| t.rigctld());
        self.leases.holder(rig, at.as_ref())
    }

    pub fn cached(&self, rig: i64) -> Option<Target> {
        lk(&self.targets).get(&rig).cloned()
    }

    pub fn cached_active(&self) -> Option<i64> {
        *lk(&self.active)
    }

    pub fn forget(&self, rig: i64) {
        lk(&self.targets).remove(&rig);
    }
}

/// `rigHooks.held`.
pub fn held(app: &AppState) -> Option<String> {
    app.radio.hub().and_then(|h| h.held_reason(true))
}

/// The hold a tune honours (`heldReason(false)`).
pub fn held_for_tune(app: &AppState) -> Option<String> {
    app.radio.hub().and_then(|h| h.held_reason(false))
}

/// `rigHooks.quiet`.
pub fn quiet(app: &AppState, rig: i64) -> R<()> {
    match app.radio.hub() {
        Some(h) => h.quiet(rig).map_err(Fail::Busy),
        None => Ok(()),
    }
}

pub fn real_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `clock()`: now, or `W1GIV_FAKE_NOW`.
pub fn clock_ms(app: &AppState) -> i64 {
    crate::sats::clock_ms(app)
}

/// `envMs(k, d, min)`.
pub fn env_ms(app: &AppState, k: &str, d: f64, min: f64) -> Duration {
    let v = app
        .settings
        .var(k)
        .map(w1giv_core::jsutil::number)
        .filter(|v| *v != 0.0 && !v.is_nan())
        .unwrap_or(d);
    Duration::from_millis(v.max(min).min(1e12) as u64)
}

pub fn timeout(app: &AppState) -> Duration {
    env_ms(app, "RIGS_TIMEOUT_MS", 1500.0, 200.0)
}

/// Sleep, ending early when `until` says so.
pub fn nap(d: Duration, until: impl Fn() -> bool) {
    let end = Instant::now() + d;
    while !until() {
        let Some(left) = end
            .checked_duration_since(Instant::now())
            .filter(|x| !x.is_zero())
        else {
            return;
        };
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
}

pub fn db(app: &AppState) -> R<Connection> {
    app.db
        .ready()
        .ok_or_else(|| Fail::Other("the log cannot be opened".into()))
}

pub fn state_get(app: &AppState, k: &str) -> R<Option<String>> {
    Ok(db(app)?
        .query_row("SELECT v FROM state WHERE k = ?", [k], |r| {
            r.get::<_, String>(0)
        })
        .optional()?)
}

pub fn state_set(app: &AppState, k: &str, v: &str) -> R<()> {
    db(app)?.execute(
        "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        [k, v],
    )?;
    Ok(())
}

/// The operator has accepted the control operator warning. What cannot be read counts as not.
pub fn acknowledged(app: &AppState) -> bool {
    state_get(app, "operator.ack")
        .ok()
        .flatten()
        .is_some_and(|v| !v.is_empty())
}

/// Refuse what transmits while the warning is not accepted, before anything else is looked at.
pub fn may_transmit(app: &AppState) -> R<()> {
    if !acknowledged(app) {
        return Err(Fail::Refused(
            "accept the operator warning first (Settings, Setup): nothing transmits before that"
                .into(),
        ));
    }
    if app.radio.stopping() {
        return Err(Fail::Refused("the server is stopping".into()));
    }
    if crate::owns::held(app, "radio") {
        return Err(Fail::Refused("the two servers disagree about which of them runs the radio, so nothing is transmitted".into()));
    }
    Ok(())
}

/// `activeRigId`.
pub fn active_rig(app: &AppState) -> R<Option<i64>> {
    let c = db(app)?;
    let id: Option<i64> = c
        .query_row(
            "SELECT id FROM rigs_rigs WHERE active = 1 ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    *lk(&app.radio.active) = id;
    Ok(id)
}

/// `target(log, id)`. A log that cannot be read now gives what was read last.
pub fn target(app: &AppState, id: i64) -> R<Option<Target>> {
    let read = db(app).and_then(|c| {
        c.query_row(
            "SELECT id, rigctld, max_power, control, model FROM rigs_rigs WHERE id = ?",
            [id],
            |r| {
                Ok(Target {
                    id: r.get(0)?,
                    address: r.get(1)?,
                    max_power: r.get(2)?,
                    control: r.get(3)?,
                    model: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(Fail::from)
    });
    match read {
        Ok(Some(t)) => {
            lk(&app.radio.targets).insert(id, t.clone());
            Ok(Some(t))
        }
        Ok(None) => {
            app.radio.forget(id);
            Ok(None)
        }
        Err(e) => app.radio.cached(id).map(Some).ok_or(e),
    }
}

/// A connection of its own to the rig's rigctld (`jobLink`): the shared watcher closing its client cannot cut a job's
/// commands in half.
pub struct JobLink {
    app: Arc<AppState>,
    rig: i64,
    client: Mutex<Option<Arc<RigClient>>>,
}

impl JobLink {
    pub fn new(app: &Arc<AppState>, rig: i64) -> JobLink {
        JobLink {
            app: app.clone(),
            rig,
            client: Mutex::new(None),
        }
    }

    pub fn link(&self) -> R<Arc<RigClient>> {
        let at = target(&self.app, self.rig)?.and_then(|t| t.rigctld());
        let Some((host, port)) = at else {
            return Err(RigErr::link("no rigctld address set for this rig").into());
        };
        let mut c = lk(&self.client);
        match &*c {
            Some(x) if x.host == host && x.port == port => Ok(x.clone()),
            _ => {
                if let Some(old) = c.take() {
                    old.close();
                }
                let n = Arc::new(RigClient::new(&host, port, timeout(&self.app)));
                *c = Some(n.clone());
                Ok(n)
            }
        }
    }

    pub fn close(&self) {
        if let Some(c) = lk(&self.client).take() {
            c.close();
        }
    }
}

/// `acquireRig`.
pub fn acquire(app: &Arc<AppState>, rig: i64, owner: &str) -> R<Lease> {
    let at = target(app, rig).ok().flatten().and_then(|t| t.rigctld());
    acquire_at(app, rig, at, owner)
}

/// [`acquire`] by the address already known: the log is not waited for.
pub(crate) fn acquire_at(
    app: &Arc<AppState>,
    rig: i64,
    at: Option<(String, u32)>,
    owner: &str,
) -> R<Lease> {
    let a = app.clone();
    app.radio
        .leases
        .acquire(rig, at, owner, Arc::new(move || clock_ms(&a)))
        .map_err(Fail::Busy)
}

/// The rig's command sequence lock (`withRigLock`).
pub fn rig_lock(app: &AppState, rig: i64) -> Arc<Fifo> {
    lk(&app.radio.rig_locks).entry(rig).or_default().clone()
}

/// A new connection that waits behind nothing: what stops a transmission goes this way.
pub fn fresh_link(app: &AppState, rig: i64) -> R<RigClient> {
    // the address last used first: the log may be busy
    let t = match app.radio.cached(rig) {
        Some(t) => t,
        None => target(app, rig)?.ok_or(Fail::Missing)?,
    };
    let (host, port) = t
        .rigctld()
        .ok_or_else(|| Fail::Rig(RigErr::link("no rigctld address set for this rig")))?;
    Ok(RigClient::new(&host, port, timeout(app)))
}

/// A thread for `f`, or here and now when no thread is to be had: what stops the radio is never skipped.
pub(crate) fn aside(
    name: &str,
    f: impl FnOnce() + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let f = Arc::new(Mutex::new(Some(f)));
    let theirs = f.clone();
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let f = lk(&theirs).take();
            if let Some(f) = f {
                f();
            }
        });
    match spawned {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::error!("{name}: no thread ({e}), so it is done here");
            let f = lk(&f).take();
            if let Some(f) = f {
                f();
            }
            None
        }
    }
}

/// What a halt started and may not have finished.
pub struct Halting {
    unkeys: Vec<Arc<Done>>,
    cw: Vec<Arc<Done>>,
    /// The tune jobs that were on the air.
    jobs: Vec<Arc<Done>>,
    /// A tune, a sweep or the tuner was at work (not only a carrier being switched off).
    tuning: bool,
    stopped: Arc<AtomicUsize>,
    bad: Arc<Mutex<Option<String>>>,
}

impl Halting {
    /// True when every unkey and CW stop has ended within `within`.
    pub fn wait(&self, within: Duration) -> bool {
        wait_all(self.unkeys.iter().chain(&self.cw), within)
    }

    /// What Halt's answer says about what this server itself had on the air (`hub.haltEnds`): whether it ended any CW
    /// or a tune, and what went wrong. Waits for the CW stops and the tunes' ends, `within` at most; whether the radio
    /// confirmed those is [`unconfirmed`], asked afterwards.
    pub fn ended(&self, within: Duration) -> (bool, Option<String>) {
        wait_all(self.cw.iter().chain(&self.unkeys).chain(&self.jobs), within);
        (
            self.tuning || self.stopped.load(Ordering::SeqCst) > 0,
            lk(&self.bad).clone(),
        )
    }
}

fn wait_all<'a>(mut done: impl Iterator<Item = &'a Arc<Done>>, within: Duration) -> bool {
    let end = Instant::now() + within;
    done.all(|d| d.wait(end.saturating_duration_since(Instant::now())))
}

/// `other` beside `this` where there is a thread for it, else after it: neither is ever skipped.
pub(crate) fn beside<T>(other: impl FnOnce() + Send, this: impl FnOnce() -> T) -> T {
    let other = Mutex::new(Some(other));
    let run = || {
        let f = lk(&other).take();
        if let Some(f) = f {
            f();
        }
    };
    std::thread::scope(|s| {
        let spawned = std::thread::Builder::new().spawn_scoped(s, run).is_ok();
        let out = this();
        if !spawned {
            run();
        }
        out
    })
}

/// Halt, as far as this half keys anything: nothing asked before it is keyed after it, tune carriers come off and CW
/// stops on every radio that was sent any. Each on a thread and a connection of its own, all started at once, and none
/// waited for: it does not hold its caller. Waits for no lease, no queue and no job.
///
/// The hub's `haltAll` stops WSJT-X first and then calls this; for "Stop auto TX" it calls [`halt_auto_only`] instead.
pub fn halt(app: &Arc<AppState>) -> Halting {
    app.radio.gate.halt();
    let mut out = Halting {
        tuning: app.radio.tune.going(),
        jobs: rig_tune_jobs::running_done(app),
        unkeys: rig_tune_jobs::unkey_all(app),
        cw: vec![],
        stopped: Arc::default(),
        bad: Arc::default(),
    };
    // the hub is asked only now, and not by the caller's thread: nothing here may wait for it
    let calls: Arc<(Done, Mutex<Option<u64>>)> = Arc::default();
    if let Some(h) = app.radio.hub() {
        let calls = calls.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            *lk(&calls.1) = Some(h.calls());
            calls.0.set();
        });
        if let Err(e) = spawned {
            tracing::error!("halt-calls: no thread ({e})");
        }
    }
    // every radio known to have been sent CW, at once
    let known = rig_set::unstopped(app);
    let stop = {
        let (app, calls) = (app.clone(), calls.clone());
        let (stopped, bad) = (out.stopped.clone(), out.bad.clone());
        move |rig: i64| {
            let d = Arc::new(Done::default());
            let (a, finished) = (app.clone(), rig_tune_jobs::Finished(d.clone()));
            let (stopped, bad, calls) = (stopped.clone(), bad.clone(), calls.clone());
            let spawned = std::thread::Builder::new()
                .name("halt-morse".into())
                .spawn(move || {
                    let _finished = finished;
                    let stale = rig_set::take_old(&a, rig);
                    let listed = rig_set::unstopped(&a).contains(&rig);
                    let quietly = || {
                        if !stale.is_empty() {
                            rig_set::stop_stale(&a, rig, &stale);
                            rig_set::save_keyers_later(&a);
                        }
                    };
                    if !stale.is_empty() && !listed {
                        return quietly();
                    }
                    // (a hub that cannot be asked holds no unkey back)
                    let no_newer_call = || {
                        calls.0.wait(Duration::from_secs(2));
                        let then = *lk(&calls.1);
                        then.is_none_or(|n| a.radio.hub().is_none_or(|h| h.calls() == n))
                    };
                    // an address long over is stopped beside the live ones, and says nothing
                    match beside(quietly, || rig_set::stop_morse_if(&a, rig, &no_newer_call)) {
                        Ok(()) => {
                            stopped.fetch_add(1, Ordering::SeqCst);
                        }
                        Err(e) => {
                            let text = rig_set::not_stopped(&e.message());
                            tracing::error!("halt, rig {rig}: {text}");
                            if let Some(h) = a.radio.hub() {
                                h.note(&text, Some("bad"));
                            }
                            *lk(&bad) = Some(text);
                        }
                    }
                });
            if let Err(e) = spawned {
                // (the closure is dropped unrun, which sets the flag: the stop goes out here, waited for by nobody)
                tracing::error!(
                    "halt, rig {rig}: no thread ({e}), so the stop is sent and not waited for"
                );
                rig_set::stop_unheard(&app, rig);
            }
            d
        }
    };
    out.cw.extend(known.iter().map(|rig| stop(*rig)));
    // right after a start the list in the log may not have been read yet: read it on the side, and stop those too
    if !app.radio.keyers.try_lock().is_ok_and(|read| *read) {
        let d = Arc::new(Done::default());
        let (a, finished) = (app.clone(), rig_tune_jobs::Finished(d.clone()));
        aside("halt-keyers", move || {
            let _finished = finished;
            rig_set::load_keyers(&a);
            let more: Vec<Arc<Done>> = rig_set::unstopped(&a)
                .into_iter()
                .filter(|rig| !known.contains(rig))
                .map(&stop)
                .collect();
            wait_all(more.iter(), Duration::from_secs(30));
        });
        out.cw.push(d);
    }
    out
}

/// Is there a transmission of this server's own that no radio has confirmed is off (`hub.mayBeKeyed`)? A tune or tuner
/// carrier, one being switched off, an SSTV picture that has not said [`rig_tune_jobs::keying_over`], or CW whose stop
/// the radio did not take. A Halt's answer with no WSJT-X linked, and the one about a picture, ask this after the
/// picture and [`Halting::ended`] have been waited for, and then say: "The radio did not confirm that it stopped, and
/// it may still be transmitting. Switch it off at the radio. The site keeps trying to stop it."
pub fn unconfirmed(app: &AppState) -> bool {
    !app.radio.tune.stuck().is_empty()
        || app.radio.tune.late_unheard()
        || (app.radio.tune.others().into_iter()).any(|r| !sstv_send::only_waits_for_app(app, r))
        || !rig_tune_jobs::running_done(app).is_empty()
        || lk(&app.radio.morse)
            .values()
            .any(|m| m.refused && m.unstopped.iter().any(|a| !rig_set::old_at(app, m, a)))
}

/// "Stop auto TX": what is on the air (CW, a tune) may finish; only a pending auto-tune is dropped.
pub fn halt_auto_only(app: &AppState) {
    app.radio.tune.cancel_auto();
}

/// The jobs that key a transmitter, by the name their lease has.
const KEYING: [&str; 5] = [
    "the tune carrier",
    "the tuner",
    "switching a tune carrier off",
    "switching a picture off",
    "the SSTV sender",
];

/// A job that keys a radio, and unkeys it, itself has one now.
pub(crate) fn keying_job(app: &AppState) -> Option<String> {
    if !app.radio.tune.stuck().is_empty() {
        return Some("the tune carrier".into());
    }
    app.radio
        .leases
        .holders()
        .into_iter()
        .find(|h| KEYING.contains(&h.as_str()))
}

/// A job that keys a radio itself has this one, by rig or by the address it is reached at.
pub(crate) fn keying_on(app: &AppState, rig: i64, at: &(String, u32)) -> bool {
    app.radio.tune.stuck_on(rig, at)
        || app.radio.tune.others().contains(&rig)
        || app
            .radio
            .holder(rig)
            .is_some_and(|h| KEYING.contains(&h.as_str()))
}

/// Which of our own jobs holds a radio that it keys, if any.
pub fn keying(app: &AppState) -> Option<String> {
    if lk(&app.radio.morse).values().any(|m| m.busy) {
        return Some("a morse send".into());
    }
    keying_job(app)
}

/// What runs from the start (`start` of the TypeScript features).
pub fn start(app: &Arc<AppState>) {
    // CW the last run sent and never stopped: Halt stops it
    rig_set::load_keyers(app);
    // the last run died in the middle of a tune: its carrier may still be on
    rig_tune_jobs::resume_unkeying(app);
    rig_noise::start(app);
    // before the link hears anything: a restart with SSTV on keeps WSJT-X held
    sstv::start(app);
    if let Some(h) = app.radio.wsjtx() {
        h.start();
    }
}

/// The server is stopping: everything keyed is unkeyed first, then the jobs put the radio back, for at most `wait`.
pub fn shutdown(app: &Arc<AppState>, wait: Duration) {
    let end = Instant::now() + wait;
    app.radio.stopping.store(true, Ordering::SeqCst);
    // a picture going out ends first, and the radio is seen to receive
    sstv_send::shutdown(app, wait.min(Duration::from_secs(4)));
    let halting = halt(app);
    rig_tune_jobs::wait_tunes(app, end.min(Instant::now() + Duration::from_secs(4)));
    let scan = lk(&app.radio.scan).clone();
    let noise = lk(&app.radio.noise).clone();
    let track = lk(&app.radio.track).clone();
    if let Some(s) = &scan {
        s.ask_stop();
    }
    if let Some(s) = &noise {
        s.ask_stop(app);
    }
    if let Some(s) = &track {
        s.ask_stop();
    }
    let left = || end.saturating_duration_since(Instant::now());
    if let Some(s) = scan {
        s.wait(left());
    }
    if let Some(s) = noise {
        s.wait(left());
    }
    if let Some(s) = track {
        s.wait(left());
    }
    // memory jobs put the VFO back by themselves
    while Instant::now() < end && rig_memjob::any_running(app) {
        std::thread::sleep(Duration::from_millis(20));
    }
    halting.wait(left());
    rig_watch::stop_all(app);
    if let Some(h) = app.radio.wsjtx() {
        h.stop_link_by(end);
    }
}

/// A flag a waiter can block on.
#[derive(Default)]
pub struct Done {
    done: Mutex<bool>,
    cv: std::sync::Condvar,
}

impl Done {
    pub fn set(&self) {
        *lk(&self.done) = true;
        self.cv.notify_all();
    }

    pub fn is_set(&self) -> bool {
        *lk(&self.done)
    }

    pub fn wait(&self, within: Duration) -> bool {
        let g = lk(&self.done);
        let (g, _) = self
            .cv
            .wait_timeout_while(g, within, |d| !*d)
            .unwrap_or_else(|e| e.into_inner());
        *g
    }
}

/// A column as node:sqlite hands it to JavaScript.
pub(crate) fn column(v: rusqlite::types::ValueRef<'_>) -> serde_json::Value {
    use rusqlite::types::ValueRef as V;
    match v {
        V::Integer(n) => serde_json::json!(n),
        V::Real(n) => serde_json::json!(n),
        V::Text(t) => serde_json::Value::String(String::from_utf8_lossy(t).into_owned()),
        V::Null | V::Blob(_) => serde_json::Value::Null,
    }
}
