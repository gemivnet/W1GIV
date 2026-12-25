//! One server of each kind with a made-up WSJT-X on 127.0.0.1 beside it and a fake rigctld as its radio.
#![allow(dead_code)]

#[path = "fake_rig.rs"]
pub mod fake_rig;

use fake_rig::FakeRig;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::Status;
use w1giv_server::{Options, serve_state, state::AppState};

pub const ME: &str = "N0CALL";
pub const TOKEN: &str = "invented-internal-token-0001"; // gitleaks:allow

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

pub fn skip() -> bool {
    let off = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if off {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the hub tests did NOT run");
    }
    off
}

fn free_udp() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Every default that leads outside, off.
fn env_for(dir: &Path, wsjtx: u16, psk: u16) -> HashMap<String, String> {
    let s = |v: &str| v.to_string();
    let mut e: HashMap<String, String> = [
        ("W1GIV_POTA", "0"),
        ("W1GIV_DXCLUSTER", "off"),
        ("W1GIV_CTY_URL", "off"),
        ("W1GIV_CALLOOK", "off"),
        ("W1GIV_WSJTX_WHO", "off"),
        // or both servers fetch the list from arrl.org 90 s after their start
        ("W1GIV_LOTW_USERS", "off"),
        ("TZ", "America/Denver"),
        ("RIGS_POLL_MS", "600000"),
        ("W1GIV_LICENSE_CLASS", "extra"),
    ]
    .into_iter()
    .map(|(k, v)| (s(k), s(v)))
    .collect();
    e.insert(s("W1GIV_WSJTX_PORT"), wsjtx.to_string());
    e.insert(s("W1GIV_PSK_UPLOAD"), format!("127.0.0.1:{psk}"));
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

/// Run a support script; its one line of JSON.
fn script(dir: &Path, name: &str, args: &[String], env: &HashMap<String, String>) -> (Ts, Value) {
    use std::os::unix::process::CommandExt;
    let r = root();
    let mut c = Command::new(r.join("node_modules/.bin/tsx"));
    c.arg(r.join("rust/crates/server/tests/support").join(name))
        .arg(dir)
        .args(args)
        .current_dir(&r)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir)
        .envs(env)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // held from the start: dropped (a panic below too), it ends the process and waits for it
    let mut child = Ts(c.spawn().expect("start tsx"));
    let mut out = child.0.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        assert!(
            out.read(&mut b).unwrap() == 1,
            "{name} ended without a ready line"
        );
        if b[0] != b'\n' {
            line.push(b[0]);
        } else if let Ok(v) = serde_json::from_slice(&line) {
            std::thread::spawn(move || {
                let mut sink = Vec::new();
                let _ = out.read_to_end(&mut sink);
            });
            return (child, v);
        } else {
            line.clear();
        }
    }
}

fn seed(dir: &Path, rig: u16, env: &HashMap<String, String>) -> PathBuf {
    let args = [rig.to_string(), "seed".to_string()];
    let (mut seeded, v) = script(dir, "radio-serve.ts", &args, env);
    assert!(seeded.0.wait().unwrap().success(), "seeding failed");
    PathBuf::from(v["db"].as_str().unwrap())
}

/// The made-up WSJT-X: what it was sent is kept, in order.
pub struct Wsjtx {
    sock: UdpSocket,
    got: Arc<Mutex<Vec<Vec<u8>>>>,
    sent: std::sync::atomic::AtomicU64,
}

