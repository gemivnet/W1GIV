//! What the radio tests share: the two servers, the stand-ins around them and the helpers.
#![allow(dead_code, unused_imports, unused_macros)]

#[path = "fake_rig.rs"]
pub mod fake_rig;

use fake_rig::{FakeRig, How};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use w1giv_server::radio::{Hub, WsjtxStatus};
use w1giv_server::{Options, serve_state, state::AppState};

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

pub fn skip() -> bool {
    let off = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if off {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the radio tests did NOT run");
    }
    off
}

/// Every default that leads outside, off.
pub fn env_for(dir: &Path) -> HashMap<String, String> {
    let s = |v: &str| v.to_string();
    let mut e: HashMap<String, String> = [
        ("W1GIV_POTA", "0"),
        ("W1GIV_DXCLUSTER", "off"),
        ("W1GIV_CTY_URL", "off"),
        ("W1GIV_CALLOOK", "off"),
        ("W1GIV_WSJTX_PORT", "off"),
        ("TZ", "America/Denver"),
        ("RIGS_POLL_MS", "600000"),
        ("W1GIV_LICENSE_CLASS", "extra"),
    ]
    .into_iter()
    .map(|(k, v)| (s(k), s(v)))
    .collect();
    e.insert(s("W1GIV_DATA"), dir.display().to_string());
    e.insert(
        s("W1GIV_STATIONS"),
        root()
            .join("test/fixtures/stations.yaml")
            .display()
            .to_string(),
    );
    e.insert(s("TQSLDIR"), dir.join("tqsl").display().to_string());
    e
}

pub struct Ts(Child);

impl Drop for Ts {
    fn drop(&mut self) {
        // the group this test started, and nothing else
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// Run the support script; its one line of JSON.
pub fn script(dir: &Path, rig: u16, mode: &str, env: &HashMap<String, String>) -> (Ts, Value) {
    use std::os::unix::process::CommandExt;
    let r = root();
    let mut c = Command::new(r.join("node_modules/.bin/tsx"));
    c.arg(r.join("rust/crates/server/tests/support/radio-serve.ts"))
        .arg(dir)
        .arg(rig.to_string())
        .arg(mode)
        .current_dir(&r)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir)
        .envs(env)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = c.spawn().expect("start tsx");
    let mut out = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
        line.push(b[0]);
    }
    let v = serde_json::from_slice(&line)
        .unwrap_or_else(|e| panic!("{mode}: {:?}: {e}", String::from_utf8_lossy(&line)));
    (Ts(child), v)
}

pub const TOKEN: &str = "invented-internal-token-0001"; // gitleaks:allow

/// What the WSJT-X side would be.
#[derive(Default)]
pub struct FakeHub {
    pub held: Mutex<Option<String>>,
    /// The server asking: its job leases hold, as they do for the real hub.
    pub app: Mutex<std::sync::Weak<AppState>>,
    pub status: Mutex<Option<WsjtxStatus>>,
    pub notes: Mutex<Vec<String>>,
    /// What else was asked of it, in order.
    pub calls: Mutex<Vec<String>>,
    pub on_air: std::sync::atomic::AtomicBool,
    pub clicks: std::sync::atomic::AtomicU64,
    /// Run once, the next time the server makes the call named.
    pub hook: Mutex<Option<Hook>>,
}

