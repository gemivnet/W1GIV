//! `W1GIV_SERVER=rust-only` against `w1giv serve`: the real TypeScript server and the Rust server that runs alone,
//! each started on its own copy of the same data folder, must leave the same log and say the same. Nothing they do
//! leaves this machine. Needs `tsx` and `node`. Invented data only.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::*;
use harness::*;
use serde_json::json;

/// The tables, indexes and triggers, and every row but the times.
fn assert_same_logs(a: &Data, b: &Data, skip: &[&str]) {
    assert_eq!(a.schema(), b.schema());
    let mut skip = skip.to_vec();
    skip.push("state");
    compare_dbs(&a.db_path(), &b.db_path(), &skip).unwrap();
    // `solar.error`: the TypeScript server keeps it in memory
    let state = |d: &Data| {
        rows_of(
            &d.db(),
            "SELECT k, v FROM state WHERE k NOT IN ('solar.error', 'perf.wspr') ORDER BY k",
        )
    };
    assert_eq!(state(a), state(b));
}

#[tokio::test]
async fn a_brand_new_data_folder_is_made_as_the_typescript_server_makes_it() {
    let (a, b) = (Data::new(None), Data::new(None));
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    for path in [
        "/api/version",
        "/api/setup",
        "/api/settings",
        "/api/stations",
        "/api/qsos",
        "/api/status",
        "/api/rigs",
        "/api/noise",
        "/api/digital/messages",
        "/api/contest/sessions",
        "/api/wsjtx/pending",
        "/api/psk",
    ] {
        let (x, y) = (
            ts.ask("GET", path, None).await,
            rs.ask("GET", path, None).await,
        );
        assert_eq!(x.0, y.0, "{path}: {x:?} {y:?}\n{}", rs.log_text());
        if path != "/api/version" {
            assert_eq!(
                mask(&x.1.replace(&a.path(), "DIR")),
                mask(&y.1.replace(&b.path(), "DIR")),
                "{path}"
            );
        }
    }
    ts.stop();
    rs.stop();
    assert_eq!(a.read("tqsl/station_data"), b.read("tqsl/station_data"));
    assert!(!b.dir.path().join("data/backups").exists());
    assert_same_logs(&a, &b, &["events", "part97_meta"]);
}

#[tokio::test]
async fn an_older_log_is_copied_first_and_upgraded_as_the_typescript_server_does() {
    let a = Data::seeded().await;
    a.age();
    a.db()
        .execute_batch(
            "INSERT INTO rigs_memories (name, freq_hz, mode, offset_hz, notes, created_at, updated_at) VALUES
               ('a', 146520000, 'FM', 600000, 'CHIRP tone mode DTCS 023 NR; hill', '2025-01-01', '2025-01-01'),
               ('b', 146940000, 'FM', -600000, 'RX only (CHIRP Duplex off); CHIRP tone mode Cross Tone->DTCS', '2025-01-01', '2025-01-01'),
               ('c', 146550000, 'FM', 0, 'plain', '2025-01-01', '2025-01-01')",
        )
        .unwrap();
    let b = a.copy();
    let before = a.dump();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    for path in [
        "/api/rigs",
        "/api/noise",
        "/api/status",
        "/api/qsos",
        "/api/contest/sessions",
        "/api/wsjtx/pending",
        "/api/psk",
    ] {
        assert_eq!(ts.ask("GET", path, None).await.0, 200, "{path}");
        assert_eq!(
            rs.ask("GET", path, None).await.0,
            200,
            "{path}: {}",
            rs.log_text()
        );
    }
    ts.stop();
    rs.stop();
    let (ba, bb) = (a.backups(), b.backups());
    assert_eq!(ba, bb);
    assert_eq!(bb.len(), 1, "{bb:?}");
    assert!(bb[0].ends_with("-schema3.sqlite"), "{bb:?}");
    // the copy is the log as it was
    assert_eq!(
        dump_of(&b.dir.path().join("data/backups").join(&bb[0])),
        before
    );
    assert!(
        rs_said(&b, "upgrading the log from schema 3 to 7"),
        "{}",
        b.logs()
    );
    assert_same_logs(&a, &b, &["events", "part97_meta"]);
}

