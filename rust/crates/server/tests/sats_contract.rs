//! Satellites and reminders, TypeScript against Rust, on two copies of one invented log: every request (reads and
//! writes) goes to a plain TypeScript server and to the Rust server with its own TypeScript server behind it, and the
//! status, headers and body must be the same; then the tables. Run with the unit `sats` owned and not owned. At the end
//! the TypeScript server behind Rust is stopped: what Rust answers itself still matches, what it passes on answers 502.
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use w1giv_server::{Options, serve};

#[path = "support/harness.rs"]
mod harness;
use harness::*;

/// Public elements (CelesTrak amateur group, early December 2026) and invented ones beside them.
const TLE: &str = "ISS (ZARYA)
1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993
2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736
SAUDISAT 1C (SO-50)
1 27607U 02058C   26341.97679363  .00001109  00000+0  14808-3 0  9997
2 27607  64.5526 311.1533 0065983 230.2116 129.3170 14.83390102290235
ES'HAIL 2
1 43700U 18090A   26340.96903829  .00000160  00000+0  00000+0 0  9998
2 43700   0.0165  45.4473 0002139 260.4289 144.5548  1.00275961 29419
RS-44 & BREEZE-KM R/B
1 44909U 19096E   26341.50000000  .00000030  00000+0  50000-4 0  9993
2 44909  82.5230 100.0000 0217000  40.0000 320.0000 12.79700000300007
OSCAR 7 (AO-7)
1 07530U 74089B   26341.40000000 -.00000040  00000+0  40000-4 0  9995
2 07530 101.9900 350.0000 0012000  90.0000 270.0000 12.53700000300007
DIWATA-2B
1 43678U 18084H   26341.30000000  .00001000  00000+0  90000-4 0  9991
2 43678  97.9000  30.0000 0012000 100.0000 260.0000 14.98000000300005
FALLEN (XX-1)
1 90001U 26001A   26100.00000000  .50000000  00000+0  50000-1 0  9998
2 90001  51.6000  10.0000 0005000 100.0000 260.0000 16.45000000 10006
NOBODY
1 90002U 26001B   26341.00000000  .00000100  00000+0  10000-4 0  9991
2 90002  98.0000  10.0000 0010000 100.0000 260.0000 14.50000000 10002
";

fn transmitters() -> Value {
    let t = |uuid: &str,
             norad: i64,
             typ: &str,
             desc: &str,
             up: [Value; 2],
             down: [Value; 2],
             mode: &str,
             um: Value,
             invert: bool| {
        json!({ "uuid": uuid, "alive": true, "status": "active", "norad_cat_id": norad, "type": typ, "service": "Amateur",
            "description": desc, "uplink_low": up[0], "uplink_high": up[1], "uplink_mode": um, "downlink_low": down[0],
            "downlink_high": down[1], "mode": mode, "invert": invert })
    };
    let n = |v: i64| json!(v);
    let z = || json!(null);
    json!([
        t(
            "a",
            25544,
            "Transceiver",
            "Mode V/U FM - Voice Repeater CTCSS 67.0 Hz",
            [n(145_990_000), z()],
            [n(437_800_000), z()],
            "FM",
            json!("FM"),
            false
        ),
        t(
            "b",
            25544,
            "Transmitter",
            "Mode U - SSTV",
            [z(), z()],
            [n(437_550_000), n(437_550_000)],
            "SSTV",
            z(),
            false
        ),
        t(
            "c",
            25544,
            "Transceiver",
            "Mode V APRS",
            [n(145_825_000), z()],
            [n(145_825_000), z()],
            "AFSK",
            json!("AFSK"),
            false
        ),
        t(
            "d",
            44909,
            "Transponder",
            "Mode V/U - Transponder",
            [n(145_935_000), n(145_995_000)],
            [n(435_610_000), n(435_670_001)],
            "USB",
            json!("LSB"),
            true
        ),
        t(
            "e",
            7530,
            "Transponder",
            "Mode U/V (B) Linear",
            [n(432_125_000), n(432_175_000)],
            [n(145_925_000), n(145_975_000)],
            "USB",
            json!("LSB"),
            true
        ),
        t(
            "f",
            7530,
            "Transponder",
            "Mode V/A (A) Linear",
            [n(145_850_000), n(145_950_000)],
            [n(29_400_000), n(29_500_000)],
            "USB",
            json!("USB"),
            false
        ),
        t(
            "g",
            7530,
            "Transponder",
            "Mode U/V (B) CW",
            [n(432_125_000), n(432_175_000)],
            [n(145_925_000), n(145_975_000)],
            "CW",
            json!("CW"),
            true
        ),
        t(
            "h",
            43678,
            "Transceiver",
            "Mode V/U FM Voice",
            [n(437_500_000), z()],
            [n(145_900_000), z()],
            "FM",
            z(),
            false
        ),
        t(
            "i",
            27607,
            "Transceiver",
            "Mode V/U FM Voice",
            [n(145_850_000), z()],
            [n(436_795_000), z()],
            "FM",
            json!("FMN"),
            false
        ),
        t(
            "j",
            43700,
            "Transponder",
            "Mode S/X - Transponder",
            [n(2_400_050_000), n(2_400_300_000)],
            [n(10_489_550_000), n(10_489_800_000)],
            "USB",
            json!("USB"),
            false
        ),
    ])
}

