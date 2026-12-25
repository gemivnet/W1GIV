//! QRZ XML and callook asked over the network, by a stand-in: Rust against the TypeScript server, and, with the unit
//! `lookup`, the two of them holding one QRZ session between them. Invented calls and credentials. No network.
//! `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/ts.rs"]
mod ts;
use axum::extract::{Path as P, Query, State};
use axum::http::StatusCode;
use regex::Regex;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use ts::harness::*;
use ts::*;
use w1giv_server::{Options, serve};

const USER: &str = "n0call-invented";
const PASS: &str = "invented&pass word=1";

#[derive(Default)]
struct Fake {
    /// Every request: "login", "query K1ABC", "callook K1ABC".
    seen: Vec<String>,
    /// The session key QRZ takes; a login makes a new one.
    key: u32,
    /// Both providers answer 500.
    down: bool,
    logins: u32,
    /// QRZ takes a moment to answer a query.
    slow: bool,
}

type Shared = Arc<Mutex<Fake>>;

async fn qrz(
    State(f): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, String) {
    if f.lock().unwrap().slow {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let mut f = f.lock().unwrap();
    let ok = StatusCode::OK;
    let wrap =
        |inner: String| format!("<?xml version=\"1.0\"?>\n<QRZDatabase>{inner}</QRZDatabase>");
    if f.down {
        return (StatusCode::INTERNAL_SERVER_ERROR, "down".into());
    }
    assert_eq!(q.len(), if q.contains_key("s") { 2 } else { 3 }, "{q:?}");
    if let Some(user) = q.get("username") {
        f.seen.push("login".into());
        if user != USER || q["password"] != PASS || q["agent"] != "w1giv-station-manager" {
            return (
                ok,
                wrap("<Session><Error>Username/password incorrect</Error></Session>".into()),
            );
        }
        f.logins += 1;
        f.key += 1;
        let key = f.key;
        return (ok, wrap(format!("<Session><Key>k-{key}</Key></Session>")));
    }
    let call = q["callsign"].clone();
    f.seen.push(format!("query {call}"));
    if q["s"] != format!("k-{}", f.key) {
        return (
            ok,
            wrap("<Session><Error>Session Timeout</Error></Session>".into()),
        );
    }
    let session = format!("<Session><Key>k-{}</Key></Session>", f.key);
    match call.as_str() {
        "N0CALL" => (
            ok,
            wrap(format!(
                "<Session><Error>Not found: {call}</Error></Session>"
            )),
        ),
        "K1ERR" => (
            ok,
            wrap("<Session><Error>Daily lookup limit reached</Error></Session>".into()),
        ),
        "K1NONE" => (ok, wrap(session)),
        "K1HTTP" => (StatusCode::SERVICE_UNAVAILABLE, "busy".into()),
        _ => (
            ok,
            wrap(format!(
                "<Callsign><call>{call}</call><fname>PAT Q</fname><name>EXAMPLE III</name><nickname></nickname><addr1>1 Main &amp; Side</addr1><addr2><![CDATA[Anytown]]></addr2><state>CO</state><zip>80000</zip><country>United States</country><grid>DM79wa</grid><geoloc>zip</geoloc><lat>39.0</lat><lon>-105.50</lon><class>E</class><efdate>2020-01-02</efdate><expdate>0000-00-00</expdate><dxcc>291</dxcc><cqzone>4</cqzone><ituzone>7</ituzone><lotw>1</lotw><eqsl>N</eqsl><mqsl></mqsl><qslmgr>QSL VIA K9ABC</qslmgr><email> pat@example.org </email><url>https://example.org/pat</url><image>ftp://x</image><aliases>k1old, k1older</aliases><GMTOffset>-7</GMTOffset><TimeZone>Mountain</TimeZone></Callsign>{session}"
            )),
        ),
    }
}

async fn callook(State(f): State<Shared>, P(call): P<String>) -> (StatusCode, String) {
    let mut f = f.lock().unwrap();
    f.seen.push(format!("callook {call}"));
    let ok = StatusCode::OK;
    if f.down {
        return (StatusCode::INTERNAL_SERVER_ERROR, "down".into());
    }
    match call.as_str() {
        "N0CALL" => (ok, r#"{"status":"INVALID"}"#.into()),
        "K1ERR" => (ok, r#"{"status":"UPDATING"}"#.into()),
        "K1NONE" => (ok, "{}".into()),
        "K1HTTP" => (StatusCode::SERVICE_UNAVAILABLE, "busy".into()),
        "K1BAD" => (ok, "<html>not json</html>".into()),
        "K1BARE" => (ok, r#"{"status":"VALID","name":"","current":{},"address":{"line2":"nowhere"},"location":{"latitude":"","longitude":"abc"}}"#.into()),
        _ => (
            ok,
            json!({ "status": "VALID", "name": "SAM T EXAMPLE JR", "current": { "callsign": call, "operClass": "EXTRA" },
                "previous": { "callsign": "K1OLD" }, "address": { "line1": "2 SIDE ST", "line2": "ANYTOWN, CO 80000" },
                "location": { "latitude": "39.500", "longitude": "-105.000", "gridsquare": "DM79ml" },
                "otherInfo": { "grantDate": "01/02/2020", "expiryDate": "01/02/2030" } })
            .to_string(),
        ),
    }
}

async fn fake() -> (String, Shared) {
    let f: Shared = Default::default();
    let app = axum::Router::new()
        .route("/xml/", axum::routing::get(qrz))
        .route("/ck/{call}/json", axum::routing::get(callook))
        .with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (url, f)
}

fn env_for(dir: &Path, fake_url: &str, extra: &[(&str, String)]) -> BTreeMap<String, String> {
    let mut env = base_env(dir);
    env.insert(
        "W1GIV_STATIONS".into(),
        root()
            .join("test/fixtures/stations.yaml")
            .to_str()
            .unwrap()
            .into(),
    );
    env.insert("W1GIV_QRZ_XML_URL".into(), format!("{fake_url}/xml/"));
    env.insert("W1GIV_CALLOOK_URL".into(), format!("{fake_url}/ck"));
    for (k, v) in extra {
        env.insert(k.to_string(), v.clone());
    }
    env
}

struct Side {
    _dir: tempfile::TempDir,
    db: PathBuf,
    env: BTreeMap<String, String>,
}

fn side(fake_url: &str, extra: &[(&str, String)]) -> Side {
    let d = tempfile::tempdir().unwrap();
    let env = env_for(d.path(), fake_url, extra);
    let p = run_ts(d.path(), "seed", &env);
    Side {
        db: p.db.clone(),
        env,
        _dir: d,
    }
}

async fn rust_on(env: &BTreeMap<String, String>, ts_port: u16, port: u16) -> u16 {
    let o = Options {
        env: env.clone().into_iter().collect(),
        ts_url: format!("http://127.0.0.1:{ts_port}"),
        app_root: root(),
    };
    let (a, _t) = serve(&o, format!("127.0.0.1:{port}").parse().unwrap())
        .await
        .unwrap();
    a.port()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// When an answer was cached is the one thing that differs between two runs.
fn mask_times(s: &str) -> String {
    Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z")
        .unwrap()
        .replace_all(s, |c: &regex::Captures| {
            if c[0].starts_with("2001") {
                c[0].to_string()
            } else {
                "<now>".into()
            }
        })
        .into_owned()
}

fn cache(db: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut st = c
        .prepare("SELECT call, source, at, found, data FROM lookup_cache ORDER BY call, source")
        .unwrap();
    st.query_map([], |r| {
        Ok(format!(
            "{}|{}|{}|{}|{:?}",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            mask_times(&r.get::<_, String>(2)?),
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?
        ))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

/// Rows from 2001: stale, so a provider is asked again, and what stands when it cannot be.
fn age(db: &Path) {
    let c = rusqlite::Connection::open(db).unwrap();
    c.execute(
        "UPDATE lookup_cache SET at = '2001-02-03T04:05:06.000Z'",
        [],
    )
    .unwrap();
}

async fn get(c: &reqwest::Client, port: u16, path: &str) -> Answer {
    let mut a = ask(c, port, "GET", path, &[], None).await;
    a.body = mask_times(&a.body);
    a.headers.remove("etag");
    a
}

fn skip() -> bool {
    let s = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if s {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the lookup providers test did NOT run");
    }
    s
}

const CALLS: &[&str] = &[
    "K1ABC", "K1ABC/P", "N0CALL", "K1ERR", "K1NONE", "K1HTTP", "K1BARE", "VE3XYZ",
];

/// The same lookups in the same order: TypeScript alone, then Rust over its own copy of the log, each with its own
/// stand-in. Answers, the cache and what the providers were asked are the same.
async fn compare(name: &str, qrz: bool, rust_env: &[(&str, &str)]) {
    let (url_a, fa) = fake().await;
    let (url_b, fb) = fake().await;
    let creds: Vec<(&str, String)> = if qrz {
        vec![("QRZ_USERNAME", USER.into()), ("QRZ_PASSWORD", PASS.into())]
    } else {
        vec![]
    };
    let a = side(&url_a, &creds);
    let mut creds_b = creds.clone();
    for (k, v) in rust_env {
        creds_b.push((k, v.to_string()));
    }
    let b = side(&url_b, &creds_b);
    let server = run_ts(a.env["W1GIV_DATA"].as_ref(), "serve", &a.env);
    let port = rust_on(&b.env, 9, 0).await;
    let c = reqwest::Client::new();
    let mut n = 0;
    let mut round = async |label: &str, query: &str| {
        for call in CALLS {
            let p = format!("/api/lookup/{call}{query}");
            let t = get(&c, server.port, &p).await;
            let r = get(&c, port, &p).await;
            assert_eq!(r, t, "{name} {label}: {p}");
            assert!(!r.body.contains("pass word"), "{p}");
            n += 1;
        }
        assert_eq!(cache(&b.db), cache(&a.db), "{name} {label}: the cache");
        // QRZ and callook are asked at the same time: which arrives first is chance
        let sorted = |f: &Shared| {
            let mut v = f.lock().unwrap().seen.clone();
            v.sort();
            v
        };
        assert_eq!(sorted(&fb), sorted(&fa), "{name} {label}: the requests");
    };
    round("first", "").await;
    round("cached", "").await;
    round("refresh", "?refresh=1").await;
    // QRZ drops the session: one new login, then the query again
    fa.lock().unwrap().key += 100;
    fb.lock().unwrap().key += 100;
    round("session gone", "?refresh=1").await;
    for (f, s) in [(&fa, &a), (&fb, &b)] {
        f.lock().unwrap().down = true;
        age(&s.db);
    }
    round("providers down, old answers stand", "").await;
    for s in [&a, &b] {
        rusqlite::Connection::open(&s.db)
            .unwrap()
            .execute("DELETE FROM lookup_cache", [])
            .unwrap();
    }
    round("providers down, nothing cached", "").await;
    if qrz {
        assert!(fa.lock().unwrap().logins >= 2);
    }
    let asked = fa.lock().unwrap().seen.len();
    eprintln!("lookup providers ({name}): {n} answers identical, {asked} provider requests each");
}

#[tokio::test(flavor = "multi_thread")]
async fn callook_is_asked_like_typescript() {
    if skip() {
        return;
    }
    compare("callook only", false, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_unit_rust_asks_qrz_like_typescript() {
    if skip() {
        return;
    }
    compare(
        "unit lookup",
        true,
        &[
            ("W1GIV_RUST_OWNS", "lookup"),
            ("W1GIV_INTERNAL_TOKEN", TOKEN),
        ],
    )
    .await;
}

/// Without the unit QRZ is the TypeScript server's alone: a request that needs it is forwarded before anything is asked
/// or written; with QRZ's answer in the cache Rust answers, asking only callook.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_unit_rust_never_asks_qrz() {
    if skip() {
        return;
    }
    let (url, f) = fake().await;
    let s = side(
        &url,
        &[("QRZ_USERNAME", USER.into()), ("QRZ_PASSWORD", PASS.into())],
    );
    let server = run_ts(s.env["W1GIV_DATA"].as_ref(), "serve", &s.env);
    let alone = rust_on(&s.env, 9, 0).await;
    let front = rust_on(&s.env, server.port, 0).await;
    let c = reqwest::Client::new();
    for p in [
        "/api/lookup/K1ABC",
        "/api/lookup/K1ABC?refresh=1",
        "/api/lookup/VE3XYZ",
    ] {
        assert_eq!(get(&c, alone, p).await.status, 502, "{p}");
    }
    assert!(f.lock().unwrap().seen.is_empty());
    assert!(cache(&s.db).is_empty());
    for _ in 0..3 {
        assert_eq!(get(&c, front, "/api/lookup/K1ABC").await.status, 200);
        assert_eq!(get(&c, front, "/api/lookup/VE3XYZ").await.status, 200);
    }
    assert_eq!(f.lock().unwrap().logins, 1);
    // QRZ cached and callook's row gone: Rust asks callook itself
    rusqlite::Connection::open(&s.db)
        .unwrap()
        .execute("DELETE FROM lookup_cache WHERE source = 'callook'", [])
        .unwrap();
    let before = f.lock().unwrap().seen.len();
    assert_eq!(get(&c, alone, "/api/lookup/K1ABC").await.status, 200);
    assert_eq!(
        f.lock().unwrap().seen[before..],
        ["callook K1ABC".to_string()]
    );
    // a body only V8 can word goes to TypeScript, before anything is written
    rusqlite::Connection::open(&s.db)
        .unwrap()
        .execute(
            "INSERT INTO lookup_cache (call, source, at, found, data) SELECT 'K1BAD', source, at, found, data FROM lookup_cache WHERE call = 'K1ABC' AND source = 'qrz'",
            [],
        )
        .unwrap();
    let rows = cache(&s.db);
    assert_eq!(get(&c, alone, "/api/lookup/K1BAD").await.status, 502);
    assert_eq!(cache(&s.db), rows);
    let a = get(&c, front, "/api/lookup/K1BAD").await;
    assert!(a.body.contains("not valid JSON"), "{}", a.body);
}

/// With the unit, lookups that start in the TypeScript server (its own route, as WSJT-X's and the QSL pages' do) and in
/// Rust share one session: one login, and one more when QRZ drops it.
#[tokio::test(flavor = "multi_thread")]
async fn the_two_servers_hold_one_qrz_session() {
    if skip() {
        return;
    }
    let (url, f) = fake().await;
    let rust_port = free_port();
    let s = side(
        &url,
        &[
            ("QRZ_USERNAME", USER.into()),
            ("QRZ_PASSWORD", PASS.into()),
            ("W1GIV_CALLOOK", "off".into()),
            ("W1GIV_RUST_OWNS", "lookup".into()),
            ("W1GIV_INTERNAL_TOKEN", TOKEN.into()),
            ("W1GIV_RUST_URL", format!("http://127.0.0.1:{rust_port}")),
        ],
    );
    let server = run_ts(s.env["W1GIV_DATA"].as_ref(), "serve", &s.env);
    let c = reqwest::Client::new();
    // Rust not up yet: an error, and QRZ is not asked from the TypeScript server
    let a = get(&c, server.port, "/api/lookup/K1AAA").await;
    assert!(a.body.contains(r#""detail":"fetch failed""#), "{}", a.body);
    assert!(f.lock().unwrap().seen.is_empty());
    rust_on(&s.env, server.port, rust_port).await;
    for (port, call) in [
        (rust_port, "K1AAB"),
        (server.port, "K1AAC"),
        (rust_port, "K1AAD"),
        (server.port, "N0CALL"),
        (server.port, "K1ERR"),
        (server.port, "K1HTTP"),
    ] {
        let a = get(&c, port, &format!("/api/lookup/{call}")).await;
        assert_eq!(a.status, 200, "{}", a.body);
    }
    // (copied out first: a guard held into the failure message would deadlock it)
    let (logins, seen) = {
        let f = f.lock().unwrap();
        (f.logins, f.seen.clone())
    };
    assert_eq!(logins, 1, "{seen:?}");
    f.lock().unwrap().key += 100;
    for (port, call) in [
        (server.port, "K1AAE"),
        (rust_port, "K1AAF"),
        (server.port, "K1AAG"),
    ] {
        let a = get(&c, port, &format!("/api/lookup/{call}")).await;
        assert!(
            a.body.contains(r#""source":"qrz","status":"found""#),
            "{}",
            a.body
        );
    }
    // (copied out first: a guard held into the failure message would deadlock it)
    let (logins, seen) = {
        let f = f.lock().unwrap();
        (f.logins, f.seen.clone())
    };
    assert_eq!(logins, 2, "{seen:?}");
    // the errors reach the TypeScript side in the same words
    let a = get(&c, server.port, "/api/lookup/K1ERR?refresh=1").await;
    assert!(
        a.body.contains("QRZ: Daily lookup limit reached"),
        "{}",
        a.body
    );
    // the internal route: loopback and the token only
    let p = "/api/internal/qrz-lookup?call=K1ABC";
    // a caller that goes away does not lose the answer: it is kept, so QRZ is not asked again
    let gone = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(100))
        .build()
        .unwrap();
    f.lock().unwrap().slow = true;
    assert!(
        gone.get(format!("http://127.0.0.1:{rust_port}/api/lookup/K1SLOW"))
            .send()
            .await
            .is_err()
    );
    let db = s.db.clone();
    let start = std::time::Instant::now();
    while !cache(&db).iter().any(|r| r.starts_with("K1SLOW|qrz|")) {
        assert!(start.elapsed().as_secs() < 30, "the answer was dropped");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    f.lock().unwrap().slow = false;
    let before = f.lock().unwrap().seen.len();
    for h in [
        vec![],
        vec![("x-w1giv-internal", "wrong")],
        vec![("x-w1giv", "1")],
    ] {
        assert_eq!(
            ask(&c, rust_port, "POST", p, &h, None).await.status,
            403,
            "{h:?}"
        );
    }
    assert_eq!(f.lock().unwrap().seen.len(), before);
}
