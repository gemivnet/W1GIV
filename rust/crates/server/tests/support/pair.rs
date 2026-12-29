//! A pair of servers on one seeded invented log: TypeScript on it, and Rust on a copy with a second TypeScript server
//! behind it (through a relay that shows what was handed back). Every answer and every table must be alike.
//! The test file includes `harness.rs` as `mod harness` before this.
#![allow(dead_code)]

use crate::harness::{self, TOKEN, mask, root, start_ts};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use w1giv_server::{Options, serve};

/// Relays to the second TypeScript server and keeps the request lines that went through.
pub async fn relay(to: u16) -> (u16, Arc<Mutex<Vec<String>>>) {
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

pub struct Pair {
    pub client: reqwest::Client,
    pub ts: harness::Proc,
    pub _ts2: harness::Proc,
    pub _settle: harness::Proc,
    pub rs: u16,
    pub rdb: PathBuf,
    pub seen: Arc<Mutex<Vec<String>>>,
    pub _work: tempfile::TempDir,
    pub tsdir: PathBuf,
    pub rdir: PathBuf,
    pub gets: AtomicU32,
}

pub async fn pair(stations: Option<&str>) -> Pair {
    pair_with(stations, &[]).await
}

/// The same, with settings of this server's own.
pub async fn pair_with(stations: Option<&str>, more: &[(&str, &str)]) -> Pair {
    pair_full(stations, &[], &[], more).await
}

/// `both`: environment of the reference TypeScript server, the one behind and this server. `behind`: of the one behind
/// only. `more`: of this server only.
pub async fn pair_full(
    stations: Option<&str>,
    both: &[(&str, &str)],
    behind: &[(&str, &str)],
    more: &[(&str, &str)],
) -> Pair {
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
    let mut serve_env: BTreeMap<String, String> = [(
        "W1GIV_STATIONS".to_string(),
        yaml.to_str().unwrap().to_string(),
    )]
    .into();
    for (k, v) in both {
        serve_env.insert(k.to_string(), v.to_string());
    }
    let mut behind_env = serve_env.clone();
    for (k, v) in behind {
        behind_env.insert(k.to_string(), v.to_string());
    }
    let seeded = start_ts(&tsdir, false, &BTreeMap::new());
    let settle = start_ts(&tsdir, true, &serve_env);
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&seeded.db, &rdb).unwrap();
    drop(seeded);
    let ts = start_ts(&tsdir, true, &serve_env);
    let ts2 = start_ts(&rdir, true, &behind_env);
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
    // nothing this server runs may reach an outside service: every address is a closed port, every login off
    for (k, v) in [
        ("W1GIV_DXCLUSTER", "off"),
        ("W1GIV_RBN", "0"),
        ("W1GIV_POTA", "0"),
        ("W1GIV_CALLOOK", "off"),
        ("W1GIV_CTY_URL", "off"),
        ("W1GIV_ECFR_URL", "off"),
        ("W1GIV_WSJTX_PORT", "off"),
        ("W1GIV_SOLAR_URL", "http://127.0.0.1:9"),
        ("W1GIV_PSK_URL", "http://127.0.0.1:9"),
        ("W1GIV_PSK_MQTT", "off"),
        ("SATS_TLE_URL", "http://127.0.0.1:9"),
        ("SATS_TX_URL", "off"),
        ("LOTW_BASE_URL", "http://127.0.0.1:9"),
        ("W1GIV_QRZ_XML_URL", "http://127.0.0.1:9"),
    ] {
        env.insert(k.into(), v.into());
    }
    for (k, v) in both.iter().chain(more) {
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

pub const SKIP: [&str; 7] = [
    "etag",
    "date",
    "connection",
    "keep-alive",
    "content-length",
    "transfer-encoding",
    "x-powered-by",
];

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum By {
    /// This server answers it.
    Rust,
    /// It is handed back.
    Ts,
    /// Either, as the data decides.
    Either,
}

impl Pair {
    pub async fn ask(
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
    pub async fn both_ct(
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

    pub async fn get(&self, by: By, path: &str) -> (u16, Value) {
        let x = self.both_ct(by, "GET", path, "", None).await;
        (x.0, x.1)
    }
    pub async fn send(&self, by: By, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let text = body.to_string();
        let x = self
            .both_ct(by, method, path, "application/json", Some(text.as_bytes()))
            .await;
        (x.0, x.1)
    }
    pub async fn del(&self, by: By, path: &str) -> (u16, Value) {
        let x = self.both_ct(by, "DELETE", path, "", None).await;
        (x.0, x.1)
    }
    /// The same change to both logs, behind the servers' backs.
    pub fn sql(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) {
        for db in [&self.ts.db, &self.rdb] {
            let c = Connection::open(db).unwrap();
            c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
            c.execute(sql, args).unwrap();
        }
    }
    pub fn ids(&self, sql: &str) -> Vec<i64> {
        let c = Connection::open(&self.ts.db).unwrap();
        let mut st = c.prepare(sql).unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

pub fn rows(db: &Path) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
        .unwrap()
}

pub fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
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
pub fn same_tables(a: &Path, b: &Path, at: &str) {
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
