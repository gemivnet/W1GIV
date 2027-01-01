//! The spot feeds in Rust (`W1GIV_RUST_OWNS=spots`) against the TypeScript server's, with a fake cluster, a fake
//! Reverse Beacon Network and a fake POTA on loopback: the same answers of every route made from the spots, one login
//! only, the same lines sent for a spot of our own signal, and no connection to anything but this machine.
//!
//! Three sides: `ts` (no unit), `rust` (the unit, the TypeScript server behind copying the spots) and `front` (the Rust
//! server in front without the unit: everything forwarded). Nothing is timed: each side is asked once its own answers
//! show the state the step waits for. Needs `tsx` and `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast;
use w1giv_server::{Options, serve};

#[path = "support/port.rs"]
mod port;
#[path = "support/ts.rs"]
mod ts;
use ts::harness::*;
use ts::{Answer, ask};

// ── the fakes ─────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone)]
enum Push {
    Say(String),
    Close,
}

/// A telnet node: it asks for a login, keeps what it is told, and says what the test tells it to.
struct Node {
    port: u16,
    connections: Arc<Mutex<usize>>,
    open: Arc<Mutex<usize>>,
    got: Arc<Mutex<Vec<String>>>,
    push: broadcast::Sender<Push>,
}

#[derive(Clone, Copy, PartialEq)]
enum Manner {
    /// Prompts for the call, then waits.
    Prompts,
    /// Closes each connection at once, saying nothing.
    Slams,
    /// Prints no prompt and waits.
    Silent,
}

async fn node(greeting: Vec<String>, manner: Manner) -> Node {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (push, _) = broadcast::channel::<Push>(64);
    let n = Node {
        port,
        connections: Default::default(),
        open: Default::default(),
        got: Default::default(),
        push: push.clone(),
    };
    let (connections, open, got) = (n.connections.clone(), n.open.clone(), n.got.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            *connections.lock().unwrap() += 1;
            if manner == Manner::Slams {
                continue;
            }
            let mut pushed = push.subscribe();
            let (open, got, greeting) = (open.clone(), got.clone(), greeting.clone());
            tokio::spawn(async move {
                *open.lock().unwrap() += 1;
                // telnet negotiation ahead of the prompt, as some nodes send it
                if manner == Manner::Prompts {
                    let _ = s.write_all(b"\xff\xfd\x01\xff\xfb\x03login: ").await;
                }
                let mut text = String::new();
                let mut greeted = false;
                let mut buf = [0u8; 1024];
                loop {
                    tokio::select! {
                        n = s.read(&mut buf) => {
                            let Ok(n) = n else { break };
                            if n == 0 { break }
                            text.push_str(&String::from_utf8_lossy(&buf[..n]));
                            while let Some(i) = text.find("\r\n") {
                                got.lock().unwrap().push(text[..i].to_string());
                                text.drain(..i + 2);
                                if !greeted {
                                    greeted = true;
                                    for g in &greeting {
                                        let _ = s.write_all(format!("{g}\r\n").as_bytes()).await;
                                    }
                                }
                            }
                        }
                        p = pushed.recv() => match p {
                            Ok(Push::Say(line)) => { let _ = s.write_all(format!("{line}\r\n").as_bytes()).await; }
                            _ => break,
                        },
                    }
                }
                *open.lock().unwrap() -= 1;
            });
        }
    });
    n
}

/// api.pota.app: the same JSON for every request; counts them.
struct Pota {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

async fn pota(body: String) -> Pota {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let requests: Arc<Mutex<Vec<String>>> = Default::default();
    let seen = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let (seen, body) = (seen.clone(), body.clone());
            tokio::spawn(async move {
                let mut head = vec![];
                let mut b = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b).await {
                        Ok(n) if n > 0 => head.extend_from_slice(&b[..n]),
                        _ => return,
                    }
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let line = head.lines().next().unwrap_or("").to_string();
                let agent = head.contains("user-agent: w1giv-station-manager");
                seen.lock().unwrap().push(format!("{line} {agent}"));
                let out = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(out.as_bytes()).await;
            });
        }
    });
    Pota { port, requests }
}

// ── who is connected to what ──────────────────────────────────────────────────────────────────────────────────────

/// The far ends of every TCP socket these processes hold that are not this machine's own.
fn strangers(pids: &[u32]) -> Vec<String> {
    let mut inodes = HashSet::new();
    for pid in pids {
        for f in std::fs::read_dir(format!("/proc/{pid}/fd"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Ok(t) = std::fs::read_link(f.path())
                && let Some(i) = t.to_string_lossy().strip_prefix("socket:[")
            {
                inodes.insert(i.trim_end_matches(']').to_string());
            }
        }
    }
    let mut out = vec![];
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for line in std::fs::read_to_string(table)
            .unwrap_or_default()
            .lines()
            .skip(1)
        {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 || !inodes.contains(f[9]) || f[3] == "0A" {
                continue;
            }
            let far = f[2].split(':').next().unwrap_or("");
            let loopback = far.ends_with("0100007F")
                && (far.len() == 8 || far.starts_with("0000000000000000FFFF0000"))
                || far == "00000000000000000000000001000000";
            let unset = far.chars().all(|c| c == '0');
            if !loopback && !unset {
                out.push(f[2].to_string());
            }
        }
    }
    out
}

/// The processes of a group.
fn group(leader: u32) -> Vec<u32> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| unsafe { libc::getpgid(*pid as i32) } == leader as i32)
        .collect()
}

// ── a side ────────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Ts,
    Rust,
    Front,
}

struct Running {
    side: Side,
    port: u16,
    ts: Proc,
    _server: Option<Server>,
    client: reqwest::Client,
}

async fn start(side: Side, baseline: &Path, dir: &Path, extra: &[(&str, String)]) -> Running {
    std::fs::create_dir_all(dir).unwrap();
    let db = dir.join("w1giv.sqlite");
    std::fs::copy(baseline, &db).unwrap();
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    env.insert("W1GIV_SEED_FEATURES".into(), "spots".into());
    env.insert("W1GIV_SPOTS_POLL_MS".into(), "200".into());
    for (k, v) in extra {
        env.insert((*k).into(), v.clone());
    }
    let front = port::free_port();
    if side == Side::Rust {
        env.insert("W1GIV_RUST_OWNS".into(), "spots".into());
        env.insert("W1GIV_RUST_URL".into(), format!("http://127.0.0.1:{front}"));
    } else if side == Side::Front {
        env.insert("W1GIV_RUST_URL".into(), format!("http://127.0.0.1:{front}"));
    }
    let ts = start_ts(dir, true, &env);
    let mut server = None;
    let port = if side == Side::Ts {
        ts.port
    } else {
        let opts = rust_opts(&env, dir, ts.port);
        let (addr, t) = serve(&opts, format!("127.0.0.1:{front}").parse().unwrap())
            .await
            .unwrap();
        server = Some(Server(t));
        addr.port()
    };
    Running {
        side,
        port,
        ts,
        _server: server,
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
    }
}