impl Wsjtx {
    pub fn to(port: u16) -> Wsjtx {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.connect(("127.0.0.1", port)).unwrap();
        let got: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let (read, keep) = (sock.try_clone().unwrap(), got.clone());
        read.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 4096];
            // ends with the test: nobody else holds what is kept
            while Arc::strong_count(&keep) > 1 {
                if let Ok(n) = read.recv(&mut b) {
                    keep.lock().unwrap().push(b[..n].to_vec());
                }
            }
        });
        Wsjtx {
            sock,
            got,
            sent: Default::default(),
        }
    }

    pub fn send(&self, b: &[u8]) {
        // the port may not be bound yet: the caller waits for what it expects
        let _ = self.sock.send(b);
        self.sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Packets sent so far.
    pub fn sent(&self) -> u64 {
        self.sent.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn got(&self) -> Vec<Vec<u8>> {
        self.got.lock().unwrap().clone()
    }

    /// Kinds of the packets, by the number in the header.
    pub fn kinds(&self) -> Vec<u32> {
        self.got()
            .iter()
            .filter(|b| b.len() >= 12)
            .map(|b| u32::from_be_bytes(b[8..12].try_into().unwrap()))
            .collect()
    }
}

pub const REPLY: u32 = 4;
pub const HALT: u32 = 8;
pub const FREE_TEXT: u32 = 9;
pub const CONFIGURE: u32 = 15;

pub fn idle() -> Status {
    Status {
        dial_hz: 14_074_000.0,
        mode: "FT8".into(),
        tx_mode: "FT8".into(),
        de_call: ME.into(),
        de_grid: "DM79".into(),
        rx_df: 1500,
        tx_df: 1500,
        ..Status::default()
    }
}

pub fn status(s: &Status) -> Vec<u8> {
    codec::status("w", s)
}

/// A decode of the slot that just ended.
pub fn decode_at(message: &str, snr: i32, df: f64) -> Vec<u8> {
    decode_from("w", message, snr, df)
}

/// The same from the WSJT-X called `id`.
pub fn decode_from(id: &str, message: &str, snr: i32, df: f64) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let start = (now / 15_000) * 15_000 - 15_000;
    codec::decode(
        id,
        &w1giv_core::wsjtx::types::Decode {
            is_new: true,
            time_ms: (start % 86_400_000) as u32,
            snr,
            dt: 0.1,
            df,
            mode: "~".into(),
            message: message.into(),
            low_confidence: false,
            off_air: false,
        },
    )
}

pub struct Side {
    pub base: String,
    pub rig: FakeRig,
    pub db: PathBuf,
    pub client: reqwest::Client,
    pub wsjtx: Wsjtx,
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

    pub async fn view(&self) -> Value {
        let (s, t) = self.call("GET", "/api/wsjtx", None).await;
        assert_eq!(s, 200, "{t}");
        serde_json::from_str(&t).unwrap()
    }

