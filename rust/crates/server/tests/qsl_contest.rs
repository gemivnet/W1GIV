//! The contract of the QSL card and contest log routes: the same requests go to the TypeScript server (on one seeded
//! invented log) and to this one (on a copy of it, with a second TypeScript server behind it for what it hands back).
//! Every answer must be alike (status, headers, body), and every table and scan file after each change. A counting relay
//! in front of the second server shows which requests were handed back, so an answer of TypeScript's own can not pass
//! for one of this server's.
//!
//! `cargo test -p w1giv-server --test qsl_contest` needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.
//! `W1GIV_RANDOM_STEPS` and `W1GIV_RANDOM_SEED` size and seed the random run.

#[path = "support/harness.rs"]
mod harness;

use harness::{TOKEN, mask, root, start_ts};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use w1giv_server::{Options, serve};

/// Relays to the second TypeScript server and keeps the request lines that went through.
async fn relay(to: u16) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Default::default();
    let s = seen.clone();
    tokio::spawn(async move {
        loop {
            let (a, _) = l.accept().await.unwrap();
            let b = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
            let s = s.clone();
            tokio::spawn(async move {
                let (mut ar, mut aw) = a.into_split();
                let (mut br, mut bw) = b.into_split();
                tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut br, &mut aw).await;
                });
                let mut buf = vec![0u8; 1 << 16];
                while let Ok(n @ 1..) = ar.read(&mut buf).await {
                    for line in String::from_utf8_lossy(&buf[..n]).split("\r\n") {
                        let verb = ["GET ", "POST ", "PUT ", "DELETE ", "HEAD "]
                            .iter()
                            .find_map(|v| line.find(v));
                        if let Some(at) = verb
                            && line.ends_with(" HTTP/1.1")
                        {
                            s.lock().unwrap().push(line[at..line.len() - 9].to_string());
                        }
                    }
                    if bw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, seen)
}

struct Pair {
    client: reqwest::Client,
    ts: harness::Proc,
    _ts2: harness::Proc,
    _settle: harness::Proc,
    rs: u16,
    rdb: PathBuf,
    seen: Arc<Mutex<Vec<String>>>,
    _work: tempfile::TempDir,
    tsdir: PathBuf,
    rdir: PathBuf,
    gets: AtomicU32,
}

async fn pair(stations: Option<&str>) -> Pair {
    pair_with(stations, &[]).await
}

/// The same, with settings of this server's own.
async fn pair_with(stations: Option<&str>, more: &[(&str, &str)]) -> Pair {
    let work = tempfile::tempdir().unwrap();
    let tsdir = work.path().join("ts");
    let rdir = work.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let yaml = match stations {
        Some(text) => {
            let p = work.path().join("stations.yaml");
            std::fs::write(&p, text).unwrap();
            p
        }
        None => root().join("test/fixtures/stations.yaml"),
    };
    // the seed needs the fixture's profiles; the servers then run on the given ones
    let serve_env: BTreeMap<String, String> = [(
        "W1GIV_STATIONS".to_string(),
        yaml.to_str().unwrap().to_string(),
    )]
    .into();
    let seeded = start_ts(&tsdir, false, &BTreeMap::new());
    let settle = start_ts(&tsdir, true, &serve_env);
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&seeded.db, &rdb).unwrap();
    drop(seeded);
    let ts = start_ts(&tsdir, true, &serve_env);
    let ts2 = start_ts(&rdir, true, &serve_env);
    let (relay_port, seen) = relay(ts2.port).await;
    let mut env: std::collections::HashMap<String, String> = Default::default();
    for (k, v) in [
        ("W1GIV_DATA", rdir.to_str().unwrap().to_string()),
        ("W1GIV_DB", rdb.to_str().unwrap().to_string()),
        ("W1GIV_STATIONS", yaml.to_str().unwrap().to_string()),
        ("W1GIV_APP_ROOT", root().to_str().unwrap().to_string()),
        (
            "W1GIV_CONTESTS_FILE",
            tsdir.join("contests.rss").to_str().unwrap().to_string(),
        ),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z".to_string()),
        ("TZ", "America/Denver".to_string()),
        ("QRZ_LOGBOOKS", "home=0000-0000-0000-0001".to_string()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
    ] {
        env.insert(k.into(), v);
    }
    for (k, v) in more {
        env.insert(k.to_string(), v.to_string());
    }
    let o = Options {
        env,
        ts_url: format!("http://127.0.0.1:{relay_port}"),
        app_root: root(),
    };
    let (addr, _task) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let client = reqwest::Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    Pair {
        client,
        ts,
        _ts2: ts2,
        _settle: settle,
        rs: addr.port(),
        rdb,
        seen,
        _work: work,
        tsdir,
        rdir,
        gets: AtomicU32::new(0),
    }
}

const SKIP: [&str; 7] = [
    "etag",
    "date",
    "connection",
    "keep-alive",
    "content-length",
    "transfer-encoding",
    "x-powered-by",
];

#[derive(Debug, PartialEq)]
struct Answer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum By {
    /// This server answers it.
    Rust,
    /// It is handed back.
    Ts,
    /// Either, as the data decides.
    Either,
}

impl Pair {
    async fn ask(
        &self,
        port: u16,
        method: &str,
        path: &str,
        ct: &str,
        body: Option<&[u8]>,
    ) -> Answer {
        let mut b = self
            .client
            .request(
                method.parse().unwrap(),
                format!("http://127.0.0.1:{port}{path}"),
            )
            .header("X-W1GIV", "1");
        if let Some(body) = body {
            b = b.header("Content-Type", ct).body(body.to_vec());
        }
        let res = b
            .send()
            .await
            .unwrap_or_else(|e| panic!("{method} {path} on {port}: {e}"));
        let status = res.status().as_u16();
        let headers = res
            .headers()
            .iter()
            .filter(|(k, _)| !SKIP.contains(&k.as_str()))
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("?").to_string()))
            .collect();
        let body = res.bytes().await.unwrap().to_vec();
        Answer {
            status,
            headers,
            body,
        }
    }

    /// One request to both; returns TypeScript's status and body, and whether it was handed back.
    async fn both_ct(
        &self,
        by: By,
        method: &str,
        path: &str,
        ct: &str,
        body: Option<&[u8]>,
    ) -> (u16, Value, bool) {
        let said = body.map(|b| String::from_utf8_lossy(&b[..b.len().min(400)]).into_owned());
        let at = format!("{method} {path} {said:?}");
        if std::env::var("W1GIV_TRACE").is_ok() {
            eprintln!("> {at}");
        }
        let before = rows(&self.ts.db);
        let t = self.ask(self.ts.port, method, path, ct, body).await;
        let start = self.seen.lock().unwrap().len();
        let r = self.ask(self.rs, method, path, ct, body).await;
        let went: Vec<String> = self.seen.lock().unwrap()[start..].to_vec();
        let forwarded = went.iter().any(|l| !l.contains(" /api/internal/"));
        assert_eq!(
            t.status,
            r.status,
            "{at}: status; {}\n{}",
            String::from_utf8_lossy(&t.body),
            String::from_utf8_lossy(&r.body)
        );
        assert_eq!(t.headers, r.headers, "{at}: headers");
        let (x, y) = (
            mask(&String::from_utf8_lossy(&t.body)),
            mask(&String::from_utf8_lossy(&r.body)),
        );
        if x != y {
            let i = x
                .bytes()
                .zip(y.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(x.len().min(y.len()));
            let cut = |s: &str| {
                String::from_utf8_lossy(
                    &s.as_bytes()[i.saturating_sub(200)..(i + 200).min(s.len())],
                )
                .into_owned()
            };
            panic!(
                "{at}: body differs at {i}\n TypeScript {}\n Rust       {}",
                cut(&x),
                cut(&y)
            );
        }
        if by != By::Either {
            assert_eq!(forwarded, by == By::Ts, "{at}: handed back {went:?}");
        }
        if method != "GET" || self.gets.fetch_add(1, Ordering::Relaxed).is_multiple_of(16) {
            same_tables(&self.ts.db, &self.rdb, &at);
            assert_eq!(files(&self.tsdir), files(&self.rdir), "{at}: scan files");
        }
        // the uploads are started when a QSO was added (the TypeScript server's kickUploads)
        if !forwarded
            && method != "GET"
            && (path.starts_with("/api/contest/") || path.starts_with("/api/qsl/"))
        {
            let added = rows(&self.ts.db) > before
                && method == "POST"
                && path.ends_with("/qsos")
                && t.status == 200;
            let kicked = went
                .iter()
                .any(|l| l.starts_with("POST /api/internal/kick-uploads"));
            assert_eq!(kicked, added, "{at}: kick {went:?}");
        }
        let v = serde_json::from_slice(&t.body).unwrap_or(Value::Null);
        (t.status, v, forwarded)
    }

    async fn get(&self, by: By, path: &str) -> (u16, Value) {
        let x = self.both_ct(by, "GET", path, "", None).await;
        (x.0, x.1)
    }
    async fn send(&self, by: By, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let text = body.to_string();
        let x = self
            .both_ct(by, method, path, "application/json", Some(text.as_bytes()))
            .await;
        (x.0, x.1)
    }
    async fn del(&self, by: By, path: &str) -> (u16, Value) {
        let x = self.both_ct(by, "DELETE", path, "", None).await;
        (x.0, x.1)
    }
    /// The same change to both logs, behind the servers' backs.
    fn sql(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) {
        for db in [&self.ts.db, &self.rdb] {
            let c = Connection::open(db).unwrap();
            c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
            c.execute(sql, args).unwrap();
        }
    }
    fn ids(&self, sql: &str) -> Vec<i64> {
        let c = Connection::open(&self.ts.db).unwrap();
        let mut st = c.prepare(sql).unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

fn rows(db: &Path) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
        .unwrap()
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    if let Ok(d) = std::fs::read_dir(dir.join("qsl-scans")) {
        for e in d.flatten() {
            out.insert(
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            );
        }
    }
    out
}

/// Every row of every table. (The shared `compare_dbs` compiles its patterns for each cell: too slow for this many.)
fn same_tables(a: &Path, b: &Path, at: &str) {
    static NOW: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d{3})?Z").unwrap()
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let dump = |p: &Path| -> Vec<(String, Vec<String>)> {
        let c = Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        let names: Vec<String> = c
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts%' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        names
            .into_iter()
            .map(|t| {
                let mut st = c
                    .prepare(&format!("SELECT * FROM \"{t}\" ORDER BY 1"))
                    .unwrap();
                let n = st.column_count();
                let mut q = st.query([]).unwrap();
                let mut out = vec![];
                while let Some(r) = q.next().unwrap() {
                    let row: Vec<String> = (0..n)
                        .map(|i| match r.get_ref(i).unwrap() {
                            rusqlite::types::ValueRef::Text(x) => {
                                let x = String::from_utf8_lossy(x);
                                NOW.replace_all(&x, |m: &regex::Captures| {
                                    match w1giv_core::adif::iso_ms(&m[0]) {
                                        Some(t) if (t - now).abs() < 600_000 => "<now>".to_string(),
                                        _ => m[0].to_string(),
                                    }
                                })
                                .into_owned()
                            }
                            v => format!("{v:?}"),
                        })
                        .collect();
                    out.push(row.join("|"));
                }
                (t, out)
            })
            .collect()
    };
    for ((t, x), (_, y)) in dump(a).into_iter().zip(dump(b)) {
        if x != y {
            let i = (0..x.len().max(y.len()))
                .find(|i| x.get(*i) != y.get(*i))
                .unwrap();
            panic!(
                "{at}: table {t} row {i}\n TypeScript {:?}\n Rust       {:?}",
                x.get(i),
                y.get(i)
            );
        }
    }
}

