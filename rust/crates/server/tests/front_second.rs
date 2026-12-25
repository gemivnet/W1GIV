//! What must hold whatever the other server or a client does: the lists of `W1GIV_RUST_OWNS` never stop this server,
//! locks outlive neither their holder nor a signal, a client that shuts its sending side is answered, and only the size
//! of an upload is limited, not its time. Stand-ins on this machine play the TypeScript server, LoTW and QRZ; every
//! name, key and token is invented.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Request, Response, StatusCode};
use rusqlite::Connection;
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use w1giv_server::{Options, serve};

const TOKEN: &str = "invented-internal-token-0001";

/// How the stand-in answers `GET /api/internal/owns`.
#[derive(Clone)]
enum Owns {
    List(Vec<&'static str>),
    Status(u16),
    Cut,
    Text(&'static str),
}

struct Stand {
    owns: Mutex<Owns>,
    solar: AtomicUsize,
    qrz: AtomicUsize,
    lotw: AtomicUsize,
    /// How long LoTW takes to answer.
    lotw_ms: AtomicUsize,
}

async fn stand(State(s): State<Arc<Stand>>, req: Request<Body>) -> Response<Body> {
    let path = req.uri().path().to_string();
    if path == "/api/internal/owns" {
        let right = req
            .headers()
            .get("x-w1giv-internal")
            .is_some_and(|v| v == TOKEN);
        let owns = s.owns.lock().unwrap().clone();
        let (status, body) = match owns {
            _ if !right => (403, Body::from("{}")),
            Owns::List(l) => (
                200,
                Body::from(serde_json::json!({ "owns": l }).to_string()),
            ),
            Owns::Status(n) => (n, Body::from("{}")),
            Owns::Text(t) => (200, Body::from(t)),
            Owns::Cut => {
                let parts: [Result<Bytes, std::io::Error>; 2] = [
                    Ok(Bytes::from_static(b"{\"owns\":[")),
                    Err(std::io::Error::other("cut")),
                ];
                (200, Body::from_stream(futures_util::stream::iter(parts)))
            }
        };
        return Response::builder().status(status).body(body).unwrap();
    }
    if path == "/solar" {
        s.solar.fetch_add(1, Ordering::SeqCst);
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Body::empty())
            .unwrap();
    }
    if path == "/qrz" {
        s.qrz.fetch_add(1, Ordering::SeqCst);
        return Response::new(Body::from("RESULT=FAIL&REASON=invented"));
    }
    if path.contains("lotwreport") {
        s.lotw.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(
            s.lotw_ms.load(Ordering::SeqCst) as u64
        ))
        .await;
        return Response::new(Body::from("<HTML>not a report</HTML>"));
    }
    // anything else: the body is read, then answered a moment later
    let _ = axum::body::to_bytes(req.into_body(), 64 << 20).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    Response::new(Body::from("stand-in"))
}

