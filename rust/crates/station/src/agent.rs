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
use crate::civ::{BoxFut, CivBus, CivRadio, RadioServer, serve_radio};
use crate::client::{Body, Client, status_of};
use crate::ini::{WsjtxWants, edit_ini, ini_value, wanted_settings};
use crate::js_round;
use crate::log::{log, log_change};
use crate::platform::{Devices, Platform, VnaCommand};
use crate::release_key::{RELEASE_PUBLIC_KEY, release_signed};
use crate::rigctl::{
    RigHealth, RigModel, parse_models, power_on, rig_health, rig_query, sync_radio_clock,
};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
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
    pub rig_state: Option<&'static str>,
    // drive
    hold: Option<bool>,
    next_hold: i64,
    // noise
    pub noise_started: bool,
    next_noise_start: i64,
    // sstv
    pub sstv_listen: bool,
    pub sstv: Option<Sstv>,
    /// Set by sstv_abort: a picture still being fetched or keyed when the app stops never goes out.
    pub sstv_stopping: bool,
    /// An sstv_start is under way (it may be inside its T 1): sstv_abort waits for it, then unkeys once more.
    pub sstv_starting: bool,
    /// From before a 'T 1' until 't' reads receive after a 'T 0': [`Agent::unkey_step`] repeats the 'T 0' until then.
    pub may_be_keyed: bool,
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
    update_tried: HashMap<String, i64>,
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
    pub p: Arc<dyn Platform>,
    pub client: Client,
    pub version: String,
    pub home: PathBuf,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    me: Weak<Agent>,
    /// Tests turn the waits between steps of one job off (the waits for a radio to settle).
    pub no_sleep: AtomicBool,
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
        Arc::new_cyclic(|me| Agent {
            p,
            client,
            version: version.to_string(),
            home: home.to_path_buf(),
            now,
            me: me.clone(),
            no_sleep: AtomicBool::new(false),
            no_update: AtomicBool::new(
                std::env::var("W1GIV_STATION_NO_UPDATE").is_ok_and(|v| !v.is_empty() && v != "0"),
            ),
            st: Mutex::new(State {
                config: StationConfig::default(),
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
                rig_state: None,
                hold: None,
                next_hold: 0,
                noise_started: false,
                next_noise_start: 0,
                sstv_listen: false,
                sstv: None,
                sstv_stopping: false,
                sstv_starting: false,
                may_be_keyed: false,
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
                update_tried: HashMap::new(),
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
    pub fn rig_port(&self) -> u16 {
        self.st()
            .config
            .radio
            .as_ref()
            .and_then(|r| r.rigctld_port)
            .unwrap_or(4532)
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
                let mut s = self.st();
                let changed = a.config.radio != s.config.radio;
                let path = |c: &StationConfig| {
                    let p = c.wsjtx.as_ref().and_then(|w| w.path.clone());
                    p.unwrap_or_default()
                };
                let moved = path(&a.config) != path(&s.config);
                s.hello = Some(a.clone());
                s.config = a.config.clone();
                (changed, moved, s.rig_wanted)
            };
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
                log(
                    "rigctld",
                    "the radio settings changed: starting rigctld again",
                );
                self.halt_before_rig_stop().await;
                self.stop_rigctld().await;
                self.start_rigctld().await?;
            }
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
        if self.st().hello.is_none() {
            return Ok(5000); // nothing until the server has said what the radio is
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
        self.check_wsjtx_running().await;
        Ok(5000)
    }

    /// Every 30 s while the station is on: WSJT-X started here and gone since (closed or quit) is reported, not hidden.
    pub async fn check_wsjtx_running(&self) {
        {
            let mut s = self.st();
            if !s.station_on
                || s.wsjtx_exe.is_none()
                || s.jobs.get("wsjtx").map(|j| j.state.as_str()) != Some("ok")
                || self.now() < s.next_wsjtx_check
            {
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
            return;
        }
        self.set(
            "wsjtx",
            "off",
            Some("not running: it was closed or quit. Start WSJT-X on the site starts it again"),
        );
    }

    /// "Start WSJT-X" from the site: started if it is not running; one that runs but sends the server nothing is
    /// halted, closed, the radio unkeyed through rigctld, and started fresh.
    pub async fn start_wsjtx_from_site(&self) -> Result<()> {
        if self.wsjtx_exe().is_none() || !self.manage() {
            return Ok(());
        }
        self.st().last_wsjtx_restart = self.now();
        if self.wsjtx_running_count().await > 0 {
            log(
                "wsjtx",
                "start asked from the site, but WSJT-X runs without sending: closing it first",
            );
            self.halt_before_rig_stop().await;
            let r = self
                .p
                .close_wsjtx(20_000)
                .await
                .unwrap_or_else(|e| err_text(&e));
            log("wsjtx", &format!("close: {r}"));
            self.ptt_off_after_close().await;
            self.sleep(2000).await;
        } else {
            log("wsjtx", "start asked from the site");
        }
        self.start_wsjtx().await
    }

    /// A WSJT-X killed while it keyed the radio over CAT leaves PTT on in rigctld: take it off.
    async fn ptt_off_after_close(&self) {
        match rig_query(self.rig_port(), &["T 0"], |t| t.contains("RPRT"), 5000).await {
            Ok(t) => log("rigctld", &format!("PTT off: {}", t.trim())),
            Err(_) => log("rigctld", "PTT off: no answer"),
        }
    }

    pub async fn start_station(&self) -> Result<()> {
        if !self.st().rig_wanted {
            self.start_rigctld().await?;
        }
        self.sleep(3000).await;
        if let Some(exe) = self.wsjtx_exe() {
            if self.p.processes(self.p.wsjtx_image()).await?.is_empty() {
                self.start_wsjtx().await?;
            } else {
                let _ = exe;
                self.set("wsjtx", "ok", Some("already running")); // so its quitting later is noticed too
            }
        }
        let mut s = self.st();
        s.station_on = true;
        s.next_rig = self.now() + 30_000;
        Ok(())
    }

    pub async fn stop_station(&self) -> Result<()> {
        // the helpers first: the drive job would otherwise start rigctld again
        self.st().station_on = false;
        let _ = self.p.noise_stop().await;
        self.st().noise_started = false;
        if self.wsjtx_exe().is_some() {
            let r = self
                .p
                .close_wsjtx(20_000)
                .await
                .unwrap_or_else(|e| err_text(&e));
            log("wsjtx", &format!("close: {r}"));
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
    pub fn rig_args(&self) -> Vec<String> {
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
        // the server reaches it over the LAN; the computer's firewall decides from where (docs/station.md)
        a.push("-T".into());
        a.push("0.0.0.0".into());
        a.push("-t".into());
        a.push(self.rig_port().to_string());
        a
    }

    /// The rigctld processes on this station's port: (ours, readable) pids, and those whose command line cannot be
    /// read. An unreadable one may well hold the port, so it counts as running (no second one is started to fail on
    /// the bind in a loop) but is never killed by us, as it is not shown to be ours.
    async fn rigctld_scan(&self) -> (Vec<u32>, Vec<u32>) {
        let port = self.rig_port();
        let re = regex::Regex::new(&format!(r"(-t|--port)[ =]?{port}(\s|$)")).unwrap();
        let has_t = regex::Regex::new(r"-t\s").unwrap();
        let mut all = vec![];
        for i in self.p.rigctld_images() {
            all.extend(self.p.processes(i).await.unwrap_or_default());
        }
        let (mut ours, mut unreadable) = (vec![], vec![]);
        for x in all {
            if x.cmd.trim().is_empty() {
                unreadable.push(x.pid);
            } else if re.is_match(&x.cmd) || !has_t.is_match(&x.cmd) {
                ours.push(x.pid);
            }
        }
        (ours, unreadable)
    }

    /// The rigctld processes that are ours to stop.
    pub async fn rigctld_pids(&self) -> Vec<u32> {
        self.rigctld_scan().await.0
    }

    /// Whether a rigctld is (or may be) running on the port.
    pub async fn rigctld_running(&self) -> bool {
        let (ours, unreadable) = self.rigctld_scan().await;
        !ours.is_empty() || !unreadable.is_empty()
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
            self.unkey_soon();
            return Ok(());
        }
        self.spawn_rigctld();
        Ok(())
    }

    fn spawn_rigctld(&self) {
        let Some(exe) = self.st().rigctld_exe.clone() else {
            return;
        };
        let args = self.rig_args();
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
            Some(&format!("started: {}", args.join(" "))),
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
        let r = self
            .p
            .press_halt_tx()
            .await
            .unwrap_or_else(|e| err_text(&e));
        log("rigctld", &format!("Halt Tx first: {r}"));
        self.sleep(1500).await;
    }

    pub async fn stop_rigctld(&self) {
        let _ = self.unkey_step().await; // the last chance through this rigctld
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

    pub async fn restart_wsjtx(&self, why: &str, force: bool) -> Result<()> {
        if self.wsjtx_exe().is_none() || !self.manage() {
            return Ok(());
        }
        if !force && self.now() - self.st().last_wsjtx_restart < 120_000 {
            return Ok(());
        }
        self.st().last_wsjtx_restart = self.now();
        log("wsjtx", &format!("restarting WSJT-X: {why}"));
        let _ = self.p.close_wsjtx(20_000).await;
        self.ptt_off_after_close().await;
        self.sleep(2000).await;
        self.start_wsjtx().await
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
        let running = self.rigctld_running().await;
        let state: &'static str = if running {
            match rig_health(self.rig_port()).await {
                RigHealth::Ok => "ok",
                RigHealth::Radio => "radio",
                RigHealth::Dead => "dead",
            }
        } else {
            "gone"
        };
        self.st().rig_state = Some(state);
        if state == "ok" {
            let (down, need) = {
                let mut s = self.st();
                s.rig_bad = 0;
                s.rig_backoff = 30_000;
                (s.radio_down, s.need_wsjtx)
            };
            if down {
                log("rigctld", "radio answering again");
                self.unkey_step().await?;
            }
            if down || need {
                self.restart_wsjtx("rig back", false).await?;
            }
            let clock_due = {
                let s = self.st();
                down || self.now() >= s.next_clock
            };
            if self.on("clock") && clock_due {
                self.st().next_clock = self.now() + 3_600_000;
                if let Ok(Some(m)) = sync_radio_clock(self.rig_port(), chrono::Local::now()).await {
                    log("rigctld", &m);
                }
            }
            {
                let mut s = self.st();
                s.radio_down = false;
                s.need_wsjtx = false;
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
            let bad = {
                let mut s = self.st();
                s.rig_bad += 1;
                s.rig_bad
            };
            if bad >= 2 {
                log("rigctld", &format!("rigctld {state}: restarting it"));
                self.halt_before_rig_stop().await;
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
        log(
            "rigctld",
            "restart asked from the site: rigctld, power on, WSJT-X",
        );
        self.halt_before_rig_stop().await;
        self.stop_rigctld().await;
        self.start_rigctld().await?;
        self.sleep(5000).await;
        match power_on(self.rig_port()).await {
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
            .await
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
        if let Err(e) = self.apply_wsjtx_settings().await {
            log("wsjtx", &format!("settings not written: {}", err_text(&e)));
        }
        self.p.start_wsjtx(&exe);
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
            if r.enable_tx == Some(true) {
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

    // ── noise: the receive audio meter ───────────────────────────────────────────────────────────────────────────
    pub async fn noise_step(&self) -> Result<u64> {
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
            self.set("noise", "off", None);
            return Ok(5000);
        };
        let mut d = self.p.noise_drain().await.ok();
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
        if on {
            self.st().may_be_keyed = true;
        }
        for n in 0..3 {
            // a stop that came in meanwhile wins: nothing more is tried towards keying after its unkey
            if on && self.st().sstv_stopping {
                break;
            }
            // 'T 1' is sent once only: one with no answer may still be carried out, and a second would key again after
            // whatever unkeyed the first. The reading is asked for up to three times. ('T 0' is repeated.)
            if !on || n == 0 {
                let said = rig_query(
                    self.rig_port(),
                    &[&format!("T {want}")],
                    |t| re.is_match(t),
                    3000,
                )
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
                    self.st().may_be_keyed = true;
                }
                if said.is_err() {
                    continue;
                }
            }
            // rigctld answers from its memory of our own command for half a second: only after that is it the radio's
            // word (not `self.sleep`, which a test may skip)
            if !on {
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
            if self.reads_ptt(want).await {
                if !on {
                    self.st().may_be_keyed = false;
                }
                return (true, false);
            }
        }
        if unheard {
            let _ = rig_query(self.rig_port(), &["T 0"], |t| t.contains("RPRT"), 3000).await;
            self.watch_late_key().await;
        }
        (false, unheard)
    }

    /// While the radio may still be keyed and no picture is going out: 'T 0' (never anything else that writes), read
    /// back. Runs every few seconds, and at once when rigctld starts or the radio answers again.
    pub async fn unkey_step(&self) -> Result<u64> {
        let wanted = |s: &State| {
            s.may_be_keyed
                && !s.sstv_starting
                && !s
                    .sstv
                    .as_ref()
                    .is_some_and(|x| x.state == SstvState::Playing)
        };
        if wanted(&self.st())
            && rig_query(self.rig_port(), &["T 0"], |t| t.contains("RPRT"), 3000)
                .await
                .is_ok()
        {
            // past rigctld's memory of the command (see ptt)
            tokio::time::sleep(Duration::from_millis(600)).await;
            if self.reads_ptt("0").await {
                let mut s = self.st();
                if wanted(&s) {
                    s.may_be_keyed = false;
                    log("rigctld", "the radio is back on receive");
                }
            }
        }
        Ok(3000)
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
        let said = rig_query(self.rig_port(), &["t"], |x| x.contains('\n'), 3000).await;
        said.is_ok_and(|t| t.trim().split('\n').next().unwrap_or("").trim() == want)
    }

    /// Short enough that the server still hears from this app in time (10 s).
    async fn watch_late_key(&self) {
        let end = tokio::time::Instant::now() + Duration::from_secs(5);
        // (a stop ends it: sstv_abort unkeys once more when this is over)
        while tokio::time::Instant::now() < end && !self.st().sstv_stopping {
            if self.reads_ptt("1").await {
                log("sstv", "the radio keyed late: switching it back to receive");
                let _ = rig_query(self.rig_port(), &["T 0"], |t| t.contains("RPRT"), 3000).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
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
        let e = self
            .p
            .play_start(&device, &path.to_string_lossy())
            .await
            .unwrap_or_else(|x| err_text(&x));
        if !e.is_empty() {
            return fail(&self.unkeyed(&e).await);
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

    pub async fn sstv_step(&self) -> Result<u64> {
        let playing_now = self
            .st()
            .sstv
            .as_ref()
            .filter(|s| s.state == SstvState::Playing)
            .map(|s| (s.started_at, s.seconds));
        if let Some((started, seconds)) = playing_now {
            let st = self
                .p
                .play_state()
                .await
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
            let pcm = self.p.pcm_drain().await.unwrap_or_default();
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
                log(
                    "link",
                    &format!("no answer from the server for {secs} s: Halt Tx in WSJT-X ({r})"),
                );
            }
            r => log(
                "link",
                &format!(
                    "no answer from the server for {secs} s: Halt Tx did not work ({}), trying again",
                    r.unwrap_or_else(|e| err_text(&e))
                ),
            ),
        }
        Ok(5000)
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
        if want.is_empty() || !is_release(&want) || want == self.version {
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
        {
            let mut s = self.st();
            if s.update_tried
                .get(&want)
                .is_some_and(|last| self.now() - last < 3_600_000)
            {
                return; // one try an hour per version
            }
            s.update_tried.insert(want.clone(), self.now());
            s.update_state = JobState {
                state: "installing".into(),
                detail: Some(format!("version {want}")),
            };
        }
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
            self.st().update_state = JobState {
                state: "failed".into(),
                detail: Some(err_text(&e)),
            };
            log("update", &format!("failed: {}", err_text(&e)));
        }
    }

    /// Download the release's installer and its checksums from GitHub (never from the server), check, run it silently.
    /// `host` is `https://github.com`; tests give a fake one.
    pub async fn update_windows(&self, version: &str, host: &str) -> Result<PathBuf> {
        let base = format!("{host}/{REPO}/releases/download/v{version}");
        // the Rust installer: never the TypeScript one, whose name the TypeScript app looks for
        let file = format!("W1GIV-Station-Rust-Setup-{version}.exe");
        let http = reqwest::Client::builder().no_proxy().build()?;
        let sums = http
            .get(format!("{base}/SHA256SUMS"))
            .timeout(Duration::from_secs(60))
            .send()
            .await?
            .text()
            .await?;
        let sig = http
            .get(format!("{base}/SHA256SUMS.sig"))
            .timeout(Duration::from_secs(60))
            .send()
            .await?
            .text()
            .await?;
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
        let res = http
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
        let bytes = res.bytes().await?;
        std::fs::write(&target, &bytes)?;
        let got: String = Sha256::digest(std::fs::read(&target)?)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if got != want {
            return Err(anyhow!("{file} does not match its checksum: not installed"));
        }
        // the installer stops this app, replaces it and starts it again; WSJT-X and rigctld keep running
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
        let child = c.spawn()?;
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
