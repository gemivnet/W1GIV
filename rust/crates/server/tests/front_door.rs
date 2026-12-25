//! The front of the Rust server: request targets, the guard, what is passed on, the internal routes, the time limits,
//! and what runs before the TypeScript server has confirmed `W1GIV_RUST_OWNS`. The TypeScript server here is a stand-in
//! on a port of its own; nothing leaves this machine.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Request, Response, StatusCode};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use w1giv_server::{Options, serve};

const TOKEN: &str = "invented-internal-token-0001";

#[derive(Default)]
struct Stand {
    /// What reached it: method, target, header lines, body.
    seen: Mutex<Vec<(String, String, String, String)>>,
    /// What it says it leaves to the Rust server.
    owns: Mutex<Vec<String>>,
}

async fn stand(State(s): State<Arc<Stand>>, req: Request<Body>) -> Response<Body> {
    let (parts, body) = req.into_parts();
    let headers: String = parts
        .headers
        .iter()
        .map(|(k, v)| format!("{k}: {}\n", v.to_str().unwrap_or("?")))
        .collect();
    let path = parts.uri.path().to_string();
    if path == "/api/internal/owns" {
        return Response::new(Body::from(
            serde_json::json!({ "owns": *s.owns.lock().unwrap() }).to_string(),
        ));
    }
    // an event stream: three events, 400 ms apart
    if path == "/api/events" {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(1);
        tokio::spawn(async move {
            for i in 0..3 {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let _ = tx.send(Ok(format!("data: {i}\n\n").into())).await;
            }
        });
        let stream =
            futures_util::stream::unfold(
                rx,
                |mut rx| async move { rx.recv().await.map(|x| (x, rx)) },
            );
        return Response::new(Body::from_stream(stream));
    }
    let body = axum::body::to_bytes(body, 1 << 20).await;
    let text = body.map_or("<cut>".into(), |b| String::from_utf8_lossy(&b).into_owned());
    s.seen.lock().unwrap().push((
        parts.method.to_string(),
        parts.uri.to_string(),
        headers,
        text,
    ));
    Response::builder()
        .status(StatusCode::OK)
        .body(Body::from("stand-in"))
        .unwrap()
}

async fn stand_on(listener: TcpListener, s: Arc<Stand>) {
    let app = Router::new().fallback(stand).with_state(s);
    tokio::spawn(async move { axum::serve(listener, app).await });
}

async fn start_stand() -> (Arc<Stand>, u16) {
    let s = Arc::new(Stand::default());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    stand_on(l, s.clone()).await;
    (s, port)
}

fn options(dir: &std::path::Path, ts_port: u16, more: &[(&str, &str)]) -> Options {
    let mut env: HashMap<String, String> = HashMap::new();
    let d = dir.to_string_lossy().into_owned();
    for (k, v) in [
        ("W1GIV_DATA", d.as_str()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN),
        ("W1GIV_RUST_SCHEDULE", "off"),
    ]
    .iter()
    .chain(more)
    {
        env.insert(k.to_string(), v.to_string());
    }
    Options {
        env,
        ts_url: format!("http://127.0.0.1:{ts_port}"),
        app_root: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."),
    }
}

struct Front {
    addr: SocketAddr,
    stand: Arc<Stand>,
    dir: tempfile::TempDir,
}

