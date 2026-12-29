//! How long a card manager change keeps the log to itself, on a large invented log: another program that waits 40 ms
//! (the TypeScript server and the digital log do) must never be refused. Heavy, so asked for by name:
//! `cargo test --release -p w1giv-server --test qsl_desk_speed -- --ignored --nocapture`, and again with
//! `W1GIV_SPEED_WRITES=1` for a second program that writes.

#[path = "support/harness.rs"]
mod harness;

use harness::{root, support};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use w1giv_server::routes::lookup::fnv;
use w1giv_server::{Options, serve};

const CONTACTS: usize = 3500;
const LOOKUPS: usize = 6000;
const BIOS: usize = 3000;
const SHARDS: u64 = 1024;

/// An invented US call: K, a digit, three letters.
fn call(n: usize) -> String {
    let l = |x: usize| (b'A' + (x % 26) as u8) as char;
    format!("K{}{}{}{}", n % 10, l(n / 676), l(n / 26), l(n))
}

fn gz(path: &Path, v: &Value) {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(v.to_string().as_bytes()).unwrap();
    std::fs::write(path, e.finish().unwrap()).unwrap();
}

/// A license build with every contact's call in it.
fn licences(dir: &Path) {
    let mut ids: BTreeMap<u64, serde_json::Map<String, Value>> = BTreeMap::new();
    let mut places: BTreeMap<u64, serde_json::Map<String, Value>> = BTreeMap::new();
    for n in 0..CONTACTS {
        let c = call(n);
        let key = format!("place-{n}");
        ids.entry(u64::from(fnv(&c)) % SHARDS)
            .or_default()
            .insert(c.clone(), json!([["call", key, "p0", "am"]]));
        places.entry(u64::from(fnv(&key)) % SHARDS).or_default().insert(
            key.clone(),
            json!({ "street": "1 Invented Way", "city": "Sampletown", "state": "OH", "zip": "12345",
                "people": [{ "p": "p0", "n": "Invented Person", "r": [{ "s": "am", "cur": true, "d": { "call": c, "st": "A" } }] }] }),
        );
    }
    for (kind, shards) in [("ids", ids), ("places", places)] {
        let folder = dir.join("b1").join(kind);
        std::fs::create_dir_all(&folder).unwrap();
        for i in 0..SHARDS {
            let v = shards.get(&i).cloned().unwrap_or_default();
            gz(&folder.join(format!("{i}.json.gz")), &Value::Object(v));
        }
    }
    std::fs::write(
        dir.join("manifest.json"),
        json!({ "build": "b1", "shards": { "ids": { "n": SHARDS }, "places": { "n": SHARDS } } })
            .to_string(),
    )
    .unwrap();
}

fn seed(c: &Connection) {
    let states = ["OH", "TX", "CA", "NY", "FL", "WA", "UT", "ID", "NV", "VT"];
    c.execute_batch("BEGIN").unwrap();
    for i in 0..CONTACTS {
        let ts = format!(
            "2025-{:02}-{:02}T{:02}:{:02}:00.000Z",
            1 + i % 5,
            1 + i % 28,
            i % 24,
            i % 60
        );
        let fields = json!({ "STATE": states[i % states.len()], "DXCC": "291", "RST_SENT": "-05", "RST_RCVD": "-12",
            "GRIDSQUARE": "DM79wa", "NAME": "Invented Person", "QTH": "Sampletown" });
        c.execute(
            "INSERT INTO qsos (id, station, call, band, mode, mode_group, ts, freq, source, fields, created_at, updated_at) VALUES (?, 'home', ?, '20m', 'FT8', 'DATA', ?, '14.074', 'manual', ?, ?, ?)",
            params![i as i64 + 1, call(i), ts, fields.to_string(), ts, ts],
        )
        .unwrap();
    }
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS lookup_cache (call TEXT NOT NULL, source TEXT NOT NULL, at TEXT NOT NULL, found INTEGER NOT NULL, data TEXT, PRIMARY KEY (call, source))",
    )
    .unwrap();
    for i in 0..LOOKUPS {
        let (n, source) = (i % CONTACTS, if i < CONTACTS { "qrz" } else { "callook" });
        let data = json!({ "fields": { "name": "Invented Person", "street": "12 Invented Road", "city": "Sampletown", "state": "OH", "zip": "12345", "country": "United States" },
            "raw": { "qslmgr": "LOTW, EQSL, DIRECT WITH SASE OR BURO PLEASE", "mqsl": "1", "bio": "900" }, "notes": [] });
        c.execute(
            "INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, '2025-06-01T00:00:00.000Z', 1, ?)",
            params![call(n), source, data.to_string()],
        )
        .unwrap();
    }
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS qsl_bio (call TEXT PRIMARY KEY, fetched_at TEXT NOT NULL, biodate TEXT NOT NULL DEFAULT '', text TEXT NOT NULL DEFAULT '', sentences TEXT NOT NULL DEFAULT '[]')",
    )
    .unwrap();
    for i in 0..BIOS {
        c.execute(
            "INSERT INTO qsl_bio (call, fetched_at, sentences) VALUES (?, '2025-06-01T00:00:00.000Z', ?)",
            params![call(i), json!(["I reply to all paper QSL cards sent direct.", "LoTW is uploaded weekly."]).to_string()],
        )
        .unwrap();
    }
    c.execute_batch("COMMIT").unwrap();
}

