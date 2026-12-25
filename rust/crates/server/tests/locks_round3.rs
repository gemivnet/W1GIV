//! What a lock must still guarantee when its holder lost it, when an upload got no answer, when the server is stopping
//! or one unit is held back, and what a client that left may cost. The program itself against stand-ins for the
//! TypeScript server and LoTW on this machine; every name, key and token is invented.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, Response};
use rusqlite::Connection;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TOKEN: &str = "invented-internal-token-0001";

struct Stand {
    owns: Mutex<Vec<&'static str>>,
    solar: AtomicUsize,
    pulls: AtomicUsize,
    posts: AtomicUsize,
    pull_ms: AtomicUsize,
    post_ms: AtomicUsize,
    /// How LoTW takes an upload: 0 accepted, 502, 504, 200 (a page with no answer in it), 1 (the connection drops).
    upload: AtomicUsize,
    /// LoTW's report does not answer.
    down: AtomicUsize,
    /// What the monitor was told.
    beats: Mutex<Vec<String>>,
}

async fn stand(State(s): State<Arc<Stand>>, req: Request<Body>) -> Response<Body> {
    let path = req.uri().path().to_string();
    let ms = |a: &AtomicUsize| Duration::from_millis(a.load(Ordering::SeqCst) as u64);
    if path == "/api/internal/owns" {
        let l = s.owns.lock().unwrap().clone();
        return Response::new(Body::from(json!({ "owns": l }).to_string()));
    }
    if path == "/solar" {
        s.solar.fetch_add(1, Ordering::SeqCst);
        return Response::new(Body::from("not a reading"));
    }
    if path.contains("lotwreport") {
        assert!(
            s.down.load(Ordering::SeqCst) == 0,
            "stand-in: the report is down"
        );
        s.pulls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(ms(&s.pull_ms)).await;
        return Response::new(Body::from("<APP_LoTW_NUMREC:1>0\n<eoh>\n"));
    }
    if path == "/lotw/upload" {
        let _ = axum::body::to_bytes(req.into_body(), 1 << 20).await;
        s.posts.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(ms(&s.post_ms)).await;
        let mode = s.upload.load(Ordering::SeqCst) as u16;
        assert!(mode != 1, "stand-in: no answer");
        let text = if mode == 0 {
            "<!-- .UPL. accepted -->"
        } else if mode == 2 {
            "<!-- .UPL. rejected -->"
        } else {
            "a page of something else"
        };
        let mut r = Response::new(Body::from(text));
        if mode > 2 {
            *r.status_mut() = axum::http::StatusCode::from_u16(mode).unwrap();
        }
        return r;
    }
    if path == "/kuma" {
        let q = req.uri().query().unwrap_or("").to_string();
        s.beats.lock().unwrap().push(q);
    }
    if path == "/api/hang" {
        std::future::pending::<()>().await;
    }
    Response::new(Body::from("stand-in"))
}