pub type Hook = (&'static str, Box<dyn FnOnce() + Send>);

impl FakeHub {
    fn ran(&self, name: &str) {
        let due = {
            let mut h = self.hook.lock().unwrap();
            h.as_ref()
                .is_some_and(|h| h.0 == name)
                .then(|| h.take())
                .flatten()
        };
        if let Some((_, f)) = due {
            f();
        }
    }
}

impl Hub for FakeHub {
    fn held_reason(&self, _for_wsjtx: bool) -> Option<String> {
        // as `radio::hub` answers: the transmit lock, then whoever has the active radio
        let lock = self.held.lock().unwrap().clone();
        let job = self.app.lock().unwrap().upgrade().and_then(|a| {
            let rig = w1giv_server::radio::active_rig(&a).ok().flatten()?;
            a.radio.holder(rig)
        });
        let was = w1giv_core::wsjtx::guards::held_reason(
            lock.as_deref().map(|r| (r, f64::MAX)),
            None,
            job.as_deref(),
            0.0,
        );
        // (after the answer is read: a test starts something between the look and what follows it)
        self.ran("held_reason");
        was
    }
    fn quiet(&self, rig: i64) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("quiet {rig}"));
        // a WSJT-X that is still transmitting is not quiet
        if self.transmitting() {
            return Err("WSJT-X, which is still set to transmit,".into());
        }
        Ok(())
    }
    fn power_set(&self, _rig: i64) {}
    fn status(&self) -> Option<WsjtxStatus> {
        self.calls.lock().unwrap().push("status".into());
        self.status.lock().unwrap().clone()
    }
    fn transmitting(&self) -> bool {
        self.on_air.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn halt_auto(&self) {
        self.calls.lock().unwrap().push("halt_auto".into());
        self.ran("halt_auto");
    }
    fn hold_tx(&self, reason: &str, _ms: u64) {
        self.calls.lock().unwrap().push("hold_tx".into());
        *self.held.lock().unwrap() = Some(reason.into());
        self.ran("hold_tx");
    }
    fn release_tx(&self) {
        *self.held.lock().unwrap() = None;
    }
    fn calls(&self) -> u64 {
        self.ran("calls");
        self.clicks.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn note(&self, text: &str, _level: Option<&str>) {
        self.notes.lock().unwrap().push(text.into());
    }
}

/// The TypeScript server behind, as far as the start needs it: it says both sides agree.
pub fn behind() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            std::thread::spawn(move || {
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b);
                let body = r#"{"owns":["radio"]}"#;
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    port
}

pub struct Side {
    pub base: String,
    pub rig: FakeRig,
    pub db: PathBuf,
    pub client: reqwest::Client,
}

impl Side {
    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
        let mut r = self
            .client
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .header("x-w1giv", "1")
            .header("content-type", "application/json");
        if let Some(b) = body {
            r = r.body(b.to_string());
        }
        let r = r
            .send()
            .await
            .unwrap_or_else(|e| panic!("{method} {path}: {e}"));
        let status = r.status().as_u16();
        (status, r.text().await.unwrap())
    }

    pub fn sql(&self, q: &str) {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .execute_batch(q)
            .unwrap();
    }

    /// The first value, or nothing.
    pub fn sql_text(&self, q: &str) -> String {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(q, [], |r| r.get(0))
            .unwrap_or_default()
    }
}

pub struct Ours {
    pub side: Side,
    pub app: Arc<AppState>,
    pub hub: Arc<FakeHub>,
    pub task: tokio::task::JoinHandle<()>,
    pub _work: tempfile::TempDir,
}