#[tokio::test]
async fn a_newer_log_is_refused_and_left_alone() {
    let a = Data::seeded().await;
    a.db().execute_batch("PRAGMA user_version = 99").unwrap();
    let b = a.copy();
    let before = a.dump();
    let said = |(ok, text): (bool, String)| {
        assert!(!ok, "{text}");
        text.lines()
            .find(|l| l.contains("newer W1GIV"))
            .unwrap_or_else(|| panic!("{text}"))
            .to_string()
    };
    let x = said(a.run_to_end(Kind::Ts));
    let y = said(b.run_to_end(Kind::Alone));
    assert_eq!(x, y);
    assert_eq!(b.dump(), before);
    assert!(b.backups().is_empty());
}

#[tokio::test]
async fn profiles_gone_from_a_log_with_contacts_stop_the_start() {
    let a = Data::seeded().await;
    std::fs::write(a.dir.path().join("stations.yaml"), "stations: []\n").unwrap();
    let b = a.copy();
    let (ok_ts, x) = a.run_to_end(Kind::Ts);
    let (ok_rs, y) = b.run_to_end(Kind::Alone);
    assert!(!ok_ts && !ok_rs, "{x}\n{y}");
    let line = |s: &str, d: &Data| {
        s.lines()
            .find(|l| l.contains("no station profiles"))
            .unwrap_or_else(|| panic!("{s}"))
            .replace(&d.path(), "DIR")
    };
    assert_eq!(line(&x, &a), line(&y, &b));
}