async fn start_stand(owns: Vec<&'static str>) -> (Arc<Stand>, u16) {
    let s = Arc::new(Stand {
        owns: Mutex::new(owns),
        solar: AtomicUsize::new(0),
        pulls: AtomicUsize::new(0),
        posts: AtomicUsize::new(0),
        pull_ms: AtomicUsize::new(0),
        post_ms: AtomicUsize::new(0),
        upload: AtomicUsize::new(0),
        down: AtomicUsize::new(0),
        beats: Mutex::new(vec![]),
    });
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let app = Router::new().fallback(stand).with_state(s.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    (s, port)
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn support(f: &str) -> PathBuf {
    root().join("rust/crates/server/tests/support").join(f)
}

/// A data folder: a log with one QSO to upload, its stations, and the stand-in tqsl (`sql` runs while it signs).
fn data(sql: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        support("sync-stations-one.yaml"),
        dir.path().join("stations.yaml"),
    )
    .unwrap();
    let out = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support("make-db-qsos.ts"))
        .arg(dir.path().join("w1giv.sqlite"))
        .arg(dir.path().join("stations.yaml"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::create_dir(dir.path().join("tqsl")).unwrap();
    let cert = "N0CALL\tdxcc=291\tstatus=active\tserial=1\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30";
    let mut fake = json!({ "certs": [cert], "sign": { "code": 0 } });
    if let Some(sql) = sql {
        fake["sqlOnSign"] = json!(sql);
    }
    std::fs::write(dir.path().join("tqsl/fake.json"), fake.to_string()).unwrap();
    dir
}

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
    async fn start(dir: &Path, data: &Path, ts: u16, more: &[(&str, String)]) -> Program {
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let mut env = vec![
            ("W1GIV_DATA", text(data.to_path_buf())),
            ("W1GIV_INTERNAL_TOKEN", TOKEN.into()),
            ("W1GIV_RUST_OWNS", "sync".into()),
            ("W1GIV_RUST_SCHEDULE", "off".into()),
            ("W1GIV_OWNS_CHECK_MS", "100".into()),
            ("LOTW_USERNAME", "invented-user".into()),
            ("LOTW_PASSWORD", "invented-password".into()),
            ("LOTW_BASE_URL", format!("http://127.0.0.1:{ts}")),
            ("TQSL_KEY_PASSWORD", "invented-key".into()),
            ("TQSL_CRQ_BIN", text(support("fake-tqsl.mjs"))),
            ("TQSLDIR", text(dir.join("tqsl"))),
            ("W1GIV_CONFIRM_DELAY_MS", "50".into()),
            ("W1GIV_TS_URL", format!("http://127.0.0.1:{ts}")),
            ("W1GIV_APP_ROOT", text(root())),
            ("HOST", "127.0.0.1".into()),
            ("PORT", port.to_string()),
        ];
        env.extend(more.iter().cloned());
        let child = Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .envs(env)
            .current_dir(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..200 {
            if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Program { child, port }
    }

    /// `POST`, the answer's status and body.
    async fn post(&self, path: &str, token: bool) -> (u16, String) {
        let mut r = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}{path}", self.port))
            .timeout(Duration::from_secs(20));
        r = if token {
            r.header("x-w1giv-internal", TOKEN)
        } else {
            r.header("X-W1GIV", "1")
        };
        match r.send().await {
            Ok(r) => (r.status().as_u16(), r.text().await.unwrap_or_default()),
            Err(e) => (0, e.to_string()),
        }
    }

    fn sync_later(&self) {
        let url = format!("http://127.0.0.1:{}/api/sync", self.port);
        tokio::spawn(async move {
            let _ = reqwest::Client::new()
                .post(url)
                .header("X-W1GIV", "1")
                .send()
                .await;
        });
    }

    async fn stop(&mut self) {
        // SAFETY: the child this test started and has not waited for
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let end = Instant::now() + Duration::from_secs(12);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "still running");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn db(dir: &Path) -> Connection {
    let c = Connection::open(dir.join("w1giv.sqlite")).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

fn one(dir: &Path, sql: &str) -> Option<String> {
    db(dir).query_row(sql, [], |r| r.get(0)).ok()
}

fn state(dir: &Path, k: &str) -> Option<String> {
    one(dir, &format!("SELECT v FROM state WHERE k = '{k}'"))
}

fn their_lock() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let now = w1giv_core::log::iso_from_ms(now);
    json!({ "at": now, "pid": 1, "host": "another-container", "id": "theirs", "beat": now })
        .to_string()
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_lost_its_lock_or_its_rows_sends_nothing() {
    for (sql, says) in [
        (
            format!(
                "UPDATE state SET v = '{}' WHERE k = 'lock.sync'",
                their_lock()
            ),
            "lost its lock",
        ),
        (
            "UPDATE qsos SET lotw_status = 'uploaded'".to_string(),
            "changed while",
        ),
    ] {
        let (s, ts) = start_stand(vec!["sync"]).await;
        let dir = data(Some(&sql));
        let p = Program::start(dir.path(), dir.path(), ts, &[]).await;
        let (status, body) = p.post("/api/sync", false).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(s.posts.load(Ordering::SeqCst), 0, "{says}");
        assert!(
            body.contains("nothing sent") && body.contains(says),
            "{body}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_during_an_upload_does_not_send_it_again() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    s.post_ms.store(60_000, Ordering::SeqCst);
    let p = Program::start(dir.path(), dir.path(), ts, &[]).await;
    p.sync_later();
    until("the POST", || s.posts.load(Ordering::SeqCst) == 1).await;
    drop(p); // killed, as by a power cut
    db(dir.path())
        .execute("DELETE FROM state WHERE k = 'lock.sync'", [])
        .unwrap();
    s.post_ms.store(0, Ordering::SeqCst);
    let p = Program::start(dir.path(), dir.path(), ts, &[]).await;
    let (status, body) = p.post("/api/sync", false).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(s.posts.load(Ordering::SeqCst), 1, "sent again: {body}");
    assert!(body.contains("waiting for LoTW to show them"), "{body}");
}

/// SIGTERM in the LoTW part of the nightly run: nothing more is started, and the run is not written down as done.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_during_the_nightly_run_leaves_it_to_the_next_start() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    s.pull_ms.store(1_000, Ordering::SeqCst);
    let more = [
        ("W1GIV_RUST_SCHEDULE", "on".to_string()),
        ("W1GIV_CATCH_UP_MS", "100".to_string()),
        ("SYNC_AT", "00:00".to_string()),
    ];
    let mut p = Program::start(dir.path(), dir.path(), ts, &more).await;
    until("LoTW is asked", || s.pulls.load(Ordering::SeqCst) > 0).await;
    p.stop().await;
    assert_eq!(s.posts.load(Ordering::SeqCst), 0);
    assert_eq!(state(dir.path(), "sync.last"), None);
    assert_eq!(state(dir.path(), "sync.retry"), None);
    assert_eq!(
        one(
            dir.path(),
            "SELECT summary FROM events WHERE summary LIKE '%could not be reached%'"
        ),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_waits_for_the_run_however_the_data_folder_is_named() {
    for named in ["a link", "a relative path"] {
        let (s, ts) = start_stand(vec!["sync"]).await;
        let dir = data(None);
        s.post_ms.store(1_500, Ordering::SeqCst);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        let folder = if named == "a link" {
            link.clone()
        } else {
            PathBuf::from(".")
        };
        let mut p = Program::start(dir.path(), &folder, ts, &[]).await;
        p.sync_later();
        until("the POST", || s.posts.load(Ordering::SeqCst) == 1).await;
        p.stop().await;
        assert_eq!(
            one(dir.path(), "SELECT lotw_status FROM qsos"),
            Some("uploaded".into()),
            "{named}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_unit_that_differs_is_held_back_and_its_requests_are_still_taken() {
    let (s, ts) = start_stand(vec!["solar", "sync"]).await;
    let dir = data(None);
    let more = [
        ("W1GIV_RUST_OWNS", "solar,sync".to_string()),
        ("W1GIV_SOLAR_URL", format!("http://127.0.0.1:{ts}/solar")),
        ("W1GIV_SOLAR_EVERY_MS", "100".to_string()),
        ("W1GIV_SOLAR_RETRY_MS", "100".to_string()),
    ];
    let p = Program::start(dir.path(), dir.path(), ts, &more).await;
    until("solar", || s.solar.load(Ordering::SeqCst) > 0).await;
    *s.owns.lock().unwrap() = vec!["solar"];
    until("the notice", || {
        state(dir.path(), "owns.rust").is_some_and(|v| v.contains("disagrees"))
    })
    .await;
    let before = s.solar.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        s.solar.load(Ordering::SeqCst) > before,
        "solar held back too"
    );
    for path in ["/api/internal/kick-uploads", "/api/internal/run-sync"] {
        let (status, body) = p.post(path, true).await;
        assert_eq!(status, 200, "{path}: {body}");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pulls.load(Ordering::SeqCst), 0, "the sync is held back");
    // queued, not lost
    *s.owns.lock().unwrap() = vec!["solar", "sync"];
    until("the sync runs", || s.pulls.load(Ordering::SeqCst) > 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_asked_for_while_the_lock_is_held_runs_when_it_is_free() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    db(dir.path())
        .execute(
            "INSERT INTO state (k, v) VALUES ('lock.sync', ?)",
            [their_lock()],
        )
        .unwrap();
    let more = [("W1GIV_CATCH_UP_MS", "200".to_string())];
    let p = Program::start(dir.path(), dir.path(), ts, &more).await;
    assert_eq!(p.post("/api/internal/run-sync", true).await.0, 200);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(s.pulls.load(Ordering::SeqCst), 0);
    db(dir.path())
        .execute("DELETE FROM state WHERE k = 'lock.sync'", [])
        .unwrap();
    until("the sync runs", || s.pulls.load(Ordering::SeqCst) > 0).await;
}

/// A client that left cannot be told from one that only shut its sending side, so a passed-on request has an end.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_server_behind_never_answers_ends() {
    let (_, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let more = [("W1GIV_FORWARD_END_MS", "500".to_string())];
    let p = Program::start(dir.path(), dir.path(), ts, &more).await;
    let (status, body) = p.post("/api/hang", false).await;
    assert_eq!(status, 502, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn large_bodies_held_at_once_are_capped() {
    let (_, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let more = [("W1GIV_BODY_ROOM_WAIT_MS", "300".to_string())];
    let p = Program::start(dir.path(), dir.path(), ts, &more).await;
    // another program holds the log: what has been read stays in memory, waiting
    let held = db(dir.path());
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    let body = Arc::new(format!(
        "{{\"CALL\":\"K9TEST\",\"BAND\":\"20M\",\"MODE\":\"FT8\",\"QSO_DATE\":\"20250603\",\"TIME_ON\":\"120000\",\"MY_GRIDSQUARE\":\"DM79wa\",\"STATION_CALLSIGN\":\"N0CALL\",\"COMMENT\":\"{}\"}}",
        "x".repeat(19 << 20)
    ));
    let asks: Vec<_> = (0..11)
        .map(|_| {
            let (port, body) = (p.port, body.clone());
            tokio::spawn(async move {
                let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let head = format!(
                    "POST /api/qsos HTTP/1.1\r\nHost: 127.0.0.1\r\nX-W1GIV: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                s.write_all(head.as_bytes()).await.unwrap();
                let (mut r, mut w) = s.into_split();
                let sending = tokio::spawn(async move {
                    let _ = w.write_all(body.as_bytes()).await;
                    w
                });
                let mut a = vec![0u8; 4096];
                let n = tokio::time::timeout(Duration::from_secs(6), r.read(&mut a))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(0);
                sending.abort();
                String::from_utf8_lossy(&a[..n]).into_owned()
            })
        })
        .collect();
    let mut answers = vec![];
    for a in asks {
        answers.push(a.await.unwrap());
    }
    held.execute_batch("ROLLBACK").unwrap();
    let turned_away = answers
        .iter()
        .filter(|a| a.contains("too many large requests"))
        .count();
    assert!(
        turned_away >= 3,
        "{turned_away}: {:?}",
        answers.iter().map(|a| a.lines().next()).collect::<Vec<_>>()
    );
}

/// Milliseconds from now, as the log writes a time.
fn from_now(ms: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    w1giv_core::log::iso_from_ms(now + ms)
}

/// The log's one QSO was sent at `at` and got no answer.
fn sent_unanswered(dir: &Path, at: &str) -> String {
    let id = one(dir, "SELECT CAST(id AS TEXT) FROM qsos").unwrap();
    db(dir)
        .execute(
            "INSERT INTO state (k, v) VALUES ('lotw.unanswered', ?)",
            [json!({ &id: at }).to_string()],
        )
        .unwrap();
    id
}

fn monitor(ts: u16) -> [(&'static str, String); 1] {
    [("KUMA_PUSH_URL", format!("http://127.0.0.1:{ts}/kuma"))]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_time_from_a_wrong_clock_counts_from_now_and_what_is_no_time_is_dropped() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let id = sent_unanswered(dir.path(), &from_now(48 * 3_600_000));
    let p = Program::start(dir.path(), dir.path(), ts, &[]).await;
    assert_eq!(p.post("/api/sync", false).await.0, 200);
    assert_eq!(s.posts.load(Ordering::SeqCst), 0);
    let kept: serde_json::Value =
        serde_json::from_str(&state(dir.path(), "lotw.unanswered").unwrap()).unwrap();
    assert!(
        kept[&id].as_str().unwrap() <= from_now(0).as_str(),
        "{kept}"
    );
    db(dir.path())
        .execute(
            "UPDATE state SET v = ? WHERE k = 'lotw.unanswered'",
            [json!({ &id: 5, "77": "soon" }).to_string()],
        )
        .unwrap();
    assert_eq!(p.post("/api/sync", false).await.0, 200);
    assert_eq!(s.posts.load(Ordering::SeqCst), 1);
    assert_eq!(state(dir.path(), "lotw.unanswered"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn contacts_that_wait_are_no_failure_and_go_the_same_day() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let at = from_now(-3_600_000 + 4_000);
    sent_unanswered(dir.path(), &at);
    let p = Program::start(dir.path(), dir.path(), ts, &monitor(ts)).await;
    let (status, body) = p.post("/api/sync", false).await;
    assert_eq!(status, 200, "{body}");
    let words = format!(
        "waiting for LoTW to show them; sent {} {} UTC, sent again by the first sync after ",
        &at[..10],
        &at[11..16]
    );
    assert!(body.contains(&words), "{body}");
    assert!(
        state(dir.path(), "sync.last")
            .unwrap()
            .contains("\"ok\":true")
    );
    until("the monitor hears", || !s.beats.lock().unwrap().is_empty()).await;
    assert!(s.beats.lock().unwrap()[0].contains("status=up"));
    until("a retry", || state(dir.path(), "sync.retry").is_some()).await;
    assert_eq!(s.posts.load(Ordering::SeqCst), 0);
    until("the retry downloads and sends", || {
        s.posts.load(Ordering::SeqCst) == 1
    })
    .await;
    assert!(s.pulls.load(Ordering::SeqCst) >= 2);
    until("nothing left to retry", || {
        state(dir.path(), "sync.retry").is_none()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_lost_its_lock_writes_and_reports_nothing() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(Some(&format!(
        "UPDATE state SET v = '{}' WHERE k = 'lock.sync'",
        their_lock()
    )));
    // a second contact that waits (no retry is this run's to set for it) and one that is gone
    db(dir.path())
        .execute_batch(
            "CREATE TABLE t AS SELECT * FROM qsos; UPDATE t SET id = 2, call = 'K2XYZ'; \
             INSERT INTO qsos SELECT * FROM t; DROP TABLE t",
        )
        .unwrap();
    db(dir.path())
        .execute(
            "INSERT INTO state (k, v) VALUES ('lotw.unanswered', ?)",
            [json!({ "2": from_now(-60_000), "4040": from_now(-60_000) }).to_string()],
        )
        .unwrap();
    let p = Program::start(dir.path(), dir.path(), ts, &monitor(ts)).await;
    let (status, body) = p.post("/api/sync", false).await;
    assert_eq!(status, 200, "{body}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(state(dir.path(), "sync.last"), None);
    assert_eq!(state(dir.path(), "sync.retry"), None);
    assert!(s.beats.lock().unwrap().is_empty(), "{:?}", s.beats);
    let kept = state(dir.path(), "lotw.unanswered").unwrap();
    assert!(kept.contains("\"2\"") && !kept.contains("4040"), "{kept}");
}

async fn post_head(port: u16, path: &str, length: usize) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-W1GIV: 1\r\nContent-Type: text/plain\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_body_that_drips_is_given_up_on() {
    let (_, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let more = [
        ("W1GIV_BODY_GRACE_MS", "500".to_string()),
        ("W1GIV_BODY_MIN_RATE", "100000".to_string()),
    ];
    let p = Program::start(dir.path(), dir.path(), ts, &more).await;
    let (mut r, mut w) = post_head(p.port, "/api/import", 2 << 20).await.into_split();
    let drip = tokio::spawn(async move {
        while w.write_all(&[b'x'; 100]).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    let mut a = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(8), r.read(&mut a))
        .await
        .expect("never given up on")
        .unwrap();
    drip.abort();
    let a = String::from_utf8_lossy(&a[..n]);
    assert!(a.starts_with("HTTP/1.1 408"), "{a}");
}

#[tokio::test(flavor = "multi_thread")]
async fn many_large_bodies_at_once_stay_within_memory() {
    let (_, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let p = Program::start(dir.path(), dir.path(), ts, &[]).await;
    // fields and no end of record: all of it is read and nothing is saved
    let body = Arc::new(b"<CALL:4>K1AB ".repeat((15 << 20) / 13));
    let asks: Vec<_> = (0..30)
        .map(|_| {
            let (port, body) = (p.port, body.clone());
            tokio::spawn(async move {
                let mut s = post_head(port, "/api/import", body.len()).await;
                s.write_all(&body).await.unwrap();
                let mut a = vec![];
                let _ = s.read_to_end(&mut a).await;
                String::from_utf8_lossy(&a).into_owned()
            })
        })
        .collect();
    for a in asks {
        let a = a.await.unwrap();
        assert!(a.starts_with("HTTP/1.1 200"), "{a}");
    }
    let status = std::fs::read_to_string(format!("/proc/{}/status", p.child.id())).unwrap();
    let peak: usize = status
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .unwrap();
    assert!(peak < 320 * 1024, "peak {} MB", peak / 1024);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_lets_a_save_that_waits_for_a_busy_log_finish() {
    let (_, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    let mut p = Program::start(dir.path(), dir.path(), ts, &[]).await;
    let held = db(dir.path());
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    let port = p.port;
    let ask = tokio::spawn(async move {
        reqwest::Client::new()
            .post(format!("http://127.0.0.1:{port}/api/qsos"))
            .header("X-W1GIV", "1")
            .header("content-type", "application/json")
            .body(r#"{"CALL":"K9TEST","BAND":"20M","MODE":"FT8","QSO_DATE":"20250603","TIME_ON":"120000","STATION_CALLSIGN":"N0CALL"}"#)
            .send()
            .await
            .map(|r| r.status().as_u16())
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let free = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        held.execute_batch("ROLLBACK").unwrap();
    });
    p.stop().await;
    free.await.unwrap();
    let status = ask.await.unwrap();
    assert!(matches!(status, Ok(200 | 201)), "{status:?}");
    assert_eq!(
        one(
            dir.path(),
            "SELECT CAST(count(*) AS TEXT) FROM qsos WHERE call = 'K9TEST'"
        ),
        Some("1".into())
    );
}

/// Longer than several retries of the shortened wait.
const QUIET: Duration = Duration::from_millis(3_500);

/// The server with its schedule and inbox going, the nightly run half a day away, and an hour that lasts 300 ms.
fn unattended(dir: &Path) -> Vec<(&'static str, String)> {
    let now = from_now(0);
    let hour: u32 = now[11..13].parse().unwrap();
    std::fs::create_dir_all(dir.join("inbox")).unwrap();
    vec![
        ("TZ", "UTC".into()),
        (
            "SYNC_AT",
            format!("{:02}:{}", (hour + 12) % 24, &now[14..16]),
        ),
        ("W1GIV_RUST_SCHEDULE", "on".into()),
        ("W1GIV_UNANSWERED_WAIT_MS", "300".into()),
        ("W1GIV_CATCH_UP_MS", "100".into()),
        (
            "W1GIV_INBOX",
            dir.join("inbox").to_string_lossy().into_owned(),
        ),
        ("W1GIV_INBOX_MS", "150".into()),
    ]
}

fn ran(dir: &Path, started: &str) {
    db(dir)
        .execute(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('sync.last', ?)",
            [json!({ "started": started, "finished": started, "ok": true }).to_string()],
        )
        .unwrap();
}

/// The number of POSTs once no more come.
async fn settled(s: &Stand) -> usize {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let before = s.posts.load(Ordering::SeqCst);
        tokio::time::sleep(QUIET).await;
        if s.posts.load(Ordering::SeqCst) == before {
            return before;
        }
        assert!(Instant::now() < end, "still posting: {before} so far");
    }
}

/// [`settled`], once at least `n` POSTs have come: a run of its own signs and downloads first, which on a loaded
/// machine can take longer than the quiet that ends the count. One that never comes fails here.
async fn settled_from(s: &Stand, dir: &Path, n: usize) -> usize {
    let end = Instant::now() + Duration::from_secs(90);
    while s.posts.load(Ordering::SeqCst) < n {
        assert!(
            Instant::now() < end,
            "{} of {n} posts; sync.last {:?}, sync.retry {:?}",
            s.posts.load(Ordering::SeqCst),
            state(dir, "sync.last"),
            state(dir, "sync.retry"),
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    settled(s).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_without_an_answer_is_made_again_twice_until_the_nightly_run() {
    for mode in [502, 504, 200, 1] {
        let (s, ts) = start_stand(vec!["sync"]).await;
        s.upload.store(mode, Ordering::SeqCst);
        let dir = data(None);
        ran(dir.path(), &from_now(0));
        let more = unattended(dir.path());
        let p = Program::start(dir.path(), dir.path(), ts, &more).await;
        assert_eq!(p.post("/api/sync", false).await.0, 200);
        assert_eq!(
            settled_from(&s, dir.path(), 3).await,
            3,
            "{mode}: one by hand and two by itself"
        );
        // a dropped connection is a network failure: the sync (the download) is still tried again, hours on
        if mode != 1 {
            assert_eq!(state(dir.path(), "sync.retry"), None, "{mode}");
        }
        let last = state(dir.path(), "sync.last").unwrap();
        assert!(
            last.contains("sent again by the nightly sync at "),
            "{mode}: {last}"
        );
        assert!(
            one(dir.path(), "SELECT summary FROM events WHERE summary LIKE '%sent again by the nightly sync at %'").is_some(),
            "{mode}"
        );
        // neither a restart nor the certificate's run nor what the other server asks for starts it again
        drop(p);
        let p = Program::start(dir.path(), dir.path(), ts, &more).await;
        assert_eq!(p.post("/api/internal/run-sync", true).await.0, 200);
        assert_eq!(settled(&s).await, 3, "{mode}: after a restart");
        // by hand always may
        assert_eq!(p.post("/api/sync", false).await.0, 200);
        assert_eq!(settled(&s).await, 4, "{mode}: by hand");
        // and so may the nightly run (the one missed, here), after which it has its two again
        drop(p);
        ran(dir.path(), "2020-01-01T00:00:00.000Z");
        let p = Program::start(dir.path(), dir.path(), ts, &more).await;
        assert_eq!(
            settled_from(&s, dir.path(), 7).await,
            7,
            "{mode}: the nightly run and two more"
        );
        // LoTW answers: the count goes
        s.upload.store(0, Ordering::SeqCst);
        assert_eq!(p.post("/api/sync", false).await.0, 200);
        assert_eq!(state(dir.path(), "lotw.resent"), None, "{mode}");
        assert_eq!(state(dir.path(), "lotw.unanswered"), None, "{mode}");
    }
}

/// The one contact was sent two hours ago with no answer, and `tries` automatic posts of it were made since.
fn sent_before(dir: &Path, tries: i64) -> (String, String) {
    let at = from_now(-7_200_000);
    let id = sent_unanswered(dir, &at);
    db(dir)
        .execute(
            "INSERT INTO state (k, v) VALUES ('lotw.resent', ?)",
            [json!({ &id: tries }).to_string()],
        )
        .unwrap();
    (id, at)
}

fn kept(dir: &Path, k: &str) -> serde_json::Value {
    state(dir, k)
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_says_nothing_about_an_earlier_post() {
    for mode in [503, 400, 2] {
        let (s, ts) = start_stand(vec!["sync"]).await;
        s.upload.store(mode, Ordering::SeqCst);
        let dir = data(None);
        let (id, at) = sent_before(dir.path(), 1);
        let p = Program::start(dir.path(), dir.path(), ts, &[]).await;
        assert_eq!(p.post("/api/sync", false).await.0, 200);
        assert_eq!(s.posts.load(Ordering::SeqCst), 1);
        assert_eq!(
            kept(dir.path(), "lotw.unanswered"),
            json!({ &id: at }),
            "{mode}"
        );
        assert_eq!(kept(dir.path(), "lotw.resent"), json!({ &id: 1 }), "{mode}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nightly_run_stopped_again_and_again_does_not_post_every_hour() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    let dir = data(None);
    ran(dir.path(), "2020-01-01T00:00:00.000Z");
    // the POST is taken and never answered
    s.post_ms.store(60_000, Ordering::SeqCst);
    let more = unattended(dir.path());
    for _ in 0..5 {
        let p = Program::start(dir.path(), dir.path(), ts, &more).await;
        let before = s.posts.load(Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(4);
        while s.posts.load(Ordering::SeqCst) == before && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        drop(p); // stopped in the middle
        db(dir.path())
            .execute("DELETE FROM state WHERE k = 'lock.sync'", [])
            .unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    assert_eq!(s.posts.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn within_the_hour_before_the_nightly_run_the_words_name_what_sends_it() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    s.upload.store(502, Ordering::SeqCst);
    let dir = data(None);
    sent_before(dir.path(), 2);
    let soon = from_now(30 * 60_000);
    let more = [
        ("TZ", "UTC".to_string()),
        ("SYNC_AT", soon[11..16].to_string()),
    ];
    let p = Program::start(dir.path(), dir.path(), ts, &more).await;
    let (_, body) = p.post("/api/sync", false).await;
    assert!(
        body.contains("502; sent again by the first sync after "),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn when_all_that_waits_has_had_its_tries_a_later_sync_is_to_look() {
    let (s, ts) = start_stand(vec!["sync"]).await;
    s.down.store(1, Ordering::SeqCst);
    let dir = data(None);
    sent_before(dir.path(), 2);
    ran(dir.path(), &from_now(0));
    db(dir.path())
        .execute(
            "INSERT INTO state (k, v) VALUES ('sync.retry', ?)",
            [json!({ "at": from_now(-1000), "attempt": 0 }).to_string()],
        )
        .unwrap();
    let more = unattended(dir.path());
    let _p = Program::start(dir.path(), dir.path(), ts, &more).await;
    let said = || {
        one(
            dir.path(),
            "SELECT summary FROM events WHERE summary LIKE '% again at %'",
        )
    };
    until("the retry is set", || said().is_some()).await;
    assert!(
        said().unwrap().contains("looking again at "),
        "{:?}",
        said()
    );
}