impl Drop for Ours {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn ours(extra: &[(&str, &str)]) -> Ours {
    ours_after(extra, "").await
}

/// As `ours`, with the log changed before the server starts.
pub async fn ours_after(extra: &[(&str, &str)], before: &str) -> Ours {
    let work = tempfile::tempdir().unwrap();
    let rig = FakeRig::start();
    let mut env = env_for(work.path());
    let (mut seeded, v) = script(work.path(), rig.port, "seed", &env);
    assert!(seeded.0.wait().unwrap().success(), "seeding failed");
    let db = PathBuf::from(v["db"].as_str().unwrap());
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(before)
        .unwrap();
    let ts_url = format!("http://127.0.0.1:{}", behind());
    env.insert("W1GIV_RUST_OWNS".into(), "radio".into());
    env.insert("W1GIV_INTERNAL_TOKEN".into(), TOKEN.into());
    env.insert("W1GIV_TS_URL".into(), ts_url.clone());
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let app = AppState::new(&Options {
        env,
        ts_url,
        app_root: root(),
    });
    let hub = Arc::new(FakeHub::default());
    *hub.app.lock().unwrap() = Arc::downgrade(&app);
    app.radio.provide_hub(hub.clone());
    let (bound, task) = serve_state(app.clone(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let side = Side {
        base: format!("http://{bound}"),
        rig,
        db,
        client: reqwest::Client::new(),
    };
    Ours {
        side,
        app,
        hub,
        task,
        _work: work,
    }
}

pub async fn theirs() -> (Side, Ts, tempfile::TempDir) {
    theirs_with(&[]).await
}

pub async fn theirs_with(extra: &[(&str, &str)]) -> (Side, Ts, tempfile::TempDir) {
    let work = tempfile::tempdir().unwrap();
    let rig = FakeRig::start();
    let mut env = env_for(work.path());
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let (mut seeded, v) = script(work.path(), rig.port, "seed", &env);
    assert!(seeded.0.wait().unwrap().success(), "seeding failed");
    let db = PathBuf::from(v["db"].as_str().unwrap());
    let (child, v) = script(work.path(), rig.port, "serve", &env);
    let base = format!("http://127.0.0.1:{}", v["port"].as_u64().unwrap());
    (
        Side {
            base,
            rig,
            db,
            client: reqwest::Client::new(),
        },
        child,
        work,
    )
}

/// Times are one value, and the fake rig's port another.
pub fn mask(t: &str, port: u16) -> String {
    static AT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z").unwrap());
    // the port as a whole number only: its digits also turn up inside frequencies
    let whole = Regex::new(&format!(r"\b{port}\b")).unwrap();
    whole
        .replace_all(&AT.replace_all(t, "<time>"), "<port>")
        .into_owned()
}

/// What would put a signal on the air.
pub fn keying(c: &str) -> bool {
    c == "T 1" || c.starts_with("b ") || c == "G TUNE" || c == "U TUNER 1"
}

pub fn none_keyed(rig: &FakeRig) {
    let sent = rig.commands();
    assert!(!sent.iter().any(|c| keying(c)), "keyed: {sent:?}");
}

/// The position of the first `cmd` after position `from`.
pub fn after(sent: &[String], from: usize, cmd: &str) -> Option<usize> {
    sent.iter()
        .skip(from)
        .position(|c| c == cmd)
        .map(|i| i + from)
}

pub fn first(sent: &[String], cmd: &str) -> usize {
    after(sent, 0, cmd).unwrap_or_else(|| panic!("no {cmd}: {sent:?}"))
}

pub fn tune_body(seconds: u32) -> Option<Value> {
    Some(json!({ "watts": 10, "seconds": seconds }))
}

/// A request carried out while the test goes on.
pub fn spawn(
    o: &Ours,
    path: &'static str,
    body: Option<Value>,
) -> tokio::task::JoinHandle<(u16, String)> {
    let side = Side {
        base: o.side.base.clone(),
        rig: o.side.rig.clone(),
        db: o.side.db.clone(),
        client: o.side.client.clone(),
    };
    tokio::spawn(async move { side.call("POST", path, body).await })
}

pub async fn wait_for(rig: &FakeRig, cmd: &str) {
    let (rig, cmd) = (rig.clone(), cmd.to_string());
    tokio::task::spawn_blocking(move || rig.until_sent(&cmd))
        .await
        .unwrap();
}

pub async fn wait_until(
    rig: &FakeRig,
    what: &'static str,
    f: impl Fn(&[fake_rig::Sent]) -> bool + Send + 'static,
) {
    let rig = rig.clone();
    tokio::task::spawn_blocking(move || rig.until(what, f))
        .await
        .unwrap();
}

pub async fn halt(o: &Ours) {
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || w1giv_server::radio::halt(&app))
        .await
        .unwrap();
}

/// Sockets of this process that reach past this machine.
pub fn outside() -> Vec<String> {
    let mine: std::collections::HashSet<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|f| std::fs::read_link(f.ok()?.path()).ok())
        .filter_map(|l| {
            l.to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')
                .map(String::from)
        })
        .collect();
    let mut out = vec![];
    for file in [
        "/proc/net/tcp",
        "/proc/net/tcp6",
        "/proc/net/udp",
        "/proc/net/udp6",
    ] {
        for line in std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .skip(1)
        {
            let f: Vec<&str> = line.split_whitespace().collect();
            let remote = f[2].split(':').next().unwrap();
            let local_or_none = remote.chars().all(|c| c == '0')
                || remote == "0100007F"
                || remote == "00000000000000000000000001000000"
                || remote == "0000000000000000FFFF00000100007F";
            if mine.contains(f[9]) && !local_or_none {
                out.push(line.to_string());
            }
        }
    }
    out
}

macro_rules! safety {
    ($name:ident, $body:block) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            if skip() {
                return;
            }
            $body
            assert_eq!(outside(), Vec::<String>::new(), "a connection past this machine");
        }
    };
}

