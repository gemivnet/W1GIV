//! The unit `radio` (`W1GIV_RUST_OWNS`), its "rigs" half: everything that sends commands to a radio over rigctld, plus
//! the NanoVNA measuring. The ports of `src/features/rigs/` (the client, the lease, the watchers, set and read, morse,
//! memory channels), `tune.ts`, `scanner.ts`, `noise.ts`, `noiseaudio.ts`, `doppler.ts`, `radio-memories.ts` and
//! `vna/`. Rules every part keeps: rust/PLAN.md, "The radio unit".
//!
//! What the WSJT-X side knows comes through [`Hub`]. The hub is not written yet, so the server refuses to start with
//! this unit (`lib.rs`); tests give [`Radio::provide_hub`] a stand-in.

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

use crate::state::AppState;
use rig_client::{RigClient, RigErr};
use rig_lease::{Fifo, Gate, Lease, Leases, lk};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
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
pub trait Hub: Send + Sync {
    /// Why transmitting is held now (the analyzer, SSTV, a job with the radio), or None. `for_wsjtx` false leaves out
    /// the holds that keep only WSJT-X quiet.
    fn held_reason(&self, for_wsjtx: bool) -> Option<String>;
    /// Stop WSJT-X before the dial of `rig` moves (nothing to do for a rig that is not the active one), and wait until
    /// it says Enable Tx is off. Err with who is still transmitting when it does not.
    fn quiet(&self, rig: i64) -> Result<(), String>;
    /// The operator asked for a power himself.
    fn power_set(&self, rig: i64);
    fn status(&self) -> Option<WsjtxStatus>;
    /// Whether any WSJT-X instance says it is transmitting.
    fn transmitting(&self) -> bool;
    /// Turn auto transmit off on every instance that has it on (before a tune carrier or the tuner).
    fn halt_auto(&self);
    /// Hold transmitting for `ms` (the analyzer is measuring), and let go again.
    fn hold_tx(&self, reason: &str, ms: u64);
    fn release_tx(&self);
    /// Say something on the Digital page.
    fn note(&self, text: &str, level: Option<&str>);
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
    pub(crate) power_ask: Mutex<HashMap<i64, u64>>,
    hub: Mutex<Option<Arc<dyn Hub>>>,
    pub(crate) stopping: AtomicBool,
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

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub fn holder(&self, rig: i64) -> Option<String> {
        self.leases.holder(rig)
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

/// Refuse what transmits while the warning is not accepted (the TypeScript server leaves this to the page).
pub fn may_transmit(app: &AppState) -> R<()> {
    if app.radio.stopping() {
        return Err(Fail::Refused("the server is stopping".into()));
    }
    if crate::owns::held(app, "radio") {
        return Err(Fail::Refused("the two servers disagree about which of them runs the radio, so nothing is transmitted".into()));
    }
    if !acknowledged(app) {
        return Err(Fail::Refused(
            "accept the control operator notice on the setup page before transmitting".into(),
        ));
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
    let a = app.clone();
    app.radio
        .leases
        .acquire(rig, owner, Arc::new(move || clock_ms(&a)))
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

/// Halt, as far as this half keys anything: nothing asked before it is keyed after it, morse stops and tune carriers
/// come off. Waits for no lease, no queue and no job. The hub's `haltAll` calls it.
pub fn halt(app: &Arc<AppState>) {
    app.radio.gate.halt();
    let morse: Vec<i64> = lk(&app.radio.morse)
        .iter()
        .filter(|(_, m)| m.recent())
        .map(|(i, _)| *i)
        .collect();
    let mut threads = vec![];
    for rig in morse {
        let a = app.clone();
        threads.push(std::thread::spawn(move || {
            if let Err(e) = rig_set::stop_morse(&a, rig) {
                tracing::error!(
                    "halt: the morse on rig {rig} could not be stopped: {}",
                    e.message()
                );
            }
        }));
    }
    let a = app.clone();
    threads.push(std::thread::spawn(move || {
        rig_tune_jobs::stop_tunes(&a, Duration::from_millis(100))
    }));
    for t in threads {
        let _ = t.join();
    }
}

/// What runs from the start (`start` of the TypeScript features).
pub fn start(app: &Arc<AppState>) {
    // the last run died in the middle of a tune: its carrier may still be on
    rig_tune_jobs::resume_unkeying(app);
    rig_noise::start(app);
}

/// The server is stopping: everything keyed is unkeyed first, then the jobs put the radio back, for at most `wait`.
pub fn shutdown(app: &Arc<AppState>, wait: Duration) {
    let end = Instant::now() + wait;
    app.radio.stopping.store(true, Ordering::SeqCst);
    halt(app);
    rig_tune_jobs::stop_tunes(app, wait.min(Duration::from_secs(4)));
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
    rig_watch::stop_all(app);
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