/// The stored settings without what differs by chance: the sealed text of a secret.
fn stored(d: &Data) -> (String, Vec<String>) {
    let text = d.read("settings.json").unwrap_or_else(|| "{}".into());
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let secrets = v["secrets"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    (v["values"].to_string(), secrets)
}

fn mode(d: &Data, file: &str) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(d.dir.path().join("data").join(file))
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

#[tokio::test]
async fn settings_are_checked_written_and_sealed_as_the_typescript_server_does() {
    let a = Data::seeded().await;
    let b = a.copy();
    // the log's own `operator.ack` from the seed
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let puts = [
        json!({ "LOTW_USERNAME": "  n0call  ", "LOTW_PASSWORD": "invented-pass-0001" }), // gitleaks:allow (invented)
        json!({ "LOTW_USERNAME": "n0call" }),
        json!({ "LOTW_PASSWORD": "invented-pass-0001" }), // gitleaks:allow (invented)
        json!({ "LOTW_USERNAME": "k1abc", "LOTW_PASSWORD": null }),
        json!({ "LOTW_PASSWORD": "short" }), // gitleaks:allow (invented)
        json!({ "QRZ_USERNAME": 12345 }),
        json!({ "NOPE": "x" }),
        json!({ "W1GIV_DXCLUSTER": "off" }),
        json!({ "SYNC_AT": "25:00", "TZ": "America/Denver" }),
        json!({ "SYNC_AT": "04:15", "TZ": "america/denver" }),
        json!({ "TZ": "Nowhere/Town" }),
        json!({ "TZ": "UTC+5" }),
        json!({ "W1GIV_HOME_LATLON": "39.70, -105.00" }),
        json!({ "W1GIV_HOME_LATLON": "39.70 -105" }),
        json!({ "W1GIV_HOME_LATLON": "91, 0" }),
        json!({ "W1GIV_HOME_LATLON": "north" }),
        json!({ "W1GIV_LICENSE_CLASS": "extra" }),
        json!({ "W1GIV_LICENSE_CLASS": "novice-ish" }),
        json!({ "W1GIV_HOSTS": "bad host" }),
        json!({ "W1GIV_WSJTX_ALLOW": "192.0.2.0/24, !192.0.2.5" }),
        json!({ "W1GIV_WSJTX_ALLOW": "everyone" }),
        json!({ "KUMA_PUSH_URL": "ftp://192.0.2.1/x" }),
        json!({ "KUMA_PUSH_URL": "http://192.0.2.1:9/push" }),
        json!({ "W1GIV_NET_DIRECTORY_CSV": "/tmp/nets.csv", "W1GIV_HAMFEST_CSV": "sheet" }),
        json!({ "HAMQTH_USERNAME": "two\nlines" }),
        json!({ "QRZ_LOGBOOK:home": "0000-1111-2222", "QRZ_LOGBOOK:oldqth": "3333-4444" }),
        json!({ "QRZ_LOGBOOK:home": null }),
        json!({ "QRZ_LOGBOOK:nowhere": "3333-4444" }),
        json!({ "QRZ_LOGBOOK:home": "a b" }),
        json!({ "QRZ_LOGBOOKS": "home" }),
        json!({ "CLUBLOG_TOKEN": "" }),
        json!({}),
        json!([1, 2]),
    ];
    for body in puts {
        let x = ts.ask("PUT", "/api/settings", Some(body.clone())).await;
        let y = rs.ask("PUT", "/api/settings", Some(body.clone())).await;
        assert_eq!(x, y, "PUT {body}\n{}", rs.log_text());
        assert_eq!(stored(&a), stored(&b), "PUT {body}");
    }
    // the license class and PSK Reporter from the operator step
    for body in [
        json!({ "ack": true, "licenseClass": "general", "psk": false }),
        json!({ "ack": true, "licenseClass": "" }),
        json!({ "ack": true, "licenseClass": "wizard" }),
        json!({ "ack": false }),
        json!({ "ack": true, "licenseClass": "technician" }),
    ] {
        let x = ts
            .ask("POST", "/api/setup/operator", Some(body.clone()))
            .await;
        let y = rs
            .ask("POST", "/api/setup/operator", Some(body.clone()))
            .await;
        assert_eq!(x, y, "operator {body}\n{}", rs.log_text());
        assert_eq!(stored(&a), stored(&b), "operator {body}");
    }
    let x = ts.ask("GET", "/api/settings", None).await;
    let y = rs.ask("GET", "/api/settings", None).await;
    assert_eq!(x, y);
    assert_eq!(
        (mode(&b, "settings.json"), mode(&b, "secret.key")),
        (mode(&a, "settings.json"), mode(&a, "secret.key"))
    );
    assert_eq!(mode(&b, "settings.json"), 0o600);
    // the same layout
    let shape = |d: &Data| {
        let s = d.read("settings.json").unwrap();
        let secrets: serde_json::Value = serde_json::from_str(&s).unwrap();
        secrets["secrets"]
            .as_object()
            .unwrap()
            .values()
            .fold(s.clone(), |s, v| s.replace(v.as_str().unwrap(), "SEALED"))
    };
    assert_eq!(shape(&a), shape(&b));
    ts.stop();
    rs.stop();
    // each server reads what the other wrote, secrets and all
    let (a2, b2) = (a.copy(), b.copy());
    let ts_on_rust = b2.start(Kind::Ts, &[]).await;
    let rs_on_ts = a2.start(Kind::Alone, &[]).await;
    assert_eq!(ts_on_rust.ask("GET", "/api/settings", None).await, x);
    assert_eq!(rs_on_ts.ask("GET", "/api/settings", None).await, x);
}

#[tokio::test]
async fn a_certificate_request_and_upload_make_and_keep_passphrases() {
    let a = Data::seeded().await;
    let b = a.copy();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let both = async |method: &str, path: &str, body: Option<serde_json::Value>| {
        let x = ts.ask(method, path, body.clone()).await;
        let y = rs.ask(method, path, body).await;
        assert_eq!(x, y, "{path}\n{}", rs.log_text());
        x
    };
    let ask = json!({ "name": "Pat Example", "addr1": "1 Main St", "city": "Anytown", "zip": "80000", "email": "pat@example.org", "notBefore": "2024-01-01" });
    both("POST", "/api/setup/certificate/request", Some(ask)).await;
    assert_eq!(stored(&a), stored(&b));
    assert_eq!(stored(&b).1, ["TQSL_KEY_PASSWORD"]);
    // a .tq6: the backup passphrase is made too
    both(
        "POST",
        "/api/setup/certificate/upload?name=n0call.tq6",
        None,
    )
    .await;
    let up = async |d: &Data, r: &Running, name: &str, bytes: Vec<u8>, pass: &str| {
        let res = reqwest::Client::new()
            .post(format!(
                "{}/api/setup/certificate/upload?name={name}",
                r.base
            ))
            .header("x-w1giv", "1")
            .header("x-p12-password", pass)
            .body(bytes)
            .send()
            .await
            .unwrap();
        let status = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        (status, mask(&text.replace(&d.path(), "DIR")), stored(d))
    };
    for (name, bytes, pass) in [
        ("n0call.tq6", b"<usercert>invented</usercert>".to_vec(), ""),
        // bytes of its own: the same file again is tried at once here and made to wait there (alone_faults.rs)
        ("n0call.p12", b"invented p12".to_vec(), "invented-p12-pass"), // gitleaks:allow (invented)
        ("big.tq6", vec![b'x'; 256 * 1024 + 1], ""),
        ("notes.txt", b"x".to_vec(), ""),
        ("empty.tq6", vec![], ""),
    ] {
        let x = up(&a, &ts, name, bytes.clone(), pass).await;
        let y = up(&b, &rs, name, bytes, pass).await;
        assert_eq!(x, y, "{name}\n{}", rs.log_text());
    }
    assert_eq!(stored(&b).1, ["TQSL_KEY_PASSWORD", "P12_PASSWORD"]);
}

/// A feed set on the Settings page, not in the environment, is the one used.
#[tokio::test]
async fn a_dx_cluster_set_on_the_page_is_the_one_connected_to() {
    let d = Data::seeded().await;
    let cluster = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = cluster.local_addr().unwrap().to_string();
    std::fs::write(
        d.dir.path().join("data/settings.json"),
        json!({ "values": { "W1GIV_DXCLUSTER": at }, "secrets": {} }).to_string(),
    )
    .unwrap();
    // an empty variable is no setting: the stored one counts
    let rs = d.start(Kind::Alone, &[("W1GIV_DXCLUSTER", "")]).await;
    tokio::time::timeout(std::time::Duration::from_secs(30), cluster.accept())
        .await
        .unwrap_or_else(|_| panic!("no connection: {}", rs.log_text()))
        .unwrap();
}

#[tokio::test]
async fn station_profiles_are_written_as_the_typescript_server_writes_them() {
    let a = Data::seeded().await;
    let b = a.copy();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let file = |d: &Data| std::fs::read_to_string(d.dir.path().join("stations.yaml")).unwrap();
    let steps: Vec<(&str, &str, Option<serde_json::Value>)> = vec![
        (
            "POST",
            "/api/stations",
            Some(json!({ "name": "Cabin", "grid": "dn70ab", "state": "co", "upload": false })),
        ),
        (
            "POST",
            "/api/stations",
            Some(
                json!({ "name": "Cabin", "grid": "DN70", "kind": "portable", "from": "2025-03-01", "to": "2025-03-02" }),
            ),
        ),
        (
            "POST",
            "/api/stations",
            Some(
                json!({ "kind": "mobile", "grid": "DM79", "callsign": "k1abc", "rig": "yes", "county": "Weld: west", "antenna": "#1 \"whip\"" }),
            ),
        ),
        (
            "POST",
            "/api/stations",
            Some(json!({ "name": "123", "grid": "DM78", "cqZone": 5, "ituZone": "" })),
        ),
        (
            "PUT",
            "/api/stations/cabin",
            Some(json!({ "name": "Lake: the cabin", "grid": "DM79aa", "state": "CA" })),
        ),
        (
            "PUT",
            "/api/stations/cabin",
            Some(json!({ "upload": true, "tqslLocation": "" })),
        ),
        (
            "PUT",
            "/api/stations/home",
            Some(json!({ "name": "New home", "grid": "DM79wa" })),
        ),
        (
            "PUT",
            "/api/stations/home",
            Some(json!({ "antenna": "", "rig": "Example 200" })),
        ),
        (
            "PUT",
            "/api/stations/oldqth",
            Some(json!({ "archive": false, "upload": true })),
        ),
        (
            "PUT",
            "/api/stations/oldqth",
            Some(json!({ "archive": true })),
        ),
        ("DELETE", "/api/stations/cabin-2", None),
        ("DELETE", "/api/stations/123", None),
        // refused
        ("DELETE", "/api/stations/home", None),
        ("DELETE", "/api/stations/nowhere", None),
        ("PUT", "/api/stations/nowhere", Some(json!({}))),
        ("POST", "/api/stations", Some(json!({ "grid": "XX99" }))),
        (
            "POST",
            "/api/stations",
            Some(json!({ "grid": "DM79", "kind": "boat" })),
        ),
        (
            "POST",
            "/api/stations",
            Some(json!({ "grid": "DM79", "callsign": "nobody" })),
        ),
        (
            "POST",
            "/api/stations",
            Some(json!({ "grid": "DM79", "from": "2025-02-30" })),
        ),
        (
            "POST",
            "/api/stations",
            Some(json!({ "grid": "DM79", "kind": "portable" })),
        ),
        (
            "POST",
            "/api/stations",
            Some(json!({ "grid": "DM79", "from": "2025-02-02", "to": "2025-01-01" })),
        ),
        (
            "POST",
            "/api/stations",
            Some(json!({ "grid": "DM79", "dxcc": 0 })),
        ),
        (
            "PUT",
            "/api/stations/home",
            Some(json!({ "tqslLocation": "x", "upload": true })),
        ),
        (
            "PUT",
            "/api/stations/oldqth",
            Some(json!({ "tqslLocation": "x" })),
        ),
    ];
    for (method, path, body) in steps {
        let x = ts.ask(method, path, body.clone()).await;
        let y = rs.ask(method, path, body.clone()).await;
        assert_eq!(x, y, "{method} {path} {body:?}\n{}", rs.log_text());
        assert_eq!(file(&a), file(&b), "{method} {path} {body:?}");
    }
    let text = file(&b);
    assert!(text.starts_with("# Invented sample stations"), "{text}");
    for path in ["/api/stations", "/api/qsos"] {
        let (x, y) = (
            ts.ask("GET", path, None).await,
            rs.ask("GET", path, None).await,
        );
        assert_eq!((x.0, mask(&x.1)), (y.0, mask(&y.1)), "{path}");
    }
    assert!(b.dir.path().join("stations.yaml.prev").exists());
    ts.stop();
    rs.stop();
    let q = |d: &Data| {
        rows_of(
            &d.db(),
            "SELECT id, station, lotw_status, defaults FROM qsos ORDER BY id",
        )
    };
    assert_eq!(q(&a), q(&b));
}

#[tokio::test]
async fn restart_is_refused_and_done_as_the_typescript_server_does() {
    let a = Data::seeded().await;
    let b = a.copy();
    // not run under a supervisor
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let x = ts.ask("POST", "/api/restart", None).await;
    assert_eq!(x, rs.ask("POST", "/api/restart", None).await);
    assert_eq!(x.0, 409);
    ts.stop();
    rs.stop();
    let supervised = [("W1GIV_SUPERVISED", "1")];
    // transmitted ten minutes ago
    for d in [&a, &b] {
        d.db()
            .execute(
                "INSERT INTO perf_tx (start, end, band, freq, mode) VALUES (?1 - 15000, ?1, '20m', 14074000, 'FT8')",
                [now_ms() - 600_000],
            )
            .unwrap();
    }
    let ts = a.start(Kind::Ts, &supervised).await;
    let rs = b.start(Kind::Alone, &supervised).await;
    let x = ts.ask("POST", "/api/restart", None).await;
    assert_eq!(x, rs.ask("POST", "/api/restart", None).await);
    assert_eq!(x.0, 409, "{x:?}");
    ts.stop();
    rs.stop();
    // idle: it says so, and ends by itself
    for d in [&a, &b] {
        d.db().execute("DELETE FROM perf_tx", []).unwrap();
    }
    let mut ts = a.start(Kind::Ts, &supervised).await;
    let mut rs = b.start(Kind::Alone, &supervised).await;
    let x = ts.ask("POST", "/api/restart", None).await;
    assert_eq!(x, rs.ask("POST", "/api/restart", None).await);
    assert_eq!(x.0, 200, "{x:?}");
    ts.ended_by_itself();
    rs.ended_by_itself();
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[tokio::test]
async fn what_the_front_door_would_pass_on_is_answered_here() {
    let a = Data::seeded().await;
    let b = a.copy();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    // no such route: the TypeScript server's own words
    for (method, path) in [("GET", "/api/nope"), ("POST", "/api/nope")] {
        let (x, y) = (
            ts.ask(method, path, None).await,
            rs.ask(method, path, None).await,
        );
        assert_eq!(x, y, "{method} {path}\n{}", rs.log_text());
        assert_eq!(y.0, 404);
    }
    // a stored record neither server can read: TypeScript fails, this one refuses in words; nothing is written
    for d in [&a, &b] {
        d.db()
            .execute("UPDATE qsos SET fields = '{not json'", [])
            .unwrap();
    }
    let log = |d: &Data| table_rows(&d.db(), "qsos");
    let before = log(&b);
    for (method, path, body) in [
        ("GET", "/api/qsos/1", None),
        ("GET", "/api/qsos?limit=2", None),
        ("GET", "/api/qsos.adi", None),
        ("GET", "/api/awards", None),
        ("PUT", "/api/qsos/1", Some(json!({ "COMMENT": "x" }))),
    ] {
        let x = ts.ask(method, path, body.clone()).await;
        let y = rs.ask(method, path, body).await;
        assert!(x.0 >= 400, "{method} {path}: {x:?}");
        assert!(y.0 >= 400, "{method} {path}: {y:?}\n{}", rs.log_text());
        if method == "GET" {
            assert_eq!(y.0, x.0, "{path}: {y:?}");
            assert!(y.1.contains("nothing was changed"), "{path}: {y:?}");
        }
    }
    assert_eq!(before, log(&b));
    ts.stop();
    rs.stop();
}
