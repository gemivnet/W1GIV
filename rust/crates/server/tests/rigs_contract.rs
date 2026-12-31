//! The database-only radio routes against the TypeScript server: the same requests go to the TypeScript server on one
//! invented log and to this one on a copy of it (with a second TypeScript server behind it for what it hands back).
//! Every answer must be alike (status, headers, bytes) and every table of the two logs after every write. The request
//! log of the server behind shows which requests were handed back: exactly the ones meant to be.
//!
//!   cargo test -p w1giv-server --test rigs_contract                     2600 seeded random operations, seed 1
//!   W1GIV_RIGS_OPS=20000 W1GIV_RIGS_SEED=7 cargo test -p w1giv-server --test rigs_contract
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose. No radio is ever connected to.

use regex::Regex;
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use w1giv_server::{Options, serve};

/// CSV and .s1p answers found the same byte for byte.
static TEXT_FILES: AtomicUsize = AtomicUsize::new(0);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

fn skip() -> bool {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the radio route contract tests did NOT run");
        return true;
    }
    false
}

struct Ts {
    child: Child,
    port: u16,
}

impl Drop for Ts {
    fn drop(&mut self) {
        // the group this test started, and nothing else
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

fn script(dir: &Path, mode: &str, env: &[(&str, &str)]) -> Command {
    use std::os::unix::process::CommandExt;
    let root = repo_root();
    let tsx = root.join("node_modules/.bin/tsx");
    assert!(
        tsx.exists(),
        "tsx not found: run `yarn install`, or set W1GIV_SKIP_CONTRACT=1"
    );
    let mut c = Command::new(tsx);
    c.arg(root.join("rust/crates/server/tests/support/rigs-serve.ts"))
        .arg(dir)
        .arg(mode)
        .current_dir(&root)
        .env_remove("W1GIV_HOME_LATLON")
        .envs(env.iter().copied())
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    c
}

fn start(dir: &Path, mode: &str, env: &[(&str, &str)]) -> Ts {
    let mut child = script(dir, mode, env).spawn().expect("start tsx");
    let mut out = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
        line.push(b[0]);
    }
    let v: Value = serde_json::from_slice(&line)
        .unwrap_or_else(|e| panic!("{mode}: {:?}: {e}", String::from_utf8_lossy(&line)));
    Ts {
        child,
        port: v["port"].as_u64().unwrap() as u16,
    }
}

struct Pair {
    _a: Ts,
    _c: Ts,
    _work: tempfile::TempDir,
    a_port: u16,
    r_port: u16,
    a: Connection,
    b: Connection,
    log: PathBuf,
    seen: usize,
    client: reqwest::Client,
    tables: Vec<String>,
}

async fn pair(env: &[(&str, &str)]) -> Pair {
    let work = tempfile::tempdir().unwrap();
    let seed = work.path().join("seed");
    let mut s = start(&seed, "seed", env);
    assert!(s.child.wait().unwrap().success(), "seeding failed");
    let (da, db) = (work.path().join("a"), work.path().join("b"));
    for d in [&da, &db] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::copy(seed.join("w1giv.sqlite"), d.join("w1giv.sqlite")).unwrap();
    }
    let a = start(&da, "serve", env);
    let c = start(&db, "serve", env);
    let root = repo_root();
    let mut vars: HashMap<String, String> = [
        ("W1GIV_DATA", db.to_str().unwrap()),
        (
            "W1GIV_STATIONS",
            root.join("test/fixtures/stations.yaml").to_str().unwrap(),
        ),
        ("TZ", "America/Denver"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for (k, v) in env {
        vars.insert(k.to_string(), v.to_string());
    }
    let (addr, _task) = serve(
        &Options {
            env: vars,
            ts_url: format!("http://127.0.0.1:{}", c.port),
            app_root: root,
        },
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let ca = Connection::open(da.join("w1giv.sqlite")).unwrap();
    let cb = Connection::open(db.join("w1giv.sqlite")).unwrap();
    let tables = ca
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    Pair {
        a_port: a.port,
        r_port: addr.port(),
        _a: a,
        _c: c,
        a: ca,
        b: cb,
        log: db.join("requests.log"),
        seen: 0,
        _work: work,
        client: reqwest::Client::builder().no_gzip().build().unwrap(),
        tables,
    }
}

#[derive(Debug, Clone)]
struct Step {
    method: &'static str,
    path: String,
    ct: Option<&'static str>,
    body: Option<Vec<u8>>,
    /// The request is meant to be handed to the TypeScript server.
    forward: bool,
}

fn get(path: impl Into<String>) -> Step {
    Step {
        method: "GET",
        path: path.into(),
        ct: None,
        body: None,
        forward: false,
    }
}
fn send(method: &'static str, path: impl Into<String>, body: &Value) -> Step {
    Step {
        method,
        path: path.into(),
        ct: Some("application/json"),
        body: Some(body.to_string().into_bytes()),
        forward: false,
    }
}
fn raw(
    method: &'static str,
    path: impl Into<String>,
    ct: Option<&'static str>,
    body: &str,
) -> Step {
    Step {
        method,
        path: path.into(),
        ct,
        body: Some(body.as_bytes().to_vec()),
        forward: false,
    }
}

type Answer = (u16, BTreeMap<String, String>, Vec<u8>);

async fn ask(client: &reqwest::Client, port: u16, s: &Step) -> Answer {
    let mut b = client
        .request(
            s.method.parse().unwrap(),
            format!("http://127.0.0.1:{port}{}", s.path),
        )
        .header("X-W1GIV", "1")
        .header("Accept-Encoding", "identity");
    if let Some(ct) = s.ct {
        b = b.header("Content-Type", ct);
    }
    if let Some(body) = &s.body {
        b = b.body(body.clone());
    }
    let res = b.send().await.unwrap_or_else(|e| panic!("{s:?}: {e}"));
    let status = res.status().as_u16();
    let mut headers = BTreeMap::new();
    for (k, v) in res.headers() {
        if [
            "date",
            "connection",
            "keep-alive",
            "content-length",
            "transfer-encoding",
        ]
        .contains(&k.as_str())
        {
            continue;
        }
        headers.insert(k.to_string(), v.to_str().unwrap_or("<binary>").to_string());
    }
    (status, headers, res.bytes().await.unwrap().to_vec())
}

/// Times within ten minutes of now are one value.
fn mask(text: &str) -> String {
    use std::sync::LazyLock;
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d{3})?Z").unwrap());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    RE.replace_all(text, |c: &regex::Captures| {
        match w1giv_core::adif::iso_ms(&c[0]) {
            Some(t) if (t - now).abs() < 600_000 => "<now>".to_string(),
            _ => c[0].to_string(),
        }
    })
    .into_owned()
}

fn dump(c: &Connection, table: &str) -> Vec<String> {
    let mut st = c
        .prepare(&format!("SELECT * FROM \"{table}\" ORDER BY 1, 2"))
        .or_else(|_| c.prepare(&format!("SELECT * FROM \"{table}\"")))
        .unwrap();
    let n = st.column_count();
    let mut q = st.query([]).unwrap();
    let mut out = vec![];
    while let Some(r) = q.next().unwrap() {
        let row: Vec<String> = (0..n)
            .map(|i| match r.get_ref(i).unwrap() {
                ValueRef::Null => "null".into(),
                ValueRef::Integer(x) => format!("i{x}"),
                ValueRef::Real(x) => format!("r{x}"),
                ValueRef::Text(t) => format!("t{}", mask(&String::from_utf8_lossy(t))),
                ValueRef::Blob(b) => format!("b{}", b.len()),
            })
            .collect();
        out.push(row.join("|"));
    }
    out
}

impl Pair {
    fn forwarded(&mut self) -> Vec<String> {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        let all: Vec<String> = text.lines().map(String::from).collect();
        let new = all[self.seen..].to_vec();
        self.seen = all.len();
        new
    }