struct Rand(u64);
impl Rand {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, a: &'a [T]) -> &'a T {
        &a[self.below(a.len())]
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

const DEFS: [&str; 20] = [
    "ARRL-FD",
    "WFD",
    "ARRL-SS",
    "ARRL-10",
    "ARRL-DX",
    "CQ-WW-RTTY",
    "CQ-WW",
    "CQ-WPX",
    "NAQP",
    "ARRL-VHF",
    "CQ-VHF",
    "QSO-PARTY",
    "IARU-HF",
    "CWT",
    "ARRL-160",
    "ARRL-RTTY",
    "ARRL-DIGI",
    "CQ-160",
    "STEW-PERRY",
    "GENERIC",
];
const CALLS: [&str; 34] = [
    "K1ABC",
    "W2XYZ",
    "N0CALL",
    "W6ZZZ/4",
    "K5AB/P",
    "K9ZZ/MM",
    "KL7ABC",
    "KH6ABC",
    "VE3ABC",
    "VE7XYZ",
    "VO1AA",
    "VO2AA",
    "VY0AA",
    "XE1ABC",
    "G4ABC",
    "DL1ABC",
    "JA1ABC",
    "VK9LA",
    "UA9ABC",
    "F5ABC",
    "4X1AB",
    "VP2E/W1AB",
    "W1AB/VP2E",
    "KP4AA",
    "KG4AB",
    "KG4ABC",
    "PY2ABC",
    "ZL1AB",
    "DL/K1ABC",
    "K1ABC/QRP",
    "9A1A",
    "IT9ABC",
    "Q0QQ",
    "VE9/W3XX",
];
const VALUES: [&str; 62] = [
    "", "CO", "MA", "CT", "AK", "HI", "DC", "ON", "BC", "NWT", "NF", "VO2", "LAB", "PEI", "NT",
    "PQ", "GTA", "TER", "EMA", "LAX", "DX", "MX", "JAL", "DF", "CMX", "1", "2", "3", "001", "42",
    "99", "0", "4", "5", "8", "14", "28", "40", "41", "90", "91", "ITU2", "R3", "REGION 1", "ARRL",
    "R1", "AC", "1D", "3A", "1H", "2O", "DM79", "DM79wa", "FN42aa", "JO62", "ZZ99", "Q", "A", "75",
    "100W", "Pat", "Adams",
];
const BANDS: [&str; 14] = [
    "160M", "80M", "40M", "20M", "15M", "10M", "6M", "2M", "1.25M", "70CM", "23CM", "13CM", "60M",
    "17M",
];
const MODES: [&str; 13] = [
    "CW", "SSB", "USB", "LSB", "FM", "AM", "RTTY", "FT8", "FT4", "PSK31", "JS8", "MFSK", "DIGI",
];
const KEYS: [&str; 13] = [
    "rst", "nr", "prec", "check", "section", "class", "loc", "power", "zone", "grid", "name",
    "member", "county",
];

fn exchange(r: &mut Rand) -> Value {
    let mut m = serde_json::Map::new();
    for k in KEYS {
        if !r.chance(75) {
            continue;
        }
        let v = match k {
            "class" => r.pick(&["1D", "3A", "1H", "2O", "12F", "X"]).to_string(),
            "section" => r
                .pick(&["CO", "EMA", "ON", "NT", "pq", "DX", "ZZ", " co "])
                .to_string(),
            "zone" => r
                .pick(&[
                    "", "4", "05", "14", "28", "40", "41", "90", "AC", "DARC", "x1",
                ])
                .to_string(),
            "grid" => r
                .pick(&[
                    "DM79", "DM79wa", "fn42", "JO62aa", "PM95", "QF22", "AA00", "RR99", "bad", "",
                ])
                .to_string(),
            "county" => r
                .pick(&["Adams", "OH,Allen", "CO, Denver ", "ALL", ""])
                .to_string(),
            _ => r.pick(&VALUES).to_string(),
        };
        m.insert(
            k.into(),
            if r.chance(3) {
                json!(r.below(100))
            } else {
                json!(v)
            },
        );
    }
    Value::Object(m)
}

fn qso_body(r: &mut Rand, day: &str) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(
        "call".into(),
        json!(if r.chance(2) { "AB" } else { r.pick(&CALLS) }),
    );
    let band = *r.pick(&BANDS);
    if r.chance(85) {
        m.insert("band".into(), json!(band));
    }
    if r.chance(40) {
        let f = *r.pick(&[
            1825.0, 3525.5, 7030.0, 14025.0, 21025.0, 28025.5, 28400.0, 50125.0, 144200.0,
            446000.0, 99.0,
        ]);
        m.insert(
            "freq".into(),
            if r.chance(20) {
                json!(f.to_string())
            } else {
                json!(f)
            },
        );
    }
    if r.chance(92) {
        m.insert("mode".into(), json!(r.pick(&MODES)));
    }
    if r.chance(85) {
        let ts = format!(
            "{day}T{:02}:{:02}:{:02}Z",
            r.below(19),
            r.below(60),
            r.below(60)
        );
        m.insert("ts".into(), json!(ts));
    }
    if r.chance(95) {
        m.insert("rcvd".into(), exchange(r));
    }
    if r.chance(25) {
        m.insert("sent".into(), exchange(r));
    }
    if r.chance(75) {
        m.insert("force".into(), json!(true));
    }
    Value::Object(m)
}

fn env_n(k: &str, d: u64) -> u64 {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(d)
}

fn skipped() -> bool {
    let skip = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if skip {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the QSL and contest contract test did NOT run");
    }
    skip
}

#[tokio::test(flavor = "multi_thread")]
async fn contest_reads_and_scores_like_typescript() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    p.get(By::Rust, "/api/contest/defs").await;
    p.get(By::Rust, "/api/contest/suggest").await;
    p.get(By::Rust, "/api/contest/sessions").await;
    for t in [
        "",
        "ARRL Field Day",
        "Winter Field Day",
        "ARRL November Sweepstakes, SSB",
        "ARRL Sweepstakes Contest, CW",
        "ARRL 10-Meter Contest",
        "ARRL Inter. DX Contest, CW",
        "ARRL International DX Contest, SSB",
        "ARRL Inter. Digital Contest",
        "ARRL International Digital",
        "CQ WW RTTY DX Contest",
        "CQ Worldwide DX Contest, RTTY",
        "CQ World-Wide RTTY WPX",
        "CQ WW DX Contest, CW",
        "CQ World Wide VHF Contest",
        "CQ WW VHF",
        "CQ WW WPX Contest, SSB",
        "CQ WPX RTTY Contest",
        "North American QSO Party, CW",
        "NAQP RTTY",
        "ARRL June VHF Contest",
        "Ohio QSO Party",
        "IARU HF World Championship",
        "CWops Test (CWT)",
        "ARRL 160-Meter Contest",
        "ARRL RTTY Roundup",
        "CQ 160-Meter Contest, CW",
        "CQ 160 Meter, SSB",
        "Stew Perry Topband Challenge",
        "Phone Sprint",
        "Digital/FT8 and FT4 Test",
        "cq wwx",
        "CQ WWDX",
        "  CQ WW DX  ",
    ] {
        let q: String = t.bytes().map(|b| format!("%{b:02X}")).collect();
        p.get(By::Rust, &format!("/api/contest/match?title={q}"))
            .await;
    }

