//! Test support: a fake server (HTTP on 127.0.0.1), a fake rigctld, and a fake computer (the Platform trait).
//! Invented data only.
#![allow(dead_code)]
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use w1giv_station::agent::{
    Agent, AudioConfig, HelloAnswer, IdleAnswer, RadioConfig, StationConfig, VersionRef,
};
use w1giv_station::client::Client;
use w1giv_station::noise::NoiseBlock;
use w1giv_station::platform::{
    Devices, NoiseDrain, Platform, PlayState, Proc, SerialDevice, VnaCommand, WsjtxInfo,
};

// ── the fake server ────────────────────────────────────────────────────────────────────────────────────────────
pub enum Reply {
    Json(Value),
    /// An error answer: status and message (`{"error": message}`).
    Err(u16, String),
    Bytes(Vec<u8>),
    Status(u16, Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct Seen {
    pub path: String,
    pub body: Option<Value>,
    pub headers: HashMap<String, String>,
}

pub type Handler = Arc<dyn Fn(&str, Option<&Value>) -> Reply + Send + Sync>;

pub struct FakeServer {
    pub port: u16,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    task: tokio::task::JoinHandle<()>,
}

/// It stops listening with the test's end: a test that makes thousands must not keep their ports.
impl Drop for FakeServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeServer {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
    pub fn count(&self, path: &str) -> usize {
        self.seen().iter().filter(|s| s.path == path).count()
    }
}

pub async fn fake_server(handle: Handler) -> FakeServer {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = l.accept().await else {
                return;
            };
            let (handle, seen) = (handle.clone(), s2.clone());
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut chunk = [0u8; 8192];
                let (head_end, content_len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let cl = head
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        break (i + 4, cl);
                    }
                };
                while buf.len() < head_end + content_len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.lines();
                let path = lines
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let headers: HashMap<String, String> = lines
                    .filter_map(|l| {
                        l.split_once(':')
                            .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
                    })
                    .collect();
                let body: Option<Value> = if content_len > 0 {
                    serde_json::from_slice(&buf[head_end..head_end + content_len]).ok()
                } else {
                    None
                };
                seen.lock().unwrap().push(Seen {
                    path: path.clone(),
                    body: body.clone(),
                    headers,
                });
                let (status, bytes) = match handle(&path, body.as_ref()) {
                    Reply::Json(v) => (200, serde_json::to_vec(&v).unwrap()),
                    Reply::Err(s, m) => (s, serde_json::to_vec(&json!({ "error": m })).unwrap()),
                    Reply::Bytes(b) => (200, b),
                    Reply::Status(s, b) => (s, b),
                };
                let out = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = sock.write_all(out.as_bytes()).await;
                let _ = sock.write_all(&bytes).await;
                // the app closes first, then the connection is reset: no TIME_WAIT on either side, so a test that
                // runs thousands of agents does not use up the computer's ports
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(1), sock.read(&mut chunk))
                        .await;
                let _ = sock.set_zero_linger();
            });
        }
    });
    FakeServer { port, seen, task }
}

