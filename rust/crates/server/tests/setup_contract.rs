//! The Settings page, the setup wizard's state, the profile warnings, the certificate request download, the LoTW login
//! test and a mobile profile's position in Rust against the TypeScript server, over the same data folder (so what
//! TypeScript sealed, Rust opens). `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/ts.rs"]
mod ts;
use axum::extract::{Query, State};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use ts::harness::*;
use ts::*;
use w1giv_server::{Options, serve};

const SECRETS: [&str; 8] = [
    "invented-lotw-pass-9981",
    "invented-tqsl-pass-9982",
    "invented-p12-pass-9983",
    "invented-qrz-pass-9984",
    "home=INVENTED-BOOK-9985",
    "cl_invented_token_9986",
    "invented-hamqth-key-9987",
    "invented-wrl-key-9988",
];

const STATIONS: &str = "callsign: N0CALL
stations:
  - { id: home, name: Home, grid: DM79wa, upload: false }
  - { id: cabin, name: Cabin, grid: DM79wb }
  - { id: truck, name: Truck, kind: mobile, grid: DM79 }
  - { id: old, name: Old shack, grid: DN70, from: 2001-01-01, to: 2002-01-01, archive: true }
";

fn stored_settings() -> Value {
    json!({
        "W1GIV_LICENSE_CLASS": "general", "W1GIV_HOME_LATLON": "39.70, -105.00",
        "LOTW_USERNAME": "N0CALL", "LOTW_PASSWORD": SECRETS[0], "TQSL_KEY_PASSWORD": SECRETS[1], "P12_PASSWORD": SECRETS[2],
        "QRZ_USERNAME": "n0call-invented", "QRZ_PASSWORD": SECRETS[3], "QRZ_LOGBOOKS": SECRETS[4], "CLUBLOG_TOKEN": SECRETS[5],
        "HAMQTH_API_KEY": SECRETS[6], "WRL_API_KEY": SECRETS[7], "SYNC_AT": "04:15", "TZ": "America/Denver",
        "W1GIV_DXCLUSTER": "off",
    })
}

struct Side {
    _work: tempfile::TempDir,
    dir: PathBuf,
    env: BTreeMap<String, String>,
}

