//! The radio unit: the same requests go to the TypeScript server with one fake rigctld and to this server with
//! another, and what each radio was sent is compared byte for byte and in order, with the answers. Then the safety
//! rules, on this server alone. Every address is on 127.0.0.1 and every default that leads outside is switched off.
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose. No radio is ever connected to.

#[path = "support/fake_rig.rs"]
mod fake_rig;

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

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

fn skip() -> bool {
    let off = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if off {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the radio tests did NOT run");
    }
    off
}

/// Every default that leads outside, off.
fn env_for(dir: &Path) -> HashMap<String, String> {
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

struct Ts(Child);

impl Drop for Ts {
    fn drop(&mut self) {
        // the group this test started, and nothing else
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// Run the support script; its one line of JSON.
fn script(dir: &Path, rig: u16, mode: &str, env: &HashMap<String, String>) -> (Ts, Value) {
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

const TOKEN: &str = "invented-internal-token-0001"; // gitleaks:allow

/// What the WSJT-X side would be.
#[derive(Default)]
struct FakeHub {
    held: Mutex<Option<String>>,
    status: Mutex<Option<WsjtxStatus>>,
    notes: Mutex<Vec<String>>,
}

impl Hub for FakeHub {
    fn held_reason(&self, _for_wsjtx: bool) -> Option<String> {
        self.held.lock().unwrap().clone()
    }
    fn quiet(&self, _rig: i64) -> Result<(), String> {
        Ok(())
    }
    fn power_set(&self, _rig: i64) {}
    fn status(&self) -> Option<WsjtxStatus> {
        self.status.lock().unwrap().clone()
    }
    fn transmitting(&self) -> bool {
        false
    }
    fn halt_auto(&self) {}
    fn hold_tx(&self, reason: &str, _ms: u64) {
        *self.held.lock().unwrap() = Some(reason.into());
    }
    fn release_tx(&self) {
        *self.held.lock().unwrap() = None;
    }
    fn note(&self, text: &str, _level: Option<&str>) {
        self.notes.lock().unwrap().push(text.into());
    }
}

/// The TypeScript server behind, as far as the start needs it: it says both sides agree.
fn behind() -> u16 {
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

struct Side {
    base: String,
    rig: FakeRig,
    db: PathBuf,
    client: reqwest::Client,
}

impl Side {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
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

    fn sql(&self, q: &str) {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .execute_batch(q)
            .unwrap();
    }

    /// The first value, or nothing.
    fn sql_text(&self, q: &str) -> String {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(q, [], |r| r.get(0))
            .unwrap_or_default()
    }
}

struct Ours {
    side: Side,
    app: Arc<AppState>,
    hub: Arc<FakeHub>,
    task: tokio::task::JoinHandle<()>,
    _work: tempfile::TempDir,
}

impl Drop for Ours {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn ours(extra: &[(&str, &str)]) -> Ours {
    ours_after(extra, "").await
}

/// As `ours`, with the log changed before the server starts.
async fn ours_after(extra: &[(&str, &str)], before: &str) -> Ours {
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

async fn theirs() -> (Side, Ts, tempfile::TempDir) {
    theirs_with(&[]).await
}

async fn theirs_with(extra: &[(&str, &str)]) -> (Side, Ts, tempfile::TempDir) {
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
fn mask(t: &str, port: u16) -> String {
    static AT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z").unwrap());
    AT.replace_all(t, "<time>")
        .replace(&port.to_string(), "<port>")
}

/// What one step did: the answer and what the radio was sent.
#[derive(Debug, Clone, PartialEq)]
struct Did {
    status: u16,
    body: String,
    sent: Vec<String>,
}

async fn step(
    s: &Side,
    setup: &dyn Fn(&FakeRig),
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Did {
    // the radio as at the start, and no watcher left over from the step before
    s.rig.reset();
    setup(&s.rig);
    let before = s.rig.log().len();
    let (status, text) = s.call(method, path, body).await;
    // what is sent after the answer (the poll that follows a change) has arrived once the log is quiet
    let mut n = s.rig.log().len();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let m = s.rig.log().len();
        if m == n {
            break;
        }
        n = m;
    }
    Did {
        status,
        body: mask(&text, s.rig.port),
        sent: s.rig.commands()[before..].to_vec(),
    }
}

/// The two things that may differ, taken out of both logs. A watcher's own loop may or may not add one more identical
/// poll after a change (it depends on which of two timers fires first, in both servers), and this server reads PTT back
/// after every unkey, where the TypeScript does only after the last one.
fn comparable(sent: &[String]) -> Vec<String> {
    const POLL: [&str; 5] = ["f", "m", "t", "l STRENGTH", "l RFPOWER"];
    let mut out: Vec<String> = vec![];
    for c in sent {
        if c == "t" && out.last().is_some_and(|l| l == "T 0") {
            continue;
        }
        out.push(c.clone());
        let n = out.len();
        if n >= 10 && out[n - 5..] == POLL && out[n - 10..n - 5] == POLL {
            out.truncate(n - 5);
        }
    }
    out
}

type Setup = fn(&FakeRig);

fn plain(_: &FakeRig) {}

/// Request and answer: everything the radio was sent must be the same.
fn scenarios() -> Vec<(
    &'static str,
    Setup,
    &'static str,
    &'static str,
    Option<Value>,
)> {
    let set = |b: Value| ("POST", "/api/rigs/1/set", Some(b));
    let mut out: Vec<(
        &'static str,
        Setup,
        &'static str,
        &'static str,
        Option<Value>,
    )> = vec![
        ("state", plain, "GET", "/api/rigs/1/state", None),
        (
            "state of the active rig",
            plain,
            "GET",
            "/api/rigs/active/state",
            None,
        ),
        ("no such rig", plain, "GET", "/api/rigs/99/state", None),
        (
            "set a rig that is not there",
            plain,
            "POST",
            "/api/rigs/99/set",
            Some(json!({ "freq": 14074000 })),
        ),
        ("tune auto", plain, "GET", "/api/tune/auto", None),
        (
            "tune auto off",
            plain,
            "POST",
            "/api/tune/auto",
            Some(json!({ "on": false })),
        ),
    ];
    let sets: Vec<(&'static str, Setup, Value)> = vec![
        ("set a frequency", plain, json!({ "freq": 14076000 })),
        ("set data mode", plain, json!({ "mode": "PKTUSB" })),
        ("set the power", plain, json!({ "power": 20 })),
        (
            "set another band, mode and power",
            plain,
            json!({ "freq": 7074000, "mode": "PKTUSB", "power": 30 }),
        ),
        (
            "set 60 m",
            plain,
            json!({ "freq": 5357000, "mode": "PKTUSB" }),
        ),
        (
            "set 60 m in a mode it does not allow",
            plain,
            json!({ "freq": 5357000, "mode": "AM" }),
        ),
        (
            "set out of 60 m",
            |r| r.set(|s| s.freq = 5_357_000),
            json!({ "freq": 14074000, "power": 80 }),
        ),
        ("set nothing", plain, json!({})),
        ("set a frequency out of range", plain, json!({ "freq": 5 })),
        ("set too much power", plain, json!({ "power": 500 })),
        (
            "set while transmitting",
            |r| r.set(|s| s.ptt = 1),
            json!({ "freq": 14076000 }),
        ),
        (
            "set when PTT cannot be read",
            |r| r.rule("t", How::Refuse(-11), 0),
            json!({ "freq": 14076000 }),
        ),
        (
            "the radio refuses the frequency",
            |r| r.rule("F", How::Refuse(-9), 0),
            json!({ "freq": 14076000 }),
        ),
        (
            "the radio refuses the mode on 60 m",
            |r| r.rule("M", How::Refuse(-9), 1),
            json!({ "freq": 5357000, "mode": "USB" }),
        ),
        (
            "silent on the frequency",
            |r| r.rule("F", How::Silent, 0),
            json!({ "freq": 14076000 }),
        ),
        (
            "slow on the frequency",
            |r| r.rule("F", How::Slow(400), 0),
            json!({ "freq": 14076000 }),
        ),
        (
            "half an answer to the frequency",
            |r| r.rule("F", How::Half, 1),
            json!({ "freq": 14076000 }),
        ),
        (
            "closes on the frequency",
            |r| r.rule("F", How::Close, 1),
            json!({ "freq": 14076000 }),
        ),
        (
            "silent on everything",
            |r| r.rule("f", How::Silent, 0),
            json!({ "freq": 14076000 }),
        ),
    ];
    for (name, setup, b) in sets {
        let (m, p, b) = set(b);
        out.push((name, setup, m, p, b));
    }
    let cw: Setup = |r| r.set(|s| s.mode = "CW".into());
    out.extend([
        (
            "morse",
            cw,
            "POST",
            "/api/rigs/1/morse",
            Some(json!({ "text": "cq de n0call" })),
        ),
        (
            "morse in USB",
            plain as Setup,
            "POST",
            "/api/rigs/1/morse",
            Some(json!({ "text": "TEST" })),
        ),
        (
            "morse out of band",
            |r: &FakeRig| {
                r.set(|s| {
                    s.mode = "CW".into();
                    s.freq = 13_000_000;
                })
            },
            "POST",
            "/api/rigs/1/morse",
            Some(json!({ "text": "TEST" })),
        ),
        (
            "morse with a bad character",
            cw,
            "POST",
            "/api/rigs/1/morse",
            Some(json!({ "text": "a;b" })),
        ),
        (
            "morse refused",
            |r: &FakeRig| {
                r.set(|s| s.mode = "CW".into());
                r.rule("b", How::Refuse(-9), 0)
            },
            "POST",
            "/api/rigs/1/morse",
            Some(json!({ "text": "TEST" })),
        ),
        (
            "morse stop",
            plain,
            "POST",
            "/api/rigs/1/morse",
            Some(json!({ "stop": true })),
        ),
        (
            "a memory channel",
            plain,
            "POST",
            "/api/rigs/1/memory",
            Some(json!({ "channel": 5 })),
        ),
        (
            "no memory channel",
            plain,
            "POST",
            "/api/rigs/1/memory",
            Some(json!({})),
        ),
        (
            "tune",
            plain,
            "POST",
            "/api/tune",
            Some(json!({ "watts": 10, "seconds": 1 })),
        ),
        (
            "tune sweep",
            plain,
            "POST",
            "/api/tune",
            Some(json!({ "watts": 10, "seconds": 1, "lo": 14000000, "hi": 14350000, "points": 2 })),
        ),
        (
            "tune into a bad match",
            |r: &FakeRig| r.set(|s| s.swr = 4.0),
            "POST",
            "/api/tune",
            Some(json!({ "watts": 10, "seconds": 1 })),
        ),
        (
            "tune, too many watts",
            plain,
            "POST",
            "/api/tune",
            Some(json!({ "watts": 90 })),
        ),
        (
            "tune while transmitting",
            |r: &FakeRig| r.set(|s| s.ptt = 1),
            "POST",
            "/api/tune",
            Some(json!({ "watts": 10 })),
        ),
        (
            "tune, the radio refuses to key",
            |r: &FakeRig| r.rule("T 1", How::Refuse(-9), 0),
            "POST",
            "/api/tune",
            Some(json!({ "watts": 10, "seconds": 1 })),
        ),
        (
            "tune, silent after keying",
            |r: &FakeRig| r.rule("l SWR", How::Silent, 1),
            "POST",
            "/api/tune",
            Some(json!({ "watts": 10, "seconds": 1 })),
        ),
        ("the tuner", plain, "POST", "/api/tune/tuner", None),
        (
            "the tuner, outside the bands",
            |r: &FakeRig| r.set(|s| s.freq = 13_000_000),
            "POST",
            "/api/tune/tuner",
            None,
        ),
        (
            "the tuner, the radio says no",
            |r: &FakeRig| r.rule("G TUNE", How::Refuse(-9), 0),
            "POST",
            "/api/tune/tuner",
            None,
        ),
    ]);
    let p = plain as Setup;
    out.extend([
        ("scanner", p, "GET", "/api/scanner", None),
        (
            "scanner available",
            p,
            "GET",
            "/api/scanner/available",
            None,
        ),
        ("stop with no scan", p, "POST", "/api/scanner/stop", None),
        ("skip with no scan", p, "POST", "/api/scanner/skip", None),
        ("forget the hits", p, "DELETE", "/api/scanner/hits", None),
        (
            "scan of nothing",
            p,
            "POST",
            "/api/scanner/start",
            Some(json!({ "groups": ["No Such"] })),
        ),
        (
            "scan of too wide a range",
            p,
            "POST",
            "/api/scanner/start",
            Some(json!({ "range": { "fromHz": 1000000, "toHz": 900000000, "stepHz": 1000 } })),
        ),
        (
            "scan on a rig that is not there",
            p,
            "POST",
            "/api/scanner/start",
            Some(json!({ "rig": 9 })),
        ),
        ("the satellite tracker", p, "GET", "/api/sats/track", None),
        (
            "offset with nothing armed",
            p,
            "PUT",
            "/api/sats/track",
            Some(json!({ "offsetHz": 100 })),
        ),
        (
            "stop with nothing armed",
            p,
            "POST",
            "/api/sats/track/stop",
            None,
        ),
        ("arm nothing", p, "POST", "/api/sats/track", Some(json!({}))),
        ("noise page", p, "GET", "/api/noise", None),
        (
            "noise page of a band",
            p,
            "GET",
            "/api/noise?days=3&band=20M",
            None,
        ),
        ("no such noise scan", p, "GET", "/api/noise/scans/9", None),
        (
            "delete a noise scan",
            p,
            "DELETE",
            "/api/noise/scans/9",
            None,
        ),
        (
            "stop with no noise scan",
            p,
            "POST",
            "/api/noise/scan/stop",
            None,
        ),
        (
            "import no noise scan",
            p,
            "POST",
            "/api/noise/import",
            Some(json!({})),
        ),
        (
            "receive audio",
            p,
            "GET",
            "/api/noise/audio?minutes=2",
            None,
        ),
        (
            "receive audio levels",
            p,
            "POST",
            "/api/noise/audio",
            Some(json!({ "at": 1, "levels": [1, 2] })),
        ),
        ("memory job", p, "GET", "/api/rigs/1/radio", None),
        (
            "memory write of a rig that is not there",
            p,
            "POST",
            "/api/rigs/9/radio/write",
            Some(json!({})),
        ),
        (
            "memory read of a bad range",
            p,
            "POST",
            "/api/rigs/1/radio/read",
            Some(json!({ "from": 9, "to": 1 })),
        ),
        (
            "memory import with no read",
            p,
            "POST",
            "/api/rigs/1/radio/import",
            Some(json!({})),
        ),
        ("analyzer status", p, "GET", "/api/vna/status", None),
        ("analyzer job", p, "GET", "/api/vna/job", None),
        (
            "calibrate without a profile",
            p,
            "POST",
            "/api/vna/calibrate",
            Some(json!({ "standard": "open" })),
        ),
        (
            "calibrate the wrong way round",
            p,
            "POST",
            "/api/vna/calibrate",
            Some(json!({ "standard": "load" })),
        ),
        (
            "measure without a profile",
            p,
            "POST",
            "/api/vna/measure",
            Some(json!({ "antenna": 1 })),
        ),
        (
            "live without the helper",
            p,
            "POST",
            "/api/vna/live",
            Some(json!({ "antenna": 1, "start": 7, "stop": 8 })),
        ),
        (
            "cancel a calibration",
            p,
            "POST",
            "/api/vna/calibrate/cancel",
            None,
        ),
        (
            "a result of no job",
            p,
            "POST",
            "/api/vna/agent/result",
            Some(json!({ "id": 7, "outputs": [] })),
        ),
        (
            "send no JSON",
            p,
            "POST",
            "/api/rigs/1/set",
            Some(json!("not an object")),
        ),
    ]);
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_radio_is_sent_what_the_typescript_sends() {
    if skip() {
        return;
    }
    let mut different = vec![];
    for (name, setup, method, path, body) in scenarios() {
        // a fresh pair for each: no watcher, cache or memory mode is carried over
        let (a, _child, _work) = theirs().await;
        let b = ours(&[]).await;
        let mut x = step(&a, &setup, method, path, body.clone()).await;
        let mut y = step(&b.side, &setup, method, path, body).await;
        // how often a tune asks for the meters depends on the clock
        x.sent = comparable(&x.sent);
        y.sent = comparable(&y.sent);
        if x != y {
            different.push(format!("== {name}\n  TypeScript {x:?}\n  Rust       {y:?}"));
        }
    }
    if let Ok(file) = std::env::var("W1GIV_RADIO_DIFF") {
        std::fs::write(file, different.join("\n")).unwrap();
    }
    assert!(
        different.is_empty(),
        "{} scenarios differ:\n{}",
        different.len(),
        different.join("\n")
    );
}

// ── the safety rules ────────────────────────────────────────────────────────────────────────────────────────────

/// What would put a signal on the air.
fn keying(c: &str) -> bool {
    c == "T 1" || c.starts_with("b ") || c == "G TUNE" || c == "U TUNER 1"
}

fn none_keyed(rig: &FakeRig) {
    let sent = rig.commands();
    assert!(!sent.iter().any(|c| keying(c)), "keyed: {sent:?}");
}

/// The position of the first `cmd` after position `from`.
fn after(sent: &[String], from: usize, cmd: &str) -> Option<usize> {
    sent.iter()
        .skip(from)
        .position(|c| c == cmd)
        .map(|i| i + from)
}

fn first(sent: &[String], cmd: &str) -> usize {
    after(sent, 0, cmd).unwrap_or_else(|| panic!("no {cmd}: {sent:?}"))
}

fn tune_body(seconds: u32) -> Option<Value> {
    Some(json!({ "watts": 10, "seconds": seconds }))
}

/// A request carried out while the test goes on.
fn spawn(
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

async fn wait_for(rig: &FakeRig, cmd: &str) {
    let (rig, cmd) = (rig.clone(), cmd.to_string());
    tokio::task::spawn_blocking(move || rig.until_sent(&cmd))
        .await
        .unwrap();
}

async fn wait_until(
    rig: &FakeRig,
    what: &'static str,
    f: impl Fn(&[fake_rig::Sent]) -> bool + Send + 'static,
) {
    let rig = rig.clone();
    tokio::task::spawn_blocking(move || rig.until(what, f))
        .await
        .unwrap();
}

async fn halt(o: &Ours) {
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || w1giv_server::radio::halt(&app))
        .await
        .unwrap();
}

/// Sockets of this process that reach past this machine.
fn outside() -> Vec<String> {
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

safety!(without_the_operator_notice_nothing_keys, {
    let o = ours(&[]).await;
    o.side.sql("DELETE FROM state WHERE k = 'operator.ack'");
    o.side.rig.set(|s| s.mode = "CW".into());
    for (path, body) in [
        ("/api/rigs/1/morse", Some(json!({ "text": "TEST" }))),
        ("/api/tune", tune_body(1)),
        ("/api/tune/tuner", None),
    ] {
        let (status, text) = o.side.call("POST", path, body).await;
        assert!(
            status == 400 && text.contains("control operator"),
            "{path}: {status} {text}"
        );
    }
    none_keyed(&o.side.rig);
});

safety!(a_license_class_that_cannot_be_read_keys_nothing, {
    let o = ours(&[("W1GIV_LICENSE_CLASS", "genral")]).await;
    for (path, body) in [("/api/tune", tune_body(1)), ("/api/tune/tuner", None)] {
        let (status, text) = o.side.call("POST", path, body).await;
        assert!(
            status == 400 && text.contains("cannot be read"),
            "{path}: {status} {text}"
        );
    }
    none_keyed(&o.side.rig);
});

safety!(a_radio_known_to_be_off_is_not_keyed, {
    let o = ours(&[]).await;
    o.side.rig.rule("f", How::Close, 0);
    let (_, text) = o.side.call("GET", "/api/rigs/1/state", None).await;
    assert!(text.contains("offline"), "{text}");
    for (path, body) in [
        ("/api/rigs/1/morse", Some(json!({ "text": "TEST" }))),
        ("/api/tune", tune_body(1)),
        ("/api/tune/tuner", None),
    ] {
        let (status, text) = o.side.call("POST", path, body).await;
        assert!(
            status == 400 && text.contains("off or not answering"),
            "{path}: {status} {text}"
        );
    }
    none_keyed(&o.side.rig);
});

safety!(morse_asked_for_before_a_halt_is_never_sent_after_it, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    o.side.rig.rule("f", How::Slow(1000), 1);
    let sending = spawn(&o, "/api/rigs/1/morse", Some(json!({ "text": "TEST" })));
    wait_for(&o.side.rig, "f").await;
    halt(&o).await;
    let (status, text) = sending.await.unwrap();
    assert!(status != 200, "{status} {text}");
    none_keyed(&o.side.rig);
});

safety!(
    halt_stops_morse_without_waiting_for_the_command_that_sends_it,
    {
        let o = ours(&[]).await;
        o.side.rig.set(|s| s.mode = "CW".into());
        o.side.rig.rule("b", How::Slow(1200), 1);
        let sending = spawn(&o, "/api/rigs/1/morse", Some(json!({ "text": "TEST" })));
        wait_for(&o.side.rig, "b TEST").await;
        halt(&o).await;
        // the halt came back while `b` was still unanswered
        assert!(
            o.side.rig.count("\\stop_morse") >= 1,
            "{:?}",
            o.side.rig.commands()
        );
        assert!(!sending.is_finished());
        sending.await.unwrap();
        // and the sender is stopped once more after the text that was on its way
        wait_until(&o.side.rig, "stopped twice", |l| {
            l.iter().filter(|s| s.cmd == "\\stop_morse").count() >= 2
        })
        .await;
    }
);

safety!(halt_unkeys_at_once_while_the_tune_waits_for_an_answer, {
    let o = ours(&[]).await;
    o.side.rig.rule("l SWR", How::Slow(1400), 1);
    let tuning = spawn(&o, "/api/tune", tune_body(5));
    wait_for(&o.side.rig, "l SWR").await;
    let asked = Instant::now();
    halt(&o).await;
    let log = o.side.rig.log();
    let keyed = log.iter().find(|s| s.cmd == "T 1").unwrap();
    let off = log
        .iter()
        .find(|s| s.cmd == "T 0")
        .expect("unkeyed before halt returned");
    assert!(
        off.at.duration_since(asked) < Duration::from_millis(1000),
        "{:?}",
        off.at.duration_since(asked)
    );
    assert_ne!(off.conn, keyed.conn, "the unkey queued behind the job");
    tuning.await.unwrap();
    assert_eq!(o.side.rig.count("T 1"), 1);
    assert_eq!(o.side.rig.state().ptt, 0);
});

safety!(
    a_key_command_that_is_never_answered_is_followed_by_an_unkey_that_is_read_back,
    {
        let o = ours(&[]).await;
        o.side.rig.rule("T 1", How::Silent, 1);
        let (status, _) = o.side.call("POST", "/api/tune", tune_body(1)).await;
        assert!(status != 200);
        let sent = o.side.rig.commands();
        let off = after(&sent, first(&sent, "T 1"), "T 0").expect("T 0 after T 1");
        assert!(after(&sent, off, "t").is_some(), "not read back: {sent:?}");
        assert_eq!(o.side.rig.state().ptt, 0);
    }
);

safety!(
    a_link_cut_in_the_middle_of_a_tune_is_followed_by_an_unkey,
    {
        let o = ours(&[]).await;
        o.side.rig.rule("l SWR", How::Half, 1);
        o.side.call("POST", "/api/tune", tune_body(1)).await;
        let sent = o.side.rig.commands();
        let off = after(&sent, first(&sent, "T 1"), "T 0").expect("T 0 after T 1");
        assert!(after(&sent, off, "t").is_some(), "not read back: {sent:?}");
        assert_eq!(o.side.rig.state().ptt, 0);
    }
);

safety!(
    a_carrier_that_will_not_stop_is_repeated_reported_and_never_retuned,
    {
        let o = ours(&[]).await;
        o.side.rig.set(|s| s.stuck = true);
        let body =
            json!({ "watts": 10, "seconds": 1, "lo": 14000000, "hi": 14350000, "points": 3 });
        let (status, text) = o.side.call("POST", "/api/tune", Some(body)).await;
        assert_eq!(status, 200, "{text}");
        assert!(
            text.contains("could not unkey") && text.contains("may still be transmitting"),
            "{text}"
        );
        let sent = o.side.rig.commands();
        let keyed = first(&sent, "T 1");
        assert_eq!(o.side.rig.count("T 1"), 1, "keyed again: {sent:?}");
        assert!(
            sent[keyed..].iter().filter(|c| *c == "T 0").count() >= 3,
            "{sent:?}"
        );
        assert!(
            !sent[keyed..]
                .iter()
                .any(|c| c.starts_with("F ") || c.starts_with("M ") || c.starts_with("L ")),
            "retuned: {sent:?}"
        );
        // nothing else may have the rig, and it goes on trying
        let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
        assert!(status == 400, "{status} {text}");
        let n = o.side.rig.count("T 0");
        wait_until(&o.side.rig, "another T 0", move |l| {
            l.iter().filter(|s| s.cmd == "T 0").count() > n
        })
        .await;
        assert!(
            o.hub
                .notes
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("may still be transmitting"))
        );
        o.side.rig.set(|s| s.stuck = false);
        let hub = o.hub.clone();
        let end = Instant::now() + Duration::from_secs(60);
        while !hub
            .notes
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains("answers again"))
        {
            assert!(Instant::now() < end, "never reported off");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(o.side.rig.state().ptt, 0);
    }
);

safety!(stopping_the_server_unkeys_first, {
    let o = ours(&[]).await;
    let tuning = spawn(&o, "/api/tune", tune_body(10));
    wait_for(&o.side.rig, "l SWR").await;
    w1giv_server::stop(&o.app, Duration::from_secs(8)).await;
    let sent = o.side.rig.commands();
    assert!(
        after(&sent, first(&sent, "T 1"), "T 0").is_some(),
        "{sent:?}"
    );
    assert_eq!(o.side.rig.state().ptt, 0);
    let _ = tuning.await;
});

safety!(a_carrier_left_by_the_last_run_is_taken_off_at_the_start, {
    let o = ours_after(
        &[],
        "INSERT INTO state (k, v) VALUES ('tune.keyed', '1') ON CONFLICT(k) DO UPDATE SET v = '1'",
    )
    .await;
    // it receives already: asked, and left alone
    wait_for(&o.side.rig, "t").await;
    let marker = || {
        o.side
            .sql_text("SELECT v FROM state WHERE k = 'tune.keyed'")
    };
    let end = Instant::now() + Duration::from_secs(20);
    while !marker().is_empty() {
        assert!(Instant::now() < end, "never forgotten");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(o.side.rig.count("T 0"), 0);
    none_keyed(&o.side.rig);
    // it transmits: unkeyed
    o.side
        .sql("UPDATE state SET v = '1' WHERE k = 'tune.keyed'");
    o.side.rig.set(|s| s.ptt = 1);
    w1giv_server::radio::rig_tune_jobs::resume_unkeying(&o.app);
    wait_for(&o.side.rig, "T 0").await;
    assert_eq!(o.side.rig.state().ptt, 0);
    let end = Instant::now() + Duration::from_secs(20);
    while !marker().is_empty() {
        assert!(Instant::now() < end, "never forgotten");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // it stays on: said, once WSJT-X is there to say it to
    o.side
        .sql("UPDATE state SET v = '1' WHERE k = 'tune.keyed'");
    o.side.rig.set(|s| (s.ptt, s.stuck) = (1, true));
    let said = |o: &Ours| {
        let n = o.hub.notes.lock().unwrap();
        n.iter()
            .filter(|t| t.contains("Switch it off at the radio"))
            .count()
    };
    let before = said(&o);
    *o.hub.status.lock().unwrap() = None;
    let n = o.side.rig.count("T 0");
    w1giv_server::radio::rig_tune_jobs::resume_unkeying(&o.app);
    wait_until(&o.side.rig, "two more", move |l| {
        l.iter().filter(|s| s.cmd == "T 0").count() >= n + 2
    })
    .await;
    assert_eq!(said(&o), before);
    *o.hub.status.lock().unwrap() = Some(WsjtxStatus {
        mode: "FT8".into(),
        dial_hz: 14_074_000.0,
        transmitting: false,
    });
    wait_until(&o.side.rig, "two more", move |l| {
        l.iter().filter(|s| s.cmd == "T 0").count() >= n + 5
    })
    .await;
    assert_eq!(said(&o), before + 1);
    // no longer run through rigctld: nothing is held for it
    o.side.sql("UPDATE rigs_rigs SET control = 'manual'");
    let end = Instant::now() + Duration::from_secs(20);
    while !marker().is_empty() {
        assert!(Instant::now() < end, "held for ever");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
});

// `T 0` from one connection makes rigctld say "receiving" to every other one for half a second.
safety!(
    two_that_unkey_a_deaf_radio_never_take_each_other_s_unkey_for_its_word,
    {
        use w1giv_server::radio::rig_client::RigClient;
        use w1giv_server::radio::rig_vfo::unkey_confirmed;
        let rig = FakeRig::start();
        rig.set(|s| (s.ptt, s.stuck) = (1, true));
        let port = u32::from(rig.port);
        let all: Vec<_> = (0..12u64)
            .map(|n| {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(n * 70));
                    let c = RigClient::new("127.0.0.1", port, Duration::from_secs(1));
                    unkey_confirmed(&c)
                })
            })
            .collect();
        for t in all {
            assert!(!t.join().unwrap(), "a radio on the air was called off");
        }
    }
);

safety!(a_tune_press_the_radio_refuses_leaves_its_tuner_on, {
    let o = ours(&[]).await;
    o.side.rig.rule("G TUNE", How::Refuse(-11), 1);
    let (status, text) = o.side.call("POST", "/api/tune/tuner", None).await;
    assert!(status != 200, "{text}");
    let sent = o.side.rig.commands();
    let pressed = first(&sent, "G TUNE");
    assert!(after(&sent, pressed, "T 0").is_some(), "{sent:?}");
    assert!(after(&sent, pressed, "U TUNER 0").is_none(), "{sent:?}");
});

safety!(one_lost_ptt_answer_does_not_end_a_tuner_tune, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.tuning = 0);
    let pressing = spawn(&o, "/api/tune/tuner", None);
    wait_for(&o.side.rig, "G TUNE").await;
    o.side.rig.rule("t", How::Refuse(-5), 1);
    let (status, text) = pressing.await.unwrap();
    assert_eq!(status, 200, "{text}");
    assert_eq!(o.side.rig.count("U TUNER 0"), 0, "{text}");
    assert!(!text.contains("could not be read"), "{text}");
});

safety!(waiting_for_receive_gives_up_on_a_link_that_hangs, {
    use w1giv_server::radio::rig_client::RigClient;
    use w1giv_server::radio::rig_vfo::wait_receiving;
    for (how, most) in [(How::Silent, 3), (How::Refuse(-11), 1)] {
        let rig = FakeRig::start();
        rig.rule("t", how, 0);
        let port = u32::from(rig.port);
        let n = tokio::task::spawn_blocking(move || {
            let c = RigClient::new("127.0.0.1", port, Duration::from_millis(200));
            assert!(!wait_receiving(
                &c,
                Duration::from_secs(30),
                Duration::from_millis(50)
            ));
            rig.count("t")
        })
        .await
        .unwrap();
        assert_eq!(n, most);
    }
});

safety!(a_tuner_that_does_not_answer_is_switched_off_and_unkeyed, {
    let o = ours(&[]).await;
    o.side.rig.rule("G TUNE", How::Silent, 1);
    let (status, _) = o.side.call("POST", "/api/tune/tuner", None).await;
    assert!(status != 200);
    let sent = o.side.rig.commands();
    let pressed = first(&sent, "G TUNE");
    assert!(after(&sent, pressed, "U TUNER 0").is_some(), "{sent:?}");
    let off = after(&sent, pressed, "T 0").expect("T 0");
    assert!(after(&sent, off, "t").is_some(), "{sent:?}");
    assert_eq!(o.side.rig.count("G TUNE"), 1);
});

safety!(a_tuner_whose_ptt_cannot_be_read_is_switched_off, {
    let o = ours(&[]).await;
    let pressing = spawn(&o, "/api/tune/tuner", None);
    wait_for(&o.side.rig, "G TUNE").await;
    o.side.rig.rule("t", How::Refuse(-9), 0);
    let (status, text) = pressing.await.unwrap();
    assert_eq!(status, 200, "{text}");
    let sent = o.side.rig.commands();
    let pressed = first(&sent, "G TUNE");
    assert!(
        after(&sent, pressed, "U TUNER 0").is_some() && after(&sent, pressed, "T 0").is_some(),
        "{sent:?}"
    );
    assert!(
        text.contains("switch it off") || text.contains("check the radio"),
        "{text}"
    );
});

safety!(
    a_tune_press_that_fails_and_is_not_confirmed_off_is_kept_at,
    {
        let o = ours(&[]).await;
        o.side.rig.set(|s| (s.ptt, s.stuck) = (0, true));
        // the radio keys, then says it timed out
        o.side.rig.rule("G TUNE", How::Refuse(-5), 1);
        let rig = o.side.rig.clone();
        let pressing = spawn(&o, "/api/tune/tuner", None);
        wait_for(&o.side.rig, "G TUNE").await;
        rig.set(|s| s.ptt = 1);
        let (status, text) = pressing.await.unwrap();
        assert_eq!(status, 502, "{text}");
        let n = rig.count("T 0");
        assert!(n >= 3, "{:?}", rig.commands());
        wait_until(&rig, "another T 0", move |l| {
            l.iter().filter(|s| s.cmd == "T 0").count() > n
        })
        .await;
        // the rig stays taken meanwhile
        assert_eq!(o.side.call("POST", "/api/tune", tune_body(1)).await.0, 400);
        rig.set(|s| s.stuck = false);
        let hub = o.hub.clone();
        let end = Instant::now() + Duration::from_secs(60);
        while !hub
            .notes
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains("answers again"))
        {
            assert!(Instant::now() < end, "never reported off");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(rig.state().ptt, 0);
    }
);

safety!(a_ptt_that_cannot_be_read_keys_nothing, {
    let o = ours(&[]).await;
    o.side.rig.rule("t", How::Refuse(-11), 0);
    for (path, body) in [("/api/tune", tune_body(1)), ("/api/tune/tuner", None)] {
        let (status, text) = o.side.call("POST", path, body).await;
        assert!(
            status != 200 && text.contains("could not tell"),
            "{path}: {status} {text}"
        );
    }
    none_keyed(&o.side.rig);
});

safety!(a_new_band_presses_tune_once, {
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "1000")]).await;
    *o.hub.status.lock().unwrap() = Some(WsjtxStatus {
        mode: "FT8".into(),
        dial_hz: 14_074_000.0,
        transmitting: false,
    });
    let app = o.app.clone();
    w1giv_server::radio::rig_tune_jobs::band_changed(&app, "20M", "FT8");
    // a second change before the band has held: the first one is dropped, not pressed early
    tokio::time::sleep(Duration::from_millis(700)).await;
    let again = Instant::now();
    w1giv_server::radio::rig_tune_jobs::band_changed(&app, "20M", "FT8");
    wait_for(&o.side.rig, "G TUNE").await;
    let pressed = o
        .side
        .rig
        .log()
        .iter()
        .find(|c| c.cmd == "G TUNE")
        .unwrap()
        .at;
    assert!(
        pressed >= again + Duration::from_millis(1000),
        "pressed before the band had held"
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(o.side.rig.count("G TUNE"), 1);
    // and never where band hopping runs by itself, nor after a halt
    o.side.rig.reset();
    w1giv_server::radio::rig_tune_jobs::band_changed(&app, "20M", "WSPR");
    w1giv_server::radio::rig_tune_jobs::band_changed(&app, "20M", "FT8");
    halt(&o).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    none_keyed(&o.side.rig);
});

safety!(a_stopped_noise_scan_puts_the_radio_back, {
    let o = ours(&[]).await;
    let (status, text) = o.side.call("POST", "/api/noise/scan", None).await;
    assert_eq!(status, 200, "{text}");
    wait_until(&o.side.rig, "scanning", |l| {
        l.iter().filter(|s| s.cmd.starts_with("F ")).count() >= 2
    })
    .await;
    assert_eq!(
        o.side.rig.state().funcs["TUNER"],
        "0",
        "the tuner is bypassed for a scan"
    );
    let (status, text) = o.side.call("POST", "/api/noise/scan/stop", None).await;
    assert_eq!(status, 200, "{text}");
    let s = o.side.rig.state();
    assert_eq!(
        (
            s.freq,
            s.mode.as_str(),
            s.passband,
            s.funcs["TUNER"].as_str()
        ),
        (14_074_000, "USB", 2400, "1"),
        "{:?}",
        o.side.rig.commands()
    );
    none_keyed_but_the_tuner(&o.side.rig);
});

/// Switching the tuner back on is not a press of TUNE.
fn none_keyed_but_the_tuner(rig: &FakeRig) {
    let sent = rig.commands();
    assert!(
        !sent
            .iter()
            .any(|c| c == "T 1" || c.starts_with("b ") || c == "G TUNE"),
        "keyed: {sent:?}"
    );
}

/// Nothing to hear, so the scanner moves on.
fn quiet_band(rig: &FakeRig) {
    rig.set(|s| {
        s.levels.insert("STRENGTH".into(), "-60".into());
    });
}

safety!(a_stopped_scanner_puts_the_radio_back, {
    let o = ours(&[]).await;
    quiet_band(&o.side.rig);
    let range = json!({ "range": { "fromHz": 146000000, "toHz": 146100000, "stepHz": 20000, "mode": "FM" } });
    let (status, text) = o.side.call("POST", "/api/scanner/start", Some(range)).await;
    assert_eq!(status, 200, "{text}");
    wait_until(&o.side.rig, "scanning", |l| {
        l.iter().filter(|s| s.cmd.starts_with("F ")).count() >= 2
    })
    .await;
    let (status, text) = o.side.call("POST", "/api/scanner/stop", None).await;
    assert_eq!(status, 200, "{text}");
    let s = o.side.rig.state();
    assert_eq!(
        (s.freq, s.mode.as_str()),
        (14_074_000, "USB"),
        "{:?}",
        o.side.rig.commands()
    );
});

safety!(a_scan_is_not_put_back_while_the_radio_transmits, {
    let o = ours(&[("W1GIV_RECEIVE_WAIT_MS", "500")]).await;
    quiet_band(&o.side.rig);
    let range = json!({ "range": { "fromHz": 146000000, "toHz": 146100000, "stepHz": 20000, "mode": "FM" } });
    o.side.call("POST", "/api/scanner/start", Some(range)).await;
    wait_until(&o.side.rig, "scanning", |l| {
        l.iter().filter(|s| s.cmd.starts_with("F ")).count() >= 2
    })
    .await;
    o.side.rig.set(|s| s.ptt = 1);
    o.side.call("POST", "/api/scanner/stop", None).await;
    assert_ne!(
        o.side.rig.state().freq,
        14_074_000,
        "retuned a transmitting radio"
    );
});

safety!(the_server_does_not_start_without_the_wsjtx_link, {
    let work = tempfile::tempdir().unwrap();
    let mut env = env_for(work.path());
    let ts_url = format!("http://127.0.0.1:{}", behind());
    env.insert("W1GIV_RUST_OWNS".into(), "radio".into());
    env.insert("W1GIV_INTERNAL_TOKEN".into(), TOKEN.into());
    let app = AppState::new(&Options {
        env,
        ts_url,
        app_root: root(),
    });
    let e = serve_state(app, "127.0.0.1:0".parse().unwrap())
        .await
        .map(|x| x.1.abort())
        .unwrap_err()
        .to_string();
    assert!(e.contains("cannot run the radios yet"), "{e}");
});

// ── radios saved, the jobs and the analyzer, against the TypeScript ─────────────────────────────────────────────

/// Both answer a request the same (times aside).
async fn same(
    a: &Side,
    b: &Side,
    method: &str,
    path: &str,
    body: Option<Value>,
    out: &mut Vec<String>,
) -> Value {
    let x = a.call(method, path, body.clone()).await;
    let y = b.call(method, path, body).await;
    let (x, y) = ((x.0, mask(&x.1, a.rig.port)), (y.0, mask(&y.1, b.rig.port)));
    if x != y {
        out.push(format!(
            "== {method} {path}\n  TypeScript {x:?}\n  Rust       {y:?}"
        ));
    }
    serde_json::from_str(&y.1).unwrap_or_default()
}

fn table(db: &Path, sql: &str, port: u16) -> String {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut q = c.prepare(sql).unwrap();
    let n = q.column_count();
    let rows: Vec<String> = q
        .query_map([], |r| {
            let cell = |i| match r.get_ref(i).unwrap() {
                rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                v => format!("{v:?}"),
            };
            Ok((0..n).map(cell).collect::<Vec<_>>().join("|"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    mask(&rows.join("\n"), port)
}

fn report(different: &[String]) {
    if let Ok(file) = std::env::var("W1GIV_RADIO_DIFF") {
        std::fs::write(file, different.join("\n")).unwrap();
    }
    assert!(
        different.is_empty(),
        "{} differ:\n{}",
        different.len(),
        different.join("\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saving_radios_is_as_in_the_typescript() {
    if skip() {
        return;
    }
    let (a, _child, _work) = theirs().await;
    let b = ours(&[]).await;
    let mut d = vec![];
    let lan = |n: u32| format!("192.168.1.{n}:4532");
    for body in [
        json!({ "name": "Second", "maker": " Acme ", "model": "HT", "bands": "2m, 70cm", "modes": ["fm"], "coverage": "118-174 MHz; 400 to 470", "channels": 128, "preset": { "antennaId": 1, "power": 5 } }),
        json!({ "name": "Third", "control": "rigctld", "rigctld": lan(9), "active": true, "profile": { "nameLen": 8, "tx": "144-148", "banks": "A,B", "bankSize": 50 } }),
        json!({}),
        json!({ "name": 5 }),
        json!({ "name": "x", "control": "wifi" }),
        json!({ "name": "x", "rigctld": "127.0.0.1:4532" }),
        json!({ "name": "x", "rigctld": "example.org:4532" }),
        json!({ "name": "x", "coverage": "seven" }),
        json!({ "name": "x", "profile": { "tx": "seven" } }),
        json!({ "name": "x", "preset": { "antennaId": 99 } }),
        json!({ "name": "x", "maxPower": "lots" }),
    ] {
        same(&a, &b.side, "POST", "/api/rigs", Some(body), &mut d).await;
    }
    for (method, path, body) in [
        (
            "PUT",
            "/api/rigs/2",
            Some(json!({ "notes": "kept", "sort": 7, "hamlibModel": 3085.7 })),
        ),
        ("PUT", "/api/rigs/99", Some(json!({ "name": "x" }))),
        ("POST", "/api/rigs/2/activate", None),
        ("POST", "/api/rigs/99/activate", None),
        ("GET", "/api/rigs", None),
        ("DELETE", "/api/rigs/2", None),
        ("DELETE", "/api/rigs/2", None),
        (
            "POST",
            "/api/rigs/import",
            Some(
                json!({ "antennas": [{ "name": "Example Vertical", "status": "stored" }, { "name": "Loop" }], "rigs": [{ "name": "third", "notes": "again", "preset": { "antenna": "loop" } }, { "name": "Fourth" }], "memories": [{ "name": "Simplex", "freq": 446.0, "lat": 39.5, "lon": -105.0, "site": "Invented Hill" }, { "name": "New", "freq": 147.0 }] }),
            ),
        ),
        (
            "POST",
            "/api/rigs/import",
            Some(json!({ "rigs": [{ "name": "Fifth" }, { "name": "" }] })),
        ),
        (
            "POST",
            "/api/rigs/import",
            Some(json!({ "rigs": [{ "name": "Sixth", "preset": { "antenna": "none such" } }] })),
        ),
        ("POST", "/api/rigs/import", Some(json!({}))),
        ("POST", "/api/rigs/import", Some(json!({ "rigs": 1 }))),
        ("GET", "/api/rigs", None),
        ("GET", "/api/rigs/memories", None),
    ] {
        same(&a, &b.side, method, path, body, &mut d).await;
    }
    for sql in [
        "SELECT id, name, maker, model, kind, bands, modes, max_power, control, rigctld, hamlib_model, civ, notes, channels, coverage, profile, active, sort, preset_antenna, preset_power FROM rigs_rigs ORDER BY id",
        "SELECT id, name, type, bands, status, sort FROM rigs_antennas ORDER BY id",
        "SELECT id, name, freq_hz, lat, lon, site, duplex FROM rigs_memories ORDER BY id",
    ] {
        let (x, y) = (
            table(&a.db, sql, a.rig.port),
            table(&b.side.db, sql, b.side.rig.port),
        );
        if x != y {
            d.push(format!("== {sql}\n  TypeScript\n{x}\n  Rust\n{y}"));
        }
    }
    report(&d);
}

/// Ask until `done`.
async fn poll(s: &Side, path: &str, done: impl Fn(&Value) -> bool) -> Value {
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

/// Memory channels written to and read from the radio; a scan and a noise scan started and stopped.
async fn jobs(s: &Side) -> Vec<(String, Vec<String>)> {
    let mut out = vec![];
    let mut mark = 0;
    let mut took = |s: &Side, name: &str, out: &mut Vec<(String, Vec<String>)>| {
        let all = s.rig.commands();
        out.push((name.to_string(), all[mark..].to_vec()));
        mark = all.len();
    };
    for (name, path, body) in [
        ("write", "/api/rigs/1/radio/write", json!({})),
        (
            "read",
            "/api/rigs/1/radio/read",
            json!({ "from": 1, "to": 2 }),
        ),
    ] {
        let (status, text) = s.call("POST", path, Some(body)).await;
        assert_eq!(status, 200, "{name}: {text}");
        let v = poll(s, "/api/rigs/1/radio", |v| {
            !v["job"]["finished"].is_null() || v["job"]["status"] != "running"
        })
        .await;
        out.push((
            format!("{name} job"),
            vec![mask(&v.to_string(), s.rig.port)],
        ));
        took(s, name, &mut out);
    }
    s.rig.set(|st| {
        st.levels.insert("STRENGTH".into(), "-60".into());
    });
    // what changes the radio, up to the second channel, and everything that changes it from the stop on
    let writes = |l: Vec<String>| {
        l.into_iter()
            .filter(|c| c.starts_with(|c: char| c.is_ascii_uppercase()))
            .collect::<Vec<_>>()
    };
    for (name, path, stop, body) in [
        (
            "scan",
            "/api/scanner/start",
            "/api/scanner/stop",
            Some(
                json!({ "range": { "fromHz": 146000000, "toHz": 148000000, "stepHz": 20000, "mode": "FM" } }),
            ),
        ),
        ("noise", "/api/noise/scan", "/api/noise/scan/stop", None),
    ] {
        let at = s.rig.log().len();
        let (status, text) = s.call("POST", path, body).await;
        assert_eq!(status, 200, "{name}: {text}");
        let rig = s.rig.clone();
        tokio::task::spawn_blocking(move || {
            rig.until("scanning", |l| {
                l[at..].iter().filter(|c| c.cmd.starts_with("F ")).count() >= 2
            })
        })
        .await
        .unwrap();
        let started = writes(s.rig.commands()[at..].to_vec());
        let second = started
            .iter()
            .enumerate()
            .filter(|(_, c)| c.starts_with("F "))
            .nth(1)
            .unwrap()
            .0;
        out.push((format!("{name} start"), started[..=second].to_vec()));
        let stopping = s.rig.log().len();
        let (status, text) = s.call("POST", stop, None).await;
        assert_eq!(status, 200, "{name} stop: {text}");
        tokio::time::sleep(Duration::from_millis(800)).await;
        // a channel already asked for may still go out first
        let mut end = writes(s.rig.commands()[stopping..].to_vec());
        let back = end
            .iter()
            .position(|c| c == "F 14074000")
            .expect("put back");
        end.drain(..back);
        out.push((format!("{name} stop"), end));
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_jobs_send_what_the_typescript_sends() {
    if skip() {
        return;
    }
    let (a, _child, _work) = theirs().await;
    let b = ours(&[]).await;
    let (x, y) = (jobs(&a).await, jobs(&b.side).await);
    let d: Vec<String> = x
        .iter()
        .zip(&y)
        .filter(|(x, y)| x != y)
        .map(|(x, y)| format!("== {}\n  TypeScript {:?}\n  Rust       {:?}", x.0, x.1, y.1))
        .collect();
    report(&d);
}

/// The station app's side of the analyzer: it answers each job until the test ends.
fn analyzer(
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_analyzer_is_asked_what_the_typescript_asks() {
    if skip() {
        return;
    }
    let (a, _child, _work) = theirs().await;
    let b = ours(&[]).await;
    let standard = Arc::new(Mutex::new("open"));
    let got: [Arc<Mutex<Vec<String>>>; 2] = Default::default();
    let agents = [
        analyzer(&a, standard.clone(), got[0].clone()),
        analyzer(&b.side, standard.clone(), got[1].clone()),
    ];
    let mut d = vec![];
    for s in [&a, &b.side] {
        poll(s, "/api/vna/status", |v| v["agent"]["online"] == true).await;
    }
    same(
        &a,
        &b.side,
        "PUT",
        "/api/vna/profiles/1",
        Some(json!({ "template": "hfWire" })),
        &mut d,
    )
    .await;
    let done = |v: &Value| !v["job"]["finished"].is_null();
    for std in ["open", "short", "load"] {
        *standard.lock().unwrap() = std;
        same(
            &a,
            &b.side,
            "POST",
            "/api/vna/calibrate",
            Some(json!({ "standard": std })),
            &mut d,
        )
        .await;
        poll(&a, "/api/vna/job", done).await;
        poll(&b.side, "/api/vna/job", done).await;
        same(&a, &b.side, "GET", "/api/vna/job", None, &mut d).await;
    }
    *standard.lock().unwrap() = "antenna";
    same(
        &a,
        &b.side,
        "POST",
        "/api/vna/measure",
        Some(json!({ "antenna": 1, "location": " Attic ", "note": "invented" })),
        &mut d,
    )
    .await;
    poll(&a, "/api/vna/job", done).await;
    poll(&b.side, "/api/vna/job", done).await;
    same(&a, &b.side, "GET", "/api/vna/job", None, &mut d).await;
    same(
        &a,
        &b.side,
        "POST",
        "/api/vna/live",
        Some(json!({ "antenna": 1, "start": 7, "stop": 7.3, "points": 21 })),
        &mut d,
    )
    .await;
    same(&a, &b.side, "GET", "/api/vna/scans/1", None, &mut d).await;
    for h in agents {
        h.abort();
    }
    let (x, y) = (
        got[0].lock().unwrap().clone(),
        got[1].lock().unwrap().clone(),
    );
    if x != y {
        d.push(format!(
            "== commands\n  TypeScript {x:?}\n  Rust       {y:?}"
        ));
    }
    report(&d);
}

// ── Doppler tracking ─────────────────────────────────────────────────────────────────────────────────────────────

/// The space station's elements (public), and an invented repeater on it, so both directions are tracked.
const ELEMENTS: &str = "INSERT INTO sats_tle VALUES (25544, 'ISS (ZARYA)', \
    '1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993', \
    '2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736', '2026-12-08T00:00:00.000Z'); \
    INSERT INTO sats_tx VALUES ('invented-1', 25544, '{\"uuid\":\"invented-1\",\"norad\":25544,\"description\":\"FM repeater\",\
    \"type\":\"Transceiver\",\"service\":\"Amateur\",\"mode\":\"FM\",\"uplinkMode\":\"FM\",\"uplinkLow\":145990000,\
    \"uplinkHigh\":null,\"downlinkLow\":437800000,\"downlinkHigh\":null,\"invert\":false}')";

/// A moment three minutes into the next pass after 2026-12-08 12:00 UTC.
async fn during_a_pass() -> String {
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

fn changes(rig: &FakeRig, from: usize) -> Vec<String> {
    rig.commands()[from..]
        .iter()
        .filter(|c| c.starts_with(|c: char| c.is_ascii_uppercase()))
        .cloned()
        .collect()
}

/// Arm, wait until the radio has been set, move the offset, stop.
async fn track(s: &Side, body: Value) -> (Vec<(u16, String)>, Vec<String>) {
    s.rig.reset();
    let from = s.rig.log().len();
    let mut answers = vec![];
    let armed = s.call("POST", "/api/sats/track", Some(body)).await;
    answers.push((armed.0, mask(&armed.1, s.rig.port)));
    if armed.0 == 200 {
        poll(s, "/api/sats/track", |v| {
            v["track"]["updates"].as_u64().or(v["updates"].as_u64()) >= Some(2)
        })
        .await;
        for (method, path, body) in [
            ("PUT", "/api/sats/track", Some(json!({ "offsetHz": 500 }))),
            ("POST", "/api/sats/track/stop", None),
        ] {
            let (status, text) = s.call(method, path, body).await;
            answers.push((status, String::new()));
            assert_eq!(status, 200, "{path}: {text}");
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
    }
    let mut sent = changes(&s.rig, from);
    sent.dedup();
    (answers, sent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tracking_sends_what_the_typescript_sends() {
    if skip() {
        return;
    }
    let now = during_a_pass().await;
    let clock = [("W1GIV_FAKE_NOW", now.as_str())];
    let (a, _child, _work) = theirs_with(&clock).await;
    let b = ours(&clock).await;
    a.sql(ELEMENTS);
    b.side.sql(ELEMENTS);
    let mut d = vec![];
    for body in [
        json!({ "norad": 25544, "intervalS": 1 }),
        json!({ "norad": 25544, "intervalS": 1, "listenHz": 145800000, "listenMode": "FM", "by": "SSTV" }),
    ] {
        let (x, y) = (
            track(&a, body.clone()).await,
            track(&b.side, body.clone()).await,
        );
        assert_eq!(x.0[0].0, 200, "{body}: {x:?}");
        assert!(x.1.len() > 2, "{body}: {x:?}");
        if x.1 != y.1 || x.0[0].0 != y.0[0].0 {
            d.push(format!("== {body}\n  TypeScript {x:?}\n  Rust       {y:?}"));
        }
    }
    report(&d);
}

safety!(a_tracker_stopped_while_keyed_does_not_retune, {
    let now = during_a_pass().await;
    let o = ours(&[("W1GIV_FAKE_NOW", now.as_str())]).await;
    o.side.sql(ELEMENTS);
    let (status, text) = o
        .side
        .call(
            "POST",
            "/api/sats/track",
            Some(json!({ "norad": 25544, "intervalS": 1 })),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    wait_until(&o.side.rig, "tracking", |l| {
        l.iter().any(|s| s.cmd.starts_with("F "))
    })
    .await;
    // somebody keys the radio, then the tracker is stopped: the frequency must not move under them
    o.side.rig.set(|s| s.ptt = 1);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let from = o.side.rig.log().len();
    let (status, text) = o.side.call("POST", "/api/sats/track/stop", None).await;
    assert_eq!(status, 200, "{text}");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let moved: Vec<String> = changes(&o.side.rig, from)
        .into_iter()
        .filter(|c| c.starts_with("F ") || c.starts_with("I ") || c.starts_with("M "))
        .collect();
    assert!(moved.is_empty(), "retuned while keyed: {moved:?}");
});

safety!(a_memory_write_does_not_touch_a_keyed_radio, {
    let o = ours(&[("W1GIV_RECEIVE_WAIT_MS", "300")]).await;
    o.side.rig.set(|s| s.ptt = 1);
    let (status, _) = o
        .side
        .call("POST", "/api/rigs/1/radio/write", Some(json!({})))
        .await;
    if status == 200 {
        poll(&o.side, "/api/rigs/1/radio", |v| {
            v["job"]["status"] != "running"
        })
        .await;
    }
    let sent = changes(&o.side.rig, 0);
    assert!(sent.is_empty(), "sent to a keyed radio: {sent:?}");
});

safety!(a_tracker_armed_on_a_keyed_radio_changes_nothing, {
    let now = during_a_pass().await;
    let o = ours(&[("W1GIV_FAKE_NOW", now.as_str())]).await;
    o.side.sql(ELEMENTS);
    o.side.rig.set(|s| s.ptt = 1);
    let (status, text) = o
        .side
        .call(
            "POST",
            "/api/sats/track",
            Some(json!({ "norad": 25544, "intervalS": 1 })),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    wait_until(&o.side.rig, "asking", |l| {
        l.iter().filter(|s| s.cmd == "t").count() >= 3
    })
    .await;
    let sent = changes(&o.side.rig, 0);
    assert!(sent.is_empty(), "sent to a keyed radio: {sent:?}");
    o.side.call("POST", "/api/sats/track/stop", None).await;
});