    // every definition, with rows written straight into both logs, so scoring alone is compared over many exchanges
    let mut r = Rand(env_n("W1GIV_RANDOM_SEED", 7) | 1);
    let rows_per = env_n("W1GIV_SCORE_ROWS", 140);
    for (i, def) in DEFS.iter().enumerate() {
        let id = i as i64 + 1;
        let sent = exchange(&mut r).to_string();
        let sent: BTreeMap<String, Value> = serde_json::from_str(&sent).unwrap();
        let sent: BTreeMap<String, String> = sent
            .into_iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_uppercase())))
            .collect();
        let category = *r.pick(&[r#"{}"#, r#"{"mode":"CW","power":"high","club":"Invented Club","name":"Pat","location":"ema"}"#, r#"{"mode":"ph","operators":"n0call k1abc","overlay":"rookie","station":"portable","email":"pat@example.org","address":"1 Main St","transmitter":"two","assisted":"assisted","band":"20m","operator":"multi-op"}"#]);
        let callsign = *r.pick(&["N0CALL", "N0CALL", "VE3AAA", "DL1AAA", "N0CALL/P"]);
        let window = r.chance(30);
        let cab = *r.pick(&["X-TEST", "OH-QSO-PARTY", "CWOPS-CWT"]);
        let auto = w1giv_core::contest::contest_def(def).unwrap().cabrillo;
        p.sql(
            "INSERT INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, ended_at, created_at, from_at, to_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                id, def, format!("Session {id}"), if r.chance(80) { auto } else { cab },
                *r.pick(&["home", "home", "oldqth", "gone"]), callsign, serde_json::to_string(&sent).unwrap(), category,
                *r.pick(&["2025-01-18T10:00:00.000Z", "2025-06-14T10:00:00.000Z", "2025-09-13T10:00:00.000Z"]),
                Option::<String>::None, "2025-06-14T10:00:00.000Z",
                if window { Some("2025-06-14T02:00:00.000Z") } else { Some("2025-06-01T00:00:00.000Z") },
                if window { Some("2025-06-14T17:00:00.000Z") } else { Some("2025-07-01T00:00:00.000Z") }
            ],
        );
        let d = w1giv_core::contest::contest_def(def).unwrap();
        for _ in 0..rows_per {
            let mode = if r.chance(8) {
                r.pick(&MODES).to_string()
            } else {
                r.pick(&w1giv_core::contest::modes_of(d)).to_string()
            };
            let band = if r.chance(10) {
                r.pick(&BANDS)
            } else {
                r.pick(&d.bands)
            };
            let text = |v: Value| -> String {
                let m: serde_json::Map<String, Value> = v
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter_map(|(k, v)| {
                        v.as_str()
                            .map(|s| (k.clone(), json!(s.trim().to_uppercase())))
                    })
                    .filter(|(_, v)| v != "")
                    .collect();
                Value::Object(m).to_string()
            };
            let rs = text(exchange(&mut r));
            let ss = text(exchange(&mut r));
            let ts = format!(
                "2025-{}T{:02}:{:02}:{:02}.000Z",
                r.pick(&["06-14", "06-14", "06-14", "01-18"]),
                r.below(19),
                r.below(60),
                r.below(60)
            );
            let freq = r.chance(50).then(|| {
                *r.pick(&[
                    1825.0, 3525.5, 7030.0, 14025.4999, 14025.5, 28025.0, 28300.0, 28400.0,
                    144200.0,
                ])
            });
            p.sql(
                "INSERT INTO contest_qsos (session, ts, call, band, mode, freq, sent, rcvd, qso_id, created_main) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0)",
                rusqlite::params![id, ts, r.pick(&CALLS), band, mode, freq, ss, rs,
                    // most have no main-log row and count as deleted; the rest point at one
                    r.chance(92).then(|| 1 + r.below(30) as i64)],
            );
        }
        let (status, view) = p
            .get(By::Rust, &format!("/api/contest/sessions/{id}"))
            .await;
        assert_eq!(status, 200, "{def}: {view}");
        p.get(By::Rust, &format!("/api/contest/sessions/{id}/cabrillo"))
            .await;
        for _ in 0..12 {
            let typed = exchange(&mut r).to_string();
            let typed: String = typed.bytes().map(|b| format!("%{b:02X}")).collect();
            let call: String = r
                .pick(&CALLS)
                .bytes()
                .map(|b| format!("%{b:02X}"))
                .collect();
            p.get(
                By::Rust,
                &format!(
                    "/api/contest/sessions/{id}/check?call={call}&band={}&mode={}&rcvd={typed}&freq={}",
                    if r.chance(10) { r.pick(&BANDS) } else { r.pick(&d.bands) },
                    r.pick(&MODES),
                    r.pick(&["14025", "28400", "", "x"])
                ),
            )
            .await;
        }
        p.get(By::Rust, &format!("/api/contest/sessions/{id}/check"))
            .await;
    }
    p.get(By::Rust, "/api/contest/sessions").await;
    p.get(By::Rust, "/api/contest/sessions/999").await;
    p.get(By::Rust, "/api/contest/sessions/999/cabrillo").await;
    p.get(By::Rust, "/api/contest/sessions/999/check").await;
    p.get(By::Ts, "/api/contest/sessions/1/bandmap?band=20m")
        .await;
    // stored text that does not read goes to the TypeScript server, and a change to it too
    p.sql(
        "UPDATE contest_sessions SET sent = '{\"loc\":\"\\ud83d\"}' WHERE id = 1",
        &[],
    );
    p.get(By::Ts, "/api/contest/sessions/1").await;
    p.send(
        By::Ts,
        "POST",
        "/api/contest/sessions/1/qsos",
        &json!({ "call": "K1ABC", "band": "20M", "force": true }),
    )
    .await;
    p.send(
        By::Ts,
        "PUT",
        "/api/contest/sessions/1",
        &json!({ "title": "x" }),
    )
    .await;
}

const MOBILE: &str = "callsign: N0CALL
stations:
  - id: van
    name: Van
    kind: mobile
    grid: DM79aa
    state: CO
    county: Adams
    from: 2024-01-01
    dxcc: 291
    upload: true
  - id: home
    name: New home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: CO
    county: Denver
    upload: true
  - id: oldqth
    name: Old QTH (archive)
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    state: MA
    archive: true
";

