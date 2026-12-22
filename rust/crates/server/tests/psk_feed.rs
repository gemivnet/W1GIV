//! PSK Reporter in Rust (`W1GIV_RUST_OWNS=psk`) against the TypeScript loop, each with its own stand-in for
//! retrieve.pskreporter.info and for the MQTT feed: the same queries, the same subscription, the same rows stored and the
//! same `/api/psk`, errors included. The TypeScript server behind Rust is told it does not own the unit and must not
//! poll (its queries would show on Rust's stand-in). No network.
//!
//! Nothing is timed: the stand-in holds the eighth query, so the polling stops in a known state, and the feed says
//! nothing until the polling has. Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use axum::extract::{RawQuery, State};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use w1giv_server::{Options, serve};

#[path = "support/harness.rs"]
mod harness;
use harness::*;

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[derive(Default)]
struct Asked {
    /// The moment the reports are stamped from, the same for both sides.
    base: i64,
    queries: Vec<(String, String)>,
}

/// One report as PSK Reporter writes it.
fn report(attrs: &[(&str, String)]) -> String {
    let a: Vec<String> = attrs.iter().map(|(k, v)| format!("{k}=\"{v}\"")).collect();
    format!("  <receptionReport {} />\n", a.join(" "))
}

fn answer(query: &str, t: i64) -> String {
    let one = |rx: &str, snd: &str, rl: &str, sl: &str, snr: &str, at: i64, f: &str| {
        report(&[
            ("receiverCallsign", rx.into()),
            ("receiverLocator", rl.into()),
            ("senderCallsign", snd.into()),
            ("senderLocator", sl.into()),
            ("frequency", f.into()),
            ("flowStartSeconds", at.to_string()),
            ("mode", "Ft8".into()),
            ("sNR", snr.into()),
            ("receiverDXCC", "United States".into()),
        ])
    };
    let body = if query.starts_with("senderCallsign=") {
        // one receiver only, so the one asked on the transmit side is not left to chance
        one("k1via", "N0CALL", "FN42", "DM79", "-7", t - 100, "14074500")
            + &one("k1via", "N0CALL", "FN42", "DM79", "", t - 160, "14074501")
            + &one("k1via", "N0CALL", "", "DM79", "-3", t - 700, "7074500")
            + &one("", "N0CALL", "FN42", "DM79", "-3", t, "14074500")
            + "<receptionReport receiverCallsign=\"K9NOTIME\" frequency=\"14074000\"/>\n"
            + "<receptionReport receiverCallsign=\"K1VIA\" flowStartSeconds=\"1000\" frequency=\"abc\" sNR=\"x\"/>\n"
    } else if query.starts_with("receiverCallsign=") {
        one(
            "K1VIA",
            "K0NEAR",
            "FN42",
            "dm79aa",
            "-12",
            t - 90,
            "14074900",
        ) + &one("K1VIA", "K0FAR", "FN42", "EM12", "-12", t - 80, "14074900")
            + &one("K1VIA", "N0CALL", "FN42", "DM79", "-12", t - 70, "14074900")
            + &one("K1VIA", "K0MUTE", "FN42", "DM79", "", t - 1200, "14074900")
            + &one(
                "K1VIA",
                "K0NEAR",
                "FN42",
                "DM79",
                "-12.5",
                t - 60,
                "14074900.5",
            )
    } else {
        one(
            "K0EARS",
            "K1DX",
            "DM79bb",
            "FN42",
            "-15",
            t - 50,
            "14075000",
        ) + &one("K0AWAY", "K1DX", "EM12", "FN42", "-15", t - 40, "14075000")
            + &one("N0CALL", "K1DX", "DM79", "FN42", "-15", t - 30, "14075000")
            + &one("K0EARS", "", "DM79", "FN42", "-15", t - 30, "14075000")
    };
    format!(
        "<?xml version=\"1.0\"?>\n<receptionReports currentSeconds=\"{t}\">\n{body}</receptionReports>\n"
    )
}