/// A data folder seeded by the TypeScript code, and the environment both servers get.
fn seeded(settings: Value, extra: &[(&str, &str)], helper: &str, extras: bool) -> Side {
    let work = tempfile::tempdir().unwrap();
    let dir = work.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("stations.yaml"), STATIONS).unwrap();
    let bin = work.path().join("tqsl-crq");
    std::fs::write(&bin, format!("#!/bin/sh\n{helper}\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut env = base_env(&dir);
    env.insert("TQSL_CRQ_BIN".into(), bin.to_str().unwrap().into());
    for (k, v) in extra {
        env.insert(k.to_string(), v.to_string());
    }
    let mut seed = env.clone();
    // the keys the environment holds are refused by the store, as on the page
    let mut s = settings.as_object().cloned().unwrap_or_default();
    s.retain(|k, _| !env.get(k).is_some_and(|v| !v.is_empty()));
    seed.insert("SEED_SETTINGS".into(), Value::Object(s).to_string());
    seed.insert("SEED_EXTRAS".into(), if extras { "1" } else { "0" }.into());
    run_ts(&dir, "seed", &seed);
    Side {
        _work: work,
        dir,
        env,
    }
}

async fn rust(env: &BTreeMap<String, String>, ts_port: u16) -> u16 {
    let o = Options {
        env: env.clone().into_iter().collect::<HashMap<_, _>>(),
        ts_url: format!("http://127.0.0.1:{ts_port}"),
        app_root: root(),
    };
    let (a, _t) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    a.port()
}

const CERTS: &str = "printf 'N0CALL\\tdxcc=291\\tstatus=active\\tserial=1\\tqso_from=2015-01-01\\tqso_to=\\texpires=2028-06-30\\nK1ABC\\tdxcc=291\\tstatus=expired\\tserial=2\\n'";

/// The same GETs to TypeScript, to Rust in front of it, and to Rust with nothing behind (so Rust answered).
async fn same_reads(name: &str, side: &Side, expect: &[(&str, &str)]) -> usize {
    let server = run_ts(&side.dir, "serve", &side.env);
    let front = rust(&side.env, server.port).await;
    let alone = rust(&side.env, 9).await;
    let c = reqwest::Client::new();
    let paths = [
        "/api/settings",
        "/api/setup",
        "/api/stations/warnings",
        "/api/setup/certificate/request/N0CALL-2025-06-14.tq5",
        "/api/setup/certificate/request/nothing.tq5",
        "/api/setup/certificate/request/...tq5",
    ];
    let mut n = 0;
    let requests: [(&str, &[(&str, &str)]); 5] = [
        ("GET", &[]),
        ("HEAD", &[]),
        ("GET", &[("sec-fetch-site", "cross-site")]),
        ("GET", &[("host", "evil.example")]),
        ("GET", &[("accept-encoding", "gzip")]),
    ];
    for path in paths {
        for (method, headers) in requests {
            let t = ask(&c, server.port, method, path, headers, None).await;
            for (what, port) in [("front", front), ("alone", alone)] {
                let r = ask(&c, port, method, path, headers, None).await;
                assert_eq!(r, t, "{name}: {method} {path} {headers:?} ({what})");
                n += 1;
            }
            for s in SECRETS {
                assert!(!t.body.contains(s), "{name}: {path} holds a secret");
            }
        }
    }
    for (path, needle) in expect {
        let t = ask(&c, alone, "GET", path, &[], None).await;
        assert!(
            t.body.contains(needle),
            "{name}: {path} lacks {needle}: {}",
            t.body
        );
    }
    n
}

fn skip() -> bool {
    let s = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if s {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the setup contract test did NOT run");
    }
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn the_settings_and_setup_pages_read_like_typescript() {
    if skip() {
        return;
    }
    let mut n = 0;
    // a new install: nothing stored, no certificate
    let new = seeded(json!({}), &[], "exit 0", false);
    n += same_reads(
        "new",
        &new,
        &[
            ("/api/setup", "\"needed\":true"),
            (
                "/api/setup",
                "\"operator\":{\"done\":false,\"at\":null,\"licenseClass\":null,\"psk\":false}",
            ),
            ("/api/settings", "\"source\":\"unset\""),
        ],
    )
    .await;
    // everything stored by the page, sealed by TypeScript
    let full = seeded(stored_settings(), &[], CERTS, true);
    n += same_reads(
        "stored",
        &full,
        &[
            ("/api/settings", "\"hint\":\"…9981\""),
            ("/api/setup", "\"operator\":{\"done\":true"),
            ("/api/setup", "\"agents\":3,\"online\":1"),
            ("/api/setup", "\"books\":[\"home\"]"),
            ("/api/setup", "\"active\":[{\"call\":\"N0CALL\",\"expires\":\"2028-06-30\",\"qsoFrom\":\"2015-01-01\"}]"),
            ("/api/stations/warnings", "fixed stations"),
        ],
    )
    .await;
    // the environment wins, an empty variable does not, numeric profile ids come first
    let env = seeded(
        stored_settings(),
        &[
            ("LOTW_PASSWORD", "env-pass-4321"),
            ("W1GIV_HOSTS", "w1giv.example"),
            ("LOTW_USERNAME", ""),
            ("CLUBLOG_TOKEN", "   "),
            ("QRZ_LOGBOOKS", "home=k1,7=k2,cabin=,=k3"),
            ("W1GIV_SUPERVISED", "1"),
            ("W1GIV_LICENSE_CLASS", " Extra "),
        ],
        CERTS,
        true,
    );
    n += same_reads(
        "environment",
        &env,
        &[
            ("/api/settings", "\"source\":\"environment\""),
            ("/api/setup", "\"books\":[\"7\",\"home\"]"),
            ("/api/setup", "\"clublog\":{\"done\":false}"),
            ("/api/setup", "\"supervised\":true"),
            ("/api/setup", "\"licenseClass\":\"extra\""),
        ],
    )
    .await;
    // the key was replaced: the secrets read as unreadable
    let lost = seeded(
        stored_settings(),
        &[],
        "echo 'no key store' >&2; exit 3",
        true,
    );
    std::fs::write(lost.dir.join("secret.key"), [1u8; 7]).unwrap();
    n += same_reads(
        "lost key",
        &lost,
        &[
            ("/api/settings", "\"source\":\"unreadable\""),
            (
                "/api/setup",
                "\"error\":\"tqsl-crq list failed: no key store\"",
            ),
        ],
    )
    .await;
    // one secret that does not open with a good key: that one reads as unreadable, the others as they are
    let one = seeded(stored_settings(), &[], CERTS, true);
    let file = one.dir.join("settings.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let bad = text.replacen("\"LOTW_PASSWORD\": \"", "\"LOTW_PASSWORD\": \"x", 1);
    assert_ne!(text, bad);
    std::fs::write(&file, bad).unwrap();
    n += same_reads(
        "one damaged secret",
        &one,
        &[("/api/settings", "\"source\":\"unreadable\"")],
    )
    .await;
    // no helper at all
    let mut gone = seeded(json!({}), &[], "exit 0", false);
    gone.env
        .insert("TQSL_CRQ_BIN".into(), "/nonexistent/tqsl-crq".into());
    n += same_reads(
        "no helper",
        &gone,
        &[("/api/setup", "spawn /nonexistent/tqsl-crq ENOENT")],
    )
    .await;
    eprintln!("setup reads: {n} answers identical");
}

/// What cannot be read exactly is never answered here: nothing doubtful reads as set or accepted.
#[tokio::test(flavor = "multi_thread")]
async fn a_doubtful_file_is_the_typescript_servers() {
    if skip() {
        return;
    }
    let side = seeded(stored_settings(), &[], CERTS, true);
    let alone = rust(&side.env, 9).await;
    let c = reqwest::Client::new();
    let file = side.dir.join("settings.json");
    let good = std::fs::read_to_string(&file).unwrap();
    let status = async |p: &str| ask(&c, alone, "GET", p, &[], None).await.status;
    assert_eq!(status("/api/settings").await, 200);
    for bad in [
        "{".to_string(),
        "[]".to_string(),
        r#"{"values":{"SYNC_AT":5}}"#.to_string(),
    ] {
        std::fs::write(&file, &bad).unwrap();
        assert_eq!(status("/api/settings").await, 502, "{bad}");
        assert_eq!(status("/api/setup").await, 502, "{bad}");
    }
    std::fs::write(&file, good).unwrap();
    // an acceptance that is not text
    let db = rusqlite::Connection::open(side.dir.join("w1giv.sqlite")).unwrap();
    db.execute("UPDATE state SET v = x'00ff' WHERE k = 'operator.ack'", [])
        .unwrap();
    assert_eq!(status("/api/setup").await, 502);
}

const ROWS: &[(&str, &str, &str)] = &[
    (
        "truck",
        "application/json",
        r#"{"grid":"dn70AB","state":" co ","county":"  Invented County  ","source":"gps"}"#,
    ),
    ("truck", "application/json", r#"{"grid":"DM79"}"#),
    (
        "truck",
        "application/json",
        r#"{"grid":"DM79","state":"","county":null,"source":"GPS"}"#,
    ),
    (
        "truck",
        "application/json",
        r#"{"grid":"DM79","state":123,"county":true}"#,
    ),
    ("truck", "application/json", r#"{"grid":"DM79wa1"}"#),
    ("truck", "application/json", r#"{"grid":""}"#),
    ("truck", "application/json", r#"{}"#),
    ("truck", "application/json", r#"[]"#),
    ("truck", "application/json", r#""DM79""#),
    ("truck", "application/json", ""),
    ("truck", "text/plain", r#"{"grid":"DM79"}"#),
    ("home", "application/json", r#"{"grid":"DM79"}"#),
    ("nobody", "application/json", r#"{"grid":"DM79"}"#),
];

#[tokio::test(flavor = "multi_thread")]
async fn a_mobile_position_is_written_like_typescript() {
    if skip() {
        return;
    }
    let now = [("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z")];
    let a = seeded(json!({}), &now, "exit 0", false);
    let b = seeded(json!({}), &now, "exit 0", false);
    let server = run_ts(&a.dir, "serve", &a.env);
    let port = rust(&b.env, 9).await;
    let c = reqwest::Client::new();
    for (id, ct, body) in ROWS {
        let path = format!("/api/stations/{id}/position");
        let h = [("x-w1giv", "1"), ("content-type", *ct)];
        let t = ask(&c, server.port, "PUT", &path, &h, Some(body)).await;
        let r = ask(&c, port, "PUT", &path, &h, Some(body)).await;
        assert_eq!(r, t, "{id} {ct} {body}");
        compare_dbs(&server.db, &b.dir.join("w1giv.sqlite"), &[])
            .unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    // without the header, from another origin, cross-site: refused by both, nothing written
    for h in [
        vec![("content-type", "application/json")],
        vec![("x-w1giv", "1"), ("origin", "http://b.example")],
        vec![("x-w1giv", "1"), ("origin", "null")],
        vec![("x-w1giv", "1"), ("sec-fetch-site", "cross-site")],
    ] {
        for path in ["/api/stations/truck/position", "/api/settings/test/lotw"] {
            let method = if path.ends_with("lotw") {
                "POST"
            } else {
                "PUT"
            };
            let t = ask(
                &c,
                server.port,
                method,
                path,
                &h,
                Some(r#"{"grid":"DN70"}"#),
            )
            .await;
            let r = ask(&c, port, method, path, &h, Some(r#"{"grid":"DN70"}"#)).await;
            assert_eq!(r, t, "{path} {h:?}");
            assert_eq!(r.status, 403);
        }
    }
    compare_dbs(&server.db, &b.dir.join("w1giv.sqlite"), &[]).unwrap();
    // what only the TypeScript server does goes there, the settings file untouched by this one
    for (method, path) in [
        ("PUT", "/api/settings"),
        ("POST", "/api/stations"),
        ("PUT", "/api/stations/truck"),
        ("DELETE", "/api/stations/truck"),
        // the upload is this server's only with the unit `sync`
        ("POST", "/api/setup/certificate/upload"),
        ("POST", "/api/restart"),
    ] {
        let r = ask(&c, port, method, path, &CHANGE, Some(r#"{"ack":true}"#)).await;
        assert_eq!(r.status, 502, "{method} {path}");
    }
    compare_dbs(&server.db, &b.dir.join("w1giv.sqlite"), &[]).unwrap();
}

type Seen = Arc<Mutex<Vec<BTreeMap<String, String>>>>;

/// A stand-in for lotwreport.adi: the user name picks the answer.
async fn lotw() -> (String, Seen) {
    let seen: Seen = Default::default();
    async fn report(
        State(seen): State<Seen>,
        Query(q): Query<BTreeMap<String, String>>,
    ) -> (axum::http::StatusCode, String) {
        let user = q.get("login").cloned().unwrap_or_default();
        seen.lock().unwrap().push(q);
        let ok = axum::http::StatusCode::OK;
        match user.as_str() {
            "WRONG" => (ok, "<html>Username/password incorrect</html>".into()),
            "DOWN" => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "no".into()),
            "HTML" => (ok, "<html>maintenance</html>".into()),
            "SHORT" => (ok, "<APP_LoTW_NUMREC:1>2\n<eoh>\n".into()),
            _ => (ok, "<APP_LoTW_NUMREC:1>0\n<eoh>\n".into()),
        }
    }
    let app = axum::Router::new()
        .route("/lotwuser/lotwreport.adi", axum::routing::get(report))
        .with_state(seen.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (url, seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lotw_login_test_answers_like_typescript() {
    if skip() {
        return;
    }
    let (url, seen) = lotw().await;
    let c = reqwest::Client::new();
    let bodies = [
        "{}",
        r#"{"username":"N0CALL","password":"invented x&y=z"}"#,
        r#"{"username":"WRONG"}"#,
        r#"{"username":"DOWN"}"#,
        r#"{"username":"HTML"}"#,
        r#"{"username":"SHORT"}"#,
        r#"{"username":"","password":"p"}"#,
        r#"{"username":7,"password":null}"#,
        "[]",
    ];
    for (stored, base) in [
        (stored_settings(), url.as_str()),
        (json!({}), url.as_str()),
        (stored_settings(), "http://127.0.0.1:9"),
    ] {
        let side = seeded(stored, &[("LOTW_BASE_URL", base)], "exit 0", false);
        let server = run_ts(&side.dir, "serve", &side.env);
        let port = rust(&side.env, 9).await;
        for body in bodies {
            let p = "/api/settings/test/lotw";
            seen.lock().unwrap().clear();
            let t = ask(&c, server.port, "POST", p, &CHANGE, Some(body)).await;
            let asked: Vec<_> = std::mem::take(&mut *seen.lock().unwrap());
            let r = ask(&c, port, "POST", p, &CHANGE, Some(body)).await;
            assert_eq!(r, t, "{base} {body}");
            assert_eq!(*seen.lock().unwrap(), asked, "what LoTW was asked: {body}");
            for s in SECRETS {
                assert!(!r.body.contains(s));
            }
        }
    }
}