// ── a fake rigctld that keeps PTT: 'T 1' / 'T 0' set it, 't' reads it ───────────────────────────────────────────────
pub struct FakeRigctld {
    pub port: u16,
    pub ptt: Arc<AtomicI32>,
    pub log: Arc<Mutex<Vec<String>>>,
    /// How long a 'T 1' is held before it takes effect and is answered (ms).
    /// The next this-many 'T 1' lines are logged but never answered.
    pub drop_keys: Arc<std::sync::atomic::AtomicU32>,
    pub delay_t1_ms: Arc<std::sync::atomic::AtomicU64>,
    /// The radio takes `T 0` and goes on transmitting, while `t` answers from memory for 500 ms, as Hamlib does.
    pub deaf: Arc<std::sync::atomic::AtomicBool>,
    /// 'T 0' is answered with an error and changes nothing.
    pub stuck: Arc<std::sync::atomic::AtomicBool>,
    /// 'f' answers with a frequency, so the rig reads as healthy.
    pub healthy: Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeRigctld {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn fake_rigctld() -> FakeRigctld {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (ptt, log) = (Arc::new(AtomicI32::new(0)), Arc::new(Mutex::new(vec![])));
    let delay = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let drops = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let dr2 = drops.clone();
    let deaf = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let de2 = deaf.clone();
    let stuck = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let healthy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (st2, he2) = (stuck.clone(), healthy.clone());
    let said = Arc::new(Mutex::new(None::<std::time::Instant>));
    let (p2, l2, d2) = (ptt.clone(), log.clone(), delay.clone());
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = l.accept().await else {
                return;
            };
            let (ptt, log, delay, drops) = (p2.clone(), l2.clone(), d2.clone(), dr2.clone());
            let (deaf, said) = (de2.clone(), said.clone());
            let (stuck, healthy) = (st2.clone(), he2.clone());
            tokio::spawn(async move {
                let mut chunk = [0u8; 1024];
                let mut pending = String::new();
                loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    pending.push_str(&String::from_utf8_lossy(&chunk[..n]));
                    while let Some(i) = pending.find('\n') {
                        let line: String = pending[..i].to_string();
                        pending.drain(..=i);
                        if line.is_empty() {
                            continue;
                        }
                        log.lock().unwrap().push(line.clone());
                        if line == "T 1"
                            && drops
                                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                                    n.checked_sub(1)
                                })
                                .is_ok()
                        {
                            continue;
                        }
                        if line == "T 1" {
                            let ms = delay.load(Ordering::SeqCst);
                            if ms > 0 {
                                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                            }
                        }
                        let reply = if line == "T 0" && stuck.load(Ordering::SeqCst) {
                            "RPRT -9\n".to_string()
                        } else if line == "f" && healthy.load(Ordering::SeqCst) {
                            "14074000\n".to_string()
                        } else if line == "T 1" || line == "T 0" {
                            if line == "T 0" && deaf.load(Ordering::SeqCst) {
                                *said.lock().unwrap() = Some(std::time::Instant::now());
                            } else {
                                ptt.store(if line == "T 1" { 1 } else { 0 }, Ordering::SeqCst);
                            }
                            "RPRT 0\n".to_string()
                        } else if line == "t" {
                            let remembered = said
                                .lock()
                                .unwrap()
                                .is_some_and(|at| at.elapsed().as_millis() < 500);
                            let p = if remembered {
                                0
                            } else {
                                ptt.load(Ordering::SeqCst)
                            };
                            format!("{p}\n")
                        } else {
                            "RPRT -1\n".to_string()
                        };
                        let _ = sock.write_all(reply.as_bytes()).await;
                    }
                }
            });
        }
    });
    FakeRigctld {
        port,
        ptt,
        log,
        drop_keys: drops,
        stuck,
        healthy,
        delay_t1_ms: delay,
        deaf,
        task,
    }
}

/// A port nothing listens on: 1, which no test server is ever given (a port that was free a moment ago can be).
pub fn closed_port() -> u16 {
    1
}