async fn reporter(
    State(seen): State<Arc<Mutex<Asked>>>,
    headers: axum::http::HeaderMap,
    RawQuery(q): RawQuery,
) -> (axum::http::StatusCode, String) {
    let q = q.unwrap_or_default();
    let n = {
        let mut s = seen.lock().unwrap();
        let agent = headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        s.queries.push((q.clone(), agent));
        s.queries.len()
    };
    let ok = axum::http::StatusCode::OK;
    match n {
        1..=5 => (ok, answer(&q, seen.lock().unwrap().base)),
        6 => (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy".into()),
        7 => (ok, "<html>\n\n  <body>Too   many queries, sorry. Too many queries, sorry. Too many queries, sorry.</body></html>".into()),
        _ => {
            tokio::time::sleep(Duration::from_secs(600)).await;
            (ok, String::new())
        }
    }
}

enum Say {
    Publish(Vec<String>),
    Close,
}

#[derive(Default)]
struct Heard {
    subscribed: Vec<Vec<u8>>,
}

/// An MQTT broker for one client: accepts, takes the subscription, then says what the test tells it.
async fn broker(
    listener: tokio::net::TcpListener,
    heard: Arc<Mutex<Heard>>,
    mut say: tokio::sync::mpsc::UnboundedReceiver<Say>,
) {
    let Ok((mut s, _)) = listener.accept().await else {
        return;
    };
    let mut parser = w1giv_core::psk::mqtt::Parser::default();
    let mut buf = [0u8; 4096];
    'joined: loop {
        let n = s.read(&mut buf).await.unwrap();
        if n == 0 {
            return;
        }
        for p in parser.push(&buf[..n]).unwrap() {
            if p.kind == 1 {
                s.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            } else if p.kind == 8 {
                heard.lock().unwrap().subscribed.push(p.body.clone());
                s.write_all(&[0x90, 5, 0, 1, 0, 0, 0]).await.unwrap();
                break 'joined;
            }
        }
    }
    // pings are read and dropped: a close with them unread would reset the connection
    let (mut from, mut s) = s.into_split();
    let reading = tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while from.read(&mut buf).await.is_ok_and(|n| n > 0) {}
    });
    while let Some(m) = say.recv().await {
        match m {
            Say::Publish(list) => {
                let mut out = vec![];
                for payload in list {
                    let topic = b"pskr/filter/v2/x";
                    let mut body = (topic.len() as u16).to_be_bytes().to_vec();
                    body.extend_from_slice(topic);
                    body.extend_from_slice(payload.as_bytes());
                    out.extend(w1giv_core::psk::mqtt::packet(0x30, &body));
                }
                s.write_all(&out).await.unwrap();
            }
            Say::Close => break,
        }
    }
    // both halves are dropped, so the connection closes
    reading.abort();
    let _ = reading.await;
}

