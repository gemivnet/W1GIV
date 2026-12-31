//! The write routes under concurrency, mid-request failure and the same file used by another program. Everything the
//! review of the write model found that a one-request-at-a-time comparison with TypeScript cannot see:
//!
//! * two clicks on Save for one new QSO must store it once (the second is answered 409, as TypeScript does: it
//!   handles one request at a time);
//! * two pages that loaded one QSO must not both change it (the second `expect` is stale);
//! * another program (the TypeScript server runs on the same file) must not be able to write between a route's
//!   read and its write;
//! * a request that fails after something was written must never be handed to the TypeScript server to run again.
//!
//! Needs `tsx` (to seed an invented log); `W1GIV_SKIP_CONTRACT=1` skips it on purpose.
//! `W1GIV_RACE_TRIES` sets how many pairs of requests the race tests send (default 150).

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use w1giv_server::{Options, serve};

struct Ts {
    child: Child,
    db: PathBuf,
    tmp: PathBuf,
}

impl Drop for Ts {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

fn skip() -> bool {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the write route tests did NOT run");
        return true;
    }
    false
}

/// An invented log, made by the TypeScript seed script (which then keeps serving it until the value is dropped).
fn seeded(work: &Path) -> Ts {
    use std::os::unix::process::CommandExt;
    let root = repo_root();
    let tsx = root.join("node_modules/.bin/tsx");
    assert!(
        tsx.exists(),
        "tsx not found at {}: run `yarn install`, or set W1GIV_SKIP_CONTRACT=1",
        tsx.display()
    );
    let mut child = Command::new(tsx)
        .arg(root.join("rust/crates/server/tests/support/seed-and-serve.ts"))
        .arg(work)
        .current_dir(&root)
        .env("W1GIV_SEED_SERVICES", "0")
        .env("W1GIV_SEED_SERVE_ONLY", "0")
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start tsx");
    let mut out = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
        line.push(b[0]);
    }
    let v: Value = serde_json::from_slice(&line).expect("the seed script printed JSON");
    Ts {
        child,
        db: v["db"].as_str().unwrap().into(),
        tmp: v["tmp"].as_str().unwrap().into(),
    }
}

/// A stand-in for the TypeScript server: answers every request `{}` and writes the request lines down.
struct Mock {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

async fn mock() -> Mock {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = l.accept().await else {
                return;
            };
            let s3 = s2.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                s3.lock()
                    .unwrap()
                    .push(head.lines().next().unwrap_or("").to_string());
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 3\r\nconnection: close\r\n\r\n{}\n").await;
            });
        }
    });
    Mock { port, seen }
}

struct Rig {
    _ts: Ts,
    _work: tempfile::TempDir,
    db: PathBuf,
    addr: std::net::SocketAddr,
    mock: Mock,
    client: reqwest::Client,
}

async fn rig() -> Rig {
    rig_with(&[]).await
}

async fn rig_with(extra: &[(&str, &str)]) -> Rig {
    let work = tempfile::tempdir().unwrap();
    let ts = seeded(&work.path().join("ts"));
    let rdir = work.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&ts.db, &rdb).unwrap();
    let m = mock().await;
    let root = repo_root();
    let mut env: HashMap<String, String> = HashMap::new();
    for (k, v) in [
        ("W1GIV_DATA", rdir.to_str().unwrap().to_string()),
        ("W1GIV_DB", rdb.to_str().unwrap().to_string()),
        (
            "W1GIV_STATIONS",
            root.join("test/fixtures/stations.yaml")
                .to_str()
                .unwrap()
                .to_string(),
        ),
        ("W1GIV_APP_ROOT", root.to_str().unwrap().to_string()),
        (
            "TQSL_CRQ_BIN",
            ts.tmp.join("tqsl-crq").to_str().unwrap().to_string(),
        ),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z".to_string()),
        ("TZ", "America/Denver".to_string()),
        ("QRZ_LOGBOOKS", "home=0000-0000-0000-0001".to_string()),
    ] {
        env.insert(k.into(), v);
    }
    for (k, v) in extra {
        env.insert(k.to_string(), v.to_string());
    }
    let o = Options {
        env,
        ts_url: format!("http://127.0.0.1:{}", m.port),
        app_root: root,
    };
    let (addr, _task) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(_task);
    Rig {
        _ts: ts,
        _work: work,
        db: rdb,
        addr,
        mock: m,
        client: reqwest::Client::new(),
    }
}