const NOW: &str = "2026-12-08T12:00:00Z";
const WRITE_HEADERS: [(&str, &str); 2] = [("X-W1GIV", "1"), ("Content-Type", "application/json")];

struct Req {
    method: &'static str,
    path: String,
    headers: Vec<(&'static str, String)>,
    body: Option<String>,
    /// Rust answers it itself (else it passes it to the TypeScript server).
    native: bool,
}

fn get(path: impl Into<String>, native: bool) -> Req {
    Req {
        method: "GET",
        path: path.into(),
        headers: vec![("Accept-Encoding", "gzip".into())],
        body: None,
        native,
    }
}

fn write(method: &'static str, path: impl Into<String>, body: &str, native: bool) -> Req {
    Req {
        method,
        path: path.into(),
        headers: WRITE_HEADERS
            .iter()
            .map(|(k, v)| (*k, v.to_string()))
            .collect(),
        body: Some(body.into()),
        native,
    }
}

#[derive(PartialEq)]
struct Answer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: String,
}

async fn ask(client: &reqwest::Client, port: u16, r: &Req) -> Answer {
    let mut b = client.request(
        r.method.parse().unwrap(),
        format!("http://127.0.0.1:{port}{}", r.path),
    );
    for (k, v) in &r.headers {
        b = b.header(*k, v);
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
        Some("br") if !raw.is_empty() => {
            brotli::Decompressor::new(&raw[..], 4096)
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

fn differ(r: &Req, ts: &Answer, rs: &Answer) -> Option<String> {
    if ts == rs {
        return None;
    }
    let at = ts
        .body
        .bytes()
        .zip(rs.body.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(ts.body.len().min(rs.body.len()));
    let cut = |s: &str| {
        String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(80)..(at + 120).min(s.len())])
            .into_owned()
    };
    Some(format!(
        "{} {} {:?}\n  TypeScript {} {:?} …{}\n  Rust       {} {:?} …{}",
        r.method,
        r.path,
        r.body,
        ts.status,
        ts.headers,
        cut(&ts.body),
        rs.status,
        rs.headers,
        cut(&rs.body)
    ))
}

/// The invented data the scenarios read: elements, transmitters, nets and a followed directory net with a reminder.
fn fill(db: &Path) {
    let status = std::process::Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("sats-nets.mjs"))
        .arg(db)
        .current_dir(root())
        .status()
        .unwrap();
    assert!(status.success());
    let c = Connection::open(db).unwrap();
    let real = w1giv_core::log::iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
    );
    let now = w1giv_core::adif::iso_ms(NOW).unwrap();
    let elements = w1giv_core::sats::parse_tle(TLE, now);
    assert_eq!(elements.len(), 8);
    for t in elements {
        c.execute(
            "INSERT INTO sats_tle (norad, name, line1, line2, fetched_at) VALUES (?, ?, ?, ?, ?)",
            rusqlite::params![t.norad, t.name, t.line1, t.line2, real],
        )
        .unwrap();
    }
    for t in w1giv_core::sats::parse_transmitters(&transmitters()) {
        c.execute(
            "INSERT INTO sats_tx (uuid, norad, data) VALUES (?, ?, ?)",
            rusqlite::params![t.uuid, t.norad.0, serde_json::to_string(&t).unwrap()],
        )
        .unwrap();
    }
    for k in ["tle_fetched", "tx_fetched"] {
        c.execute(
            "INSERT INTO sats_meta (key, value) VALUES (?, ?)",
            [k, &real],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO sats_meta (key, value) VALUES ('tx_error', 'db.example.org HTTP 502')",
        [],
    )
    .unwrap();
    let key: String = c
        .query_row(
            "SELECT key FROM nets_directory WHERE name = 'Morning Coffee Net'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    c.execute("INSERT OR REPLACE INTO nets_follows (key, name, followed_at) VALUES (?, 'x', '2026-12-01T00:00:00Z')", [&key]).unwrap();
    c.execute(
        "INSERT OR REPLACE INTO reminders_nets (key, lead_min) VALUES (?, 10)",
        [&key],
    )
    .unwrap();
    for (kind, name, rec, time, lead) in [
        ("sked", "Sked with K1ABC", "2026-12-08", "19:00", Some(15)),
        ("net", "Tuesday net", "Tuesday", "20:00", Some(0)),
        ("net", "No reminder", "Daily", "21:00", None),
    ] {
        c.execute(
            "INSERT INTO nets_mine (kind, name, freq, mode, tone, recurrence, time, reminder_min, created_at, updated_at)
             VALUES (?, ?, '14.250', 'USB', '', ?, ?, ?, '2026-12-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z')",
            rusqlite::params![kind, name, rec, time, lead],
        )
        .unwrap();
    }
    for (norad, sat, aos, los) in [
        (
            1,
            "XO-1",
            "2026-12-08T20:00:00.000Z",
            "2026-12-08T20:10:00.000Z",
        ),
        (
            1,
            "XO-1",
            "2026-12-07T20:00:00.000Z",
            "2026-12-07T20:10:00.000Z",
        ),
    ] {
        c.execute(
            "INSERT INTO reminders_sats (norad, sat, aos, los, lead_min, created_at) VALUES (?, ?, ?, ?, 5, ?)",
            rusqlite::params![norad, sat, aos, los, real],
        )
        .unwrap();
    }
}

fn table(db: &Path, sql: &str) -> Vec<String> {
    let c = Connection::open(db).unwrap();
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

async fn scenario(owned: bool, baseline: &Path, work: &Path) -> (usize, usize) {
    let dir = work.join(if owned { "owned" } else { "forwarded" });
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("W1GIV_FAKE_NOW", NOW),
        ("SATS_TLE_URL", "http://127.0.0.1:9/tle"),
        ("SATS_TX_URL", "off"),
    ] {
        env.insert(k.into(), v.into());
    }
    let side = |name: &str| {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::copy(baseline, d.join("w1giv.sqlite")).unwrap();
        std::fs::write(d.join("contests.rss"), "<rss><channel></channel></rss>").unwrap();
        d
    };
    let (a, b) = (side("ts"), side("rust"));
    let reference = start_ts(&a, true, &env);
    let mut behind_env = env.clone();
    if owned {
        behind_env.insert("W1GIV_RUST_OWNS".into(), "sats".into());
        behind_env.insert("W1GIV_RUST_URL".into(), "http://127.0.0.1:9".into());
    }
    let behind = start_ts(&b, true, &behind_env);
    let mut o: std::collections::HashMap<String, String> = behind_env.into_iter().collect();
    for (k, v) in [
        ("W1GIV_DATA", b.to_string_lossy().into_owned()),
        (
            "W1GIV_DB",
            b.join("w1giv.sqlite").to_string_lossy().into_owned(),
        ),
        (
            "W1GIV_STATIONS",
            root()
                .join("test/fixtures/stations.yaml")
                .to_string_lossy()
                .into_owned(),
        ),
        ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
        (
            "W1GIV_CONTESTS_FILE",
            b.join("contests.rss").to_string_lossy().into_owned(),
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
    let client = reqwest::Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .unwrap();

    // a pass to point at, from the reference
    let first = ask(
        &client,
        reference.port,
        &get("/api/sats/passes?hours=48", true),
    )
    .await;
    let body: Value = serde_json::from_str(
        &first_plain(&client, reference.port, "/api/sats/passes?hours=48").await,
    )
    .unwrap();
    assert_eq!(first.status, 200);
    let passes = body["passes"].as_array().unwrap().clone();
    assert!(passes.len() > 20, "{} passes", passes.len());
    let p = passes.iter().find(|p| p["norad"] == 25544).unwrap().clone();
    let (aos, los) = (p["aos"].as_str().unwrap(), p["los"].as_str().unwrap());

    // the data makes answers worth comparing: passes in the calendar, every kind of reminder, live and dead satellites
    for (path, has) in [
        (
            "/api/nets/calendar?passes=good",
            vec!["\"kind\":\"sat\"", "\"kind\":\"net\""],
        ),
        (
            "/api/reminders?hours=336",
            vec!["\"kind\":\"sat\"", "\"kind\":\"net\"", "\"kind\":\"sked\""],
        ),
        (
            "/api/sats",
            vec![
                "\"also\"",
                "CTCSS 141.3 Hz",
                "\"kind\":\"Linear\"",
                "\"lowHz\"",
            ],
        ),
        ("/api/sats/90001/doppler", vec!["decayed?"]),
        (
            "/api/sats/25544/doppler",
            vec!["\"rangeRate\"", "\"nominalHz\""],
        ),
    ] {
        let body = first_plain(&client, reference.port, path).await;
        for h in has {
            assert!(
                body.contains(h),
                "{path} lacks {h}: {}",
                &body[..body.len().min(400)]
            );
        }
    }

    // the passes need the kept computation: answered by Rust only when it owns the unit
    let kept = owned;
    let mut reads = vec![get("/api/sats", true)];
    for q in [
        "",
        "?hours=48",
        "?hours=1",
        "?hours=0",
        "?hours=abc",
        "?hours=999",
        "?hours=2.5",
        "?minEl=30",
        "?minEl=-4",
        "?minEl=91",
        "?norad=25544",
        "?norad=025544",
        "?norad=",
        "?kinds=FM",
        "?kinds=FM,Linear",
        "?kinds=",
        "?active=1",
        "?track=0",
        "?hours=48&minEl=10&kinds=Linear&active=1&track=0",
    ] {
        reads.push(get(format!("/api/sats/passes{q}"), kept));
    }
    for q in [
        "",
        "?minEl=0&active=0",
        "?minEl=80",
        "?kinds=Linear",
        "?kinds=Other&active=0",
        "?minEl=x",
    ] {
        reads.push(get(format!("/api/sats/next{q}"), kept));
    }
    for q in [
        format!("?norad=25544&aos={aos}"),
        "?norad=25544&aos=2026-12-01T00:00:00Z".into(),
        "?norad=1&aos=2026-12-08".into(),
        format!("?aos={aos}"),
        "?norad=25544".into(),
        "".into(),
    ] {
        reads.push(get(format!("/api/sats/passes/track{q}"), kept));
    }
    reads.push(get("/api/sats/passes/track?norad=25544&aos=soon", false));
    for n in [25544, 27607, 43700, 44909, 7530, 43678, 90001, 90002] {
        reads.push(get(format!("/api/sats/{n}/doppler"), true));
        reads.push(get(format!("/api/sats/{n}/doppler?at={los}"), true));
        for m in 0..20 {
            reads.push(get(
                format!(
                    "/api/sats/{n}/doppler?at=2026-12-{:02}T{:02}:{:02}:13.5Z",
                    8 + m % 3,
                    m,
                    (m * 7) % 60
                ),
                true,
            ));
        }
    }
    reads.push(get("/api/sats/12345/doppler", true));
    reads.push(get("/api/sats/025544/doppler", true));
    reads.push(get("/api/sats/25544/doppler?at=", true));
    reads.push(get(
        "/api/sats/25544/doppler?at=2026-12-08T05:00-07:00",
        true,
    ));
    reads.push(get("/api/sats/25544/doppler?at=soon", false));
    reads.push(get("/api/sats/25544/doppler?at=1900-01-01", false));
    for q in [
        "?passes=good",
        "",
        "?from=2026-12-08&to=2026-12-12&passes=good",
        "?view=month&passes=good",
        "?from=2027-03-01&passes=good",
    ] {
        // a reminder is set, so every calendar has passes to look for
        reads.push(get(format!("/api/nets/calendar{q}"), kept));
    }
    for q in [
        "",
        "?hours=1",
        "?hours=48",
        "?hours=10000",
        "?hours=-24",
        "?hours=x",
        "?hours=7.5",
    ] {
        reads.push(get(format!("/api/reminders{q}"), true));
    }
    reads.push(get("/api/reminders/settings", true));
    let mut head = get("/api/sats", true);
    head.method = "HEAD";
    reads.push(head);
    let mut br = get("/api/sats", true);
    br.headers = vec![("Accept-Encoding", "br".into())];
    reads.push(br);
    let tag = ask(&client, reference.port, &get("/api/sats", true))
        .await
        .headers["etag"]
        .clone();
    let mut again = get("/api/sats", true);
    again.headers.push(("If-None-Match", tag));
    reads.push(again);
    let mut foreign = get("/api/sats", true);
    foreign
        .headers
        .push(("Sec-Fetch-Site", "cross-site".into()));
    reads.push(foreign);

    // writes, in order; those Rust cannot judge go to the TypeScript server
    let add = |norad: &str, sat: &str, aos: &str, los: &str, lead: &str| {
        format!(
            "{{\"norad\":{norad},\"sat\":{sat},\"aos\":{aos},\"los\":{los},\"leadMin\":{lead}}}"
        )
    };
    let q = |s: &str| format!("\"{s}\"");
    let good =
        |lead: &str, at: &str| add("25544", "\"ISS\"", &q(at), &q("2026-12-09T03:10:00Z"), lead);
    let mut writes = vec![
        write(
            "PUT",
            "/api/reminders/nets/abc-1_Z",
            "{\"leadMin\":30}",
            true,
        ),
        write("PUT", "/api/reminders/nets/abc-1_Z", "{}", true),
        write(
            "PUT",
            "/api/reminders/nets/def",
            "{\"leadMin\":\"45\"}",
            true,
        ),
        write("PUT", "/api/reminders/nets/def", "{\"leadMin\":-0}", true),
        write("PUT", "/api/reminders/nets/17", "[5]", true),
        write("PUT", "/api/reminders/nets/def", "{\"leadMin\":null}", true),
        write("PUT", "/api/reminders/nets/x", "{\"leadMin\":1441}", true),
        write("PUT", "/api/reminders/nets/x", "{\"leadMin\":1.5}", true),
        write("PUT", "/api/reminders/nets/x", "{\"leadMin\":\"\"}", true),
        write(
            "PUT",
            "/api/reminders/nets/x",
            "{\"leadMin\":[\"7\"]}",
            true,
        ),
        write("PUT", "/api/reminders/nets/x", "not json", false),
        write("PUT", "/api/reminders/nets/x", "null", false),
        write(
            "POST",
            "/api/reminders/sats",
            &good("5", "2026-12-09T03:00:00Z"),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &good("9", "2026-12-09T03:00:07Z"),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &good("12", "2026-12-09T03:00:07Z"),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &good("null", "2026-12-09T03:00:07Z"),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &good("2000", "2026-12-09T03:00:07Z"),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add(
                "25544",
                "\"ISS\"",
                &q("2026-12-01T00:00:00Z"),
                &q("2026-12-01T00:10:00Z"),
                "5",
            ),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add(
                "\"7\"",
                &q(&"long name ".repeat(9)),
                &q("2026-12-10T00:00:00-07:00"),
                &q("2026-12-10"),
                "0",
            ),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add(
                "null",
                "\"N\"",
                &q("2026-12-11T00:00:00Z"),
                &q("2026-12-11T00:10:00Z"),
                "1",
            ),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add(
                "1.5",
                "\"N\"",
                &q("2026-12-11T00:00:00Z"),
                &q("2026-12-11T00:10:00Z"),
                "1",
            ),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add(
                "1",
                "7",
                &q("2026-12-11T00:00:00Z"),
                &q("2026-12-11T00:10:00Z"),
                "1",
            ),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add("1", "\"N\"", "null", &q("2026-12-11T00:10:00Z"), "1"),
            true,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add(
                "1",
                "\"N\"",
                &q("Dec 11 2026"),
                &q("2026-12-11T00:10:00Z"),
                "1",
            ),
            false,
        ),
        write(
            "POST",
            "/api/reminders/sats",
            &add("1", "\"N\"", &q("noon"), &q("2026-12-11T00:10:00Z"), "1"),
            false,
        ),
        write("POST", "/api/reminders/sats", "{", false),
        write("DELETE", "/api/reminders/sats/1", "", true),
        write("DELETE", "/api/reminders/sats/999", "", true),
    ];
    let mut bare = write("PUT", "/api/reminders/nets/y", "{\"leadMin\":3}", true);
    bare.headers = vec![("X-W1GIV", "1".into())];
    writes.push(bare);
    let mut unguarded = write("PUT", "/api/reminders/nets/y", "{\"leadMin\":3}", true);
    unguarded.headers = vec![("Content-Type", "application/json".into())];
    writes.push(unguarded);
    writes.push(get("/api/reminders/settings", true));
    writes.push(get("/api/reminders?hours=336", true));

    let mut wrong = vec![];
    let mut asked = 0;
    for r in reads.iter().chain(&writes) {
        let (ts, rs) = (
            ask(&client, reference.port, r).await,
            ask(&client, port, r).await,
        );
        wrong.extend(differ(r, &ts, &rs));
        asked += 1;
    }
    let tables = [
        "SELECT id, norad, sat, aos, los, lead_min FROM reminders_sats ORDER BY id",
        "SELECT key, lead_min FROM reminders_nets ORDER BY key",
        "SELECT * FROM sats_tle ORDER BY norad",
        "SELECT * FROM sats_tx ORDER BY uuid",
        "SELECT * FROM sats_meta ORDER BY key",
        "SELECT substr(created_at, 1, 10) FROM reminders_sats ORDER BY id",
    ];
    for sql in tables {
        let (x, y) = (
            table(&a.join("w1giv.sqlite"), sql),
            table(&b.join("w1giv.sqlite"), sql),
        );
        if x != y {
            wrong.push(format!("{sql}:\n  TypeScript {x:?}\n  Rust       {y:?}"));
        }
    }

    // without the server behind: what Rust answers itself still matches, the rest cannot be answered
    drop(behind);
    let mut alone = 0;
    let after = [
        write(
            "POST",
            "/api/reminders/sats",
            &good("7", "2026-12-09T05:00:00Z"),
            true,
        ),
        write("PUT", "/api/reminders/nets/alone", "{\"leadMin\":2}", true),
        write("DELETE", "/api/reminders/sats/2", "", true),
    ];
    for r in reads.iter().chain(&after) {
        let rs = ask(&client, port, r).await;
        // the guard refuses before anything is passed on
        if r.native {
            let ts = ask(&client, reference.port, r).await;
            wrong.extend(differ(r, &ts, &rs).map(|d| format!("alone: {d}")));
        } else if rs.status != 502 {
            wrong.push(format!(
                "alone: {} {} was expected to need the TypeScript server, got {}",
                r.method, r.path, rs.status
            ));
        }
        alone += 1;
    }
    task.abort();
    assert!(
        wrong.is_empty(),
        "owned={owned}: {} differences\n{}",
        wrong.len(),
        wrong[..wrong.len().min(8)].join("\n")
    );
    (asked, alone)
}

async fn first_plain(client: &reqwest::Client, port: u16, path: &str) -> String {
    let mut r = get(path, true);
    r.headers.clear();
    ask(client, port, &r).await.body
}

#[tokio::test(flavor = "multi_thread")]
async fn satellites_and_reminders_answer_like_typescript() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the satellite contract test did NOT run");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let seed = work.path().join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    let baseline = {
        let ts = start_ts(&seed, false, &BTreeMap::new());
        ts.db.clone()
    };
    fill(&baseline);
    for owned in [true, false] {
        let (asked, alone) = scenario(owned, &baseline, work.path()).await;
        eprintln!(
            "owned={owned}: {asked} requests compared, {alone} again without the TypeScript server behind"
        );
    }
}