    /// Both servers get the request; the answers and (after a write) the tables must be alike. Returns the status.
    async fn step(&mut self, n: usize, s: &Step) -> u16 {
        let ts = ask(&self.client, self.a_port, s).await;
        let rs = ask(&self.client, self.r_port, s).await;
        let show = |a: &Answer| {
            format!(
                "{} {:?} {}",
                a.0,
                a.1,
                String::from_utf8_lossy(&a.2)
                    .chars()
                    .take(1500)
                    .collect::<String>()
            )
        };
        let what = || {
            format!(
                "step {n}: {} {} {:?}",
                s.method,
                s.path,
                s.body.as_ref().map(|b| String::from_utf8_lossy(b)
                    .chars()
                    .take(1500)
                    .collect::<String>())
            )
        };
        let (tb, rb) = (
            mask(&String::from_utf8_lossy(&ts.2)),
            mask(&String::from_utf8_lossy(&rs.2)),
        );
        let mut th = ts.1.clone();
        let mut rh = rs.1.clone();
        if ts.2 != rs.2 {
            th.remove("etag");
            rh.remove("etag");
        }
        assert!(
            ts.0 == rs.0 && th == rh && tb == rb,
            "{}\n  TypeScript {}\n  Rust       {}\n  first difference at {:?}",
            what(),
            show(&ts),
            show(&rs),
            tb.chars()
                .zip(rb.chars())
                .position(|(a, b)| a != b)
                .map(|i| (
                    tb.chars()
                        .skip(i.saturating_sub(100))
                        .take(200)
                        .collect::<String>(),
                    rb.chars()
                        .skip(i.saturating_sub(100))
                        .take(200)
                        .collect::<String>()
                )),
        );
        if ts
            .1
            .get("content-type")
            .is_some_and(|t| t.starts_with("text/"))
        {
            assert_eq!(ts.2, rs.2, "{}: not the same bytes", what());
            TEXT_FILES.fetch_add(1, Ordering::Relaxed);
        }
        if std::env::var("W1GIV_RIGS_SHOW").is_ok() {
            eprintln!(
                "{n} {} {} -> {} {}",
                s.method,
                s.path,
                ts.0,
                String::from_utf8_lossy(&ts.2)
                    .chars()
                    .take(260)
                    .collect::<String>()
            );
        }
        let seen = self.forwarded();
        // an answer holding half a character (a short name cut through one) is the TypeScript server's to write
        let half = String::from_utf8_lossy(&ts.2).contains("\\ud");
        assert_eq!(
            !seen.is_empty(),
            s.forward || half,
            "{}: handed back {seen:?} (status {})",
            what(),
            rs.0
        );
        if s.method != "GET" {
            for t in &self.tables {
                let (x, y) = (dump(&self.a, t), dump(&self.b, t));
                if x != y {
                    let i = x
                        .iter()
                        .zip(&y)
                        .position(|(a, b)| a != b)
                        .unwrap_or(x.len().min(y.len()));
                    panic!(
                        "{}: table {t} differs ({} rows vs {})\n  TypeScript {:?}\n  Rust       {:?}",
                        what(),
                        x.len(),
                        y.len(),
                        x.get(i),
                        y.get(i)
                    );
                }
            }
        }
        ts.0
    }

