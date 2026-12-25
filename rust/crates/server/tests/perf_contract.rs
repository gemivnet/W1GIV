//! Station performance, the variants' writes, `/api/psk` and the heard layer of the map, TypeScript against Rust, on two
//! copies of one invented log: the status, headers and body of every request must be the same, then every table. At the
//! end the TypeScript server behind Rust is stopped: what Rust answers itself still matches, what it passes on answers
//! 502. Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use w1giv_server::{Options, serve};

#[path = "support/harness.rs"]
mod harness;
use harness::*;

#[derive(Clone)]
struct Req {
    method: &'static str,
    path: String,
    body: Option<String>,
    content_type: &'static str,
    /// Rust answers it itself (else it passes it to the TypeScript server).
    native: bool,
}

fn get(path: impl Into<String>, native: bool) -> Req {
    Req {
        method: "GET",
        path: path.into(),
        body: None,
        content_type: "application/json",
        native,
    }
}

fn write(method: &'static str, path: impl Into<String>, body: &str, native: bool) -> Req {
    Req {
        method,
        path: path.into(),
        body: Some(body.into()),
        content_type: "application/json",
        native,
    }
}

struct Answer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: String,
}

async fn ask(client: &reqwest::Client, port: u16, r: &Req) -> Answer {
    let mut b = client
        .request(
            r.method.parse().unwrap(),
            format!("http://127.0.0.1:{port}{}", r.path),
        )
        .header("Accept-Encoding", "gzip");
    if r.method != "GET" && r.method != "HEAD" {
        b = b
            .header("X-W1GIV", "1")
            .header("Content-Type", r.content_type);
    }
    if let Some(body) = &r.body {
        b = b.body(body.clone());
    }
    let res = b
        .send()
        .await
        .unwrap_or_else(|e| panic!("{} {}: {e}", r.method, r.path));
    let status = res.status().as_u16();
    let headers: BTreeMap<String, String> = res
        .headers()
        .iter()
        .filter(|(k, _)| {
            ![
                "date",
                "connection",
                "keep-alive",
                "content-length",
                "transfer-encoding",
            ]
            .contains(&k.as_str())
        })
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                v.to_str().unwrap_or("?").to_string(),
            )
        })
        .collect();
    let raw = res.bytes().await.unwrap();
    let mut body = Vec::new();
    match headers.get("content-encoding").map(String::as_str) {
        Some("gzip") if !raw.is_empty() => {
            flate2::read::GzDecoder::new(&raw[..])
                .read_to_end(&mut body)
                .unwrap();
        }
        _ => body = raw.to_vec(),
    }
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

/// Moments of the last few minutes are one value: ISO text (the harness's) and milliseconds.
fn settle(body: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let ms = Regex::new(r"\b\d{13}\b").unwrap();
    let text = ms.replace_all(body, |c: &regex::Captures| {
        let t: i64 = c[0].parse().unwrap();
        if (t - now).abs() < 600_000 {
            "<now>".to_string()
        } else {
            c[0].to_string()
        }
    });
    mask(&text)
}

fn differ(r: &Req, ts: &Answer, rs: &Answer) -> Option<String> {
    let (a, b) = (settle(&ts.body), settle(&rs.body));
    let mut ha = ts.headers.clone();
    let mut hb = rs.headers.clone();
    // a tag of a body with the time in it differs by that alone
    if a != ts.body {
        for h in [&mut ha, &mut hb] {
            h.remove("etag");
        }
    }
    if ts.status == rs.status && ha == hb && a == b {
        return None;
    }
    let at = a
        .bytes()
        .zip(b.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(a.len().min(b.len()));
    let cut = |s: &str| {
        String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(200)..(at + 200).min(s.len())])
            .into_owned()
    };
    Some(format!(
        "{} {} {:?}\n  TypeScript {} {:?} …{}\n  Rust       {} {:?} …{}",
        r.method,
        r.path,
        r.body,
        ts.status,
        ha,
        cut(&a),
        rs.status,
        hb,
        cut(&b)
    ))
}

/// The same requests to both; returns the answers of the TypeScript server.
async fn both(
    client: &reqwest::Client,
    ts: u16,
    rust: u16,
    reqs: &[Req],
    failures: &mut Vec<String>,
) -> Vec<Answer> {
    let mut out = vec![];
    for r in reqs {
        let a = ask(client, ts, r).await;
        let b = ask(client, rust, r).await;
        if let Some(d) = differ(r, &a, &b) {
            failures.push(d);
        }
        out.push(a);
    }
    out
}