fn rust_opts(env: &BTreeMap<String, String>, dir: &Path, ts_port: u16) -> Options {
    let mut o: HashMap<String, String> = env.clone().into_iter().collect();
    let db = dir.join("w1giv.sqlite");
    for (k, v) in [
        ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
        ("W1GIV_DB", db.to_string_lossy().into_owned()),
        ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
        (
            "W1GIV_STATIONS",
            root()
                .join("test/fixtures/stations.yaml")
                .to_string_lossy()
                .into_owned(),
        ),
        ("W1GIV_CTY_URL", "off".to_string()),
        ("W1GIV_CALLOOK", "off".to_string()),
        // (the calendar is read from the invented file the seed wrote, never fetched)
        (
            "W1GIV_CONTESTS_FILE",
            dir.join("contests.rss").to_string_lossy().into_owned(),
        ),
        ("W1GIV_WSJTX_PORT", "off".to_string()),
        ("TZ", "America/Denver".to_string()),
    ] {
        o.insert(k.into(), v);
    }
    // never anything but what the test names
    o.entry("W1GIV_DXCLUSTER".into())
        .or_insert_with(|| "off".into());
    o.entry("W1GIV_POTA".into()).or_insert_with(|| "0".into());
    Options {
        env: o,
        ts_url: format!("http://127.0.0.1:{ts_port}"),
        app_root: root(),
    }
}