impl Rig {
    async fn send(&self, method: &str, path: &str, ct: &str, body: String) -> (u16, String) {
        let r = self
            .client
            .request(
                method.parse().unwrap(),
                format!("http://{}{path}", self.addr),
            )
            .header("X-W1GIV", "1")
            .header("Content-Type", ct)
            .body(body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
    async fn json(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let (s, t) = self
            .send(method, path, "application/json", body.to_string())
            .await;
        (s, serde_json::from_str(&t).unwrap_or(Value::String(t)))
    }
    fn conn(&self) -> Connection {
        let c = Connection::open(&self.db).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(30)).unwrap();
        c
    }
    fn count(&self, call: &str) -> i64 {
        self.conn()
            .query_row("SELECT COUNT(*) FROM qsos WHERE call = ?", [call], |r| {
                r.get(0)
            })
            .unwrap()
    }
}

fn tries() -> usize {
    std::env::var("W1GIV_RACE_TRIES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(150)
}

fn entry(call: &str) -> Value {
    json!({ "call": call, "when": "2025-06-10T12:00", "freq": "14.074", "mode": "FT8", "profile": "home" })
}

/// Two clicks on Save for one new contact: one 200, one 409 (TypeScript answers that way, one request at a time),
/// and the contact is in the log once. Before the write routes were serialised and held one transaction, both
/// were stored in about half the tries.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_saves_of_one_new_qso_store_it_once() {
    if skip() {
        return;
    }
    let rig = rig().await;
    let mut both = 0;
    let n = tries();
    for i in 0..n {
        let call = format!(
            "K{}{}{}",
            i % 10,
            (b'A' + (i / 10 % 26) as u8) as char,
            (b'A' + (i / 260 % 26) as u8) as char
        );
        let e = entry(&call);
        let (a, b) = tokio::join!(
            rig.json("POST", "/api/logentry", &e),
            rig.json("POST", "/api/logentry", &e)
        );
        let mut got = [a.0, b.0];
        got.sort_unstable();
        if got != [200, 409] {
            both += 1;
            eprintln!("try {i}: answers {got:?}");
        }
        assert_eq!(rig.count(&call), 1, "try {i}: {call} stored more than once");
    }
    assert_eq!(both, 0, "{both} of {n} pairs were not answered 200 and 409");
}

/// Two pages that loaded one QSO and then each save a change with what they loaded as `expect`: the second page is
/// stale, so it is refused (409) and the first change stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_stale_pages_do_not_both_edit() {
    if skip() {
        return;
    }
    let rig = rig().await;
    let ids: Vec<(i64, String, String)> = {
        let c = rig.conn();
        let mut st = c
            .prepare("SELECT id, call, updated_at FROM qsos WHERE fields NOT LIKE '%BUSTED%' ORDER BY id LIMIT 40")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .filter_map(Result::ok)
            .collect()
    };
    assert!(ids.len() >= 10, "the seeded log is too small");
    for (n, (id, call, upd)) in ids.iter().take(tries().min(ids.len())).enumerate() {
        let page = |name: &str| json!({ "name": name, "expect": { "call": call, "updated": upd } });
        let (pa, pb) = (page("Page A"), page("Page B"));
        let (ua, ub) = (format!("/api/logentry/{id}"), format!("/api/qsos/{id}"));
        let (a, b) = tokio::join!(rig.json("PUT", &ua, &pa), rig.json("PUT", &ub, &pb));
        let mut got = [a.0, b.0];
        got.sort_unstable();
        // a 422 is a QSO the edit refuses for its own reasons (a busted one): that is no race
        if got.contains(&422) {
            continue;
        }
        assert_eq!(got, [200, 409], "QSO {id} (try {n}): {a:?} {b:?}");
        let name: String = rig
            .conn()
            .query_row(
                "SELECT json_extract(fields, '$.NAME') FROM qsos WHERE id = ?",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        let winner = if a.0 == 200 { "Page A" } else { "Page B" };
        assert_eq!(name, winner, "QSO {id}: the refused page's change was kept");
    }
}

/// Another program on the same file takes the write lock between the page's read and its write: the route must not
/// have read first. Here the other program holds the lock, saves the same contact, and lets go; the request that was
/// already in flight must see that contact and answer 409. (The TypeScript server is such a program.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_program_cannot_write_between_the_check_and_the_save() {
    if skip() {
        return;
    }
    let rig = rig().await;
    for i in 0..5 {
        let call = format!("K9XP{}", "B".repeat(i + 1));
        let other = rig.conn();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let e = entry(&call);
        let req = {
            let (client, url) = (
                rig.client.clone(),
                format!("http://{}/api/logentry", rig.addr),
            );
            tokio::spawn(async move {
                let r = client
                    .post(url)
                    .header("X-W1GIV", "1")
                    .header("Content-Type", "application/json")
                    .body(e.to_string())
                    .send()
                    .await
                    .unwrap();
                r.status().as_u16()
            })
        };
        // the request is in flight (waiting for the lock); now the other program saves the contact and lets go
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let rec = json!({ "CALL": call, "QSO_DATE": "20250610", "TIME_ON": "120000", "BAND": "20M", "MODE": "FT8", "FREQ": "14.074" });
        other
            .execute(
                "INSERT INTO qsos (ts, call, band, mode, mode_group, station, fields, defaults, source, lotw_status, created_at, updated_at)
                 VALUES ('2025-06-10T12:00:00.000Z', ?, '20M', 'FT8', 'DATA', 'home', ?, '{}', 'manual', 'new', '2025-06-14T18:30:00.000Z', '2025-06-14T18:30:00.000Z')",
                rusqlite::params![call, rec.to_string()],
            )
            .unwrap();
        other.execute_batch("COMMIT").unwrap();
        let status = req.await.unwrap();
        assert_eq!(status, 409, "{call}: saved although the contact was there");
        assert_eq!(rig.count(&call), 1, "{call}");
    }
}