fn table(db: &std::path::Path, sql: &str) -> Vec<String> {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut st = c.prepare(sql).unwrap();
    let n = st.column_count();
    st.query_map([], |r| {
        Ok((0..n)
            .map(|i| match r.get_ref(i).unwrap() {
                // only a text that looks like a moment is masked (masking every one of 100,000 takes minutes)
                rusqlite::types::ValueRef::Text(t) if t.len() < 20 || !t.ends_with(b"Z") => {
                    format!("s:{}", String::from_utf8_lossy(t))
                }
                v => canon(v),
            })
            .collect::<Vec<_>>()
            .join("|"))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn reads() -> Vec<Req> {
    let mut out = vec![get("/api/perf/variants", true)];
    let day = |ago: i64| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let hour = now / 3_600_000 * 3_600_000;
        w1giv_core::log::iso_from_ms(hour - ago * 86_400_000)
    };
    let range = |a: i64, b: i64| format!("r:{},{}", day(a), day(b));
    let d = |ago: i64| day(ago)[..10].to_string();
    for q in [
        "a=v:1&b=v:2".to_string(),
        "a=v:2&b=v:1&band=20m,40m,,%20".to_string(),
        "a=v:1&b=v:3&band=6M,20M,20M".to_string(),
        "a=v:4&b=v:1".to_string(),
        "a=v:5&b=v:2".to_string(),
        format!("a={}&b={}", range(20, 12), range(12, 0)),
        format!("a=d:{}&b=d:{}", d(10), d(5)),
        format!("a=d:{}&b=v:2&a=v:3", d(10)),
        "a=v:99&b=v:1".to_string(),
        "a=v:1&b=v:abc".to_string(),
        "a=x&b=v:1".to_string(),
        "b=v:1".to_string(),
        format!("a={}&b=v:1", range(3, 3)),
    ] {
        out.push(get(format!("/api/perf/compare?{q}"), true));
    }
    for q in [
        "p=v:1".to_string(),
        "p=v:2".to_string(),
        "p=v:3".to_string(),
        "p=v:2.0".to_string(),
        "p=v:5".to_string(),
        "p=v:2&band=20M".to_string(),
        format!("p={}", range(30, 0)),
        format!("p={}", range(9, 2)),
        format!("p=d:{}", d(3)),
        "p=r:2023-06-01,2023-06-03".to_string(),
        "p=".to_string(),
        "p=v:2&band=15M".to_string(),
    ] {
        out.push(get(format!("/api/perf/score?{q}"), true));
    }
    for q in [
        "band=20M&days=30",
        "band=40m",
        "band=6M&days=2",
        "band=20M&days=1",
        "band=15M&days=5",
        "band=20M&days=abc",
        "band=",
        "band=2O&days=3",
    ] {
        out.push(get(format!("/api/perf/daily?{q}"), true));
    }
    // days no calendar has are refused; a day outside 1900 to 9000 is passed on
    for d in [
        "2026-02-30",
        "2026-13-01",
        "2026-00-10",
        "0000-01-01",
        "0099-01-01",
        "2024-02-29",
        "2025-02-29",
        "2011-12-30",
    ] {
        out.push(get(format!("/api/perf/score?p=d:{d}"), true));
        out.push(get(format!("/api/perf/compare?a=d:{d}&b=v:2"), true));
    }
    out.push(get("/api/perf/score?p=d:1899-12-31", false));
    // a date form this server does not read is passed on
    out.push(get(
        "/api/perf/score?p=r:June%201%202023,June%203%202023",
        false,
    ));
    out.push(get("/api/perf/daily?band=20M&days=2.5", false));
    out.push(get("/api/perf/status", false));
    for q in [
        "",
        "?minutes=5",
        "?minutes=1",
        "?minutes=360",
        "?minutes=361",
        "?minutes=10080",
        "?minutes=999999",
        "?minutes=nonsense",
        "?minutes=20160&band=20m",
        "?minutes=10080&band=40M&mode=ft8",
        "?minutes=10080&mode=FT4",
        "?minutes=1440&band=2M",
        "?minutes=2000.5",
    ] {
        out.push(get(format!("/api/psk{q}"), true));
    }
    for kind in ["grid", "dxcc", "cq", "itu", "state"] {
        for q in [
            "heard=rx,tx",
            "heard=tx&span=all",
            "heard=rx&span=1d&band=20m",
            "heard=rx,tx,rx,zz&span=90d&band=40M",
            "heard=tx&span=toString",
            "heard=rx&station=home",
            "heard=rx,tx&span=all&via=all",
        ] {
            out.push(get(format!("/api/maps?kind={kind}&{q}"), true));
        }
    }
    let mut head = get("/api/perf/variants", true);
    head.method = "HEAD";
    out.push(head);
    out
}

fn writes() -> Vec<Req> {
    let long = "x".repeat(130);
    let post = |b: Value| write("POST", "/api/perf/variants", &b.to_string(), true);
    let mut out = vec![
        post(json!({ "name": "  Beam ", "effective": "2026-01-02" })),
        post(
            json!({ "name": "Loop", "effective": "2026-02-03T04:05:06.7Z", "bands": ["20 m", "bad", "70cm"], "station": "oldqth", "antennaId": "4", "details": "d", "notes": "n" }),
        ),
        post(
            json!({ "name": long, "effective": "2026-03-04T05:06:07+02:00", "antennaId": 2.5, "station": "" }),
        ),
        post(json!({ "name": "Id", "effective": "2026-03-04", "antennaId": 0, "bands": "20M" })),
        post(json!({ "name": "", "effective": "2026-03-04" })),
        post(json!({ "name": "   " })),
        post(json!({ "name": "No date" })),
        post(json!({ "name": "No date", "effective": null })),
        write(
            "PUT",
            "/api/perf/variants/1",
            r#"{"name":"Dipole again","effective":"2026-04-05","bands":["40M"]}"#,
            true,
        ),
        write(
            "PUT",
            "/api/perf/variants/999",
            r#"{"name":"Nobody","effective":"2026-04-05"}"#,
            true,
        ),
        write("DELETE", "/api/perf/variants/4", "", true),
        write("DELETE", "/api/perf/variants/999", "", true),
        // passed on: forms this server does not read as V8 does
        post(json!({ "name": 7, "effective": "2026-05-06" })),
        post(json!({ "name": "Words", "effective": "May 6 2026" })),
        write("POST", "/api/perf/variants", "not json", false),
        write("POST", "/api/perf/variants", "[1]", true),
    ];
    let mut plain = write("POST", "/api/perf/variants", "{}", false);
    plain.content_type = "text/plain";
    out.push(plain);
    // a seeded run of mixed writes
    let mut seed: u64 = 5;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(48271) % 2_147_483_647;
        seed % n
    };
    for _ in 0..80 {
        let id = rnd(14) + 1;
        let body = json!({
            "name": (["", "A", "Zoë wire", "B "][rnd(4) as usize]),
            "effective": (["", "2026-01-01", "2026-01-01T00:00:00Z", "2025-12-31T23:59:59.999Z", "2031-01-01"][rnd(5) as usize]),
            "station": (["", "home", "oldqth", "elsewhere"][rnd(4) as usize]),
            "bands": ([json!([]), json!(["20M"]), json!(["40m", "6M"]), json!(null)][rnd(4) as usize].clone()),
            "antennaId": ([json!(null), json!(1), json!("2"), json!(""), json!("x"), json!(-3)][rnd(6) as usize].clone()),
        })
        .to_string();
        out.push(match rnd(3) {
            0 => write("POST", "/api/perf/variants", &body, true),
            1 => write("PUT", format!("/api/perf/variants/{id}"), &body, true),
            _ => write("DELETE", format!("/api/perf/variants/{id}"), "", true),
        });
    }
    out
}

/// One invented log, served by the TypeScript server alone and by Rust in front of another, in a time zone.
struct Sides {
    reference: Proc,
    behind: Proc,
    port: u16,
    task: tokio::task::JoinHandle<()>,
    client: reqwest::Client,
    _work: tempfile::TempDir,
}

async fn sides(tz: &str) -> Sides {
    let work = tempfile::tempdir().unwrap();
    let baseline = work.path().join("seed.sqlite");
    let status = std::process::Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("perf-seed.ts"))
        .arg(&baseline)
        .current_dir(root())
        .status()
        .unwrap();
    assert!(status.success());

    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("W1GIV_PSK", "off"),
        ("W1GIV_WSPR_POLL", "off"),
        ("W1GIV_FAKE_NOW", ""),
        ("TZ", tz),
        ("W1GIV_RUST_OWNS", "psk"),
        ("W1GIV_RUST_URL", "http://127.0.0.1:9"),
    ] {
        env.insert(k.into(), v.into());
    }
    let side = |name: &str| {
        let d = work.path().join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::copy(&baseline, d.join("w1giv.sqlite")).unwrap();
        d
    };
    let (ts_dir, rust_dir) = (side("ts"), side("rust"));
    let reference = start_ts(&ts_dir, true, &env);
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
        ("TZ", tz.to_string()),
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
    let client = reqwest::Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .unwrap();

    Sides {
        reference,
        behind,
        port,
        task,
        client,
        _work: work,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn performance_psk_and_the_heard_map_answer_alike() {
    if std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1") {
        return;
    }
    let Sides {
        reference,
        behind,
        port,
        task,
        client,
        _work,
    } = sides("America/Denver").await;

    let mut failures = vec![];
    let reads = reads();
    let answers = both(&client, reference.port, port, &reads, &mut failures).await;
    // the invented log is one the figures show on: a comparison of nothing would prove nothing
    let text: String = answers.iter().map(|a| a.body.as_str()).collect();
    for seen in [
        "\"word\":\"",
        "\"previous\":{",
        "\"ok\":true",
        "\"medianSnr100W\":-",
        "\"sameHours\":",
        "\"tune\":[{",
        "\"heard\":{\"rx\":{",
        "\"tx\":{\"n\":",
        "\"sector\":\"NE\"",
    ] {
        assert!(text.contains(seen), "no answer holds {seen}");
    }
    both(&client, reference.port, port, &writes(), &mut failures).await;
    both(&client, reference.port, port, &reads, &mut failures).await;
    assert!(
        failures.is_empty(),
        "{} of the requests differ:\n{}",
        failures.len(),
        failures
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    // the tables these requests can write whole (a variant's time of making to the minute), the rest by their size
    let (a, b) = (&reference.db, &behind.db);
    for sql in [
        "SELECT id, station, antenna_id, name, details, bands, effective, notes, created_at FROM perf_variants ORDER BY id",
        "SELECT * FROM heard_daily ORDER BY day, src, band, call",
        "SELECT * FROM state ORDER BY k",
    ] {
        let (x, y) = (table(a, sql), table(b, sql));
        assert!(x == y, "{sql}: {} rows and {}", x.len(), y.len());
        assert!(!x.is_empty(), "{sql}");
    }
    let names = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name";
    assert_eq!(table(a, names), table(b, names));
    for t in table(a, names) {
        let t = t.trim_start_matches("s:");
        let count = format!("SELECT COUNT(*) FROM \"{t}\"");
        assert_eq!(table(a, &count), table(b, &count), "{t}");
    }

    // with the server behind stopped, what is native still answers and nothing else does
    drop(behind);
    for r in &reads {
        let b = ask(&client, port, r).await;
        if r.native {
            let a = ask(&client, reference.port, r).await;
            assert!(
                differ(r, &a, &b).is_none(),
                "{}",
                differ(r, &a, &b).unwrap()
            );
        } else {
            assert_eq!(b.status, 502, "{} is not passed on: {}", r.path, b.body);
        }
    }
    task.abort();
}

/// Station days where noon UTC is already the next day (12 to 14 hours ahead of UTC), and the edges of 12.
#[tokio::test(flavor = "multi_thread")]
async fn station_days_far_ahead_of_utc_answer_alike() {
    if std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1") {
        return;
    }
    let days: Vec<String> = (0..24)
        .step_by(3)
        .map(|ago| {
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            w1giv_core::log::iso_from_ms(ms - ago * 86_400_000)[..10].to_string()
        })
        .collect();
    // +12 all year, +13 in December or all year, +12:45 or +13:45, and +14
    for tz in [
        "Pacific/Kwajalein",
        "Pacific/Auckland",
        "Pacific/Chatham",
        "Pacific/Kiritimati",
    ] {
        let s = sides(tz).await;
        let mut reqs = vec![
            get("/api/perf/daily?band=20M&days=30", true),
            get("/api/perf/daily?band=40M&days=60", true),
            get("/api/perf/score?p=d:2026-01-10", true),
            get("/api/perf/score?p=d:2026-04-05", true),
            get("/api/perf/score?p=d:2026-09-27", true),
            get("/api/perf/score?p=d:2026-02-30", true),
        ];
        for d in &days {
            reqs.push(get(format!("/api/perf/score?p=d:{d}"), true));
            reqs.push(get(format!("/api/perf/compare?a=d:{d}&b=v:2"), true));
        }
        let mut failures = vec![];
        let answers = both(&s.client, s.reference.port, s.port, &reqs, &mut failures).await;
        assert!(
            failures.is_empty(),
            "{tz}: {}",
            failures
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        assert!(
            answers[0].body.contains("\"day\":\"") && answers[0].status == 200,
            "{tz}: {}",
            answers[0].body
        );
        // natively: the same answers with the server behind gone
        drop(s.behind);
        for r in &reqs {
            let (a, b) = (
                ask(&s.client, s.reference.port, r).await,
                ask(&s.client, s.port, r).await,
            );
            assert!(
                differ(r, &a, &b).is_none(),
                "{tz}: {}",
                differ(r, &a, &b).unwrap()
            );
        }
        s.task.abort();
    }
}