impl Running {
    async fn get(&self, path: &str) -> Answer {
        ask(&self.client, self.port, "GET", path, &[], None).await
    }
    async fn json(&self, path: &str) -> Value {
        serde_json::from_str(&self.get(path).await.body).unwrap_or(Value::Null)
    }
    async fn post(&self, path: &str, ct: &str, body: &str) -> Answer {
        let headers = [("x-w1giv", "1"), ("content-type", ct)];
        ask(&self.client, self.port, "POST", path, &headers, Some(body)).await
    }
    /// A press, once the server has a line to the cluster: the fake has a login line a moment before the server marks
    /// the login, and a press in between is told "not connected" (it stamps and sends nothing). The status route says
    /// "connected" from before the login, so it cannot be waited on.
    async fn press(&self, path: &str, ct: &str, body: &str) -> Answer {
        self.press_past(path, ct, body, &["not connected"]).await
    }
    /// As `press`, past a busy write lock too: the lock is one for the process, and the tests here share it, so
    /// another test's slow write can use up this one's short budget. A press told so stamped and sent nothing.
    async fn press_when_free(&self, path: &str, ct: &str, body: &str) -> Answer {
        let not_yet = ["not connected", "the log is in use"];
        self.press_past(path, ct, body, &not_yet).await
    }
    async fn press_past(&self, path: &str, ct: &str, body: &str, not_yet: &[&str]) -> Answer {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let a = self.post(path, ct, body).await;
            let again = a.status == 503 && not_yet.iter().any(|w| a.body.contains(w));
            if !again || Instant::now() > end {
                return a;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    /// The TypeScript server's own answer, past the Rust one.
    async fn behind(&self, path: &str) -> Value {
        let a = ask(&self.client, self.ts.port, "GET", path, &[], None).await;
        serde_json::from_str(&a.body).unwrap_or(Value::Null)
    }
    async fn until(&self, what: &str, path: &str, ok: impl Fn(&Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(120);
        loop {
            let v = self.json(path).await;
            if ok(&v) {
                return;
            }
            assert!(Instant::now() < end, "never {what}: {v}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// ── what the fakes say ────────────────────────────────────────────────────────────────────────────────────────────

/// HHMM, this many minutes ago.
fn ago(minutes: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let t = (now - minutes * 60) % 86_400;
    format!("{:02}{:02}", t / 3600, t % 3600 / 60)
}

fn dx(by: &str, khz: &str, call: &str, comment: &str, at: &str) -> String {
    format!("DX de {by}:     {khz:>8}  {call:<12} {comment:<30} {at}Z")
}

fn cluster_lines(at: &dyn Fn(u64) -> String) -> Vec<String> {
    vec![
        "Welcome to an invented node".into(),
        "WWV de N0CALL <18>: SFI=150, A=5, K=1".into(),
        dx("K1ABC", "14025.0", "VP2E/K1ABC", "CW 599", &at(30)),
        dx("K1ABC", "14074.0", "3B8ZZ", "FT8 -10 dB", &at(29)),
        dx("W1ABC", "7074.0", "W0ABC", "FT8", &at(28)),
        dx("W1ABC", "14250.0", "KL7ABC", "SSB up 5", &at(27)),
        dx("K2ABC", "21074.0", "JA1ABC", "FT8", &at(26)),
        dx("K2ABC", "50125.0", "K2VHF", "DM78 tropo", &at(25)),
        dx("K3ABC", "144200.0", "N0XYZ", "DM79<ES>EM12", &at(24)),
        dx("K3ABC", "14100.0", "W1AW/B", "NCDXF beacon", &at(23)),
        dx("K3ABC", "5357.0", "PY1ABC", "FT8", &at(22)),
        dx("K4ABC", "14030.0", "G4ABC", "CW", &at(21)),
        dx("K4ABC", "14030.0", "G4ABC", "CW again", &at(20)),
        dx("K4ABC", "18110.5", "ZL1ABC", "QRT soon", &at(19)),
        dx("K4ABC", "28400.0", "ZS6ABC", "USB", &at(18)),
        dx("K5ABC", "28400.0", "ZS6ABC", "now QRT 73", &at(17)),
        dx("K5ABC", "10136.0", "W4XYZ/P", "FT8 Zo\u{e9}", &at(16)),
        dx("K5ABC", "14062.0", "W0XYZ", "CW POTA", &at(15)),
        long_line("K1LONG", 1000, &at(14)),
        long_line("K1OVER", 1001, &at(14)),
        "DX de garbage".into(),
        "DX de K1ABC: 1.0 K2ABC below every band 1200Z".into(),
    ]
}

/// A spot line of `len` characters.
fn long_line(call: &str, len: usize, at: &str) -> String {
    let line = dx("K5ABC", "14040.0", call, "CW", at);
    let pad = "x".repeat(len - line.len() - 1);
    dx("K5ABC", "14040.0", call, &format!("{:<30} {pad}", "CW"), at)
}

fn rbn_lines(at: &dyn Fn(u64) -> String) -> Vec<String> {
    let rbn = |by: &str, khz: &str, call: &str, snr: i32, t: String| {
        format!("DX de {by}-#:   {khz:>8}  {call:<13} CW    {snr} dB  22 WPM  CQ      {t}Z")
    };
    vec![
        rbn("K0ABC", "14025.0", "K9NEW", 12, at(14)),
        rbn("K0ABD", "14025.0", "K9NEW", 25, at(13)),
        rbn("DL1ABC", "14025.0", "K9FAR", 30, at(12)),
        rbn("K0ABC", "14031.0", "N0CALL", 18, at(11)),
        rbn("DL1ABC", "14031.0", "N0CALL", -3, at(10)),
        rbn("VK2ABC", "7030.0", "N0CALL", 4, at(9)),
    ]
}

fn pota_json() -> String {
    let day = {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        w1giv_core::log::iso_from_ms(now - 40 * 60_000)[..16].to_string()
    };
    json!([
        { "activator": "W0XYZ", "frequency": "14062.0", "mode": "CW", "reference": "US-0001", "spotTime": format!("{day}:01"), "spotter": "K1ABC", "comments": "QRV", "name": "Invented Park", "locationDesc": "US-WY", "count": 3 },
        { "activator": "kl7abc", "frequency": "14250", "mode": "", "reference": "US-0002", "spotTime": format!("{day}:02"), "spotter": null, "comments": null, "name": "Southern Park", "locationDesc": "US-TN" },
        { "activator": "W1ABD", "frequency": 7185, "mode": "ssb", "reference": "US-0003", "spotTime": format!("{day}:03Z"), "comments": "two states", "locationDesc": "US-CO,US-WY" },
        { "activator": "VE3ABC", "frequency": "14285.5", "reference": "CA-0001", "spotTime": format!("{day}:04"), "comments": "" },
        { "activator": "K9OUT", "frequency": "13000", "spotTime": format!("{day}:05") },
        { "frequency": "14062", "spotTime": format!("{day}:06") },
        { "activator": "W2ABC", "frequency": "14300", "spotTime": format!("{day}:07"), "comments": 7, "mode": 5, "spotter": ["x"], "name": {}, "reference": 9, "locationDesc": true, "count": "x" },
        { "activator": 5, "frequency": "14062", "spotTime": format!("{day}:08") },
        { "activator": "W3ABC", "frequency": "14062", "spotTime": "yesterday" },
        { "activator": "W3ABD", "frequency": "14062", "spotTime": 12 },
        null,
        "junk",
    ])
    .to_string()
}

const QUERIES: [&str; 26] = [
    "/api/spots",
    "/api/spots?limit=2.5",
    "/api/spots?limit=-3",
    "/api/spots?limit=abc",
    "/api/spots?band=20m,40M",
    "/api/spots?band=%20",
    "/api/spots?mode=cw",
    "/api/spots?source=pota,rbn",
    "/api/spots?needed=true",
    "/api/spots?needed=true&newcalls=true",
    "/api/spots?award=dxcc",
    "/api/spots?award=was,waz&status=new",
    "/api/spots?award=WAS&status=unconfirmed",
    "/api/spots?status=unconfirmed",
    "/api/spots?status=bogus&band=20M",
    "/api/spots/bands",
    "/api/spots/bands?needed=true&band=20M",
    "/api/spots/heard",
    "/api/spots/status",
    "/api/awards/detail?kind=state&key=TN",
    "/api/awards/detail?kind=state&key=wy&band=20m",
    "/api/awards/detail?kind=dxcc&key=291",
    "/api/awards/detail?kind=zone&key=4",
    "/api/awards/detail?kind=grid&key=EM12&band=2M",
    "/api/awards/detail?kind=grid&key=DM78",
    "/api/awards/place?call=W0ABC",
];

/// The status says when each thing happened: those are the two servers' own moments. Only `pota.lastSpot` can be a time
/// from the feed, a whole minute; any other may fall on one by chance.
fn untimed(v: &mut Value) {
    untimed_in(v, false);
}

fn untimed_in(v: &mut Value, pota: bool) {
    match v {
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                if ["since", "okAt", "lastSpot"].contains(&k.as_str())
                    && v.is_string()
                    && !(pota && k == "lastSpot" && v.as_str().unwrap().ends_with(":00.000Z"))
                {
                    *v = json!("<now>");
                } else if k == "target" && v.as_str().is_some_and(|t| t.starts_with("127.0.0.1:")) {
                    *v = json!("<fake>");
                } else {
                    untimed_in(v, k == "pota");
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| untimed_in(v, false)),
        _ => {}
    }
}

#[test]
fn a_moment_on_the_whole_minute_is_still_a_moment() {
    let at = "2026-01-01T12:00:00.000Z";
    let mut v = json!({"sources": {"rbn": {"okAt": at, "lastSpot": at}, "pota": {"okAt": at, "lastSpot": at}}, "lastSpot": at});
    untimed(&mut v);
    let now = "<now>";
    assert_eq!(
        v,
        json!({"sources": {"rbn": {"okAt": now, "lastSpot": now}, "pota": {"okAt": now, "lastSpot": at}}, "lastSpot": now})
    );
}

struct Seen {
    answers: Vec<(String, u16, String, BTreeMap<String, String>)>,
    health: Vec<Value>,
    rbn: Vec<String>,
}

/// How many rows the buffer holds once everything said has been read.
const HELD: u64 = 20;

async fn reads(side: Side, baseline: &Path, dir: &Path, at: &[String]) -> Seen {
    let at = |m: u64| at[m as usize].clone();
    let cluster = node(cluster_lines(&at), Manner::Prompts).await;
    let rbn = node(rbn_lines(&at), Manner::Prompts).await;
    let body = POTA.lock().unwrap().clone();
    let parks = pota(body).await;
    let s = start(
        side,
        baseline,
        dir,
        &[
            ("W1GIV_DXCLUSTER", format!("127.0.0.1:{}", cluster.port)),
            ("W1GIV_RBN", "1".into()),
            ("W1GIV_RBN_ADDR", format!("127.0.0.1:{}", rbn.port)),
            ("W1GIV_POTA", "1".into()),
            (
                "W1GIV_POTA_URL",
                format!("http://127.0.0.1:{}/spot/activator", parks.port),
            ),
            ("W1GIV_POTA_EVERY_MS", "3600000".into()),
        ],
    )
    .await;
    let full =
        |v: &Value| v["spots"].as_u64() == Some(HELD) && v["sources"]["pota"]["connected"] == true;
    s.until("all the spots", "/api/spots/status", full).await;
    s.until("the RBN reports", "/api/spots/heard", |v| {
        v["bands"].as_array().is_some_and(|b| {
            b.len() == 2 && b.iter().any(|x| x["band"] == "20M" && x["reporters"] == 2)
        })
    })
    .await;
    if side == Side::Rust {
        // the TypeScript server behind has its copy
        let end = Instant::now() + Duration::from_secs(60);
        while s.behind("/api/spots/status").await["spots"].as_u64() != Some(HELD) {
            assert!(Instant::now() < end, "the copy never came");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    if side == Side::Rust {
        // the spots are handed to the TypeScript server only, on this machine and with the token
        let path = "/api/internal/spots";
        for (headers, want) in [
            (vec![], 403),
            (vec![("x-w1giv-internal", "wrong")], 403),
            (vec![("x-w1giv-internal", TOKEN)], 200),
        ] {
            let a = ask(&s.client, s.port, "GET", path, &headers, None).await;
            assert_eq!(a.status, want, "{headers:?}");
        }
    }
    let mut answers = vec![];
    // a contest log, for its band map
    let made = s
        .post(
            "/api/contest/sessions",
            "application/json",
            r#"{"def":"CQ-WW","sent":{"zone":"4"}}"#,
        )
        .await;
    assert_eq!(made.status, 200, "{}", made.body);
    let id = serde_json::from_str::<Value>(&made.body).unwrap()["id"]
        .as_i64()
        .unwrap();
    let q = s
        .post(
            &format!("/api/contest/sessions/{id}/qsos"),
            "application/json",
            r#"{"call":"G4ABC","band":"20M","mode":"CW","rcvd":{"rst":"599","zone":"14"},"ts":"2025-06-14T18:00:00Z"}"#,
        )
        .await;
    assert_eq!(q.status, 200, "{}", q.body);
    let mut paths: Vec<String> = QUERIES.iter().map(|p| p.to_string()).collect();
    for band in ["20M", "20m", "40M", "2M", "", "%0A20M"] {
        paths.push(format!("/api/contest/sessions/{id}/bandmap?band={band}"));
    }
    paths.push("/api/contest/sessions/999/bandmap?band=20M".into());
    for p in paths {
        let a = s.get(&p).await;
        let body = match serde_json::from_str::<Value>(&a.body) {
            Ok(mut v) => {
                if p == "/api/spots/status" {
                    untimed(&mut v);
                }
                v.to_string()
            }
            Err(_) => a.body.clone(),
        };
        let mut headers = a.headers.clone();
        headers.retain(|k, _| {
            ["content-type", "cache-control", "x-content-type-options"].contains(&k.as_str())
        });
        answers.push((p, a.status, body, headers));
    }
    // what the health page says of the three feeds (the TypeScript server's, from its copy when it has one)
    let health = s.json("/api/health").await;
    let health = health["feeds"]
        .as_array()
        .or_else(|| health["sources"].as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| ["cluster", "rbn", "pota"].contains(&f["id"].as_str().unwrap_or("")))
        .map(|mut f| {
            for k in ["okAt", "ageMinutes", "ageH", "age"] {
                if let Some(v) = f.get_mut(k) {
                    *v = json!(!v.is_null());
                }
            }
            f
        })
        .collect();
    // our own call heard is kept in the log, written by one side
    let end = Instant::now() + Duration::from_secs(60);
    let rows = loop {
        let t = rows_of(
            &s.ts.db,
            "SELECT at, skimmer, freq, band, mode, snr, wpm FROM perf_rbn ORDER BY skimmer, freq, at",
        );
        if t.len() >= 3 || Instant::now() > end {
            break t;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // one login each, one poll, and nothing but loopback
    assert_eq!(
        *cluster.connections.lock().unwrap(),
        1,
        "cluster connections ({})",
        name(side)
    );
    assert_eq!(
        *rbn.connections.lock().unwrap(),
        1,
        "RBN connections ({})",
        name(side)
    );
    assert_eq!(
        *cluster.got.lock().unwrap(),
        ["N0CALL"],
        "cluster logins ({})",
        name(side)
    );
    assert_eq!(*rbn.got.lock().unwrap(), ["N0CALL"]);
    assert_eq!(
        parks.requests.lock().unwrap().as_slice(),
        ["get /spot/activator http/1.1 true"],
        "{}",
        name(s.side)
    );
    let mut pids = group(s.ts.child.id());
    assert!(!pids.is_empty());
    pids.push(std::process::id());
    assert_eq!(strangers(&pids), Vec::<String>::new());
    Seen {
        answers,
        health,
        rbn: rows,
    }
}

fn name(s: Side) -> &'static str {
    match s {
        Side::Ts => "ts",
        Side::Rust => "rust",
        Side::Front => "front",
    }
}

fn rows_of(db: &Path, sql: &str) -> Vec<String> {
    let c = rusqlite::Connection::open(db).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    let mut st = c.prepare(sql).unwrap();
    let n = st.column_count();
    st.query_map([], |r| {
        Ok((0..n)
            .map(|i| canon(r.get_ref(i).unwrap()))
            .collect::<Vec<_>>()
            .join("|"))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

static POTA: Mutex<String> = Mutex::new(String::new());

fn baseline(work: &Path) -> std::path::PathBuf {
    let seed = work.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    let ts = start_ts(&seed, false, &BTreeMap::new());
    let db = ts.db.clone();
    drop(ts);
    db
}

fn skip() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

#[tokio::test(flavor = "multi_thread")]
async fn every_route_made_from_the_spots_answers_the_same() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    // one set of times and parks for every side
    let at: Vec<String> = (0..41).map(ago).collect();
    *POTA.lock().unwrap() = pota_json();
    let ts = reads(Side::Ts, &baseline, &work.path().join("ts"), &at).await;
    for side in [Side::Rust, Side::Front] {
        let other = reads(side, &baseline, &work.path().join(name(side)), &at).await;
        assert_eq!(ts.answers.len(), other.answers.len());
        for (a, b) in ts.answers.iter().zip(&other.answers) {
            assert_eq!(a, b, "{} (ts, then {})", a.0, name(side));
        }
        assert_eq!(ts.health, other.health, "health ({})", name(side));
        assert_eq!(ts.rbn, other.rbn, "perf_rbn ({})", name(side));
    }
    // the answers are not empty ones that agree
    let all = &ts.answers[0].2;
    for want in [
        "VP2E/K1ABC",
        "\"park\":\"US-0001\"",
        "\"stateFrom\":\"park\"",
        "\"sources\":[\"cluster\",\"pota\"]",
        "\"count\":2",
        "\"needed\":\"entity\"",
        "W2ABC",
        "K1LONG",
    ] {
        assert!(all.contains(want), "{want} in {all}");
    }
    assert!(!all.contains("K1OVER") && !all.contains("W3AB"), "{all}");
    assert!(
        ts.answers
            .iter()
            .any(|a| a.0.contains("bandmap") && a.2.contains("\"tag\":\"Dupe\""))
    );
    assert_eq!(ts.health.len(), 3, "{:?}", ts.health);
    assert_eq!(ts.rbn.len(), 3, "{:?}", ts.rbn);
}

// ── a spot of our own signal ──────────────────────────────────────────────────────────────────────────────────────

const SELF: &str = "/api/spots/self";
const CLOSE: &str = "<close>";

async fn spot_self(
    side: Side,
    baseline: &Path,
    dir: &Path,
) -> (Vec<(u16, String)>, Vec<String>, Vec<String>) {
    let cluster = node(vec![], Manner::Prompts).await;
    let s = start(
        side,
        baseline,
        dir,
        &[("W1GIV_DXCLUSTER", format!("127.0.0.1:{}", cluster.port))],
    )
    .await;
    let end = Instant::now() + Duration::from_secs(60);
    while cluster.got.lock().unwrap().is_empty() {
        assert!(Instant::now() < end, "never logged in");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut out = vec![];
    let mut send = async |ct: &str, body: &str, echo: Option<String>| {
        let had = cluster.got.lock().unwrap().len();
        let say = async {
            let Some(line) = echo else { return };
            let end = Instant::now() + Duration::from_secs(60);
            while cluster.got.lock().unwrap().len() == had {
                assert!(Instant::now() < end, "nothing was sent");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            for l in line.split('\n') {
                let _ = cluster.push.send(if l == CLOSE {
                    Push::Close
                } else {
                    Push::Say(l.to_string())
                });
            }
        };
        let (a, ()) = tokio::join!(s.post(SELF, ct, body), say);
        out.push((a.status, a.body));
    };
    let json = "application/json";
    let echo = |khz: &str| {
        Some(format!(
            "WWV nothing\n\n{}",
            dx("N0CALL", khz, "N0CALL", "FT8 CQ DM79", "1200")
        ))
    };
    send(json, "{", None).await;
    send(json, "", None).await;
    send("text/plain", r#"{"freq":14074000}"#, None).await;
    send(json, "[14074000]", None).await;
    send(json, r#"{"freq":13000000}"#, None).await;
    send(json, r#"{"freq":"abc"}"#, None).await;
    // sent and echoed; then too soon
    send(json, r#"{"freq":14075234,"mode":"ft8"}"#, echo("14075.2")).await;
    send(json, r#"{"freq":14075234}"#, None).await;
    // refused: said so after waiting a little more, and kept stamped
    send(
        json,
        r#"{"freq":"7074050","mode":["f","t4"]}"#,
        Some("Sorry, self spots are not allowed".into()),
    )
    .await;
    send(json, r#"{"freq":7074050,"mode":null}"#, None).await;
    // somebody else's spot and announcement are neither a refusal nor part of the reply
    send(
        json,
        r#"{"freq":[21074000],"mode":"!!!"}"#,
        echo("21074.0").map(|e| {
            format!(
                "{}\nTo ALL de K1ABC: cannot hear, error\nK1ABC de N0CALL 1200Z: invalid\n{e}",
                dx("K1ABC", "14074.0", "G4ABC", "decode error", "1200")
            )
        }),
    )
    .await;
    // a welcome with those words does not hide our own spot coming back
    send(
        json,
        r#"{"freq":18100000}"#,
        echo("18100.0").map(|e| format!("Self spotting is welcome; report any error\n{e}")),
    )
    .await;
    // nothing comes back: counted as sent
    send(
        json,
        r#"{"freq":28074000,"mode":"a very long mode name"}"#,
        Some("hello".into()),
    )
    .await;
    send(json, r#"{"freq":28074000}"#, None).await;
    // numbers too large for a double
    send(json, r#"{"freq":1e400}"#, None).await;
    send(json, r#"{"freq":-1e400,"mode":"x\"1e400"}"#, None).await;
    send(json, r#"{"freq":[1e999]}"#, None).await;
    send(json, r#"{"freq":10136000,"mode":1e400}"#, echo("10136.0")).await;
    // the node closes while the answer is awaited: not called sent, and never again
    send(json, r#"{"freq":24915000}"#, Some(CLOSE.into())).await;
    send(json, r#"{"freq":24915000}"#, None).await;
    let state = rows_of(
        &s.ts.db,
        "SELECT k FROM state WHERE k LIKE 'spots.self.%' ORDER BY k",
    );
    assert_eq!(
        *cluster.connections.lock().unwrap(),
        1,
        "one login ({})",
        name(side)
    );
    let got = cluster.got.lock().unwrap().clone();
    (out, got, state)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spot_of_our_own_signal_is_checked_and_sent_the_same() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let ts = spot_self(Side::Ts, &baseline, &work.path().join("ts")).await;
    let rust = spot_self(Side::Rust, &baseline, &work.path().join("rust")).await;
    for (i, (a, b)) in ts.0.iter().zip(&rust.0).enumerate() {
        assert_eq!(a, b, "post {i}");
    }
    assert_eq!(ts.1, rust.1, "what the cluster got");
    assert_eq!(ts.2, rust.2, "what was stamped");
    let bodies: String = rust.0.iter().map(|x| x.1.as_str()).collect();
    for want in [
        "\"result\":\"echo\"",
        "\"result\":\"refused\"",
        "\"result\":\"quiet\"",
        "already sent a spot on 20m: again in 15 min",
        "the DX cluster closed the connection: the spot may not have gone out",
        "freq: not on an amateur band",
    ] {
        assert!(bodies.contains(want), "{want} in {bodies}");
    }
    assert!(rust.0.iter().any(|x| x.0 == 429), "{:?}", rust.0);
    for not in ["To ALL", "decode error", "K1ABC de"] {
        assert!(!bodies.contains(not), "{not} in {bodies}");
    }
    assert_eq!(rust.1[1], "DX 14075.2 N0CALL FT8 CQ DM79");
    assert_eq!(rust.1.len(), 8, "{:?}", rust.1);
    assert!(rust.1[6].ends_with("INFINITY CQ DM79"), "{:?}", rust.1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_cluster_is_logged_in_to_again_and_nothing_is_sent_twice() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let cluster = node(vec![], Manner::Prompts).await;
    let s = start(
        Side::Rust,
        &baseline,
        &work.path().join("rust"),
        &[
            ("W1GIV_DXCLUSTER", format!("127.0.0.1:{}", cluster.port)),
            ("W1GIV_SPOTS_BACKOFF_MS", "1500".into()),
        ],
    )
    .await;
    let got = |n: usize| {
        let got = cluster.got.clone();
        async move {
            let end = Instant::now() + Duration::from_secs(60);
            while got.lock().unwrap().len() < n {
                assert!(
                    Instant::now() < end,
                    "line {n} never came: {:?}",
                    got.lock().unwrap()
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    got(1).await;
    // the connection goes while the answer is awaited
    let body = r#"{"freq":14074000}"#;
    let (a, ()) = tokio::join!(s.post(SELF, "application/json", body), async {
        got(2).await;
        let _ = cluster.push.send(Push::Close);
    });
    assert!(
        a.status == 503 && a.body.contains("may not have gone out"),
        "{}",
        a.body
    );
    got(3).await;
    s.until("connected again", "/api/spots/status", |v| {
        v["sources"]["cluster"]["connected"] == true
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        *cluster.got.lock().unwrap(),
        ["N0CALL", "DX 14074.0 N0CALL FT8 CQ DM79", "N0CALL"]
    );
    assert_eq!(*cluster.open.lock().unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_slams_the_door_leaves_the_same_behind() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let one = async |side: Side| {
        let cluster = node(vec![], Manner::Slams).await;
        let s = start(
            side,
            &baseline,
            &work.path().join(name(side)),
            &[("W1GIV_DXCLUSTER", format!("127.0.0.1:{}", cluster.port))],
        )
        .await;
        s.until("closed", "/api/spots/status", |v| {
            v["sources"]["cluster"]["since"].is_string()
                && v["sources"]["cluster"]["connected"] == false
        })
        .await;
        // past the 5 s at which a login timer of the closed connection would have run (the next try is 10 s after it)
        tokio::time::sleep(Duration::from_millis(5_600)).await;
        let a = s
            .post(SELF, "application/json", r#"{"freq":14074000}"#)
            .await;
        assert_eq!(a.status, 503, "{}", a.body);
        (a.status, a.body)
    };
    let (ts, rust) = tokio::join!(one(Side::Ts), one(Side::Rust));
    assert_eq!(ts, rust);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_cluster_nothing_can_be_spotted() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let mut answers = vec![];
    for side in [Side::Ts, Side::Rust] {
        let s = start(side, &baseline, &work.path().join(name(side)), &[]).await;
        let a = s
            .post(SELF, "application/json", r#"{"freq":14074000}"#)
            .await;
        assert!(
            a.body.contains("the DX cluster is not connected"),
            "{}",
            a.body
        );
        let mut status = s.json("/api/spots/status").await;
        untimed(&mut status);
        answers.push((a.status, a.body, status));
        assert_eq!(
            rows_of(&s.ts.db, "SELECT k FROM state WHERE k LIKE 'spots.self.%'"),
            Vec::<String>::new()
        );
    }
    assert_eq!(answers[0], answers[1]);
}

// ── the Rust server gone and back; the two lists differing ────────────────────────────────────────────────────────

/// A Rust server with a runtime of its own: dropping it ends everything the server runs, its connections with it.
struct Apart(Option<tokio::runtime::Runtime>);

impl Drop for Apart {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

async fn apart(
    env: &BTreeMap<String, String>,
    dir: &Path,
    ts_port: u16,
    front: u16,
) -> Result<Apart, String> {
    let (env, dir) = (env.clone(), dir.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let opts = rust_opts(&env, &dir, ts_port);
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let at = format!("127.0.0.1:{front}").parse().unwrap();
            match rt.block_on(serve(&opts, at)) {
                Ok(_) => return Ok(Apart(Some(rt))),
                // (the port of the one just stopped may take a moment)
                Err(e) if e.to_string().contains("in use") && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    rt.shutdown_background();
                    return Err(format!("{e:#}"));
                }
            }
        }
    })
    .await
    .unwrap()
}

/// The environment of a pair: the TypeScript server's, and what the Rust one is given on top of `rust_opts`.
fn pair_env(cluster: &Node, front: u16, owns: bool) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("W1GIV_SEED_FEATURES", "spots".to_string()),
        ("W1GIV_SPOTS_POLL_MS", "200".to_string()),
        ("W1GIV_SPOTS_BACKOFF_MS", "200".to_string()),
        ("W1GIV_OWNS_CHECK_MS", "200".to_string()),
        ("W1GIV_DXCLUSTER", format!("127.0.0.1:{}", cluster.port)),
    ] {
        env.insert(k.into(), v);
    }
    if owns {
        env.insert("W1GIV_RUST_OWNS".into(), "spots".into());
        env.insert("W1GIV_RUST_URL".into(), format!("http://127.0.0.1:{front}"));
    }
    env
}

async fn counts(n: &Node, what: &str, connections: usize, open: usize) {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let now = (*n.connections.lock().unwrap(), *n.open.lock().unwrap());
        if now == (connections, open) {
            return;
        }
        assert!(Instant::now() < end, "{what}: connections and open {now:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rust_server_gone_shows_in_the_feeds_and_they_come_back() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let dir = work.path().join("pair");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&baseline, dir.join("w1giv.sqlite")).unwrap();
    // (the first line shares its packet's end with the login prompt, which has no newline)
    let greeting = vec![
        "hello".into(),
        dx("K1ABC", "14025.0", "G4ABC", "CW", &ago(5)),
    ];
    let cluster = node(greeting, Manner::Prompts).await;
    let front = port::free_port();
    let env = pair_env(&cluster, front, true);
    let ts = start_ts(&dir, true, &env);
    let server = apart(&env, &dir, ts.port, front).await.unwrap();
    let s = Running {
        side: Side::Rust,
        port: ts.port,
        ts,
        _server: None,
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
    };
    // (`s.port` is the TypeScript server's: what it says from its copy)
    let up = |v: &Value| v["sources"]["cluster"]["connected"] == true && v["spots"] == 1;
    s.until("copied", "/api/spots/status", up).await;
    drop(server);
    s.until("said to be gone", "/api/spots/status", |v| {
        ["cluster", "rbn", "pota"].iter().all(|k| {
            v["sources"][k]["connected"] == false
                && v["sources"][k]["lastError"]
                    == "the Rust server, which holds the spot feeds, does not answer"
        })
    })
    .await;
    // the copy stays, and nothing is opened here in its place
    assert_eq!(s.json("/api/spots/status").await["spots"], 1);
    counts(&cluster, "stopped", 1, 0).await;
    let _server = apart(&env, &dir, s.ts.port, front).await.unwrap();
    s.until("recovered", "/api/spots/status", |v| {
        up(v) && v["sources"]["cluster"]["lastError"].is_null()
    })
    .await;
    counts(&cluster, "started again", 2, 1).await;
    assert_eq!(*cluster.got.lock().unwrap(), ["N0CALL", "N0CALL"]);
    let mut pids = group(s.ts.child.id());
    pids.push(std::process::id());
    assert_eq!(strangers(&pids), Vec::<String>::new());
}

/// Passes each connection to whatever port it is set to: the TypeScript server "restarted" at the same address.
async fn relay() -> (u16, Arc<Mutex<u16>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let to: Arc<Mutex<u16>> = Default::default();
    let target = to.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut a, _)) = l.accept().await else {
                return;
            };
            let t = *target.lock().unwrap();
            tokio::spawn(async move {
                if let Ok(mut b) = tokio::net::TcpStream::connect(("127.0.0.1", t)).await {
                    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                }
            });
        }
    });
    (port, to)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unit_held_back_drops_its_login_and_differing_lists_never_start() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let side = |n: &str| {
        let dir = work.path().join(n);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&baseline, dir.join("w1giv.sqlite")).unwrap();
        dir
    };
    let cluster = node(vec![], Manner::Prompts).await;
    let front = port::free_port();
    let (at, to) = relay().await;
    let (with, without) = (
        pair_env(&cluster, front, true),
        pair_env(&cluster, front, false),
    );
    let (rust_dir, one) = (side("rust"), side("one"));
    let first = start_ts(&one, true, &with);
    *to.lock().unwrap() = first.port;
    let _server = apart(&with, &rust_dir, at, front).await.unwrap();
    counts(&cluster, "the Rust server's login", 1, 1).await;
    // the TypeScript server comes back told nothing: it logs in itself, and the Rust one lets go
    drop(first);
    let second = start_ts(&side("two"), true, &without);
    *to.lock().unwrap() = second.port;
    counts(&cluster, "held back", 2, 1).await;
    // (several back-offs and checks later it is still the one)
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    counts(&cluster, "still held", 2, 1).await;
    drop(second);
    counts(&cluster, "held with nobody there", 2, 0).await;
    // and agreeing again, the Rust server logs in again
    let third = start_ts(&side("three"), true, &with);
    *to.lock().unwrap() = third.port;
    counts(&cluster, "released", 3, 1).await;

    // lists that differ from the start: the Rust server does not start, so never a second login
    let cluster = node(vec![], Manner::Prompts).await;
    let front = port::free_port();
    let (with, without) = (
        pair_env(&cluster, front, true),
        pair_env(&cluster, front, false),
    );
    let told_nothing = start_ts(&side("four"), true, &without);
    let why = apart(&with, &rust_dir, told_nothing.port, front)
        .await
        .err()
        .unwrap();
    assert!(why.contains("disagrees"), "{why}");
    counts(&cluster, "only the TypeScript server", 1, 1).await;
    drop(told_nothing);
    counts(&cluster, "gone", 1, 0).await;
    // and the other way round, nobody
    let told_spots = start_ts(&side("five"), true, &with);
    let why = apart(&without, &rust_dir, told_spots.port, front)
        .await
        .err()
        .unwrap();
    assert!(why.contains("disagrees"), "{why}");
    counts(&cluster, "nobody", 1, 0).await;
}

// ── presses, and the times of the unit ────────────────────────────────────────────────────────────────────────────

/// A Rust pair over a node of this manner; `front` answers as the page sees it.
async fn pair(
    work: &Path,
    baseline: &Path,
    name: &str,
    manner: Manner,
    greeting: Vec<String>,
    extra: &[(&str, &str)],
) -> (Node, Running) {
    let cluster = node(greeting, manner).await;
    let mut env = vec![("W1GIV_DXCLUSTER", format!("127.0.0.1:{}", cluster.port))];
    env.extend(extra.iter().map(|(k, v)| (*k, v.to_string())));
    let s = start(Side::Rust, baseline, &work.join(name), &env).await;
    (cluster, s)
}

impl Running {
    /// What `GET /api/internal/spots` says.
    async fn inside(&self) -> Value {
        let headers = [("x-w1giv-internal", TOKEN)];
        let a = ask(
            &self.client,
            self.port,
            "GET",
            "/api/internal/spots",
            &headers,
            None,
        )
        .await;
        serde_json::from_str(&a.body).unwrap_or(Value::Null)
    }
}

async fn wait_for(what: &str, mut ok: impl AsyncFnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok().await {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

const BODY: &str = r#"{"freq":14074000}"#;
const JSON: &str = "application/json";

#[tokio::test(flavor = "multi_thread")]
async fn four_presses_at_once_send_one_and_leave_no_listener() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let quick = [("W1GIV_SPOTS_ANSWER_MS", "800")];
    let (cluster, s) = pair(
        work.path(),
        &baseline,
        "rust",
        Manner::Prompts,
        vec![],
        &quick,
    )
    .await;
    wait_for("logged in", async || cluster.got.lock().unwrap().len() == 1).await;
    let press = || s.post(SELF, JSON, BODY);
    let (a, b, c, d) = tokio::join!(press(), press(), press(), press());
    let mut statuses = [a.status, b.status, c.status, d.status];
    statuses.sort();
    assert_eq!(statuses, [200, 429, 429, 429]);
    assert_eq!(cluster.got.lock().unwrap().len(), 2);
    assert_eq!(s.inside().await["listening"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_still_waiting_when_the_connection_ends_is_said_not_sent() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let extra = [
        ("W1GIV_SPOTS_SEND_AFTER_MS", "1500"),
        ("W1GIV_SPOTS_BACKOFF_MS", "100"),
        ("W1GIV_SPOTS_ANSWER_MS", "8000"),
        ("W1GIV_SPOTS_REFUSAL_MS", "200"),
    ];
    let (cluster, s) = pair(
        work.path(),
        &baseline,
        "rust",
        Manner::Prompts,
        vec![],
        &extra,
    )
    .await;
    wait_for("logged in", async || cluster.got.lock().unwrap().len() == 1).await;
    let (a, ()) = tokio::join!(s.post(SELF, JSON, BODY), async {
        wait_for("the press waiting", async || {
            s.inside().await["listening"] == 1
        })
        .await;
        let _ = cluster.push.send(Push::Close);
    });
    assert!(
        a.status == 503 && a.body.contains("the DX cluster is not connected"),
        "{} {}",
        a.status,
        a.body
    );
    assert_eq!(
        rows_of(&s.ts.db, "SELECT v FROM state WHERE k = 'spots.self.20M'"),
        ["s:0"],
        "the 15 minutes are given back"
    );
    assert_eq!(s.inside().await["listening"], 0);
    wait_for("logged in again", async || {
        cluster.got.lock().unwrap().len() == 2
    })
    .await;
    assert_eq!(*cluster.got.lock().unwrap(), ["N0CALL", "N0CALL"]);
    // and the next press sends; a refusal is waited out for as long as set
    let (b, ()) = tokio::join!(s.press_when_free(SELF, JSON, BODY), async {
        wait_for("the line", async || cluster.got.lock().unwrap().len() == 3).await;
        let _ = cluster.push.send(Push::Say("Sorry, not allowed".into()));
    });
    assert!(b.body.contains("\"result\":\"refused\""), "{}", b.body);
    assert_eq!(s.press_when_free(SELF, JSON, BODY).await.status, 429);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stamp_that_cannot_be_put_back_stays_and_nothing_is_sent() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let extra = [
        ("W1GIV_SPOTS_SEND_AFTER_MS", "1500"),
        ("W1GIV_SPOTS_BACKOFF_MS", "100"),
        ("W1GIV_WRITE_BUDGET_MS", "500"),
    ];
    let (cluster, s) = pair(
        work.path(),
        &baseline,
        "rust",
        Manner::Prompts,
        vec![],
        &extra,
    )
    .await;
    wait_for("logged in", async || cluster.got.lock().unwrap().len() == 1).await;
    let other = rusqlite::Connection::open(&s.ts.db).unwrap();
    other.busy_timeout(Duration::from_secs(30)).unwrap();
    let (a, ()) = tokio::join!(s.press(SELF, JSON, BODY), async {
        wait_for("the press waiting", async || {
            s.inside().await["listening"] == 1
        })
        .await;
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let _ = cluster.push.send(Push::Close);
    });
    other.execute_batch("COMMIT").unwrap();
    assert!(
        a.status == 503 && a.body.contains("the log is in use"),
        "{} {}",
        a.status,
        a.body
    );
    wait_for("logged in again", async || {
        cluster.got.lock().unwrap().len() == 2
    })
    .await;
    let r = s.press_when_free(SELF, JSON, BODY).await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(*cluster.got.lock().unwrap(), ["N0CALL", "N0CALL"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_prompt_is_waited_out_and_silence_drops_the_connection() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let extra = [
        ("W1GIV_SPOTS_PROMPT_MS", "200"),
        ("W1GIV_SPOTS_IDLE_MS", "1500"),
        ("W1GIV_SPOTS_BACKOFF_MS", "1000"),
    ];
    let (cluster, s) = pair(
        work.path(),
        &baseline,
        "rust",
        Manner::Silent,
        vec![],
        &extra,
    )
    .await;
    wait_for("logged in unasked", async || {
        cluster.got.lock().unwrap().first().map(String::as_str) == Some("N0CALL")
    })
    .await;
    s.until("dropped as idle", "/api/spots/status", |v| {
        v["sources"]["cluster"]["lastError"] == "no data for 10 minutes"
    })
    .await;
    wait_for("connected again", async || {
        *cluster.connections.lock().unwrap() >= 2
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_several_nodes_a_failed_or_silent_one_gives_way_to_the_next() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let slams = node(vec![], Manner::Slams).await;
    let silent = node(vec![], Manner::Silent).await;
    let talks = node(vec!["hello".into()], Manner::Prompts).await;
    let list = format!(
        "127.0.0.1:{}, 127.0.0.1:{},127.0.0.1:{}",
        slams.port, silent.port, talks.port
    );
    let s = start(
        Side::Rust,
        &baseline,
        &work.path().join("rust"),
        &[
            ("W1GIV_DXCLUSTER", list),
            ("W1GIV_SPOTS_PROMPT_MS", "100".into()),
            ("W1GIV_SPOTS_SILENT_MS", "400".into()),
            ("W1GIV_SPOTS_BACKOFF_MS", "100".into()),
        ],
    )
    .await;
    let target = format!("127.0.0.1:{}", talks.port);
    s.until("the third node", "/api/spots/status", |v| {
        let c = &v["sources"]["cluster"];
        c["connected"] == true && c["target"] == target.as_str()
    })
    .await;
    counts(&slams, "the one that closes", 1, 0).await;
    counts(&silent, "the silent one", 1, 0).await;
    // it has spoken since the login: it stays
    tokio::time::sleep(Duration::from_millis(1200)).await;
    counts(&talks, "the one that talks", 1, 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn old_spots_and_reports_leave_memory_and_marks_follow_the_log() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let rbn_line = |t: String| {
        format!("DX de K0ABC-#:    14031.0  N0CALL        CW    18 dB  22 WPM  CQ      {t}Z")
    };
    let rbn = node(
        vec!["hello".into(), rbn_line(ago(40)), rbn_line(ago(1))],
        Manner::Prompts,
    )
    .await;
    let at = format!("127.0.0.1:{}", rbn.port);
    let extra = [
        ("W1GIV_RBN", "1"),
        ("W1GIV_RBN_ADDR", at.as_str()),
        ("W1GIV_SPOTS_PRUNE_MS", "200"),
        // (the TypeScript server's copy prunes too: held off, so only the timer can have)
        ("W1GIV_SPOTS_POLL_MS", "3600000"),
        ("W1GIV_SPOTS_MARKS_MS", "200"),
    ];
    let greeting = vec![
        "hello".into(),
        dx("K1ABC", "14025.0", "G4ABC", "CW", &ago(70)),
        dx("K1ABC", "21074.0", "3B8ZZ", "FT8", &ago(1)),
    ];
    let (_cluster, s) = pair(
        work.path(),
        &baseline,
        "rust",
        Manner::Prompts,
        greeting,
        &extra,
    )
    .await;
    // the status does not prune by itself: what is gone from it, the timer took
    s.until("the old one gone", "/api/spots/status", |v| {
        v["spots"] == 1 && v["sources"]["cluster"]["lastSpot"].is_string()
    })
    .await;
    wait_for("the old report gone", async || {
        s.inside().await["heard"].as_array().map(Vec::len) == Some(1)
    })
    .await;
    let before = s.json("/api/spots").await;
    assert_eq!(before[0]["call"], "3B8ZZ", "{before}");
    let added = s
        .post(
            "/api/qsos",
            JSON,
            r#"{"call":"3B8ZZ","qso_date":"20250601","time_on":"1200","band":"15m","mode":"FT8","station_callsign":"N0CALL","my_gridsquare":"DM79wa"}"#,
        )
        .await;
    assert_eq!(added.status, 200, "{}", added.body);
    s.until("marked anew", "/api/spots", |v| v[0] != before[0])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_log_keeps_the_report_of_who_heard_us() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let rbn = node(vec![], Manner::Prompts).await;
    let at = format!("127.0.0.1:{}", rbn.port);
    let extra = [
        ("W1GIV_RBN", "1"),
        ("W1GIV_RBN_ADDR", at.as_str()),
        ("W1GIV_SPOTS_RETRY_MS", "100"),
    ];
    let dir = work.path().join("rust");
    let s = start(
        Side::Rust,
        &baseline,
        &dir,
        &extra.map(|(k, v)| (k, v.to_string())),
    )
    .await;
    wait_for("logged in", async || rbn.got.lock().unwrap().len() == 1).await;
    // (the first line shares its packet's end with the login prompt, which has no newline)
    let _ = rbn.push.send(Push::Say("hello".into()));
    let rows = || rows_of(&s.ts.db, "SELECT skimmer FROM perf_rbn").len();
    let had = rows();
    let other = rusqlite::Connection::open(&s.ts.db).unwrap();
    other.busy_timeout(Duration::from_secs(30)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let _ = rbn.push.send(Push::Say(format!(
        "DX de K0ABC-#:    14031.0  N0CALL        CW    18 dB  22 WPM  CQ      {}Z",
        ago(1)
    )));
    wait_for("read", async || {
        s.inside().await["heard"].as_array().map(Vec::len) == Some(1)
    })
    .await;
    // several tries fail
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    other.execute_batch("COMMIT").unwrap();
    wait_for("written", async || rows() == had + 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pota_answer_too_large_is_refused() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let mut said = vec![];
    for side in [Side::Ts, Side::Rust] {
        let parks = pota(format!("[{}]", " ".repeat(5_100_000))).await;
        let url = format!("http://127.0.0.1:{}/spot/activator", parks.port);
        let extra = [("W1GIV_POTA", "1".into()), ("W1GIV_POTA_URL", url)];
        let s = start(side, &baseline, &work.path().join(name(side)), &extra).await;
        s.until("refused", "/api/spots/status", |v| {
            v["sources"]["pota"]["lastError"].is_string()
        })
        .await;
        said.push(s.json("/api/spots/status").await["sources"]["pota"]["lastError"].clone());
    }
    assert_eq!(said, ["the answer is too large", "the answer is too large"]);
}

// ── SIGTERM in the middle of a press ──────────────────────────────────────────────────────────────────────────────

struct Program(std::process::Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn program(env: &BTreeMap<String, String>, dir: &Path, ts_port: u16, front: u16) -> Program {
    let mut o = rust_opts(env, dir, ts_port).env;
    o.insert("W1GIV_TS_URL".into(), format!("http://127.0.0.1:{ts_port}"));
    o.insert("HOST".into(), "127.0.0.1".into());
    o.insert("PORT".into(), front.to_string());
    o.insert("PATH".into(), std::env::var("PATH").unwrap_or_default());
    Program(
        std::process::Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
            .env_clear()
            .envs(o)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_in_the_middle_of_a_press_sends_no_second_spot() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let dir = work.path().join("pair");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&baseline, dir.join("w1giv.sqlite")).unwrap();
    let cluster = node(vec![], Manner::Prompts).await;
    let front = port::free_port();
    let env = pair_env(&cluster, front, true);
    let ts = start_ts(&dir, true, &env);
    let mut first = program(&env, &dir, ts.port, front);
    counts(&cluster, "logged in", 1, 1).await;
    wait_for("logged in", async || cluster.got.lock().unwrap().len() == 1).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let press = client
        .post(format!("http://127.0.0.1:{front}{SELF}"))
        .header("x-w1giv", "1")
        .header("content-type", JSON)
        .body(BODY);
    let pressed = tokio::spawn(press.send());
    wait_for("the line", async || cluster.got.lock().unwrap().len() == 2).await;
    unsafe { libc::kill(first.0.id() as i32, libc::SIGTERM) };
    wait_for("gone", async || first.0.try_wait().unwrap().is_some()).await;
    let _ = pressed.await;
    let _second = program(&env, &dir, ts.port, front);
    wait_for("logged in again", async || {
        cluster.got.lock().unwrap().len() == 3
    })
    .await;
    let a = ask(&client, front, "POST", SELF, &CHANGE_HEADERS, Some(BODY)).await;
    assert_eq!(a.status, 429, "{}", a.body);
    let sent: Vec<String> = cluster.got.lock().unwrap().clone();
    assert_eq!(
        sent.iter().filter(|l| l.starts_with("DX ")).count(),
        1,
        "{sent:?}"
    );
}

const CHANGE_HEADERS: [(&str, &str); 2] = [("x-w1giv", "1"), ("content-type", JSON)];

// ── a TypeScript server that will not say ─────────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_typescript_server_that_refuses_the_question_ends_the_second_login() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = baseline(work.path());
    let side = |n: &str| {
        let dir = work.path().join(n);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&baseline, dir.join("w1giv.sqlite")).unwrap();
        dir
    };
    let cluster = node(vec![], Manner::Prompts).await;
    let front = port::free_port();
    let (at, to) = relay().await;
    let with = pair_env(&cluster, front, true);
    // told nothing: no list, no URL, and not the token
    let mut without = pair_env(&cluster, front, false);
    without.insert(
        "W1GIV_INTERNAL_TOKEN".into(),
        "invented-other-token-0002".into(),
    ); // gitleaks:allow (invented)
    let first = start_ts(&side("one"), true, &with);
    *to.lock().unwrap() = first.port;
    let _server = apart(&with, &side("rust"), at, front).await.unwrap();
    counts(&cluster, "the Rust server's login", 1, 1).await;
    drop(first);
    let second = start_ts(&side("two"), true, &without);
    *to.lock().unwrap() = second.port;
    counts(&cluster, "let go", 2, 1).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    counts(&cluster, "still let go", 2, 1).await;
    drop(second);
    counts(&cluster, "with nobody there", 2, 0).await;
    let third = start_ts(&side("three"), true, &with);
    *to.lock().unwrap() = third.port;
    counts(&cluster, "back", 3, 1).await;
}