    fn ids(&self, sql: &str) -> Vec<i64> {
        self.a
            .prepare(sql)
            .unwrap()
            .query_map([], |r| {
                r.get::<_, i64>(0)
                    .or_else(|_| r.get::<_, f64>(0).map(|x| x as i64))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
    fn texts(&self, sql: &str) -> Vec<String> {
        self.a
            .prepare(sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every read of this module.
    async fn reads(&mut self, n: usize, r: &mut Rng) -> usize {
        let rigs = self.ids("SELECT id FROM rigs_rigs ORDER BY id");
        let groups = self.texts("SELECT DISTINCT grp FROM rigs_memories ORDER BY grp");
        let banks = self.texts("SELECT DISTINCT name FROM rigs_vbanks ORDER BY name");
        let antennas = self.ids("SELECT id FROM rigs_antennas ORDER BY id");
        let sweeps = self.ids("SELECT id FROM rigs_sweeps ORDER BY id");
        let mems = self.ids("SELECT id FROM rigs_memories ORDER BY id");
        let mut paths: Vec<String> = [
            "/api/rigs",
            "/api/rigs/active",
            "/api/rigs/antennas",
            "/api/rigs/sweeps",
            "/api/rigs/sweeps?antenna=1",
            "/api/rigs/sweeps?antenna=x",
            "/api/rigs/memories",
            "/api/rigs/memories.csv",
            "/api/rigs/memories.csv?rig=999",
            "/api/rigs/memories.csv?rig=abc&group=Simplex",
            "/api/rigs/vbanks",
            "/api/rigs/vbanks?rig=999",
            "/api/rigs/999",
            "/api/rigs/0",
            "/api/rigs/memories/999999/vbanks?name=x",
            "/api/rigs/sweeps/999999.s1p",
        ]
        .map(String::from)
        .to_vec();
        for id in &rigs {
            paths.push(format!("/api/rigs/{id}"));
            paths.push(format!("/api/rigs/memories.csv?rig={id}"));
            paths.push(format!("/api/rigs/vbanks?rig={id}"));
        }
        for g in groups.iter().take(6) {
            let e: String = form_urlencoded::byte_serialize(g.as_bytes()).collect();
            paths.push(format!("/api/rigs/memories.csv?group={e}"));
            if let Some(id) = rigs.first() {
                paths.push(format!("/api/rigs/memories.csv?rig={id}&group={e}"));
            }
        }
        for a in &antennas {
            paths.push(format!("/api/rigs/sweeps?antenna={a}"));
        }
        for s in sweeps.iter().take(4) {
            paths.push(format!("/api/rigs/sweeps/{s}.s1p"));
        }
        for _ in 0..6 {
            if let (Some(m), Some(b)) = (r.one(&mems), r.one(&banks)) {
                let e: String = form_urlencoded::byte_serialize(b.as_bytes()).collect();
                paths.push(format!("/api/rigs/memories/{m}/vbanks?name={e}"));
            }
        }
        let count = paths.len();
        for p in paths {
            self.step(n, &get(p)).await;
        }
        count
    }
}

// ── the random operations ───────────────────────────────────────────────────────────────────────────────────────

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn n(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn p(&mut self, percent: usize) -> bool {
        self.n(100) < percent
    }
    fn of<T: Clone>(&mut self, a: &[T]) -> T {
        a[self.n(a.len())].clone()
    }
    fn one<T: Clone>(&mut self, a: &[T]) -> Option<T> {
        (!a.is_empty()).then(|| self.of(a))
    }
}

const WORDS: [&str; 22] = [
    "N0CALL",
    "K1ABC",
    "Springfield",
    "Repeater",
    "Fire",
    "Main",
    "12",
    "Ünïcode",
    "日本",
    "🎉ok",
    "Zoë",
    "447.125",
    "=SUM",
    "+x",
    "-y",
    "@z",
    "'q",
    "a,b",
    "say \"hi\"",
    "Ǆẞ",
    "ſK",
    "A23",
];

fn words(r: &mut Rng) -> String {
    let mut out: Vec<&str> = vec![];
    for _ in 0..1 + r.n(4) {
        out.push(r.of(&WORDS));
    }
    out.join(r.of(&[" ", " ", "  ", "\u{a0}", "\t", "\n"]))
}

fn junk(r: &mut Rng) -> Value {
    match r.n(18) {
        0 => Value::Null,
        1 => json!(""),
        2 => json!("  "),
        3 => json!("abc"),
        4 => json!(0),
        5 => json!(-1),
        6 => json!(1.5),
        7 => json!(true),
        8 => json!(false),
        9 => json!([]),
        10 => json!(["5"]),
        11 => json!({}),
        12 => json!({"a": 1}),
        13 => json!("1e1"),
        14 => json!("0x10"),
        15 => json!("Infinity"),
        16 => json!(words(r)),
        _ => json!([1, null, "x"]),
    }
}

/// Put a field in the body: usually absent, sometimes a good value, sometimes junk.
fn field(
    r: &mut Rng,
    m: &mut Map<String, Value>,
    key: &str,
    present: usize,
    good: impl FnOnce(&mut Rng) -> Value,
) {
    if r.p(present) {
        let v = if r.p(2) { junk(r) } else { good(r) };
        m.insert(key.into(), v);
    }
}

fn freq(r: &mut Rng) -> Value {
    if r.p(5) {
        return json!(r.of(&[1e16, 3e11, 300000000001.0, 1e-9, 1e19, 241e9, 0.06]));
    }
    match r.n(14) {
        0 => json!(146.52 + r.n(40) as f64 * 0.015),
        1 => json!(146_000_000 + r.n(2000) * 1000),
        2 => json!(format!("{:.4}", 440.0 + r.n(400) as f64 * 0.025)),
        3 => json!(162.4 + r.n(7) as f64 * 0.025),
        4 => json!(r.of(&[
            5.3305, 5.3465, 5.357, 5.3715, 5.4035, 5.3533, 5.36, 5.368, 5.332
        ])),
        5 => json!(7.0 + r.n(300) as f64 * 0.001),
        6 => json!(r.of(&[
            7074.0, 144174.0, 1500.0, 14.074, 999999.0, 100000.0, 50.0001, 1296.1, 0.5, 100001.0
        ])),
        7 => json!(52.525),
        8 => json!(223.5 + r.n(10) as f64 * 0.02),
        9 => json!(118.0 + r.n(100) as f64 * 0.025),
        10 => json!(446.0 + r.n(100) as f64 * 0.00625),
        11 => json!(29.6),
        12 => json!(43.0),
        _ => json!(147.0 + r.n(100) as f64 * 0.005),
    }
}

fn memory_body(r: &mut Rng, new: bool) -> Value {
    let mut m = Map::new();
    let p = |x: usize| if new { x } else { x / 2 };
    field(r, &mut m, "name", if new { 96 } else { 30 }, |r| {
        if r.p(5) {
            return r.of(&[json!(5), json!(true), json!(["x"]), json!({}), json!(null)]);
        }
        json!(if r.p(4) {
            "x".repeat(130) + "🎉"
        } else {
            words(r)
        })
    });
    field(r, &mut m, "freq", if new { 96 } else { 25 }, freq);
    field(r, &mut m, "mode", p(50), |r| {
        json!(r.of(&[
            "FM", "fm", "NFM", "AM", "USB", "lsb", "CW", "DV", "DSTAR", "C4FM", "YSF", "DMR",
            "WFM", "NXDN", "P25", ""
        ]))
    });
    field(r, &mut m, "offset", p(35), |r| {
        json!(r.of(&[
            0.0, 0.6, -0.6, 5.0, -5.0, 600.0, -600.0, 600000.0, 301.8, 1.6, -12.0, 99.0, 0.0123456,
            1e16, -3.01e11
        ]))
    });
    field(r, &mut m, "txFreq", 8, freq);
    field(r, &mut m, "duplex", p(20), |r| {
        json!(r.of(&["", "+", "-", "split", "off", "OFF"]))
    });
    field(r, &mut m, "tone", p(35), |r| {
        json!(r.of(&[
            0.0, 67.0, 88.5, 100.0, 123.0, 146.25, 254.1, 100.04, 100.05, 59.9, 261.0
        ]))
    });
    field(r, &mut m, "ctone", p(10), |r| {
        json!(r.of(&[0.0, 67.0, 123.0, 162.2]))
    });
    field(r, &mut m, "toneMode", p(25), |r| {
        json!(r.of(&["", "Tone", "tsql", "DTCS", "Cross", "cross", "none"]))
    });
    field(r, &mut m, "crossMode", p(15), |r| {
        json!(r.of(&[
            "",
            "Tone->Tone",
            "Tone->DTCS",
            "DTCS->",
            "->Tone",
            "tone->tone"
        ]))
    });
    field(r, &mut m, "dtcs", p(20), |r| {
        r.of(&[
            json!(23),
            json!("023"),
            json!("D023N"),
            json!("d754i"),
            json!(432),
            json!(24),
            json!("1000"),
            json!(null),
        ])
    });
    field(r, &mut m, "rxDtcs", p(10), |r| {
        json!(r.of(&[23, 71, 754, 1]))
    });
    field(r, &mut m, "dtcsPolarity", p(12), |r| {
        r.of(&[
            json!(""),
            json!("nn"),
            json!("NR"),
            json!("RR"),
            json!(0),
            json!("x"),
        ])
    });
    field(r, &mut m, "dataMode", p(12), |r| {
        r.of(&[json!(true), json!(1), json!("true"), json!(false), json!(2)])
    });
    field(r, &mut m, "filter", p(12), |r| {
        r.of(&[json!(1), json!("2"), json!(3), json!(4), json!(null)])
    });
    field(r, &mut m, "tstep", p(12), |r| {
        json!(r.of(&[5.0, 6.25, 12.5, 25.0, 0.0, 1001.0]))
    });
    field(r, &mut m, "skip", p(12), |r| {
        json!(r.of(&["", "s", "P", "x"]))
    });
    field(r, &mut m, "dvCode", p(8), |r| {
        json!(r.of(&[0.0, 17.0, 99.0, 100.0, 1.5]))
    });
    for k in ["urcall", "rpt1call", "rpt2call"] {
        field(r, &mut m, k, p(8), |r| {
            json!(r.of(&["cqcqcq", "n0call b", "k1abc g extra", "ǆ日本語テキスト長い"]))
        });
    }
    if r.p(p(25)) {
        let both = r.p(90);
        field(r, &mut m, "lat", 100, |r| {
            r.of(&[
                json!(39.7),
                json!(-33.25),
                json!(0),
                json!(91),
                json!(1e-7),
                json!(null),
            ])
        });
        if both {
            field(r, &mut m, "lon", 100, |r| {
                r.of(&[
                    json!(-105.0),
                    json!(151.2),
                    json!(0),
                    json!(181),
                    json!(null),
                ])
            });
        }
    }
    field(r, &mut m, "site", p(10), |r| json!(words(r)));
    field(r, &mut m, "notes", p(20), |r| {
        let free = words(r);
        r.of(&[
            json!(free),
            json!("RX only (CHIRP Duplex off)"),
            json!("CHIRP tone mode DTCS 023 NN; more"),
            json!("CHIRP tone mode Cross Tone->DTCS"),
            json!("line one\r\nline, \"two\""),
        ])
    });
    let cat = if r.p(30) { "group" } else { "category" };
    field(r, &mut m, cat, p(60), |r| {
        json!(r.of(&[
            "Repeaters",
            "Simplex",
            "Weather",
            "HF",
            "Air",
            "Zoë  Group",
            "",
            "A rather long category name that goes past forty characters for sure"
        ]))
    });
    Value::Object(m)
}

fn channel(r: &mut Rng) -> Value {
    match r.n(9) {
        0 => Value::Null,
        1 => json!(""),
        2 => json!(format!("{}{}", r.of(&["A", "b", "C", "E", "F"]), r.n(101))),
        3 => json!(format!("{:03}", r.n(60))),
        4 => r.of(&[
            json!(0),
            json!(-3),
            json!(2.5),
            json!(true),
            json!("x"),
            json!({}),
            json!(1e16),
        ]),
        5 => json!(1 + r.n(900)),
        _ => json!(1 + r.n(60)),
    }
}

fn settings(r: &mut Rng) -> Value {
    match r.n(8) {
        0 => Value::Null,
        1 => json!({}),
        2 => json!({"power": r.of(&["High 100 W", "LOW", "HIGH", "nope", ""])}),
        3 => json!({"scan list": "1", "power": "MID", "10": "x", "2": "y"}),
        4 => json!({"note": words(r), "power": "Low 5 W"}),
        5 => json!("text"),
        6 => json!({"power": 5, "note": true, "7": [1,2]}),
        _ => json!({"unknown": "v"}),
    }
}

fn label_or_number(r: &mut Rng) -> Value {
    match r.n(7) {
        0 => json!(format!("{}{:02}", r.of(&["A", "B", "c"]), r.n(100))),
        1 => r.of(&[
            json!(""),
            json!(null),
            json!(0),
            json!("x"),
            json!(1.5),
            json!([3]),
        ]),
        _ => {
            let top = if r.p(80) { 60 } else { 400 };
            json!(1 + r.n(top))
        }
    }
}

fn csv(r: &mut Rng) -> String {
    let full = "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE";
    let mut head: Vec<&str> = full.split(',').collect();
    if r.p(25) {
        for _ in 0..r.n(10) {
            let i = r.n(head.len());
            head.remove(i);
        }
        let i = r.n(head.len());
        head.swap(0, i);
    }
    let nan_offset = r.p(25);
    let mut lines = vec![head.join(",")];
    for _ in 0..r.n(7) {
        let cells: Vec<String> = head
            .iter()
            .map(|h| {
                let v: String = match *h {
                    "Location" => r
                        .of(&["", "0", "1", "3", "7", "12", "40", "101", "x", "900"])
                        .into(),
                    "Name" => {
                        if r.p(10) {
                            String::new()
                        } else if r.p(20) {
                            "Repeat".into()
                        } else {
                            words(r)
                        }
                    }
                    "Frequency" => r
                        .of(&[
                            "146.940000",
                            "446.000000",
                            "162.550000",
                            "5.357000",
                            "7.074000",
                            "0",
                            "",
                            "abc",
                            "118.300000",
                            "10000000000",
                            "1e999",
                            "443.875000",
                        ])
                        .into(),
                    "Duplex" => r.of(&["", "+", "-", "split", "off", "x"]).into(),
                    "Offset" => {
                        if nan_offset && r.p(40) {
                            r.of(&["oops", "1e999", "10000000000", "-"]).into()
                        } else {
                            r.of(&["", "0.600000", "5.000000", "147.555000", "162.000000", "0"])
                                .into()
                        }
                    }
                    "Tone" => r.of(&["", "Tone", "TSQL", "DTCS", "Cross", "tone"]).into(),
                    "rToneFreq" | "cToneFreq" => {
                        r.of(&["88.5", "100.0", "123.0", "", "0", "67.0"]).into()
                    }
                    "DtcsCode" | "RxDtcsCode" => r.of(&["023", "432", "24", "", "1000"]).into(),
                    "DtcsPolarity" => r.of(&["NN", "nr", "", "XX"]).into(),
                    "CrossMode" => r.of(&["Tone->DTCS", "DTCS->", "bad", ""]).into(),
                    "Mode" => r
                        .of(&["FM", "NFM", "DN", "DV", "AM", "USB", "", "dn"])
                        .into(),
                    "TStep" => r.of(&["5.00", "12.50", "0", "", "x"]).into(),
                    "Skip" => r.of(&["", "S", "p", "z"]).into(),
                    "Power" => r
                        .of(&[
                            "",
                            "5W",
                            "5.0W",
                            "0.02W",
                            "20mW",
                            "2 W",
                            "HIGH",
                            "LOW",
                            "High 100 W",
                            "50",
                        ])
                        .into(),
                    "Comment" => {
                        if r.p(70) {
                            String::new()
                        } else {
                            r.of(&["'=x", "RX only (CHIRP Duplex off)", "a, b", "\"q\""])
                                .into()
                        }
                    }
                    "DVCODE" => r.of(&["", "0", "42", "123"]).into(),
                    _ => r.of(&["", "CQCQCQ", "n0call b", "K1ABC  G"]).into(),
                };
                if v.contains([',', '"']) || r.p(4) {
                    format!("\"{}\"", v.replace('"', "\"\""))
                } else {
                    v
                }
            })
            .collect();
        lines.push(cells.join(","));
        if r.p(5) {
            lines.push("  ".into());
        }
    }
    let nl = if r.p(50) { "\r\n" } else { "\n" };
    let bom = if r.p(10) { "\u{feff}" } else { "" };
    format!("{bom}{}{nl}", lines.join(nl))
}

fn s1p(r: &mut Rng) -> String {
    let mut t = String::from("! invented\n");
    if r.p(85) {
        t += &format!(
            "# {} S {} R 50\r\n",
            r.of(&["HZ", "KHZ", "MHZ", "GHZ", "mhz"]),
            r.of(&["MA", "RI", "DB"])
        );
    }
    if r.p(6) {
        t += "1e300 0.1 0.1\n";
    }
    let points = r.of(&[0usize, 1, 3, 12, 250, 420]);
    for i in 0..points {
        let a = r.n(2000) as f64 / 1000.0 - 1.0;
        let b = r.n(2000) as f64 / 1000.0 - 1.0;
        t += &format!("{} {a} {b}\n", 14.0 + i as f64 * 0.001);
    }
    if r.p(10) {
        t += "x y z\n14.5 0.2\n";
    }
    t
}

fn rig_body(r: &mut Rng) -> Value {
    let mut profile = Map::new();
    match r.n(4) {
        0 => {
            profile.insert("banks".into(), json!("A-C"));
            profile.insert("bankSize".into(), json!(r.of(&[5, 20, 99])));
            profile.insert("nameLen".into(), json!(r.of(&[0, 6, 16])));
        }
        1 => {
            profile.insert("banks".into(), json!("1-3"));
            profile.insert("bankSize".into(), json!(10));
            profile.insert("numberFrom".into(), json!(0));
            profile.insert("bankInLabel".into(), json!(false));
        }
        2 => {
            profile.insert("tx".into(), json!("144-148"));
            profile.insert("ctcss".into(), json!(false));
            profile.insert("dcs".into(), json!(false));
            profile.insert("split".into(), json!(false));
            profile.insert("tones".into(), json!([]));
        }
        _ => {
            profile.insert("tones".into(), json!([100.0, 88.5]));
            profile.insert("maxOffsetMhz".into(), json!(1));
            profile.insert("memModes".into(), json!(["FM", "AM"]));
        }
    }
    json!({
        "name": format!("{} {}", words(r), r.n(1000)), "model": r.of(&["Mock HT", "Example 7100", "IC-X"]),
        "kind": r.of(&["transceiver", "transceiver", "receiver"]), "channels": r.of(&[json!(null), json!(8), json!(30), json!(500)]),
        "coverage": r.of(&["", "100-500", "0.03-199.999, 400-470"]), "modes": r.of(&[json!([]), json!(["FM"]), json!(["FM", "SSB", "CW"])]),
        "profile": profile, "maxPower": r.of(&[json!(null), json!(5), json!(100)]),
    })
}

/// A path id: mostly one that exists, sometimes one that does not.
fn some(r: &mut Rng, ids: &[i64]) -> i64 {
    match r.one(ids) {
        Some(id) if !r.p(3) => id,
        _ => r.of(&[0, 999_999]),
    }
}

fn operation(p: &Pair, r: &mut Rng) -> Step {
    let rigs = p.ids("SELECT id FROM rigs_rigs ORDER BY id");
    let mems = p.ids("SELECT id FROM rigs_memories ORDER BY id");
    let banks = p.ids("SELECT id FROM rigs_vbanks ORDER BY id");
    let antennas = p.ids("SELECT id FROM rigs_antennas ORDER BY id");
    let sweeps = p.ids("SELECT id FROM rigs_sweeps ORDER BY id");
    let slot_mems = p.ids("SELECT memory_id FROM rigs_memory_slots ORDER BY rig_id, channel");
    let slot_rigs = p.ids("SELECT rig_id FROM rigs_memory_slots ORDER BY rig_id, channel");
    let slot = |r: &mut Rng| -> (i64, i64) {
        if slot_mems.is_empty() || r.p(8) {
            (some(r, &mems), some(r, &rigs))
        } else {
            let i = r.n(slot_mems.len());
            (slot_mems[i], slot_rigs[i])
        }
    };
    let grow = if mems.len() > 130 { 0 } else { 1 };
    match r.n(100) {
        0..=13 if grow == 1 => send("POST", "/api/rigs/memories", &memory_body(r, true)),
        0..=25 => send(
            "PUT",
            format!("/api/rigs/memories/{}", some(r, &mems)),
            &memory_body(r, false),
        ),
        26..=29 => raw(
            "DELETE",
            format!("/api/rigs/memories/{}", some(r, &mems)),
            None,
            "",
        ),
        30..=41 => {
            let mut b = Map::new();
            field(r, &mut b, "rig", 96, |r| json!(some(r, &rigs)));
            field(r, &mut b, "channel", 40, channel);
            field(r, &mut b, "name", 20, |r| {
                r.of(&[
                    json!(""),
                    json!("AB"),
                    json!("Ünï日本"),
                    json!("much too long a channel name here"),
                    json!("one"),
                    json!(7),
                    json!(null),
                ])
            });
            field(r, &mut b, "settings", 25, settings);
            send(
                "POST",
                format!("/api/rigs/memories/{}/radios", some(r, &mems)),
                &Value::Object(b),
            )
        }
        42..=49 => {
            let mut b = Map::new();
            let rig = some(r, &rigs);
            b.insert("rig".into(), json!(rig));
            let theirs = p.texts(&format!(
                "SELECT name FROM rigs_vbanks WHERE rig_id = {rig} ORDER BY first_ch"
            ));
            let name = match r.one(&theirs) {
                Some(n) if !r.p(10) => {
                    if r.p(20) {
                        n.to_uppercase()
                    } else {
                        n
                    }
                }
                _ => r.of(&["Nope", "simplex", ""]).to_string(),
            };
            b.insert("vbank".into(), json!(name));
            field(r, &mut b, "makeRoom", 50, |r| json!(r.p(85)));
            field(r, &mut b, "name", 10, |r| json!(words(r)));
            field(r, &mut b, "settings", 10, settings);
            send(
                "POST",
                format!("/api/rigs/memories/{}/radios", some(r, &mems)),
                &Value::Object(b),
            )
        }
        50..=56 => {
            let (m, rig) = slot(r);
            let mut b = Map::new();
            field(r, &mut b, "channel", 60, channel);
            field(r, &mut b, "name", 30, |r| {
                json!(r.of(&["", "AB", "Zoë", "seventeen chars!!", "ONE"]))
            });
            field(r, &mut b, "settings", 30, settings);
            send(
                "PUT",
                format!("/api/rigs/memories/{m}/radios/{rig}"),
                &Value::Object(b),
            )
        }
        57..=59 => {
            let (m, rig) = slot(r);
            raw(
                "DELETE",
                format!("/api/rigs/memories/{m}/radios/{rig}"),
                None,
                "",
            )
        }
        60..=65 => {
            let mut b = Map::new();
            field(r, &mut b, "state", 92, |r| {
                json!(r.of(&["", "rx", "txrx", "TXRX", "heard"]))
            });
            field(r, &mut b, "rig", 60, |r| {
                let rig = some(r, &rigs);
                r.of(&[json!(rig), json!(null), json!("")])
            });
            send(
                "PUT",
                format!("/api/rigs/memories/{}/verified", some(r, &mems)),
                &Value::Object(b),
            )
        }
        66..=68 => {
            let groups = p.texts("SELECT DISTINCT grp FROM rigs_memories ORDER BY grp");
            let mut b = Map::new();
            field(r, &mut b, "rig", 95, |r| json!(some(r, &rigs)));
            field(r, &mut b, "group", 95, |r| {
                json!(r.one(&groups).unwrap_or_default())
            });
            send("POST", "/api/rigs/memories/plan", &Value::Object(b))
        }
        69..=72 => {
            let mut q = vec![];
            if r.p(60) {
                let rig = some(r, &rigs).to_string();
                let odd = r.of(&["abc", "-1", "0", "", "Infinity"]).to_string();
                q.push(format!("rig={}", if r.p(10) { odd } else { rig }));
            }
            if r.p(30) {
                q.push(
                    r.of(&["group=Imported", "group=Zo%C3%AB+new", "group="])
                        .to_string(),
                );
            }
            let path = format!("/api/rigs/memories/import?{}", q.join("&"));
            let text = csv(r);
            if grow == 0 {
                raw("POST", path, Some("text/csv"), "Location,Name,Frequency\n")
            } else if r.p(20) {
                send("POST", path, &json!({ "csv": text }))
            } else {
                raw("POST", path, Some("text/csv"), &text)
            }
        }
        73..=78 => {
            let mut b = Map::new();
            field(r, &mut b, "name", 92, |r| {
                json!(r.of(&[
                    "Simplex",
                    "New",
                    "new",
                    "  Spaced   out  ",
                    "Zoë",
                    "日本",
                    "B-bank",
                    "Repeaters 2 m"
                ]))
            });
            field(r, &mut b, "first", 92, label_or_number);
            field(r, &mut b, "last", 92, label_or_number);
            if r.p(50) {
                // a run past what the plan uses, so banks get made
                let first = 40 + r.n(400);
                b.insert("first".into(), json!(first));
                b.insert("last".into(), json!(first + r.n(8)));
                b.insert("name".into(), json!(format!("Bank {}", r.n(500))));
            }
            send(
                "POST",
                format!("/api/rigs/{}/vbanks", some(r, &rigs)),
                &Value::Object(b),
            )
        }
        79..=81 => {
            let mut b = Map::new();
            field(r, &mut b, "name", 50, |r| {
                json!(r.of(&["Renamed", "simplex", "Air", "Zoë"]))
            });
            field(r, &mut b, "first", 30, label_or_number);
            field(r, &mut b, "last", 40, label_or_number);
            send(
                "PUT",
                format!("/api/rigs/vbanks/{}", some(r, &banks)),
                &Value::Object(b),
            )
        }
        82 => raw(
            "DELETE",
            format!("/api/rigs/vbanks/{}", some(r, &banks)),
            None,
            "",
        ),
        83..=86 => {
            let bank = some(r, &banks);
            let mut ids = p.ids(&format!(
                "SELECT s.memory_id FROM rigs_memory_slots s JOIN rigs_vbanks v ON v.rig_id = s.rig_id AND s.channel BETWEEN v.first_ch AND v.last_ch WHERE v.id = {bank} ORDER BY s.channel"
            ));
            for i in (1..ids.len()).rev() {
                let j = r.n(i + 1);
                ids.swap(i, j);
            }
            let mut list: Vec<Value> = ids.iter().map(|i| json!(i)).collect();
            if r.p(8) {
                list.push(json!(some(r, &mems)));
            }
            let b = if r.p(4) {
                json!({"ids": junk(r)})
            } else {
                json!({ "ids": list })
            };
            send("POST", format!("/api/rigs/vbanks/{bank}/order"), &b)
        }
        87 => {
            let rig = some(r, &rigs);
            if r.p(50) {
                for b in p.ids(&format!("SELECT id FROM rigs_vbanks WHERE rig_id = {rig}")) {
                    if r.p(5) {
                        return raw("DELETE", format!("/api/rigs/vbanks/{b}"), None, "");
                    }
                }
            }
            raw("POST", format!("/api/rigs/{rig}/vbanks/seed"), None, "")
        }
        88..=91 => {
            let mut b = Map::new();
            field(r, &mut b, "spare", 50, |r| {
                r.of(&[
                    json!(0),
                    json!(1),
                    json!(2),
                    json!(3.7),
                    json!(null),
                    json!("4"),
                    json!(51),
                    json!(-0.5),
                    json!(30),
                ])
            });
            field(r, &mut b, "apply", 60, |r| {
                r.of(&[json!(true), json!(true), json!(false), json!("true")])
            });
            send(
                "POST",
                format!("/api/rigs/{}/vbanks/layout", some(r, &rigs)),
                &Value::Object(b),
            )
        }
        92..=93 => {
            let mut b = Map::new();
            field(r, &mut b, "name", 80, |r| json!(words(r)));
            field(r, &mut b, "type", 40, |r| json!(words(r)));
            field(r, &mut b, "bands", 40, |r| {
                r.of(&[
                    json!(["20m", " 40m ", "20m", null, 5]),
                    json!("10m;6m, 6m"),
                    json!(""),
                    json!(null),
                    json!(7),
                ])
            });
            field(r, &mut b, "status", 40, |r| {
                json!(r.of(&["up", " Stored ", "planned", "retired", "", "gone"]))
            });
            field(r, &mut b, "notes", 30, |r| json!(words(r)));
            field(r, &mut b, "sort", 20, |r| {
                r.of(&[
                    json!(3),
                    json!(-2.7),
                    json!("9"),
                    json!(null),
                    json!("x"),
                    json!(1e16),
                    json!(-2e9),
                ])
            });
            match r.n(5) {
                0 | 1 => send("POST", "/api/rigs/antennas", &Value::Object(b)),
                2 if antennas.len() > 3 => raw(
                    "DELETE",
                    format!("/api/rigs/antennas/{}", some(r, &antennas)),
                    None,
                    "",
                ),
                _ => send(
                    "PUT",
                    format!("/api/rigs/antennas/{}", some(r, &antennas)),
                    &Value::Object(b),
                ),
            }
        }
        94..=95 => {
            if sweeps.len() > 6 || r.p(20) {
                return raw(
                    "DELETE",
                    format!("/api/rigs/sweeps/{}", some(r, &sweeps)),
                    None,
                    "",
                );
            }
            let mut q = vec![];
            if r.p(40) {
                q.push(r.of(&["name=a.s1p", "name=%E6%97%A5.s1p"]).to_string());
            }
            if r.p(30) {
                q.push(r.of(&["label=roof+now", "label=%20"]).to_string());
            }
            if r.p(40) {
                q.push(
                    r.of(&[
                        "taken=2025-03-09",
                        "taken=2025-03-09T23:30:00-02:00",
                        "taken=2025-01-01T00:15:00%2B03:00",
                        "taken=yesterday",
                        "taken=2025-12-31T23:59:59.999Z",
                    ])
                    .to_string(),
                );
            }
            let path = format!(
                "/api/rigs/antennas/{}/sweeps?{}",
                some(r, &antennas),
                q.join("&")
            );
            let text = s1p(r);
            if r.p(20) {
                send("POST", path, &json!({ "s1p": text }))
            } else {
                raw("POST", path, Some("text/plain"), &text)
            }
        }
        // the inventory: the TypeScript server's, so the radios keep changing under the library
        96..=97 => {
            let mut s = match r.n(4) {
                0 if rigs.len() > 4 => {
                    raw("DELETE", format!("/api/rigs/{}", some(r, &rigs)), None, "")
                }
                1 | 2 => send("PUT", format!("/api/rigs/{}", some(r, &rigs)), &rig_body(r)),
                _ if rigs.len() < 9 => send("POST", "/api/rigs", &rig_body(r)),
                _ => send("PUT", format!("/api/rigs/{}", some(r, &rigs)), &rig_body(r)),
            };
            s.forward = true;
            s
        }
        // bodies that are not what they should be
        _ => {
            let (verified, radios, layout) = (some(r, &mems), some(r, &mems), some(r, &rigs));
            let path = r.of(&[
                "/api/rigs/memories".to_string(),
                format!("/api/rigs/memories/{verified}/verified"),
                format!("/api/rigs/memories/{radios}/radios"),
                format!("/api/rigs/{layout}/vbanks/layout"),
                "/api/rigs/antennas".to_string(),
                "/api/rigs/memories/plan".to_string(),
            ]);
            let method = if path.ends_with("verified") {
                "PUT"
            } else {
                "POST"
            };
            let (ct, body) = r.of(&[
                (Some("application/json"), "{"),
                (Some("application/json"), ""),
                (Some("application/json"), "null"),
                (Some("application/json"), "[1]"),
                (Some("application/json"), "\"{\\\"rig\\\":1}\""),
                (Some("application/json; charset=utf-8"), "7"),
                (Some("text/plain"), "{\"state\":\"rx\",\"rig\":1}"),
                (Some("text/plain"), "not json"),
                (None, ""),
                (None, "[]"),
                // read by JavaScript, not by serde or not by this port: handed back
                (Some("application/json"), "{\"freq\":1e400}"),
                (
                    Some("application/json"),
                    "{\"name\":\"\\ud800\",\"freq\":146.5}",
                ),
                (Some("application/json"), "{\"name\":{\"toString\":1}}"),
                (
                    Some("application/json"),
                    "{\"name\":\"a\\u0000b\",\"freq\":146.5}",
                ),
            ]);
            let mut s = raw(method, path, ct, body);
            s.forward = ["1e400", "ud800", "toString", "u0000"]
                .iter()
                .any(|k| body.contains(k));
            s
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn radio_routes_match_the_typescript_server() {
    if skip() {
        return;
    }
    let ops: usize = std::env::var("W1GIV_RIGS_OPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2600);
    let seed: u64 = std::env::var("W1GIV_RIGS_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let mut p = pair(&[]).await;
    let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut reads = p.reads(0, &mut r).await;
    let mut tally: BTreeMap<(u16, bool), usize> = BTreeMap::new();
    let mut kinds: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for n in 1..=ops {
        let s = operation(&p, &mut r);
        let status = p.step(n, &s).await;
        if status == 500 {
            let again = ask(&p.client, p.a_port, &get("/api/rigs")).await;
            eprintln!(
                "500 at {n}: {} {} {:?} (rigs read: {})",
                s.method,
                s.path,
                s.body
                    .as_ref()
                    .map(|b| String::from_utf8_lossy(b).into_owned()),
                again.0
            );
            p.forwarded();
        }
        *tally.entry((status, s.forward)).or_default() += 1;
        let shape = s
            .path
            .split('?')
            .next()
            .unwrap()
            .split('/')
            .map(|x| if x.parse::<i64>().is_ok() { ":id" } else { x })
            .collect::<Vec<_>>()
            .join("/");
        let k = kinds.entry(format!("{} {shape}", s.method)).or_default();
        k.0 += 1;
        k.1 += usize::from(status == 200);
        if n % 100 == 0 {
            reads += p.reads(n, &mut r).await;
        }
    }
    reads += p.reads(ops + 1, &mut r).await;
    eprintln!("seed {seed}: {ops} write requests and {reads} reads alike");
    eprintln!("(status, handed back) -> requests: {tally:?}");
    eprintln!(
        "{} CSV and .s1p answers the same byte for byte (all tests of this file so far)",
        TEXT_FILES.load(Ordering::Relaxed)
    );
    for (k, (all, ok)) in &kinds {
        eprintln!("{ok:5} of {all:5} answered 200: {k}");
    }
    let ok: usize = tally
        .iter()
        .filter(|((s, f), _)| *s == 200 && !f)
        .map(|x| *x.1)
        .sum();
    assert!(ok > ops / 3, "too few operations succeed to prove anything");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_home_setting_and_an_unmigrated_log() {
    if skip() {
        return;
    }
    // distances from the setting rather than the station's grid
    let mut p = pair(&[("W1GIV_HOME_LATLON", "40.25, -104.75")]).await;
    let mut r = Rng(5);
    p.reads(0, &mut r).await;
    // a log the TypeScript server has not added its later columns to is left to it
    for c in [&p.a, &p.b] {
        c.execute_batch("ALTER TABLE rigs_memories DROP COLUMN site")
            .unwrap();
    }
    let mut s = get("/api/rigs/antennas");
    s.forward = true;
    p.step(1, &s).await;
    let mut s = send("POST", "/api/rigs/antennas", &json!({"name": "New"}));
    s.forward = true;
    p.step(2, &s).await;
}

/// The corners a random run may miss: a full bank making room, a layout that takes entries out, a CHIRP import for a
/// rig that is not there (the TypeScript keeps the rows it had written), numbers node cannot hold.
#[tokio::test(flavor = "multi_thread")]
async fn the_corners() {
    if skip() {
        return;
    }
    let mut p = pair(&[]).await;
    let mut n = 0;
    // Tiny has 12 channels: one bank of 4
    let mut steps = vec![send(
        "POST",
        "/api/rigs/4/vbanks",
        &json!({"name": "Full", "first": 4, "last": 7}),
    )];
    for m in [27, 28, 29, 30, 31] {
        steps.push(send(
            "POST",
            format!("/api/rigs/memories/{m}/radios"),
            &json!({"rig": 4, "vbank": "full"}),
        ));
    }
    steps.extend([
        send(
            "PUT",
            "/api/rigs/memories/28/verified",
            &json!({"state": "rx", "rig": 4}),
        ),
        get("/api/rigs/memories/31/vbanks?name=FULL"),
        send(
            "POST",
            "/api/rigs/memories/31/radios",
            &json!({"rig": 4, "vbank": "Full", "makeRoom": true}),
        ),
        send(
            "POST",
            "/api/rigs/memories/31/radios",
            &json!({"rig": 4, "vbank": "Full", "makeRoom": true}),
        ),
        // refused after making room: the one taken out comes back
        send(
            "POST",
            "/api/rigs/memories/32/radios",
            &json!({"rig": 4, "vbank": "Full", "makeRoom": true, "name": "much too long for it"}),
        ),
        get("/api/rigs/vbanks?rig=4"),
        send("POST", "/api/rigs/4/vbanks/layout", &json!({})),
        send(
            "POST",
            "/api/rigs/4/vbanks/layout",
            &json!({"spare": 12, "apply": true}),
        ),
    ]);
    // the loose channel outside the bank has to go before a layout works
    steps.push(raw("DELETE", "/api/rigs/memories/1/radios/4", None, ""));
    steps.extend([
        send("POST", "/api/rigs/4/vbanks", &json!({"name": "Second", "first": 8, "last": 12})),
        send("POST", "/api/rigs/memories/33/radios", &json!({"rig": 4, "vbank": "Second"})),
        send("POST", "/api/rigs/4/vbanks/layout", &json!({"spare": 5, "apply": false})),
        send("POST", "/api/rigs/4/vbanks/layout", &json!({"spare": 5, "apply": true})),
        get("/api/rigs/memories"),
        send("POST", "/api/rigs/4/vbanks/layout", &json!({"spare": 50, "apply": true})),
        raw("POST", "/api/rigs/memories/import?rig=999", Some("text/csv"), "Location,Name,Frequency\n1,Kept Anyway,146.52\n"),
        raw("POST", "/api/rigs/memories/import", Some("text/csv"), "Location,Name,Frequency,Duplex,Offset\n1,No Offset,146.55,-,\n2,Bad Offset,146.58,+,oops\n3,After,146.61,,\n"),
        get("/api/rigs/memories"),
    ]);
    for s in &steps {
        n += 1;
        p.step(n, s).await;
    }
    // what is refused at the door, natively
    let slot = |v: Value| send("POST", "/api/rigs/memories/2/radios", &v);
    for s in [
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "Big", "freq": 1e16}),
        ),
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "Big", "freq": 1e19}),
        ),
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "Edge", "freq": 300e9}),
        ),
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "Far", "freq": 146.52, "offset": -1e16}),
        ),
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "Far", "freq": 146.52, "duplex": "split", "txFreq": 1e19}),
        ),
        send("PUT", "/api/rigs/memories/2", &json!({"freq": 301e9})),
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": 5, "freq": 146.52}),
        ),
        send("PUT", "/api/rigs/memories/2", &json!({"name": ["x"]})),
        send("POST", "/api/rigs/antennas", &json!({"name": true})),
        send(
            "POST",
            "/api/rigs/antennas",
            &json!({"name": "Far", "sort": 1e16}),
        ),
        slot(json!({"rig": 5, "name": 5})),
        slot(json!({"rig": 5, "channel": 1e16})),
        send(
            "POST",
            "/api/rigs/5/vbanks",
            &json!({"name": 9, "first": 1, "last": 2}),
        ),
        send(
            "POST",
            "/api/rigs/5/vbanks",
            &json!({"name": "Huge", "first": 1, "last": 1e16}),
        ),
        raw(
            "POST",
            "/api/rigs/antennas/1/sweeps",
            Some("text/plain"),
            "# GHZ S MA R 50\n14 0.4 1\n1e300 0.2 1\n",
        ),
        raw(
            "POST",
            "/api/rigs/memories/import?rig=abc",
            Some("text/csv"),
            "Location,Name,Frequency\n1,Never,146.52\n",
        ),
        raw(
            "POST",
            "/api/rigs/memories/import",
            Some("text/csv"),
            "Location,Name,Frequency,Duplex,Offset\n1,P,146.61,+,oops\n2,Q,10000000000,,\n3,R,162.55,split,1e999\n4,S,146.67,,oops\n",
        ),
        get("/api/rigs/memories"),
    ] {
        n += 1;
        p.step(n, &s).await;
    }
    // a channel name shortened in the middle of a character: the TypeScript server writes the half in its JSON
    let id = {
        let s = send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "Abcde🎉xyz", "freq": 146.52}),
        );
        n += 1;
        p.step(n, &s).await;
        p.ids("SELECT MAX(id) FROM rigs_memories")[0]
    };
    // stored, the half is U+FFFD on both servers
    let s = send(
        "POST",
        format!("/api/rigs/memories/{id}/radios"),
        &json!({"rig": 4}),
    );
    n += 1;
    p.step(n, &s).await;
    n += 1;
    p.step(n, &get("/api/rigs/memories")).await;
    // with no name stored, the short name is made at every read
    for c in [&p.a, &p.b] {
        c.execute(
            "UPDATE rigs_memory_slots SET name = '' WHERE memory_id = ?",
            [id],
        )
        .unwrap();
    }
    let mut s = get("/api/rigs/memories");
    s.forward = true;
    n += 1;
    p.step(n, &s).await;
    for c in [&p.a, &p.b] {
        c.execute("DELETE FROM rigs_memories WHERE id = ?", [id])
            .unwrap();
    }
    // a row an older version let in: the list is the TypeScript server's to read, and reads
    for c in [&p.a, &p.b] {
        c.execute(
            "UPDATE rigs_memories SET freq_hz = 10000000000000000, offset_hz = 10000000000000000 WHERE id = 3",
            [],
        )
        .unwrap();
    }
    for mut s in [
        get("/api/rigs/memories"),
        get("/api/rigs/memories.csv"),
        send("PUT", "/api/rigs/memories/3", &json!({"name": "Still bad"})),
        send(
            "PUT",
            "/api/rigs/memories/3",
            &json!({"freq": 146.55, "offset": 0}),
        ),
    ] {
        s.forward = true;
        n += 1;
        assert_ne!(p.step(n, &s).await, 500, "{}", s.path);
    }
    n += 1;
    assert_eq!(p.step(n, &get("/api/rigs/memories")).await, 200);
}