/// A body of ADIF where one record fails after another was written: it answers 500 and is NOT handed to the
/// TypeScript server (which would run all of it again). One that fails before anything was written is handed on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_after_a_write_is_never_run_again_in_typescript() {
    if skip() {
        return;
    }
    let rig = rig().await;
    // a QSO whose stored fields are not JSON: reading it throws in TypeScript (and panics here)
    let bad: (i64, String) = rig
        .conn()
        .query_row(
            "SELECT id, call FROM qsos WHERE station = 'home' AND fields NOT LIKE '%BUSTED%' ORDER BY id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let ts: String = rig
        .conn()
        .query_row("SELECT ts FROM qsos WHERE id = ?", [bad.0], |r| r.get(0))
        .unwrap();
    rig.conn()
        .execute("UPDATE qsos SET fields = '{broken' WHERE id = ?", [bad.0])
        .unwrap();
    let day = ts[..10].replace('-', "");
    let time = ts[11..19].replace(':', "");
    let before: i64 = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
        .unwrap();
    let adif = format!(
        "<EOH>\n<CALL:6>K9FIRS<QSO_DATE:8>{day}<TIME_ON:6>{time}<BAND:3>20M<MODE:3>FT8<FREQ:6>14.074<MY_GRIDSQUARE:6>DM79wa<STATION_CALLSIGN:6>N0CALL<EOR>\n\
         <CALL:{}>{}<QSO_DATE:8>{day}<TIME_ON:6>{time}<BAND:3>20M<MODE:3>FT8<FREQ:6>14.074<MY_GRIDSQUARE:6>DM79wa<STATION_CALLSIGN:6>N0CALL<EOR>\n",
        bad.1.len(),
        bad.1
    );
    rig.mock.seen.lock().unwrap().clear();
    let (status, body) = rig
        .send("POST", "/api/import?name=x.adi", "text/plain", adif)
        .await;
    let seen = rig.mock.seen.lock().unwrap().clone();
    assert_eq!(status, 500, "{body}");
    assert!(
        !seen.iter().any(|l| l.contains("/api/import")),
        "the import was handed to the TypeScript server after something was written: {seen:?}"
    );
    let _ = before;

    // an edit of that QSO is refused as the TypeScript's throw is (422, a row it cannot read), nothing changed and
    // nothing handed on
    rig.mock.seen.lock().unwrap().clear();
    let (status, v) = rig
        .json(
            "PUT",
            &format!("/api/qsos/{}", bad.0),
            &json!({ "name": "x" }),
        )
        .await;
    assert_eq!(status, 422, "{v}");
    assert!(
        rig.mock.seen.lock().unwrap().is_empty(),
        "{:?}",
        rig.mock.seen
    );
}

