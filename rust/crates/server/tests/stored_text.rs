//! Stored JSON holding half a surrogate pair (a text cut through an emoji), which `JSON.parse` reads and serde refuses:
//! every place this server reads stored JSON, against what the TypeScript server answers for the same log. No place may
//! read it as nothing.
//!
//! Where an answer carries the half itself, JavaScript writes `\ud83c` and this server U+FFFD: the two are compared as
//! the text a page would show (`js_text`).
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use regex::Regex;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use w1giv_server::db::{js_text, js_value};
use w1giv_server::{Options, serve};

const STATIONS: &str = "callsign: N0CALL
stations:
  - id: home
    name: Home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: CO
  - id: rover
    name: Rover
    kind: mobile
    grid: DM79wb
    dxcc: 291
    state: CO
";

const SETTINGS: &str = r#"{"values":{"W1GIV_LICENSE_CLASS":"technician","CLUBLOG_TOKEN":"invented-token","HAMQTH_API_KEY":"invented","WRL_API_KEY":"invented","KUMA_PUSH_URL":"x\ud83c"},"secrets":{}}"#;

const CUT: &str = r"x\ud83c";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

struct Ts {
    child: Child,
    port: u16,
}

impl Drop for Ts {
    fn drop(&mut self) {
        // the group this test started, and nothing else
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

fn start(dir: &Path, mode: &str, stations: &Path, now: &str) -> Ts {
    use std::os::unix::process::CommandExt;
    let root = repo_root();
    let mut child = Command::new(root.join("node_modules/.bin/tsx"))
        .arg(root.join("rust/crates/server/tests/support/stored-serve.ts"))
        .arg(dir)
        .arg(mode)
        .current_dir(&root)
        .env("W1GIV_STATIONS", stations)
        .env("W1GIV_FAKE_NOW", now)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start tsx: run `yarn install`, or set W1GIV_SKIP_CONTRACT=1");
    let mut out = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while out.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
        line.push(b[0]);
    }
    let v: Value = serde_json::from_slice(&line)
        .unwrap_or_else(|e| panic!("{mode}: {:?}: {e}", String::from_utf8_lossy(&line)));
    Ts {
        child,
        port: v["port"].as_u64().unwrap() as u16,
    }
}

struct Pair {
    _servers: (Ts, Ts),
    work: tempfile::TempDir,
    ts_port: u16,
    rust_port: u16,
    /// The TypeScript server's log, and this server's.
    a: Connection,
    b: Connection,
    seen: usize,
    client: reqwest::Client,
}

async fn pair() -> Pair {
    let work = tempfile::tempdir().unwrap();
    let stations = work.path().join("stations.yaml");
    std::fs::write(&stations, STATIONS).unwrap();
    let seed = work.path().join("seed");
    let mut s = start(&seed, "seed", &stations, "");
    assert!(s.child.wait().unwrap().success(), "seeding failed");
    let (da, db) = (work.path().join("a"), work.path().join("b"));
    for d in [&da, &db] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::copy(seed.join("w1giv.sqlite"), d.join("w1giv.sqlite")).unwrap();
        std::fs::write(d.join("settings.json"), SETTINGS).unwrap();
    }
    // One frozen clock for both servers: a request answered a second apart would log a different TIME_ON.
    let now = w1giv_core::log::iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
    );
    let a = start(&da, "serve", &stations, &now);
    let c = start(&db, "serve", &stations, &now);
    let env: HashMap<String, String> = [
        ("W1GIV_FAKE_NOW", now.as_str()),
        ("W1GIV_DATA", db.to_str().unwrap()),
        ("W1GIV_STATIONS", stations.to_str().unwrap()),
        ("TZ", "America/Denver"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let (addr, _task) = serve(
        &Options {
            env,
            ts_url: format!("http://127.0.0.1:{}", c.port),
            app_root: repo_root(),
        },
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    Pair {
        ts_port: a.port,
        rust_port: addr.port(),
        a: Connection::open(da.join("w1giv.sqlite")).unwrap(),
        b: Connection::open(db.join("w1giv.sqlite")).unwrap(),
        _servers: (a, c),
        work,
        seen: 0,
        client: reqwest::Client::new(),
    }
}

/// An answer or a stored text as a page would show it, with the moments it was made at blanked.
fn shown(text: &str) -> Value {
    let stamps = Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z").unwrap();
    let read = js_text(text);
    let t = stamps.replace_all(&read, "T");
    serde_json::from_str(&t).unwrap_or_else(|_| Value::String(t.into()))
}

impl Pair {
    fn on_both(&self, sql: &str, args: &[&str]) {
        for c in [&self.a, &self.b] {
            c.execute(sql, rusqlite::params_from_iter(args)).unwrap();
        }
    }

    async fn ask(
        &self,
        port: u16,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> (u16, String) {
        let mut r = self.client.request(
            method.parse().unwrap(),
            format!("http://127.0.0.1:{port}{path}"),
        );
        if method != "GET" {
            r = r
                .header("content-type", "application/json")
                .header("x-w1giv", "1")
                .body(body.map(Value::to_string).unwrap_or_default());
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    /// The same request to both; `handed_back`: whether this server is to leave it to TypeScript. The answer.
    async fn same(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        handed_back: bool,
    ) -> Value {
        let ts = self.ask(self.ts_port, method, path, body).await;
        let rs = self.ask(self.rust_port, method, path, body).await;
        let requests =
            std::fs::read_to_string(self.work.path().join("b/requests.log")).unwrap_or_default();
        let forwarded = requests.lines().count() > self.seen;
        self.seen = requests.lines().count();
        assert_eq!(
            (ts.0, shown(&ts.1)),
            (rs.0, shown(&rs.1)),
            "{method} {path}"
        );
        assert_eq!(forwarded, handed_back, "{method} {path}: handed back");
        shown(&rs.1)
    }

    fn column(c: &Connection, sql: &str) -> Vec<Value> {
        let mut q = c.prepare(sql).unwrap();
        q.query_map([], |r| r.get::<_, Option<String>>(0))
            .unwrap()
            .map(|v| v.unwrap().map_or(Value::Null, |t| shown(&t)))
            .collect()
    }

    fn same_column(&self, sql: &str) -> Vec<Value> {
        let (a, b) = (Self::column(&self.a, sql), Self::column(&self.b, sql));
        assert_eq!(a, b, "{sql}");
        b
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_reader_of_stored_json_reads_half_an_emoji() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the stored text contract did NOT run");
        return;
    }
    let mut p = pair().await;

    // settings.rs: one cut emoji in the file hides no setting
    let club = p.same("GET", "/api/clublog", None, false).await;
    assert_eq!(club["linked"], true);

    // records.rs parse_obj, db.rs full_fields: what each service holds is still what it was sent
    let one = p.same("GET", "/api/qsos/2", None, false).await.to_string();
    assert!(one.contains("\"status\":\"uploaded\""), "{one}");
    assert!(!one.contains("\"status\":\"changed\""), "{one}");
    p.same("GET", "/api/qsos", None, false).await;
    p.same("GET", "/api/clublog", None, false).await;
    p.same("GET", "/api/hamqth", None, false).await;
    p.same("GET", "/api/wrl", None, false).await;

    // db.rs is_busted
    let fields: String =
        p.a.query_row("SELECT fields FROM qsos WHERE id = 5", [], |r| r.get(0))
            .unwrap();
    let busted = fields.replacen('{', r#"{"APP_W1GIV_BUSTED":"Y","#, 1);
    p.on_both("UPDATE qsos SET fields = ? WHERE id = 5", &[&busted]);
    let five = p.same("GET", "/api/qsos/5", None, false).await;
    assert!(five.to_string().contains("busted"), "{five}");

    // services.rs lock check
    let at = w1giv_core::log::iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
    );
    let lock = format!(r#"{{"at":"{at}","host":"{CUT}"}}"#);
    for name in ["wrl", "clublog"] {
        p.on_both(
            "INSERT OR REPLACE INTO state (k, v) VALUES (?, ?)",
            &[&format!("lock.{name}"), &lock],
        );
        let s = p.same("GET", &format!("/api/{name}"), None, false).await;
        assert_eq!(s["running"], true, "{name}");
    }
    p.on_both("DELETE FROM state WHERE k LIKE 'lock.%'", &[]);

    // part97.rs blocks
    let s = p.same("GET", "/api/part97/section/97.1", None, false).await;
    assert!(s.to_string().contains("invented"), "{s}");

    // importer.rs: the counts by station and the kept result of an undo
    p.on_both(
        "UPDATE log_imports SET by_station = ? WHERE id = 1",
        &[r#"{"home":3,"x\ud83c":1}"#],
    );
    p.on_both(
        "UPDATE log_imports SET undone_at = '2025-06-01T00:00:00.000Z', result = ? WHERE id = 1",
        &[r#"{"remove":1,"kept":[{"call":"x\ud83c","reason":"card"}]}"#],
    );
    let list = p.same("GET", "/api/logentry/imports", None, false).await;
    let first = &list["imports"][1];
    assert_eq!(first["byStation"]["home"], 3, "{list}");
    assert_eq!(first["undo"]["remove"], 1, "{list}");

    // try_lock: an undo waits for a lock whose row holds a cut emoji
    p.on_both(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('lock.sync', ?)",
        &[&lock],
    );
    p.same("POST", "/api/logentry/imports/2/undo", None, false)
        .await;
    p.on_both("DELETE FROM state WHERE k = 'lock.sync'", &[]);
    // importer.rs: the only copy of a removed contact keeps its fields
    p.same("POST", "/api/logentry/imports/2/undo", None, false)
        .await;
    let removed = p.same_column("SELECT removed FROM log_imports WHERE id = 2");
    assert_eq!(removed[0][0]["fields"]["CALL"], "W1AAA", "{removed:?}");
    assert_eq!(
        removed[0][0]["fields"]["COMMENT"], "x\u{fffd}",
        "{removed:?}"
    );

    // the detail parse of a restore
    p.same("DELETE", "/api/qsos/2", None, false).await;
    let event: i64 =
        p.a.query_row(
            "SELECT MAX(id) FROM events WHERE kind = 'delete'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    for c in [&p.a, &p.b] {
        let d: String = c
            .query_row("SELECT detail FROM events WHERE id = ?", [event], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(js_value(&d).is_some());
        let d = d.replacen('{', r#"{"why":"x\ud83c","#, 1);
        c.execute(
            "UPDATE events SET detail = ? WHERE id = ?",
            rusqlite::params![d, event],
        )
        .unwrap();
    }
    p.same("POST", &format!("/api/qsos/restore/{event}"), None, false)
        .await;
    p.same_column("SELECT fields FROM qsos ORDER BY id");

    // basic.rs and entry.rs: a mobile station's last reported position
    let position = format!(r#"{{"grid":"DN70ab","state":"CO","county":"{CUT}","at":"{at}"}}"#);
    p.on_both(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('station.rover.position', ?)",
        &[&position],
    );
    let stations = p.same("GET", "/api/stations", None, true).await;
    assert_eq!(stations[1]["here"]["grid"], "DN70ab", "{stations}");
    let entry = json!({"profile": "rover", "call": "K9ZZ", "band": "20M", "mode": "SSB", "freq": "14.200", "rstSent": "59", "rstRcvd": "59", "when": "now"});
    let logged = p.same("POST", "/api/logentry", Some(&entry), false).await;
    let kept = p.same_column("SELECT fields FROM qsos WHERE call = 'K9ZZ'");
    assert_eq!(kept.len(), 1, "{logged}");
    assert_eq!(kept[0]["MY_GRIDSQUARE"], "DN70ab", "{kept:?}");
    assert_eq!(kept[0]["MY_CNTY"], "CO,x\u{fffd}", "{kept:?}");

    // awards.rs: the lookup cache
    p.on_both(
        "INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES ('K1ABC', 'qrz', '2026-01-02T03:04:05.000Z', 1, ?)",
        &[r#"{"fields":{"state":"CO","grid":"DM79","name":"x\ud83c"}}"#],
    );
    p.same("GET", "/api/awards", None, false).await;

    // services.rs parse_state: the last run of each service
    let summary = format!(r#"{{"at":"{at}","ok":false,"error":"{CUT}"}}"#);
    for name in ["qrz", "clublog", "hamqth", "wrl"] {
        p.on_both(
            "INSERT OR REPLACE INTO state (k, v) VALUES (?, ?)",
            &[&format!("{name}.last"), &summary],
        );
        let s = p.same("GET", &format!("/api/{name}"), None, true).await;
        assert_eq!(s["lastRun"]["ok"], false, "{name}: {s}");
    }
}

/// The readers no route of this server reaches without owning a unit: called as they are called.
#[tokio::test(flavor = "multi_thread")]
async fn locks_books_and_antennas() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let stations = work.path().join("stations.yaml");
    std::fs::write(&stations, STATIONS).unwrap();
    let mut s = start(work.path(), "seed", &stations, "");
    assert!(s.child.wait().unwrap().success(), "seeding failed");
    let c = Connection::open(work.path().join("w1giv.sqlite")).unwrap();
    let now = 1_750_000_000_000;
    let log = w1giv_server::log::Log {
        c: &c,
        stations: &[],
        tz: None,
        now_ms: now,
        qrz_from: "2024-01-01".into(),
    };
    let at = w1giv_core::log::iso_from_ms(now);

    // try_lock, as `tryLock` of src/db.ts: a cut emoji reads; unreadable text and `null` throw; no `at` is free
    let held = format!(r#"{{"at":"{at}","host":"{CUT}"}}"#);
    log.set_state("lock.qrz", &held).unwrap();
    assert!(!log.try_lock("qrz", 120).unwrap());
    for bad in ["{not json", "null", ""] {
        log.set_state("lock.qrz", bad).unwrap();
        if bad.is_empty() {
            assert!(log.try_lock("qrz", 120).unwrap(), "an empty row is free");
        } else {
            assert!(log.try_lock("qrz", 120).is_err(), "{bad}");
            assert_eq!(log.get_state("lock.qrz").as_deref(), Some(bad));
        }
    }
    log.set_state("lock.qrz", r#"{"pid":1}"#).unwrap();
    assert!(log.try_lock("qrz", 120).unwrap());

    // qrz_call: the book's call
    let home = w1giv_core::config::parse_stations(STATIONS).unwrap()[0].clone();
    log.set_state("qrz.home.book", r#"{"callsign":"K9ZZZ","owner":"x\ud83c"}"#)
        .unwrap();
    assert_eq!(log.qrz_call(&home), "K9ZZZ");

    // the bands of an antenna
    for (name, bands, status, sort) in [
        ("Wire", r#"["40m","x\ud83c"]"#, "up", 1),
        ("Vertical", r#"["2m","x\ud83c"]"#, "up", 2),
    ] {
        c.execute(
            "INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES (?, 'x', ?, ?, '', ?, ?, ?)",
            rusqlite::params![name, bands, status, sort, at, at],
        )
        .unwrap();
    }
    assert_eq!(
        w1giv_server::log::antenna_for_band(&c, "Wire", "2M").as_deref(),
        Some("Vertical")
    );

    // services/qrz.rs busy
    let env = [("W1GIV_DATA", work.path().to_str().unwrap())]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let app = w1giv_server::state::AppState::new(&Options {
        env,
        ts_url: "http://127.0.0.1:1".into(),
        app_root: repo_root(),
    });
    let svc = w1giv_server::services::common::Svc::new(&app, &c);
    let wall = w1giv_core::log::iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64,
    );
    log.set_state("lock.qrz", &format!(r#"{{"at":"{wall}","host":"{CUT}"}}"#))
        .unwrap();
    assert!(w1giv_server::services::qrz::busy(&svc, "qrz"));
}

/// Times are one value; everything else is compared byte for byte.
fn masked(t: &str) -> String {
    Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z")
        .unwrap()
        .replace_all(t, "T")
        .into_owned()
}

impl Pair {
    async fn raw(&self, port: u16, method: &str, path: &str, body: &str) -> (u16, Vec<u8>) {
        let mut r = self.client.request(
            method.parse().unwrap(),
            format!("http://127.0.0.1:{port}{path}"),
        );
        if method != "GET" {
            r = r
                .header("content-type", "application/json")
                .header("x-w1giv", "1")
                .body(body.to_string());
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.bytes().await.unwrap().to_vec())
    }

    /// The same request to both, the answers alike byte for byte (times aside), and answered here.
    async fn exact(&mut self, method: &str, path: &str, body: &str) -> String {
        let ts = self.raw(self.ts_port, method, path, body).await;
        let rs = self.raw(self.rust_port, method, path, body).await;
        let requests =
            std::fs::read_to_string(self.work.path().join("b/requests.log")).unwrap_or_default();
        let forwarded = requests.lines().count() > self.seen;
        self.seen = requests.lines().count();
        let text = |b: &[u8]| masked(std::str::from_utf8(b).expect("UTF-8"));
        assert_eq!(
            (ts.0, text(&ts.1)),
            (rs.0, text(&rs.1)),
            "{method} {path} {body}"
        );
        assert!(!forwarded, "{method} {path}: handed back");
        text(&rs.1)
    }

    /// The stored bytes of a column are the same in both logs.
    fn exact_column(&self, sql: &str) -> Vec<String> {
        let read = |c: &Connection| -> Vec<String> {
            let mut q = c.prepare(sql).unwrap();
            q.query_map([], |r| {
                Ok(match r.get_ref(0)? {
                    rusqlite::types::ValueRef::Text(t) => masked(
                        &String::from_utf8(t.to_vec()).unwrap_or_else(|_| format!("bytes {t:?}")),
                    ),
                    v => format!("{v:?}"),
                })
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
        };
        let (a, b) = (read(&self.a), read(&self.b));
        assert_eq!(a, b, "{sql}");
        b
    }
}

/// A QSO whose stored text holds half an emoji is shown, exported, changed, deleted and put back as TypeScript does it,
/// byte for byte, and no write is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_qso_with_half_an_emoji_is_read_changed_and_written_as_typescript_does() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the stored text contract did NOT run");
        return;
    }
    let mut p = pair().await;
    // halves in every free text a QSO holds, and in what the station filled in
    for id in [1, 2, 3] {
        let fields: String =
            p.a.query_row("SELECT fields FROM qsos WHERE id = ?", [id], |r| r.get(0))
                .unwrap();
        let more = r#"{"COMMENT":"c\ud83c","NAME":"N\udf89","QTH":"q\ud83c","NOTES":"n\ud83c","STATE":"s\ud83c","APP_W1GIV_X\ud83c":"k","RST_SENT":"5\ud83c","#;
        let fields = fields.replacen('{', more, 1);
        let fields = if id == 2 {
            // the seed's own halves are in this one already
            continue;
        } else {
            fields
        };
        p.on_both(
            "UPDATE qsos SET fields = ?, defaults = json_set(defaults, '$.ZZ', 'y') WHERE id = ?",
            &[&fields, &id.to_string()],
        );
    }
    for path in [
        "/api/qsos",
        "/api/qsos/1",
        "/api/qsos/2",
        "/api/qsos/4",
        "/api/qsos.adi",
        "/api/qsos.adi?internal=1",
    ] {
        let t = p.exact("GET", path, "").await;
        if path == "/api/qsos/1" {
            assert!(t.contains(r"c\ud83c"), "{t}");
        }
        if path == "/api/qsos.adi" {
            assert!(t.contains("c\u{fffd}"), "{t}");
        }
    }
    let q = "SELECT fields FROM qsos ORDER BY id";
    // a change that keeps the text, one that sends the half back (as a page that showed it does), one that brings one
    p.exact("PUT", "/api/qsos/1", r#"{"comment":"plain"}"#)
        .await;
    p.exact(
        "PUT",
        "/api/qsos/2",
        r#"{"notes":"n\ud83c","comment":"x\ud83c again"}"#,
    )
    .await;
    p.exact(
        "PUT",
        "/api/qsos/3",
        r#"{"name":"A\ud83c","band":"40M","freq":"7.2"}"#,
    )
    .await;
    let kept = p.exact_column(q);
    assert!(kept.iter().any(|f| f.contains(r"q\ud83c")), "{kept:?}");
    p.exact_column("SELECT defaults || '|' || call || band || mode || submode || IFNULL(freq,'') FROM qsos ORDER BY id");
    p.exact_column("SELECT hex(comment) FROM (SELECT summary AS comment FROM events ORDER BY id)");
    // deleted and put back
    p.exact("DELETE", "/api/qsos/1", "").await;
    let event: i64 =
        p.a.query_row(
            "SELECT MAX(id) FROM events WHERE kind = 'delete'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    p.exact("POST", &format!("/api/qsos/restore/{event}"), "")
        .await;
    p.exact_column(q);
    // new ones: by the API (ADIF bytes, so U+FFFD) and merged into a held one
    p.exact(
        "POST",
        "/api/qsos",
        r#"{"CALL":"K9ZZZ","QSO_DATE":"20250512","TIME_ON":"120000","BAND":"20M","MODE":"SSB","FREQ":"14.250","STATION_CALLSIGN":"N0CALL","COMMENT":"z\ud83c"}"#,
    )
    .await;
    p.exact(
        "POST",
        "/api/qsos",
        r#"{"CALL":"K1ABD","QSO_DATE":"20250510","TIME_ON":"110000","BAND":"20M","MODE":"SSB","STATION_CALLSIGN":"N0CALL","GRIDSQUARE":"FM18"}"#,
    )
    .await;
    p.exact_column(q);
    p.exact("GET", "/api/qsos.adi", "").await;
}
