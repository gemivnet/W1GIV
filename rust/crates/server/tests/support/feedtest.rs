//! Shared by the tests that compare a Rust piece with the TypeScript one against a fake HTTP feed: one scenario runs on
//! both sides, each with its own copy of one baseline log and its own fake feed (a script of rules answering from the
//! number of the request), and everything it can see is compared: the answers at chosen moments, the requests the feed
//! got (count, order, headers that matter), the `/api/health` entry of a feed, and every table of the log.
#![allow(dead_code)]

use super::harness::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use w1giv_server::{Options, serve};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

pub fn start_fake(log: &Path, script: &Path) -> Proc {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new("node")
        .arg(support().join("fake-svc.mjs"))
        .arg(log)
        .arg(script)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start node");
    let v = first_line(&mut child);
    Proc {
        child,
        port: v["port"].as_u64().unwrap() as u16,
        db: PathBuf::new(),
    }
}

/// One request to the server in front at a moment (ms after it was up).
pub struct Ask {
    pub at: u64,
    pub method: &'static str,
    pub path: String,
    pub headers: Vec<(&'static str, &'static str)>,
    /// Asked only once the feed has had this many requests, and a moment more: a chain of fetches drifts on a busy
    /// machine, each by a little, so `at` alone would come before the last of them.
    pub seen: usize,
}

impl Ask {
    pub fn seen(mut self, n: usize) -> Ask {
        self.seen = n;
        self
    }
}

pub fn get(at: u64, path: &str) -> Ask {
    Ask {
        at,
        method: "GET",
        path: path.into(),
        headers: vec![("Accept-Encoding", "gzip")],
        seen: 0,
    }
}

pub fn ask(
    at: u64,
    method: &'static str,
    path: &str,
    headers: &[(&'static str, &'static str)],
) -> Ask {
    Ask {
        at,
        method,
        path: path.into(),
        headers: headers.to_vec(),
        seen: 0,
    }
}

pub type Prep = Box<dyn Fn(&Connection)>;
pub type After = fn(&Connection, bool) -> Vec<String>;