/// Memory and virtual bank writes through this server all at once, while other connections write the same log: no
/// entry twice, no channel twice, every entry still on the channel its answer named, and 503 (nothing written) while
/// the log is held.
#[tokio::test(flavor = "multi_thread")]
async fn writers_at_once() {
    if skip() {
        return;
    }
    let p = pair(&[("W1GIV_WRITE_BUDGET_MS", "3000")]).await;
    let db = p.log.with_file_name("w1giv.sqlite");
    // rig 1 has banks of 99: an empty one far up the radio
    let made = ask(
        &p.client,
        p.r_port,
        &send(
            "POST",
            "/api/rigs/1/vbanks",
            &json!({"name": "Busy", "first": 298, "last": 396}),
        ),
    )
    .await;
    assert_eq!(made.0, 200, "{}", String::from_utf8_lossy(&made.2));

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let other = {
        let (db, stop) = (db.clone(), stop.clone());
        std::thread::spawn(move || {
            let c = Connection::open(db).unwrap();
            c.busy_timeout(std::time::Duration::from_secs(20)).unwrap();
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                c.execute_batch("BEGIN IMMEDIATE").unwrap();
                c.execute(
                    "INSERT INTO rigs_memories (name, freq_hz, created_at, updated_at) VALUES (?, 146520000, 'x', 'x')",
                    [format!("other {n}")],
                )
                .unwrap();
                std::thread::sleep(std::time::Duration::from_millis(15));
                c.execute_batch("COMMIT").unwrap();
                n += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            n
        })
    };
    // each job: a new entry through `port`, then that entry at the end of the bank
    let job = |port: u16, name: String| {
        let client = p.client.clone();
        async move {
            let s = send(
                "POST",
                "/api/rigs/memories",
                &json!({"name": name, "freq": 146.52}),
            );
            let a = ask(&client, port, &s).await;
            if a.0 != 200 {
                return (name, a.0, None);
            }
            let id = serde_json::from_slice::<Value>(&a.2).unwrap()["id"]
                .as_i64()
                .unwrap();
            let s = send(
                "POST",
                format!("/api/rigs/memories/{id}/radios"),
                &json!({"rig": 1, "vbank": "Busy"}),
            );
            let b = ask(&client, port, &s).await;
            (
                name,
                a.0,
                Some((id, b.0, String::from_utf8_lossy(&b.2).into_owned())),
            )
        }
    };
    let mut set = tokio::task::JoinSet::new();
    for i in 0..60 {
        set.spawn(job(p.r_port, format!("rust {i}")));
    }
    // the TypeScript server writing at the same time, as it does behind this one
    for i in 0..20 {
        set.spawn(job(p._c.port, format!("ts {i}")));
    }
    let done = set.join_all().await;
    stop.store(true, Ordering::Relaxed);
    let others = other.join().unwrap();

    let mut tally: BTreeMap<(&str, u16), usize> = BTreeMap::new();
    for d in &done {
        let who = if d.0.starts_with("ts") { "ts" } else { "rust" };
        *tally.entry((who, d.1)).or_default() += 1;
        if let Some(x) = &d.2 {
            *tally.entry((who, x.1)).or_default() += 1;
        }
    }
    eprintln!("writers at once: {others} other writes, (server, status) -> answers {tally:?}");
    assert!(tally.keys().all(|k| k.1 == 200 || k.1 == 503), "{tally:?}");

    let c = Connection::open(&db).unwrap();
    let names = |like: &str| -> Vec<String> {
        c.prepare("SELECT name FROM rigs_memories WHERE name LIKE ? ORDER BY name")
            .unwrap()
            .query_map([like], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(names("other %").len(), others);
    let mut saved: Vec<String> = done
        .iter()
        .filter(|d| d.1 == 200)
        .map(|d| d.0.clone())
        .collect();
    saved.sort();
    let mut stored = names("rust %");
    stored.extend(names("ts %"));
    stored.sort();
    // the TypeScript server can write a row and then find the log busy reading it back, so its 503 may have saved
    assert!(saved.iter().all(|s| stored.contains(s)));
    assert!(
        stored
            .iter()
            .all(|s| s.starts_with("ts") || saved.contains(s))
    );
    let mut twice = stored.clone();
    twice.dedup();
    assert_eq!(twice, stored, "no entry twice");
    let slots: Vec<(i64, i64)> = c
        .prepare("SELECT channel, memory_id FROM rigs_memory_slots WHERE rig_id = 1 AND channel BETWEEN 298 AND 396 ORDER BY channel")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        slots.iter().map(|s| s.0).collect::<Vec<_>>(),
        (298..298 + slots.len() as i64).collect::<Vec<_>>(),
        "no channel twice and no gap"
    );
    // each answer named the channel the entry is still on: a later write never reordered the bank
    for d in &done {
        if let Some((id, 200, body)) = &d.2 {
            let ch = serde_json::from_str::<Value>(body).unwrap()["channel"]
                .as_i64()
                .unwrap();
            assert!(slots.contains(&(ch, *id)), "{} moved from {ch}", d.0);
        } else if let Some((id, _, _)) = &d.2 {
            assert!(
                d.0.starts_with("ts") || !slots.iter().any(|s| s.1 == *id),
                "{}",
                d.0
            );
        }
    }

    // the log held for longer than the write budget: 503, and nothing is written
    let held = Connection::open(&db).unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    let all = || ["rigs_memories", "rigs_memory_slots", "rigs_vbanks"].map(|t| dump(&c, t));
    let before = all();
    let mut set = tokio::task::JoinSet::new();
    for s in [
        send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "late", "freq": 146.52}),
        ),
        send(
            "POST",
            "/api/rigs/memories/1/radios",
            &json!({"rig": 1, "vbank": "Busy"}),
        ),
        send(
            "POST",
            "/api/rigs/1/vbanks",
            &json!({"name": "Late", "first": 400, "last": 401}),
        ),
    ] {
        let (client, port) = (p.client.clone(), p.r_port);
        set.spawn(async move { ask(&client, port, &s).await });
    }
    for a in set.join_all().await {
        assert_eq!(
            (a.0, String::from_utf8_lossy(&a.2).as_ref()),
            (
                503,
                r#"{"error":"the log is in use by another program; try again in a moment"}"#
            )
        );
    }
    held.execute_batch("ROLLBACK").unwrap();
    assert_eq!(before, all());
}

