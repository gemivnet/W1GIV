//! The CelesTrak and SatNOGS fetches in Rust (`W1GIV_RUST_OWNS=sats`) against the TypeScript loop, with a fake feed
//! only: the same requests (count, order, headers), the same answers of `/api/sats` and the passes, the same
//! `/api/health` entries and the same tables, in the error cases too. The TypeScript server behind Rust is told it does
//! not own the loop and must not start it (its fetches would show in the feed's log).
//!
//! Nothing is timed: each side is asked once its log shows the state the step waits for, and the waits between fetches
//! are long (seconds) next to a request, so a loaded machine only makes the test slower. Needs `tsx` and `node`;
//! `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};
use w1giv_server::{Options, serve};

#[path = "support/feedtest.rs"]
mod feedtest;
#[path = "support/harness.rs"]
mod harness;
use feedtest::start_fake;
use harness::*;

const TLE: &str = "ISS (ZARYA)\r
1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993\r
2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736\r
SAUDISAT 1C (SO-50)
1 27607U 02058C   26341.97679363  .00001109  00000+0  14808-3 0  9997
2 27607  64.5526 311.1533 0065983 230.2116 129.3170 14.83390102290235
garbage line
";

/// Rows as SatNOGS could send them: good ones, dead ones, odd types, and text that needs escaping.
const TX: &str = r#"[
 {"uuid":"a","alive":true,"status":"active","norad_cat_id":25544,"type":"Transceiver","service":"Amateur","description":"Mode V/U FM \"Voice\" \u00e9\u2028\u0001 CTCSS 67.0 Hz","uplink_low":145990000,"uplink_high":null,"uplink_mode":"FM","downlink_low":437800000,"downlink_high":null,"mode":"FM","invert":false},
 {"uuid":7,"alive":true,"status":"active","norad_cat_id":27607,"type":null,"service":["x",null,"y"],"description":{"a":1},"uplink_low":145850000.5,"uplink_high":0,"uplink_mode":"","downlink_low":"436795000","downlink_high":1e21,"mode":"FM","invert":1},
 {"alive":true,"status":"active","norad_cat_id":27607,"downlink_low":436795000},
 {"uuid":"dead","alive":false,"status":"active","norad_cat_id":27607},
 {"uuid":"off","alive":true,"status":"inactive","norad_cat_id":27607},
 {"uuid":"text","alive":true,"status":"active","norad_cat_id":"27607"},
 null, 5, "x", []
]"#;