/// Ask until `done`.
pub async fn poll(s: &Side, path: &str, done: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(90);
    loop {
        let v: Value = serde_json::from_str(&s.call("GET", path, None).await.1).unwrap();
        if done(&v) {
            return v;
        }
        assert!(Instant::now() < end, "{path}: {v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The space station's elements (public), and an invented repeater on it, so both directions are tracked.
pub const ELEMENTS: &str = "INSERT INTO sats_tle VALUES (25544, 'ISS (ZARYA)', \
    '1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993', \
    '2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736', '2026-12-08T00:00:00.000Z'); \
    INSERT INTO sats_tx VALUES ('invented-1', 25544, '{\"uuid\":\"invented-1\",\"norad\":25544,\"description\":\"FM repeater\",\
    \"type\":\"Transceiver\",\"service\":\"Amateur\",\"mode\":\"FM\",\"uplinkMode\":\"FM\",\"uplinkLow\":145990000,\
    \"uplinkHigh\":null,\"downlinkLow\":437800000,\"downlinkHigh\":null,\"invert\":false}')";

/// A moment three minutes into the next pass after 2026-12-08 12:00 UTC.
pub async fn during_a_pass() -> String {
    let (a, _child, _work) = theirs_with(&[("W1GIV_FAKE_NOW", "2026-12-08T12:00:00.000Z")]).await;
    a.sql(ELEMENTS);
    let text = a.call("GET", "/api/sats/passes?hours=48", None).await.1;
    let at = Regex::new(r#""aos":"(2026-12-\d\dT\d\d):(\d\d):"#).unwrap();
    let c = at
        .captures_iter(&text)
        .find(|c| c[2].parse::<u32>().unwrap() < 55)
        .unwrap_or_else(|| panic!("no pass: {text}"));
    format!("{}:{:02}:30.000Z", &c[1], c[2].parse::<u32>().unwrap() + 3)
}

/// The station app's side of the analyzer: it answers each job until the test ends.
pub fn analyzer(
    s: &Side,
    standard: Arc<Mutex<&'static str>>,
    got: Arc<Mutex<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    let (base, client) = (s.base.clone(), s.client.clone());
    tokio::spawn(async move {
        let post = async |path: &str, body: Value| -> Value {
            let r = client
                .post(format!("{base}{path}"))
                .header("x-w1giv", "1")
                .header("content-type", "application/json")
                .body(body.to_string())
                .send()
                .await;
            match r {
                Ok(r) => {
                    serde_json::from_str(&r.text().await.unwrap_or_default()).unwrap_or_default()
                }
                Err(_) => Value::Null,
            }
        };
        loop {
            let job = post(
                "/api/vna/agent",
                json!({ "present": true, "port": "COM9", "host": "invented" }),
            )
            .await["job"]
                .clone();
            let Some(commands) = job["commands"].as_array() else {
                continue;
            };
            let outputs: Vec<String> = commands
                .iter()
                .map(|c| {
                    let cmd = c["cmd"].as_str().unwrap();
                    got.lock().unwrap().push(cmd.to_string());
                    let w: Vec<&str> = cmd.split(' ').collect();
                    match w[0] {
                        "version" => "version\r\n1.2.3\r\nch>".into(),
                        "info" => "Board: NanoVNA-H4\r\nBuild [p:401, IF:12k]".into(),
                        _ => {
                            let (f0, f1, n): (f64, f64, usize) = (
                                w[1].parse().unwrap(),
                                w[2].parse().unwrap(),
                                w[3].parse().unwrap(),
                            );
                            let (re, im) = match *standard.lock().unwrap() {
                                "open" => (0.98, 0.01),
                                "short" => (-0.98, 0.01),
                                "load" => (0.004, 0.002),
                                _ => (0.2, -0.1),
                            };
                            (0..n)
                                .map(|i| {
                                    format!(
                                        "{} {re} {im}",
                                        (f0 + (f1 - f0) * i as f64 / (n as f64 - 1.0).max(1.0))
                                            .round()
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        }
                    }
                })
                .collect();
            post(
                "/api/vna/agent/result",
                json!({ "id": job["id"], "outputs": outputs }),
            )
            .await;
        }
    })
}