/// The second program: takes the log, waiting 40 ms, every 5 ms. `writes`: it commits a row of its own each time, so
/// every change finds the log changed since it was planned and has to check, with the log taken, what it was based on.
struct Other {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<(u32, Duration)>,
}

fn other(db: PathBuf, writes: bool) -> Other {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let thread = std::thread::spawn(move || {
        let c = Connection::open(&db).unwrap();
        c.busy_timeout(Duration::from_millis(40)).unwrap();
        let (mut refused, mut longest) = (0, Duration::ZERO);
        let mut since: Option<Instant> = None;
        while !s.load(Ordering::Relaxed) {
            let asked = Instant::now();
            let take = if writes {
                "BEGIN IMMEDIATE; INSERT OR REPLACE INTO state (k, v) VALUES ('speed.other', random()); COMMIT"
            } else {
                "BEGIN IMMEDIATE; ROLLBACK"
            };
            if c.execute_batch(take).is_ok() {
                if let Some(t) = since.take() {
                    longest = longest.max(t.elapsed());
                }
            } else {
                let _ = c.execute_batch("ROLLBACK");
                refused += 1;
                since.get_or_insert(asked);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (refused, longest)
    });
    Other { stop, thread }
}

impl Other {
    fn end(self) -> (u32, Duration) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

struct Run {
    client: reqwest::Client,
    port: u16,
    db: PathBuf,
    writes: bool,
    table: Vec<(String, u128, u32, u128)>,
}

impl Run {
    async fn send(&self, method: &str, path: &str, ct: &str, body: Vec<u8>) -> Value {
        let r = self
            .client
            .request(
                method.parse().unwrap(),
                format!("http://127.0.0.1:{}/api/qsl/desk/{path}", self.port),
            )
            .header("X-W1GIV", "1")
            .header("Content-Type", ct)
            .body(body)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let v: Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null);
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }
    /// Time one action, or several one after another, with the other program running.
    async fn measure(
        &mut self,
        name: &str,
        calls: Vec<(&str, String, &str, Vec<u8>)>,
    ) -> Vec<Value> {
        let o = other(self.db.clone(), self.writes);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let t = Instant::now();
        let mut out = vec![];
        for (m, p, ct, b) in calls {
            out.push(self.send(m, &p, ct, b).await);
        }
        let took = t.elapsed();
        let (refused, longest) = o.end();
        self.table
            .push((name.into(), took.as_millis(), refused, longest.as_millis()));
        out
    }
}

fn picture(n: usize, size: usize) -> Vec<u8> {
    let mut b = vec![0xff, 0xd8, 0xff, 0xe0];
    b.extend(n.to_le_bytes());
    b.resize(size, (n % 251) as u8);
    b
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "heavy: a measurement, run it by name"]
async fn no_change_keeps_the_log_for_40_ms() {
    let work = tempfile::tempdir().unwrap();
    let db = work.path().join("w1giv.sqlite");
    let made = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("make-db.ts"))
        .arg(&db)
        .current_dir(root())
        .status()
        .unwrap();
    assert!(made.success());
    let lic = work.path().join("licences");
    licences(&lic);
    seed(&Connection::open(&db).unwrap());
    let env: HashMap<String, String> = [
        ("W1GIV_DATA", work.path().to_str().unwrap()),
        ("W1GIV_DB", db.to_str().unwrap()),
        (
            "W1GIV_STATIONS",
            root().join("test/fixtures/stations.yaml").to_str().unwrap(),
        ),
        ("W1GIV_APP_ROOT", root().to_str().unwrap()),
        ("W1GIV_LICENSES_DIR", lic.to_str().unwrap()),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z"),
        ("W1GIV_DXCLUSTER", "off"),
        ("W1GIV_RBN", "0"),
        ("W1GIV_POTA", "0"),
        ("W1GIV_CALLOOK", "off"),
        ("W1GIV_CTY_URL", "off"),
        ("W1GIV_WSJTX_PORT", "off"),
        ("W1GIV_PSK_MQTT", "off"),
        ("W1GIV_PSK_URL", "http://127.0.0.1:9"),
        ("W1GIV_SOLAR_URL", "http://127.0.0.1:9"),
        ("SATS_TLE_URL", "http://127.0.0.1:9"),
        ("SATS_TX_URL", "off"),
        ("LOTW_BASE_URL", "http://127.0.0.1:9"),
        ("W1GIV_QRZ_XML_URL", "http://127.0.0.1:9"),
        ("W1GIV_QSL_FETCH", "off"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let o = Options {
        env,
        ts_url: "http://127.0.0.1:9".into(),
        app_root: root(),
    };
    let (addr, task) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let _server = harness::Server(task);
    let mut run = Run {
        client: reqwest::Client::builder()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .build()
            .unwrap(),
        port: addr.port(),
        db: db.clone(),
        writes: std::env::var("W1GIV_SPEED_WRITES").is_ok(),
        table: vec![],
    };
    let json_body = |v: Value| v.to_string().into_bytes();
    // the tables are made by the first request; the licence files are still unread after it
    run.send("GET", "settings", "application/json", vec![])
        .await;
    let queue = |from: usize, n: usize| {
        json_body(json!({ "calls": (from..from + n).map(call).collect::<Vec<_>>() }))
    };
    run.measure(
        "first change after start (cold licence files)",
        vec![("POST", "queue".into(), "application/json", queue(0, 1))],
    )
    .await;
    run.measure(
        "same, warm",
        vec![("POST", "queue".into(), "application/json", queue(1, 1))],
    )
    .await;
    let q = run
        .measure(
            "queue 100",
            vec![("POST", "queue".into(), "application/json", queue(10, 100))],
        )
        .await;
    let more = run
        .send("POST", "queue", "application/json", queue(110, 50))
        .await;
    let ids: Vec<i64> = [&q[0], &more]
        .iter()
        .flat_map(|v| {
            v["queued"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["cardId"].as_i64().unwrap())
        })
        .collect();
    let one = ids[0];
    run.measure(
        "mail 150",
        vec![(
            "POST",
            "mail".into(),
            "application/json",
            json_body(json!({ "ids": ids })),
        )],
    )
    .await;
    run.measure(
        "edit one card",
        vec![(
            "PUT",
            format!("card/{one}"),
            "application/json",
            json_body(json!({ "remark": "Thanks" })),
        )],
    )
    .await;
    run.measure(
        "their card came",
        vec![(
            "POST",
            "received".into(),
            "application/json",
            json_body(json!({ "cardId": one })),
        )],
    )
    .await;
    run.measure(
        "mark",
        vec![(
            "PUT",
            "mark".into(),
            "application/json",
            json_body(json!({ "call": call(200), "mark": "no" })),
        )],
    )
    .await;
    let many = (0..30)
        .map(|i| {
            (
                "POST",
                format!("files?kind=front&name=f{i}.jpg&call={}", call(300 + i)),
                "application/octet-stream",
                picture(i, 4_000_000),
            )
        })
        .collect();
    run.measure("30 uploads of 4 MB", many).await;
    run.measure(
        "one 20 MB upload",
        vec![(
            "POST",
            "files?kind=front&name=big.jpg".into(),
            "application/octet-stream",
            picture(99, 20 * 1024 * 1024),
        )],
    )
    .await;

    println!("| action | time ms | refused | longest without the log ms |");
    println!("|---|---|---|---|");
    for (name, took, refused, longest) in &run.table {
        println!("| {name} | {took} | {refused} | {longest} |");
    }
    let worst: Vec<_> = run
        .table
        .iter()
        .filter(|r| r.2 > 0)
        .map(|r| r.0.clone())
        .collect();
    assert!(
        worst.is_empty(),
        "the other program was refused during: {worst:?}"
    );
}
