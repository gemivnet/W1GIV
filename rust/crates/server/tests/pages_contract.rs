//! The routes a page or the station app uses that this server answers itself only now: the same requests go to the
//! TypeScript server and to this one, on copies of one seeded invented log (`support/pair.rs`). Status, headers, body
//! and every table must be alike, and `By::Rust` checks that nothing was handed back.
//! `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/harness.rs"]
mod harness;
#[path = "support/pair.rs"]
mod pair;

use harness::{first_line, root, support};
use pair::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

fn skip() -> bool {
    let s = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if s {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the pages contract test did NOT run");
    }
    s
}

/// An executable shell script in a folder of its own, kept as long as the returned folder.
fn script(body: &str) -> (tempfile::TempDir, String) {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("tqsl-crq");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = p.to_str().unwrap().to_string();
    (d, path)
}

/// Wait for a row to be there: an event, not a quiet time.
fn wait_row(db: &Path, sql: &str) -> String {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let c = Connection::open(db).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        if let Ok(v) = c.query_row(sql, [], |r| r.get::<_, String>(0)) {
            return v;
        }
        assert!(Instant::now() < end, "no row: {sql}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const NOWHERE: &str = "http://127.0.0.1:9";

#[tokio::test(flavor = "multi_thread")]
async fn health_like_typescript() {
    if skip() {
        return;
    }
    let owns = [
        ("W1GIV_RUST_OWNS", "solar,spots,radio"),
        ("W1GIV_RUST_URL", NOWHERE),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("W1GIV_SOLAR_URL", NOWHERE),
        ("W1GIV_SOLAR_EVERY_MS", "3600000"),
        ("W1GIV_SOLAR_RETRY_MS", "3600000"),
        ("W1GIV_RBN", "0"),
        ("SATS_TLE_URL", NOWHERE),
        ("SATS_TX_URL", NOWHERE),
        ("LOTW_USERNAME", "N0CALL"),
        ("CLUBLOG_TOKEN", "invented-clublog-token-0001"),
        ("W1GIV_NET_DIRECTORY_CSV", "https://example.org/nets.csv"),
        ("W1GIV_LICENSES_DIR", "/nonexistent/licenses"),
        // the TypeScript servers ask after the Rust one, which they cannot reach: their words reach this one
        ("W1GIV_SEED_WATCH", "1"),
        ("W1GIV_OWNS_CHECK_MS", "200"),
    ];
    let p = pair_full(None, &owns, &[], &[("W1GIV_WSJTX_PORT", "off")]).await;
    // what the radio unit writes at start, as `w1giv serve` does in the TypeScript server
    let upload = wait_row(&p.rdb, "SELECT v FROM state WHERE k = 'psk.upload'");
    p.sql(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('psk.upload', ?)",
        &[&upload],
    );
    let error = wait_row(&p.rdb, "SELECT v FROM state WHERE k = 'solar.error'");
    p.sql(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('solar.error', ?)",
        &[&error],
    );
    // both have heard that the TypeScript server cannot reach the Rust one
    for port in [p.ts.port, p.rs] {
        units_feed(&p, port, "the Rust server does not answer").await;
    }
    p.get(By::Rust, "/api/health").await;
    for (k, v) in [
        (
            "sync.last",
            r#"{"ok":false,"error":"invented failure","finished":"2025-06-14T03:30:00.000Z"}"#,
        ),
        (
            "qrz.last",
            r#"{"ok":false,"books":[{"station":"home","error":"bad key"},{"station":"x"},{"station":"oldqth","error":"slow"}]}"#,
        ),
        (
            "clublog.last",
            r#"{"ok":true,"finished":"2025-06-01T03:30:00.000Z"}"#,
        ),
        ("hamqth.last", r#"{"ok":false}"#),
        (
            "wrl.last",
            r#"{"ok":true,"finished":"2025-06-14T03:30:00.000Z"}"#,
        ),
    ] {
        p.sql(
            "INSERT OR REPLACE INTO state (k, v) VALUES (?, ?)",
            &[&k, &v],
        );
    }
    p.sql("INSERT OR REPLACE INTO sats_meta (key, value) VALUES ('tle_fetched', '2025-06-01T00:00:00.000Z'), ('tle_error', 'invented'), ('tx_fetched', '2025-06-14T00:00:00.000Z')", &[]);
    p.sql("INSERT OR REPLACE INTO nets_sources (source, ok_at, error) VALUES ('directory', '2025-06-01T00:00:00.000Z', 'invented sheet error')", &[]);
    let (status, v) = p.get(By::Rust, "/api/health").await;
    assert_eq!(status, 200);
    assert_eq!(v["ok"], json!(false), "{v}");
    assert!(v["summary"].as_str().unwrap().starts_with("stale: "), "{v}");
    let (status, _) = p.get(By::Rust, "/api/health?strict=1").await;
    assert_eq!(status, 503);

    // the Rust server's notice beside it, as TypeScript words the two
    let now = w1giv_core::log::iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
    );
    for alert in [true, false] {
        let note =
            json!({ "at": now, "error": "an invented difference", "alert": alert }).to_string();
        p.sql(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('owns.rust', ?)",
            &[&note],
        );
        let (_, v) = p.get(By::Rust, "/api/health").await;
        assert!(v.to_string().contains("an invented difference"), "{v}");
    }
    p.sql("DELETE FROM state WHERE k = 'owns.rust'", &[]);

    // a query that fails is not a feed with nothing wrong: the TypeScript server says what it says
    // (the sheet's source is read with `SELECT *` there, so it answers without the column)
    for (broken, mended, want) in [
        (
            "ALTER TABLE solar_cache RENAME TO solar_gone",
            "ALTER TABLE solar_gone RENAME TO solar_cache",
            500,
        ),
        (
            "ALTER TABLE sats_meta RENAME COLUMN value TO gone",
            "ALTER TABLE sats_meta RENAME COLUMN gone TO value",
            500,
        ),
        (
            "ALTER TABLE nets_sources RENAME COLUMN ok_at TO gone",
            "ALTER TABLE nets_sources RENAME COLUMN gone TO ok_at",
            200,
        ),
    ] {
        p.sql(broken, &[]);
        let (status, v) = p.get(By::Ts, "/api/health").await;
        assert_eq!(status, want, "{broken}: {v}");
        p.sql(mended, &[]);
    }
    p.get(By::Rust, "/api/health").await;
}

/// Wait until `/api/health` on `port` has a `units` feed saying `what`.
async fn units_feed(p: &Pair, port: u16, what: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let a = p.ask(port, "GET", "/api/health", "", None).await;
        let v: Value = serde_json::from_slice(&a.body).unwrap_or(Value::Null);
        let found =
            v["feeds"].as_array().into_iter().flatten().any(|f| {
                f["id"] == "units" && f["error"].as_str().is_some_and(|e| e.contains(what))
            });
        if found {
            return v;
        }
        assert!(Instant::now() < end, "no units feed saying {what:?}: {v}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The TypeScript server goes after the two had agreed: this server's own health says so.
#[tokio::test(flavor = "multi_thread")]
async fn health_alerts_when_the_typescript_server_is_gone() {
    if skip() {
        return;
    }
    let owns = [
        ("W1GIV_RUST_OWNS", "solar,spots,radio"),
        ("W1GIV_RUST_URL", NOWHERE),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("W1GIV_SOLAR_URL", NOWHERE),
        ("W1GIV_RBN", "0"),
    ];
    let p = pair_full(None, &owns, &[], &[("W1GIV_OWNS_CHECK_MS", "200")]).await;
    let a = p.ask(p.rs, "GET", "/api/health", "", None).await;
    let v: Value = serde_json::from_slice(&a.body).unwrap();
    assert!(!v.to_string().contains("\"units\""), "{v}");
    let Pair { _ts2, rs, .. } = p;
    drop(_ts2);
    let p_client = reqwest::Client::new();
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let r = p_client
            .get(format!("http://127.0.0.1:{rs}/api/health?strict=1"))
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let v: Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
        if v.to_string().contains("does not answer since 2") {
            assert_eq!(status, 503, "{v}");
            assert!(
                v["stale"].as_array().unwrap().contains(&json!("units")),
                "{v}"
            );
            break;
        }
        assert!(Instant::now() < end, "{v}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The WSJT-X socket is this server's: its row says it listens.
#[tokio::test(flavor = "multi_thread")]
async fn health_says_the_wsjtx_listener() {
    if skip() {
        return;
    }
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let owns = [
        ("W1GIV_RUST_OWNS", "solar,spots,radio"),
        ("W1GIV_RUST_URL", NOWHERE),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("W1GIV_SOLAR_URL", NOWHERE),
        ("W1GIV_RBN", "0"),
    ];
    let p = pair_full(None, &owns, &[], &[("W1GIV_WSJTX_PORT", &port)]).await;
    // the socket is opened on a thread of its own: wait until it is
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let a = p.ask(p.rs, "GET", "/api/health", "", None).await;
        let v: Value = serde_json::from_slice(&a.body).unwrap();
        let w = v["feeds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "wsjtx")
            .unwrap();
        assert_eq!(w["enabled"], json!(true), "{w}");
        assert_eq!(w["error"], Value::Null, "{w}");
        if w["okAt"].is_string() {
            break;
        }
        assert!(Instant::now() < end, "{w}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// With the TypeScript server behind, it is the one that fetches the LoTW users list: not this one as well.
#[tokio::test(flavor = "multi_thread")]
async fn the_lotw_list_is_left_to_typescript_while_it_runs() {
    if skip() {
        return;
    }
    let list = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    list.set_nonblocking(true).unwrap();
    let url = format!("http://{}/lotw.csv", list.local_addr().unwrap());
    let port = std::net::UdpSocket::bind("0.0.0.0:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let owns = [
        ("W1GIV_RUST_OWNS", "solar,spots,radio"),
        ("W1GIV_RUST_URL", NOWHERE),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("W1GIV_SOLAR_URL", NOWHERE),
        ("W1GIV_RBN", "0"),
    ];
    let _p = pair_full(
        None,
        &owns,
        &[],
        &[
            ("W1GIV_WSJTX_PORT", &port),
            ("W1GIV_LOTW_USERS_URL", &url),
            ("W1GIV_LOTW_FIRST_MS", "10"),
        ],
    )
    .await;
    // many times the wait that was asked for
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(list.accept().is_err(), "the list was fetched here too");
}

#[tokio::test(flavor = "multi_thread")]
async fn tune_performance_and_status_like_typescript() {
    if skip() {
        return;
    }
    let (_d, helper) = script("echo no such store >&2; exit 2");
    let p = pair_full(None, &[("TQSL_CRQ_BIN", &helper)], &[], &[]).await;
    p.get(By::Rust, "/api/status").await;
    p.get(By::Rust, "/api/tune").await;
    for (k, v) in [
        ("tune.20m", r#"{"swr":1.4,"at":"2025-06-14T00:00:00.000Z"}"#),
        ("tune.40m", "[1,2]"),
        ("tune.auto", "true"),
        ("tune.keyed", "3"),
        ("tune.10m", "null"),
    ] {
        p.sql(
            "INSERT OR REPLACE INTO state (k, v) VALUES (?, ?)",
            &[&k, &v],
        );
    }
    let (_, v) = p.get(By::Rust, "/api/tune").await;
    assert_eq!(v["20m"]["swr"], json!(1.4), "{v}");

    for (body, ct) in [
        ("", "text/plain"),
        (r#"{"text":""}"#, "application/json"),
        (r#"{"other":1}"#, "application/json"),
        ("\"\"", "application/json"),
    ] {
        p.both_ct(
            By::Rust,
            "POST",
            "/api/perf/import-all",
            ct,
            Some(body.as_bytes()),
        )
        .await;
    }
    let all = "250614_031230    14.074 Rx FT8    -15  0.2 1200 K1AAA N0CALL -08\r\n\
250614_031245    14.074 Tx FT8      0  0.0 1500 K1AAA N0CALL R-12\n\
250614_031300    14.074 Rx FT8      3 -0.1  900 CQ K1ABC FM18\n\
250614_031315     7.074 Rx FT8     -1  1.0  700 CQ DX W2XYZ DM79\n\
250614_031330     7.074 Rx FT8     -1  1.0  700 N0CALL <K9ZZ> RR73\n\
250614_031345     3.573 Rx FT4     -1  1.0  700 CQ POTA K5AB EM10\n\
250614_031400    99.999 Rx FT8     -1  1.0  700 CQ K1ABC FM18\n\
250614_031415    14.074 Rx FT8     -1  1.0  700 RR73 73\n\
250631_250000    14.074 Rx FT8     -1  1.0  700 CQ W3AAA FM19\n\
not a line at all\n\n";
    let (status, v, _) = p
        .both_ct(
            By::Rust,
            "POST",
            "/api/perf/import-all",
            "text/plain",
            Some(all.as_bytes()),
        )
        .await;
    assert_eq!(status, 200, "{v}");
    assert!(v["rx"].as_i64().unwrap() >= 4 && v["tx"] == json!(1), "{v}");
    // the same again adds nothing; as JSON, and more lines than one transaction holds
    let body = json!({ "text": all }).to_string();
    p.both_ct(
        By::Rust,
        "POST",
        "/api/perf/import-all",
        "application/json",
        Some(body.as_bytes()),
    )
    .await;
    let many: String = (0..1300)
        .map(|i| {
            format!(
                "250613_{:02}{:02}{:02}    14.074 Rx FT8    -15  0.2 {} CQ K1ABC FM18\n",
                i / 3600,
                i / 60 % 60,
                i % 60,
                200 + i % 2000
            )
        })
        .collect();
    let (_, v, _) = p
        .both_ct(
            By::Rust,
            "POST",
            "/api/perf/import-all",
            "text/plain",
            Some(many.as_bytes()),
        )
        .await;
    assert_eq!(v["rx"], json!(1300), "{v}");
    let (_, v) = p.get(By::Rust, "/api/perf/status").await;
    assert!(v["sources"].as_array().unwrap().len() == 11, "{v}");

    // the WSPR poll's state, as the TypeScript server running the poll leaves it
    Connection::open(&p.rdb)
        .unwrap()
        .execute(
            r#"INSERT OR REPLACE INTO state (k, v) VALUES ('perf.wspr', '{"okAt":"2025-06-14T01:00:00.000Z","error":"invented"}')"#,
            [],
        )
        .unwrap();
    let a = p.ask(p.rs, "GET", "/api/perf/status", "", None).await;
    let v: Value = serde_json::from_slice(&a.body).unwrap();
    assert_eq!(
        v["wspr"],
        json!({ "okAt": "2025-06-14T01:00:00.000Z", "error": "invented" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_helper_that_is_not_there_is_said_like_typescript() {
    if skip() {
        return;
    }
    let p = pair_full(None, &[("TQSL_CRQ_BIN", "/nonexistent/tqsl-crq")], &[], &[]).await;
    let (_, v) = p.get(By::Rust, "/api/status").await;
    assert!(
        v["certificates"]["error"]
            .as_str()
            .unwrap()
            .ends_with("ENOENT"),
        "{v}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn net_changes_like_typescript() {
    if skip() {
        return;
    }
    let p = pair(None).await;
    p.sql(
        r#"INSERT INTO nets_directory (key, row, day, time, name, sponsor, location, type, audio, freqs, info, last_checked, rule, flagged)
           VALUES ('demo-net', 1, 'Tuesday', '8 PM', 'Demo Net', '', '', 'Traffic', '', '[{"freq":"146.520","offset":"","pl":"","label":""}]', '', '', '{"kind":"weekly","days":[2]}', 0)"#,
        &[],
    );
    p.send(
        By::Rust,
        "POST",
        "/api/nets/directory/demo-net/follow",
        &json!({}),
    )
    .await;
    p.send(
        By::Rust,
        "POST",
        "/api/nets/directory/demo-net/follow",
        &json!({}),
    )
    .await;
    p.send(
        By::Rust,
        "POST",
        "/api/nets/directory/no-such/follow",
        &json!({}),
    )
    .await;
    p.del(By::Rust, "/api/nets/directory/demo-net/follow").await;
    p.del(By::Rust, "/api/nets/directory/no-such/follow").await;

    for body in [
        json!({}),
        json!({ "name": "Invented Net", "recurrence": "Tuesday" }),
        json!({ "kind": "sked", "name": " Sked with K1ABC ", "recurrence": "2025-07-04", "time": "8:00PM", "freq": "14.285",
            "mode": "SSB", "tone": "100.0", "durationMin": "45", "ncs": "k1abc", "reminderMin": 15.6, "notes": "n",
            "status": "Proposed", "following": "false" }),
        json!({ "name": "Bad", "recurrence": "whenever", "time": "25:00", "durationMin": -1, "reminderMin": "x",
            "status": "maybe", "kind": "other" }),
        json!({ "name": "x".repeat(300), "recurrence": "1st & 3rd Sunday", "durationMin": "", "following": 0 }),
        json!({ "name": 7, "recurrence": "Monday", "durationMin": true, "notes": null }),
        json!([1, 2]),
    ] {
        p.send(By::Rust, "POST", "/api/nets/mine", &body).await;
    }
    let ids = p.ids("SELECT id FROM nets_mine ORDER BY id");
    assert!(ids.len() >= 4, "{ids:?}");
    for body in [
        json!({ "status": "confirmed" }),
        json!({ "name": "" }),
        json!({ "time": "", "durationMin": null, "reminderMin": "20" }),
        json!({}),
    ] {
        p.send(
            By::Rust,
            "PUT",
            &format!("/api/nets/mine/{}", ids[1]),
            &body,
        )
        .await;
    }
    p.send(By::Rust, "PUT", "/api/nets/mine/999", &json!({}))
        .await;
    for body in [
        json!({}),
        json!({ "source": "nowhere", "ref": "" }),
        json!({ "source": "directory", "ref": "demo-net", "occurrence": "2025-06-10", "heard": "K1ABC" }),
        json!({ "source": "directory", "ref": "demo-net", "occurrence": "2025-06-10", "notes": "again" }),
        json!({ "source": "directory", "ref": "no-such" }),
        json!({ "source": "mine", "ref": ids[0].to_string(), "name": "given" }),
        json!({ "source": "mine", "ref": ids[0] }),
        json!({ "source": "mine", "ref": "999" }),
        json!({ "source": "mine", "ref": "x" }),
    ] {
        p.send(By::Rust, "POST", "/api/nets/checkins", &body).await;
    }
    p.del(By::Rust, &format!("/api/nets/mine/{}", ids[0])).await;
    p.del(By::Rust, &format!("/api/nets/mine/{}", ids[0])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_operator_warning_like_typescript() {
    if skip() {
        return;
    }
    let p = pair(None).await;
    let post = "/api/setup/operator";
    for (body, by) in [
        (json!({}), By::Rust),
        (json!({ "ack": "true" }), By::Rust),
        (json!({ "ack": true }), By::Rust),
        (json!({ "ack": true, "psk": true }), By::Rust),
        (
            json!({ "ack": true, "licenseClass": "", "psk": false }),
            By::Rust,
        ),
        (
            json!({ "ack": true, "licenseClass": null, "psk": "yes" }),
            By::Rust,
        ),
        (json!({ "ack": true, "licenseClass": "emperor" }), By::Rust),
        (json!({ "ack": true, "licenseClass": 5 }), By::Rust),
        // a class to be written to the settings file: the TypeScript server writes it
        (json!({ "ack": true, "licenseClass": "extra" }), By::Ts),
        // and once it is the one set, this server takes the answer again
        (json!({ "ack": true, "licenseClass": "extra" }), By::Rust),
    ] {
        p.send(by, "POST", post, &body).await;
    }
    // a settings file that broke or went after it was read: nothing is accepted on the strength of the old reading
    let extra = json!({ "ack": true, "licenseClass": "extra" });
    let files = [p.tsdir.join("settings.json"), p.rdir.join("settings.json")];
    for now in [Some(r#"{"values":{"W1GIV_LIC"#), None] {
        for f in &files {
            std::fs::write(
                f,
                r#"{"values":{"W1GIV_LICENSE_CLASS":"extra"},"secrets":{}}"#,
            )
            .unwrap();
        }
        p.send(By::Rust, "POST", post, &extra).await;
        p.sql("DELETE FROM state WHERE k = 'operator.ack'", &[]);
        for f in &files {
            match now {
                Some(text) => std::fs::write(f, text).unwrap(),
                None => std::fs::remove_file(f).unwrap(),
            }
        }
        p.send(By::Ts, "POST", post, &extra).await;
    }
    let p = pair_full(None, &[("W1GIV_LICENSE_CLASS", "general")], &[], &[]).await;
    p.send(
        By::Rust,
        "POST",
        post,
        &json!({ "ack": true, "licenseClass": "general" }),
    )
    .await;
    p.send(By::Rust, "POST", post, &json!({ "ack": true }))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn certificate_requests_like_typescript() {
    if skip() {
        return;
    }
    let (_d, helper) = script(
        r#"if [ "$1" = request ]; then echo "$CRQ_CALL|$CRQ_NAME|$CRQ_ADDR1|$CRQ_ADDR2|$CRQ_CITY|$CRQ_STATE|$CRQ_ZIP|$CRQ_COUNTRY|$CRQ_EMAIL|$CRQ_DXCC|$CRQ_NOT_BEFORE|$CRQ_NOT_AFTER" > "$2"; [ "$CRQ_NAME" = Fail ] && { echo "tqsllib said no" >&2; exit 5; }; fi; exit 0"#,
    );
    let env = [
        ("TQSL_CRQ_BIN", helper.as_str()),
        ("TQSL_KEY_PASSWORD", "invented-pass-0001"),
    ];
    let p = pair_full(None, &env, &[], &[]).await;
    let post = "/api/setup/certificate/request";
    let good = json!({ "name": "Pat Example", "addr1": "1 Example Way", "city": "Testville", "state": "CO", "zip": "00000",
        "email": "n0call@example.org", "notBefore": "2015-01-01" });
    let with = |k: &str, v: Value| {
        let mut b = good.clone();
        b[k] = v;
        b
    };
    for body in [
        json!({}),
        with("call", json!("no")),
        with("call", json!("k1abc/p")),
        with("name", json!(" ")),
        with("city", json!("a\nb")),
        with("notBefore", json!("2015-02-30")),
        with("notAfter", json!("soon")),
        with("notAfter", json!("2030-01-01")),
        with("email", json!("nobody")),
        // JavaScript's white space: U+FEFF is some, U+0085 is not
        with("email", json!("a\u{feff}b@example.org")),
        with("email", json!("a\u{85}b@example.org")),
        with("email", json!("a\u{a0}b@example.org")),
        with("dxcc", json!("0")),
        with("dxcc", json!(1.5)),
        with("dxcc", json!("110")),
        good.clone(),
        with("name", json!("Fail")),
    ] {
        p.send(By::Rust, "POST", post, &body).await;
    }
    let made = |dir: &Path| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = std::fs::read_dir(dir.join("requests"))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (
                    e.file_name().into_string().unwrap(),
                    std::fs::read_to_string(e.path()).unwrap(),
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(made(&p.tsdir), made(&p.rdir));
    // with no passphrase the TypeScript server makes one and keeps it
    let p = pair_full(None, &[("TQSL_CRQ_BIN", helper.as_str())], &[], &[]).await;
    p.send(By::Ts, "POST", post, &good).await;
}

/// One upload to both: the answers, and whether this server's was handed back.
async fn upload(p: &Pair, name: &str, pass: Option<&str>, bytes: &[u8]) -> (u16, Value, bool) {
    let send = async |port: u16| {
        let mut b = p
            .client
            .post(format!(
                "http://127.0.0.1:{port}/api/setup/certificate/upload?name={name}"
            ))
            .header("X-W1GIV", "1")
            .header("Content-Type", "application/octet-stream")
            .body(bytes.to_vec());
        if let Some(pass) = pass {
            b = b.header("X-P12-Password", pass);
        }
        let r = b.send().await.unwrap();
        let status = r.status().as_u16();
        let text = harness::mask(&r.text().await.unwrap());
        (
            status,
            serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
        )
    };
    let t = send(p.ts.port).await;
    let before = p.seen.lock().unwrap().len();
    let r = send(p.rs).await;
    let went = p.seen.lock().unwrap()[before..]
        .iter()
        .any(|l| l.contains("/api/setup/"));
    assert_eq!(t, r, "upload {name}");
    (t.0, t.1, went)
}

#[tokio::test(flavor = "multi_thread")]
async fn certificate_uploads_like_typescript() {
    if skip() {
        return;
    }
    let (_d, helper) = script(
        r#"case "$1" in list) printf 'N0CALL\tdxcc=291\tstatus=active\tserial=7\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30\n';; esac; exit 0"#,
    );
    let env = [
        ("TQSL_CRQ_BIN", helper.as_str()),
        ("TQSL_KEY_PASSWORD", "invented-pass-0001"),
        ("P12_PASSWORD", "invented-p12-0002"),
        ("W1GIV_RUST_OWNS", "sync"),
        ("W1GIV_RUST_URL", NOWHERE),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("LOTW_BASE_URL", NOWHERE),
    ];
    let p = pair_full(None, &env, &[], &[("W1GIV_RUST_SCHEDULE", "off")]).await;
    for (name, pass, bytes) in [
        ("notes.txt", None, b"x".as_slice()),
        ("a.tq6", None, b""),
        ("a.p12", None, b"invented backup"),
    ] {
        let (status, _, went) = upload(&p, name, pass, bytes).await;
        assert!(status == 422 && !went, "{name}: {status}");
    }
    let (status, v, went) =
        upload(&p, "my%20cert.tq6", None, b"<usercert>invented</usercert>").await;
    assert!(
        status == 200 && !went && v["installed"] == json!(true),
        "{v}"
    );
    let (_, v, _) = upload(&p, "my%20cert.tq6", None, b"<usercert>invented</usercert>").await;
    assert_eq!(v["detail"], json!("this file was installed before"), "{v}");
    let (_, v, _) = upload(&p, "my%20cert.tq6", None, b"<usercert>another</usercert>").await;
    assert_eq!(v["installed"], json!(true), "{v}");
    let (_, v, went) = upload(&p, "b.p12", Some("invented-p12-0002"), b"invented backup").await;
    assert!(!went && v["installed"] == json!(true), "{v}");
    let (_, _, went) = upload(&p, "c.p12", Some("another"), b"invented backup 2").await;
    assert!(went, "a passphrase to be kept is TypeScript's");
    let (status, _, went) = upload(&p, "big.tq6", None, &vec![1u8; 300 * 1024]).await;
    assert!(status == 413 && went, "{status}");
}

/// An upload the TypeScript server installs keeps this server's inbox watcher out until it has answered, also when
/// the sender has gone, and lets it in again afterwards, also when the forward failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_forwarded_upload_keeps_the_inbox_watcher_out() {
    if skip() {
        return;
    }
    // an import writes its file's name down, then waits for `go-<name>` (a dropped file needs none)
    let (d, helper) = script(
        r#"D=$(dirname "$0"); case "$1" in list) exit 0;; import) n=$(basename "$2"); echo "$n" >> "$D/calls"; case "$n" in drop*) exit 0;; esac; i=0; while [ ! -e "$D/go-$n" ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done;; esac; exit 0"#,
    );
    let env = [
        ("TQSL_CRQ_BIN", helper.as_str()),
        ("TQSL_KEY_PASSWORD", "invented-pass-0001"),
        ("W1GIV_RUST_OWNS", "sync"),
        ("W1GIV_RUST_URL", NOWHERE),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("LOTW_BASE_URL", NOWHERE),
    ];
    let p = pair_full(None, &env, &[], &[("W1GIV_INBOX_MS", "100")]).await;
    let calls = || std::fs::read_to_string(d.path().join("calls")).unwrap_or_default();
    let count = |name: &str| calls().lines().filter(|l| l.ends_with(name)).count();
    let until = async |name: &str| {
        let end = Instant::now() + Duration::from_secs(60);
        while count(name) == 0 {
            assert!(Instant::now() < end, "never imported {name}: {:?}", calls());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let post = |name: &str, pass: Option<&str>, body: &str| {
        let mut b = p
            .client
            .post(format!(
                "http://127.0.0.1:{}/api/setup/certificate/upload?name={name}",
                p.rs
            ))
            .header("X-W1GIV", "1")
            .body(body.to_string());
        if let Some(pass) = pass {
            b = b.header("X-P12-Password", pass);
        }
        tokio::spawn(b.send())
    };
    // ten rounds of the watcher: an absence cannot be waited for any other way
    let rounds = || tokio::time::sleep(Duration::from_secs(1));
    let dropped = |name: &str| {
        let file = format!("<usercert>{name}</usercert>");
        std::fs::write(p.rdir.join("inbox").join(name), file).unwrap();
    };

    // no backup passphrase yet: the upload is the TypeScript server's
    let up = post("first.tq6", None, "<usercert>invented</usercert>");
    until("first.tq6").await;
    rounds().await;
    assert_eq!(count("first.tq6"), 1, "{:?}", calls());
    std::fs::write(d.path().join("go-first.tq6"), "").unwrap();
    assert_eq!(up.await.unwrap().unwrap().status().as_u16(), 200);
    dropped("drop1.tq6");
    until("drop1.tq6").await;

    // the sender goes away while the TypeScript server is still at it
    let up = post("gone.p12", Some("another passphrase"), "invented backup");
    until("gone.p12").await;
    up.abort();
    assert!(up.await.is_err());
    rounds().await;
    assert_eq!(count("gone.p12"), 1, "{:?}", calls());
    std::fs::write(d.path().join("go-gone.p12"), "").unwrap();
    dropped("drop2.tq6");
    until("drop2.tq6").await;

    // a forward that fails lets the watcher in again
    let Pair {
        _ts2, client, rs, ..
    } = p;
    drop(_ts2);
    let r = client
        .post(format!(
            "http://127.0.0.1:{rs}/api/setup/certificate/upload?name=late.p12"
        ))
        .header("X-W1GIV", "1")
        .header("X-P12-Password", "a third passphrase")
        .body("invented")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 502);
    let inbox = p.rdir.join("inbox");
    std::fs::write(inbox.join("drop3.tq6"), "<usercert>drop3</usercert>").unwrap();
    until("drop3.tq6").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn encoded_callsigns_like_typescript() {
    if skip() {
        return;
    }
    let p = pair(None).await;
    for path in [
        "/api/lookup/VP2E%2FW1AW",
        "/api/lookup/k1abc%2fp",
        "/api/lookup/K1ABC%20",
        "/api/lookup/%E0%A4%A",
        "/api/lookup/K1%ZZ",
        "/api/dxcc/VP2E%2FW1AW",
        "/api/dxcc/K1ABC%2FMM",
        "/api/dxcc/%C5%BF1ABC",
        "/api/dxcc/%",
        "/api/part97/section/97%2E1",
        "/api/part97/section/97.1%",
    ] {
        p.get(By::Rust, path).await;
    }
}

/// Advice that has something to say: what QRZ said of each call is in the cache, so nobody is asked (the address given
/// for QRZ answers nothing).
#[tokio::test(flavor = "multi_thread")]
async fn card_advice_from_the_cache_like_typescript() {
    if skip() {
        return;
    }
    let env = [
        ("W1GIV_FAKE_NOW", ""),
        ("QRZ_USERNAME", "n0call-invented"),
        ("QRZ_PASSWORD", "invented-qrz-pass-0001"), // gitleaks:allow (invented)
        ("W1GIV_QRZ_XML_URL", NOWHERE),
        ("W1GIV_CALLOOK", "off"),
    ];
    let p = pair_full(None, &env, &[], &[]).await;
    let now = w1giv_core::log::iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
    );
    p.sql(
        "UPDATE qsos SET fields = json_set(fields, '$.QSL_VIA', 'k1via') WHERE id % 11 = 3",
        &[],
    );
    let calls: Vec<String> = {
        let c = Connection::open(&p.ts.db).unwrap();
        let mut st = c
            .prepare("SELECT DISTINCT call FROM qsos ORDER BY call")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let cache = |call: &str, raw: Value| {
        let data = json!({ "fields": {}, "raw": raw }).to_string();
        p.sql(
            "INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)",
            &[&call, &now, &data],
        );
    };
    for (i, call) in calls.iter().enumerate() {
        let manager = ["", "", "K1MGR", "QSL VIA K2MGR PSE", "bureau only", ""][i % 6];
        let flag = |n: usize| ["1", "0", ""][(i / n) % 3];
        cache(
            call,
            json!({ "call": call, "name_fmt": "PAT <EXAMPLE> & SON", "addr1": "1 Example Way", "addr2": "Testville",
                "state": "CO", "zip": "00000", "country": "United States", "qslmgr": manager,
                "lotw": flag(1), "eqsl": flag(3), "mqsl": flag(2) }),
        );
    }
    for m in ["K1MGR", "K2MGR", "K1VIA"] {
        cache(
            m,
            json!({ "call": m, "name_fmt": "Manager", "addr1": "2 Example Way", "addr2": "Mockton", "country": "Canada" }),
        );
    }
    let (_, v) = p.get(By::Rust, "/api/qsl/suggest").await;
    let list = v.as_array().unwrap();
    assert!(!list.is_empty(), "{v}");
    let ids: Vec<i64> = list.iter().map(|x| x["qsoId"].as_i64().unwrap()).collect();
    for id in &ids {
        p.send(By::Rust, "POST", "/api/qsl/cards", &json!({ "qsoId": id }))
            .await;
    }
    let more = p.ids(
        "SELECT id FROM qsos WHERE id NOT IN (SELECT qso_id FROM qsl_cards) ORDER BY id LIMIT 30",
    );
    for (i, id) in more.iter().enumerate() {
        let body = match i % 3 {
            0 => json!({ "qsoId": id, "route": "direct" }),
            1 => json!({ "qsoId": id, "via": "" }),
            _ => json!({ "qsoId": id, "route": null }),
        };
        p.send(By::Rust, "POST", "/api/qsl/cards", &body).await;
    }
    let cards = p.ids("SELECT id FROM qsl_cards ORDER BY id");
    for id in &cards {
        p.get(By::Rust, &format!("/api/qsl/cards/{id}/advice"))
            .await;
    }
    p.sql(
        "UPDATE qsl_cards SET route = 'manager', via = 'K2MGR' WHERE id % 4 = 1",
        &[],
    );
    for id in cards.iter().take(12) {
        p.get(By::Rust, &format!("/api/qsl/cards/{id}/advice"))
            .await;
    }
    let all: Vec<String> = cards.iter().map(i64::to_string).collect();
    let labels = format!("/api/qsl/labels?kind=address&ids={}", all.join(","));
    p.get(By::Rust, &labels).await;
    p.send(
        By::Rust,
        "PUT",
        "/api/qsl/settings",
        &json!({ "returnAddress": "3 Example Way\nTestville <CO>" }),
    )
    .await;
    p.get(By::Rust, &labels).await;
}

const INLINE_HASH: &str = "'sha256-iR8Alp7OdIpdEAAeHtyxlb47XKPxYbt2sE7RG3X3b54='";

struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        // the whole group: `tsx` is a wrapper, and killing it alone leaves its Node process
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_web_app_files_like_typescript() {
    use std::os::unix::process::CommandExt;
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let app = work.path().join("app");
    let web = app.join("web/dist");
    std::fs::create_dir_all(web.join("fonts")).unwrap();
    std::fs::copy(root().join("package.json"), app.join("package.json")).unwrap();
    std::fs::write(
        web.join("index.html"),
        format!(
            "<!doctype html><link href=\"/app.css\"><script src=\"/app.js\"></script><script src=\"/missing.js\"></script>\
             <script src=\"/../secret.js\"></script><a href=\"/x.png\">x</a><p>{}</p>",
            "invented text ".repeat(200)
        ),
    )
    .unwrap();
    std::fs::write(web.join("app.js"), "console.log('invented');\n".repeat(200)).unwrap();
    std::fs::write(web.join("app.css"), "body{}").unwrap();
    std::fs::write(web.join("x.png"), vec![7u8; 4000]).unwrap();
    std::fs::write(web.join("about.html"), "<p>invented</p>").unwrap();
    std::fs::write(web.join(".hidden"), "invented").unwrap();
    std::fs::write(web.join("fonts/a b.woff2"), "invented font").unwrap();
    std::fs::write(app.join("web/secret.js"), "not served").unwrap();

    let mut ts = std::process::Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("static-serve.ts"))
        .arg(&web)
        .current_dir(root())
        .stdout(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let ts_port = first_line(&mut ts)["port"].as_u64().unwrap() as u16;
    let _ts = Child(ts);
    let data = work.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let env: std::collections::HashMap<String, String> = [
        ("W1GIV_DATA", data.to_str().unwrap()),
        (
            "W1GIV_STATIONS",
            root().join("test/fixtures/stations.yaml").to_str().unwrap(),
        ),
        ("TZ", "America/Denver"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let o = w1giv_server::Options {
        env,
        ts_url: NOWHERE.into(),
        app_root: app.clone(),
    };
    let (addr, task) = w1giv_server::serve(&o, "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let _server = harness::Server(task);

    // the current hash of app.js, as the index names it
    let index = raw(ts_port, "GET /", &[]);
    let at = index
        .2
        .windows(10)
        .position(|w| w == b"/app.js?v=")
        .unwrap()
        + 10;
    let hash = String::from_utf8_lossy(&index.2[at..at + 20]).into_owned();
    let tag = format!("if-none-match: W/\"{hash}\"");
    let current = format!("GET /app.js?v={hash}");
    let mut n = 0;
    for line in [
        "GET /",
        "HEAD /",
        "GET /index.html",
        "GET /logbook",
        "GET /a/b/c?x=1",
        "GET /app.js",
        "HEAD /app.js",
        current.as_str(),
        "GET /app.js?v=old",
        "GET /app.js/",
        "GET /app.css",
        "GET /x.png",
        "GET /about.html",
        "GET /.hidden",
        "GET /fonts/a%20b.woff2",
        "GET /fonts",
        "GET /%2e%2e/secret.js",
        "GET /..%2fsecret.js",
        "GET /fonts/..%2f..%2fsecret.js",
        "GET //app.js",
        "GET /%E0%A4%A",
        "GET /app.js%00",
        "GET /api",
    ] {
        for headers in [
            &[][..],
            &["accept-encoding: gzip"],
            &["accept-encoding: br, gzip"],
            &[tag.as_str()],
        ] {
            let t = raw(ts_port, line, headers);
            let r = raw(addr.port(), line, headers);
            assert_eq!(t.0, r.0, "{line} {headers:?}");
            assert_eq!(t.1, r.1, "{line} {headers:?}");
            let plain = |a: &(u16, std::collections::BTreeMap<String, String>, Vec<u8>)| {
                unpack(a.1.get("content-encoding").map(String::as_str), &a.2)
            };
            assert_eq!(plain(&t), plain(&r), "{line} {headers:?}");
            assert!(!plain(&r).windows(10).any(|w| w == b"not served"), "{line}");
            n += 1;
        }
    }
    assert_eq!(n, 92);
}

/// The Leptos pages under /next/: files and deep links, the year-long cache only for names that hold their hash, the
/// wider policy only there, and nothing of it at / or when they are not built.
#[tokio::test(flavor = "multi_thread")]
async fn the_new_pages_under_next() {
    let work = tempfile::tempdir().unwrap();
    let app = work.path().join("app");
    let (dist, next) = (app.join("web/dist"), app.join("web/next"));
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::create_dir_all(next.join("maps")).unwrap();
    std::fs::write(app.join("package.json"), "{}").unwrap();
    std::fs::write(dist.join("index.html"), "<!doctype html><p>today's app</p>").unwrap();
    let inline = "import init from '/next/w-0123456789abcdef.js';init();";
    std::fs::write(
        next.join("index.html"),
        format!(
            "<!doctype html><script type=\"module\">{inline}</script><p>{}</p>",
            "new pages ".repeat(200)
        ),
    )
    .unwrap();
    std::fs::write(next.join("w-0123456789abcdef.js"), "// glue\n".repeat(300)).unwrap();
    std::fs::write(next.join("w-0123456789abcdef_bg.wasm"), vec![1u8; 4000]).unwrap();
    std::fs::write(next.join("maps/us.json"), "{}").unwrap();
    let data = work.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let o = w1giv_server::Options {
        env: [("W1GIV_DATA".to_string(), data.to_str().unwrap().to_string())].into(),
        ts_url: NOWHERE.into(),
        app_root: app.clone(),
    };
    let (addr, task) = w1giv_server::serve(&o, "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let _server = harness::Server(task);
    let get = |line: &str| {
        let r = raw(addr.port(), line, &["accept-encoding: br"]);
        let body = unpack(r.1.get("content-encoding").map(String::as_str), &r.2);
        (r.0, r.1, String::from_utf8_lossy(&body).into_owned())
    };
    for line in [
        "GET /next",
        "GET /next/",
        "GET /next/grids",
        "GET /next/a/b?c=1",
    ] {
        let (status, h, body) = get(line);
        assert_eq!(status, 200, "{line}");
        assert!(body.contains("new pages"), "{line}");
        assert_eq!(h["cache-control"], "no-cache", "{line}");
        let csp = &h["content-security-policy"];
        // sha256 of the inline script, worked out outside this program
        assert!(
            csp.contains("script-src 'self' 'wasm-unsafe-eval' 'sha256-"),
            "{csp}"
        );
        assert!(csp.contains(INLINE_HASH), "{csp}");
        assert!(csp.contains("default-src 'self'"), "{csp}");
    }
    let (status, h, body) = get("GET /next/w-0123456789abcdef.js");
    assert_eq!(status, 200);
    assert!(body.starts_with("// glue"));
    assert!(h["cache-control"].contains("immutable"), "{h:?}");
    assert_eq!(h["content-encoding"], "br");
    let (status, h, body) = get("GET /next/w-0123456789abcdef_bg.wasm");
    assert_eq!((status, body.len()), (200, 4000));
    assert_eq!(h["content-type"], "application/wasm");
    assert_eq!(h["content-encoding"], "br");
    assert!(h["cache-control"].contains("immutable"), "{h:?}");
    let (_, h, body) = get("GET /next/maps/us.json");
    assert_eq!(body, "{}");
    assert!(
        !h.get("cache-control")
            .is_some_and(|c| c.contains("immutable")),
        "{h:?}"
    );
    // nothing above /next/ changes
    for line in ["GET /", "GET /grids", "GET /nextdoor"] {
        let (status, h, body) = get(line);
        assert_eq!(status, 200, "{line}");
        assert!(body.contains("today's app"), "{line}");
        assert!(!h["content-security-policy"].contains("wasm"), "{line}");
    }
    let (_, _, body) = get("GET /next/%2e%2e/dist/index.html");
    assert!(
        body.contains("today's app") || body.contains("new pages"),
        "{body}"
    );
    // not built: /next is one more page of today's app
    std::fs::remove_dir_all(&next).unwrap();
    assert!(get("GET /next/grids").2.contains("today's app"));
}

/// A request written as it stands (no client tidies its path): status, headers but the date and lengths, body.
fn raw(
    port: u16,
    line: &str,
    headers: &[&str],
) -> (u16, std::collections::BTreeMap<String, String>, Vec<u8>) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let more: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    write!(
        s,
        "{line} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{more}\r\n"
    )
    .unwrap();
    let mut got = vec![];
    s.read_to_end(&mut got).unwrap();
    let end = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&got[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        // how long the packed bytes are depends on the packer
        .filter(|(k, v)| !SKIP.contains(&k.as_str()) && !(k == "content-length" && v.is_empty()))
        .collect();
    (status, headers, got[end + 4..].to_vec())
}

fn unpack(encoding: Option<&str>, body: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = vec![];
    match encoding {
        _ if body.is_empty() => {}
        Some("br") => {
            brotli::Decompressor::new(body, 4096)
                .read_to_end(&mut out)
                .unwrap();
        }
        Some("gzip") => {
            flate2::read::GzDecoder::new(body)
                .read_to_end(&mut out)
                .unwrap();
        }
        _ => out = body.to_vec(),
    }
    out
}