fn spots(t: i64) -> Vec<String> {
    let spot = |sc: &str, rc: &str, f: Value, at: Value, rp: Value, sl: &str, md: &str| {
        json!({ "sc": sc, "rc": rc, "f": f, "t": at, "rp": rp, "sl": sl, "rl": "EM12ab34cdXX", "md": md }).to_string()
    };
    let f20 = json!(14_074_321);
    let mut out = vec![
        spot(
            "n0call",
            "g4abc",
            f20.clone(),
            json!(t - 5),
            json!(-11.4),
            "DM79",
            "ft8",
        ),
        spot(
            "N0CALL",
            "DL1ABC",
            json!("7074321.6"),
            json!(t - 6),
            Value::Null,
            "DM79",
            "a very long mode name",
        ),
        spot(
            "K0NBR",
            "DL1ABC",
            f20.clone(),
            json!(t - 7),
            json!(-9),
            "dm79xx",
            "FT8",
        ),
        // a neighbor on a band we are not on, one with no report, one from another square
        spot(
            "K0NBR",
            "DL1ABC",
            json!(7_074_000),
            json!(t - 8),
            json!(-9),
            "DM79",
            "FT8",
        ),
        spot(
            "K0NBR",
            "F5ABC",
            f20.clone(),
            json!(t - 9),
            Value::Null,
            "DM79",
            "FT8",
        ),
        spot(
            "K0NBR",
            "F5ABC",
            f20.clone(),
            json!(t - 10),
            json!(-9),
            "DN70",
            "FT8",
        ),
        // refused: a short call, no frequency, too old, too new, a report past 60 dB, a frequency in no band
        spot(
            "K0",
            "F5ABC",
            f20.clone(),
            json!(t),
            json!(-9),
            "DM79",
            "FT8",
        ),
        spot(
            "N0CALL",
            "F5AAA",
            json!(0),
            json!(t),
            json!(-9),
            "DM79",
            "FT8",
        ),
        spot(
            "N0CALL",
            "F5AAB",
            f20.clone(),
            json!(t - 90_000),
            json!(-9),
            "DM79",
            "FT8",
        ),
        spot(
            "N0CALL",
            "F5AAC",
            f20.clone(),
            json!(t + 900),
            json!(-9),
            "DM79",
            "FT8",
        ),
        spot(
            "N0CALL",
            "F5AAD",
            f20.clone(),
            json!(t),
            json!(-61),
            "DM79",
            "FT8",
        ),
        spot(
            "N0CALL",
            "F5AAE",
            json!(11_000_000),
            json!(t),
            json!(-9),
            "DM79",
            "FT8",
        ),
        "not json".into(),
        "null".into(),
        "[1,2]".into(),
    ];
    // a burst of more than two transactions' worth: all of it is kept
    for i in 0..750 {
        out.push(spot(
            "N0CALL",
            &format!("K{}AA{}", i % 10, i / 10),
            f20.clone(),
            json!(t - 12),
            json!(-1),
            "DM79",
            "FT8",
        ));
    }
    // the very last: once it is stored, everything before it is
    out.push(spot(
        "N0CALL",
        "K9LAST",
        f20.clone(),
        json!(t - 11),
        json!(60),
        "DM79",
        "FT8",
    ));
    out
}

struct Side {
    seen: Arc<Mutex<Asked>>,
    heard: Arc<Mutex<Heard>>,
    say: tokio::sync::mpsc::UnboundedSender<Say>,
    env: BTreeMap<String, String>,
}