// ── what a review found, and the edges ──────────────────────────────────────────────────────────────────────────

/// Run the same statement on both logs, outside either server.
fn on_both(p: &Pair, sql: &str, args: &[&str]) {
    for c in [&p.a, &p.b] {
        c.execute(sql, rusqlite::params_from_iter(args)).unwrap();
    }
}

fn forwarded(mut s: Step) -> Step {
    s.forward = true;
    s
}

async fn run(p: &mut Pair, n: &mut usize, steps: Vec<Step>) {
    for s in steps {
        *n += 1;
        p.step(*n, &s).await;
    }
}

/// Stored JSON this server cannot read the way JavaScript does: a lone surrogate (a text cut through an emoji), or a
/// character Rust's regular expressions call white space and JavaScript's do not. It is never read as "no limits":
/// the request goes to the TypeScript server.
#[tokio::test(flavor = "multi_thread")]
async fn stored_text_this_server_cannot_read() {
    if skip() {
        return;
    }
    let mut p = pair(&[]).await;
    let mut n = 0;
    let entry = json!({"name": "Long Name Repeater", "freq": 446.0, "offset": -5, "toneMode": "DTCS", "dtcs": 23});
    run(
        &mut p,
        &mut n,
        vec![send("POST", "/api/rigs/memories", &entry)],
    )
    .await;
    let id = p.ids("SELECT MAX(id) FROM rigs_memories")[0];
    run(
        &mut p,
        &mut n,
        vec![send(
            "POST",
            format!("/api/rigs/memories/{id}/radios"),
            &json!({"rig": 2}),
        )],
    )
    .await;
    for profile in [
        r#"{"tx":"144-148","dcs":false,"split":false,"maxOffsetMhz":1,"nameLen":8,"programming":"x\ud83c"}"#,
        "{\"tx\":\"144\u{85}-148\"}",
        "{not json",
        // reads as JSON, not as a profile: a range narrower than 1 Hz
        r#"{"tx":"144-144"}"#,
    ] {
        on_both(
            &p,
            "UPDATE rigs_rigs SET profile = ? WHERE id = 2",
            &[profile],
        );
        let steps = [
            get("/api/rigs/memories.csv?rig=2"),
            get("/api/rigs/memories"),
            get("/api/rigs/vbanks"),
            get("/api/rigs"),
            get("/api/rigs/2"),
            send("POST", "/api/rigs/2/vbanks/layout", &json!({"apply": true})),
            send(
                "PUT",
                format!("/api/rigs/memories/{id}/radios/2"),
                &json!({}),
            ),
        ]
        .map(forwarded);
        run(&mut p, &mut n, steps.to_vec()).await;
    }
    on_both(&p, "UPDATE rigs_rigs SET profile = '{}' WHERE id = 2", &[]);
    on_both(
        &p,
        "UPDATE rigs_rigs SET coverage = ? WHERE id = 2",
        &["100\u{85}-500"],
    );
    run(&mut p, &mut n, vec![forwarded(get("/api/rigs/memories"))]).await;
    on_both(&p, "UPDATE rigs_rigs SET coverage = '' WHERE id = 2", &[]);
    // a slot's settings: a move must keep them
    on_both(
        &p,
        "UPDATE rigs_memory_slots SET settings = ? WHERE rig_id = 2 AND memory_id = 1",
        &[r#"{"note":"y\ud83c","power":"HIGH"}"#],
    );
    run(
        &mut p,
        &mut n,
        vec![
            forwarded(get("/api/rigs/memories")),
            forwarded(send(
                "PUT",
                "/api/rigs/memories/1/radios/2",
                &json!({"channel": 150}),
            )),
            forwarded(get("/api/rigs/memories.csv?rig=2")),
        ],
    )
    .await;
}

/// The same for the other stored JSON a page shows: never shown as nothing.
#[tokio::test(flavor = "multi_thread")]
async fn stored_json_of_other_pages() {
    if skip() {
        return;
    }
    let mut p = pair(&[]).await;
    let mut n = 0;
    let run_summary = r#"{"at":"2026-01-02T03:04:05.000Z","ok":false,"error":"cut \ud83c"}"#;
    for k in ["qrz.last", "clublog.last", "hamqth.last", "wrl.last"] {
        on_both(
            &p,
            "INSERT OR REPLACE INTO state (k, v) VALUES (?, ?)",
            &[k, run_summary],
        );
    }
    let paths = ["/api/qrz", "/api/clublog", "/api/hamqth", "/api/wrl"];
    run(&mut p, &mut n, paths.map(|x| forwarded(get(x))).to_vec()).await;
    on_both(
        &p,
        "INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES ('K1ABC', 'qrz', ?, 1, ?)",
        &[
            "2026-01-02T03:04:05.000Z",
            r#"{"fields":{"state":"CO","grid":"DM79","name":"cut \ud83c"}}"#,
        ],
    );
    // read here as TypeScript reads it
    run(&mut p, &mut n, vec![get("/api/awards")]).await;
}

/// A row only the TypeScript server can read, met by writes that would have succeeded: each is handed back with nothing
/// of it left behind (a commit here would write it twice).
#[tokio::test(flavor = "multi_thread")]
async fn handed_back_after_writing() {
    if skip() {
        return;
    }
    let mut p = pair(&[]).await;
    on_both(
        &p,
        "UPDATE rigs_memories SET freq_hz = 10000000000000000 WHERE id = 30",
        &[],
    );
    let mut n = 0;
    let csv = "Name,Frequency,Location\r\nQ,146.7,300\r\n";
    let steps = vec![
        forwarded(send(
            "POST",
            "/api/rigs/memories",
            &json!({"name": "New", "freq": 146.5}),
        )),
        forwarded(send("PUT", "/api/rigs/memories/2", &json!({"notes": "x"}))),
        forwarded(send(
            "POST",
            "/api/rigs/memories/3/radios",
            &json!({"rig": 2}),
        )),
        forwarded(send(
            "POST",
            "/api/rigs/memories/12/radios",
            &json!({"rig": 4, "channel": 9}),
        )),
        forwarded(send(
            "PUT",
            "/api/rigs/memories/5/verified",
            &json!({"state": "rx"}),
        )),
        forwarded(send(
            "POST",
            "/api/rigs/memories/plan",
            &json!({"rig": 2, "group": "Air"}),
        )),
        forwarded(raw(
            "POST",
            "/api/rigs/memories/import?rig=1",
            Some("text/csv"),
            csv,
        )),
        send("POST", "/api/rigs/1/vbanks/layout", &json!({"apply": true})),
        raw("DELETE", "/api/rigs/memories/7", None, ""),
    ];
    run(&mut p, &mut n, steps).await;
}

/// Band edges, transmit range edges, the largest offset exactly, 8, 5 and 4 m, a layout tie, HEAD.
#[tokio::test(flavor = "multi_thread")]
async fn edges() {
    if skip() {
        return;
    }
    let mut p = pair(&[]).await;
    let mut n = 0;
    let mut csv =
        String::from("Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,DtcsCode,Mode\n");
    let mut i = 0;
    for f in [
        28.0, 29.7, 29.700001, 40.0, 45.0, 50.0, 53.999999, 54.0, 54.000001, 60.0, 69.9, 70.0,
        71.0, 143.999999, 144.0, 147.4, 147.400001, 148.0, 148.000001, 222.0, 225.0, 420.0, 440.0,
        450.0, 450.000001,
    ] {
        for (d, o) in [
            ("", "0"),
            ("+", "0.600000"),
            ("-", "0.600000"),
            ("+", "8.000000"),
            ("+", "8.000001"),
            ("-", "8.000000"),
        ] {
            i += 1;
            csv += &format!("{i},E{i},{f:.6},{d},{o},,,,FM\n");
        }
    }
    let mut steps = vec![raw(
        "POST",
        "/api/rigs/memories/import?rig=2&group=Edge",
        Some("text/csv"),
        &csv,
    )];
    steps.push(raw(
        "POST",
        "/api/rigs/memories/import?rig=1&group=Edge",
        Some("text/csv"),
        &csv.replace(",E", ",F"),
    ));
    for rig in [1, 2] {
        steps.push(get(format!("/api/rigs/memories.csv?rig={rig}")));
    }
    steps.push(get("/api/rigs/memories.csv?group=Edge"));
    steps.push(get("/api/rigs/memories"));
    run(&mut p, &mut n, steps).await;
    let edge = p.ids("SELECT id FROM rigs_memories WHERE grp = 'Edge' AND freq_hz IN (29700000, 54000000, 60000000, 70000000, 148000000, 450000000) AND offset_hz = 0 ORDER BY id");
    let steps = edge
        .iter()
        .map(|id| {
            send(
                "PUT",
                format!("/api/rigs/memories/{id}/verified"),
                &json!({"state": "txrx"}),
            )
        })
        .collect();
    run(&mut p, &mut n, steps).await;
    for path in [
        "/api/rigs",
        "/api/rigs/memories",
        "/api/rigs/memories.csv?rig=1",
        "/api/rigs/vbanks",
        "/api/rigs/999",
        "/api/rigs/sweeps/1.s1p",
    ] {
        let mut s = get(path);
        s.method = "HEAD";
        run(&mut p, &mut n, vec![s]).await;
    }
    // two full banks with as many unverified entries each: which one gives way
    let mut p = pair(&[]).await;
    let mut steps: Vec<Step> = (1..=12)
        .map(|i| {
            send(
                "POST",
                format!("/api/rigs/memories/{i}/radios"),
                &json!({"rig": 4, "channel": i}),
            )
        })
        .collect();
    for (name, first, last) in [("One", 1, 6), ("Two", 7, 12)] {
        steps.push(send(
            "POST",
            "/api/rigs/4/vbanks",
            &json!({"name": name, "first": first, "last": last}),
        ));
    }
    run(&mut p, &mut n, steps).await;
    // 13 channels for 12 entries and a free one in each bank: exactly one gives way, from the later of two equals
    on_both(&p, "UPDATE rigs_rigs SET channels = 13 WHERE id = 4", &[]);
    on_both(&p, "UPDATE rigs_memories SET verified = ''", &[]);
    let lay = send(
        "POST",
        "/api/rigs/4/vbanks/layout",
        &json!({"apply": true, "spare": 1}),
    );
    run(&mut p, &mut n, vec![lay, get("/api/rigs/vbanks?rig=4")]).await;
}

/// Reads while the TypeScript server lays the banks out again and again: every answer is one of the two layouts, never
/// bank ranges from one with channels from the other.
#[tokio::test(flavor = "multi_thread")]
async fn reads_are_one_moment() {
    if skip() {
        return;
    }
    let p = pair(&[]).await;
    let lay = |spare: i64| {
        send(
            "POST",
            "/api/rigs/1/vbanks/layout",
            &json!({"apply": true, "spare": spare}),
        )
    };
    let paths = ["/api/rigs/vbanks?rig=1", "/api/rigs/memories"];
    let mut legal: Vec<std::collections::HashSet<Vec<u8>>> =
        vec![Default::default(), Default::default()];
    for spare in [2, 3] {
        assert_eq!(ask(&p.client, p._c.port, &lay(spare)).await.0, 200);
        for (i, path) in paths.iter().enumerate() {
            legal[i].insert(ask(&p.client, p._c.port, &get(*path)).await.2);
        }
    }
    assert!(legal.iter().all(|l| l.len() == 2));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (client, port, stop) = (p.client.clone(), p._c.port, stop.clone());
        let steps = [lay(2), lay(3)];
        tokio::spawn(async move {
            let mut i = 0;
            while !stop.load(Ordering::Relaxed) {
                ask(&client, port, &steps[i % 2]).await;
                i += 1;
            }
        })
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let (mut n, mut torn) = (0, 0);
    while std::time::Instant::now() < end {
        for (i, path) in paths.iter().enumerate() {
            let a = ask(&p.client, p.r_port, &get(*path)).await;
            n += 1;
            torn += usize::from(a.0 != 200 || !legal[i].contains(&a.2));
        }
    }
    stop.store(true, Ordering::Relaxed);
    writer.await.unwrap();
    eprintln!("reads while the banks were laid out: {torn} torn of {n}");
    assert_eq!(torn, 0);
}

/// The side list asks only whether the library holds anything: `some=1` says that in a few bytes, and the TypeScript
/// server, which answers with everything, says the same thing to it.
#[tokio::test(flavor = "multi_thread")]
async fn whether_there_is_any_memory() {
    if skip() {
        return;
    }
    let mut p = pair(&[]).await;
    let ask_some = get("/api/rigs/memories?some=1");
    let count = async |p: &Pair, port: u16| -> usize {
        let (status, _, body) = ask(&p.client, port, &ask_some).await;
        assert_eq!(status, 200);
        serde_json::from_slice::<Vec<Value>>(&body).unwrap().len()
    };
    for c in [&p.a, &p.b] {
        c.execute_batch("DELETE FROM rigs_memories").unwrap();
    }
    assert_eq!(
        (count(&p, p.a_port).await, count(&p, p.r_port).await),
        (0, 0)
    );
    for (n, name) in ["ONE", "TWO"].into_iter().enumerate() {
        let s = send(
            "POST",
            "/api/rigs/memories",
            &json!({ "name": name, "freq": 146.52 + n as f64, "mode": "FM", "group": "Simplex" }),
        );
        assert!(p.step(n, &s).await < 300);
    }
    assert_eq!(count(&p, p.a_port).await, 2);
    assert_eq!(count(&p, p.r_port).await, 1);
}
