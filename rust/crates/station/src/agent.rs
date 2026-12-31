//! The station app's jobs. Each is a step that returns how long until it runs again, so the tests can drive them one
//! step at a time against a fake computer and a fake server. Behaviour kept from the scripts this replaces
//! (station/windows/legacy/), each rule there learned on the air:
//!   radio watch   radio connected (its serial port and sound card, two polls in a row): rigctld, WSJT-X, drive and
//!                 noise start; radio gone: drive and noise stop first, then WSJT-X is closed (so it saves its settings,
//!                 forced after 20 s), then rigctld. Nothing restarts while the radio is off.
//!   rigctld       every 30 s: 'ok' clears the trouble, 'radio' (connected, the radio does not answer) waits and
//!                 restarts nothing, 'dead' twice in a row restarts rigctld with a backoff of 30 s doubling to 10 min.
//!                 When the radio answers again WSJT-X is restarted once (at most every 2 min) to clear its rig errors.
//!   drive         the radio sound card's playback level as the server says (ALC); Hold Tx Freq, the Tx frequency
//!                 box and Enable Tx pressed only when the server asks; Restart radio and Start WSJT-X from the site.
//!                 WSJT-X that quits by itself is not started again (it may have been closed on purpose): the job
//!                 says so within 30 s and the site offers Start WSJT-X.
//!   noise         the receive audio, every block, to the Noise page. Receive only.
//!   sstv          the receive audio at 12 kHz to the server while it decodes SSTV; and an SSTV picture the operator
//!                 sent from the site: the app keys the radio over rigctld, plays the WAV into the radio's sound card at
//!                 WSJT-X's own output level, and unkeys at the end, on a stop from the server, or after 10 s without
//!                 the server (never waiting for anything else). One picture at a time.
//!   vna           the NanoVNA's shell commands from the server, port open only while there is work.
//!   civ           a CI-V bus (CT-17) with several old Icoms: each served as its own rigctld port (civ.rs), receive and
//!                 memory control only (nothing on it can transmit). A radio not used for a minute is asked its frequency,
//!                 so the page can say whether it answers.
//!   update        to the server's version, only when the server says the station is idle; never while transmitting.
//!   link          the server out of reach for over 60 s while WSJT-X runs: Halt Tx pressed once. Nothing else stops a
//!                 transmission when the operator's control link (the web page, through the server) is gone; 47 CFR
//!                 97.213(b) asks for no more than 3 minutes. Nothing is started again when the server comes back.
use crate::LockExt;
use crate::civ::{BoxFut, CivBus, CivRadio, RadioServer, serve_radio};
use crate::client::{ANSWER, PROGRAM, read, too_large};
use crate::client::{Body, Client, status_of};
use crate::guard::{Guard, HIDDEN, RigAddr, addr_in_cmd, pick_addr, read_hidden};
use crate::ini::{WsjtxWants, edit_ini, ini_value, wanted_settings};
use crate::js_round;
use crate::log::{log, log_change};
use crate::platform::{Devices, Platform, VnaCommand};
use crate::release_key::{RELEASE_PUBLIC_KEY, release_signed};
use crate::rigctl::{
    RigHealth, RigModel, parse_models, power_on, rig_health_at, rig_query_host, sync_radio_clock,
};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::oneshot;

/// WSJT-X.ini as text: a missing file is empty, any other failure is an error (it is never written over then), and a
/// byte that is not UTF-8 becomes U+FFFD as Node's decoder does, so every other line is kept.
pub fn read_ini(path: &Path) -> Result<String> {
    match std::fs::read(path) {
        Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(anyhow::anyhow!("could not read {}: {e}", path.display())),
    }
}