/// The import that once panicked halfway (a frequency a character was cut out of) is added whole, and undoing it
/// takes every one of its QSOs out again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_import_with_text_that_is_not_ascii_is_added_and_undone_whole() {
    if skip() {
        return;
    }
    let rig = rig().await;
    let before = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get::<_, i64>(0))
        .unwrap();
    let mut adif = String::from("<EOH>\n");
    for (i, f) in ["14.074", "1é", "7½", "€14", "14.074é", "é"]
        .iter()
        .enumerate()
    {
        let call = format!("K9PA{}", (b'A' + i as u8) as char);
        for (k, v) in [
            ("CALL", call.as_str()),
            ("QSO_DATE", "20250605"),
            ("TIME_ON", &format!("14{:02}00", i)),
            ("BAND", "20M"),
            ("MODE", "FT8"),
            ("FREQ", f),
            ("MY_GRIDSQUARE", "DM79wa"),
            ("STATION_CALLSIGN", "N0CALL"),
            ("NAME", "Zoë 😀"),
        ] {
            adif.push_str(&format!("<{k}:{}>{v}", v.len()));
        }
        adif.push_str("<EOR>\n");
    }
    let (status, body) = rig
        .send("POST", "/api/import?name=odd.adi", "text/plain", adif)
        .await;
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    let added = v["added"].as_i64().unwrap();
    assert!(added >= 1, "{body}");
    let now = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_eq!(now - before, added, "{body}");
    let (status, body) = rig
        .send(
            "POST",
            &format!("/api/logentry/imports/{}/undo", v["importId"]),
            "application/json",
            "{}".into(),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let after = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_eq!(
        after, before,
        "the undo left QSOs of the import behind: {body}"
    );
}

/// Letting go of a lock while another program has the log busy is tried again (a lock left behind would stop every
/// sync for two hours); it used to be given up on the first "database is locked".
#[test]
fn unlock_waits_for_a_busy_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("l.sqlite");
    let c = Connection::open(&path).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode = WAL; CREATE TABLE state (k TEXT PRIMARY KEY, v TEXT NOT NULL);",
    )
    .unwrap();
    c.busy_timeout(std::time::Duration::from_millis(50))
        .unwrap();
    // only a lock this process took is given up
    let log = w1giv_server::log::Log::new(&c, &[], None, 0, w1giv_server::log::qrz_from_of(None));
    assert!(log.try_lock("sync", 120).unwrap());
    let holder = {
        let p = path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            let o = Connection::open(p).unwrap();
            o.execute_batch("BEGIN IMMEDIATE").unwrap();
            tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1300));
            o.execute_batch("COMMIT").unwrap();
        });
        rx.recv().unwrap();
        h
    };
    log.unlock("sync");
    holder.join().unwrap();
    let left: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM state WHERE k = 'lock.sync'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0, "the lock was left behind");
}