pub struct Sc {
    pub name: &'static str,
    /// The path the fake feed answers on, and the variable that points the code at it.
    pub feed_path: &'static str,
    pub url_var: &'static str,
    /// The fake feed's reply, a JavaScript function body of `n` (the number of the request, from 0) and `req`.
    pub reply: String,
    pub env: Vec<(&'static str, String)>,
    /// `W1GIV_RUST_OWNS` of both servers on the Rust side.
    pub owns: Option<&'static str>,
    /// Features of the TypeScript server whose background work starts (`W1GIV_SEED_FEATURES`).
    pub features: &'static str,
    pub prep: Option<Prep>,
    pub asks: Vec<Ask>,
    /// How long after the last request before everything is read.
    pub tail: u64,
    /// The longest a server may take to start, in ms, counted from the stored copy: past it the moments of the asks no
    /// longer mean what the scenario says, and the side is run again.
    pub max_start: Option<u64>,
    /// The scenario is about the pauses between requests (a cache running out), not about moments after the start.
    pub keep_gaps: bool,
    /// The id of the `/api/health` feed to compare after each request.
    pub health: Option<&'static str>,
    /// Tables left out of the comparison of the logs.
    pub skip: Vec<&'static str>,
    /// Read from the log of a side when it is over: lines that must be equal (and may clean up what only Rust writes).
    pub after: Option<After>,
}

impl Sc {
    pub fn new(
        name: &'static str,
        feed_path: &'static str,
        url_var: &'static str,
        reply: String,
        asks: Vec<Ask>,
    ) -> Sc {
        Sc {
            name,
            feed_path,
            url_var,
            reply,
            env: vec![],
            owns: None,
            features: "",
            prep: None,
            asks,
            tail: 100,
            max_start: None,
            keep_gaps: false,
            health: None,
            skip: vec![],
            after: None,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

fn decode(enc: Option<&str>, b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if enc == Some("gzip") {
        flate2::read::GzDecoder::new(b)
            .read_to_end(&mut out)
            .unwrap();
    } else if enc == Some("br") {
        brotli::Decompressor::new(b, 4096)
            .read_to_end(&mut out)
            .unwrap();
    } else {
        out = b.to_vec();
    }
    out
}

pub struct Run {
    pub answers: Vec<Answer>,
    pub feed_log: Vec<String>,
    pub health: Vec<Value>,
    pub db: PathBuf,
    pub extra: Vec<String>,
}

pub async fn run_side(rust: bool, s: &Sc, baseline: &Path, work: &Path) -> Run {
    for n in 0..10 {
        if let Some(r) = try_side(rust, s, baseline, work, n).await {
            return r;
        }
        eprintln!("{}: the server took too long to start, again", s.name);
    }
    panic!("{}: ten starts in a row took too long", s.name);
}

/// One side once; None when its server started too late for the scenario (`max_start`).
async fn try_side(rust: bool, s: &Sc, baseline: &Path, work: &Path, n: u32) -> Option<Run> {
    let dir = work
        .join(s.name)
        .join(format!("{}{n}", if rust { "rust" } else { "ts" }));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("w1giv.sqlite");
    std::fs::copy(baseline, &db).unwrap();
    let prepared = std::time::Instant::now();
    if let Some(p) = &s.prep {
        p(&Connection::open(&db).unwrap());
    }
    std::fs::write(
        dir.join("script.json"),
        json!({ "rules": [{ "when": format!("req.path === '{}'", s.feed_path), "reply": s.reply }] }).to_string(),
    )
    .unwrap();
    let log_file = dir.join("feed.log");
    let fake = start_fake(&log_file, &dir.join("script.json"));
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    env.insert(
        s.url_var.into(),
        format!("http://127.0.0.1:{}{}", fake.port, s.feed_path),
    );
    env.insert("W1GIV_SEED_FEATURES".into(), s.features.into());
    env.insert("W1GIV_SERVING".into(), "1".into());
    for (k, v) in &s.env {
        env.insert((*k).into(), v.clone());
    }
    let mut keep = vec![fake];
    let (port, task);
    if rust {
        if let Some(o) = s.owns {
            env.insert("W1GIV_RUST_OWNS".into(), o.into());
        }
        let ts = start_ts(&dir, true, &env);
        let mut o: std::collections::HashMap<String, String> = env.clone().into_iter().collect();
        for (k, v) in [
            ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
            ("W1GIV_DB", db.to_string_lossy().into_owned()),
            ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
            ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
            ("W1GIV_RUST_SCHEDULE", "off".to_string()),
            ("PATH", std::env::var("PATH").unwrap_or_default()),
            (
                "HOME",
                std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
            ),
        ] {
            o.entry(k.into()).or_insert(v);
        }
        // the Rust server reads the same files as the TypeScript one
        for (k, v) in [
            (
                "W1GIV_STATIONS",
                root()
                    .join("test/fixtures/stations.yaml")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("TZ", "America/Denver".to_string()),
            (
                "W1GIV_CONTESTS_FILE",
                dir.join("contests.rss").to_string_lossy().into_owned(),
            ),
            ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z".to_string()),
        ] {
            o.entry(k.into()).or_insert(v);
        }
        let opts = Options {
            env: o,
            ts_url: format!("http://127.0.0.1:{}", ts.port),
            app_root: root(),
        };
        let (addr, t) = serve(&opts, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        port = addr.port();
        task = Some(t);
        keep.push(ts);
    } else {
        let ts = start_ts(&dir, true, &env);
        port = ts.port;
        task = None;
        keep.push(ts);
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .unwrap();
    if s.max_start
        .is_some_and(|m| prepared.elapsed().as_millis() as u64 > m)
    {
        if let Some(t) = task {
            t.abort();
        }
        return None;
    }
    let t0 = std::time::Instant::now();
    let mut answers = vec![];
    let mut last_tag = String::new();
    let mut health = vec![];
    let mut asks: Vec<&Ask> = s.asks.iter().collect();
    asks.sort_by_key(|a| a.at);
    let mut late = std::time::Duration::ZERO;
    for a in asks {
        // a request that ran late moves the ones after it, so the pauses between them stay at least as long as planned
        let shift = if s.keep_gaps {
            late
        } else {
            Default::default()
        };
        let wait = std::time::Duration::from_millis(a.at) + shift;
        if let Some(rest) = wait.checked_sub(t0.elapsed()) {
            tokio::time::sleep(rest).await;
        }
        let had = || {
            std::fs::read_to_string(&log_file)
                .unwrap_or_default()
                .lines()
                .count()
        };
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while had() < a.seen && std::time::Instant::now() < give_up {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        if a.seen > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let mut rq = client
            .request(
                a.method.parse().unwrap(),
                format!("http://127.0.0.1:{port}{}", a.path),
            )
            .header("X-W1GIV", "1");
        for (k, v) in &a.headers {
            rq = rq.header(*k, if *v == "ETAG" { last_tag.as_str() } else { *v });
        }
        let r = rq.send().await.unwrap();
        let status = r.status().as_u16();
        let mut headers = BTreeMap::new();
        for k in [
            "content-type",
            "content-encoding",
            "etag",
            "cache-control",
            "vary",
        ] {
            if let Some(v) = r.headers().get(k) {
                headers.insert(k.to_string(), v.to_str().unwrap().to_string());
            }
        }
        let enc = headers.get("content-encoding").cloned();
        let raw = r.bytes().await.unwrap();
        let body = mask(&String::from_utf8_lossy(&decode(enc.as_deref(), &raw)));
        if let Some(t) = headers.get("etag") {
            last_tag = t.clone();
        }
        answers.push(Answer {
            status,
            headers,
            body,
        });
        late = t0
            .elapsed()
            .saturating_sub(std::time::Duration::from_millis(a.at));
        if let Some(id) = s.health {
            let h = client
                .get(format!("http://127.0.0.1:{port}/api/health"))
                .header("X-W1GIV", "1")
                .send()
                .await
                .unwrap();
            let v: Value =
                serde_json::from_slice(&h.bytes().await.unwrap_or_default()).unwrap_or(Value::Null);
            let mine = v["feeds"]
                .as_array()
                .and_then(|f| f.iter().find(|x| x["id"] == id))
                .cloned()
                .unwrap_or(Value::Null);
            health.push(serde_json::from_str(&mask(&mine.to_string())).unwrap());
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(s.tail)).await;
    let feed_log: Vec<String> = std::fs::read_to_string(&log_file)
        .unwrap_or_default()
        .lines()
        .map(mask)
        .collect();
    drop(keep);
    if let Some(t) = task {
        t.abort();
    }
    // a loop of the Rust side ends with its server; let any write in flight finish
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    // Compared from a copy: a fetch still under way when its server was stopped can write later than that.
    let copy = dir.join("after.sqlite");
    Connection::open(&db)
        .unwrap()
        .execute("VACUUM INTO ?", [copy.to_string_lossy()])
        .unwrap();
    let db = copy;
    let c = Connection::open(&db).unwrap();
    let extra = s.after.map(|f| f(&c, rust)).unwrap_or_default();
    Some(Run {
        answers,
        feed_log,
        health,
        db,
        extra,
    })
}

/// Run a scenario on both sides; Err names every difference.
pub async fn both(s: &Sc, baseline: &Path, work: &Path) -> Result<(), String> {
    let ts = run_side(false, s, baseline, work).await;
    let rs = run_side(true, s, baseline, work).await;
    let mut why = vec![];
    for (i, (a, b)) in ts.answers.iter().zip(&rs.answers).enumerate() {
        if a != b {
            why.push(format!(
                "answer {i} ({} {} at {} ms):\n  TypeScript {a:?}\n  Rust       {b:?}",
                s.asks[i].method, s.asks[i].path, s.asks[i].at
            ));
        }
    }
    if ts.feed_log != rs.feed_log {
        let i = (0..ts.feed_log.len().max(rs.feed_log.len()))
            .find(|i| ts.feed_log.get(*i) != rs.feed_log.get(*i))
            .unwrap();
        why.push(format!(
            "requests to the feed: {} (TypeScript) vs {} (Rust); first difference at {i}:\n  TypeScript {:?}\n  Rust       {:?}",
            ts.feed_log.len(),
            rs.feed_log.len(),
            ts.feed_log.get(i),
            rs.feed_log.get(i)
        ));
    }
    for (i, (a, b)) in ts.health.iter().zip(&rs.health).enumerate() {
        if a != b {
            why.push(format!(
                "health entry {i}:\n  TypeScript {a}\n  Rust       {b}"
            ));
        }
    }
    if ts.extra != rs.extra {
        why.push(format!(
            "from the log: TypeScript {:?}\n  Rust {:?}",
            ts.extra, rs.extra
        ));
    }
    if let Err(e) = compare_dbs(&ts.db, &rs.db, &s.skip) {
        why.push(e);
    }
    if std::env::var("W1GIV_FEED_ONLY").as_deref() == Ok(s.name) {
        eprintln!(
            "{} requests (TS), {} (Rust); extra {:?}",
            ts.feed_log.len(),
            rs.feed_log.len(),
            rs.extra
        );
        for (a, b) in ts.answers.iter().zip(&rs.answers) {
            eprintln!(
                "  TS {} {:.160}\n  RS {} {:.160}",
                a.status, a.body, b.status, b.body
            );
        }
    }
    if ts.feed_log.is_empty() {
        why.push("the feed was never asked".into());
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(why.join("\n"))
    }
}

/// Every scenario (or the one named in W1GIV_FEED_ONLY); the counts for the report.
pub async fn run_all(scenarios: Vec<Sc>, label: &str) {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the {label} test did NOT run");
        return;
    }
    let only = std::env::var("W1GIV_FEED_ONLY").ok();
    let work = tempfile::tempdir().unwrap();
    let baseline = work.path().join("baseline.sqlite");
    {
        let seed = start_ts(&work.path().join("seed"), false, &BTreeMap::new());
        std::fs::copy(&seed.db, &baseline).unwrap();
        // the Rust side reads the same invented calendar file as the TypeScript one
    }
    let mut failures = vec![];
    let (mut ran, mut checked) = (0, 0);
    for s in scenarios {
        if only.as_deref().is_some_and(|o| o != s.name) {
            continue;
        }
        ran += 1;
        checked += s.asks.len();
        if let Err(e) = both(&s, &baseline, work.path()).await {
            failures.push(format!("scenario {}:\n{e}", s.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    eprintln!("{label}: {ran} scenarios, {checked} requests answered identically");
}