async fn changes(stations: Option<&str>, seed: u64, steps: u64) {
    let p = pair(stations).await;
    let mut r = Rand(seed | 1);
    let post = "/api/contest/sessions";
    for b in [
        json!({}),
        json!({ "def": null }),
        json!({ "def": "NOPE" }),
        json!({ "def": "CQ-WW", "cabrillo": "bad name!" }),
        json!([1]),
    ] {
        p.send(By::Rust, "POST", post, &b).await;
    }
    p.both_ct(By::Ts, "POST", post, "application/json", Some(b"{bad"))
        .await;
    p.both_ct(By::Rust, "POST", post, "text/plain", Some(b"def=CQ-WW"))
        .await;
    p.send(
        By::Ts,
        "POST",
        post,
        &json!({ "def": "CQ-WW", "title": "\u{1F600}" }),
    )
    .await;
    // the calendar's run of a session's title gives its times
    p.send(By::Rust, "POST", post, &json!({ "def": "ARRL-VHF", "title": "ARRL June VHF Contest", "sent": { "grid": "dm79" }, "category": { "mode": "dg", "power": " low " } })).await;
    p.send(By::Rust, "POST", post, &json!({ "def": "QSO-PARTY", "title": "Demo QSO Party", "cabrillo": "oh-qso-party", "sent": { "loc": "co", "nr": "5", "rst": "1" } })).await;
    for (i, def) in DEFS.iter().enumerate() {
        let sent = json!({ "loc": "CO", "section": "CO", "class": "1D", "grid": "DM79", "zone": "4", "name": "Pat", "member": "CO", "prec": "A", "check": "99", "exch": "x" });
        let (s, v) = p.send(By::Rust, "POST", post, &json!({ "def": def, "sent": sent, "title": if i % 3 == 0 { json!(null) } else { json!(format!("T{i}")) } })).await;
        assert_eq!(s, 200, "{v}");
    }
    let van = "INSERT OR REPLACE INTO state (k, v) VALUES ('station.van.position', ?)";
    let mut added = 0;
    let mut kinds: BTreeMap<String, u32> = BTreeMap::new();
    for _ in 0..steps {
        let sessions = p.ids("SELECT id FROM contest_sessions ORDER BY id");
        let s = if sessions.is_empty() || r.chance(1) {
            999
        } else {
            *r.pick(&sessions)
        };
        let qsos = p.ids(&format!(
            "SELECT id FROM contest_qsos WHERE session = {s} ORDER BY id"
        ));
        let q = if qsos.is_empty() || r.chance(3) {
            999_999
        } else {
            *r.pick(&qsos)
        };
        let roll = r.below(100);
        match roll {
            0..=51 => {
                let day = *r.pick(&["2025-06-14", "2025-06-14", "2025-06-13"]);
                let mut b = qso_body(&mut r, day);
                // mostly something the session's contest takes
                let def: String = Connection::open(&p.ts.db)
                    .unwrap()
                    .query_row("SELECT def FROM contest_sessions WHERE id = ?", [s], |x| {
                        x.get(0)
                    })
                    .unwrap_or_default();
                if let Some(d) = w1giv_core::contest::contest_def(&def) {
                    if r.chance(80) {
                        b["band"] = json!(r.pick(&d.bands));
                        b.as_object_mut().unwrap().remove("freq");
                    }
                    if r.chance(80) {
                        b["mode"] = json!(r.pick(&w1giv_core::contest::modes_of(d)));
                    }
                    if r.chance(60) {
                        b["call"] = json!(r.pick(&[
                            "K1ABC", "W2XYZ", "K9ZZ", "VE3ABC", "XE1ABC", "DL1ABC", "JA1ABC",
                            "KL7ABC"
                        ]));
                        b["force"] = json!(true);
                    }
                }
                if r.chance(20) {
                    b.as_object_mut().unwrap().remove("ts");
                }
                if r.chance(3) {
                    b["ts"] = json!(*r.pick(&[
                        "2025-06-15T10:00:00Z",
                        "2025-06-14 9:00",
                        "June 14 2025",
                        "2025-02-30T10:00:00Z",
                        "2025-06-14",
                        "2025-06-14T12:00",
                        "2025-06-14T12:00:00+02:00",
                        "nonsense"
                    ]));
                }
                let (status, v) = p
                    .send(By::Either, "POST", &format!("{post}/{s}/qsos"), &b)
                    .await;
                added += u32::from(status == 200);
                *kinds
                    .entry(format!("log {status} {}", v.get("confirm").is_some()))
                    .or_default() += 1;
            }
            52..=71 => {
                let mut b = qso_body(&mut r, "2025-06-14");
                let o = b.as_object_mut().unwrap();
                for k in ["call", "band", "mode", "freq", "ts", "rcvd", "sent"] {
                    if r.chance(65) {
                        o.remove(k);
                    }
                }
                let (status, v) = p
                    .send(By::Either, "PUT", &format!("{post}/{s}/qsos/{q}"), &b)
                    .await;
                let said = v["mainLog"].as_str().unwrap_or("-");
                *kinds.entry(format!("edit {status} {said}")).or_default() += 1;
            }
            72..=79 => {
                let (status, v) = p.del(By::Rust, &format!("{post}/{s}/qsos/{q}")).await;
                *kinds
                    .entry(format!(
                        "delete {status} {}",
                        v["mainLog"].as_str().unwrap_or("-")
                    ))
                    .or_default() += 1;
            }
            80..=85 => {
                let mut b = serde_json::Map::new();
                for (k, v) in [
                    ("title", json!(r.pick(&["a", "ARRL June VHF Contest", ""]))),
                    (
                        "cabrillo",
                        json!(r.pick(&["", "CQ-WW-CW", "my-test", "bad name", "NAQP-SSB"])),
                    ),
                    (
                        "category",
                        json!({ "mode": r.pick(&["CW", "PH", "DG", ""]), "club": "Invented" }),
                    ),
                    ("sent", exchange(&mut r)),
                    ("end", json!(*r.pick(&[true, false, false]))),
                ] {
                    if r.chance(35) {
                        b.insert(k.into(), v);
                    }
                }
                p.send(By::Rust, "PUT", &format!("{post}/{s}"), &Value::Object(b))
                    .await;
            }
            86 => {
                p.del(By::Rust, &format!("{post}/{s}")).await;
                p.send(By::Rust, "POST", post, &json!({ "def": r.pick(&DEFS) }))
                    .await;
            }
            87..=89 => {
                // the main log changes under the contest log: sent to LoTW, another source, deleted, busted
                let ids = p.ids("SELECT qso_id FROM contest_qsos WHERE qso_id IS NOT NULL");
                if !ids.is_empty() {
                    let id = *r.pick(&ids);
                    match r.below(4) {
                        0 => p.sql("UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = '2025-06-14T00:00:00.000Z' WHERE id = ?", &[&id]),
                        1 => p.sql("UPDATE qsos SET sources = 'contest,lotw' WHERE id = ?", &[&id]),
                        2 => {
                            p.del(By::Rust, &format!("/api/qsos/{id}")).await;
                        }
                        _ => {
                            p.send(By::Either, "POST", "/api/qsl/cards", &json!({ "qsoId": id, "route": "direct", "via": "" })).await;
                        }
                    }
                }
            }
            90..=91 => {
                let at = *r.pick(&[
                    r#"{"grid":"DM78ab","state":"WY","county":"Laramie"}"#,
                    r#"{"grid":"DM78"}"#,
                    r#"{"state":"UT","grid":null}"#,
                    "{bad",
                    "",
                ]);
                p.sql(van, &[&at]);
            }
            _ => {
                p.get(By::Either, &format!("{post}/{s}")).await;
                p.get(By::Either, &format!("{post}/{s}/cabrillo")).await;
            }
        }
    }
    eprintln!("{added} QSOs logged; {kinds:#?}");
    assert!(
        added as u64 > steps / 8,
        "too few QSOs were logged: {kinds:?}"
    );
    p.get(By::Rust, post).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn contest_changes_like_typescript() {
    if skipped() {
        return;
    }
    changes(
        None,
        env_n("W1GIV_RANDOM_SEED", 11),
        env_n("W1GIV_RANDOM_STEPS", 700),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn contest_changes_from_a_mobile_like_typescript() {
    if skipped() {
        return;
    }
    changes(
        Some(MOBILE),
        env_n("W1GIV_RANDOM_SEED", 11) + 100,
        env_n("W1GIV_RANDOM_STEPS", 700) / 2,
    )
    .await;
}

/// `n` bytes that begin as the type says, or (every seventh seed) do not.
fn data_url(mime: &str, n: usize, seed: u8) -> String {
    use base64::Engine;
    let mut bytes: Vec<u8> = (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect();
    let magic: &[u8] = match mime {
        _ if seed.is_multiple_of(7) => b"",
        "image/jpeg" => &[0xff, 0xd8, 0xff],
        "image/png" => &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
        "image/webp" => b"RIFF\0\0\0\0WEBP",
        _ => b"",
    };
    for (into, m) in bytes.iter_mut().zip(magic) {
        *into = *m;
    }
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn qsl_like_typescript() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    let mut r = Rand(env_n("W1GIV_RANDOM_SEED", 23) | 1);
    let reads = async |p: &Pair| {
        for path in [
            "/api/qsl/summary",
            "/api/qsl/cards",
            "/api/qsl/cards?tab=await",
            "/api/qsl/cards?tab=recv",
            "/api/qsl/cards?tab=x",
            "/api/qsl/scans",
        ] {
            p.get(By::Rust, path).await;
        }
    };
    reads(&p).await;
    p.sql("INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) SELECT call, 'qrz', '2025-06-14T00:00:00.000Z', 1, '{\"fields\":{\"qslPaper\":false,\"qslLotw\":true}}' FROM qsos WHERE id % 5 = 0 GROUP BY call", &[]);
    p.sql("INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) SELECT call, 'callook', '2025-06-14T00:00:00.000Z', 1, 'null' FROM qsos WHERE id % 7 = 0 GROUP BY call", &[]);
    p.sql("UPDATE qsos SET fields = json_set(fields, '$.COUNTRY', 'BOSNIA-HERZEGOVINA OF THE CÔTE D''IVOIRE AND X', '$.DXCC', '501', '$.QSL_VIA', 'k9mgr') WHERE id IN (3, 45)", &[]);
    let ids = p.ids("SELECT id FROM qsos ORDER BY id");
    for id in ids.iter().take(130) {
        p.get(By::Rust, &format!("/api/qsl/qso/{id}")).await;
    }
    p.get(By::Rust, "/api/qsl/qso/999999").await;
    p.get(By::Ts, "/api/qsl/cards/1/advice").await;

    for (body, by) in [
        (json!({}), By::Rust),
        (json!({ "qsoId": null }), By::Rust),
        (json!({ "qsoId": 999999 }), By::Rust),
        (json!({ "qsoId": 1.5 }), By::Rust),
        (json!({ "qsoId": ids[5] }), By::Ts),
        (
            json!({ "qsoId": ids[6], "route": "BUREAU", "via": " k9abc ", "reason": "x".repeat(100) }),
            By::Rust,
        ),
        (json!({ "qsoId": ids[6] }), By::Rust),
        (
            json!({ "qsoId": ids[7].to_string(), "route": null, "via": null }),
            By::Rust,
        ),
    ] {
        p.send(by, "POST", "/api/qsl/cards", &body).await;
    }
    for (path, body) in [
        ("/api/qsl/settings", json!({})),
        (
            "/api/qsl/settings",
            json!({ "returnAddress": "Pat Example\n1 Main St <b>\n\"Anytown\"", "postageUs": "88", "postageIntl": 175.4 }),
        ),
        (
            "/api/qsl/settings",
            json!({ "returnAddress": "kept", "postageUs": 0 }),
        ),
        ("/api/qsl/settings", json!({ "postageIntl": 10000 })),
        ("/api/qsl/settings", json!({ "postageIntl": "x" })),
        ("/api/qsl/settings", json!({ "postageUs": null })),
    ] {
        p.send(By::Rust, "PUT", path, &body).await;
    }
    let times = [
        "2025-06-01",
        "2025-06-01T10:00",
        "2025-06-01 10:00:05",
        "2025-06-01T10:00:00.5Z",
        "2025-06-01T10:00:00-07:00",
        "",
    ];
    let odd_times = ["June 1 2025", "1", "2025-13-01", "nonsense"];
    let steps = env_n("W1GIV_RANDOM_STEPS", 700) / 2;
    for step in 0..steps {
        let cards = p.ids("SELECT id FROM qsl_cards ORDER BY id");
        let scans = p.ids("SELECT id FROM qsl_scans ORDER BY id");
        let card = if cards.is_empty() || r.chance(4) {
            9999
        } else {
            *r.pick(&cards)
        };
        let scan = if scans.is_empty() || r.chance(4) {
            9999
        } else {
            *r.pick(&scans)
        };
        let qso = if r.chance(4) { 999_999 } else { *r.pick(&ids) };
        let at = |r: &mut Rand| {
            if r.chance(3) {
                json!(r.pick(&odd_times))
            } else if r.chance(10) {
                json!(null)
            } else {
                json!(r.pick(&times))
            }
        };
        let route = |r: &mut Rand| json!(r.pick(&["direct", "bureau", "Manager", "x", ""]));
        let some = |pairs: Vec<(&str, Value)>, r: &mut Rand| {
            let mut m = serde_json::Map::new();
            for (k, v) in pairs {
                if r.chance(45) {
                    m.insert(k.into(), v);
                }
            }
            Value::Object(m)
        };
        match r.below(100) {
            0..=14 => {
                let mut b = some(
                    vec![
                        ("reason", json!(r.pick(&["New entity", "", "x"]))),
                        ("note", json!("n")),
                    ],
                    &mut r,
                );
                b["qsoId"] = json!(qso);
                b["route"] = route(&mut r);
                b["via"] = json!(r.pick(&["", "K9MGR", "w1aw/4"]));
                p.send(By::Rust, "POST", "/api/qsl/cards", &b).await;
            }
            15..=39 => {
                let sent_at = at(&mut r);
                let sent = some(
                    vec![
                        ("at", sent_at),
                        (
                            "postageCents",
                            json!(r.pick(&[
                                json!(150),
                                json!("99.5"),
                                json!(-3),
                                json!("x"),
                                json!(null),
                                json!(0.4)
                            ])),
                        ),
                        ("enclosed", json!(r.pick(&["SASE", "$2", ""]))),
                    ],
                    &mut r,
                );
                let rcvd_at = at(&mut r);
                let rcvd_route = route(&mut r);
                let rcvd = some(vec![("at", rcvd_at), ("route", rcvd_route)], &mut r);
                let pairs = vec![
                    ("route", route(&mut r)),
                    ("via", json!(r.pick(&["", " k1abc "]))),
                    ("reason", json!(null)),
                    ("note", json!("é".repeat(r.below(600)))),
                    (
                        "sent",
                        if r.chance(30) {
                            json!(false)
                        } else if r.chance(10) {
                            json!(true)
                        } else {
                            sent
                        },
                    ),
                    ("rcvd", if r.chance(30) { json!(false) } else { rcvd }),
                    ("skip", json!(*r.pick(&[true, false]))),
                ];
                let b = some(pairs, &mut r);
                p.send(By::Either, "PUT", &format!("/api/qsl/cards/{card}"), &b)
                    .await;
            }
            40..=49 => {
                let ids: Vec<Value> = (0..r.below(4))
                    .map(|_| {
                        if r.chance(20) {
                            json!("x")
                        } else if cards.is_empty() {
                            json!(1)
                        } else {
                            json!(r.pick(&cards).to_string())
                        }
                    })
                    .collect();
                let when = at(&mut r);
                let mut b = some(vec![("at", when)], &mut r);
                b["ids"] = json!(ids);
                p.send(By::Either, "POST", "/api/qsl/cards/sent", &b).await;
            }
            50..=62 => {
                let when = at(&mut r);
                let way = route(&mut r);
                let b = some(
                    vec![
                        ("at", when),
                        ("route", way),
                        ("reply", json!(*r.pick(&[true, false, false]))),
                    ],
                    &mut r,
                );
                p.send(
                    By::Either,
                    "POST",
                    &format!("/api/qsl/qso/{qso}/received"),
                    &b,
                )
                .await;
            }
            63..=72 => {
                let mime = *r.pick(&["image/jpeg", "image/png", "image/webp", "image/gif"]);
                let n = *r.pick(&[10usize, 99, 100, 101, 2000, 2001]);
                let call = p.ids("SELECT COUNT(*) FROM qsos")[0];
                let c = Connection::open(&p.ts.db).unwrap();
                let known: String = c
                    .query_row(
                        "SELECT call FROM qsos ORDER BY id LIMIT 1 OFFSET ?",
                        [r.below(call as usize) as i64],
                        |x| x.get(0),
                    )
                    .unwrap();
                let pairs = vec![
                    (
                        "call",
                        json!(r.pick(&[known.to_lowercase(), "k1-abc!".into(), "".into()])),
                    ),
                    ("note", json!("front")),
                ];
                let mut b = some(pairs, &mut r);
                b["image"] = json!(if r.chance(5) {
                    "data:image/png;base64,AA=A".to_string()
                } else {
                    data_url(mime, n, step as u8)
                });
                p.send(By::Either, "POST", "/api/qsl/scans", &b).await;
            }
            73..=76 => {
                p.send(
                    By::Rust,
                    "PUT",
                    &format!("/api/qsl/scans/{scan}"),
                    &json!({ "call": r.pick(&["K1ABD", "k1abd ", ""]) }),
                )
                .await;
            }
            77..=81 => {
                let way = route(&mut r);
                let when = at(&mut r);
                let mut b = some(vec![("route", way), ("at", when)], &mut r);
                b["qsoId"] = json!(qso);
                p.send(
                    By::Either,
                    "POST",
                    &format!("/api/qsl/scans/{scan}/match"),
                    &b,
                )
                .await;
            }
            82..=83 => {
                p.del(By::Rust, &format!("/api/qsl/scans/{scan}")).await;
            }
            84..=86 => {
                p.del(By::Rust, &format!("/api/qsl/cards/{card}")).await;
            }
            87..=89 => {
                p.get(By::Rust, &format!("/api/qsl/scans/{scan}/image"))
                    .await;
            }
            90..=94 => {
                let list: Vec<String> = (0..r.below(5))
                    .map(|_| {
                        if cards.is_empty() {
                            "1".into()
                        } else {
                            r.pick(&cards).to_string()
                        }
                    })
                    .collect();
                p.get(
                    By::Rust,
                    &format!(
                        "/api/qsl/labels?ids={},x,0,-1,2.5&kind={}",
                        list.join(","),
                        r.pick(&["qso", "x", ""])
                    ),
                )
                .await;
            }
            _ => reads(&p).await,
        }
    }
    reads(&p).await;
    p.get(By::Rust, "/api/qsl/labels").await;
    let all: Vec<String> = p
        .ids("SELECT id FROM qsl_cards")
        .iter()
        .map(i64::to_string)
        .collect();
    p.get(By::Rust, &format!("/api/qsl/labels?ids={}", all.join(",")))
        .await;
    p.get(By::Ts, "/api/qsl/labels?kind=address&ids=").await;
}

/// Each way a corrected contest contact can go into the main log, and the contest's times from the calendar.
#[tokio::test(flavor = "multi_thread")]
async fn contest_edits_and_times_like_typescript() {
    if skipped() {
        return;
    }
    let p = pair(Some(MOBILE)).await;
    // the calendar's times: each boundary of which run a session is taken for
    let titles = [
        "ARRL June VHF Contest",
        "Demo QSO Party",
        "ARRL Field Day",
        "Mock CW Weekly",
        "Fish & Chips Sprint",
        "No such contest",
    ];
    let starts = [
        "2025-06-14T10:00:00.000Z",
        "2025-06-16T02:59:59.000Z",
        "2025-06-16T03:00:00.000Z",
        "2025-06-08T18:00:00.000Z",
        "2025-06-08T18:00:01.000Z",
        "2025-06-22T18:00:00.000Z",
        "2025-06-22T18:00:01.000Z",
        "2025-06-29T20:58:59.000Z",
        "2025-06-15T00:00:00.000Z",
        "2025-06-12T00:00:00.000Z",
    ];
    let mut id = 100;
    for t in titles {
        for s in starts {
            id += 1;
            p.sql(
                "INSERT INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, created_at) VALUES (?, 'GENERIC', ?, 'GENERIC', 'home', 'N0CALL', '{}', '{}', ?, ?)",
                rusqlite::params![id, t, s, s],
            );
            p.get(By::Rust, &format!("/api/contest/sessions/{id}"))
                .await;
        }
    }
    let timed = p.ids("SELECT COUNT(*) FROM contest_sessions WHERE from_at IS NOT NULL")[0];
    assert!(timed > 8 && timed < 40, "{timed} sessions got times");

    let new = |def: &str| json!({ "def": def, "sent": { "zone": "4", "loc": "CO", "exch": "A" } });
    let (_, s) = p
        .send(By::Rust, "POST", "/api/contest/sessions", &new("CQ-WW"))
        .await;
    let s = s["id"].as_i64().unwrap();
    let base = format!("/api/contest/sessions/{s}/qsos");
    let at = |m: u32| format!("2025-06-14T18:{m:02}:00Z");
    let log = async |call: &str, m: u32| -> (i64, i64) {
        let (status, v) = p.send(By::Rust, "POST", &base, &json!({ "call": call, "band": "20M", "mode": "CW", "ts": at(m), "rcvd": { "zone": "5" }, "force": true })).await;
        assert_eq!(status, 200, "{v}");
        (v["id"].as_i64().unwrap(), v["qsoId"].as_i64().unwrap())
    };
    let edit = async |q: i64, body: Value, says: &str| -> Value {
        let (status, v) = p.send(By::Rust, "PUT", &format!("{base}/{q}"), &body).await;
        assert_eq!(status, 200, "{v}");
        assert!(
            v["mainLog"].as_str().unwrap().starts_with(says),
            "{says}: {}",
            v["mainLog"]
        );
        v
    };
    let uploaded = |main: i64| {
        p.sql("UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = '2025-06-14T00:00:00.000Z' WHERE id = ?", &[&main])
    };
    let other = |main: i64| {
        p.sql(
            "UPDATE qsos SET sources = 'contest,adif' WHERE id = ?",
            &[&main],
        )
    };

    let (q, main) = log("K1AAA", 1).await;
    p.send(
        By::Rust,
        "POST",
        "/api/qsl/cards",
        &json!({ "qsoId": main, "route": "direct", "via": "" }),
    )
    .await;
    edit(q, json!({ "rcvd": { "zone": "14" } }), "rewritten").await;
    let carded = p.ids(&format!("SELECT COUNT(*) FROM qsl_cards WHERE qso_id = (SELECT qso_id FROM contest_qsos WHERE id = {q})"));
    assert_eq!(carded, [1], "the card moved with the contact");
    let (q, main) = log("K1AAB", 2).await;
    uploaded(main);
    edit(
        q,
        json!({ "rcvd": { "zone": "14" }, "sent": { "zone": "3" } }),
        "unchanged: already uploaded",
    )
    .await;
    edit(
        q,
        json!({ "call": "K1AAC" }),
        "corrected: added as a new QSO for LoTW",
    )
    .await;
    let (q, main) = log("K1AAD", 3).await;
    other(main);
    edit(
        q,
        json!({ "rcvd": { "zone": "15" } }),
        "unchanged: another log holds this QSO",
    )
    .await;
    edit(
        q,
        json!({ "call": "K1AAE" }),
        "corrected: added as a new QSO; the old",
    )
    .await;
    let (q, main) = log("K1AAF", 4).await;
    uploaded(main);
    edit(
        q,
        json!({ "ts": "2025-06-14T18:05:00Z" }),
        "unchanged: the corrected QSO is the same",
    )
    .await;
    let (q, main) = log("K1AAG", 6).await;
    p.del(By::Rust, &format!("/api/qsos/{main}")).await;
    edit(q, json!({}), "added").await;
    // two contest rows on one main-log contact
    let (a, main) = log("K1AAH", 7).await;
    let (b, same) = log("K1AAH", 8).await;
    assert_eq!(main, same);
    edit(
        a,
        json!({ "call": "K1AAI" }),
        "corrected: added as a new QSO; the old",
    )
    .await;
    p.del(By::Rust, &format!("{base}/{b}")).await;
    let (a, main) = log("K1AAJ", 9).await;
    let (b, _) = log("K1AAJ", 10).await;
    let (_, v) = p.del(By::Rust, &format!("{base}/{a}")).await;
    assert_eq!(v["mainLog"], "kept: another log holds this QSO");
    assert_eq!(
        p.ids(&format!(
            "SELECT created_main FROM contest_qsos WHERE id = {b}"
        )),
        [1],
        "{main}"
    );
    let (_, v) = p.del(By::Rust, &format!("{base}/{b}")).await;
    assert_eq!(v["mainLog"], "deleted");

    // a mobile: its position now, only for a contact made within the last 15 minutes
    let (_, s) = p
        .send(By::Rust, "POST", "/api/contest/sessions", &new("GENERIC"))
        .await;
    let s = s["id"].as_i64().unwrap();
    p.sql(
        "UPDATE contest_sessions SET station = 'van' WHERE id = ?",
        &[&s],
    );
    p.sql("INSERT OR REPLACE INTO state (k, v) VALUES ('station.van.position', '{\"grid\":\"DM78ab\",\"state\":\"WY\",\"county\":\"Laramie\"}')", &[]);
    for (i, ts) in [
        "2025-06-14T18:30:00Z",
        "2025-06-14T18:15:00Z",
        "2025-06-14T18:14:59Z",
    ]
    .iter()
    .enumerate()
    {
        let (status, v) = p.send(By::Rust, "POST", &format!("/api/contest/sessions/{s}/qsos"), &json!({ "call": format!("K2AA{}", (b'A' + i as u8) as char), "band": "40M", "mode": "CW", "ts": ts, "rcvd": { "exch": "x" }, "force": true })).await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(v.get("note").is_some(), i == 2, "{v}");
    }
    p.get(By::Rust, &format!("/api/contest/sessions/{s}/cabrillo"))
        .await;
}

/// Values exactly on every limit.
#[tokio::test(flavor = "multi_thread")]
async fn contest_and_qsl_edges_like_typescript() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    // the contest's first and last instant, the rates' 10 and 60 minutes (the clock reads 18:30:00)
    p.sql(
        "INSERT INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, created_at, from_at, to_at)
         VALUES (50, 'GENERIC', 'Edges', 'GENERIC', 'home', 'N0CALL', '{}', '{}', '2025-06-14T12:00:00.000Z', '2025-06-14T12:00:00.000Z', '2025-06-14T16:00:00.000Z', '2025-06-14T18:25:00.000Z')",
        &[],
    );
    for (i, ts) in [
        "2025-06-14T15:59:59.999Z",
        "2025-06-14T16:00:00.000Z",
        "2025-06-14T17:29:59.999Z",
        "2025-06-14T17:30:00.000Z",
        "2025-06-14T18:19:59.999Z",
        "2025-06-14T18:20:00.000Z",
        "2025-06-14T18:24:59.999Z",
        "2025-06-14T18:25:00.000Z",
    ]
    .iter()
    .enumerate()
    {
        p.sql(
            "INSERT INTO contest_qsos (session, ts, call, band, mode, sent, rcvd, qso_id, created_main) VALUES (50, ?, ?, '20M', 'CW', '{}', '{}', 1, 0)",
            rusqlite::params![ts, format!("K1AA{}", (b'A' + i as u8) as char)],
        );
    }
    // a contact with no main-log id is found again within two minutes, and not beyond
    for (i, secs) in [
        "2025-06-14T18:02:00.000Z",
        "2025-06-14T18:02:01.000Z",
        "2025-06-14T17:58:00.000Z",
        "2025-06-14T17:57:59.000Z",
    ]
    .iter()
    .enumerate()
    {
        let call = format!("K3AA{}", (b'A' + i as u8) as char);
        p.sql(
            "UPDATE qsos SET call = ?, band = '20M', ts = '2025-06-14T18:00:00.000Z' WHERE id = ?",
            rusqlite::params![call, 40 + i as i64],
        );
        p.sql(
            "INSERT INTO contest_qsos (session, ts, call, band, mode, sent, rcvd, created_main) VALUES (50, ?, ?, '20M', 'CW', '{}', '{}', 0)",
            rusqlite::params![secs, call],
        );
    }
    let (_, view) = p.get(By::Rust, "/api/contest/sessions/50").await;
    let out = |call: &str| {
        view["qsos"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["call"] == call)
            .unwrap()["out"]
            .clone()
    };
    assert!(out("K3AAA").is_null() && out("K3AAC").is_null(), "{view}");
    assert!(!out("K3AAB").is_null() && !out("K3AAD").is_null(), "{view}");
    p.get(By::Rust, "/api/contest/sessions/50/cabrillo").await;

    let long = "é".repeat(600);
    p.send(
        By::Rust,
        "PUT",
        "/api/contest/sessions/50",
        &json!({ "title": long, "cabrillo": "A".repeat(32) }),
    )
    .await;
    p.send(
        By::Rust,
        "PUT",
        "/api/contest/sessions/50",
        &json!({ "cabrillo": "A".repeat(33) }),
    )
    .await;
    let id = p.ids("SELECT id FROM qsos ORDER BY id")[20];
    let (_, c) = p
        .send(
            By::Rust,
            "POST",
            "/api/qsl/cards",
            &json!({ "qsoId": id, "route": "direct", "via": "k".repeat(30), "reason": long }),
        )
        .await;
    let c = c["id"].as_i64().unwrap();
    let card = format!("/api/qsl/cards/{c}");
    p.send(
        By::Rust,
        "PUT",
        &card,
        &json!({ "note": long, "reason": long, "sent": { "enclosed": long } }),
    )
    .await;
    // whole days waited
    for at in [
        "2025-06-13T18:30:00Z",
        "2025-06-13T18:30:00.001Z",
        "2025-06-13T18:29:59.999Z",
        "2025-06-15T00:00:00Z",
    ] {
        p.send(By::Rust, "PUT", &card, &json!({ "sent": { "at": at } }))
            .await;
        p.get(By::Rust, "/api/qsl/cards?tab=await").await;
    }
    // the year's postage
    for at in ["2025-01-01T00:00:00Z", "2024-12-31T23:59:59Z"] {
        p.send(
            By::Rust,
            "PUT",
            &card,
            &json!({ "sent": { "at": at, "postageCents": 5 } }),
        )
        .await;
        p.get(By::Rust, "/api/qsl/summary").await;
    }
    for v in [
        json!(1),
        json!(9999),
        json!(9999.4),
        json!(9999.5),
        json!(0.5),
        json!(0.49),
        json!(10000),
    ] {
        p.send(
            By::Rust,
            "PUT",
            "/api/qsl/settings",
            &json!({ "postageUs": v, "returnAddress": long }),
        )
        .await;
        p.get(By::Rust, "/api/qsl/summary").await;
    }
    for n in [99usize, 100, 12 * 1024 * 1024, 12 * 1024 * 1024 + 1] {
        p.send(
            By::Rust,
            "POST",
            "/api/qsl/scans",
            &json!({ "image": data_url("image/png", n, 1), "call": "K".repeat(30), "note": long }),
        )
        .await;
    }
    p.get(By::Rust, "/api/qsl/scans").await;
    p.get(By::Rust, &format!("/api/qsl/labels?ids={c}")).await;
    for _ in 0..2 {
        p.get(By::Rust, "/api/qsl/scans/1/image").await;
    }
    // the file is gone
    for d in [&p.tsdir, &p.rdir] {
        std::fs::remove_file(d.join("qsl-scans/1.png")).unwrap();
    }
    p.get(By::Rust, "/api/qsl/scans/1/image").await;
    p.del(By::Rust, "/api/qsl/scans/1").await;
}

/// Fixing contacts without losing anything: what a correction carries along, numbers never used twice, and what is
/// refused. Every answer and every table alike.
#[tokio::test(flavor = "multi_thread")]
async fn contest_fixes_like_typescript() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    let id = |v: &Value| v["id"].as_i64().unwrap();
    let (_, s) = p
        .send(
            By::Rust,
            "POST",
            "/api/contest/sessions",
            &json!({ "def": "ARRL-10", "sent": { "loc": "CO" }, "category": { "club": "a\r\nQSO: forged", "name": "A\u{2028}B\u{85}C", "address": "\t1 Main\n" } }),
        )
        .await;
    let s = format!("/api/contest/sessions/{}", id(&s));
    let qsos = format!("{s}/qsos");
    let log = async |call: &str, extra: Value| {
        let mut b = json!({ "call": call, "freq": 28025, "mode": "CW", "rcvd": { "loc": "CT" } });
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        p.send(By::Rust, "POST", &qsos, &b).await
    };
    let (_, a) = log("K1ZZZ", json!({})).await;
    let qa = format!("{qsos}/{}", id(&a));
    let main = a["qsoId"].as_i64().unwrap();
    // words and details typed on the QSO page stay through a fix in the contest log
    p.send(
        By::Rust,
        "PUT",
        &format!("/api/qsos/{main}"),
        &json!({ "comment": "loud", "notes": "met before", "name": "Pat", "qth": "Here", "grid": "DN70" }),
    )
    .await;
    let (_, a) = p
        .send(By::Rust, "PUT", &qa, &json!({ "rcvd": { "loc": "MA" } }))
        .await;
    let main = a["qso"]["qsoId"].as_i64().unwrap();
    p.get(By::Rust, &format!("/api/qsos/{main}")).await;
    let (_, a) = p
        .send(By::Rust, "PUT", &qa, &json!({ "call": "K2ZZZ" }))
        .await;
    let main = a["qso"]["qsoId"].as_i64().unwrap();
    p.get(By::Rust, &format!("/api/qsos/{main}")).await;

    // a report and a name corrected on the QSO page reach the contest log and hold against a later contest fix
    p.send(
        By::Rust,
        "PUT",
        &format!("/api/qsos/{main}"),
        &json!({ "rstSent": "579", "rstRcvd": "559", "grid": "DM79" }),
    )
    .await;
    p.get(By::Rust, &s).await;
    p.get(By::Rust, &format!("{s}/cabrillo")).await;
    let (_, a) = p
        .send(
            By::Rust,
            "PUT",
            &qa,
            &json!({ "rcvd": { "rst": "559", "loc": "RI" } }),
        )
        .await;
    let main = a["qso"]["qsoId"].as_i64().unwrap();
    p.get(By::Rust, &format!("/api/qsos/{main}")).await;
    let (_, n) = p
        .send(
            By::Rust,
            "POST",
            "/api/contest/sessions",
            &json!({ "def": "NAQP", "sent": { "name": "PAT", "loc": "CO" } }),
        )
        .await;
    let n = format!("/api/contest/sessions/{}", id(&n));
    let (_, sam) = p
        .send(
            By::Rust,
            "POST",
            &format!("{n}/qsos"),
            &json!({ "call": "K7ZZZ", "freq": 14035, "mode": "CW", "rcvd": { "name": "SAM", "loc": "CT" } }),
        )
        .await;
    let qn = format!("{n}/qsos/{}", id(&sam));
    let mut at = sam["qsoId"].as_i64().unwrap();
    p.send(
        By::Rust,
        "PUT",
        &format!("/api/qsos/{at}"),
        &json!({ "name": "Samuel" }),
    )
    .await;
    for fix in [
        json!({ "rcvd": { "name": "SAM", "loc": "MA" } }),
        json!({ "rcvd": { "name": "TOM", "loc": "MA" } }),
        json!({ "call": "K8ZZZ" }),
    ] {
        let (_, r) = p.send(By::Rust, "PUT", &qn, &fix).await;
        at = r["qso"]["qsoId"].as_i64().unwrap();
        p.get(By::Rust, &format!("/api/qsos/{at}")).await;
        p.send(
            By::Rust,
            "PUT",
            &format!("/api/qsos/{at}"),
            &json!({ "name": "Thomas" }),
        )
        .await;
    }
    // moved to a band the contest does not have, it stops counting
    p.send(
        By::Rust,
        "PUT",
        &format!("/api/qsos/{at}"),
        &json!({ "band": "30M" }),
    )
    .await;
    p.get(By::Rust, &n).await;
    p.get(By::Rust, &format!("{n}/cabrillo")).await;

    // two paper cards on a merge: refused, nothing changed; with one card, the texts are joined
    let (_, other) = p
        .send(
            By::Rust,
            "POST",
            "/api/logentry",
            &json!({ "call": "K3ZZZ", "band": "10M", "mode": "CW", "when": "2025-06-14T18:30", "comment": "theirs", "rstSent": "599" }),
        )
        .await;
    let other = other["id"].as_i64().unwrap();
    let card = async |qso: i64| {
        p.send(
            By::Rust,
            "POST",
            "/api/qsl/cards",
            &json!({ "qsoId": qso, "route": "direct", "via": "K9ZZZ", "reason": "r" }),
        )
        .await
        .1
    };
    let mine = card(main).await;
    let theirs = card(other).await;
    let (status, _) = p
        .send(By::Rust, "PUT", &qa, &json!({ "call": "K3ZZZ" }))
        .await;
    assert_eq!(status, 422);
    p.del(By::Rust, &format!("/api/qsl/cards/{}", id(&theirs)))
        .await;
    let (status, a) = p
        .send(By::Rust, "PUT", &qa, &json!({ "call": "K3ZZZ" }))
        .await;
    assert_eq!((status, a["qso"]["qsoId"].as_i64()), (200, Some(other)));
    p.get(By::Rust, &format!("/api/qsos/{other}")).await;

    // a card's number is not used again; null means empty
    let again = card(other).await;
    assert_eq!(id(&again), id(&mine), "the card moved with the contact");
    let c = format!("/api/qsl/cards/{}", id(&mine));
    p.send(
        By::Rust,
        "PUT",
        &c,
        &json!({ "via": null, "reason": null, "note": null }),
    )
    .await;
    p.send(
        By::Rust,
        "POST",
        "/api/qsl/cards",
        &json!({ "qsoId": other, "route": null, "via": null, "reason": null }),
    )
    .await;
    p.del(By::Rust, &c).await;
    assert!(id(&card(other).await) > id(&theirs));
    p.send(By::Rust, "PUT", &s, &json!({ "title": null })).await;

    // a fix on the QSO page reaches the contest log, in place and as a corrected new one
    let (_, b) = log("K4ZZZ", json!({ "ts": "2025-06-14T18:00:00Z" })).await;
    let m = b["qsoId"].as_i64().unwrap();
    p.send(
        By::Rust,
        "PUT",
        &format!("/api/qsos/{m}"),
        &json!({ "call": "K4ZZY", "mode": "USB", "freq": "28.400", "time": "2025-06-14T17:45:12Z" }),
    )
    .await;
    p.get(By::Rust, &s).await;
    p.sql(
        "UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = '2025-06-14T18:10:00.000Z' WHERE id = ?",
        rusqlite::params![m],
    );
    p.send(
        By::Rust,
        "PUT",
        &format!("/api/qsos/{m}"),
        &json!({ "mode": "FM", "freq": "29.6" }),
    )
    .await;
    p.get(By::Rust, &s).await;

    // a typed date far from the rest of the log
    let old = json!({ "ts": "2024-06-14T18:00:00Z" });
    assert_eq!(log("K5ZZZ", old.clone()).await.0, 422);
    let (status, f) = log(
        "K5ZZZ",
        json!({ "ts": "2024-06-14T18:00:00Z", "force": true }),
    )
    .await;
    assert_eq!(status, 200);
    let qf = format!("{qsos}/{}", id(&f));
    p.send(
        By::Rust,
        "PUT",
        &qa,
        &json!({ "ts": "2023-01-01T00:00:00Z" }),
    )
    .await;
    p.send(
        By::Rust,
        "PUT",
        &qa,
        &json!({ "ts": "2023-01-01T00:00:00Z", "force": true }),
    )
    .await;
    p.send(
        By::Rust,
        "PUT",
        &qf,
        &json!({ "ts": "2025-06-14T18:00:00Z" }),
    )
    .await;
    p.get(By::Rust, &format!("{s}/cabrillo")).await;
    // a row's number is not used again
    p.del(By::Rust, &qf).await;
    assert!(id(&log("K6ZZZ", json!({})).await.1) > id(&f));

    // serial numbers, and a session's own number
    let ss = json!({ "def": "ARRL-SS", "sent": { "prec": "A", "check": "15", "section": "CO" } });
    let (_, one) = p.send(By::Rust, "POST", "/api/contest/sessions", &ss).await;
    let base = format!("/api/contest/sessions/{}", id(&one));
    let x = async |call: &str, nr: Value| {
        p.send(
            By::Rust,
            "POST",
            &format!("{base}/qsos"),
            &json!({ "call": call, "freq": 14035, "mode": "CW", "rcvd": { "nr": "1", "prec": "A", "check": "90", "section": "CT" }, "sent": nr }),
        )
        .await
        .1
    };
    x("K1ZZZ", json!({})).await;
    let second = x("K2ZZZ", json!({ "nr": "40" })).await;
    let q2 = format!("{base}/qsos/{}", id(&second));
    p.send(By::Rust, "PUT", &q2, &json!({ "sent": { "nr": "7" } }))
        .await;
    p.del(By::Rust, &q2).await;
    p.get(By::Rust, &base).await;
    assert_eq!(x("K3ZZZ", json!({})).await["sent"]["nr"], "41");
    p.del(By::Rust, &base).await;
    let (_, two) = p.send(By::Rust, "POST", "/api/contest/sessions", &ss).await;
    assert!(id(&two) > id(&one));
    p.get(By::Rust, &format!("/api/contest/sessions/{}", id(&two)))
        .await;

    // scans: the bytes are what the type says
    let scan = async |mime: &str, seed: u8| {
        p.send(
            By::Rust,
            "POST",
            "/api/qsl/scans",
            &json!({ "image": data_url(mime, 200, seed), "call": "K1ZZZ" }),
        )
        .await
    };
    for mime in ["image/png", "image/jpeg", "image/webp"] {
        assert_eq!(scan(mime, 7).await.0, 422);
        let (_, first) = scan(mime, 1).await;
        p.del(By::Rust, &format!("/api/qsl/scans/{}", id(&first)))
            .await;
        assert!(id(&scan(mime, 1).await.1) > id(&first));
    }
}

/// A change that fails or panics part way leaves nothing: not a row, not a file.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_change_leaves_nothing_behind() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    let (_, s) = p
        .send(
            By::Rust,
            "POST",
            "/api/contest/sessions",
            &json!({ "def": "ARRL-10", "sent": { "loc": "CO" } }),
        )
        .await;
    // the main-log row is written first, then this refuses the contest row
    p.sql(
        "CREATE TRIGGER no_room BEFORE INSERT ON contest_qsos BEGIN SELECT RAISE(ABORT, 'no room'); END",
        &[],
    );
    let before = rows(&p.rdb);
    let (status, _) = p
        .send(
            By::Ts,
            "POST",
            &format!("/api/contest/sessions/{}/qsos", s["id"]),
            &json!({ "call": "K1ZZZ", "freq": 28025, "mode": "CW", "rcvd": { "loc": "CT" } }),
        )
        .await;
    assert_ne!(status, 200);
    assert_eq!(rows(&p.rdb), before);
    // the scan's file is written before the last statement
    p.sql(
        "CREATE TRIGGER no_name BEFORE UPDATE ON qsl_scans BEGIN SELECT RAISE(ABORT, 'no room'); END",
        &[],
    );
    let (status, _) = p
        .send(
            By::Ts,
            "POST",
            "/api/qsl/scans",
            &json!({ "image": data_url("image/png", 200, 1) }),
        )
        .await;
    assert_ne!(status, 200);
    assert!(files(&p.rdir).is_empty());
}

/// The write lock held elsewhere: waited for within the budget, then "busy" from here, never handed on.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_lock_is_waited_for_and_then_busy() {
    if skipped() {
        return;
    }
    let p = pair_with(None, &[("W1GIV_WRITE_BUDGET_MS", "1500")]).await;
    let new = json!({ "def": "ARRL-10", "sent": { "loc": "CO" } }).to_string();
    let post = || {
        p.ask(
            p.rs,
            "POST",
            "/api/contest/sessions",
            "application/json",
            Some(new.as_bytes()),
        )
    };
    let count = || {
        Connection::open(&p.rdb)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM contest_sessions", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    let hold = |ms: u64| {
        let db = p.rdb.clone();
        let (held, wait) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            let c = Connection::open(db).unwrap();
            c.execute_batch("BEGIN IMMEDIATE; UPDATE state SET v = v")
                .unwrap();
            held.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(ms));
            c.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        t
    };
    // let go while the request waits: it goes through (a transaction that only asks for the lock at its first write
    // would be refused at once)
    let t = hold(400);
    assert_eq!(post().await.status, 200);
    t.join().unwrap();
    assert_eq!(count(), 1);
    // the same for a change that reads before it writes
    let one = Connection::open(&p.rdb)
        .unwrap()
        .query_row("SELECT id FROM contest_sessions", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    let qso = json!({ "call": "K1ZZZ", "freq": 28025, "mode": "CW", "rcvd": { "loc": "CT" } })
        .to_string();
    let t = hold(400);
    let a = p
        .ask(
            p.rs,
            "POST",
            &format!("/api/contest/sessions/{one}/qsos"),
            "application/json",
            Some(qso.as_bytes()),
        )
        .await;
    assert_eq!(a.status, 200, "{}", String::from_utf8_lossy(&a.body));
    t.join().unwrap();
    let start = p.seen.lock().unwrap().len();
    let t = hold(3000);
    let a = post().await;
    assert_eq!(a.status, 503, "{}", String::from_utf8_lossy(&a.body));
    assert!(p.seen.lock().unwrap()[start..].is_empty(), "handed on");
    t.join().unwrap();
    assert_eq!(count(), 1);
}