/// No receive audio block for this long, with the sound card open: it stopped sending.
pub const AUDIO_DEAD_MS: i64 = 45_000;
pub const REPO: &str = "gemivnet/W1GIV";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RadioConfig {
    #[serde(default)]
    pub model: u64,
    #[serde(default)]
    pub port: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baud: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub civ: Option<String>,
    #[serde(
        default,
        rename = "rigctldPort",
        skip_serializing_if = "Option::is_none"
    )]
    pub rigctld_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CivRadioConfig {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default)]
    pub tcp: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CivConfig {
    #[serde(default)]
    pub port: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baud: Option<u32>,
    #[serde(default)]
    pub radios: Vec<CivRadioConfig>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WsjtxConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manage: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JobsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vna: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio: Option<RadioConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub civ: Option<CivConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsjtx: Option<WsjtxConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<JobsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp: Option<Value>,
    #[serde(
        default,
        rename = "autoUpdate",
        skip_serializing_if = "Option::is_none"
    )]
    pub auto_update: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VersionRef {
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IdleAnswer {
    #[serde(default)]
    pub idle: bool,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StationInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callsign: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UdpInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HelloAnswer {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub config: StationConfig,
    #[serde(default)]
    pub server: VersionRef,
    #[serde(default)]
    pub update: Option<VersionRef>,
    #[serde(default)]
    pub idle: IdleAnswer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<StationInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp: Option<UdpInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobState {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SstvState {
    Playing,
    Done,
    Stopped,
    Error,
}

impl SstvState {
    fn word(self) -> &'static str {
        match self {
            SstvState::Playing => "playing",
            SstvState::Done => "done",
            SstvState::Stopped => "stopped",
            SstvState::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Sstv {
    pub id: i64,
    pub state: SstvState,
    pub error: Option<String>,
    pub started_at: i64,
    pub seconds: f64,
    pub path: PathBuf,
}

pub struct CivEntry {
    pub radio: Arc<CivRadio>,
    pub tcp: u16,
    pub server: Option<RadioServer>,
    pub listening: Option<String>,
}

struct RigChild {
    generation: u64,
    kill: Option<oneshot::Sender<()>>,
}

/// Everything the jobs share. Public so a test can set the situation a job starts from.
pub struct State {
    pub config: StationConfig,
    pub hello: Option<HelloAnswer>,
    pub jobs: BTreeMap<String, JobState>,
    pub problems: Vec<String>,
    pub devices: Option<Devices>,
    pub models: Option<Vec<RigModel>>,
    pub wsjtx_exe: Option<String>,
    pub wsjtx_version: Option<String>,
    pub rigctld_exe: Option<String>,
    /// The station (rigctld, WSJT-X, drive, noise) is meant to run: the radio is connected, or WSJT-X is not managed here.
    pub station_on: bool,
    // radio watch
    seen: Option<bool>,
    /// Why the radio last counted as gone, for the log and the site.
    pub gone_why: Option<String>,
    seen_count: u32,
    pub radio_present: bool,
    // rigctld
    rig_child: Option<RigChild>,
    rig_gen: u64,
    /// The guarded rigctld's address; None when the one on the station's port is itself rigctld (none of ours guarded).
    pub hidden: Option<RigAddr>,
    /// The rigctld that runs is one an older version started: open to the network and to any web page here.
    open_rigctld: bool,
    guard_problem: Option<String>,
    pub rig_wanted: bool,
    pub rig_bad: u32,
    pub rig_backoff: i64,
    pub radio_down: bool,
    pub need_wsjtx: bool,
    settings_tried: String,
    pub next_rig: i64,
    pub next_clock: i64,
    pub last_wsjtx_restart: i64,
    next_wsjtx_check: i64,
    /// WSJT-X was running at the last look: its going is noticed.
    pub wsjtx_seen: bool,
    pub rig_state: Option<&'static str>,
    // drive
    hold: Option<bool>,
    next_hold: i64,
    // noise
    pub noise_started: bool,
    next_noise_start: i64,
    // audio: when the last block came (0: not listening), the sound card restarts of the last hour
    audio_at: i64,
    card_restarts: Vec<i64>,
    next_card_try: i64,
    /// The sound card is being restarted: its going away is not the radio going away.
    pub recovering: bool,
    /// After a sound card restart, until audio comes again: how long it had been silent.
    card_wait: Option<i64>,
    // sstv
    pub sstv_listen: bool,
    pub sstv: Option<Sstv>,
    /// Set by sstv_abort: a picture still being fetched or keyed when the app stops never goes out.
    pub sstv_stopping: bool,
    /// An sstv_start is under way (it may be inside its T 1): sstv_abort waits for it, then unkeys once more.
    pub sstv_starting: bool,
    /// The radio may be keyed with nobody left to unkey it. THE RULE: set only for our own 'T 1', and when what keyed
    /// is taken away (WSJT-X closed, killed or gone) or its way to the radio is (rigctld stopped, hung or gone). While
    /// it is set, [`Agent::unkey_step`] repeats 'T 0' (never during a picture) and the app starts no WSJT-X: so the
    /// repeated 'T 0' never cuts a transmission of a WSJT-X running normally. It clears when 't' reads receive, or when
    /// the radio takes 'T 0' but cannot say what it does (then a problem is shown).
    pub may_be_keyed: bool,
    /// A 'T 1' is under way.
    pub keying: bool,
    /// rigctld or the station is being stopped: nothing new keys.
    pub rig_stopping: u32,
    /// How often in a row the radio took 'T 0' and then answered 't' with an error.
    pub ptt_unreadable: u32,
    /// Shown as a problem until the radio reads receive again.
    pub ptt_unknown: bool,
    /// WSJT-X is to be started once the radio is back on receive.
    pub wsjtx_deferred: bool,
    /// The station's start could not see whether WSJT-X runs: the first look that works and finds none starts it.
    pub wsjtx_owed: bool,
    /// WSJT-X was about to be started once: before the first start nobody knows what an app before this one left.
    started_once: bool,
    /// How often the radio has refused 'T 0' while it could not be shown to be on receive, and Hamlib's code for it.
    pub unkey_refused: u32,
    refused_code: i32,
    /// What the last 't' said was "transmitting".
    said_keyed: bool,
    /// The app is stopping: nothing new is started, pressed or keyed.
    pub quitting: bool,
    /// The rigctld port an app before this one left keyed (read at start).
    keyed_port: Option<u16>,
    /// A rigctld is up only to take a key off (the station is stopped).
    reviving: bool,
    next_revive: i64,
    sstv_ok: i64,
    // vna
    vna_last_use: i64,
    vna_open: bool,
    vna_err: Option<String>,
    // civ
    civ_key: String,
    civ_port: Option<String>,
    pub civ_radios: Vec<CivEntry>,
    // update
    pub update_state: JobState,
    /// Why the newest version is not installed yet, shown among the problems.
    update_problem: Option<String>,
    full_report_at: i64,
    // link
    pub last_server_ok: i64,
    halted_for_outage: bool,
    /// The key SHA256SUMS must be signed with (tests swap it).
    pub release_key: String,
}

/// JavaScript's way of printing a number.
fn num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

fn err_text(e: &anyhow::Error) -> String {
    e.to_string()
}

#[derive(Deserialize, Default)]
struct AudioReply {
    volume: Option<f64>,
    #[serde(rename = "pollMs")]
    poll_ms: Option<f64>,
    #[serde(rename = "tickHold")]
    tick_hold: Option<bool>,
    #[serde(rename = "txDf")]
    tx_df: Option<f64>,
    #[serde(rename = "enableTx")]
    enable_tx: Option<bool>,
    #[serde(rename = "restartRig")]
    restart_rig: Option<bool>,
    #[serde(rename = "restartWsjtx")]
    restart_wsjtx: Option<bool>,
    #[serde(rename = "startWsjtx")]
    start_wsjtx: Option<bool>,
}

#[derive(Deserialize, Default)]
struct SstvJob {
    id: i64,
    #[serde(default)]
    seconds: f64,
}

#[derive(Deserialize, Default)]
struct SstvReply {
    listen: Option<bool>,
    job: Option<SstvJob>,
    cancel: Option<i64>,
    #[serde(rename = "pollMs")]
    poll_ms: Option<f64>,
}

#[derive(Deserialize, Default)]
struct PollReply {
    #[serde(rename = "pollMs")]
    poll_ms: Option<f64>,
}

#[derive(Deserialize)]
struct VnaJob {
    id: i64,
    #[serde(default)]
    commands: Vec<VnaCommand>,
}

#[derive(Deserialize, Default)]
struct VnaReply {
    job: Option<VnaJob>,
}

fn is_release(v: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9_.]+)?$").unwrap())
        .is_match(v)
}

pub struct Agent {
    pub guard: Guard,
    /// The pipe to the unkey watch.
    pub beat: Arc<crate::watch::Beat>,
    /// Where the next rigctld listens, when a test chooses it.
    pub pick_rig_addr: Mutex<Option<RigAddr>>,
    /// Run once, when the guard first listens.
    guard_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    pub p: Arc<dyn Platform>,
    pub client: Client,
    pub version: String,
    pub home: PathBuf,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    me: Weak<Agent>,
    /// Tests turn the waits between steps of one job off (the waits for a radio to settle).
    pub no_sleep: AtomicBool,
    /// The waits around PTT, shorter in tests: past rigctld's memory of a command, and watching for a late key.
    pub rig_settle_ms: AtomicU64,
    pub late_watch_ms: AtomicU64,
    /// Never update: from W1GIV_STATION_NO_UPDATE at start; a test sets it on its own agent.
    pub no_update: AtomicBool,
    pub st: Mutex<State>,
}

impl Agent {
    pub fn new(p: Arc<dyn Platform>, client: Client, version: &str, home: &Path) -> Arc<Agent> {
        Agent::with_clock(p, client, version, home, Arc::new(crate::noise::now_ms))
    }

    pub fn with_clock(
        p: Arc<dyn Platform>,
        client: Client,
        version: &str,
        home: &Path,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Arc<Agent> {
        let t = now();
        let keyed_port: Option<u16> = std::fs::read_to_string(home.join(KEYED))
            .ok()
            .and_then(|s| s.trim().parse().ok());
        Arc::new_cyclic(|me| Agent {
            p,
            client,
            version: version.to_string(),
            home: home.to_path_buf(),
            now,
            me: me.clone(),
            guard: {
                let me = me.clone();
                let target = move || me.upgrade().and_then(|a| a.st().hidden.clone());
                Guard::new(Arc::new(target), "0.0.0.0")
            },
            pick_rig_addr: Mutex::new(None),
            guard_hook: Mutex::new(None),
            beat: Arc::default(),
            no_sleep: AtomicBool::new(false),
            rig_settle_ms: AtomicU64::new(600),
            late_watch_ms: AtomicU64::new(5000),
            no_update: AtomicBool::new(
                std::env::var("W1GIV_STATION_NO_UPDATE").is_ok_and(|v| !v.is_empty() && v != "0"),
            ),
            st: Mutex::new(State {
                config: saved_config(home),
                hello: None,
                jobs: BTreeMap::new(),
                problems: vec![],
                devices: None,
                models: None,
                wsjtx_exe: None,
                wsjtx_version: None,
                rigctld_exe: None,
                station_on: false,
                seen: None,
                gone_why: None,
                seen_count: 0,
                radio_present: false,
                rig_child: None,
                rig_gen: 0,
                hidden: read_hidden(home),
                open_rigctld: false,
                guard_problem: None,
                rig_wanted: false,
                rig_bad: 0,
                rig_backoff: 30_000,
                radio_down: false,
                need_wsjtx: false,
                settings_tried: String::new(),
                next_rig: 0,
                next_clock: 0,
                last_wsjtx_restart: 0,
                next_wsjtx_check: 0,
                wsjtx_seen: false,
                rig_state: None,
                hold: None,
                next_hold: 0,
                noise_started: false,
                next_noise_start: 0,
                audio_at: 0,
                card_restarts: vec![],
                next_card_try: 0,
                recovering: false,
                card_wait: None,
                sstv_listen: false,
                sstv: None,
                sstv_stopping: false,
                sstv_starting: false,
                may_be_keyed: keyed_port.is_some(),
                started_once: false,
                unkey_refused: 0,
                refused_code: 0,
                said_keyed: false,
                quitting: false,
                keyed_port,
                reviving: false,
                next_revive: 0,
                keying: false,
                rig_stopping: 0,
                ptt_unreadable: 0,
                ptt_unknown: false,
                wsjtx_deferred: false,
                wsjtx_owed: false,
                sstv_ok: 0,
                vna_last_use: 0,
                vna_open: false,
                vna_err: None,
                civ_key: "null".into(),
                civ_port: None,
                civ_radios: vec![],
                update_state: JobState {
                    state: "current".into(),
                    detail: None,
                },
                update_problem: None,
                full_report_at: 0,
                last_server_ok: t,
                halted_for_outage: false,
                release_key: RELEASE_PUBLIC_KEY.to_string(),
            }),
        })
    }

    pub fn st(&self) -> MutexGuard<'_, State> {
        // a panic in one job must not stop the others: above all the link's Halt and the SSTV unkey
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn now(&self) -> i64 {
        (self.now)()
    }

    async fn sleep(&self, ms: u64) {
        if !self.no_sleep.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
    }

    fn server_ok(&self) {
        let was = {
            let mut s = self.st();
            let was = s.halted_for_outage;
            s.last_server_ok = self.now();
            s.halted_for_outage = false;
            was
        };
        crate::log::forget("link.halt");
        if was {
            log(
                "link",
                "the server answers again (Enable Tx stays off until the operator turns it on)",
            );
        }
    }

    // ── what the app reports ────────────────────────────────────────────────────────────────────────────────────
    fn manage(&self) -> bool {
        self.st().config.wsjtx.as_ref().and_then(|w| w.manage) != Some(false)
    }
    /// How many rigctld this app has started (a simulated computer lists each as it does).
    pub fn rig_generation(&self) -> u64 {
        self.st().rig_gen
    }

    pub fn rig_port(&self) -> u16 {
        port_of(&self.st())
    }

    /// Where this app itself reaches rigctld: never through its own guard.
    fn rig_at(&self) -> RigAddr {
        let s = self.st();
        let manage = s.config.wsjtx.as_ref().and_then(|w| w.manage) != Some(false);
        match &s.hidden {
            Some(a) if manage => a.clone(),
            _ => RigAddr {
                host: "127.0.0.1".into(),
                port: port_of(&s),
            },
        }
    }

    async fn rig(
        &self,
        lines: &[&str],
        done: impl Fn(&str) -> bool,
        timeout_ms: u64,
    ) -> Result<String> {
        let at = self.rig_at();
        rig_query_host(&at.host, at.port, lines, done, timeout_ms).await
    }

    fn set_hidden(&self, a: Option<RigAddr>) {
        let mut s = self.st();
        // (on the station's own port there is nothing in front of it to hide behind)
        let a = a.filter(|a| a.port != port_of(&s));
        if a == s.hidden {
            return;
        }
        let file = self.home.join(HIDDEN);
        let kept = match &a {
            Some(a) => std::fs::write(file, json!(a).to_string()),
            None => match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        s.hidden = a;
        if let Err(e) = kept {
            log_change(
                "rigctld.hidden",
                &format!("could not keep where rigctld listens: {e}"),
            );
        }
    }

    /// Once the guard listens, the unkey watch runs beside this app (`exe`, the program it is a copy of) and is beaten
    /// to from this runtime for as long as the guard takes connections and the app's state can be had.
    pub fn watched_by(self: &Arc<Self>, exe: std::path::PathBuf) {
        let (a, home) = (self.clone(), self.home.clone());
        self.on_guard_up(move || {
            let b = a.clone();
            let alive = move || {
                drop(b.st());
                b.guard.alive()
            };
            tokio::spawn(crate::watch::keep_watch(exe, home, alive, a.beat.clone()));
        });
    }

    /// Run `f` once, when the guard first listens.
    pub fn on_guard_up(&self, f: impl FnOnce() + Send + 'static) {
        *self.guard_hook.locked() = Some(Box::new(f));
    }

    /// The guard on the station's port while a hidden rigctld is this app's to serve.
    pub async fn guard_up(&self) {
        let port = {
            let manage = self.manage();
            let mut s = self.st();
            // (closed while the sound card is restarted: see sound_card_dead)
            if !manage || s.hidden.is_none() || s.recovering {
                self.guard.close();
                s.guard_problem = None;
                return;
            }
            port_of(&s)
        };
        match self.guard.listen(port).await {
            // a sound card restart that began while it opened closes it again
            Ok(()) if self.st().recovering => self.guard.close(),
            Ok(()) => {
                self.st().guard_problem = None;
                crate::log::forget("guard");
                let hook = self.guard_hook.locked().take();
                if let Some(f) = hook {
                    f();
                }
            }
            Err(e) => {
                self.st().guard_problem = Some(format!(
                    "The station app could not listen on port {port}, so WSJT-X and the server cannot reach the radio. Close the program that holds the port."
                ));
                log_change("guard", &format!("could not listen on port {port}: {e}"));
            }
        }
    }

    /// An older version's rigctld gives way to a guarded one, but only while nothing is on the air.
    pub async fn replace_open_rigctld(&self, idle: bool) -> Result<()> {
        let ready = {
            let s = self.st();
            s.open_rigctld
                && s.station_on
                && s.rigctld_exe.is_some()
                && !s.may_be_keyed
                && !s.quitting
        };
        if !idle || !ready || !self.manage() || !self.has_rig() || self.picture_active() {
            return Ok(());
        }
        // WSJT-X is started again in this same step, on this answer's word that the station is idle: not while a
        // restart would be put off
        if self.restart_put_off() {
            return Ok(());
        }
        // (only a plain "on receive" will do)
        let ptt = self.rig(&["t"], |x| x.contains('\n'), 3000).await;
        if !ptt.is_ok_and(|t| t.trim().split('\n').next().unwrap_or("").trim() == "0") {
            return Ok(());
        }
        let running = self.st().wsjtx_exe.is_some()
            && self
                .p
                .processes(self.p.wsjtx_image())
                .await
                .is_ok_and(|v| !v.is_empty());
        log(
            "rigctld",
            "the rigctld of an older version is replaced by a guarded one",
        );
        let old = self.rigctld_pids().await;
        self.stop_rigctld().await;
        // the old one still holds the port until it is gone, and would be taken for the new one: 5 s for that
        self.gone(&old, Duration::from_secs(5)).await;
        self.st().open_rigctld = false;
        self.start_rigctld().await?;
        if running {
            self.restart_wsjtx("its radio link was replaced", false)
                .await?;
        }
        Ok(())
    }

    /// Wait until none of these rigctld processes is listed any more, `limit` of clock time at most.
    async fn gone(&self, pids: &[u32], limit: Duration) {
        let end = tokio::time::Instant::now() + limit;
        let look = async {
            loop {
                let mut listed = false;
                for image in self.p.rigctld_images() {
                    let all = self.p.processes(image).await;
                    listed |= all.map_or(true, |v| v.iter().any(|x| pids.contains(&x.pid)));
                }
                if !listed || tokio::time::Instant::now() >= end {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        let _ = tokio::time::timeout_at(end, look).await;
    }

    /// WSJT-X and rigctld are run by hand now: a guarded rigctld of this app's could not be reached any more, and holds
    /// the radio's port. It goes, after the key, and its address is forgotten.
    pub async fn drop_hidden(&self) {
        self.guard.close();
        self.st().guard_problem = None;
        let Some(hidden) = self.st().hidden.clone() else {
            return;
        };
        let mut mine = vec![];
        for image in self.p.rigctld_images() {
            let all = self.p.processes(image).await.unwrap_or_default();
            mine.extend(
                all.into_iter()
                    .filter(|x| x.cmd.contains("--port=") && addr_in_cmd(&x.cmd).is_some()),
            );
        }
        if !mine.is_empty() || self.st().rig_child.is_some() {
            let child = {
                let mut s = self.st();
                s.rig_wanted = false;
                s.rig_child.take()
            };
            let at = hidden.clone();
            let unkey = move || crate::platform::notice_unkey_at(&at.host, at.port);
            let _ = tokio::task::spawn_blocking(unkey).await;
            if let Some(Some(k)) = child.map(|c| c.kill) {
                let _ = k.send(());
            }
            for x in mine {
                self.p.kill(x.pid);
            }
        }
        self.set_hidden(None);
    }

    /// What an app started while the server is away needs to reach the radio. No token and no password is in it.
    fn save_config(&self, c: &StationConfig) {
        let file = self.home.join(SAVED_RADIO);
        let Some(radio) = &c.radio else {
            let _ = std::fs::remove_file(file);
            return;
        };
        let manage = c.wsjtx.as_ref().and_then(|w| w.manage);
        let text = json!({ "radio": radio, "wsjtx": { "manage": manage } }).to_string();
        if std::fs::read_to_string(&file).is_ok_and(|t| t == text) {
            return;
        }
        if let Err(e) = std::fs::write(file, text) {
            log_change(
                "radio.saved",
                &format!("could not keep the radio settings: {e}"),
            );
        }
    }

    /// The radio may be keyed from here on. Kept on disk too, so that an app started after this one (a crash, an
    /// update, a logoff) takes the key off.
    fn set_keyed(&self, s: &mut State) {
        s.may_be_keyed = true;
        if let Err(e) = std::fs::write(self.home.join(KEYED), port_of(s).to_string()) {
            log_change(
                "keyed",
                &format!("could not note that the radio is keyed: {e}"),
            );
        }
    }

    /// The radio is known to be on receive (or cannot say, and was told).
    fn off_key(&self, s: &mut State) {
        s.may_be_keyed = false;
        s.unkey_refused = 0;
        s.problems.retain(|p| !p.starts_with(REFUSES));
        let _ = std::fs::remove_file(self.home.join(KEYED));
        // what waits for the radio is done now, not at the end of a long backoff and in the middle of a transmission
        if s.need_wsjtx || s.radio_down {
            s.next_rig = 0;
        }
    }
    fn on(&self, k: &str) -> bool {
        let s = self.st();
        let j = s.config.jobs.as_ref();
        let v = match k {
            "drive" => j.and_then(|j| j.drive),
            "noise" => j.and_then(|j| j.noise),
            "vna" => j.and_then(|j| j.vna),
            _ => j.and_then(|j| j.clock),
        };
        v != Some(false)
    }
    fn capture(&self) -> Option<String> {
        self.st()
            .config
            .audio
            .as_ref()
            .and_then(|a| a.capture.clone())
            .filter(|s| !s.is_empty())
    }
    fn playback(&self) -> Option<String> {
        self.st()
            .config
            .audio
            .as_ref()
            .and_then(|a| a.playback.clone())
            .filter(|s| !s.is_empty())
    }
    fn wsjtx_exe(&self) -> Option<String> {
        self.st().wsjtx_exe.clone()
    }

    pub fn set(&self, job: &str, state: &str, detail: Option<&str>) {
        let changed = {
            let mut s = self.st();
            let changed = s
                .jobs
                .get(job)
                .is_none_or(|w| w.state != state || w.detail.as_deref() != detail);
            s.jobs.insert(
                job.to_string(),
                JobState {
                    state: state.to_string(),
                    detail: detail.map(str::to_string),
                },
            );
            changed
        };
        if changed {
            match detail.filter(|d| !d.is_empty()) {
                Some(d) => log(job, &format!("{state}: {d}")),
                None => log(job, state),
            }
        }
    }

    pub fn lan_addresses(&self) -> Vec<String> {
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|i| !i.is_loopback() && i.ip().is_ipv4())
            .map(|i| i.ip().to_string())
            .collect()
    }

    async fn wsjtx_running_count(&self) -> usize {
        self.p
            .processes(self.p.wsjtx_image())
            .await
            .map(|v| v.len())
            .unwrap_or(0)
    }

    /// For the Halts: false only when a look, answered in time, says WSJT-X is not running. A failed or late look
    /// counts as running (a Halt with nothing there does nothing), and a hung one never holds the Halt up.
    /// A failed look counts as running: what keys is halted before anything is done to it.
    async fn wsjtx_may_be_running(&self) -> bool {
        let look = self.p.processes(self.p.wsjtx_image()).await;
        !matches!(look, Ok(v) if v.is_empty())
    }

    async fn wsjtx_may_run(&self) -> bool {
        let look = self.p.processes(self.p.wsjtx_image());
        !matches!(tokio::time::timeout(Duration::from_secs(1), look).await, Ok(Ok(v)) if v.is_empty())
    }

    pub async fn report(&self, full: bool) -> Value {
        let wsjtx_exe = self.wsjtx_exe();
        let running = if wsjtx_exe.is_some() {
            self.wsjtx_running_count().await > 0
        } else {
            false
        };
        let addresses = self.lan_addresses();
        let (host, arch) = (
            gethostname::gethostname().to_string_lossy().into_owned(),
            node_arch(),
        );
        let mut s = self.st();
        s.problems.clear();
        let add = |s: &mut State, m: &str| {
            if !s.problems.iter().any(|p| p == m) {
                s.problems.push(m.to_string());
            }
        };
        if s.ptt_unknown {
            add(&mut s, PTT_UNREADABLE);
        }
        if s.unkey_refused >= 3 {
            let why = refusal(&s);
            add(&mut s, why);
        }
        if s.wsjtx_deferred {
            add(&mut s, WSJTX_WAITS);
        }
        if let Some(m) = s.guard_problem.clone() {
            add(&mut s, &m);
        }
        if s.open_rigctld {
            add(&mut s, OPEN_RIGCTLD);
        }
        if let Some(m) = s.update_problem.clone() {
            add(&mut s, &m);
        }
        let manage = s.config.wsjtx.as_ref().and_then(|w| w.manage) != Some(false);
        let r = s.config.radio.clone();
        let jobs_on = |s: &State, k: &str| {
            let j = s.config.jobs.as_ref();
            (match k {
                "drive" => j.and_then(|j| j.drive),
                "noise" => j.and_then(|j| j.noise),
                _ => None,
            }) != Some(false)
        };
        if manage
            && !r
                .as_ref()
                .is_some_and(|r| r.model != 0 && !r.port.is_empty())
        {
            add(
                &mut s,
                "Choose the radio (model and serial port) on the Station Computer page.",
            );
        }
        if jobs_on(&s, "drive")
            && s.config
                .audio
                .as_ref()
                .and_then(|a| a.playback.as_deref())
                .is_none_or(str::is_empty)
        {
            add(
                &mut s,
                "Choose the sound device toward the radio (transmit).",
            );
        }
        if jobs_on(&s, "noise")
            && s.config
                .audio
                .as_ref()
                .and_then(|a| a.capture.as_deref())
                .is_none_or(str::is_empty)
        {
            add(&mut s, "Choose the sound device from the radio (receive).");
        }
        if s.wsjtx_exe.is_none() {
            add(&mut s, "WSJT-X is not installed on this computer.");
        }
        if manage && s.rigctld_exe.is_none() {
            add(
                &mut s,
                "rigctld (hamlib) was not found: it comes with WSJT-X.",
            );
        }
        let rig_port = r.as_ref().and_then(|r| r.rigctld_port).unwrap_or(4532);
        let mut wsjtx = Map::new();
        wsjtx.insert("found".into(), json!(s.wsjtx_exe.is_some()));
        if let Some(p) = &s.wsjtx_exe {
            wsjtx.insert("path".into(), json!(p));
        }
        if let Some(v) = &s.wsjtx_version {
            wsjtx.insert("version".into(), json!(v));
        }
        wsjtx.insert("running".into(), json!(running));
        let mut hamlib = Map::new();
        hamlib.insert("found".into(), json!(s.rigctld_exe.is_some()));
        if let Some(p) = &s.rigctld_exe {
            hamlib.insert("path".into(), json!(p));
        }
        let mut radio = Map::new();
        radio.insert("present".into(), json!(s.radio_present));
        radio.insert("answering".into(), json!(s.rig_state == Some("ok")));
        if s.rig_state == Some("radio") {
            radio.insert(
                "detail".into(),
                json!("rigctld runs, the radio does not answer"),
            );
        }
        let mut out = Map::new();
        out.insert("version".into(), json!(self.version));
        out.insert("platform".into(), json!(self.p.name()));
        out.insert("host".into(), json!(host));
        out.insert("arch".into(), json!(arch));
        out.insert("wsjtx".into(), Value::Object(wsjtx));
        out.insert("hamlib".into(), Value::Object(hamlib));
        out.insert("radio".into(), Value::Object(radio));
        out.insert(
            "rigctld".into(),
            json!({ "port": rig_port, "addresses": addresses }),
        );
        if let Some(c) = &s.config.civ {
            let radios: Vec<Value> = s
                .civ_radios
                .iter()
                .map(|r| {
                    let st = r.radio.state();
                    let mut m = Map::new();
                    m.insert("model".into(), json!(r.radio.model));
                    m.insert("address".into(), json!(format!("{:02X}", r.radio.address)));
                    m.insert("tcp".into(), json!(r.tcp));
                    m.insert("answering".into(), json!(st.answering));
                    if let Some(d) = r.listening.clone().or(st.detail) {
                        m.insert("detail".into(), json!(d));
                    }
                    Value::Object(m)
                })
                .collect();
            out.insert("civ".into(), json!({ "port": c.port, "radios": radios }));
        }
        out.insert(
            "jobs".into(),
            serde_json::to_value(&s.jobs).unwrap_or(Value::Null),
        );
        out.insert("problems".into(), json!(s.problems));
        out.insert(
            "update".into(),
            serde_json::to_value(&s.update_state).unwrap_or(Value::Null),
        );
        if full {
            out.insert(
                "devices".into(),
                serde_json::to_value(&s.devices).unwrap_or(Value::Null),
            );
            if let Some(m) = &s.models {
                out.insert(
                    "models".into(),
                    serde_json::to_value(m).unwrap_or(Value::Null),
                );
            }
        }
        Value::Object(out)
    }

    // ── hello: config in, report out, update when idle ──────────────────────────────────────────────────────────
    pub async fn discover(&self) -> Result<()> {
        let hint = self.st().config.wsjtx.as_ref().and_then(|w| w.path.clone());
        let w = self.p.find_wsjtx(hint.as_deref()).await?;
        let exe = w.as_ref().map(|w| w.exe.clone());
        let rig = self.p.find_rigctld(exe.as_deref()).await?;
        {
            let mut s = self.st();
            s.wsjtx_exe = exe;
            s.wsjtx_version = w.and_then(|w| w.version);
            s.rigctld_exe = rig.clone();
        }
        match self.p.devices().await {
            Ok(d) => self.st().devices = Some(d),
            Err(e) => log("devices", &err_text(&e)),
        }
        let need = self.st().models.is_none();
        if need && let Some(exe) = rig {
            let m = list_models(&exe).await.ok();
            self.st().models = m;
        }
        Ok(())
    }

    pub async fn hello_step(&self) -> Result<u64> {
        let full = self.now() >= self.st().full_report_at;
        if full {
            self.discover().await?;
            self.st().full_report_at = self.now() + 10 * 60_000;
        }
        let r: Result<()> = async {
            let report = self.report(full).await;
            let a: HelloAnswer = self
                .client
                .call("/api/station/hello", Body::Json(report), 20_000)
                .await?;
            let (radio_changed, wsjtx_moved, rig_wanted) = {
                let s = self.st();
                let changed = a.config.radio != s.config.radio;
                let path = |c: &StationConfig| {
                    let p = c.wsjtx.as_ref().and_then(|w| w.path.clone());
                    p.unwrap_or_default()
                };
                let moved = path(&a.config) != path(&s.config);
                (changed, moved, s.rig_wanted)
            };
            // the old rigctld is let go under the old settings: the unkey goes to its port
            if radio_changed && rig_wanted {
                log(
                    "rigctld",
                    "the radio settings changed: starting rigctld again",
                );
                self.stop_rigctld().await;
            }
            {
                let mut s = self.st();
                s.hello = Some(a.clone());
                s.config = a.config.clone();
            }
            self.save_config(&a.config);
            self.server_ok();
            self.set(
                "server",
                "ok",
                Some(&format!(
                    "{}, version {}",
                    self.client.server, a.server.version
                )),
            );
            // a WSJT-X path from the site is looked for now, not at the next full report 10 minutes on
            if wsjtx_moved {
                self.discover().await?;
            }
            if radio_changed && rig_wanted {
                self.start_rigctld().await?;
            }
            if !self.manage() {
                self.drop_hidden().await;
            }
            self.replace_open_rigctld(a.idle.idle).await?;
            self.settings_step(&a).await?;
            self.update_step(&a).await;
            Ok(())
        }
        .await;
        if let Err(e) = r {
            let m = err_text(&e);
            self.set("server", "error", Some(&m));
            if status_of(&e) == Some(401) {
                let mut s = self.st();
                if !s.problems.contains(&m) {
                    s.problems.push(m);
                }
            }
            return Ok(30_000);
        }
        Ok(60_000)
    }

    // ── radio watch ─────────────────────────────────────────────────────────────────────────────────────────────
    /// What went: the radio's port, or its sound card. A port still there with no sound card of any kind is the Windows
    /// session, not the radio: Remote Desktop takes the session's sound until someone logs in at the PC itself
    /// (2026-12-17: "radio disconnected (COM6 gone)" was logged while COM6 never left).
    pub async fn why_gone(&self, port: &str) -> String {
        let Ok(d) = self.p.devices().await else {
            return format!("{port} or the radio's sound card is gone");
        };
        if !d.serial.iter().any(|x| x.path == port) {
            return format!("{port} gone");
        }
        if d.capture.is_empty() && d.playback.is_empty() {
            return format!(
                "{port} is still there, but this session sees no sound cards at all; Remote Desktop takes them, so log in at the PC itself (or reattach the session to the console) to bring the radio back"
            );
        }
        format!("{port} is still there, the radio's sound card is not")
    }

    pub async fn watch_step(&self) -> Result<u64> {
        // sleep is held off while the station is on, and let go again after
        let on = self.st().station_on && self.manage();
        let at = self.rig_at();
        self.p.power(on, &at.host, at.port).await;
        if self.st().hello.is_none() {
            return Ok(5000); // nothing until the server has said what the radio is
        }
        if self.st().recovering {
            return Ok(2000);
        }
        if !self.manage() {
            // WSJT-X and rigctld are run by hand: the helpers run whenever their sound device is there
            let first = {
                let mut s = self.st();
                let first = !s.station_on;
                s.station_on = true;
                first
            };
            if first {
                self.set(
                    "radio-watch",
                    "off",
                    Some("WSJT-X and rigctld are not started by the station app"),
                );
            }
            return Ok(5000);
        }
        let r = self.st().config.radio.clone();
        let Some(r) = r.filter(|r| !r.port.is_empty()) else {
            self.set("radio-watch", "waiting", Some("no radio chosen yet"));
            return Ok(5000);
        };
        // on its own: a sound or device look that fails must not hide a WSJT-X that died
        self.check_wsjtx_running().await;
        let capture = self.capture();
        let now = match self.p.radio_present(&r.port, capture.as_deref()).await {
            Ok(n) => n,
            Err(e) => {
                self.set("radio-watch", "error", Some(&err_text(&e)));
                return Ok(5000);
            }
        };
        let event = {
            let mut s = self.st();
            if Some(now) == s.seen {
                s.seen_count += 1;
            } else {
                s.seen = Some(now);
                s.seen_count = 1;
            }
            if s.seen_count >= 2 && now != s.radio_present {
                s.radio_present = now;
                true
            } else {
                false
            }
        };
        if event {
            if now {
                self.st().gone_why = None;
                log(
                    "radio-watch",
                    &format!(
                        "radio connected ({}): starting rigctld, WSJT-X and the helpers",
                        r.port
                    ),
                );
                self.start_station().await?;
            } else {
                let why = self.why_gone(&r.port).await;
                self.st().gone_why = Some(why.clone());
                log(
                    "radio-watch",
                    &format!(
                        "radio disconnected ({why}): stopping the helpers, WSJT-X and rigctld"
                    ),
                );
                self.stop_station().await?;
            }
        }
        let (present, why) = {
            let s = self.st();
            (s.radio_present, s.gone_why.clone())
        };
        let detail = if present {
            "radio connected".to_string()
        } else if let Some(w) = why {
            format!("radio not connected: {w}")
        } else {
            "radio not connected".to_string()
        };
        self.set("radio-watch", "ok", Some(&detail));
        Ok(5000)
    }

    /// Every 30 s while the station is on: WSJT-X started here and gone since (closed or quit) is reported, not hidden.
    pub async fn check_wsjtx_running(&self) {
        {
            let mut s = self.st();
            // also with the station off: one started by Restart radio or by hand may die keyed all the same
            if s.wsjtx_exe.is_none() || self.now() < s.next_wsjtx_check {
                return;
            }
            s.next_wsjtx_check = self.now() + 30_000;
        }
        // a failed look counts as running
        if self
            .p
            .processes(self.p.wsjtx_image())
            .await
            .map(|v| !v.is_empty())
            .unwrap_or(true)
        {
            self.st().wsjtx_seen = true;
            return;
        }
        // one that was open while its job waits (settings to change) or is in error counts too
        let (ok, seen) = {
            let mut s = self.st();
            (
                s.jobs.get("wsjtx").is_some_and(|j| j.state == "ok"),
                std::mem::take(&mut s.wsjtx_seen),
            )
        };
        if !ok && !seen {
            return;
        }
        if ok {
            self.set(
                "wsjtx",
                "off",
                Some(
                    "not running: it was closed or quit. Start WSJT-X on the site starts it again",
                ),
            );
        }
        self.wsjtx_closed().await;
    }

    /// "Start WSJT-X" from the site: started if it is not running; one that runs but sends the server nothing is
    /// halted, closed, the radio unkeyed through rigctld, and started fresh.
    pub async fn start_wsjtx_from_site(&self) -> Result<()> {
        // (not while the sound card is restarted: that ends with WSJT-X started)
        if self.wsjtx_exe().is_none() || !self.manage() || self.st().recovering {
            return Ok(());
        }
        self.st().last_wsjtx_restart = self.now();
        {
            // the way out of a radio that only ever refuses 'T 0' (a person has looked at it and pressed Start): not while
            // it says it transmits, nor when the refusal was rigctld not reaching it
            let mut s = self.st();
            if s.unkey_refused >= 3 && !s.said_keyed && s.refused_code != -5 && s.refused_code != -6
            {
                log(
                    "rigctld",
                    "started by hand although the radio refuses 'T 0'",
                );
                self.off_key(&mut s);
                s.started_once = true;
                s.wsjtx_seen = false;
                s.wsjtx_deferred = false;
            }
        }
        if self.wsjtx_may_be_running().await {
            log(
                "wsjtx",
                "start asked from the site, but WSJT-X runs without sending: closing it first",
            );
            self.halt_and_close_wsjtx().await;
            self.sleep(2000).await;
        } else {
            log("wsjtx", "start asked from the site");
        }
        self.start_wsjtx().await
    }

    /// Halt and unkey before what keys is closed (and, after 20 s, killed); then once more, as after any close.
    async fn halt_and_close_wsjtx(&self) {
        self.halt_before_rig_stop().await;
        self.unkey_within(Duration::from_secs(3)).await;
        let r = self
            .p
            .close_wsjtx(20_000)
            .await
            .unwrap_or_else(|e| err_text(&e));
        log("wsjtx", &format!("close: {r}"));
        self.wsjtx_closed().await;
    }

    /// After any close, kill or disappearance of WSJT-X: it may have left the radio keyed over CAT.
    async fn wsjtx_closed(&self) {
        self.st().wsjtx_seen = false;
        if self.has_rig() {
            self.set_keyed(&mut self.st());
            self.unkey_within(Duration::from_secs(5)).await;
        }
    }

    fn has_rig(&self) -> bool {
        self.st()
            .config
            .radio
            .as_ref()
            .is_some_and(|r| r.model != 0)
    }

    pub async fn start_station(&self) -> Result<()> {
        if !self.st().rig_wanted {
            self.start_rigctld().await?;
        }
        self.sleep(3000).await;
        if self.wsjtx_exe().is_some() {
            match self.p.processes(self.p.wsjtx_image()).await {
                Ok(v) if v.is_empty() => self.start_wsjtx().await?,
                Ok(_) => {
                    self.st().wsjtx_seen = true;
                    self.set("wsjtx", "ok", Some("already running")); // so its quitting later is noticed too
                }
                // no second one is started on a guess: the next look that works says whether it runs
                Err(e) => {
                    {
                        let mut s = self.st();
                        s.wsjtx_seen = true;
                        s.wsjtx_owed = true;
                    }
                    let why = format!("could not see whether it runs: {e}");
                    self.set("wsjtx", "waiting", Some(&why));
                }
            }
        }
        let mut s = self.st();
        s.station_on = true;
        s.next_rig = self.now() + 30_000;
        Ok(())
    }

    pub async fn stop_station(&self) -> Result<()> {
        let _stopping = self.stopping();
        // the helpers first: the drive job would otherwise start rigctld again
        {
            let mut s = self.st();
            s.station_on = false;
            s.wsjtx_deferred = false;
            s.wsjtx_owed = false;
        }
        self.let_go_of_radio("the station is stopping").await;
        let _ = self.p.noise_stop().await;
        self.st().noise_started = false;
        if self.wsjtx_exe().is_some() {
            let r = self
                .p
                .close_wsjtx(20_000)
                .await
                .unwrap_or_else(|e| err_text(&e));
            log("wsjtx", &format!("close: {r}"));
            self.wsjtx_closed().await;
        }
        self.stop_rigctld().await;
        let mut s = self.st();
        s.rig_state = None;
        s.radio_down = false;
        s.rig_bad = 0;
        s.need_wsjtx = false;
        Ok(())
    }

    // ── rigctld ─────────────────────────────────────────────────────────────────────────────────────────────────
    pub fn rig_args(&self, at: &RigAddr) -> Vec<String> {
        let r = self.st().config.radio.clone().unwrap_or_default();
        let mut a: Vec<String> = vec![
            "-m".into(),
            r.model.to_string(),
            "-r".into(),
            r.port.clone(),
            "-s".into(),
            r.baud.unwrap_or(19200).to_string(),
        ];
        if let Some(civ) = r.civ.as_deref().filter(|c| !c.is_empty()) {
            a.push("-c".into());
            a.push(if civ.starts_with("0x") {
                civ.to_string()
            } else {
                format!("0x{civ}")
            });
        }
        if let Some(x) = r.extra.as_deref().filter(|c| !c.is_empty()) {
            a.push("-C".into());
            a.push(x.to_string());
        }
        // hidden, with the guard on the station's port. The first port is never used (the last one counts): it is how an
        // app of an older version, put back over this one, still knows this rigctld as the one on its port and replaces it
        a.push(format!("--port={}", self.rig_port()));
        a.push("-T".into());
        a.push(at.host.clone());
        a.push("-t".into());
        a.push(at.port.to_string());
        a
    }

    /// The rigctld processes on this station's port: (ours, readable) pids, and those whose command line cannot be
    /// read. An unreadable one may well hold the port, so it counts as running (no second one is started to fail on
    /// the bind in a loop) but is never killed by us, as it is not shown to be ours.
    /// Ours, those whose command line cannot be read, and whether a look failed.
    async fn rigctld_scan(&self) -> (Vec<u32>, Vec<u32>, bool) {
        let port = self.rig_port();
        let re = regex::Regex::new(&format!(r"(-t|--port)[ =]?{port}(\s|$)")).unwrap();
        let has_t = regex::Regex::new(r"-t\s").unwrap();
        let mut all = vec![];
        let mut failed = false;
        for i in self.p.rigctld_images() {
            match self.p.processes(i).await {
                Ok(v) => all.extend(v),
                Err(_) => failed = true,
            }
        }
        let (mut ours, mut unreadable) = (vec![], vec![]);
        // where it listens is read back from its own command line
        let (mut guarded, mut open) = (None, false);
        // (every version before this one started it with -T 0.0.0.0)
        let open_t = regex::Regex::new(r"-T\s*0\.0\.0\.0(\s|$)").unwrap();
        for x in all {
            if x.cmd.trim().is_empty() {
                unreadable.push(x.pid);
            } else if re.is_match(&x.cmd) || !has_t.is_match(&x.cmd) {
                guarded = guarded.or_else(|| addr_in_cmd(&x.cmd));
                open |= open_t.is_match(&x.cmd);
                ours.push(x.pid);
            }
        }
        if let Some(a) = guarded {
            self.set_hidden(Some(a));
            self.st().open_rigctld = false;
        } else if !ours.is_empty() {
            self.st().open_rigctld = open;
            self.set_hidden(None);
        }
        (ours, unreadable, failed)
    }

    /// The rigctld processes that are ours to stop.
    pub async fn rigctld_pids(&self) -> Vec<u32> {
        self.rigctld_scan().await.0
    }

    /// Whether a rigctld is (or may be) running on the port.
    pub async fn rigctld_running(&self) -> bool {
        self.rigctld_look().await.0
    }

    /// Whether a rigctld runs, and whether that is known. A look at the programs that failed is "do not know": then one
    /// that takes connections on its port runs.
    async fn rigctld_look(&self) -> (bool, bool) {
        let (ours, unreadable, failed) = self.rigctld_scan().await;
        if !ours.is_empty() || !unreadable.is_empty() {
            return (true, true);
        }
        if !failed {
            return (false, true);
        }
        let at = self.rig_at();
        let connect = tokio::net::TcpStream::connect((at.host.as_str(), at.port));
        let listens = matches!(
            tokio::time::timeout(Duration::from_secs(3), connect).await,
            Ok(Ok(_))
        );
        (listens, false)
    }

    pub async fn start_rigctld(&self) -> Result<()> {
        let (exe, model) = {
            let mut s = self.st();
            s.rig_wanted = true;
            (
                s.rigctld_exe.clone(),
                s.config.radio.as_ref().map(|r| r.model).unwrap_or(0),
            )
        };
        if exe.is_none() || model == 0 {
            self.set(
                "rigctld",
                "waiting",
                Some(if exe.is_none() {
                    "rigctld not found"
                } else {
                    "no radio chosen"
                }),
            );
            return Ok(());
        }
        if self.rigctld_running().await {
            self.set("rigctld", "ok", Some("already running"));
            // a hidden one found with no guard up: an app before this one ended, and since then nothing could unkey
            // through the station's port. The key comes off, and a WSJT-X that lost its radio link is started again
            if self.st().hidden.is_some() && !self.guard.listening() && self.has_rig() {
                self.set_keyed(&mut self.st());
                if self.wsjtx_exe().is_some()
                    && self
                        .p
                        .processes(self.p.wsjtx_image())
                        .await
                        .is_ok_and(|v| !v.is_empty())
                {
                    self.st().need_wsjtx = true;
                }
            }
            self.unkey_soon();
        } else {
            self.spawn_rigctld();
        }
        self.guard_up().await;
        Ok(())
    }

    fn spawn_rigctld(&self) {
        let Some(exe) = self.st().rigctld_exe.clone() else {
            return;
        };
        let at = self.pick_rig_addr.locked().clone();
        let at = at.unwrap_or_else(|| pick_addr(cfg!(target_os = "macos")));
        self.set_hidden(Some(at.clone()));
        self.st().open_rigctld = false;
        let args = self.rig_args(&at);
        let mut c = Command::new(&exe);
        c.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(d) = Path::new(&exe)
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
        {
            c.current_dir(d);
        }
        #[cfg(unix)]
        c.process_group(0);
        #[cfg(windows)]
        c.creation_flags(0x0800_0008); // CREATE_NO_WINDOW | DETACHED_PROCESS
        let mut child = match c.spawn() {
            Ok(c) => c,
            Err(e) => {
                log("rigctld", &format!("could not start {exe}: {e}"));
                return;
            }
        };
        let (ktx, krx) = oneshot::channel::<()>();
        let generation = {
            let mut s = self.st();
            s.rig_gen += 1;
            let generation = s.rig_gen;
            s.rig_child = Some(RigChild {
                generation,
                kill: Some(ktx),
            });
            generation
        };
        self.set(
            "rigctld",
            "ok",
            // (where it listens is not for the log or the site)
            Some(&format!(
                "started: {}",
                args[..args.iter().position(|a| a == "-T").unwrap_or(args.len())].join(" ")
            )),
        );
        self.unkey_soon(); // (also the start again after it exits)
        let me = self.me.clone();
        tokio::spawn(async move {
            let code = tokio::select! {
                st = child.wait() => st.ok().and_then(|s| s.code()),
                _ = krx => {
                    // SIGTERM first (as Node's kill() does), killed outright only if it is still there 3 s later
                    #[cfg(unix)]
                    if let Some(pid) = child.id() {
                        // SAFETY: kill(2) with a pid number and a signal number touches no memory of ours.
                        unsafe { libc::kill(pid as i32, libc::SIGTERM); }
                        if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_ok() {
                            return;
                        }
                    }
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return;
                }
            };
            let Some(a) = me.upgrade() else { return };
            let wanted = {
                let mut s = a.st();
                if s.rig_child.as_ref().map(|c| c.generation) != Some(generation) {
                    return;
                }
                s.rig_child = None;
                s.rig_wanted
            };
            log(
                "rigctld",
                &format!(
                    "exited with code {}",
                    code.map(|c| c.to_string()).unwrap_or_else(|| "null".into())
                ),
            );
            // whatever keyed through it cannot unkey now
            a.set_keyed(&mut a.st());
            // (not waited for: a Halt that hangs must not hold back the rigctld that can unkey)
            let halting = a.clone();
            tokio::spawn(async move { halting.halt_before_rig_stop().await });
            // like the old .cmd loop: started again after 2 s while it is wanted
            if wanted {
                tokio::time::sleep(Duration::from_millis(2000)).await;
                let again = {
                    let s = a.st();
                    s.rig_wanted && s.rig_child.is_none()
                };
                if again {
                    let running = a.rigctld_running().await;
                    if !running && a.st().rig_wanted {
                        a.spawn_rigctld();
                        a.guard_up().await;
                    }
                }
            }
        });
    }

    /// Before rigctld is stopped under a running WSJT-X: Halt Tx, and a moment for WSJT-X to unkey through rigctld,
    /// so the radio is never left keyed with nothing left to unkey it.
    pub async fn halt_before_rig_stop(&self) {
        if self.wsjtx_exe().is_none() || !self.wsjtx_may_run().await {
            return;
        }
        if self.has_rig() {
            self.set_keyed(&mut self.st()); // it uses the rigctld about to go
        }
        let r = self
            .p
            .press_halt_tx()
            .await
            .unwrap_or_else(|e| err_text(&e));
        log("rigctld", &format!("Halt Tx first: {r}"));
        self.sleep(1500).await;
    }

    /// Nothing new keys while the value lives.
    fn stopping(&self) -> Stopping<'_> {
        self.st().rig_stopping += 1;
        Stopping(self)
    }

    /// Everything that keys lets go of the radio: a picture ends, WSJT-X is halted.
    async fn let_go_of_radio(&self, why: &str) {
        // a 'T 1' on its way ends first, so that the unkey comes after it
        for _ in 0..500 {
            if !self.st().keying {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.sstv_end(SstvState::Stopped, Some(why)).await;
        self.halt_before_rig_stop().await;
    }

    /// The only way rigctld is stopped by this app: the radio is let go of and unkeyed, within a bounded time, first.
    pub async fn stop_rigctld(&self) {
        let _stopping = self.stopping();
        self.let_go_of_radio("the radio link is stopping").await;
        self.unkey_within(Duration::from_secs(8)).await;
        let child = {
            let mut s = self.st();
            s.rig_wanted = false;
            s.rig_child.take()
        };
        if let Some(Some(k)) = child.map(|c| c.kill) {
            let _ = k.send(());
        }
        for pid in self.rigctld_pids().await {
            self.p.kill(pid);
        }
        self.set("rigctld", "off", None);
    }

    /// At most one restart of WSJT-X in two minutes, unless forced.
    fn restart_put_off(&self) -> bool {
        self.now() - self.st().last_wsjtx_restart < 120_000
    }

    /// False when it is put off: still owed then.
    pub async fn restart_wsjtx(&self, why: &str, force: bool) -> Result<bool> {
        if self.wsjtx_exe().is_none() || !self.manage() {
            return Ok(true);
        }
        if self.st().recovering {
            return Ok(false);
        }
        if !force && self.restart_put_off() {
            return Ok(false);
        }
        self.st().last_wsjtx_restart = self.now();
        log("wsjtx", &format!("restarting WSJT-X: {why}"));
        self.halt_and_close_wsjtx().await;
        self.sleep(2000).await;
        self.start_wsjtx().await?;
        Ok(true)
    }

    /// rigctld answers 't' with nothing, not even an error.
    async fn rigctld_silent(&self) -> bool {
        // 8 s, as the health look gives the frequency: a rigctld that is only slow is not cut off in a transmission
        // (two looks in a row must hear nothing; a test that shortens the waits shortens this one too)
        let ms = self.rig_settle_ms.load(Ordering::SeqCst);
        let limit = (8000 * ms / 600).clamp(500, 8000);
        let said = self.rig(&["t"], |x| x.contains('\n'), limit).await;
        said.map_or(true, |t| t.trim().is_empty())
    }

    pub async fn rig_step(&self) -> Result<u64> {
        let (on, wanted, next) = {
            let s = self.st();
            (s.station_on, s.rig_wanted, s.next_rig)
        };
        if !on || !self.manage() || !wanted {
            return Ok(5000);
        }
        if self.now() < next {
            return Ok(5000.min(next - self.now()) as u64);
        }
        self.st().next_rig = self.now() + 30_000;
        let (running, sure) = self.rigctld_look().await;
        // (the guard is put back if it could not listen before, or stopped)
        self.guard_up().await;
        let state: &'static str = if running {
            let at = self.rig_at();
            match rig_health_at(&at.host, at.port).await {
                RigHealth::Ok => "ok",
                RigHealth::Radio => "radio",
                RigHealth::Dead => "dead",
            }
        } else if sure {
            "gone"
        } else {
            "dead" // not seen is not gone: nothing is unkeyed on a guess
        };
        // while the radio may be keyed, by this app or by a running WSJT-X (whose own unkey may get lost here), a
        // rigctld that says nothing at all is a hung one, not a radio that is off (that one gets an error for an
        // answer): it is replaced, or nothing could ever unkey
        let watched = state == "radio"
            && (self.st().may_be_keyed
                || (self.has_rig() && self.wsjtx_exe().is_some() && self.wsjtx_may_run().await));
        let state = if watched && self.rigctld_silent().await {
            "dead"
        } else {
            state
        };
        self.st().rig_state = Some(state);
        if state == "ok" {
            let down = {
                let mut s = self.st();
                s.rig_bad = 0;
                s.rig_backoff = 30_000;
                s.radio_down
            };
            if down {
                log("rigctld", "radio answering again");
                self.unkey_step().await?;
            }
            // (read now: the unkey may have started a fresh WSJT-X, which needs no restart)
            let (again, need) = {
                let s = self.st();
                (s.radio_down, s.need_wsjtx)
            };
            // a restart waits until a picture is over
            let mut held = (again || need) && self.picture_active();
            if (again || need) && !held {
                held = !self.restart_wsjtx("rig back", false).await?;
            }
            let clock_due = {
                let s = self.st();
                down || self.now() >= s.next_clock
            };
            if self.on("clock") && clock_due {
                self.st().next_clock = self.now() + 3_600_000;
                let at = self.rig_at();
                let now = chrono::Local::now();
                if let Ok(Some(m)) = sync_radio_clock(&at.host, at.port, now).await {
                    log("rigctld", &m);
                }
            }
            {
                let mut s = self.st();
                s.radio_down = false;
                s.need_wsjtx = held;
            }
            self.set("rigctld", "ok", Some("radio answering"));
        } else if state == "radio" {
            let was_down = {
                let mut s = self.st();
                s.rig_bad = 0;
                let w = s.radio_down;
                s.radio_down = true;
                w
            };
            if !was_down {
                log(
                    "rigctld",
                    "radio not answering (off or unplugged?): waiting, nothing restarted",
                );
            }
            self.set("rigctld", "waiting", Some("the radio does not answer"));
        } else {
            if state == "gone" && self.has_rig() {
                self.set_keyed(&mut self.st());
            }
            let bad = {
                let mut s = self.st();
                s.rig_bad += 1;
                s.rig_bad
            };
            if bad >= 2 {
                log("rigctld", &format!("rigctld {state}: restarting it"));
                self.stop_rigctld().await;
                self.start_rigctld().await?;
                // a rigctld that keeps failing waits longer each time instead of a restart storm
                let mut s = self.st();
                s.rig_bad = 0;
                s.need_wsjtx = true;
                s.next_rig = self.now() + s.rig_backoff;
                s.rig_backoff = (s.rig_backoff * 2).min(600_000);
            }
        }
        Ok(5000)
    }

    /// "Restart radio" from the site: rigctld fresh, a CAT power-on, WSJT-X fresh, past the watchdog's limits.
    pub async fn restart_radio_link(&self) -> Result<()> {
        if self.st().recovering {
            log(
                "rigctld",
                "restart asked from the site: not while the sound card is restarted",
            );
            return Ok(());
        }
        log(
            "rigctld",
            "restart asked from the site: rigctld, power on, WSJT-X",
        );
        self.stop_rigctld().await;
        self.start_rigctld().await?;
        self.sleep(5000).await;
        let at = self.rig_at();
        match power_on(&at.host, at.port).await {
            Ok(t) => log("rigctld", &format!("power on: {}", t.trim())),
            Err(_) => log("rigctld", "power on: no answer"),
        }
        self.sleep(3000).await;
        self.restart_wsjtx("restart asked from the site", true)
            .await?;
        let mut s = self.st();
        s.rig_bad = 0;
        s.radio_down = false;
        s.need_wsjtx = false;
        s.rig_backoff = 30_000;
        s.next_rig = self.now() + 40_000;
        Ok(())
    }

    // ── WSJT-X settings and start ───────────────────────────────────────────────────────────────────────────────
    /// What WSJT-X.ini needs changed for this station (nothing is written): the ini path, its text, the new text and the keys.
    pub fn wsjtx_settings_edit(&self) -> Result<(PathBuf, String, String, Vec<String>)> {
        let ini = self.p.wsjtx_ini();
        let text = read_ini(&ini)?;
        let (hello, config) = {
            let s = self.st();
            (s.hello.clone(), s.config.clone())
        };
        let st = hello
            .as_ref()
            .and_then(|h| h.station.clone())
            .unwrap_or_default();
        let udp = hello
            .as_ref()
            .and_then(|h| h.udp.clone())
            .unwrap_or_default();
        // `??` as the TypeScript has it: an empty host from the server writes no UDPServer
        let udp_host = match udp.host.clone() {
            Some(h) => h,
            None => reqwest::Url::parse(&self.client.server)?
                .host_str()
                .unwrap_or("")
                .to_string(),
        };
        let (next, changed) = edit_ini(
            &text,
            &wanted_settings(&WsjtxWants {
                call: st.callsign,
                grid: st.grid,
                rigctld_port: self.rig_port(),
                udp_host: Some(udp_host),
                udp_port: Some(udp.port.unwrap_or(2237)),
                sound_in: config.audio.as_ref().and_then(|a| a.capture.clone()),
                sound_out: config.audio.as_ref().and_then(|a| a.playback.clone()),
            }),
        );
        Ok((ini, text, next, changed))
    }

    /// WSJT-X already running with settings the station needs changed (it was open before the app, or the server's
    /// settings changed): WSJT-X reads its ini only at start, so it is closed and started again, but only while the
    /// station is idle (no transmission for 30 min, or the radio off). Until then the Station page says it waits.
    pub async fn settings_step(&self, a: &HelloAnswer) -> Result<()> {
        if !self.st().station_on || self.wsjtx_exe().is_none() || !self.manage() {
            return Ok(());
        }
        if self.wsjtx_running_count().await == 0 {
            return Ok(());
        }
        let Ok((_, _, _, changed)) = self.wsjtx_settings_edit() else {
            return Ok(());
        };
        if changed.is_empty() {
            return Ok(());
        }
        let key = changed.join(", ");
        if key == self.st().settings_tried {
            self.set(
                "wsjtx",
                "error",
                Some(&format!(
                    "WSJT-X did not keep these settings after a restart: {key}"
                )),
            );
            return Ok(());
        }
        if !a.idle.idle {
            self.set(
                "wsjtx",
                "waiting",
                Some(&format!(
                    "settings to change ({key}) wait until the station is idle: {}",
                    a.idle.reason
                )),
            );
            return Ok(());
        }
        self.st().settings_tried = key.clone(); // one try per set of settings: never a restart loop
        self.restart_wsjtx(&format!("its settings need changing ({key})"), true)
            .await?;
        Ok(())
    }

    /// Write what the station needs into WSJT-X.ini, only while WSJT-X is closed. Returns the keys changed.
    pub async fn apply_wsjtx_settings(&self) -> Result<Vec<String>> {
        if !self.p.processes(self.p.wsjtx_image()).await?.is_empty() {
            return Ok(vec![]);
        }
        let (ini, text, next, changed) = self.wsjtx_settings_edit()?;
        if changed.is_empty() {
            return Ok(vec![]);
        }
        if let Some(d) = ini.parent() {
            std::fs::create_dir_all(d)?;
        }
        let backup = PathBuf::from(format!("{}.before-w1giv-station", ini.display()));
        if !text.is_empty() && !backup.exists() {
            std::fs::copy(&ini, &backup)?;
        }
        std::fs::write(&ini, next)?;
        log(
            "wsjtx",
            &format!("settings written: {}", changed.join(", ")),
        );
        Ok(changed)
    }

    pub async fn start_wsjtx(&self) -> Result<()> {
        let Some(exe) = self.wsjtx_exe() else {
            return Ok(());
        };
        if self.st().quitting {
            return Ok(());
        }
        // one that ran and is gone without anyone having looked yet may have left the radio keyed, and so may anything
        // before this app's first start (an app or a container that was stopped while transmitting)
        // (bound first: the lock must not be held over what follows)
        let (seen, once) = {
            let s = self.st();
            (s.wsjtx_seen, s.started_once)
        };
        if (seen || !once)
            && self.has_rig()
            && self
                .p
                .processes(self.p.wsjtx_image())
                .await
                .is_ok_and(|v| v.is_empty())
        {
            // (a computer with no rigctld has nothing to ask)
            let have_rigctld = self.st().rigctld_exe.is_some() || self.rigctld_running().await;
            let mut s = self.st();
            if have_rigctld {
                self.set_keyed(&mut s);
                s.started_once = true;
            }
        }
        // never beside a radio that may still be keyed: the repeated 'T 0' would cut what it sends (see may_be_keyed)
        self.unkey_within(Duration::from_secs(3)).await;
        {
            let mut s = self.st();
            s.wsjtx_deferred = s.may_be_keyed;
        }
        if self.st().wsjtx_deferred {
            self.set(
                "wsjtx",
                "waiting",
                Some("starts when the radio is back on receive"),
            );
            return Ok(());
        }
        if let Err(e) = self.apply_wsjtx_settings().await {
            log("wsjtx", &format!("settings not written: {}", err_text(&e)));
        }
        // asked again: a rigctld may have died while the settings were written
        if self.st().may_be_keyed {
            self.st().wsjtx_deferred = true;
            return Ok(());
        }
        self.p.start_wsjtx(&exe);
        {
            // a fresh one owes no restart, for the radio's return or for a new rigctld
            let mut s = self.st();
            s.wsjtx_seen = true;
            s.wsjtx_owed = false;
            s.need_wsjtx = false;
            s.radio_down = false;
        }
        self.set("wsjtx", "ok", Some("started"));
        Ok(())
    }

    // ── drive: the radio's transmit level, and the presses the server asks for ────────────────────────────────────
    pub async fn drive_step(&self) -> Result<u64> {
        let device = self.playback();
        let on = self.st().station_on;
        let Some(device) = device.filter(|_| on && self.on("drive")) else {
            self.set("drive", "off", None);
            return Ok(5000);
        };
        let r: Result<u64> = async {
            let vol = self.p.volume_get(&device).await?;
            if vol < 0.0 {
                self.set(
                    "drive",
                    "waiting",
                    Some(&format!("no playback device named like {device}")),
                );
                return Ok(30_000);
            }
            let due = {
                let mut s = self.st();
                if self.now() >= s.next_hold {
                    s.next_hold = self.now() + 5000;
                    true
                } else {
                    false
                }
            };
            if due {
                let h = self.p.hold(false).await.unwrap_or(None);
                self.st().hold = h;
            }
            let hold = self.st().hold;
            let body = json!({ "volume": js_round(vol * 1000.0) / 1000.0, "hold": hold });
            let v = self
                .client
                .call_value("/api/wsjtx/audio", Body::Json(body), 5000)
                .await?;
            let r: AudioReply = serde_json::from_value(v).unwrap_or_default();
            if let Some(v) = r.volume {
                self.p.volume_set(&device, v).await?;
            }
            if r.tick_hold == Some(true) {
                let h = self.p.hold(true).await.unwrap_or(None);
                self.st().hold = h;
            }
            if let Some(hz) = r.tx_df.filter(|h| *h != 0.0) {
                let res = self
                    .p
                    .set_tx_df(hz.round() as u32)
                    .await
                    .unwrap_or_else(|e| err_text(&e));
                log_change("drive.txdf", &format!("Tx frequency {} Hz: {res}", num(hz)));
            }
            if r.enable_tx == Some(true) && !self.st().quitting {
                let res = self
                    .p
                    .press_enable_tx()
                    .await
                    .unwrap_or_else(|e| err_text(&e));
                log("drive", &format!("Enable Tx asked by the server: {res}"));
            }
            if r.restart_rig == Some(true) && self.manage() {
                self.restart_radio_link().await?;
            } else if r.start_wsjtx == Some(true) && self.manage() {
                self.start_wsjtx_from_site().await?;
            }
            if r.restart_wsjtx == Some(true) {
                self.restart_wsjtx("keyed with 0 W out: no audio reaching the radio", false)
                    .await?;
            }
            self.server_ok();
            self.set(
                "drive",
                "ok",
                Some(&format!("level {}%", num(js_round(vol * 100.0)))),
            );
            Ok(match r.poll_ms {
                Some(p) if p > 0.0 => p as u64,
                _ => 5000,
            })
        }
        .await;
        match r {
            Ok(v) => Ok(v),
            Err(e) => {
                self.set("drive", "error", Some(&err_text(&e)));
                Ok(10_000)
            }
        }
    }

    /// No receive audio from a sound card that is there (`station/src/agent.ts`, `audio`): WSJT-X halted, the radio
    /// confirmed on receive, WSJT-X closed, the guard closed, the sound card restarted and its result waited for, WSJT-X
    /// started again; 'ok' only once audio comes again. Nothing this app does keys meanwhile. Never while keyed or
    /// sending a picture; at most every 10 min and 3 times an hour; only where the platform can restart a card.
    pub async fn sound_card_dead(&self, device: &str) {
        let now = self.now();
        if !self.p.can_restart_sound_card() || !self.manage() {
            return;
        }
        {
            let s = self.st();
            if s.recovering || now < s.next_card_try || s.keying {
                return;
            }
        }
        if self.picture_active() {
            return;
        }
        let secs = (now - self.st().audio_at) / 1000;
        let many = {
            let mut s = self.st();
            s.card_restarts.retain(|t| now - *t < 3_600_000);
            if s.card_restarts.len() >= 3 {
                s.next_card_try = now + 60_000;
                true
            } else if s.keying {
                return;
            } else {
                // from here nothing this app does keys (ptt refuses), and the guard closes so nothing else reaches rigctld
                s.recovering = true;
                s.card_restarts.push(now);
                false
            }
        };
        if many {
            // (the same words each time: every change of the job is an event on the server)
            self.set("audio", "error", Some(&format!("no receive audio from {device}, and it stopped 3 times in the last hour: turn the radio off and on")));
            return;
        }
        // put back however the restart ends, a panic included (the loops outlive one)
        let rec = Recovery(self);
        self.guard.close();
        log(
            "audio",
            &format!(
                "no receive audio from {device} for {secs} s with the radio connected: restarting its sound card"
            ),
        );
        self.set(
            "audio",
            "restarting",
            Some(&format!("no receive audio for {secs} s")),
        );
        let wsjtx = self.wsjtx_exe().is_some();
        let (state, why) = self.card_restart(device, secs, wsjtx).await;
        drop(rec);
        self.guard_up().await;
        if wsjtx {
            let _ = self.start_wsjtx().await;
        }
        self.set("audio", state, Some(&why));
    }

    async fn card_restart(&self, device: &str, secs: i64, wsjtx: bool) -> (&'static str, String) {
        if wsjtx {
            self.halt_and_close_wsjtx().await;
        }
        let _ = self.p.noise_stop().await;
        self.st().noise_started = false;
        // the sound card is only touched with the radio known to be on receive, and no picture on its way
        if self.has_rig() {
            self.set_keyed(&mut self.st());
            self.unkey_within(Duration::from_secs(5)).await;
        }
        if (self.has_rig() && self.st().may_be_keyed) || self.st().keying || self.picture_active() {
            return ("error", "the radio did not confirm it is on receive: the sound card was not restarted. Turn the radio off and on".into());
        }
        let why = self
            .p
            .restart_sound_card()
            .await
            .unwrap_or_else(|| "not possible on this computer".into());
        if !why.is_empty() {
            return (
                "error",
                format!("the sound card could not be restarted: {why}. Turn the radio off and on"),
            );
        }
        // WSJT-X opens the card again only once Windows lists it again
        let port = self
            .st()
            .config
            .radio
            .as_ref()
            .map(|r| r.port.clone())
            .unwrap_or_default();
        let mut back = false;
        for _ in 0..15 {
            back = self
                .p
                .radio_present(&port, Some(device))
                .await
                .unwrap_or(false);
            if back {
                break;
            }
            self.sleep(2000).await;
        }
        if !back {
            return (
                "error",
                "the sound card did not come back after its restart: turn the radio off and on"
                    .into(),
            );
        }
        let mut s = self.st();
        s.audio_at = 0;
        s.card_wait = Some(secs);
        drop(s);
        (
            "restarted",
            format!(
                "sound card restarted at {} UTC after {secs} s without receive audio: waiting for audio",
                hhmm(self.now())
            ),
        )
    }

    // ── noise: the receive audio meter ───────────────────────────────────────────────────────────────────────────
    pub async fn noise_step(&self) -> Result<u64> {
        if self.st().recovering {
            return Ok(1000);
        }
        let device = self.capture();
        let (on, listen) = {
            let s = self.st();
            (s.station_on, s.sstv_listen)
        };
        let noise_on = self.on("noise");
        // the capture also feeds SSTV pictures: it runs while either wants it, the meter is posted only for the Noise page
        let Some(device) = device.filter(|_| on && (noise_on || listen)) else {
            let started = self.st().noise_started;
            if started {
                let _ = self.p.noise_stop().await;
                self.st().noise_started = false;
            }
            let waited = {
                let mut s = self.st();
                s.audio_at = 0;
                s.card_wait.take().is_some()
            };
            if waited {
                self.set("audio", "off", None);
            }
            self.set("noise", "off", None);
            return Ok(5000);
        };
        let mut d = self.p.noise_drain().await.ok();
        if let Some(dr) = d.as_ref().filter(|_| self.st().noise_started) {
            let now = self.now();
            let (dead, back, failed) = {
                let mut s = self.st();
                let back = s.card_wait.filter(|_| !dr.blocks.is_empty());
                if back.is_some() {
                    s.card_wait = None;
                }
                if !dr.blocks.is_empty() || s.audio_at == 0 {
                    s.audio_at = now;
                }
                let dead = now - s.audio_at > AUDIO_DEAD_MS;
                let failed = dead && s.card_wait.take().is_some();
                (dead, back, failed)
            };
            if let Some(secs) = back {
                self.set("audio", "ok", Some(&format!("receive audio back at {} UTC after a sound card restart ({secs} s without)", hhmm(now))));
            }
            if failed {
                self.set("audio", "error", Some("the sound card was restarted but still sends no receive audio: turn the radio off and on"));
            }
            if dead {
                self.sound_card_dead(&device).await;
                return Ok(1000);
            }
        }
        let start = {
            let s = self.st();
            (!s.noise_started || d.as_ref().is_some_and(|d| d.idle_ms > 10_000))
                && self.now() >= s.next_noise_start
        };
        if start {
            let e = self
                .p
                .noise_start(&device)
                .await
                .unwrap_or_else(|x| err_text(&x));
            let started = e.is_empty();
            {
                let mut s = self.st();
                s.noise_started = started;
                s.next_noise_start = self.now() + 30_000;
            }
            log_change(
                "noise.device",
                &if started {
                    format!("listening to {device}")
                } else {
                    format!("could not listen: {e}")
                },
            );
            d = self.p.noise_drain().await.ok();
        }
        let started = self.st().noise_started;
        if !noise_on {
            self.set(
                "noise",
                if started { "ok" } else { "waiting" },
                Some("listening for SSTV only"),
            );
            return Ok(1000);
        }
        let blocks = d
            .as_ref()
            .map(|d| serde_json::to_string(&d.blocks).unwrap_or_else(|_| "[]".into()))
            .unwrap_or_else(|| "[]".into());
        let body = format!(
            "{{\"sent\":{},\"device\":{},\"error\":{},\"blocks\":{}}}",
            self.now(),
            serde_json::to_string(d.as_ref().map(|d| d.device.as_str()).unwrap_or(""))?,
            serde_json::to_string(d.as_ref().map(|d| d.error.as_str()).unwrap_or(""))?,
            blocks
        );
        match self
            .client
            .call_value("/api/noise/audio", Body::Raw(body), 5000)
            .await
        {
            Ok(v) => {
                let r: PollReply = serde_json::from_value(v).unwrap_or_default();
                self.server_ok();
                let why = d
                    .as_ref()
                    .map(|d| d.error.clone())
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| "the device is not there".into());
                if started {
                    self.set("noise", "ok", None);
                } else {
                    self.set("noise", "waiting", Some(&why));
                }
                Ok(match r.poll_ms {
                    Some(p) if p > 0.0 => p as u64,
                    _ => 1000,
                })
            }
            Err(e) => {
                self.set("noise", "error", Some(&err_text(&e)));
                Ok(5000)
            }
        }
    }

    // ── SSTV ─────────────────────────────────────────────────────────────────────────────────────────────────────
    /// WSJT-X's own transmit level (its Pwr slider, [Common] OutAttenuation in tenths of a dB), so a picture drives the
    /// radio as FT8 does at the same Windows playback level. 1 when it cannot be read.
    pub fn wsjtx_gain(&self) -> f64 {
        let Ok(bytes) = std::fs::read(self.p.wsjtx_ini()) else {
            return 1.0;
        };
        let text = String::from_utf8_lossy(&bytes);
        let Some(raw) = ini_value(&text, "Common", "OutAttenuation") else {
            return 1.0;
        };
        let t = raw.trim();
        let v = if t.is_empty() {
            0.0
        } else {
            t.parse::<f64>().unwrap_or(f64::NAN)
        };
        if v.is_finite() && (0.0..=999.0).contains(&v) {
            10f64.powf(-v / 200.0)
        } else {
            1.0
        }
    }

    /// PTT over the station's rigctld: 'T 1' or 'T 0', then read back. True when the radio says it took it.
    pub async fn ptt(&self, on: bool) -> bool {
        self.ptt_heard(on).await.0
    }

    /// [`Self::ptt`], and whether a 'T 1' that did not take got no answer: the radio may still carry it out, so its PTT
    /// was watched for a while, and it still may not be sure.
    async fn ptt_heard(&self, on: bool) -> (bool, bool) {
        let want = if on { "1" } else { "0" };
        let re = regex::Regex::new(r"RPRT -?\d+").unwrap();
        let mut unheard = false;
        let _keying = if on {
            let mut s = self.st();
            // (nothing keys while the sound card is restarted: see sound_card_dead)
            if s.rig_stopping > 0 || s.recovering {
                return (false, false);
            }
            self.set_keyed(&mut s);
            s.keying = true;
            s.ptt_unreadable = 0;
            drop(s);
            Some(Keying(self))
        } else {
            None
        };
        for n in 0..3 {
            // a stop that came in meanwhile wins: nothing more is tried towards keying after its unkey
            if on && (self.st().sstv_stopping || self.st().rig_stopping > 0 || self.st().recovering)
            {
                break;
            }
            // 'T 1' is sent once only: one with no answer may still be carried out, and a second would key again after
            // whatever unkeyed the first. The reading is asked for up to three times. ('T 0' is repeated.)
            if !on || n == 0 {
                let said = self
                    .rig(&[&format!("T {want}")], |t| re.is_match(t), 3000)
                    .await;
                // (-5 is Hamlib's time out, -6 its input or output error: the radio may have had the command)
                let lost = match &said {
                    Ok(t) => t.contains("RPRT -5") || t.contains("RPRT -6"),
                    // (nothing listening: the command never left)
                    Err(e) => !e
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused),
                };
                unheard |= on && lost;
                if on {
                    // again: an unkey that ran while this 'T 1' was on its way saw receive
                    self.set_keyed(&mut self.st());
                }
                if said.is_err() {
                    continue;
                }
            }
            // rigctld answers from its memory of our own command for half a second: only after that is it the radio's
            // word (not `self.sleep`, which a test may skip)
            if !on {
                self.settle().await;
            }
            if self.reads_ptt(want).await {
                if !on {
                    let mut s = self.st();
                    self.off_key(&mut s);
                }
                return (true, false);
            }
        }
        if unheard {
            let _ = self.rig(&["T 0"], |t| t.contains("RPRT"), 3000).await;
            self.watch_late_key().await;
        }
        (false, unheard)
    }

    /// While the radio may still be keyed and no picture is going out: 'T 0' (never anything else that writes), read
    /// back. Runs every few seconds, and at once when rigctld starts or the radio answers again.
    pub async fn unkey_step(&self) -> Result<u64> {
        if self.st().may_be_keyed && !self.picture_active() {
            self.unkey_once().await;
            self.revive_rigctld().await;
        }
        let (start, owed) = {
            let s = self.st();
            let waited = s.wsjtx_deferred && !s.may_be_keyed;
            (
                (waited || s.wsjtx_owed) && s.rig_stopping == 0,
                s.wsjtx_owed,
            )
        };
        // (a failed look: asked again)
        if start && let Ok(running) = self.p.processes(self.p.wsjtx_image()).await {
            {
                let mut s = self.st();
                s.wsjtx_deferred = false;
                s.wsjtx_owed = false;
            }
            if running.is_empty() {
                self.start_wsjtx().await?;
            } else if owed {
                self.st().wsjtx_seen = true;
                self.set("wsjtx", "ok", Some("already running"));
            }
        }
        Ok(3000)
    }

    /// The radio may be keyed and the station is stopped, so no rigctld runs: one is started for the unkey alone, and
    /// stopped again. (While the station runs, [`Self::rig_step`] starts it.)
    async fn revive_rigctld(&self) {
        let port = {
            let s = self.st();
            let radio = s.config.radio.as_ref().filter(|r| r.model != 0);
            let manage = s.config.wsjtx.as_ref().and_then(|w| w.manage) != Some(false);
            if !s.may_be_keyed
                || !manage
                // (one wanted while the station is off, after Restart radio, has no watchdog but this)
                || (s.rig_wanted && s.station_on)
                || s.rig_stopping > 0
                || s.reviving
                || s.rigctld_exe.is_none()
                || self.now() < s.next_revive
            {
                return;
            }
            let Some(radio) = radio else { return };
            radio.port.clone()
        };
        if self.rigctld_running().await {
            if !self.rigctld_silent().await {
                return;
            }
            // one that is hung can never unkey: it goes, as rig_step does with it while the station runs
            for pid in self.rigctld_pids().await {
                self.p.kill(pid);
            }
        }
        // a serial port that is not there cannot be spoken to
        if !self.p.radio_present(&port, None).await.unwrap_or(false) {
            return;
        }
        {
            let mut s = self.st();
            if s.reviving || (s.rig_wanted && s.station_on) {
                return;
            }
            s.reviving = true;
            s.next_revive = self.now() + 30_000;
        }
        log(
            "rigctld",
            "the radio may still be keyed: rigctld for the unkey",
        );
        self.spawn_rigctld();
        let ms = self.rig_settle_ms.load(Ordering::SeqCst);
        let limit = Duration::from_secs(6) * ms as u32 / 600 + Duration::from_millis(200);
        let end = tokio::time::Instant::now() + limit;
        while self.st().may_be_keyed && tokio::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(ms.max(10))).await;
            self.unkey_once().await;
        }
        // (a station that started meanwhile keeps it)
        let child = {
            let mut s = self.st();
            s.reviving = false;
            if s.rig_wanted {
                return;
            }
            s.rig_child.take()
        };
        if let Some(Some(k)) = child.map(|c| c.kill) {
            let _ = k.send(());
        }
        self.set("rigctld", "off", None);
    }

    fn picture_active(&self) -> bool {
        let s = self.st();
        s.sstv_starting
            || s.sstv
                .as_ref()
                .is_some_and(|x| x.state == SstvState::Playing)
    }

    async fn settle(&self) {
        // (not `self.sleep`, which a test may skip)
        let ms = self.rig_settle_ms.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    /// One 'T 0' and a read back. False when there is no rigctld to ask.
    async fn unkey_once(&self) -> bool {
        let taken = match self.rig(&["T 0"], |t| t.contains("RPRT"), 3000).await {
            Err(e) => {
                return !e
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
            }
            Ok(t) => t,
        };
        let refused: i32 = taken
            .split("RPRT ")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .and_then(|c| c.parse().ok())
            .unwrap_or(-1);
        // past rigctld's memory of the command (see ptt)
        self.settle().await;
        // the radio is asked also when it refused: one that reads receive is on receive
        let Ok(said) = self.rig(&["t"], |x| x.contains('\n'), 3000).await else {
            return true;
        };
        let said = said.trim().split('\n').next().unwrap_or("").trim();
        let mut s = self.st();
        if s.keying {
            return true;
        }
        s.said_keyed = said == "1";
        // (-4 and -11: Hamlib 4.7.1 rig.h RIG_ENIMPL and RIG_ENAVAIL, a radio or setup with no PTT over CAT)
        let no_ptt = refused == -4 || refused == -11;
        if said != "0" && refused != 0 && !(said.starts_with("RPRT") && no_ptt) {
            s.ptt_unreadable = 0;
            s.unkey_refused += 1;
            s.refused_code = refused;
            if s.unkey_refused == 3 {
                let why = refusal(&s);
                if !s.problems.iter().any(|p| p == why) {
                    s.problems.push(why.to_string());
                }
                drop(s);
                log("rigctld", why);
            }
            return true;
        }
        if said == "0" {
            s.ptt_unreadable = 0;
            self.off_key(&mut s);
            s.ptt_unknown = false;
            s.problems.retain(|p| p != PTT_UNREADABLE);
            drop(s);
            log("rigctld", "the radio is back on receive");
        } else if said.starts_with("RPRT") {
            s.ptt_unreadable += 1;
            if s.ptt_unreadable >= 5 {
                // this radio cannot say: 'T 0' was taken each time, or it has no PTT over CAT at all
                s.ptt_unreadable = 0;
                self.off_key(&mut s);
                s.ptt_unknown = true;
                if !s.problems.iter().any(|p| p == PTT_UNREADABLE) {
                    s.problems.push(PTT_UNREADABLE.to_string());
                }
                drop(s);
                log("rigctld", PTT_UNREADABLE);
            }
        } else {
            s.ptt_unreadable = 0;
        }
        true
    }

    /// [`Self::unkey_once`] until the radio reads receive, for `limit` at most; not while a picture goes out, unless
    /// the radio link is stopping (the picture has been ended then).
    async fn unkey_within(&self, limit: Duration) {
        // (the limits are for the real wait of 600 ms: a test that shortens it shortens them alike)
        let ms = self.rig_settle_ms.load(Ordering::SeqCst);
        let end = tokio::time::Instant::now() + limit * ms as u32 / 600;
        while tokio::time::Instant::now() < end {
            let wanted = self.st().may_be_keyed;
            if !wanted || (self.st().rig_stopping == 0 && self.picture_active()) {
                return;
            }
            if !self.unkey_once().await {
                return;
            }
            if self.st().may_be_keyed {
                self.settle().await;
            }
        }
    }

    /// [`Self::unkey_step`] as soon as a rigctld just started can be listening.
    fn unkey_soon(&self) {
        let me = self.me.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Some(a) = me.upgrade() {
                let _ = a.unkey_step().await;
            }
        });
    }

    async fn reads_ptt(&self, want: &str) -> bool {
        let said = self.rig(&["t"], |x| x.contains('\n'), 3000).await;
        said.is_ok_and(|t| t.trim().split('\n').next().unwrap_or("").trim() == want)
    }

    /// Short enough that the server still hears from this app in time (10 s).
    async fn watch_late_key(&self) {
        let watch = self.late_watch_ms.load(Ordering::SeqCst);
        let end = tokio::time::Instant::now() + Duration::from_millis(watch);
        // (a stop ends it: sstv_abort unkeys once more when this is over)
        while tokio::time::Instant::now() < end && !self.st().sstv_stopping {
            if self.reads_ptt("1").await {
                log("sstv", "the radio keyed late: switching it back to receive");
                let _ = self.rig(&["T 0"], |t| t.contains("RPRT"), 3000).await;
            }
            tokio::time::sleep(Duration::from_millis((watch / 10).max(1))).await;
        }
    }

    /// Back to receive after a picture that did not start: `why`, and that the radio may still be keyed when it is.
    async fn unkeyed(&self, why: &str) -> String {
        if self.ptt(false).await {
            why.to_string()
        } else {
            format!("{why}; the radio did not confirm it went back to receive")
        }
    }

    /// End the picture: the unkey and the sound stop run together, so a stuck stop cannot delay the unkey.
    pub async fn sstv_end(&self, state: SstvState, why: Option<&str>) {
        let path = {
            let s = self.st();
            match &s.sstv {
                Some(x) if x.state == SstvState::Playing => x.path.clone(),
                _ => return,
            }
        };
        // the unkey never waits on the audio: a stuck stop must not leave the radio keyed
        let (_, off) = tokio::join!(self.p.play_stop(), self.ptt(false));
        let (id, error) = {
            let mut s = self.st();
            let Some(x) = s.sstv.as_mut() else { return };
            x.state = state;
            x.error = if off {
                why.map(str::to_string)
            } else {
                Some(format!(
                    "{}the radio did not confirm it went back to receive",
                    why.map(|w| format!("{w}; ")).unwrap_or_default()
                ))
            };
            (x.id, x.error.clone())
        };
        log(
            "sstv",
            &format!(
                "picture {id} {}{}",
                state.word(),
                error.map(|e| format!(": {e}")).unwrap_or_default()
            ),
        );
        let _ = std::fs::remove_file(path);
    }

    pub async fn sstv_start(&self, job: &SstvJobInfo) {
        struct Starting<'a>(&'a Agent);
        impl Drop for Starting<'_> {
            fn drop(&mut self) {
                self.0.st().sstv_starting = false;
            }
        }
        self.st().sstv_starting = true;
        let _g = Starting(self);
        self.sstv_start_inner(job).await;
    }

    async fn sstv_start_inner(&self, job: &SstvJobInfo) {
        let device = self.playback();
        // a name of its own: a second station app on this computer (an old one, a test) must not take the file away
        // between the key and the sound
        static PICTURES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "w1giv-sstv-{}-{}-{}.wav",
            job.id,
            std::process::id(),
            PICTURES.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        self.st().sstv = Some(Sstv {
            id: job.id,
            state: SstvState::Playing,
            error: None,
            started_at: self.now(),
            seconds: job.seconds,
            path: path.clone(),
        });
        let started_at = self.st().sstv.as_ref().map(|s| s.started_at);
        // the app may be stopping, or the picture ended, while this awaited: then nothing keys, and a key already sent
        // comes off
        let gone = || {
            let s = self.st();
            s.sstv_stopping
                || !s.sstv.as_ref().is_some_and(|x| {
                    x.id == job.id
                        && Some(x.started_at) == started_at
                        && x.state == SstvState::Playing
                })
        };
        let fail = |why: &str| {
            if let Some(s) = self.st().sstv.as_mut() {
                s.state = SstvState::Error;
                s.error = Some(why.to_string());
            }
            log("sstv", &format!("picture {} not sent: {why}", job.id));
            let _ = std::fs::remove_file(&path);
        };
        let Some(device) = device else {
            return fail("no playback device set for the radio");
        };
        let mut wav = match self
            .client
            .bytes(&format!("/api/sstv/agent/wav/{}", job.id), 30_000)
            .await
        {
            Ok(w) => w,
            Err(e) => return fail(&format!("could not fetch it: {}", err_text(&e))),
        };
        if gone() {
            return;
        }
        let at = wav.windows(4).position(|w| w == b"data");
        let Some(at) = at.filter(|_| wav.len() >= 4 && &wav[..4] == b"RIFF") else {
            return fail("the server sent something that is not a WAV file");
        };
        let g = self.wsjtx_gain();
        if g < 1.0 {
            let mut i = at + 8;
            while i + 1 < wav.len() {
                let v = i16::from_le_bytes([wav[i], wav[i + 1]]);
                let n = js_round(v as f64 * g).clamp(-32768.0, 32767.0) as i16;
                wav[i..i + 2].copy_from_slice(&n.to_le_bytes());
                i += 2;
            }
        }
        if let Err(e) = std::fs::write(&path, &wav) {
            return fail(&err_text(&e.into()));
        }
        if gone() {
            // a stop that came before the file was there could not remove it
            let _ = std::fs::remove_file(&path);
            return;
        }
        // nothing keys for a picture that cannot be played
        match self.p.play_check(&device, &path.to_string_lossy()).await {
            Ok(why) if why.is_empty() => {}
            Ok(why) => return fail(&why),
            Err(e) => return fail(&err_text(&e)),
        }
        if gone() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        // fetching took a while and nothing was asked meanwhile: Stop may have been pressed. Without the site's word
        // nothing keys
        let mut ask = self.sstv_report();
        ask["playing"] = json!({ "id": job.id, "state": SstvState::Playing.word() });
        let cancel = match self
            .client
            .call_value("/api/sstv/agent", Body::Json(ask), 3000)
            .await
        {
            Err(e) => {
                return fail(&format!(
                    "the server did not say it may still go out: {}",
                    err_text(&e)
                ));
            }
            // an answer that cannot be read (a proxy's page, an empty body) is no word at all
            Ok(v) if !v.is_object() => {
                return fail(
                    "the server did not say it may still go out: its answer cannot be read",
                );
            }
            Ok(v) => v["cancel"].as_f64() == Some(job.id as f64),
        };
        // the server was heard from: the 10 s of a picture and the 60 s of the Halt start again
        self.st().sstv_ok = self.now();
        self.server_ok();
        if gone() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if cancel {
            if let Some(s) = self.st().sstv.as_mut() {
                s.state = SstvState::Stopped;
                s.error = Some("stopped from the site".into());
            }
            log(
                "sstv",
                &format!(
                    "picture {} stopped from the site before it was keyed",
                    job.id
                ),
            );
            let _ = std::fs::remove_file(&path);
            return;
        }
        let (keyed, unheard) = self.ptt_heard(true).await;
        if !keyed {
            // an error is never taken at its word by the server: it unkeys, reads back, and rescues if it must
            let why = if unheard {
                "the radio did not key (rigctld), and the key command got no answer: it is not sure the radio stays on receive"
            } else {
                "the radio did not key (rigctld)"
            };
            return fail(&self.unkeyed(why).await);
        }
        if gone() {
            self.ptt(false).await;
            return;
        }
        // keyed from here: a player that hangs is not waited for
        let file = path.to_string_lossy().into_owned();
        let (e, hung) = match self.player(self.p.play_start(&device, &file)).await {
            Some(r) => (r.unwrap_or_else(|x| err_text(&x)), false),
            None => ("the player did not start the picture".to_string(), true),
        };
        if !e.is_empty() {
            fail(&self.unkeyed(&e).await);
            if hung {
                // it may still start: stopped, without waiting for that either
                let p = self.p.clone();
                tokio::spawn(async move {
                    let _ = p.play_stop().await;
                });
            }
            return;
        }
        if gone() {
            // the unkey never waits on the audio
            let _ = tokio::join!(self.p.play_stop(), self.ptt(false));
            return;
        }
        log(
            "sstv",
            &format!(
                "picture {}: keyed, playing {} s at {} dB",
                job.id,
                num(job.seconds),
                num(js_round(20.0 * g.log10() * 10.0) / 10.0)
            ),
        );
    }

    /// What every SSTV poll says of this app.
    fn sstv_report(&self) -> Value {
        let (listening, on) = {
            let s = self.st();
            (s.sstv_listen && s.noise_started, s.station_on)
        };
        let can_play = self.playback().is_some() && self.manage() && on;
        json!({ "listening": listening, "canPlay": can_play, "device": self.capture().unwrap_or_default() })
    }

    /// The sound player or recorder, given 5 s: while a picture is keyed nothing may wait on one that hangs.
    async fn player<T>(&self, call: impl std::future::Future<Output = T>) -> Option<T> {
        // (the limit is for the real wait of 600 ms: a test that shortens it shortens this alike)
        let ms = self.rig_settle_ms.load(Ordering::SeqCst);
        let limit = (Duration::from_secs(5) * ms as u32 / 600).max(Duration::from_millis(100));
        tokio::time::timeout(limit, call).await.ok()
    }

    pub async fn sstv_step(&self) -> Result<u64> {
        let playing_now = self
            .st()
            .sstv
            .as_ref()
            .filter(|s| s.state == SstvState::Playing)
            .map(|s| (s.started_at, s.seconds));
        if let Some((started, seconds)) = playing_now {
            let st = self
                .player(self.p.play_state())
                .await
                .and_then(Result::ok)
                .unwrap_or(crate::platform::PlayState {
                    playing: false,
                    error: "the player did not answer".into(),
                });
            if !st.playing {
                self.sstv_end(
                    if st.error.is_empty() {
                        SstvState::Done
                    } else {
                        SstvState::Error
                    },
                    Some(st.error.as_str()).filter(|e| !e.is_empty()),
                )
                .await;
            } else if (self.now() - started) as f64 > (seconds + 10.0) * 1000.0 {
                self.sstv_end(SstvState::Error, Some("it ran past its length"))
                    .await;
            }
        }
        let playing: Option<Value> = self.st().sstv.as_ref().map(|s| {
            let mut m = Map::new();
            m.insert("id".into(), json!(s.id));
            m.insert("state".into(), json!(s.state.word()));
            if let Some(e) = &s.error {
                m.insert("error".into(), json!(e));
            }
            Value::Object(m)
        });
        let playing_state = self.st().sstv.as_ref().map(|s| s.state);
        let mut body = self.sstv_report();
        if let Some(p) = &playing {
            body["playing"] = p.clone();
        }
        let r: SstvReply = match self
            .client
            .call_value("/api/sstv/agent", Body::Json(body), 5000)
            .await
        {
            Ok(v) => {
                let mut s = self.st();
                s.sstv_ok = self.now();
                drop(s);
                self.server_ok();
                serde_json::from_value(v).unwrap_or_default()
            }
            Err(_) => {
                // the site is the operator's control: without it a picture stops within 10 s
                let (is_playing, ok_at) = {
                    let s = self.st();
                    (
                        s.sstv
                            .as_ref()
                            .is_some_and(|x| x.state == SstvState::Playing),
                        s.sstv_ok,
                    )
                };
                if is_playing && self.now() - ok_at > 10_000 {
                    self.sstv_end(SstvState::Stopped, Some("the server stopped answering"))
                        .await;
                }
                let still = self
                    .st()
                    .sstv
                    .as_ref()
                    .is_some_and(|x| x.state == SstvState::Playing);
                return Ok(if still { 1000 } else { 5000 });
            }
        };
        // a finished picture is reported once, then forgotten
        if playing.is_some() && playing_state != Some(SstvState::Playing) {
            self.st().sstv = None;
        }
        if let Some(c) = r.cancel.filter(|c| *c != 0) {
            let hit = self
                .st()
                .sstv
                .as_ref()
                .is_some_and(|s| s.state == SstvState::Playing && s.id == c);
            if hit {
                self.sstv_end(SstvState::Stopped, Some("stopped from the site"))
                    .await;
            }
        }
        if let Some(job) = &r.job
            && self.st().sstv.is_none()
        {
            self.sstv_start(&SstvJobInfo {
                id: job.id,
                seconds: job.seconds,
            })
            .await;
        }
        let (listen, started) = {
            let mut s = self.st();
            s.sstv_listen = r.listen == Some(true);
            (s.sstv_listen, s.noise_started)
        };
        if started {
            let pcm = self.player(self.p.pcm_drain()).await;
            let pcm = pcm.and_then(Result::ok).unwrap_or_default();
            if listen && !pcm.is_empty() {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let _ = self
                    .client
                    .call_value(
                        "/api/sstv/agent/audio",
                        Body::Json(json!({ "rate": 12_000, "pcm": STANDARD.encode(&pcm) })),
                        10_000,
                    )
                    .await;
            }
        }
        let is_playing = self
            .st()
            .sstv
            .as_ref()
            .is_some_and(|x| x.state == SstvState::Playing);
        let word = if is_playing {
            "sending"
        } else if listen {
            if started { "listening" } else { "waiting" }
        } else {
            "off"
        };
        self.set("sstv", word, None);
        Ok(if is_playing {
            1000
        } else {
            match r.poll_ms {
                Some(p) if p > 0.0 => p as u64,
                _ => 3000,
            }
        })
    }

    /// The app is stopping (an update, a signal): never leave the radio keyed.
    pub async fn sstv_abort(&self) {
        let starting = {
            let mut s = self.st();
            s.sstv_stopping = true;
            s.sstv_starting
        };
        let playing = self
            .st()
            .sstv
            .as_ref()
            .is_some_and(|s| s.state == SstvState::Playing);
        if playing {
            self.sstv_end(SstvState::Stopped, Some("the station app stopped"))
                .await;
        }
        if starting {
            // a key sent while this stop ran could reach rigctld after our unkey: wait for it, then unkey once more.
            // Keying makes no new try once stopping is set, so the one under way ends within 9 s: 'T 1', one
            // reading and a 'T 0', 3 s each at most
            for _ in 0..500 {
                if !self.st().sstv_starting {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            self.ptt(false).await;
        } else if self.st().may_be_keyed {
            self.ptt(false).await;
        }
    }

    /// The app stops. A picture ends. Where WSJT-X and rigctld go with it (the Linux image, a logoff), WSJT-X is
    /// halted and the radio read back on receive first: nothing may transmit after this.
    pub async fn shutdown(&self, everything_dies: bool) {
        self.st().quitting = true;
        if !everything_dies {
            self.sstv_abort().await;
            return;
        }
        let _stopping = self.stopping();
        // (the Halt is polled first and waits for nothing)
        tokio::join!(self.halt_before_rig_stop(), self.sstv_abort());
        if !self.has_rig() {
            return;
        }
        self.set_keyed(&mut self.st());
        let end = tokio::time::Instant::now() + Duration::from_secs(10);
        while self.st().may_be_keyed && tokio::time::Instant::now() < end {
            self.unkey_once().await;
            if self.st().may_be_keyed {
                self.settle().await;
            }
        }
        if self.st().may_be_keyed {
            log(
                "station",
                "stopping with the radio not confirmed on receive",
            );
        }
    }

    // ── control link ─────────────────────────────────────────────────────────────────────────────────────────────
    // Its own check of the server every 15 s (the other jobs may all be off, and hello waits on a device scan), so a
    // Halt comes only from 60 s without any answer. The Halt is pressed again every 5 s until it works.
    pub async fn link_step(&self) -> Result<u64> {
        if self.now() - self.st().last_server_ok >= 15_000
            && self
                .client
                .call_value("/api/station/beat", Body::Json(json!({})), 5000)
                .await
                .is_ok()
        {
            self.server_ok(); // else counted below
        }
        let (halted, last) = {
            let s = self.st();
            (s.halted_for_outage, s.last_server_ok)
        };
        if halted || self.now() - last < 60_000 {
            return Ok(5000);
        }
        if self.wsjtx_exe().is_none() || !self.wsjtx_may_run().await {
            return Ok(5000);
        }
        let secs = num(js_round((self.now() - last) as f64 / 1000.0));
        match self.p.press_halt_tx().await {
            // only a press counts: "no WSJT-X window" (no button found) pressed nothing
            Ok(r) if r.starts_with("pressed") => {
                self.st().halted_for_outage = true;
                // "pressed" proves Enable Tx off, not a radio on receive
                self.unkey_after_halt();
                log(
                    "link",
                    &format!("no answer from the server for {secs} s: Halt Tx in WSJT-X ({r})"),
                );
            }
            // once per change, not every 5 s (so without the seconds); server_ok forgets it for the next silence
            r => {
                self.unkey_after_halt();
                log_change(
                    "link.halt",
                    &format!(
                        "no answer from the server: Halt Tx did not work ({}), trying again every 5 s",
                        r.unwrap_or_else(|e| err_text(&e))
                    ),
                )
            }
        }
        Ok(5000)
    }

    /// The server is gone and Halt was tried: nothing may transmit now, so [`Self::unkey_step`] takes the key off.
    fn unkey_after_halt(&self) {
        if self.has_rig() {
            self.set_keyed(&mut self.st());
        }
    }

    // ── CI-V bus ─────────────────────────────────────────────────────────────────────────────────────────────────
    pub async fn civ_step(&self) -> Result<u64> {
        let c = self.st().config.civ.clone();
        let key = serde_json::to_string(&c)?;
        if key != self.st().civ_key {
            self.stop_civ().await;
            self.st().civ_key = key;
            if let Some(c) = c
                .as_ref()
                .filter(|c| !c.port.is_empty() && !c.radios.is_empty())
            {
                let (port, baud) = (c.port.clone(), c.baud.unwrap_or(1200));
                let (p1, p2, port1, port2) =
                    (self.p.clone(), self.p.clone(), port.clone(), port.clone());
                let bus = Arc::new(CivBus::new(
                    Arc::new(move |data, wait, until| {
                        let (p, port) = (p1.clone(), port1.clone());
                        Box::pin(
                            async move { p.serial_xfer(&port, baud, &data, wait, &until).await },
                        ) as BoxFut<_>
                    }),
                    Arc::new(move || {
                        let (p, port) = (p2.clone(), port2.clone());
                        Box::pin(async move {
                            let _ = p.serial_close(&port).await;
                        }) as BoxFut<_>
                    }),
                ));
                let mut radios = vec![];
                for r in &c.radios {
                    let me = self.me.clone();
                    let clock: Arc<dyn Fn() -> i64 + Send + Sync> =
                        Arc::new(move || me.upgrade().map(|a| a.now()).unwrap_or(0));
                    match CivRadio::new(bus.clone(), &r.model, r.address.as_deref(), clock) {
                        Ok(radio) => radios.push(CivEntry {
                            radio: Arc::new(radio),
                            tcp: r.tcp,
                            server: None,
                            listening: None,
                        }),
                        Err(e) => log("civ", &e.message),
                    }
                }
                let line = radios
                    .iter()
                    .map(|r| format!("{} on port {}", r.radio.model, r.tcp))
                    .collect::<Vec<_>>()
                    .join(", ");
                {
                    let mut s = self.st();
                    s.civ_radios = radios;
                    s.civ_port = Some(port.clone());
                }
                log("civ", &format!("CI-V bus on {port} at {baud} baud: {line}"));
            }
        }
        let n = self.st().civ_radios.len();
        if n == 0 {
            self.set("civ", "off", None);
            return Ok(10_000);
        }
        for i in 0..n {
            let (radio, tcp, has) = {
                let s = self.st();
                let r = &s.civ_radios[i];
                (r.radio.clone(), r.tcp, r.server.is_some())
            };
            if has {
                continue;
            }
            let served = serve_radio(radio, "0.0.0.0", tcp).await;
            let mut s = self.st();
            if let Some(r) = s.civ_radios.get_mut(i) {
                match served {
                    Ok(srv) => {
                        r.server = Some(srv);
                        r.listening = None;
                    }
                    Err(e) => r.listening = Some(format!("port {tcp} is taken: {e}")),
                }
            }
        }
        let radios: Vec<Arc<CivRadio>> = self
            .st()
            .civ_radios
            .iter()
            .map(|r| r.radio.clone())
            .collect();
        for r in &radios {
            if self.now() - r.state().at < 60_000 {
                continue;
            }
            let _ = r.get_freq().await;
        }
        let (ok, total, first, port) = {
            let s = self.st();
            let ok = s
                .civ_radios
                .iter()
                .filter(|r| r.radio.state().answering == Some(true))
                .count();
            let first = s
                .civ_radios
                .iter()
                .find(|r| r.radio.state().answering != Some(true))
                .map(|r| {
                    (
                        r.radio.model.clone(),
                        r.listening
                            .clone()
                            .or(r.radio.state().detail)
                            .unwrap_or_else(|| "not asked yet".into()),
                    )
                });
            (
                ok,
                s.civ_radios.len(),
                first,
                s.config
                    .civ
                    .as_ref()
                    .map(|c| c.port.clone())
                    .unwrap_or_default(),
            )
        };
        let detail = format!(
            "{ok} of {total} answering on {port}{}",
            first
                .map(|(m, d)| format!("; {m}: {d}"))
                .unwrap_or_default()
        );
        self.set(
            "civ",
            if ok == total {
                "ok"
            } else if ok > 0 {
                "warn"
            } else {
                "error"
            },
            Some(&detail),
        );
        Ok(15_000)
    }

    pub async fn stop_civ(&self) {
        let (entries, port) = {
            let mut s = self.st();
            (std::mem::take(&mut s.civ_radios), s.civ_port.take())
        };
        for r in &entries {
            if let Some(srv) = &r.server {
                srv.close();
            }
        }
        if let Some(p) = port {
            let _ = self.p.serial_close(&p).await;
        }
    }

    // ── NanoVNA ──────────────────────────────────────────────────────────────────────────────────────────────────
    pub async fn vna_step(&self) -> Result<u64> {
        if !self.on("vna") {
            self.set("vna", "off", None);
            return Ok(30_000);
        }
        let port = self.p.vna_find().await.unwrap_or(None);
        if port.is_none() && self.st().vna_open {
            let _ = self.p.vna_close().await;
            self.st().vna_open = false;
        }
        let err = self.st().vna_err.clone();
        let body = json!({ "present": port.is_some(), "port": port, "host": gethostname::gethostname().to_string_lossy(), "error": err });
        let r: VnaReply = match self
            .client
            .call_value("/api/vna/agent", Body::Json(body), 40_000)
            .await
        {
            Ok(v) => serde_json::from_value(v).unwrap_or_default(),
            Err(_) => return Ok(10_000),
        };
        if let Some(job) = r.job {
            let (outputs, error) = match self.p.vna_run(&job.commands).await {
                Ok(o) => {
                    let mut s = self.st();
                    s.vna_open = true;
                    s.vna_err = None;
                    (o, None)
                }
                Err(e) => {
                    let m = err_text(&e);
                    let mut s = self.st();
                    s.vna_err = Some(m.clone());
                    s.vna_open = false;
                    (vec![], Some(m))
                }
            };
            self.st().vna_last_use = self.now();
            let _ = self
                .client
                .call_value(
                    "/api/vna/agent/result",
                    Body::Json(json!({ "id": job.id, "outputs": outputs, "error": error })),
                    30_000,
                )
                .await;
        }
        let stale = {
            let s = self.st();
            s.vna_open && self.now() - s.vna_last_use > 15_000
        };
        if stale {
            let _ = self.p.vna_close().await;
            self.st().vna_open = false;
        }
        match &port {
            Some(p) => self.set("vna", "ok", Some(&format!("NanoVNA on {p}"))),
            None => self.set("vna", "waiting", Some("no NanoVNA plugged in")),
        }
        Ok(0)
    }

    // ── update ───────────────────────────────────────────────────────────────────────────────────────────────────
    pub async fn update_step(&self, a: &HelloAnswer) {
        let want = a
            .update
            .as_ref()
            .map(|u| u.version.clone())
            .unwrap_or_default();
        // W1GIV_STATION_NO_UPDATE: an app run by hand beside an installed one must not install anything
        if self.no_update.load(Ordering::SeqCst) {
            self.st().update_state = JobState {
                state: "current".into(),
                detail: Some("updates are off (W1GIV_STATION_NO_UPDATE)".into()),
            };
            return;
        }
        let file = self.home.join(UPDATE_TRIED);
        // what was tried is on disk: an installer that fails starts this app again, which must not install at once
        let tried: Option<UpdateTried> = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        if tried.as_ref().is_some_and(|t| t.version == self.version) {
            let _ = std::fs::remove_file(&file);
        }
        if want.is_empty() || !is_release(&want) || want == self.version {
            self.st().update_problem = None;
            self.st().update_state = JobState {
                state: "current".into(),
                detail: None,
            };
            return;
        }
        if !a.idle.idle {
            self.st().update_state = JobState {
                state: "waiting".into(),
                detail: Some(format!(
                    "version {want} waits until the station is idle ({})",
                    a.idle.reason
                )),
            };
            return;
        }
        // put back by the supervisor (Windows) or the host updater (Linux): not installed again
        let failed = std::fs::read_to_string(self.home.join(crate::supervise::FAILED));
        if failed.is_ok_and(|v| v.trim() == want) {
            let why = format!("version {want} did not stay up and was put back");
            self.update_failed(&want, &why);
            self.st().update_problem = Some(format!(
                "Version {want} did not stay running here, so the one before is back. A newer release is installed when there is one."
            ));
            return;
        }
        let now = self.now();
        let tried = tried.filter(|t| t.version == want);
        if let Some(t) = &tried {
            // an hour between tries of one version, a day once it has failed three times
            let wait = if t.tries >= 3 { 86_400_000 } else { 3_600_000 };
            if (0..wait).contains(&(now - t.at)) {
                // the installer may still be at work; after ten minutes it has not worked
                if now - t.at >= 600_000 {
                    self.update_failed(
                        &want,
                        &format!("version {want} did not install (tried {} times)", t.tries),
                    );
                }
                return;
            }
        }
        let next = UpdateTried {
            version: want.clone(),
            at: now,
            tries: tried.map_or(0, |t| t.tries) + 1,
        };
        // written before anything is installed; without the note nothing is, or it could go round for ever
        if let Err(e) = serde_json::to_vec(&next)
            .map_err(anyhow::Error::from)
            .and_then(|b| Ok(std::fs::write(&file, b)?))
        {
            self.update_failed(
                &want,
                &format!("version {want} is not installed: the try could not be noted ({e})"),
            );
            return;
        }
        self.st().update_state = JobState {
            state: "installing".into(),
            detail: Some(format!("version {want}")),
        };
        log(
            "update",
            &format!(
                "updating {} -> {want} (the station is idle: {})",
                self.version, a.idle.reason
            ),
        );
        let r = if self.p.name() == "win32" {
            self.update_windows(&want, "https://github.com")
                .await
                .map(|_| ())
        } else {
            self.update_linux(&want)
        };
        if let Err(e) = r {
            self.update_failed(&want, &err_text(&e));
        }
    }

    fn update_failed(&self, want: &str, why: &str) {
        log_change("update.failed", &format!("failed: {why}"));
        let mut s = self.st();
        s.update_state = JobState {
            state: "failed".into(),
            detail: Some(why.to_string()),
        };
        s.update_problem = Some(format!(
            "The update to version {want} did not work. It is tried again later; its installer can also be run by hand."
        ));
    }

    /// Download the release's installer and its checksums from GitHub (never from the server), check, run it silently.
    /// `host` is `https://github.com`; tests give a fake one.
    pub async fn update_windows(&self, version: &str, host: &str) -> Result<PathBuf> {
        let base = format!("{host}/{REPO}/releases/download/v{version}");
        // the Rust installer: never the TypeScript one, whose name the TypeScript app looks for
        let file = format!("W1GIV-Station-Rust-Setup-{version}.exe");
        let http = reqwest::Client::builder().no_proxy().build()?;
        let text = async |name: &str| -> Result<String> {
            let res = http
                .get(format!("{base}/{name}"))
                .timeout(Duration::from_secs(60))
                .send()
                .await?;
            Ok(String::from_utf8_lossy(&read(res, ANSWER).await?).into_owned())
        };
        let sums = text("SHA256SUMS").await?;
        let sig = text("SHA256SUMS.sig").await?;
        let key = self.st().release_key.clone();
        if !release_signed(sums.as_bytes(), &sig, &key) {
            return Err(anyhow!(
                "SHA256SUMS of {version} is not signed by the W1GIV release key: not installed"
            ));
        }
        let line = sums.lines().find(|l| {
            l.trim().ends_with(&format!(" {file}")) || l.trim().ends_with(&format!("*{file}"))
        });
        let want = line
            .and_then(|l| l.split_whitespace().next())
            .map(str::to_lowercase);
        let Some(want) = want.filter(|w| w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            return Err(anyhow!("SHA256SUMS of {version} does not list {file}"));
        };
        let target = std::env::temp_dir().join(&file);
        let mut res = http
            .get(format!("{base}/{file}"))
            .timeout(Duration::from_secs(600))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!(
                "download of {file}: HTTP {}",
                res.status().as_u16()
            ));
        }
        // counted as it is written; one that does not end, or not well, leaves no file
        let written: Result<()> = async {
            let mut to = std::fs::File::create(&target)?;
            let mut size = 0;
            while let Some(part) = res.chunk().await? {
                size += part.len();
                if size > PROGRAM {
                    return Err(too_large(PROGRAM));
                }
                std::io::Write::write_all(&mut to, &part)?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = written {
            let _ = std::fs::remove_file(&target);
            return Err(e);
        }
        // (off the runtime's threads, and in pieces: the file is large)
        let on_disk = target.clone();
        let got = tokio::task::spawn_blocking(move || crate::watch::sha256_hex(&on_disk)).await??;
        if got != want {
            return Err(anyhow!("{file} does not match its checksum: not installed"));
        }
        // the installer stops this app, replaces it and starts it again; rigctld keeps running, and WSJT-X is started
        // again (its radio link went through the app)
        let mut c = std::process::Command::new(&target);
        c.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0000_0208); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        }
        // starting it can block for seconds (a virus scanner looks first). Never while the radio may transmit
        let keyed = self.st().may_be_keyed;
        let child = if keyed {
            c.spawn()
        } else {
            self.beat.long_step(|| c.spawn())
        }?;
        drop(child);
        Ok(target)
    }

    /// The image cannot replace itself: the host's updater (installed by install-station.sh) pulls this tag.
    pub fn update_linux(&self, version: &str) -> Result<()> {
        std::fs::write(self.home.join("desired-version"), format!("{version}\n"))?;
        self.st().update_state = JobState {
            state: "waiting".into(),
            detail: Some(format!("the host updater pulls version {version}")),
        };
        Ok(())
    }
}

/// The last version this app tried to install, when, and how often: in the home folder, so a restart knows.
const UPDATE_TRIED: &str = "update-tried.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct UpdateTried {
    version: String,
    at: i64,
    tries: u32,
}