enum Step {
    /// Until the query finds a row.
    Until(&'static str),
    /// Let this long pass (for "nothing more is fetched").
    Idle(u64),
    Ask(&'static str),
}

struct Sc {
    name: &'static str,
    /// The bodies of the fake's two rules (`n` is the number of the request).
    tle: String,
    tx: String,
    env: Vec<(&'static str, String)>,
    prep: Vec<(String, String)>,
    steps: Vec<Step>,
}

struct Run {
    answers: Vec<(u16, String)>,
    feed: Vec<String>,
    health: Vec<Value>,
    tables: Vec<Vec<String>>,
}

/// Each side has its own fake feed: its port is not part of the comparison.
fn unport(s: &str, base: &str) -> String {
    s.replace(base.trim_start_matches("http://"), "<feed>")
}

fn found(db: &Path, sql: &str) -> bool {
    let Ok(c) = Connection::open(db) else {
        return false;
    };
    let _ = c.busy_timeout(Duration::from_secs(5));
    c.query_row(sql, [], |_| Ok(())).is_ok()
}

async fn run_side(rust: bool, s: &Sc, baseline: &Path, work: &Path) -> Run {
    let dir = work.join(s.name).join(if rust { "rust" } else { "ts" });
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("w1giv.sqlite");
    std::fs::copy(baseline, &db).unwrap();
    {
        let c = Connection::open(&db).unwrap();
        for (k, v) in &s.prep {
            c.execute("INSERT INTO sats_meta (key, value) VALUES (?, ?)", [k, v])
                .unwrap();
        }
    }
    std::fs::write(
        dir.join("script.json"),
        json!({ "rules": [
            { "when": "req.path === '/tle'", "reply": s.tle },
            { "when": "req.path === '/tx'", "reply": s.tx },
        ] })
        .to_string(),
    )
    .unwrap();
    let log = dir.join("feed.log");
    let fake = start_fake(&log, &dir.join("script.json"));
    let base = format!("http://127.0.0.1:{}", fake.port);
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("SATS_TLE_URL", format!("{base}/tle")),
        ("SATS_TX_URL", format!("{base}/tx")),
        ("W1GIV_SATS_EVERY_MS", "100".into()),
        ("W1GIV_SATS_RETRY_MS", "8000".into()),
        ("W1GIV_FAKE_NOW", "2026-12-08T12:00:00Z".into()),
        ("W1GIV_SEED_FEATURES", "sats".into()),
    ] {
        env.insert(k.into(), v);
    }
    for (k, v) in &s.env {
        env.insert((*k).into(), v.clone());
    }
    let mut task = None;
    let ts;
    let port = if rust {
        env.insert("W1GIV_RUST_OWNS".into(), "sats".into());
        env.insert("W1GIV_RUST_URL".into(), "http://127.0.0.1:9".into());
        ts = start_ts(&dir, true, &env);
        let mut o: HashMap<String, String> = env.clone().into_iter().collect();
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
            ("TZ", "America/Denver".to_string()),
        ] {
            o.insert(k.into(), v);
        }
        let opts = Options {
            env: o,
            ts_url: format!("http://127.0.0.1:{}", ts.port),
            app_root: root(),
        };
        let (addr, t) = serve(&opts, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        task = Some(t);
        addr.port()
    } else {
        ts = start_ts(&dir, true, &env);
        ts.port
    };
    let client = reqwest::Client::new();
    let get = async |path: &str| {
        let r = client
            .get(format!("http://127.0.0.1:{port}{path}"))
            .header("X-W1GIV", "1")
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    };
    let (mut answers, mut health) = (vec![], vec![]);
    for step in &s.steps {
        match step {
            Step::Until(sql) => {
                let t0 = Instant::now();
                while !found(&db, sql) {
                    assert!(
                        t0.elapsed() < Duration::from_secs(90),
                        "{} ({}): never saw {sql}",
                        s.name,
                        if rust { "Rust" } else { "TypeScript" }
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                // the loop finishes what it is at (the passes it computes after a fetch)
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Step::Idle(ms) => tokio::time::sleep(Duration::from_millis(*ms)).await,
            Step::Ask(path) => {
                let (status, body) = get(path).await;
                answers.push((status, unport(&mask(&body), &base)));
                let (_, h) = get("/api/health").await;
                let h: Value = serde_json::from_str(&h).unwrap_or(Value::Null);
                let mine: Vec<Value> = h["feeds"]
                    .as_array()
                    .map(|f| {
                        f.iter()
                            .filter(|x| x["id"] == "tle" || x["id"] == "satnogs")
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(mine.len(), 2, "health entries: {h}");
                health.push(
                    serde_json::from_str(&unport(&mask(&json!(mine).to_string()), &base)).unwrap(),
                );
            }
        }
    }
    let feed: Vec<String> = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(|l| unport(&mask(l), &base))
        .collect();
    drop((fake, ts));
    if let Some(t) = task {
        t.abort();
    }
    // a loop of the Rust side ends with its server
    tokio::time::sleep(Duration::from_millis(400)).await;
    let c = Connection::open(&db).unwrap();
    let tables = [
        "SELECT norad, name, line1, line2, fetched_at FROM sats_tle ORDER BY norad",
        "SELECT uuid, norad, data FROM sats_tx ORDER BY uuid",
        "SELECT key, value FROM sats_meta ORDER BY key",
    ]
    .iter()
    .map(|sql| {
        let mut st = c.prepare(sql).unwrap();
        let n = st.column_count();
        st.query_map([], |r| {
            let row = (0..n)
                .map(|i| canon(r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|");
            Ok(unport(&row, &base))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    })
    .collect();
    Run {
        answers,
        feed,
        health,
        tables,
    }
}

fn body(text: &str) -> String {
    format!(
        "return {{ body: {} }};",
        serde_json::to_string(text).unwrap()
    )
}

const BOTH_OK: &str = "SELECT 1 FROM sats_meta a, sats_meta b WHERE a.key = 'tle_fetched' AND b.key = 'tx_fetched' \
    AND NOT EXISTS (SELECT 1 FROM sats_meta WHERE key LIKE '%_error' AND value <> '') \
    AND EXISTS (SELECT 1 FROM sats_meta WHERE key = 'tx_error')";
const BOTH_FAILED: &str = "SELECT 1 FROM sats_meta a, sats_meta b WHERE a.key = 'tle_error' AND a.value <> '' AND b.key = 'tx_error' AND b.value <> ''";

fn asks() -> Vec<Step> {
    vec![
        Step::Ask("/api/sats"),
        Step::Ask("/api/sats/passes?hours=30"),
        Step::Ask("/api/sats/next?active=0&minEl=0"),
    ]
}

fn scenarios() -> Vec<Sc> {
    let sc = |name, tle: String, tx: String, steps: Vec<Step>| Sc {
        name,
        tle,
        tx,
        env: vec![],
        prep: vec![],
        steps,
    };
    let steps = |first: Vec<Step>| {
        let mut v = first;
        v.extend(asks());
        v
    };
    let mut v = vec![];

    // 1. both work; nothing is due again however often the loop looks
    let mut s = steps(vec![Step::Until(BOTH_OK)]);
    s.push(Step::Idle(1500));
    v.push(sc("steady", body(TLE), body(TX), s));

    // 2. both fail, then both work
    let mut s = steps(vec![Step::Until(BOTH_FAILED)]);
    s.extend(steps(vec![Step::Until(BOTH_OK)]));
    v.push(sc(
        "fails-and-recovers",
        format!(
            "if (n === 0) return {{ status: 500, body: 'boom' }}; {}",
            body(TLE)
        ),
        format!("if (n === 0) return {{ close: true }}; {}", body(TX)),
        s,
    ));

    // 3. garbage of several kinds: each error message is the TypeScript's
    for (name, tle, tx) in [
        (
            "html",
            body("<html>maintenance page long long</html>"),
            body("<html>maintenance page long long</html>"),
        ),
        ("empty", body(""), body("")),
        ("nothing-usable", body("1 2\n3 4\n5 6\n"), body("[]")),
        ("not-a-list", body("hello"), body("{\"detail\":\"nope\"}")),
        (
            "cut-json",
            "return { status: 404, body: 'gone' };".to_string(),
            body("[{\"uuid\":\"a\",\"alive\":tru"),
        ),
        (
            "bad-json",
            "return { cut: 'ISS (ZARYA)' };".to_string(),
            body("\u{feff}[{\"a\":1,}]"),
        ),
        (
            "unterminated",
            "return { status: 301, body: '' };".to_string(),
            body("[{\"a\":\"b"),
        ),
    ] {
        v.push(sc(name, tle, tx, steps(vec![Step::Until(BOTH_FAILED)])));
    }

    // 4. one source works and the other does not; a byte order mark is dropped
    v.push(sc(
        "half",
        body(&format!("\u{feff}{TLE}")),
        "return { status: 502, body: 'x' };".into(),
        steps(vec![Step::Until(
            "SELECT 1 FROM sats_meta a, sats_meta b WHERE a.key = 'tle_fetched' AND b.key = 'tx_error' AND b.value <> ''",
        )]),
    ));

    // 5. stored copies that are fresh: nothing is fetched
    let mut s = steps(vec![Step::Idle(2500)]);
    s.push(Step::Idle(500));
    let mut fresh = sc("fresh-copy", body(TLE), body(TX), s);
    let now = w1giv_core::log::iso_from_ms(feedtest::now_ms());
    fresh.prep = vec![
        ("tle_fetched".into(), now.clone()),
        ("tx_fetched".into(), now),
    ];
    v.push(fresh);

    // 6. old copies: fetched at once
    let mut old = sc(
        "old-copy",
        body(TLE),
        body(TX),
        steps(vec![Step::Until(BOTH_OK)]),
    );
    old.prep = vec![
        ("tle_fetched".into(), "2026-01-01T00:00:00.000Z".into()),
        ("tx_fetched".into(), "2026-01-01T00:00:00.000Z".into()),
    ];
    v.push(old);

    // 7. tried a moment ago: not tried again yet; then the hour is over
    let mut tried = sc(
        "tried",
        body(TLE),
        body(TX),
        steps(vec![Step::Idle(1500), Step::Until(BOTH_OK)]),
    );
    tried.env = vec![("W1GIV_SATS_RETRY_MS", "12000".into())];
    let now = w1giv_core::log::iso_from_ms(feedtest::now_ms() + 3_600_000);
    tried.prep = vec![("tx_tried".into(), now)];
    tried.steps = steps(vec![
        Step::Until("SELECT 1 FROM sats_meta WHERE key = 'tle_fetched'"),
        Step::Idle(1000),
    ]);
    v.push(tried);

    // 8. no transmitters wanted
    let mut off = sc(
        "tx-off",
        body(TLE),
        body(TX),
        steps(vec![
            Step::Until("SELECT 1 FROM sats_meta WHERE key = 'tle_error'"),
            Step::Idle(1000),
        ]),
    );
    off.env = vec![("SATS_TX_URL", "off".into())];
    v.push(off);

    // 9. elements that get old again are fetched again, and the passes follow (the third answer is another set)
    let one = "ISS (ZARYA)\n1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993\n2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736\n";
    let mut again = sc(
        "again",
        format!("if (n === 0) {} {}", body(one), body(TLE)),
        body(TX),
        vec![],
    );
    again.env = vec![
        ("W1GIV_SATS_TLE_EVERY_MS", "10000".into()),
        ("W1GIV_SATS_TX_EVERY_MS", "3600000".into()),
        ("W1GIV_SATS_RETRY_MS", "10000".into()),
    ];
    let mut s = steps(vec![Step::Until(BOTH_OK)]);
    s.extend(steps(vec![Step::Until(
        "SELECT 1 FROM sats_tle WHERE norad = 27607",
    )]));
    again.steps = s;
    v.push(again);
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_fetches_and_answers_like_the_typescript_loop() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the satellite feed test did NOT run");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let seed = work.path().join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    let baseline = {
        let ts = start_ts(&seed, false, &BTreeMap::new());
        ts.db.clone()
    };
    let only = std::env::var("W1GIV_FEED_ONLY").ok();
    let (mut ran, mut requests, mut answers) = (0, 0, 0);
    let mut why = vec![];
    for s in scenarios() {
        if only.as_deref().is_some_and(|o| o != s.name) {
            continue;
        }
        let (ts, rs) = tokio::join!(
            run_side(false, &s, &baseline, work.path()),
            run_side(true, &s, &baseline, work.path())
        );
        ran += 1;
        requests += rs.feed.len();
        answers += rs.answers.len();
        if ts.answers != rs.answers {
            let i = (0..ts.answers.len())
                .find(|i| ts.answers.get(*i) != rs.answers.get(*i))
                .unwrap();
            why.push(format!(
                "{}: answer {i}:\n  TypeScript {:.600?}\n  Rust       {:.600?}",
                s.name,
                ts.answers[i],
                rs.answers.get(i)
            ));
        }
        if ts.feed != rs.feed {
            why.push(format!(
                "{}: the feed got\n  TypeScript {:?}\n  Rust       {:?}",
                s.name, ts.feed, rs.feed
            ));
        }
        if ts.health != rs.health {
            why.push(format!(
                "{}: health\n  TypeScript {:?}\n  Rust       {:?}",
                s.name, ts.health, rs.health
            ));
        }
        if ts.tables != rs.tables {
            why.push(format!(
                "{}: tables\n  TypeScript {:?}\n  Rust       {:?}",
                s.name, ts.tables, rs.tables
            ));
        }
        if std::env::var("W1GIV_FEED_ONLY").is_ok() {
            eprintln!("{:?}\n{:?}", rs.answers, rs.tables);
        }
    }
    eprintln!(
        "sats feed: {ran} scenarios, {requests} requests to the feed, {answers} answers compared"
    );
    assert!(why.is_empty(), "{}", why.join("\n"));
}