/// The same contact, many times, through both servers at once: never two rows, never one serial twice.
#[tokio::test(flavor = "multi_thread")]
async fn both_servers_at_once_store_a_contact_once() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    let ts2 = p._ts2.port;
    let body = json!({ "def": "ARRL-SS", "sent": { "prec": "A", "check": "15", "section": "CO" } })
        .to_string();
    let s = p
        .ask(
            p.rs,
            "POST",
            "/api/contest/sessions",
            "application/json",
            Some(body.as_bytes()),
        )
        .await;
    let s: Value = serde_json::from_slice(&s.body).unwrap();
    let qsos = format!("/api/contest/sessions/{}/qsos", s["id"]);
    let db = Connection::open(&p.rdb).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let count = |sql: &str, call: &str| db.query_row(sql, [call], |r| r.get::<_, i64>(0)).unwrap();
    let mut stored = 0;
    for i in 0..150 {
        let call = format!(
            "K{}R{}{}",
            i % 10,
            (b'A' + (i / 26) as u8) as char,
            (b'A' + (i % 26) as u8) as char
        );
        let (path, body) = if i % 2 == 0 {
            (
                qsos.as_str(),
                json!({ "call": call, "freq": 14035, "mode": "CW", "rcvd": { "nr": "1", "prec": "A", "check": "90", "section": "CT" } }),
            )
        } else {
            (
                "/api/logentry",
                json!({ "call": call, "band": "20M", "mode": "CW", "when": "2025-06-14T18:00" }),
            )
        };
        let body = body.to_string();
        let send = |port| {
            p.ask(
                port,
                "POST",
                path,
                "application/json",
                Some(body.as_bytes()),
            )
        };
        let (a, b) = tokio::join!(send(p.rs), send(ts2));
        let ok = [a.status, b.status].iter().filter(|s| **s == 200).count();
        for x in [&a, &b] {
            assert!(
                [200, 409, 503].contains(&x.status),
                "{path}: {} {}",
                x.status,
                String::from_utf8_lossy(&x.body)
            );
        }
        let n = count("SELECT COUNT(*) FROM qsos WHERE call = ?", &call);
        assert_eq!(
            n,
            i64::from(ok > 0),
            "{path} {call}: {} and {}",
            a.status,
            b.status
        );
        stored += n;
    }
    assert!(stored > 100, "{stored} of 150 went in");
    let twice: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM (SELECT 1 FROM contest_qsos GROUP BY json_extract(sent, '$.nr') HAVING COUNT(*) > 1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(twice, 0, "a serial was given out twice");
}