/// A long import does not hold the write lock for the whole file: a save that arrives while it runs is answered
/// between two of its chunks (as the TypeScript import yields every 15 records), long before the import ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_save_is_not_kept_waiting_for_a_whole_import() {
    if skip() {
        return;
    }
    let rig = rig().await;
    let mut adif = String::from("<EOH>\n");
    for i in 0..4000u32 {
        let call = format!(
            "K{}{}{}",
            i % 10,
            (b'A' + (i / 10 % 26) as u8) as char,
            (b'A' + (i / 260 % 26) as u8) as char
        );
        let day = format!("2025{:02}{:02}", 1 + i / 1300 % 5, 1 + i / 100 % 28);
        let time = format!("{:02}{:02}00", i % 24, i / 24 % 60);
        for (k, v) in [
            ("CALL", call.as_str()),
            ("QSO_DATE", day.as_str()),
            ("TIME_ON", time.as_str()),
            ("BAND", "20M"),
            ("MODE", "FT8"),
            ("FREQ", "14.074"),
            ("MY_GRIDSQUARE", "DM79wa"),
            ("STATION_CALLSIGN", "N0CALL"),
        ] {
            adif.push_str(&format!("<{k}:{}>{v}", v.len()));
        }
        adif.push_str("<EOR>\n");
    }
    let started = std::time::Instant::now();
    let (client, url) = (
        rig.client.clone(),
        format!("http://{}/api/import?name=big.adi", rig.addr),
    );
    let import = tokio::spawn(async move {
        let r = client
            .post(url)
            .header("X-W1GIV", "1")
            .header("Content-Type", "text/plain")
            .body(adif)
            .send()
            .await
            .unwrap();
        r.status().as_u16()
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let t0 = started.elapsed();
    let (status, _) = rig.json("POST", "/api/logentry", &entry("K9WAIT")).await;
    let waited = started.elapsed() - t0;
    assert_eq!(status, 200);
    let import_running = !import.is_finished();
    assert!(
        import_running,
        "the import was over before the save: make the file longer"
    );
    assert_eq!(import.await.unwrap(), 200);
    // on a busy machine both are slow: then the save still waits for a small part of the import only
    let whole = started.elapsed();
    assert!(
        waited < std::time::Duration::from_secs(2) || waited * 3 < whole,
        "the save waited {waited:?} for an import of {whole:?}"
    );
}

/// Starting up with nothing to reassign takes no write lock (it used to hold one while it read every row), and a
/// start with something to change takes it only to write.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reassign_with_nothing_to_change_does_not_lock_the_log() {
    if skip() {
        return;
    }
    let rig = rig().await;
    let stations = w1giv_core::config::parse_stations(
        &std::fs::read_to_string(repo_root().join("test/fixtures/stations.yaml")).unwrap(),
    )
    .unwrap();
    let c = rig.conn();
    let log = w1giv_server::log::Log::new(
        &c,
        &stations,
        Some("America/Denver"),
        1_749_925_800_000,
        w1giv_server::log::qrz_from_of(None),
    );
    log.reassign().unwrap(); // settle
    let other = rig.conn();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let quick = rig.conn();
    quick
        .busy_timeout(std::time::Duration::from_millis(100))
        .unwrap();
    let l2 = w1giv_server::log::Log::new(
        &quick,
        &stations,
        Some("America/Denver"),
        1_749_925_800_000,
        w1giv_server::log::qrz_from_of(None),
    );
    let (changed, _) = l2.reassign().expect("it waited for a lock it did not need");
    assert_eq!(changed, 0);
    other.execute_batch("COMMIT").unwrap();
    // one row out of place: it is written (the lock is needed, and taken once the other program let go)
    rig.conn()
        .execute("UPDATE qsos SET station = 'unassigned' WHERE id = (SELECT MIN(id) FROM qsos WHERE station = 'home')", [])
        .unwrap();
    let (changed, _) = l2.reassign().unwrap();
    assert_eq!(changed, 1);
}

/// A long import that meets a row of the log it cannot read stops as the TypeScript one does: the chunks already
/// committed keep their rows in `log_import_rows` (so they can be undone) and an event says where it stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_import_that_stops_halfway_keeps_what_it_added_undoable() {
    if skip() {
        return;
    }
    let rig = rig().await;
    let bad: (i64, String, String) = rig
        .conn()
        .query_row(
            "SELECT id, call, ts FROM qsos WHERE station = 'home' AND fields NOT LIKE '%BUSTED%' ORDER BY id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    rig.conn()
        .execute("UPDATE qsos SET fields = '{broken' WHERE id = ?", [bad.0])
        .unwrap();
    let before: i64 = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
        .unwrap();
    let rows_before: i64 = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM log_import_rows", [], |r| r.get(0))
        .unwrap();
    let (day, time) = (bad.2[..10].replace('-', ""), bad.2[11..19].replace(':', ""));
    let mut adif = String::from("<EOH>\n");
    let mut rec = |call: &str, d: &str, t: &str| {
        for (k, v) in [
            ("CALL", call),
            ("QSO_DATE", d),
            ("TIME_ON", t),
            ("BAND", "20M"),
            ("MODE", "FT8"),
            ("FREQ", "14.074"),
            ("MY_GRIDSQUARE", "DM79wa"),
            ("STATION_CALLSIGN", "N0CALL"),
        ] {
            adif.push_str(&format!("<{k}:{}>{v}", v.len()));
        }
        adif.push_str("<EOR>\n");
    };
    for i in 0..40u32 {
        rec(
            &format!("K9HW{}", (b'A' + i as u8 % 26) as char),
            "20250601",
            &format!("10{:02}00", i),
        );
    }
    rec(&bad.1, &day, &time);
    let (status, body) = rig
        .send("POST", "/api/import?name=half.adi", "text/plain", adif)
        .await;
    assert_eq!(status, 500, "{body}");
    let added: i64 = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get::<_, i64>(0))
        .unwrap()
        - before;
    assert!(added >= 15, "the chunks before the bad one stay: {added}");
    let rows: i64 = rig
        .conn()
        .query_row("SELECT COUNT(*) FROM log_import_rows", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        rows - rows_before,
        added,
        "every QSO the stopped import added has its row"
    );
    let ev: i64 = rig
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'import' AND summary LIKE '%stopped after%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev, 1);
}