/// Holds the rigctld port while this app may have left the radio keyed.
const KEYED: &str = "keyed";

const PTT_UNREADABLE: &str =
    "The radio does not say whether it is transmitting: check that it is on receive.";
const UNKEY_REFUSED: &str = "The radio refuses to be switched to receive: check that it is not transmitting (switch it off if it is), then press Start WSJT-X on the Station Computer page.";
/// How every refusal text begins.
const REFUSES: &str = "The radio refuses";
/// Where "Start WSJT-X" does not override (see `start_wsjtx_from_site`): what does help.
const UNKEY_REFUSED_KEYED: &str = "The radio refuses to be switched to receive and says it is still transmitting: switch the radio off, then on again.";
const UNKEY_REFUSED_UNREACHED: &str = "The radio refuses to be switched to receive: rigctld does not reach it. Check the cable and that the radio is on and not transmitting, then press Restart radio on the Station Computer page.";

fn refusal(s: &State) -> &'static str {
    if s.said_keyed {
        UNKEY_REFUSED_KEYED
    } else if s.refused_code == -5 || s.refused_code == -6 {
        UNKEY_REFUSED_UNREACHED
    } else {
        UNKEY_REFUSED
    }
}

fn port_of(s: &State) -> u16 {
    match &s.config.radio {
        Some(r) => r.rigctld_port.unwrap_or(4532),
        // before the server said anything: where the app before this one left the radio keyed
        None => s.keyed_port.unwrap_or(4532),
    }
}