// ── the fake computer ──────────────────────────────────────────────────────────────────────────────────────────
pub struct FakePlatform {
    pub calls: Mutex<Vec<String>>,
    pub wsjtx_hints: Mutex<Vec<Option<String>>>,
    pub procs_broken: AtomicI32,
    pub no_speaker: AtomicBool,
    /// Told of every call the moment it is made.
    #[allow(clippy::type_complexity)]
    pub hook: Mutex<Option<std::sync::Arc<dyn Fn(&str) + Send + Sync>>>,
    pub present: AtomicBool,
    pub wsjtx_running: AtomicBool,
    pub volume: Mutex<f64>,
    pub devs: Mutex<Devices>,
    pub pcm: Mutex<Vec<u8>>,
    pub playing: AtomicBool,
    pub played: Mutex<Option<Vec<u8>>>,
    pub civ_up: AtomicBool,
    pub ini: Mutex<PathBuf>,
    pub wsjtx_found: Mutex<Option<WsjtxInfo>>,
    /// How many Halt Tx presses still fail.
    pub halt_fails: AtomicI32,
    /// Halt Tx fails outright.
    pub halt_error: AtomicBool,
    /// What restart_sound_card answers (None: this computer has no such thing).
    pub card: Mutex<Option<String>>,
    /// Whether noise_drain hands out an audio block.
    pub audio: AtomicBool,
    /// Halt Tx never answers.
    pub halt_hangs: AtomicBool,
    /// The sound player never answers a start or a question.
    pub play_hangs: AtomicBool,
    /// Run before the running programs are listed.
    #[allow(clippy::type_complexity)]
    pub before_processes: Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Every change of what was asked about sleep: (held off, rigctld's port).
    pub power: Mutex<Vec<(bool, u16)>>,
    /// The look for the radio and its sound device fails.
    pub present_error: AtomicBool,
    /// Closing WSJT-X really ends it.
    pub close_stops: AtomicBool,
    /// The rigctld processes the computer shows.
    pub rigctld_procs: Mutex<Vec<Proc>>,
}

impl FakePlatform {
    pub fn new(ini: PathBuf) -> FakePlatform {
        FakePlatform {
            wsjtx_hints: Mutex::new(vec![]),
            procs_broken: AtomicI32::new(0),
            no_speaker: AtomicBool::new(false),
            hook: Mutex::new(None),
            calls: Mutex::new(vec![]),
            present: AtomicBool::new(false),
            wsjtx_running: AtomicBool::new(false),
            volume: Mutex::new(0.4),
            devs: Mutex::new(Devices {
                serial: vec![SerialDevice {
                    path: "/dev/ttyUSB0".into(),
                    vid: Some("10C4".into()),
                    pid: Some("EA60".into()),
                    name: None,
                }],
                playback: vec!["radio-out".into()],
                capture: vec!["radio-in".into()],
            }),
            pcm: Mutex::new(vec![]),
            playing: AtomicBool::new(false),
            played: Mutex::new(None),
            civ_up: AtomicBool::new(true),
            ini: Mutex::new(ini),
            wsjtx_found: Mutex::new(None),
            halt_fails: AtomicI32::new(0),
            halt_hangs: AtomicBool::new(false),
            play_hangs: AtomicBool::new(false),
            before_processes: Mutex::new(None),
            power: Mutex::new(vec![]),
            present_error: AtomicBool::new(false),
            halt_error: AtomicBool::new(false),
            card: Mutex::new(None),
            audio: AtomicBool::new(false),
            close_stops: AtomicBool::new(false),
            rigctld_procs: Mutex::new(vec![]),
        }
    }
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    pub fn calls_where(&self, f: impl Fn(&str) -> bool) -> Vec<String> {
        self.calls().into_iter().filter(|c| f(c)).collect()
    }
    pub fn clear_calls(&self) {
        self.calls.lock().unwrap().clear();
    }
    fn rec(&self, s: impl Into<String>) {
        let s = s.into();
        let hook = self.hook.lock().unwrap().clone();
        if let Some(h) = hook {
            h(&s);
        }
        self.calls.lock().unwrap().push(s);
    }
}

#[async_trait::async_trait]
impl Platform for FakePlatform {
    fn name(&self) -> &'static str {
        "linux"
    }
    fn wsjtx_image(&self) -> &'static str {
        "wsjtx"
    }
    fn rigctld_images(&self) -> Vec<&'static str> {
        vec!["rigctld"]
    }
    async fn devices(&self) -> Result<Devices> {
        Ok(self.devs.lock().unwrap().clone())
    }
    async fn power(&self, on: bool, _rig_host: &str, rig_port: u16) {
        let mut power = self.power.lock().unwrap();
        if power.last() != Some(&(on, rig_port)) {
            power.push((on, rig_port));
        }
    }
    async fn radio_present(&self, _port: &str, _capture: Option<&str>) -> Result<bool> {
        if self.present_error.load(Ordering::SeqCst) {
            return Err(anyhow!("cannot list the sound devices"));
        }
        Ok(self.present.load(Ordering::SeqCst))
    }
    async fn processes(&self, image: &str) -> Result<Vec<Proc>> {
        let before = self.before_processes.lock().unwrap().clone();
        if let Some(f) = before {
            f();
        }
        // 1: the look fails; 2: it never answers (a hung host)
        match self.procs_broken.load(Ordering::SeqCst) {
            1 => return Err(anyhow!("cannot look")),
            2 => std::future::pending().await,
            _ => {}
        }
        Ok(
            if image == "wsjtx" && self.wsjtx_running.load(Ordering::SeqCst) {
                vec![Proc {
                    pid: 4242,
                    cmd: "wsjtx".into(),
                }]
            } else if image == "rigctld" {
                self.rigctld_procs.lock().unwrap().clone()
            } else {
                vec![]
            },
        )
    }
    fn kill(&self, pid: u32) {
        self.rec(format!("kill {pid}"));
    }
    async fn find_wsjtx(&self, hint: Option<&str>) -> Result<Option<WsjtxInfo>> {
        self.wsjtx_hints
            .lock()
            .unwrap()
            .push(hint.map(String::from));
        Ok(self.wsjtx_found.lock().unwrap().clone())
    }
    async fn find_rigctld(&self, _w: Option<&str>) -> Result<Option<String>> {
        Ok(None)
    }
    fn start_wsjtx(&self, _exe: &str) {
        self.rec("startWsjtx");
        self.wsjtx_running.store(true, Ordering::SeqCst);
    }
    async fn close_wsjtx(&self, _wait_ms: u64) -> Result<String> {
        self.rec("closeWsjtx");
        if self.close_stops.load(Ordering::SeqCst) {
            self.wsjtx_running.store(false, Ordering::SeqCst);
        }
        Ok("closed".into())
    }
    fn wsjtx_ini(&self) -> PathBuf {
        self.ini.lock().unwrap().clone()
    }
    async fn volume_get(&self, _device: &str) -> Result<f64> {
        Ok(*self.volume.lock().unwrap())
    }
    async fn volume_set(&self, _device: &str, v: f64) -> Result<bool> {
        self.rec(format!("volume {v}"));
        *self.volume.lock().unwrap() = v;
        Ok(true)
    }
    async fn press_enable_tx(&self) -> Result<String> {
        self.rec("enableTx");
        Ok("pressed".into())
    }
    async fn press_halt_tx(&self) -> Result<String> {
        self.rec("haltTx");
        if self.halt_hangs.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.halt_error.load(Ordering::SeqCst) {
            return Err(anyhow!("Enable Tx is still on after Halt Tx"));
        }
        if self.halt_fails.fetch_sub(1, Ordering::SeqCst) > 0 {
            return Ok("no WSJT-X window".into());
        }
        Ok("pressed".into())
    }
    async fn hold(&self, tick: bool) -> Result<Option<bool>> {
        if tick {
            self.rec("tickHold");
        }
        Ok(Some(true))
    }
    async fn set_tx_df(&self, hz: u32) -> Result<String> {
        self.rec(format!("txdf {hz}"));
        Ok("set".into())
    }
    async fn noise_start(&self, _device: &str) -> Result<String> {
        self.rec("noiseStart");
        Ok(String::new())
    }
    async fn noise_drain(&self) -> Result<NoiseDrain> {
        Ok(NoiseDrain {
            blocks: if self.audio.load(Ordering::SeqCst) {
                vec![NoiseBlock(0, -60.0, -50.0, 0.0)]
            } else {
                Vec::<NoiseBlock>::new()
            },
            device: "radio-in".into(),
            error: String::new(),
            idle_ms: 0,
        })
    }
    async fn noise_stop(&self) -> Result<()> {
        self.rec("noiseStop");
        Ok(())
    }
    fn can_restart_sound_card(&self) -> bool {
        self.card.lock().unwrap().is_some()
    }
    async fn restart_sound_card(&self) -> Option<String> {
        let a = self.card.lock().unwrap().clone();
        if a.is_some() {
            self.rec("restartSoundCard");
        }
        a
    }
    async fn pcm_drain(&self) -> Result<Vec<u8>> {
        Ok(std::mem::take(&mut *self.pcm.lock().unwrap()))
    }
    async fn play_start(&self, device: &str, path: &str) -> Result<String> {
        self.rec(format!("play {device}"));
        if self.play_hangs.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        *self.played.lock().unwrap() = Some(std::fs::read(path)?);
        self.playing.store(true, Ordering::SeqCst);
        Ok(String::new())
    }
    async fn play_check(&self, _device: &str, path: &str) -> Result<String> {
        if self.no_speaker.load(Ordering::SeqCst) {
            return Ok("no playback device named like that".into());
        }
        Ok(w1giv_station::platform::wav_data(&std::fs::read(path)?)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default())
    }
    async fn play_state(&self) -> Result<PlayState> {
        if self.play_hangs.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(PlayState {
            playing: self.playing.load(Ordering::SeqCst),
            error: String::new(),
        })
    }
    async fn play_stop(&self) -> Result<()> {
        self.rec("playStop");
        self.playing.store(false, Ordering::SeqCst);
        Ok(())
    }
    async fn vna_find(&self) -> Result<Option<String>> {
        Ok(None)
    }
    async fn vna_run(&self, _c: &[VnaCommand]) -> Result<Vec<String>> {
        Ok(vec![])
    }
    async fn vna_close(&self) -> Result<()> {
        Ok(())
    }
    /// A one-wire CI-V bus with one IC-R7100 (34h) on 162.55 MHz: the echo, then its answer to a frequency read.
    async fn serial_xfer(
        &self,
        port: &str,
        _baud: u32,
        data: &[u8],
        _wait_ms: u64,
        _until: &[u8],
    ) -> Result<Vec<u8>> {
        self.rec(format!(
            "serial {port} {}",
            data.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        if !self.civ_up.load(Ordering::SeqCst) {
            return Err(anyhow!("could not open {port}"));
        }
        if data[2] == 0x34 && data[4] == 0x03 {
            let mut v = data.to_vec();
            v.extend_from_slice(&[
                0xfe, 0xfe, 0xe0, 0x34, 0x03, 0x00, 0x00, 0x55, 0x16, 0x01, 0xfd,
            ]);
            return Ok(v);
        }
        Ok(data.to_vec())
    }
    async fn serial_close(&self, port: &str) -> Result<()> {
        self.rec(format!("serialClose {port}"));
        Ok(())
    }
    fn close(&self) {}
}

// ── an agent against them ──────────────────────────────────────────────────────────────────────────────────────
pub fn hello_with(f: impl FnOnce(&mut HelloAnswer)) -> HelloAnswer {
    let mut h = HelloAnswer {
        id: 1,
        name: "shack".into(),
        server: VersionRef {
            version: "1.2.0".into(),
        },
        update: None,
        idle: IdleAnswer {
            idle: false,
            reason: "transmitted 2 min ago".into(),
        },
        config: StationConfig {
            // a rigctld port nothing listens on: nothing here ever talks to a real one
            radio: Some(RadioConfig {
                model: 3070,
                port: "/dev/ttyUSB0".into(),
                rigctld_port: Some(closed_port()),
                ..Default::default()
            }),
            audio: Some(AudioConfig {
                playback: Some("radio-out".into()),
                capture: Some("radio-in".into()),
            }),
            ..Default::default()
        },
        station: None,
        udp: None,
    };
    f(&mut h);
    h
}

pub fn hello() -> HelloAnswer {
    hello_with(|_| {})
}

pub fn hello_json(h: &HelloAnswer) -> Value {
    serde_json::to_value(h).unwrap()
}

pub struct Ctx {
    pub a: Arc<Agent>,
    pub p: Arc<FakePlatform>,
    pub srv: FakeServer,
    pub home: tempfile::TempDir,
    pub clock: Arc<AtomicI64>,
}

impl Ctx {
    pub fn tick(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }
}

pub async fn agent_with(
    handle: impl Fn(&str, Option<&Value>) -> Reply + Send + Sync + 'static,
) -> Ctx {
    agent_version(handle, "1.2.0").await
}

pub async fn agent_version(
    handle: impl Fn(&str, Option<&Value>) -> Reply + Send + Sync + 'static,
    version: &str,
) -> Ctx {
    let home = tempfile::tempdir().unwrap();
    let p = Arc::new(FakePlatform::new(
        home.path().join("wsjtx").join("WSJT-X.ini"),
    ));
    let srv = fake_server(Arc::new(handle)).await;
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let c2 = clock.clone();
    let a = Agent::with_clock(
        p.clone(),
        Client::new(&format!("{}/", srv.url()), Some("tok")),
        version,
        home.path(),
        Arc::new(move || c2.load(Ordering::SeqCst)),
    );
    a.no_sleep.store(true, Ordering::SeqCst);
    Ctx {
        a,
        p,
        srv,
        home,
        clock,
    }
}

/// The handler most tests use: hello for the hello path, `other` for everything else.
pub fn with_hello(
    h: HelloAnswer,
    other: impl Fn(&str, Option<&Value>) -> Reply + Send + Sync + 'static,
) -> impl Fn(&str, Option<&Value>) -> Reply + Send + Sync + 'static {
    move |path, body| {
        if path == "/api/station/hello" {
            Reply::Json(hello_json(&h))
        } else {
            other(path, body)
        }
    }
}

/// A shell script a test runs. Written by a shell of its own: a file this process held open for writing is inherited
/// by whatever another test forks at that moment, and then cannot be run ("Text file busy").
#[cfg(unix)]
#[allow(dead_code)]
pub fn write_script(path: &std::path::Path, body: &str) {
    use std::io::Write;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let text = format!("#!/bin/sh\n{body}\n");
    sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}