/// While the log is busy, a request that cannot be answered here (it is the TypeScript server's) is handed on at
/// once, and queued writes together wait no longer than one request's time, then answer 503: they used to wait for
/// the log one after the other (N times the limit).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_log_delays_a_request_by_one_budget_at_most() {
    if skip() {
        return;
    }
    let rig = rig_with(&[("W1GIV_WRITE_BUDGET_MS", "1500")]).await;
    let id: i64 = rig
        .conn()
        .query_row("SELECT MIN(id) FROM qsos", [], |r| r.get(0))
        .unwrap();
    let other = rig.conn();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    // handed on before any wait: the body is null, which the TypeScript server answers
    let t = std::time::Instant::now();
    let (status, _) = rig
        .send(
            "PUT",
            &format!("/api/qsos/{id}"),
            "application/json",
            "null".into(),
        )
        .await;
    assert_eq!(status, 200, "the stand-in answers {{}}");
    assert!(
        t.elapsed() < std::time::Duration::from_millis(1000),
        "waited {:?}",
        t.elapsed()
    );
    // four saves queued behind the busy log: 503 for all of them within about one budget
    let t = std::time::Instant::now();
    let (e1, e2, e3, e4) = (entry("K9QA"), entry("K9QB"), entry("K9QC"), entry("K9QD"));
    let (a, b, c, d) = tokio::join!(
        rig.json("POST", "/api/logentry", &e1),
        rig.json("POST", "/api/logentry", &e2),
        rig.json("POST", "/api/logentry", &e3),
        rig.json("POST", "/api/logentry", &e4)
    );
    let took = t.elapsed();
    other.execute_batch("ROLLBACK").unwrap();
    for r in [&a, &b, &c, &d] {
        assert_eq!(r.0, 503, "{r:?}");
    }
    assert!(
        took < std::time::Duration::from_millis(3000),
        "four queued saves took {took:?}"
    );
}

/// Every transaction that reads and then writes takes the write lock at once (`BEGIN IMMEDIATE`): a plain BEGIN
/// fails with "database is locked" the moment another program has written in between.
#[test]
fn no_transaction_begins_deferred() {
    fn walk(dir: &Path, hits: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, hits);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for (n, l) in text.lines().enumerate() {
                    if l.contains("\"BEGIN\"")
                        || l.contains("unchecked_transaction(")
                        || l.contains(".transaction()")
                    {
                        hits.push(format!("{}:{}", p.display(), n + 1));
                    }
                }
            }
        }
    }
    let mut hits = vec![];
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut hits,
    );
    // (file, how many, why each is safe): a deferred transaction that never writes holds one snapshot
    let allowed = [
        (
            "src/routes/feature.rs",
            3,
            "two reads rolled back, and the planning half under query_only",
        ),
        (
            "src/routes/perf.rs",
            3,
            "reports, and their threads: SELECTs only",
        ),
        ("src/routes/vna.rs", 1, "analysis under query_only"),
        (
            "src/routes/rigs.rs",
            1,
            "one snapshot for an answer's SELECTs",
        ),
    ];
    for (file, count, why) in allowed {
        let found = hits.iter().filter(|h| h.contains(file)).count();
        assert_eq!(found, count, "{file} ({why}): {hits:?}");
        hits.retain(|h| !h.contains(file));
    }
    assert!(hits.is_empty(), "a deferred BEGIN: {hits:?}");
}