/// The radio settings the app before this one was told (the server replaces them with its own as soon as it answers).
fn saved_config(home: &Path) -> StationConfig {
    std::fs::read_to_string(home.join(SAVED_RADIO))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

const SAVED_RADIO: &str = "radio.json";
const OPEN_RIGCTLD: &str = "A rigctld of an older version still runs without the guard: it is replaced when the station is idle.";
const WSJTX_WAITS: &str = "WSJT-X is not started: the radio has not confirmed it is on receive. Check that it is switched on and not transmitting.";

struct Stopping<'a>(&'a Agent);
impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.0.st().rig_stopping -= 1;
    }
}

struct Keying<'a>(&'a Agent);
impl Drop for Keying<'_> {
    fn drop(&mut self) {
        self.0.st().keying = false;
    }
}

#[derive(Debug, Clone)]
pub struct SstvJobInfo {
    pub id: i64,
    pub seconds: f64,
}

/// Node's `os.arch()` words.
pub fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        o => o,
    }
}

/// `rigctld -l`: every radio model this hamlib knows.
pub async fn list_models(exe: &str) -> Result<Vec<RigModel>> {
    let mut c = Command::new(exe);
    c.arg("-l")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let child = c.spawn()?;
    let out = match tokio::time::timeout(Duration::from_secs(15), child.wait_with_output()).await {
        Ok(o) => o?.stdout,
        Err(_) => vec![],
    };
    Ok(parse_models(&String::from_utf8_lossy(&out)))
}