/// What the review's mutations showed was not looked at.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_other_tests_did_not_look_at() {
    if skipped() {
        return;
    }
    let p = pair(None).await;
    let new = async |b: Value| {
        let (_, s) = p.send(By::Rust, "POST", "/api/contest/sessions", &b).await;
        format!("/api/contest/sessions/{}", s["id"])
    };
    let log = async |s: &str, b: Value| p.send(By::Rust, "POST", &format!("{s}/qsos"), &b).await;

    // the calendar is asked about a session at most every ten minutes: a title put right after the first question
    // gets no times yet
    let listed: Vec<String> = std::fs::read_to_string(p.tsdir.join("contests.rss"))
        .unwrap()
        .split("<title>")
        .skip(2)
        .filter_map(|x| x.split("</title>").next().map(String::from))
        .collect();
    assert!(!listed.is_empty());
    for (i, title) in listed.iter().take(20).enumerate() {
        let n = 900 + i as i64;
        p.sql(
            "INSERT INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, created_at)
             VALUES (?, 'GENERIC', 'not listed', 'GENERIC', 'home', 'N0CALL', '{}', '{}', '2025-06-14T12:00:00.000Z', '2025-06-14T12:00:00.000Z')",
            rusqlite::params![n],
        );
        let s = format!("/api/contest/sessions/{n}");
        p.get(By::Either, &s).await;
        p.send(By::Rust, "PUT", &s, &json!({ "title": title }))
            .await;
        p.get(By::Either, &s).await;
    }

    // a QSO's time may be ten minutes ahead of the clock, and not a moment more (it reads 18:30)
    let s = new(json!({ "def": "ARRL-10", "sent": { "loc": "CO" } })).await;
    for (ts, want) in [
        ("2025-06-14T18:40:00.000Z", 200),
        ("2025-06-14T18:40:00.001Z", 422),
    ] {
        let q = json!({ "call": "K1ZZZ", "freq": 28025, "mode": "CW", "rcvd": { "loc": "CT" }, "ts": ts });
        assert_eq!(log(&s, q).await.0, want, "{ts}");
    }

    // January counts other points on the higher VHF bands
    let s = new(json!({ "def": "ARRL-VHF", "sent": { "grid": "DM79" } })).await;
    for (i, band) in ["6M", "2M", "1.25M", "70CM", "33CM", "23CM", "13CM", "3CM"]
        .iter()
        .enumerate()
    {
        log(&s, json!({ "call": format!("K{i}VHF"), "band": band, "mode": "CW", "rcvd": { "grid": "DN70" }, "ts": "2025-01-18T19:00:00Z", "force": true })).await;
    }
    p.get(By::Rust, &s).await;
    p.get(By::Rust, &format!("{s}/cabrillo")).await;

    // ITU zones end at 90
    let s = new(json!({ "def": "IARU-HF", "sent": { "zone": "7" } })).await;
    for (i, zone) in ["90", "91", "0", "HQ1"].iter().enumerate() {
        let q = json!({ "call": format!("DL{i}ZZ"), "freq": 14035, "mode": "CW", "rcvd": { "zone": zone } });
        log(&s, q.clone()).await;
        let mut forced = q;
        forced["force"] = json!(true);
        log(&s, forced).await;
    }
    p.get(By::Rust, &s).await;

    // the old spellings of Canadian areas and sections
    let s = new(json!({ "def": "CQ-WW-RTTY", "sent": { "cqz": "4", "loc": "CO" } })).await;
    for (i, loc) in [
        "NF", "VO1", "NFL", "NL", "VO2", "LAB", "LB", "NWT", "PEI", "PE",
    ]
    .iter()
    .enumerate()
    {
        let q = json!({ "call": format!("VE1{}{}", (b'A' + i as u8) as char, "A"), "freq": 14085, "mode": "RTTY",
            "rcvd": { "zone": "5", "cqz": "5", "loc": loc }, "force": true });
        log(&s, q).await;
    }
    p.get(By::Rust, &s).await;
    let s = new(json!({ "def": "NAQP", "sent": { "name": "PAT", "loc": "CO" } })).await;
    for (i, loc) in ["LB", "NL", "VO2", "NF"].iter().enumerate() {
        let q = json!({ "call": format!("VE3{}A", (b'A' + i as u8) as char), "freq": 14035, "mode": "CW",
            "rcvd": { "name": "AL", "loc": loc }, "force": true });
        log(&s, q).await;
    }
    p.get(By::Rust, &s).await;
    let s =
        new(json!({ "def": "ARRL-SS", "sent": { "prec": "A", "check": "15", "section": "CO" } }))
            .await;
    for (i, sec) in [
        "LB", "NL", "NF", "VO1", "VO2", "LAB", "NWT", "NT", "MAR", "PEI", "ON",
    ]
    .iter()
    .enumerate()
    {
        let q = json!({ "call": format!("VE2{}{}", (b'A' + i as u8) as char, "A"), "freq": 14035, "mode": "CW",
            "rcvd": { "nr": "1", "prec": "A", "check": "90", "section": sec }, "force": true });
        log(&s, q).await;
    }
    p.get(By::Rust, &s).await;

    // a contact marked busted confirms nothing
    p.sql(
        "UPDATE qsos SET station = 'home', lotw_qsl = 1, fields = json_set(fields, '$.DXCC', '199', '$.APP_W1GIV_BUSTED', 'Y') WHERE id = 3",
        &[],
    );
    p.sql(
        "UPDATE qsos SET station = 'home', lotw_qsl = 0, fields = json_set(fields, '$.DXCC', '199') WHERE id = 4",
        &[],
    );
    let (_, card) = p
        .send(
            By::Rust,
            "POST",
            "/api/qsl/cards",
            &json!({ "qsoId": 4, "route": "manager", "via": "a<\"b>&", "reason": "r<\"" }),
        )
        .await;
    p.get(By::Either, "/api/qsl/qso/4").await;
    p.get(By::Rust, "/api/qsl/cards?tab=send").await;

    // what goes into a printed label is escaped
    p.sql("UPDATE qsos SET call = 'K<\"1' WHERE id = 4", &[]);
    p.send(
        By::Rust,
        "PUT",
        "/api/qsl/settings",
        &json!({ "returnAddress": "A <\"B\"> & C\n1 Main" }),
    )
    .await;
    for kind in ["qso", "address"] {
        p.get(
            By::Either,
            &format!("/api/qsl/labels?ids={}&kind={kind}", card["id"]),
        )
        .await;
    }

    // settings are all checked before any is saved; null is an empty address
    for b in [
        json!({ "returnAddress": "kept", "postageUs": 80 }),
        json!({ "returnAddress": "new", "postageUs": 90, "postageIntl": 0 }),
        json!({ "returnAddress": null }),
    ] {
        p.send(By::Rust, "PUT", "/api/qsl/settings", &b).await;
    }
    // a scan that cannot be deleted keeps its picture
    let (_, scan) = p
        .send(
            By::Rust,
            "POST",
            "/api/qsl/scans",
            &json!({ "image": data_url("image/png", 200, 1) }),
        )
        .await;
    p.sql(
        "CREATE TRIGGER keep BEFORE DELETE ON qsl_scans BEGIN SELECT RAISE(ABORT, 'no'); END",
        &[],
    );
    p.del(By::Ts, &format!("/api/qsl/scans/{}", scan["id"]))
        .await;
    assert_eq!(files(&p.rdir).len(), 1);

    // a main-log row the contest did not write stays when its contest QSO is deleted
    let s = new(json!({ "def": "ARRL-10", "sent": { "loc": "CO" } })).await;
    let (_, q) = log(
        &s,
        json!({ "call": "K9ZZZ", "freq": 28025, "mode": "CW", "rcvd": { "loc": "CT" } }),
    )
    .await;
    p.sql(
        &format!(
            "UPDATE qsos SET source = 'import' WHERE id = {}",
            q["qsoId"]
        ),
        &[],
    );
    p.del(By::Rust, &format!("{s}/qsos/{}", q["id"])).await;
    p.get(By::Rust, &format!("/api/qsos/{}", q["qsoId"])).await;

    // stored fields a browser would reorder are the TypeScript server's to answer
    p.sql(
        "UPDATE contest_sessions SET sent = '{\"loc\":\"CO\",\"2\":\"x\"}' WHERE title = 'CQ WW RTTY DX'",
        &[],
    );
    let id = p.ids("SELECT id FROM contest_sessions WHERE title = 'CQ WW RTTY DX'")[0];
    p.get(By::Ts, &format!("/api/contest/sessions/{id}")).await;
}