async fn front(more: &[(&str, &str)]) -> Front {
    let (stand, port) = start_stand().await;
    let dir = tempfile::tempdir().unwrap();
    let (addr, _) = serve(
        &options(dir.path(), port, more),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    Front { addr, stand, dir }
}

async fn read_all(s: &mut TcpStream) -> String {
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(6), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

/// Send these bytes from `from` and give back everything answered.
async fn raw_from(front: &Front, from: &str, text: &str) -> String {
    let sock = TcpSocket::new_v4().unwrap();
    sock.bind(format!("{from}:0").parse().unwrap()).unwrap();
    let mut s = sock.connect(front.addr).await.unwrap();
    s.write_all(text.as_bytes()).await.unwrap();
    read_all(&mut s).await
}

fn req(line: &str, headers: &[&str], body: &str) -> String {
    let mut o = format!("{line}\r\n");
    for h in headers {
        o.push_str(h);
        o.push_str("\r\n");
    }
    o.push_str("Connection: close\r\n");
    if !body.is_empty() {
        o.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    format!("{o}\r\n{body}")
}

async fn raw(front: &Front, line: &str, headers: &[&str]) -> String {
    raw_from(front, "127.0.0.1", &req(line, headers, "")).await
}

fn status(answer: &str) -> u16 {
    answer.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn reached(f: &Front) -> usize {
    f.stand.seen.lock().unwrap().len()
}

const H: &str = "Host: w1giv.example";

#[tokio::test(flavor = "multi_thread")]
async fn a_target_that_is_not_a_path_is_refused() {
    let f = front(&[]).await;
    for line in [
        "GET * HTTP/1.1",
        "OPTIONS * HTTP/1.1",
        "CONNECT 127.0.0.1:9 HTTP/1.1",
        "GET http://evil.example/api/tune HTTP/1.1",
        "GET http://x@example.org/api/tune HTTP/1.1",
    ] {
        let a = raw(&f, line, &[H, "X-W1GIV: 1"]).await;
        assert_eq!(status(&a), 400, "{line}: {a}");
    }
    assert_eq!(reached(&f), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_guard_runs_on_the_headers_as_they_came_whoever_answers() {
    let f = front(&[("W1GIV_HOSTS", "w1giv.example")]).await;
    let w = "X-W1GIV: 1";
    for (want, line, headers) in [
        (400, "GET /api/tune HTTP/1.1", vec![]),
        (400, "GET /api/tune HTTP/1.1", vec!["Host: evil.example", H]),
        (
            400,
            "GET /api/stations HTTP/1.1",
            vec![H, "Host: evil.example"],
        ),
        (400, "POST /api/setup/operator HTTP/1.1", vec![H, w, w]),
        (
            400,
            "POST /api/setup/operator HTTP/1.1",
            vec![
                H,
                w,
                "Origin: http://w1giv.example",
                "Origin: http://evil.example",
            ],
        ),
        (
            400,
            "GET /api/tune HTTP/1.1",
            vec![H, "Sec-Fetch-Site: none", "Sec-Fetch-Site: cross-site"],
        ),
        (421, "GET /api/tune HTTP/1.1", vec!["Host: evil.example"]),
        (
            421,
            "GET /api/tune HTTP/1.1",
            vec!["Host: evil.example", "Connection: host"],
        ),
        (
            403,
            "GET /api/tune HTTP/1.1",
            vec![
                H,
                "Sec-Fetch-Site: cross-site",
                "Connection: sec-fetch-site",
            ],
        ),
        (
            403,
            "POST /api/setup/operator HTTP/1.1",
            vec![H, w, "Origin: http://evil.example", "Connection: origin"],
        ),
        (403, "POST /api/setup/operator HTTP/1.1", vec![H]),
    ] {
        let a = raw(&f, line, &headers).await;
        assert_eq!(status(&a), want, "{line} {headers:?}: {a}");
    }
    assert_eq!(reached(&f), 0, "{:?}", f.stand.seen.lock().unwrap());
    // a request that may pass keeps them, whatever its Connection header lists
    let a = raw(
        &f,
        "POST /api/setup/operator HTTP/1.1",
        &[
            H,
            w,
            "Origin: http://w1giv.example",
            "Connection: host, origin, x-w1giv",
        ],
    )
    .await;
    assert_eq!(status(&a), 200, "{a}");
    let headers = f.stand.seen.lock().unwrap()[0].2.clone();
    for want in [
        "host: w1giv.example",
        "origin: http://w1giv.example",
        "x-w1giv: 1",
    ] {
        assert!(headers.contains(want), "{want}: {headers}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_internal_routes_stay_loopback_only_and_the_token_is_not_passed_on() {
    let f = front(&[]).await;
    let t = format!("X-W1GIV-Internal: {TOKEN}");
    for line in [
        "POST /api/internal/sync-rest HTTP/1.1",
        "POST /api/x/../internal/kick-uploads HTTP/1.1",
        "GET /api/x/%2e%2e/internal/owns HTTP/1.1",
        "GET //api/internal/owns HTTP/1.1",
    ] {
        let a = raw_from(&f, "127.0.0.2", &req(line, &[H, &t, "X-W1GIV: 1"], "")).await;
        assert_eq!(status(&a), 403, "{line}: {a}");
    }
    assert_eq!(reached(&f), 0);
    // passed on (from anywhere, or from loopback): without the token
    for (from, line) in [
        ("127.0.0.1", "POST /api/internal/sync-rest HTTP/1.1"),
        ("127.0.0.1", "POST /api/x/../internal/kick-uploads HTTP/1.1"),
        ("127.0.0.2", "GET /api/tune HTTP/1.1"),
    ] {
        raw_from(&f, from, &req(line, &[H, &t, "X-W1GIV: 1"], "")).await;
    }
    let seen = f.stand.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    for s in seen {
        assert!(!s.2.contains("x-w1giv-internal"), "{s:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owns_question_is_answered_here_with_nothing_owned() {
    let f = front(&[]).await;
    // what the other server would say, were the question passed on
    *f.stand.owns.lock().unwrap() = vec!["solar".into()];
    let t = format!("X-W1GIV-Internal: {TOKEN}");
    let a = raw(&f, "GET /api/internal/owns HTTP/1.1", &[H, &t]).await;
    assert_eq!(status(&a), 200, "{a}");
    assert!(a.ends_with(r#"{"owns":[]}"#), "{a}");
    assert_eq!(reached(&f), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_502_of_this_server_has_the_security_headers() {
    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = dead.local_addr().unwrap().port();
    drop(dead);
    let dir = tempfile::tempdir().unwrap();
    let (addr, task) = serve(
        &options(dir.path(), port, &[]),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let r = reqwest::get(format!("http://{addr}/api/tune"))
        .await
        .unwrap();
    assert_eq!(r.status(), 502);
    for (k, v) in w1giv_server::respond::SECURITY_HEADERS {
        assert_eq!(
            r.headers().get(k).map(|x| x.to_str().unwrap()),
            Some(v),
            "{k}"
        );
    }
    task.abort();
}

const LIMITS: [(&str, &str); 2] = [
    ("W1GIV_HEADER_TIMEOUT_MS", "700"),
    ("W1GIV_BODY_IDLE_MS", "700"),
];

#[tokio::test(flavor = "multi_thread")]
async fn headers_and_bodies_that_stop_coming_are_given_up_on() {
    let f = front(&LIMITS).await;
    for (what, start) in [
        ("nothing", ""),
        ("half a head", "GET /api/tune HTTP/1.1\r\nHost: w1g"),
    ] {
        let t = Instant::now();
        let mut s = TcpStream::connect(f.addr).await.unwrap();
        s.write_all(start.as_bytes()).await.unwrap();
        read_all(&mut s).await;
        assert!(
            t.elapsed() < Duration::from_secs(4),
            "{what}: {:?}",
            t.elapsed()
        );
    }
    // a body that stops: a write answered here, a write of the rigs module, and one passed on
    for line in [
        "PUT /api/stations/car/position HTTP/1.1",
        "POST /api/rigs/memories HTTP/1.1",
        "POST /api/restart HTTP/1.1",
    ] {
        let t = Instant::now();
        let mut s = TcpStream::connect(f.addr).await.unwrap();
        let head = format!(
            "{line}\r\n{H}\r\nX-W1GIV: 1\r\nContent-Type: application/json\r\nContent-Length: 50\r\n\r\n{{"
        );
        s.write_all(head.as_bytes()).await.unwrap();
        let a = read_all(&mut s).await;
        assert!(
            t.elapsed() < Duration::from_secs(4),
            "{line}: {:?}",
            t.elapsed()
        );
        assert_eq!(status(&a), 408, "{line}: {a}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_keeps_moving_and_an_event_stream_are_not_cut() {
    let f = front(&LIMITS).await;
    // 8 pieces 300 ms apart: 2.4 s in all, over three times the idle limit
    let mut s = TcpStream::connect(f.addr).await.unwrap();
    let head = format!(
        "POST /api/restart HTTP/1.1\r\n{H}\r\nX-W1GIV: 1\r\nContent-Length: 8\r\nConnection: close\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.write_all(b"x").await.unwrap();
    }
    let a = read_all(&mut s).await;
    assert_eq!(status(&a), 200, "{a}");
    assert_eq!(f.stand.seen.lock().unwrap()[0].3, "xxxxxxxx");
    let a = raw(&f, "GET /api/events HTTP/1.1", &[H]).await;
    assert!(a.contains("data: 0") && a.contains("data: 2"), "{a}");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_that_cannot_be_read() {
    let (_, port) = start_stand().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), "{ cut off").unwrap();
    let e = serve(
        &options(dir.path(), port, &[]),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .map(|_| ())
    .expect_err("must refuse to start")
    .to_string();
    assert!(e.contains("settings.json"), "{e}");
    // read once, then spoiled or gone: the site names stay
    let f = front(&[]).await;
    let file = f.dir.path().join("settings.json");
    std::fs::write(&file, r#"{"values":{"W1GIV_HOSTS":"w1giv.example"}}"#).unwrap();
    let evil = "Host: evil.example";
    assert_eq!(
        status(&raw(&f, "GET /api/tune HTTP/1.1", &[evil]).await),
        421
    );
    std::fs::write(&file, "{ cut off").unwrap();
    assert_eq!(
        status(&raw(&f, "GET /api/tune HTTP/1.1", &[evil]).await),
        421
    );
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        status(&raw(&f, "GET /api/tune HTTP/1.1", &[evil]).await),
        421
    );
    assert_eq!(status(&raw(&f, "GET /api/tune HTTP/1.1", &[H]).await), 200);
}

/// The TypeScript server is not up yet: what this server runs by itself waits. A list that then turns out to differ
/// holds it back, and this server goes on serving.
#[tokio::test(flavor = "multi_thread")]
async fn owned_loops_wait_for_the_other_server_and_a_different_list_does_not_stop_this_one() {
    for (theirs, runs) in [(vec!["solar"], true), (vec![], false)] {
        let feed = start_stand().await;
        let spare = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = spare.local_addr().unwrap().port();
        drop(spare);
        let dir = tempfile::tempdir().unwrap();
        let url = format!("http://127.0.0.1:{}/solar", feed.1);
        let (_, task) = serve(
            &options(
                dir.path(),
                port,
                &[
                    ("W1GIV_RUST_OWNS", "solar"),
                    ("W1GIV_SOLAR_URL", &url),
                    ("W1GIV_OWNS_CHECK_MS", "100"),
                ],
            ),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(feed.0.seen.lock().unwrap().is_empty(), "ran unconfirmed");
        let ts = Arc::new(Stand::default());
        *ts.owns.lock().unwrap() = theirs.iter().map(|s| s.to_string()).collect();
        stand_on(
            TcpListener::bind(("127.0.0.1", port)).await.unwrap(),
            ts.clone(),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!task.is_finished(), "{theirs:?}");
        assert_eq!(!feed.0.seen.lock().unwrap().is_empty(), runs, "{theirs:?}");
        task.abort();
    }
}

/// Node closes a connection that was idle for some seconds. A Halt sent on one at that moment was lost with a 502, so
/// no request passed on may use a connection that answered before.
#[tokio::test(flavor = "multi_thread")]
async fn a_halt_never_goes_out_on_a_connection_the_other_server_may_be_closing() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    // answers the first request of a connection, keeps it open, and drops it when a second one comes
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 1 << 16];
                let mut head = String::new();
                while !head.contains("\r\n\r\n") {
                    match s.read(&mut buf).await {
                        Ok(n @ 1..) => head.push_str(&String::from_utf8_lossy(&buf[..n])),
                        _ => return,
                    }
                }
                let said = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
                let _ = s.write_all(said.as_bytes()).await;
                let _ = s.read(&mut buf).await;
            });
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (addr, _) = serve(
        &options(dir.path(), port, &[]),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let f = Front {
        addr,
        stand: Arc::default(),
        dir,
    };
    for n in 0..5 {
        let a = raw(
            &f,
            "POST /api/wsjtx/halt HTTP/1.1",
            &["Host: x", "X-W1GIV: 1"],
        )
        .await;
        assert_eq!(status(&a), 200, "halt {n}: {a}");
    }
}