async fn start_stand(owns: Owns) -> (Arc<Stand>, u16) {
    let s = Arc::new(Stand {
        owns: Mutex::new(owns),
        solar: AtomicUsize::new(0),
        qrz: AtomicUsize::new(0),
        lotw: AtomicUsize::new(0),
        lotw_ms: AtomicUsize::new(0),
    });
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let app = Router::new().fallback(stand).with_state(s.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    (s, port)
}

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// A data folder with an empty log as the TypeScript server makes it.
fn data() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(root().join("rust/crates/server/tests/support/make-db.ts"))
        .arg(dir.path().join("w1giv.sqlite"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    dir
}

fn env(dir: &std::path::Path, more: &[(&str, String)]) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = HashMap::new();
    for (k, v) in [
        ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
        ("W1GIV_RUST_SCHEDULE", "off".to_string()),
        ("W1GIV_OWNS_CHECK_MS", "100".to_string()),
    ]
    .iter()
    .chain(more)
    {
        env.insert(k.to_string(), v.clone());
    }
    env
}

fn options(dir: &std::path::Path, ts: u16, more: &[(&str, String)]) -> Options {
    Options {
        env: env(dir, more),
        ts_url: format!("http://127.0.0.1:{ts}"),
        app_root: root(),
    }
}

fn db(dir: &std::path::Path) -> Connection {
    let c = Connection::open(dir.join("w1giv.sqlite")).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

fn state(dir: &std::path::Path, k: &str) -> Option<String> {
    db(dir)
        .query_row("SELECT v FROM state WHERE k = ?", [k], |r| r.get(0))
        .ok()
}

fn set_state(dir: &std::path::Path, k: &str, v: &str) {
    db(dir)
        .execute(
            "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            [k, v],
        )
        .unwrap();
}

async fn until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn now_iso(ago_ms: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    w1giv_core::log::iso_from_ms(now - ago_ms)
}

fn lock_row(beat_ago_ms: i64) -> String {
    serde_json::json!({ "at": now_iso(beat_ago_ms), "pid": 1, "host": "another-container", "id": "invented", "beat": now_iso(beat_ago_ms) }).to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_the_other_server_says_about_units_stops_this_one() {
    let (s, ts) = start_stand(Owns::List(vec!["solar"])).await;
    let dir = data();
    let more = [
        ("W1GIV_RUST_OWNS", "solar".to_string()),
        ("W1GIV_SOLAR_URL", format!("http://127.0.0.1:{ts}/solar")),
        ("W1GIV_SOLAR_EVERY_MS", "100".to_string()),
        ("W1GIV_SOLAR_RETRY_MS", "100".to_string()),
    ];
    let (addr, task) = serve(
        &options(dir.path(), ts, &more),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let calls = || s.solar.load(Ordering::SeqCst);
    until("solar runs", 5, || calls() > 1).await;
    for (what, mode) in [
        ("500", Owns::Status(500)),
        ("a cut body", Owns::Cut),
        ("not JSON", Owns::Text("<html>")),
        ("no list", Owns::Text("{}")),
        ("not strings", Owns::Text("{\"owns\":[1]}")),
    ] {
        *s.owns.lock().unwrap() = mode;
        let before = calls();
        tokio::time::sleep(Duration::from_millis(600)).await;
        until(&format!("{what}: solar still runs"), 20, || {
            calls() > before
        })
        .await;
        assert!(!task.is_finished(), "{what}: stopped");
        let r = reqwest::get(format!("http://{addr}/api/tune"))
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{what}");
    }
    // refused again and again (that server may run the units itself): nothing new starts, it keeps forwarding, and it is
    // said; a list that agrees sets it going
    for status in [403, 404] {
        *s.owns.lock().unwrap() = Owns::Status(status);
        until("the refusal is said", 5, || {
            state(dir.path(), "owns.rust").is_some_and(|v| v.contains("held back: solar"))
        })
        .await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let before = calls();
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(calls(), before, "still fetching after two refusals");
        assert!(!task.is_finished());
        let r = reqwest::get(format!("http://{addr}/api/tune"))
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        *s.owns.lock().unwrap() = Owns::List(vec!["solar"]);
        until("work resumes after the refusals", 5, || calls() > before).await;
    }
    // a list that differs: the same
    *s.owns.lock().unwrap() = Owns::List(vec![]);
    until("the notice", 5, || {
        state(dir.path(), "owns.rust").is_some_and(|v| v.contains("disagrees"))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let before = calls();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(calls(), before, "still fetching while the lists differ");
    assert!(!task.is_finished());
    let r = reqwest::get(format!("http://{addr}/api/tune"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // they agree again
    *s.owns.lock().unwrap() = Owns::List(vec!["solar"]);
    until("work resumes", 5, || calls() > before).await;
    until("the notice goes", 5, || {
        state(dir.path(), "owns.rust").is_none()
    })
    .await;
    task.abort();
    // a proven difference at the start still refuses
    *s.owns.lock().unwrap() = Owns::List(vec![]);
    let r = serve(
        &options(dir.path(), ts, &more),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await;
    assert!(r.is_err(), "started with a list that differs");
}

/// It says so in its own output; a log that no unit of this server touches is left alone.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_list_with_a_wrong_token_says_so_and_writes_nothing() {
    for token in ["invented-other-token-0002", ""] {
        let (_, ts) = start_stand(Owns::List(vec![])).await;
        let dir = data();
        let out = dir.path().join("out.txt");
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let all = [
            ("W1GIV_INTERNAL_TOKEN", token.to_string()),
            ("W1GIV_TS_URL", format!("http://127.0.0.1:{ts}")),
            ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
            ("HOST", "127.0.0.1".to_string()),
            ("PORT", port.to_string()),
        ];
        let file = std::fs::File::create(&out).unwrap();
        let _p = Program {
            child: Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
                .env_clear()
                .envs(env(dir.path(), &all))
                .stdout(file.try_clone().unwrap())
                .stderr(file)
                .spawn()
                .unwrap(),
            port,
        };
        until("it says so", 10, || {
            std::fs::read_to_string(&out).is_ok_and(|t| t.contains("W1GIV_INTERNAL_TOKEN"))
        })
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(state(dir.path(), "owns.rust"), None, "token {token:?}");
    }
}

/// With a unit of its own, a refused token is left for `/api/health`.
#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_token_with_a_unit_to_run_is_in_the_log() {
    let (_, ts) = start_stand(Owns::List(vec!["solar"])).await;
    let dir = data();
    let more = [
        (
            "W1GIV_INTERNAL_TOKEN",
            "invented-other-token-0002".to_string(),
        ),
        ("W1GIV_RUST_OWNS", "solar".to_string()),
    ];
    let (_, task) = serve(
        &options(dir.path(), ts, &more),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    until("the notice", 10, || {
        state(dir.path(), "owns.rust").is_some_and(|v| v.contains("token"))
    })
    .await;
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_locks_are_cleared_at_the_start_and_live_ones_are_not() {
    let (_, ts) = start_stand(Owns::List(vec![])).await;
    let dir = data();
    set_state(dir.path(), "lock.qrz", &lock_row(3 * 60_000));
    set_state(dir.path(), "lock.sync", &lock_row(10_000));
    let old = serde_json::json!({ "at": now_iso(60_000), "pid": 1, "host": "x" }).to_string();
    set_state(dir.path(), "lock.wrl", &old);
    let (_, task) = serve(
        &options(dir.path(), ts, &[]),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(state(dir.path(), "lock.qrz"), None);
    assert!(state(dir.path(), "lock.sync").is_some());
    assert_eq!(state(dir.path(), "lock.wrl"), Some(old));
    task.abort();
}

/// The program itself, owning the sync, against a stand-in LoTW.
struct Program {
    child: Child,
    port: u16,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Program {
    async fn start(dir: &std::path::Path, ts: u16, more: &[(&str, String)]) -> Program {
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut all = vec![
            ("W1GIV_RUST_OWNS", "sync".to_string()),
            ("LOTW_USERNAME", "invented-user".to_string()),
            ("LOTW_PASSWORD", "invented-password".to_string()),
            ("LOTW_BASE_URL", format!("http://127.0.0.1:{ts}")),
            ("W1GIV_LOCK_BEAT_MS", "100".to_string()),
            ("W1GIV_TS_URL", format!("http://127.0.0.1:{ts}")),
            ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
            ("HOST", "127.0.0.1".to_string()),
            ("PORT", port.to_string()),
        ];
        all.extend(more.iter().cloned());
        let child = Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .envs(env(dir, &all))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Program { child, port }
    }

    fn sync_now(&self) {
        let url = format!("http://127.0.0.1:{}/api/sync?upload=false", self.port);
        tokio::spawn(async move {
            let _ = reqwest::Client::new()
                .post(url)
                .header("X-W1GIV", "1")
                .send()
                .await;
        });
    }

    fn signal(&self, sig: i32) {
        // SAFETY: the child this test started and has not waited for
        unsafe { libc::kill(self.child.id() as i32, sig) };
    }

    async fn exited(&mut self, secs: u64) -> std::process::ExitStatus {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                return s;
            }
            assert!(Instant::now() < end, "still running");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn beat(dir: &std::path::Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&state(dir, "lock.sync")?).ok()?;
    v["beat"].as_str().map(String::from)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signal_lets_a_short_run_end_and_gives_up_the_lock_of_a_long_one() {
    let (s, ts) = start_stand(Owns::List(vec!["sync"])).await;
    for (sig, takes, ends) in [(libc::SIGTERM, 1_500, true), (libc::SIGINT, 60_000, false)] {
        s.lotw_ms.store(takes, Ordering::SeqCst);
        let dir = data();
        let mut p = Program::start(dir.path(), ts, &[("W1GIV_STOP_WAIT_MS", "3000".into())]).await;
        let asked = s.lotw.load(Ordering::SeqCst);
        p.sync_now();
        until("LoTW is asked", 10, || {
            s.lotw.load(Ordering::SeqCst) > asked
        })
        .await;
        let first = beat(dir.path()).expect("a lock with a beat");
        until("the beat moves", 5, || {
            beat(dir.path()).is_some_and(|b| b != first)
        })
        .await;
        let t = Instant::now();
        p.signal(sig);
        assert!(p.exited(10).await.success(), "signal {sig}");
        assert_eq!(state(dir.path(), "lock.sync"), None, "signal {sig}");
        assert_eq!(state(dir.path(), "sync.last").is_some(), ends);
        assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_catch_up_that_meets_a_live_lock_is_tried_again() {
    let (s, ts) = start_stand(Owns::List(vec!["sync"])).await;
    let dir = data();
    set_state(dir.path(), "lock.sync", &lock_row(0));
    let _p = Program::start(
        dir.path(),
        ts,
        &[
            ("W1GIV_RUST_SCHEDULE", "on".into()),
            ("W1GIV_CATCH_UP_MS", "200".into()),
            // the nightly run itself must not come first
            ("SYNC_AT", "00:00".into()),
        ],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(s.lotw.load(Ordering::SeqCst), 0, "ran under another's lock");
    db(dir.path())
        .execute("DELETE FROM state WHERE k = 'lock.sync'", [])
        .unwrap();
    until("the catch-up runs", 10, || {
        state(dir.path(), "sync.last").is_some()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_left_waiting_are_kicked_after_a_start() {
    let (s, ts) = start_stand(Owns::List(vec!["services", "sync"])).await;
    let dir = data();
    std::fs::copy(
        root().join("rust/crates/server/tests/support/sync-stations-one.yaml"),
        dir.path().join("stations.yaml"),
    )
    .unwrap();
    let yaml = std::fs::read_to_string(dir.path().join("stations.yaml")).unwrap();
    let id = yaml
        .lines()
        .find_map(|l| l.trim().strip_prefix("- id: "))
        .unwrap()
        .to_string();
    let more = [
        ("W1GIV_RUST_OWNS", "services,sync".to_string()),
        ("QRZ_LOGBOOKS", format!("{id}=INVENTED-0000-0000-0000")),
        ("QRZ_LOGBOOK_URL", format!("http://127.0.0.1:{ts}/qrz")),
        ("W1GIV_START_KICK_MS", "200".to_string()),
    ];
    let (_, task) = serve(
        &options(dir.path(), ts, &more),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    until("QRZ is asked", 10, || s.qrz.load(Ordering::SeqCst) > 0).await;
    task.abort();
}

async fn read_all(s: &mut TcpStream) -> String {
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(8), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_shuts_its_sending_side_is_answered() {
    let (_, ts) = start_stand(Owns::List(vec![])).await;
    let dir = data();
    let (addr, task) = serve(
        &options(dir.path(), ts, &[]),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    for head in [
        "GET /api/nowhere HTTP/1.1\r\nHost: w1giv.example\r\n\r\n",
        "POST /api/restart HTTP/1.1\r\nHost: w1giv.example\r\nX-W1GIV: 1\r\nContent-Length: 2\r\n\r\nxx",
    ] {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(head.as_bytes()).await.unwrap();
        s.shutdown().await.unwrap();
        let a = read_all(&mut s).await;
        assert!(a.contains("stand-in"), "{head}: {a:?}");
    }
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_is_limited_by_its_size_not_its_time() {
    let (_, ts) = start_stand(Owns::List(vec![])).await;
    let dir = data();
    let more = [
        ("W1GIV_BODY_IDLE_MS", "700".to_string()),
        // the cap on the whole time that there once was
        ("W1GIV_BODY_MAX_MS", "700".to_string()),
    ];
    let (addr, task) = serve(
        &options(dir.path(), ts, &more),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let head = |n: usize| {
        format!(
            "POST /api/restart HTTP/1.1\r\nHost: w1giv.example\r\nX-W1GIV: 1\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n"
        )
    };
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(head(6).as_bytes()).await.unwrap();
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.write_all(b"x").await.unwrap();
    }
    let a = read_all(&mut s).await;
    assert!(a.starts_with("HTTP/1.1 200"), "{a}");
    // said to be too big: refused before it is sent
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(head(21 << 20).as_bytes()).await.unwrap();
    let a = read_all(&mut s).await;
    assert!(a.starts_with("HTTP/1.1 413"), "{a}");
    // too big without saying: refused once it has grown past the limit
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"POST /api/restart HTTP/1.1\r\nHost: w1giv.example\r\nX-W1GIV: 1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let chunk = vec![b'x'; 1 << 20];
    for _ in 0..21 {
        if s.write_all(b"100000\r\n").await.is_err()
            || s.write_all(&chunk).await.is_err()
            || s.write_all(b"\r\n").await.is_err()
        {
            break;
        }
    }
    let _ = s.write_all(b"0\r\n\r\n").await;
    let a = read_all(&mut s).await;
    assert!(!a.starts_with("HTTP/1.1 200"), "{a}");
    task.abort();
}