    /// Waits for a condition on the page's view; the last view when it never holds.
    pub async fn until(&self, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let v = self.view().await;
            if f(&v) {
                return v;
            }
            assert!(Instant::now() < end, "waited for {what}: {v}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits for the WSJT-X side to have been sent this much of a kind.
    pub async fn sent(&self, kind: u32, n: usize) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.wsjtx.kinds().iter().filter(|&&k| k == kind).count() < n {
            assert!(
                Instant::now() < end,
                "waited for {n} packets of kind {kind}: {:?}",
                self.wsjtx.kinds()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub fn count(&self, kind: u32) -> usize {
        self.wsjtx.kinds().iter().filter(|&&k| k == kind).count()
    }

    /// WSJT-X appears: its status until the server has it.
    pub async fn connect(&self, s: &Status) {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            self.wsjtx.send(&status(s));
            let v = self.view().await;
            if v["instances"].as_array().is_some_and(|a| !a.is_empty()) {
                return;
            }
            assert!(Instant::now() < end, "the link never came up: {v}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub fn sql(&self, q: &str) {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .execute_batch(q)
            .unwrap();
    }

    pub fn text(&self, q: &str) -> String {
        let c = rusqlite::Connection::open(&self.db).unwrap();
        let _ = c.busy_timeout(Duration::from_secs(5));
        c.query_row(q, [], |r| r.get::<_, rusqlite::types::Value>(0))
            .map(|v| match v {
                rusqlite::types::Value::Text(t) => t,
                rusqlite::types::Value::Integer(i) => i.to_string(),
                _ => String::new(),
            })
            .unwrap_or_default()
    }
}

/// While set, the server behind does not answer `/api/spots`.
pub static HANG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The request lines the server behind was sent.
pub static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The TypeScript server behind, as far as this server needs it: it says both sides agree.
fn behind(owns: Arc<Mutex<String>>) -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let owns = owns.clone();
            std::thread::spawn(move || {
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let line = String::from_utf8_lossy(&b[..n]);
                let line = line.lines().next().unwrap_or("").to_string();
                let spots = line.contains("/api/spots");
                ASKED.lock().unwrap().push(line);
                if spots && HANG.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_secs(600));
                }
                let body = format!(r#"{{"owns":{}}}"#, owns.lock().unwrap());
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

pub struct Ours {
    pub side: Side,
    pub app: Arc<AppState>,
    pub psk: UdpSocket,
    /// What the server behind says is owned (a JSON list).
    pub owns: Arc<Mutex<String>>,
    task: tokio::task::JoinHandle<()>,
    _work: tempfile::TempDir,
}

impl std::ops::Deref for Ours {
    type Target = Side;
    fn deref(&self) -> &Side {
        &self.side
    }
}

impl Drop for Ours {
    fn drop(&mut self) {
        w1giv_server::radio::shutdown(&self.app, Duration::from_millis(200));
        self.task.abort();
    }
}

pub async fn ours(extra: &[(&str, &str)], before: &str) -> Ours {
    for _ in 0..5 {
        let o = ours_once(extra, before).await;
        // as for TypeScript: a packet sent before the port is bound is lost
        let end = Instant::now() + Duration::from_secs(20);
        let listening = loop {
            let l = o.view().await["listening"].clone();
            if l["port"] != 0 || !l["error"].is_null() || Instant::now() > end {
                break l;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        if listening["error"].is_null() {
            return o;
        }
    }
    panic!("no free port for the WSJT-X link");
}

async fn ours_once(extra: &[(&str, &str)], before: &str) -> Ours {
    let work = tempfile::tempdir().unwrap();
    let rig = FakeRig::start();
    let psk = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = free_udp();
    let mut env = env_for(work.path(), port, psk.local_addr().unwrap().port());
    let db = seed(work.path(), rig.port, &env);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(before)
        .unwrap();
    let owns = Arc::new(Mutex::new(r#"["radio"]"#.to_string()));
    let ts_url = format!("http://127.0.0.1:{}", behind(owns.clone()));
    env.insert("W1GIV_RUST_OWNS".into(), "radio".into());
    env.insert("W1GIV_INTERNAL_TOKEN".into(), TOKEN.into());
    env.insert("W1GIV_TS_URL".into(), ts_url.clone());
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let app = AppState::new(&Options {
        env,
        ts_url,
        app_root: root(),
    });
    w1giv_server::radio::hub::install(&app);
    let (bound, task) = serve_state(app.clone(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let side = Side {
        base: format!("http://{bound}"),
        rig,
        db,
        client: reqwest::Client::new(),
        wsjtx: Wsjtx::to(port),
    };
    Ours {
        side,
        app,
        psk,
        owns,
        task,
        _work: work,
    }
}

pub struct Theirs {
    pub side: Side,
    _child: Ts,
    _work: tempfile::TempDir,
}

impl std::ops::Deref for Theirs {
    type Target = Side;
    fn deref(&self) -> &Side {
        &self.side
    }
}

pub async fn theirs(extra: &[(&str, &str)], before: &str) -> Theirs {
    for _ in 0..5 {
        let t = theirs_once(extra, before).await;
        // it binds after it has said it is ready: until the port or the reason shows
        let end = Instant::now() + Duration::from_secs(20);
        let listening = loop {
            let l = t.view().await["listening"].clone();
            if l["port"] != 0 || !l["error"].is_null() || Instant::now() > end {
                break l;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        if listening["error"].is_null() {
            return t;
        }
    }
    panic!("no free port for the WSJT-X link");
}

async fn theirs_once(extra: &[(&str, &str)], before: &str) -> Theirs {
    let work = tempfile::tempdir().unwrap();
    let rig = FakeRig::start();
    let port = free_udp();
    let mut env = env_for(work.path(), port, free_udp());
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let db = seed(work.path(), rig.port, &env);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(before)
        .unwrap();
    let (child, v) = script(work.path(), "hub-serve.ts", &[], &env);
    let base = format!("http://127.0.0.1:{}", v["port"].as_u64().unwrap());
    Theirs {
        side: Side {
            base,
            rig,
            db,
            client: reqwest::Client::new(),
            wsjtx: Wsjtx::to(port),
        },
        _child: child,
        _work: work,
    }
}

/// Times are one value, whichever way they are written.
pub fn mask(v: &Value) -> Value {
    static ISO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d{3})?Z").unwrap());
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d\d:\d\d(:\d\d)?\b").unwrap());
    // the two answer the same click a moment apart
    static SLOT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b\d+\.\d s (into|before) the slot").unwrap());
    match v {
        Value::String(s) => {
            let s = ISO.replace_all(s, "<time>");
            let s = CLOCK.replace_all(&s, "<clock>");
            json!(SLOT.replace_all(&s, "<s> s $1 the slot"))
        }
        Value::Number(n) if n.as_f64().is_some_and(|n| n > 1.0e12) => json!("<ms>"),
        Value::Array(a) => Value::Array(a.iter().map(mask).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| !matches!(k.as_str(), "boot" | "listening"))
                // how long ago, to the millisecond
                .map(|(k, v)| match k.as_str() {
                    "sinceMs" | "stalledS" | "noAudioS" if v.is_number() => {
                        (k.clone(), json!("<s>"))
                    }
                    // one a second while the guard reads the radio: how many is the clock's matter
                    "samples" if v.as_array().is_some_and(|a| !a.is_empty()) => {
                        (k.clone(), json!("<samples>"))
                    }
                    _ => (k.clone(), mask(v)),
                })
                .collect(),
        ),
        v => v.clone(),
    }
}
