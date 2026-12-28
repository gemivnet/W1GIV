//! The log services in Rust when their lock is taken over in the middle of a run: every request that changes something
//! is checked, nothing is marked that was not sent, and the next run does the rest once. The far side is the fake the
//! TypeScript tests use (`support/lock-services.ts`); every name, key and token is invented.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

const BOOKS: &str = "home=invented-qrz-key-0001,alt=invented-qrz-key-0002"; // gitleaks:allow (invented)

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn tsx(args: &[&str]) -> Command {
    let mut c = Command::new(root().join("node_modules/.bin/tsx"));
    c.arg(root().join("rust/crates/server/tests/support/lock-services.ts"))
        .args(args)
        .env("QRZ_FROM", "2025-01-01");
    c
}

fn run(args: &[&str]) -> String {
    let out = tsx(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        // its own group: tsx runs the script in a child of its own
        // SAFETY: the group of a child this test started and has not waited for
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// The fake far side and its address. It also answers the server's question which units are Rust's.
fn fake() -> (Proc, String) {
    use std::os::unix::process::CommandExt;
    let mut child = tsx(&["serve"])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = serde_json::from_str::<Value>(&line).unwrap()["port"]
        .as_u64()
        .unwrap();
    (Proc(child), format!("http://127.0.0.1:{port}"))
}

/// The server in front, on its own copy of the seeded log.
async fn program(dir: &Path, far: &str) -> (Proc, String) {
    use std::os::unix::process::CommandExt;
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut env = vec![
        ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
        (
            "W1GIV_INTERNAL_TOKEN",
            "invented-internal-token-0001".into(),
        ),
        ("W1GIV_RUST_OWNS", "services,sync".into()),
        ("W1GIV_RUST_SCHEDULE", "off".into()),
        ("W1GIV_TS_URL", far.to_string()),
        ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
        ("W1GIV_SERVICE_GAP_MS", "0".into()),
        ("W1GIV_START_KICK_MS", "86400000".into()),
        ("W1GIV_QRZ_LIVE", "0".into()),
        ("W1GIV_CLUBLOG_LIVE", "0".into()),
        ("QRZ_LOGBOOKS", BOOKS.into()),
        ("QRZ_FROM", "2025-01-01".into()),
        ("CLUBLOG_TOKEN", "invented-clublog-token-0001".into()), // gitleaks:allow (invented)
        ("HAMQTH_API_KEY", "invented-hamqth-key-0001".into()),   // gitleaks:allow (invented)
        ("WRL_API_KEY", "invented-wrl-key-0001".into()),         // gitleaks:allow (invented)
        ("QRZ_LOGBOOK_URL", format!("{far}/qrz/api")),
        ("CLUBLOG_API_URL", format!("{far}/clublog/v1")),
        ("HAMQTH_API_URL", format!("{far}/hamqth/v2")),
        ("WRL_API_URL", format!("{far}/wrl")),
        ("HOST", "127.0.0.1".into()),
        ("PORT", port.to_string()),
    ];
    env.sort();
    let child = Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .envs(env)
        .current_dir(dir)
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // A loaded CI runner can take longer than 10 s to start a debug server: wait up to 60 s, and say so if it never listens.
    let mut up = false;
    for _ in 0..1200 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(up, "the server never listened on port {port}");
    (Proc(child), format!("http://127.0.0.1:{port}"))
}

async fn sync(server: &str, service: &str) -> Value {
    let r = reqwest::Client::new()
        .post(format!("{server}/api/{service}/sync"))
        .header("X-W1GIV", "1")
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let v: Value = r.json().await.unwrap();
    assert_eq!(status, 200, "{service}: {v}");
    v
}

/// What a run says stopped it, if anything (QRZ says it for each book).
fn error(v: &Value) -> String {
    let books = v["books"].as_array().cloned().unwrap_or_default();
    std::iter::once(v)
        .chain(books.iter())
        .filter_map(|b| b["error"].as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

struct Seeded {
    dir: tempfile::TempDir,
    store: Value,
}

fn seeded(scenario: &str) -> Seeded {
    let dir = tempfile::tempdir().unwrap();
    run(&["seed", scenario, dir.path().to_str().unwrap()]);
    let store =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("fake.json")).unwrap())
            .unwrap();
    Seeded { dir, store }
}

impl Seeded {
    fn copy(&self) -> tempfile::TempDir {
        let to = tempfile::tempdir().unwrap();
        for f in ["w1giv.sqlite", "stations.yaml"] {
            std::fs::copy(self.dir.path().join(f), to.path().join(f)).unwrap();
        }
        to
    }
}

async fn reset(far: &str, what: Value) {
    let r = reqwest::Client::new()
        .post(format!("{far}/__reset"))
        .body(what.to_string())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
}

/// The changes asked of the far side since the last reset: how many requests, their lines, and what it holds now.
async fn asked(far: &str) -> (u64, Vec<String>, Value) {
    let v: Value = reqwest::get(format!("{far}/__atoms"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let atoms = v["atoms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    (v["changes"].as_u64().unwrap(), atoms, v["store"].clone())
}

/// An abandoned import there (no file came) does nothing, so one may be asked for again.
fn counted(mut atoms: Vec<String>) -> Vec<String> {
    atoms.retain(|a| !a.starts_with("POST /imports "));
    atoms.sort();
    atoms
}

fn db(dir: &Path) -> Connection {
    let c = Connection::open(dir.join("w1giv.sqlite")).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

fn marks(dir: &Path) -> String {
    run(&["marks", dir.join("w1giv.sqlite").to_str().unwrap()])
}

fn their_row() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let now = w1giv_core::log::iso_from_ms(now);
    json!({ "at": now, "pid": 1, "host": "another-container", "id": "theirs", "beat": now })
        .to_string()
}

async fn taken_over_anywhere(scenario: &str) {
    let service = scenario.split('-').next().unwrap();
    let s = seeded(scenario);
    let (_far, far) = fake();

    let dir = s.copy();
    reset(&far, json!({ "service": service, "store": s.store })).await;
    let (server, url) = program(dir.path(), &far).await;
    let full = sync(&url, service).await;
    assert_eq!(error(&full), "", "{full}");
    let (n, all, _) = asked(&far).await;
    assert!(n >= 1, "the run changes something");
    drop(server);
    let after = marks(dir.path());

    for k in 0..n {
        let dir = s.copy();
        let file = dir.path().join("w1giv.sqlite");
        let row = their_row();
        let mut what = json!({ "service": service, "store": s.store });
        // k = 0: taken the moment it is taken, before the first request; else as request k arrives
        if k == 0 {
            db(dir.path())
                .execute_batch(&format!(
                    "CREATE TRIGGER steal AFTER INSERT ON state WHEN NEW.k = 'lock.{service}' BEGIN UPDATE state SET v = '{row}' WHERE k = NEW.k; END"
                ))
                .unwrap();
        } else {
            what["steal"] = json!({ "at": k, "db": file, "row": row });
        }
        reset(&far, what).await;
        let (_server, url) = program(dir.path(), &far).await;
        let r = sync(&url, service).await;
        let (made, before, store) = asked(&far).await;
        assert_eq!(made, k, "{scenario}: taken over at request {k} of {n}: {r}");
        assert!(
            error(&r).contains("lost its lock"),
            "{scenario} at {k}: {r}"
        );
        let lock: String = db(dir.path())
            .query_row(
                "SELECT v FROM state WHERE k = ?",
                [format!("lock.{service}")],
                |r| r.get(0),
            )
            .unwrap();
        assert!(lock.contains("theirs"), "their lock stays: {lock}");
        db(dir.path())
            .execute_batch(&format!(
                "DROP TRIGGER IF EXISTS steal; DELETE FROM state WHERE k = 'lock.{service}'"
            ))
            .unwrap();
        reset(&far, json!({ "service": service, "store": store })).await;
        let next = sync(&url, service).await;
        assert_eq!(error(&next), "", "{next}");
        let (_, rest, _) = asked(&far).await;
        // all of it, and nothing twice: a QSO marked without being sent would be missing, one sent and not marked doubled
        assert_eq!(
            counted([before, rest].concat()),
            counted(all.clone()),
            "{scenario}: after {k} of {n}"
        );
        if scenario != "wrl-file" {
            assert_eq!(
                marks(dir.path()),
                after,
                "{scenario}: marks after {k} of {n}"
            );
        }
    }
}

macro_rules! taken_over {
    ($($name:ident: $scenario:literal),*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        async fn $name() {
            taken_over_anywhere($scenario).await;
        }
    )*};
}

taken_over!(
    qrz_taken_over: "qrz",
    clublog_taken_over: "clublog",
    hamqth_taken_over: "hamqth",
    hamqth_whole_taken_over: "hamqth-whole",
    wrl_taken_over: "wrl",
    wrl_file_taken_over: "wrl-file"
);

/// An ordinary run, then one more: everything was marked, so the second has nothing to change. The first run's lines.
async fn settles(
    scenario: &str,
    quirk: &str,
    change: impl Fn(&Connection, &mut Value),
) -> Vec<String> {
    let service = scenario.split('-').next().unwrap();
    let s = seeded(scenario);
    let (_far, far) = fake();
    let dir = s.copy();
    let mut store = s.store.clone();
    change(&db(dir.path()), &mut store);
    reset(
        &far,
        json!({ "service": service, "store": store, "quirk": quirk }),
    )
    .await;
    let (_server, url) = program(dir.path(), &far).await;
    let r = sync(&url, service).await;
    assert_eq!(error(&r), "", "{r}");
    let (_, first, store) = asked(&far).await;
    reset(&far, json!({ "service": service, "store": store })).await;
    let again = sync(&url, service).await;
    assert_eq!(error(&again), "", "{again}");
    let (_, rest, _) = asked(&far).await;
    assert_eq!(rest, Vec::<String>::new(), "nothing left to send");
    first
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_handled_in_two_steps_is_still_marked() {
    let a = settles("hamqth", "hamqth-put-409", |_, _| {}).await;
    assert!(
        a.iter().filter(|x| x.starts_with("DELETE")).count() > 2,
        "{a:?}"
    );
    let b = settles("hamqth", "hamqth-put-404", |_, _| {}).await;
    assert_eq!(
        b.iter().filter(|x| x.starts_with("PUT")).count(),
        4,
        "{b:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_qso_moved_to_another_logbook_is_marked_again() {
    let sent = settles("wrl", "", |c, _| {
        c.execute_batch("UPDATE qsos SET station = 'alt' WHERE id = (SELECT MAX(id) FROM qsos WHERE station = 'home' AND id <= 6)")
            .unwrap();
    })
    .await;
    assert!(
        sent.iter().any(|x| x.starts_with("DELETE /contacts/")),
        "{sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_deleted_and_inserted_again_are_marked() {
    let sent = settles("wrl", "", |_, store| {
        store["books"] = json!([]);
        store["contacts"] = json!([]);
    })
    .await;
    assert!(
        sent.iter()
            .filter(|x| x.starts_with("POST /contacts "))
            .count()
            >= 6,
        "{sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_qso_sent_again_that_keeps_its_id_is_marked() {
    settles("clublog", "clublog-same-id", |_, _| {}).await;
}