async fn stand_ins(base: i64) -> Side {
    let seen = Arc::new(Mutex::new(Asked {
        base,
        queries: vec![],
    }));
    let http = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/query", http.local_addr().unwrap());
    let router = axum::Router::new()
        .route("/query", axum::routing::get(reporter))
        .with_state(seen.clone());
    tokio::spawn(async move { axum::serve(http, router).await.unwrap() });
    let mqtt = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = mqtt.local_addr().unwrap().to_string();
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (say, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(broker(mqtt, heard.clone(), rx));
    let mut env = BTreeMap::new();
    for (k, v) in [
        ("W1GIV_PSK_URL", url),
        ("W1GIV_PSK_MQTT", at),
        ("W1GIV_PSK_FIRST_MS", "1500".into()),
        ("W1GIV_PSK_EVERY_MS", "200".into()),
        ("W1GIV_WSPR_POLL", "off".into()),
        ("W1GIV_FAKE_NOW", String::new()),
        ("W1GIV_SEED_FEATURES", "psk".into()),
    ] {
        env.insert(k.to_string(), v);
    }
    Side {
        seen,
        heard,
        say,
        env,
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "waited for {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn psk(client: &reqwest::Client, port: u16, q: &str) -> String {
    let r = client
        .get(format!("http://127.0.0.1:{port}/api/psk{q}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    mask(&r.text().await.unwrap())
}

async fn alike(client: &reqwest::Client, a: u16, b: u16, step: &str) -> Value {
    for q in ["", "?minutes=10080", "?minutes=10080&band=20M&mode=ft8"] {
        let (x, y) = (psk(client, a, q).await, psk(client, b, q).await);
        assert_eq!(x, y, "{step} /api/psk{q}");
    }
    serde_json::from_str(&psk(client, b, "").await).unwrap()
}

fn rows(db: &Path, sql: &str) -> Vec<String> {
    let c = Connection::open(db).unwrap();
    let mut st = c.prepare(sql).unwrap();
    let n = st.column_count();
    st.query_map([], |r| {
        Ok((0..n)
            .map(|i| match r.get_ref(i).unwrap() {
                // no moment is stored as text here, and masking thousands of texts takes minutes
                rusqlite::types::ValueRef::Text(t) => format!("s:{}", String::from_utf8_lossy(t)),
                v => canon(v),
            })
            .collect::<Vec<_>>()
            .join("|"))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rust_polling_and_live_feed_do_what_the_typescript_ones_do() {
    if std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1") {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = work.path().join("seed.sqlite");
    let status = std::process::Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("perf-seed.ts"))
        .args([baseline.as_os_str(), std::ffi::OsStr::new("100")])
        .current_dir(root())
        .status()
        .unwrap();
    assert!(status.success());
    let t0 = now_s();
    {
        // we are on 20 m, and only there
        let c = Connection::open(&baseline).unwrap();
        c.execute("INSERT INTO perf_tx (start, end, band, freq, mode, msg) VALUES (?, ?, '20M', 14074000, 'FT8', '')", [(t0 - 60) * 1000, (t0 - 47) * 1000]).unwrap();
        c.execute("INSERT INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, '20M', 14074000, 'FT8', 'K1DX', 'FN42', -5, 0)", [(t0 - 60) * 1000]).unwrap();
    }
    let side = |name: &str| {
        let d = work.path().join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::copy(&baseline, d.join("w1giv.sqlite")).unwrap();
        d
    };
    let (ts_dir, rust_dir) = (side("ts"), side("rust"));
    let (a, b) = (stand_ins(t0).await, stand_ins(t0).await);
    let reference = start_ts(&ts_dir, true, &a.env);
    let mut env = b.env.clone();
    env.insert("W1GIV_RUST_OWNS".into(), "psk".into());
    env.insert("W1GIV_RUST_URL".into(), "http://127.0.0.1:9".into());
    let behind = start_ts(&rust_dir, true, &env);
    let mut o: HashMap<String, String> = env.clone().into_iter().collect();
    for (k, v) in [
        ("W1GIV_DATA", rust_dir.to_string_lossy().into_owned()),
        ("W1GIV_DB", behind.db.to_string_lossy().into_owned()),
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
        ts_url: format!("http://127.0.0.1:{}", behind.port),
        app_root: root(),
    };
    let (addr, task) = serve(&opts, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let port = addr.port();
    let client = reqwest::Client::new();

    until("the eighth query of each", || {
        a.seen.lock().unwrap().queries.len() >= 8 && b.seen.lock().unwrap().queries.len() >= 8
    })
    .await;
    let said = |s: &Side| s.seen.lock().unwrap().queries.clone();
    assert_eq!(said(&a), said(&b), "the queries");
    assert_eq!(said(&b).len(), 8, "the server behind polls as well");
    until("both subscribed", || {
        !a.heard.lock().unwrap().subscribed.is_empty()
            && !b.heard.lock().unwrap().subscribed.is_empty()
    })
    .await;
    assert_eq!(
        a.heard.lock().unwrap().subscribed,
        b.heard.lock().unwrap().subscribed
    );
    let v = alike(&client, reference.port, port, "after the polling").await;
    assert_eq!(v["error"], json!("PSK Reporter answered HTTP 503"));
    assert!(
        v["neighbours"]["error"]
            .as_str()
            .unwrap()
            .starts_with("PSK Reporter sent something else: <html> <body>Too many"),
        "{}",
        v["neighbours"]
    );
    assert_eq!(v["live"]["connected"], json!(true));

    for s in [&a, &b] {
        s.say.send(Say::Publish(spots(t0))).ok().unwrap();
    }
    let kept = |db: &Path| {
        !rows(
            db,
            "SELECT rx_call FROM psk_reports WHERE rx_call = 'K9LAST'",
        )
        .is_empty()
    };
    until("the spots stored", || {
        kept(&reference.db) && kept(&behind.db)
    })
    .await;
    let v = alike(&client, reference.port, port, "after the feed").await;
    assert!(v["live"]["lastMessage"].is_string());
    for sql in [
        "SELECT * FROM psk_reports ORDER BY rx_call, freq, at",
        "SELECT * FROM psk_ref_tx ORDER BY band, rx_call, ref_call, snr, freq",
        "SELECT * FROM psk_ref_rx ORDER BY band, sender, rx_call, snr",
        "SELECT kind, band, via, from_s, rows FROM psk_ref_cov ORDER BY kind, band, from_s",
    ] {
        assert_eq!(rows(&reference.db, sql), rows(&behind.db, sql), "{sql}");
    }
    let n = |db: &Path| rows(db, "SELECT COUNT(*) FROM psk_reports");
    assert_eq!(n(&reference.db), n(&behind.db));

    // another program holds the write lock: what arrives waits (up to 20,000 spots) and is stored once the lock is gone
    let stored = |db: &Path| {
        rows(db, "SELECT COUNT(*) FROM psk_reports")[0][1..]
            .parse::<i64>()
            .unwrap()
    };
    let before = stored(&reference.db);
    assert_eq!(before, stored(&behind.db));
    let locks: Vec<Connection> = [&reference.db, &behind.db]
        .iter()
        .map(|db| {
            let c = Connection::open(db).unwrap();
            c.busy_timeout(Duration::from_secs(30)).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            c
        })
        .collect();
    let many: Vec<String> = (0..20_100)
        .map(|i| {
            json!({ "sc": "N0CALL", "rc": "W0MANY", "f": 14_000_000 + i, "t": t0 - 20, "rp": -3, "sl": "DM79", "rl": "EM12", "md": "FT8" }).to_string()
        })
        .collect();
    for s in [&a, &b] {
        s.say.send(Say::Publish(many.clone())).ok().unwrap();
    }
    // the one wait on the clock here: nothing shows from outside that a turn has met the lock (they are 2 s apart)
    tokio::time::sleep(Duration::from_secs(10)).await;
    for c in locks {
        c.execute_batch("ROLLBACK").unwrap();
    }
    until("the queued spots stored", || {
        stored(&reference.db) >= before + 20_000 && stored(&behind.db) >= before + 20_000
    })
    .await;
    // and no more than that: two further turns add nothing
    tokio::time::sleep(Duration::from_secs(5)).await;
    let last = "SELECT MAX(freq), COUNT(*) FROM psk_reports WHERE rx_call = 'W0MANY'";
    assert_eq!(rows(&reference.db, last), vec!["i14019999|i20000"]);
    assert_eq!(rows(&behind.db, last), vec!["i14019999|i20000"]);
    alike(&client, reference.port, port, "after the lock").await;

    for s in [&a, &b] {
        s.say.send(Say::Close).ok().unwrap();
    }
    let started = Instant::now();
    loop {
        let x: Value = serde_json::from_str(&psk(&client, reference.port, "").await).unwrap();
        let y: Value = serde_json::from_str(&psk(&client, port, "").await).unwrap();
        if x["live"]["connected"] == json!(false) && y["live"]["connected"] == json!(false) {
            assert_eq!(x["live"], y["live"]);
            assert_eq!(y["live"]["error"], json!("connection closed"));
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    task.abort();
}