/// Run a step function forever: it returns the wait before its next run. A failure is logged and retried in 10 s.
pub fn spawn_loop<F>(name: &'static str, agent: Arc<Agent>, stop: Arc<AtomicBool>, step: F)
where
    F: Fn(Arc<Agent>) -> BoxFut<Result<u64>> + Send + Sync + 'static,
{
    tokio::spawn(async move {
        while !stop.load(Ordering::SeqCst) {
            let mut wait = 10_000;
            // each step in a task of its own, so a panic in one job is logged and retried, never the end of the loop
            match tokio::spawn(step(agent.clone())).await {
                Ok(Ok(w)) => wait = w,
                Ok(Err(e)) => log(name, &format!("step failed: {}", err_text(&e))),
                Err(e) => log(name, &format!("step failed: {e}")),
            }
            if wait > 0 {
                tokio::time::sleep(Duration::from_millis(wait)).await;
            } else {
                tokio::task::yield_now().await;
            }
        }
    });
}

/// HH:MM UTC of a time in ms (the app's clock, which tests set).
fn hhmm(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// Ends a sound card restart when dropped: `recovering` off, the next try in 10 min.
struct Recovery<'a>(&'a Agent);

impl Drop for Recovery<'_> {
    fn drop(&mut self) {
        let next = self.0.now() + 10 * 60_000;
        let mut s = self.0.st();
        s.recovering = false;
        s.next_card_try = next;
    }
}
