//! The log services in Rust against the TypeScript ones, with fakes only (one fake HTTP server standing in for QRZ,
//! Club Log, HamQTH and World Radio League): the same requests in the same order with the same bodies and the headers
//! that matter (authorization, content type, user agent), the same rows afterwards and the same answers, in the error
//! cases too. Needs `tsx` and `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose. `W1GIV_SVC_ONLY=<name>` runs one
//! scenario and prints what each side asked and answered.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use w1giv_server::{Options, serve};

#[path = "support/harness.rs"]
mod harness;
use harness::*;

fn start_fake_svc(log: &Path, script: &Path) -> Proc {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new("node")
        .arg(support().join("fake-svc.mjs"))
        .arg(log)
        .arg(script)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start node");
    let v = first_line(&mut child);
    Proc {
        child,
        port: v["port"].as_u64().unwrap() as u16,
        db: PathBuf::new(),
    }
}

fn rule(when: &str, reply: &str) -> Value {
    json!({ "when": when, "reply": reply })
}

struct Sc {
    name: &'static str,
    env: Vec<(&'static str, String)>,
    sql: Vec<String>,
    /// Rules first, then the base ones of the services.
    rules: Vec<Value>,
    requests: Vec<(&'static str, String)>,
    /// Wait after the requests (a kick's timer).
    wait_ms: u64,
    /// Requests must reach the fake (a kick that is meant to run) before the run counts as settled.
    expect: bool,
    /// State keys that must exist before the run counts as settled (the nightly run's results).
    needs: Vec<&'static str>,
    /// This many more QSOs of the home profile, each with a call of its own.
    more: usize,
    /// Both servers run their own schedule: the nightly run at a minute from now.
    nightly: bool,
}

fn sc(name: &'static str, requests: &[(&'static str, &str)]) -> Sc {
    Sc {
        name,
        env: vec![],
        sql: vec![],
        rules: vec![],
        requests: requests.iter().map(|(m, p)| (*m, p.to_string())).collect(),
        wait_ms: 0,
        expect: false,
        needs: vec![],
        more: 0,
        nightly: false,
    }
}

// ── the base answers of the four services ────────────────────────────────────────────────────────────────────────

/// What the baseline log holds, for answers that name its QSOs.
struct Seen {
    /// (call, band, mode, date, time) of the first QSOs of the home profile from 2025-05-01 on.
    home: Vec<(String, String, String, String, String)>,
}

fn seen(db: &Path) -> Seen {
    let c = Connection::open(db).unwrap();
    let mut st = c
        .prepare("SELECT call, band, mode, ts FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts")
        .unwrap();
    let home = st
        .query_map([], |r| {
            let ts: String = r.get(3)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                ts[..10].replace('-', ""),
                ts[11..19].replace(':', ""),
            ))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    Seen { home }
}

fn adif_rec(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("<{k}:{}>{v}", v.len()))
        .collect::<Vec<_>>()
        .join(" ")
        + " <eor>"
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The QRZ FETCH answer naming some of the log's QSOs: by log id, by call and time, one the log lacks, one not confirmed.
fn qrz_confirmations(seen: &Seen) -> String {
    let q = |i: usize, id: &str, st: &str| {
        let (c, b, m, d, t) = &seen.home[i];
        adif_rec(&[
            ("CALL", c),
            ("BAND", b),
            ("MODE", m),
            ("QSO_DATE", d),
            ("TIME_ON", t),
            ("APP_QRZLOG_STATUS", st),
            ("APP_QRZLOG_LOGID", id),
            ("APP_QRZLOG_QSLDATE", "20250611"),
        ])
    };
    let adif = [
        // the first QSO uploaded gets log id 5000: matched by id even though the call is wrong
        adif_rec(&[
            ("CALL", "K9WRONG"),
            ("BAND", "20M"),
            ("MODE", "FT8"),
            ("QSO_DATE", "20250101"),
            ("TIME_ON", "010101"),
            ("APP_QRZLOG_STATUS", "C"),
            ("APP_QRZLOG_LOGID", "5000"),
            ("APP_QRZLOG_QSLDATE", "20250612"),
        ]),
        q(1, "9991", "C"),
        q(2, "9992", "N"),
        adif_rec(&[
            ("CALL", "K0NONE"),
            ("BAND", "40M"),
            ("MODE", "CW"),
            ("QSO_DATE", "20250202"),
            ("TIME_ON", "020202"),
            ("APP_QRZLOG_STATUS", "C"),
            ("APP_QRZLOG_LOGID", "9993"),
        ]),
    ]
    .join("\n");
    format!("RESULT=OK&COUNT=4&ADIF={}", escape(&adif))
}

fn base_rules(seen: &Seen) -> Vec<Value> {
    let confirmations = qrz_confirmations(seen);
    let mut r = vec![];
    // ── QRZ ──
    r.push(rule(
        "req.path === '/qrz/api' && req.form && req.form.ACTION === 'STATUS'",
        "return { body: 'RESULT=OK&CALLSIGN=n0call&COUNT=3&CONFIRMED=1&START_DATE=2025-01-01&END_DATE=2025-06-14' };",
    ));
    r.push(rule(
        "req.path === '/qrz/api' && req.form && req.form.ACTION === 'INSERT'",
        "const id = 5000 + n; return { body: 'RESULT=' + (req.form.OPTION === 'REPLACE' ? 'REPLACE' : 'OK') + '&LOGID=' + id };",
    ));
    r.push(rule(
        "req.path === '/qrz/api' && req.form && req.form.ACTION === 'DELETE'",
        "return { body: 'RESULT=OK&COUNT=1' };",
    ));
    r.push(rule(
        "req.path === '/qrz/api' && req.form && req.form.ACTION === 'FETCH'",
        &format!(
            "return {{ body: {} }};",
            serde_json::to_string(&confirmations).unwrap()
        ),
    ));
    // ── Club Log ──
    r.push(rule(
        "req.path === '/clublog/v1/qso/batch' && req.method === 'POST'",
        "const k = state.cl = (state.cl || 0); state.cl += req.json.qsos.length; return { json: { results: req.json.qsos.map((q, i) => ({ status: 'created', qsoid: 100000 + k + i })) } };",
    ));
    r.push(rule(
        "req.path === '/clublog/v1/qso/deletions' && req.method === 'POST'",
        "return { json: { deleted: req.json.qsoids.length } };",
    ));
    r.push(rule(
        "req.path.startsWith('/clublog/v1/logs/') && req.path.endsWith('/matches')",
        "return { json: { matches: [], next_cursor: null } };",
    ));
    // ── HamQTH ──
    r.push(rule(
        "req.path === '/hamqth/v2/verify'",
        "return { json: { log: false } };",
    ));
    r.push(rule(
        "req.path === '/hamqth/v2/login' && req.method === 'POST'",
        "return { json: { token: 'invented-session-token-' + n, expiresIn: 3600 } };",
    ));
    r.push(rule(
        "req.path === '/hamqth/v2/log/qso' && req.method === 'POST'",
        "return { json: { ok: true } };",
    ));
    r.push(rule(
        "req.path === '/hamqth/v2/log/qso' && req.method === 'PUT'",
        "return { json: { ok: true } };",
    ));
    r.push(rule(
        "req.path === '/hamqth/v2/log/qso' && req.method === 'DELETE'",
        "return { status: 204 };",
    ));
    r.push(rule(
        "req.path === '/hamqth/v2/log/uploads' && req.method === 'POST'",
        "return { json: { id: 77 } };",
    ));
    r.push(rule(
        "req.path === '/hamqth/v2/log/uploads/77'",
        "return { json: { status: n === 0 ? 'processing' : 'done', rejected: { total: 0, records: [] } } };",
    ));
    // ── World Radio League ──
    r.push(rule(
        "req.path === '/wrl/v1/logbooks' && req.method === 'GET'",
        "return { json: { data: [], meta: { nextCursor: null } } };",
    ));
    r.push(rule(
        "req.path === '/wrl/v1/logbooks' && req.method === 'POST'",
        "return { json: { data: { id: 'book-' + req.json.name.toLowerCase().replace(/[^a-z0-9]+/g, '-'), name: req.json.name, isLocked: false } } };",
    ));
    r.push(rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST'",
        "return { status: 201, json: { data: { id: 'c-' + (1000 + n) } } };",
    ));
    r.push(rule(
        "req.path.startsWith('/wrl/v1/contacts/') && req.method === 'PATCH'",
        "return { json: { data: { id: req.path.split('/').pop() } } };",
    ));
    r.push(rule(
        "req.path.startsWith('/wrl/v1/contacts/') && req.method === 'DELETE'",
        "return { json: { data: { deleted: true } } };",
    ));
    r
}

/// `n` copies of one QSO of the home profile, each with a call of its own.
fn more_qsos(c: &Connection, n: usize) {
    let cols: Vec<String> = c
        .prepare("SELECT name FROM pragma_table_info('qsos') WHERE name <> 'id'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    let list = cols.join(", ");
    let pick: Vec<String> = cols
        .iter()
        .map(|k| match k.as_str() {
            "call" => "'M' || n.i || 'AB'".to_string(),
            "fields" => "json_set(q.fields, '$.CALL', 'M' || n.i || 'AB')".to_string(),
            "lotw_status" => "'skip'".to_string(),
            other => format!("q.{other}"),
        })
        .collect();
    c.execute_batch(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) \
         INSERT INTO qsos ({list}) SELECT {} FROM (SELECT * FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts LIMIT 1) q, n",
        pick.join(", ")
    ))
    .unwrap();
}

// ── running a scenario on one side ───────────────────────────────────────────────────────────────────────────────

struct Run {
    answers: Vec<(u16, String)>,
    log: Vec<String>,
    db: PathBuf,
    _server: Option<Server>,
    _keep: Vec<Proc>,
}

async fn run_side(rust: bool, s: &Sc, baseline: &Path, work: &Path, rules: &[Value]) -> Run {
    let dir = work.join(s.name).join(if rust { "rust" } else { "ts" });
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("w1giv.sqlite");
    std::fs::copy(baseline, &db).unwrap();
    {
        let c = Connection::open(&db).unwrap();
        // the baseline's QSOs are from before QRZ_FROM: eight of them wait to go up
        c.execute_batch("UPDATE qsos SET qrz_status = 'new' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts LIMIT 8)").unwrap();
        if s.more > 0 {
            more_qsos(&c, s.more);
        }
        for q in &s.sql {
            c.execute_batch(q)
                .unwrap_or_else(|e| panic!("{}: {q}: {e}", s.name));
        }
    }
    let mut all = s.rules.clone();
    all.extend(rules.iter().cloned());
    std::fs::write(
        dir.join("svc-script.json"),
        json!({ "rules": all }).to_string(),
    )
    .unwrap();
    let log_file = dir.join("svc.log");
    let fake = start_fake_svc(&log_file, &dir.join("svc-script.json"));
    let base = format!("http://127.0.0.1:{}", fake.port);
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("QRZ_LOGBOOKS", "home=invented-qrz-key-0001".to_string()), // gitleaks:allow (invented)
        ("QRZ_FROM", "2025-05-01".to_string()),
        ("CLUBLOG_TOKEN", "invented-clublog-token-0001".to_string()), // gitleaks:allow (invented)
        ("HAMQTH_API_KEY", "invented-hamqth-key-0001".to_string()),   // gitleaks:allow (invented)
        ("WRL_API_KEY", "invented-wrl-key-0001".to_string()),         // gitleaks:allow (invented)
        ("QRZ_LOGBOOK_URL", format!("{base}/qrz/api")),
        ("CLUBLOG_API_URL", format!("{base}/clublog/v1")),
        ("HAMQTH_API_URL", format!("{base}/hamqth/v2")),
        ("WRL_API_URL", format!("{base}/wrl")),
        ("W1GIV_SERVICE_GAP_MS", "0".to_string()),
        ("W1GIV_KICK_DELAY_MS", "300".to_string()),
        // the harness TypeScript server is not started by its CLI, so it has no kick 60 s after its start: none here either
        ("W1GIV_START_KICK_MS", "86400000".to_string()),
        // no scenario may cross the 202 answer, whatever the load
        ("W1GIV_SERVICE_WAIT_MS", "600000".to_string()),
        ("W1GIV_SERVING", "1".to_string()),
        (
            "W1GIV_STATIONS",
            support()
                .join("sync-stations.yaml")
                .to_string_lossy()
                .into_owned(),
        ),
        ("LOTW_USERNAME", String::new()),
    ] {
        env.insert(k.into(), v);
    }
    for (k, v) in &s.env {
        env.insert((*k).into(), v.clone());
    }
    let mut target = 0i64;
    if s.nightly {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        target = ((now + 50_000) / 60_000 + 1) * 60_000;
        let tz: chrono_tz::Tz = "America/Denver".parse().unwrap();
        let hhmm = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(target)
            .unwrap()
            .with_timezone(&tz)
            .format("%H:%M")
            .to_string();
        env.insert("SYNC_AT".into(), hhmm);
        env.insert("TZ".into(), "America/Denver".into());
        // no catch-up run: one nightly run, at its slot
        let c = Connection::open(&db).unwrap();
        c.execute(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('sync.last', ?)",
            [json!({ "started": w1giv_core::log::iso_from_ms(now) }).to_string()],
        )
        .unwrap();
    }
    let mut keep = vec![fake];
    let mut server = None;
    let port;
    if rust {
        let mut e2 = env.clone();
        e2.insert("W1GIV_RUST_OWNS".into(), "services,sync".into());
        let ts = start_ts(&dir, true, &e2);
        let mut o: std::collections::HashMap<String, String> = e2.into_iter().collect();
        for (k, v) in [
            ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
            ("W1GIV_DB", db.to_string_lossy().into_owned()),
            ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
            ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
            (
                "W1GIV_RUST_SCHEDULE",
                if s.nightly { "on" } else { "off" }.to_string(),
            ),
            ("TZ", "America/Denver".to_string()),
            ("PATH", std::env::var("PATH").unwrap_or_default()),
            (
                "HOME",
                std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
            ),
        ] {
            o.insert(k.into(), v);
        }
        let opts = Options {
            env: o,
            ts_url: format!("http://127.0.0.1:{}", ts.port),
            app_root: root(),
        };
        let (addr, task) = serve(&opts, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        server = Some(Server(task));
        port = addr.port();
        keep.push(ts);
    } else {
        if s.nightly {
            env.insert("W1GIV_SEED_SCHEDULE".into(), "1".into());
        }
        let ts = start_ts(&dir, true, &env);
        port = ts.port;
        keep.push(ts);
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .build()
        .unwrap();
    let mut answers = vec![];
    for (m, p) in &s.requests {
        let mut rq = client
            .request(m.parse().unwrap(), format!("http://127.0.0.1:{port}{p}"))
            .header("X-W1GIV", "1");
        if p.starts_with("/api/internal/") {
            rq = rq.header("X-W1GIV-Internal", TOKEN);
        }
        let r = rq.send().await.unwrap();
        let status = r.status().as_u16();
        answers.push((status, mask(&r.text().await.unwrap())));
    }
    if s.nightly {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        tokio::time::sleep(std::time::Duration::from_millis(
            (target - now).max(0) as u64
        ))
        .await;
    }
    if s.wait_ms > 0 || s.nightly {
        settle(s, &db, &log_file).await;
    }
    let mut log: Vec<String> = std::fs::read_to_string(&log_file)
        .unwrap_or_default()
        .lines()
        .map(|l| mask(&l.replace("%3A", ":")))
        .collect();
    if s.wait_ms > 0 {
        // two timers firing together interleave their requests as they please: each service's own order is compared
        log.sort_by_key(|l| !l.contains("\"url\":\"/qrz/"));
    }
    Run {
        answers,
        log,
        db,
        _server: server,
        _keep: keep,
    }
}

/// Waits until what the scenario started has finished, whatever the load: at least `wait_ms` have passed, the fake
/// has seen requests (when the scenario expects some) and the state keys it needs exist, the fake's request log has not
/// grown for two seconds, and no service holds its lock row. A run that does not settle in five minutes fails loudly.
async fn settle(s: &Sc, db: &Path, log_file: &Path) {
    use std::time::{Duration, Instant};
    const QUIET: Duration = Duration::from_secs(2);
    let start = Instant::now();
    let mut last_count = 0usize;
    let mut last_growth = Instant::now();
    loop {
        let count = std::fs::read_to_string(log_file)
            .map(|t| t.lines().count())
            .unwrap_or(0);
        if count != last_count {
            last_count = count;
            last_growth = Instant::now();
        }
        let state = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()
            .and_then(|c| {
                c.busy_timeout(Duration::from_secs(5)).ok()?;
                let locks: i64 = c
                    .query_row(
                        "SELECT COUNT(*) FROM state WHERE k LIKE 'lock.%'",
                        [],
                        |r| r.get(0),
                    )
                    .ok()?;
                let mut have = 0;
                for k in &s.needs {
                    let n: i64 = c
                        .query_row("SELECT COUNT(*) FROM state WHERE k = ?", [k], |r| r.get(0))
                        .ok()?;
                    have += n;
                }
                Some((locks, have))
            });
        let settled = state
            .is_some_and(|(locks, have)| locks == 0 && have as usize == s.needs.len())
            && start.elapsed() >= Duration::from_millis(s.wait_ms)
            && (!s.expect || count > 0)
            && last_growth.elapsed() >= QUIET;
        if settled {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "scenario {}: the run did not settle in five minutes (requests seen {count}, state {state:?}, needs {:?})",
            s.name,
            s.needs
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn both(s: &Sc, baseline: &Path, work: &Path, rules: &[Value]) -> Result<(), String> {
    let ts = run_side(false, s, baseline, work, rules).await;
    let rs = run_side(true, s, baseline, work, rules).await;
    let mut why = vec![];
    if ts.answers != rs.answers {
        why.push(format!(
            "answers:\n  TypeScript {:?}\n  Rust       {:?}",
            ts.answers, rs.answers
        ));
    }
    if ts.log != rs.log {
        let i = (0..ts.log.len().max(rs.log.len()))
            .find(|i| ts.log.get(*i) != rs.log.get(*i))
            .unwrap();
        why.push(format!(
            "requests to the services: {} (TypeScript) vs {} (Rust); first difference at {i}:\n  TypeScript {}\n  Rust       {}",
            ts.log.len(),
            rs.log.len(),
            ts.log.get(i).map(String::as_str).unwrap_or("(none)"),
            rs.log.get(i).map(String::as_str).unwrap_or("(none)")
        ));
    }
    let (tdb, rdb) = (ts.db.clone(), rs.db.clone());
    if std::env::var("W1GIV_SVC_ONLY").as_deref() == Ok(s.name) {
        eprintln!("answers TS  {:?}\nanswers RS  {:?}", ts.answers, rs.answers);
        eprintln!("{} requests (TS), {} (Rust)", ts.log.len(), rs.log.len());
        for l in ts.log.iter().take(40) {
            eprintln!("  {}", l.chars().take(300).collect::<String>());
        }
        let c = Connection::open(&tdb).unwrap();
        let ev: Vec<String> = c
            .prepare("SELECT kind || ' ' || ok || ' ' || summary FROM events ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        eprintln!("events:\n  {}", ev.join("\n  "));
    }
    drop(ts);
    drop(rs);
    // two timers firing together also write their events and first state rows as they please: each service's own order
    // is compared
    let together = [
        (
            "events",
            "SELECT at, kind, ok, summary, detail FROM events ORDER BY kind, id",
        ),
        ("state", "SELECT * FROM state ORDER BY k"),
    ];
    let apart: Vec<&str> = together
        .iter()
        .map(|t| t.0)
        .filter(|_| s.wait_ms > 0)
        .collect();
    if let Err(e) = compare_dbs(&tdb, &rdb, &apart) {
        why.push(e);
    }
    for (t, sql) in together.iter().filter(|t| apart.contains(&t.0)) {
        let of = |p: &Path| harness::rows_of(&Connection::open(p).unwrap(), sql);
        let (x, y) = (of(&tdb), of(&rdb));
        if x != y {
            why.push(format!(
                "table {t}, by service:\n  TypeScript {x:#?}\n  Rust       {y:#?}"
            ));
        }
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(why.join("\n"))
    }
}

async fn run_all(scenarios_of: impl Fn(&Seen) -> Vec<Sc>) {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the services test did NOT run");
        return;
    }
    let only = std::env::var("W1GIV_SVC_ONLY").ok();
    let work = tempfile::tempdir().unwrap();
    let baseline = work.path().join("baseline.sqlite");
    {
        let seed = start_ts(&work.path().join("seed"), false, &BTreeMap::new());
        std::fs::copy(&seed.db, &baseline).unwrap();
    }
    let seen = seen(&baseline);
    assert!(
        seen.home.len() >= 4,
        "the baseline has QSOs from 2025-05-01 on"
    );
    let rules = base_rules(&seen);
    let scenarios = scenarios_of(&seen);
    let mut failures = vec![];
    for s in &scenarios {
        if only.as_deref().is_some_and(|o| o != s.name) {
            continue;
        }
        match both(s, &baseline, work.path(), &rules).await {
            Ok(()) => eprintln!("scenario {}: equal", s.name),
            Err(e) => failures.push(format!("scenario {}:\n{e}", s.name)),
        }
    }
    if !failures.is_empty() {
        eprintln!("{}", failures.join("\n\n"));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ── QRZ ──────────────────────────────────────────────────────────────────────────────────────────────────────────

fn qrz_scenarios() -> Vec<Sc> {
    let run = [("POST", "/api/qrz/sync")];
    let mut v = vec![];
    v.push(sc("qrz-full", &run));
    v.push(sc(
        "qrz-full-twice",
        &[("POST", "/api/qrz/sync"), ("POST", "/api/qrz/sync")],
    ));
    v.push(sc(
        "qrz-status-and-run",
        &[
            ("GET", "/api/qrz"),
            ("POST", "/api/qrz/sync"),
            ("GET", "/api/qrz"),
        ],
    ));
    let mut s = sc("qrz-wrong-key", &run);
    s.rules = vec![rule(
        "req.path === '/qrz/api' && req.form && req.form.ACTION === 'STATUS'",
        "return { body: 'STATUS=AUTH&REASON=invalid api key invented-qrz-key-0001' };",
    )];
    v.push(s);
    let mut s = sc("qrz-auth-mid-run", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'INSERT' && n >= 0 && (state.ins = (state.ins || 0) + 1) === 4",
        "return { body: 'RESULT=AUTH&REASON=access denied' };",
    )];
    v.push(s);
    let mut s = sc("qrz-refusals", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'INSERT' && (state.ins = (state.ins || 0) + 1) % 3 === 0",
        "return { body: (state.ins % 2 ? 'RESULT=FAIL&REASON=duplicate' : 'RESULT=FAIL&REASON=wrong%20station_callsign%20for%20invented-qrz-key-0001') };",
    )];
    v.push(s);
    // a duplicate answer, then the next run replaces what QRZ has
    let mut s = sc(
        "qrz-duplicate-then-replace",
        &[
            ("POST", "/api/qrz/sync"),
            ("POST", "/api/qrz/sync?retry=errors"),
        ],
    );
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'INSERT' && req.form.OPTION !== 'REPLACE' && (state.d = (state.d || 0) + 1) <= 3",
        "return { body: 'RESULT=FAIL&REASON=duplicate' };",
    )];
    v.push(s);
    let mut s = sc("qrz-status-fails", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'STATUS'",
        "return { body: 'RESULT=FAIL&REASON=book is locked' };",
    )];
    v.push(s);
    let mut s = sc("qrz-http-500", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'INSERT' && (state.i = (state.i || 0) + 1) === 3",
        "return { status: 500, body: 'oops' };",
    )];
    v.push(s);
    let mut s = sc("qrz-connection-dropped", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'INSERT' && (state.i = (state.i || 0) + 1) === 2",
        "return { close: true };",
    )];
    v.push(s);
    // the book's call is not the profile's: the records carry the book's
    let mut s = sc("qrz-book-call", &run);
    s.rules = vec![
        rule(
            "req.form && req.form.ACTION === 'STATUS'",
            "return { body: 'RESULT=OK&CALLSIGN=k1abc&COUNT=0' };",
        ),
        rule(
            "req.form && req.form.ACTION === 'INSERT' && !/<STATION_CALLSIGN:5>K1ABC/i.test(req.form.ADIF)",
            "return { body: 'RESULT=FAIL&REASON=wrong station_callsign' };",
        ),
    ];
    v.push(s);
    // no callsign in STATUS: the profile's N0CALL goes, and this book wants K1ABC
    let mut s = sc("qrz-wrong-station-callsign", &run);
    s.rules = vec![
        rule(
            "req.form && req.form.ACTION === 'STATUS'",
            "return { body: 'RESULT=OK&COUNT=0' };",
        ),
        rule(
            "req.form && req.form.ACTION === 'INSERT' && !/<STATION_CALLSIGN:5>K1ABC/i.test(req.form.ADIF)",
            "return { body: 'RESULT=FAIL&REASON=wrong station_callsign' };",
        ),
    ];
    v.push(s);
    // QSOs that left: one deleted fine, one QRZ no longer has, one refused, and the run goes on
    let mut s = sc("qrz-deletes", &run);
    s.sql = vec![
        "INSERT INTO qrz_deletes (station, logid, at) VALUES ('home', '7001', '2025-06-01T00:00:00Z'), ('home', '7002', '2025-06-01T00:00:00Z'), ('home', '7003', '2025-06-01T00:00:00Z'), ('home', '7004', '2025-06-01T00:00:00Z')".into(),
    ];
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'DELETE'",
        "return { body: req.form.LOGIDS === '7002' ? 'RESULT=FAIL&REASON=logid not found' : req.form.LOGIDS === '7003' ? 'RESULT=FAIL&REASON=cannot delete invented-qrz-key-0001' : 'RESULT=OK' };",
    )];
    v.push(s);
    let mut s = sc("qrz-delete-auth", &run);
    s.sql = vec!["INSERT INTO qrz_deletes (station, logid, at) VALUES ('home', '7001', '2025-06-01T00:00:00Z')".into()];
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'DELETE'",
        "return { body: 'RESULT=AUTH' };",
    )];
    v.push(s);
    // the confirmation pull: cut off (fewer records than COUNT), and nothing to report
    let mut s = sc(
        "qrz-fetch-short",
        &[("POST", "/api/qrz/sync"), ("POST", "/api/qrz/sync")],
    );
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'FETCH'",
        "return { body: 'RESULT=OK&COUNT=5&ADIF=' + encodeURIComponent('<CALL:5>K1ABC <BAND:3>20M <MODE:3>FT8 <QSO_DATE:8>20250101 <TIME_ON:6>010101 <APP_QRZLOG_STATUS:1>C <eor>') };",
    )];
    v.push(s);
    let mut s = sc(
        "qrz-fetch-none",
        &[("POST", "/api/qrz/sync"), ("POST", "/api/qrz/sync")],
    );
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'FETCH'",
        "return { body: 'RESULT=FAIL&REASON=No records found' };",
    )];
    v.push(s);
    let mut s = sc("qrz-fetch-fails", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'FETCH'",
        "return { body: 'RESULT=FAIL&REASON=server error' };",
    )];
    v.push(s);
    let mut s = sc("qrz-fetch-auth", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'FETCH'",
        "return { body: 'RESULT=AUTH' };",
    )];
    v.push(s);
    // answers in the odd shapes QRZ uses: DATA with the book's pairs, url-encoded reasons
    let mut s = sc("qrz-status-data", &run);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'STATUS'",
        "return { body: 'RESULT=OK&DATA=' + encodeURIComponent('CALLSIGN=N0CALL&COUNT=12&CONFIRMED=3&START_DATE=2024-01-01&END_DATE=2025-06-01') };",
    )];
    v.push(s);
    let mut s = sc("qrz-not-linked", &run);
    s.env = vec![("QRZ_LOGBOOKS", String::new())];
    v.push(s);
    let mut s = sc(
        "qrz-unknown-station",
        &[("POST", "/api/qrz/sync?station=nowhere")],
    );
    s.env = vec![];
    v.push(s);
    let mut s = sc("qrz-lock-held", &run);
    s.sql = vec![format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('lock.qrz', '{{\"at\":\"{}\",\"pid\":1,\"host\":\"x\"}}')",
        w1giv_core::log::iso_from_ms(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        )
    )];
    v.push(s);
    let mut s = sc("qrz-lock-stale", &run);
    s.sql = vec!["INSERT OR REPLACE INTO state (k, v) VALUES ('lock.qrz', '{\"at\":\"2020-01-01T00:00:00.000Z\",\"pid\":1,\"host\":\"x\"}')".into()];
    v.push(s);
    // two books: some QSOs moved to the rover profile, one run for it, then the other
    let mut s = sc(
        "qrz-two-books",
        &[
            ("POST", "/api/qrz/sync?station=rover"),
            ("POST", "/api/qrz/sync"),
        ],
    );
    s.env = vec![(
        "QRZ_LOGBOOKS",
        "home=invented-qrz-key-0001,rover=invented-qrz-key-0002".into(),
    )];
    s.sql = vec!["UPDATE qsos SET station = 'rover', fields = json_set(fields, '$.MY_GRIDSQUARE', 'DM78aa') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts LIMIT 3)".into()];
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'STATUS' && req.form.KEY.endsWith('0002')",
        "return { body: 'RESULT=OK&CALLSIGN=N0CALL/R&COUNT=0' };",
    )];
    v.push(s);
    // a QSO sent before, then edited: it goes again with REPLACE and its log id
    let mut s = sc("qrz-edited-replace", &run);
    s.sql = vec!["UPDATE qsos SET qrz_status = 'uploaded', qrz_logid = '4242', qrz_uploaded_at = '2025-06-01T00:00:00Z', qrz_hash = 'old' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts LIMIT 2)".into()];
    v.push(s);
    // busted and wrongly made QSOs stay home
    let mut s = sc("qrz-not-sent", &run);
    s.sql = vec![
        "UPDATE qsos SET fields = json_set(fields, '$.APP_W1GIV_BUSTED', 'Y') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts LIMIT 1)".into(),
        "UPDATE qsos SET fields = json_set(fields, '$.BAND', '') , band = '' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND ts >= '2025-05-01' ORDER BY ts LIMIT 1 OFFSET 2)".into(),
    ];
    v.push(s);
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn qrz_in_rust_does_what_typescript_does() {
    run_all(|_| qrz_scenarios()).await;
}

// ── Club Log ─────────────────────────────────────────────────────────────────────────────────────────────────────

fn clublog_scenarios(seen: &Seen) -> Vec<Sc> {
    let run = [("POST", "/api/clublog/sync")];
    let mut v = vec![];
    v.push(sc("cl-full", &run));
    v.push(sc(
        "cl-full-twice",
        &[("POST", "/api/clublog/sync"), ("POST", "/api/clublog/sync")],
    ));
    v.push(sc(
        "cl-status",
        &[
            ("GET", "/api/clublog"),
            ("POST", "/api/clublog/sync"),
            ("GET", "/api/clublog"),
        ],
    ));
    let mut s = sc("cl-two-batches", &run);
    s.more = 150;
    v.push(s);
    let mut s = sc(
        "cl-401-then-by-hand",
        &[
            ("POST", "/api/clublog/sync"),
            ("GET", "/api/clublog"),
            ("POST", "/api/clublog/sync"),
        ],
    );
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch') && (state.n401 = (state.n401 || 0) + 1) === 1",
        "return { status: 401, json: { error: { code: 'unauthorized', message: 'bad token invented-clublog-token-0001' } } };",
    )];
    v.push(s);
    let mut s = sc(
        "cl-429-hold",
        &[
            ("POST", "/api/clublog/sync"),
            ("GET", "/api/clublog"),
            ("POST", "/api/clublog/sync"),
        ],
    );
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch') && (state.n429 = (state.n429 || 0) + 1) === 1",
        "return { status: 429, headers: { 'retry-after': '120' }, json: { error: { code: 'rate', message: 'slow down' } } };",
    )];
    v.push(s);
    let mut s = sc("cl-403-one-call", &run);
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch')",
        "return { status: 403, json: { error: { code: 'forbidden', message: 'call not on this account' } } };",
    )];
    v.push(s);
    let mut s = sc("cl-403-on-matches", &run);
    s.rules = vec![rule(
        "req.path.endsWith('/matches')",
        "return { status: 403, json: { error: { message: 'no such log' } } };",
    )];
    v.push(s);
    let mut s = sc("cl-rejected-and-others", &run);
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch')",
        "return { json: { results: req.json.qsos.map((q, i) => i % 4 === 0 ? { status: 'rejected', message: 'bad band invented-clublog-token-0001' } : i % 4 === 1 ? { status: 'duplicate', qsoid: 'x' + i } : i % 4 === 2 ? { status: 'updated', qsoid: 200000 + i, warning: 'check the grid' } : { status: 'created', qsoid: 300000 + i }) } };",
    )];
    v.push(s);
    let mut s = sc("cl-short-results", &run);
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch')",
        "return { json: { results: [] } };",
    )];
    v.push(s);
    let mut s = sc("cl-http-500", &run);
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch')",
        "return { status: 500, body: 'oops' };",
    )];
    v.push(s);
    // sent once, then 30 QSOs leave the log: held (over 25), then allowed
    let mut s = sc(
        "cl-mass-delete-held",
        &[("POST", "/api/clublog/sync"), ("POST", "/api/clublog/sync")],
    );
    s.sql = vec![];
    s.more = 0;
    s.rules = vec![];
    v.push(s);
    // earlier copies that left: deletions go
    let mut s = sc("cl-deletes-queued", &run);
    s.sql = vec![
        "INSERT INTO clublog_deletes (qsoid, call, at) VALUES ('9001', 'N0CALL', '2025-06-01T00:00:00Z'), ('9002', 'N0CALL', '2025-06-01T00:00:00Z')".into(),
    ];
    v.push(s);
    // the log has clublog_qsos rows for QSOs that are gone: under the limit they come off, over it they are held
    let gone = |n: usize| -> Vec<String> {
        vec![format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) INSERT INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, matched_at, at) SELECT 900000 + i, 'N0CALL', 'g' || i, 'old', 'uploaded', '2025-06-01T00:00:00Z', NULL, '2025-06-01T00:00:00Z' FROM n"
        )]
    };
    let mut s = sc("cl-gone-few", &run);
    s.sql = gone(10);
    v.push(s);
    let mut s = sc("cl-gone-held", &run);
    s.sql = gone(40);
    v.push(s);
    let mut s = sc(
        "cl-gone-held-clublog-again",
        &[("POST", "/api/clublog/sync"), ("POST", "/api/clublog/sync")],
    );
    s.sql = gone(40);
    v.push(s);
    // matches: one for each of two QSOs, one that fits none; a cursor
    let m = |i: usize| {
        let (c, b, md, d, t) = &seen.home[i];
        json!({ "dxcall": c, "band": b.trim_end_matches('M'), "mode": md, "qsodate": format!("{}-{}-{}T{}:{}:{}Z", &d[..4], &d[4..6], &d[6..], &t[..2], &t[2..4], &t[4..]) })
    };
    let page1 = json!({ "matches": [m(1), m(2), { "dxcall": "K0NONE", "band": "20", "mode": "FT8", "qsodate": "2025-02-02T02:02:02Z" }], "next_cursor": "c2" });
    let page2 =
        json!({ "matches": [m(1), m(3), { "dxcall": "", "qsodate": "bad" }], "next_cursor": null });
    let mut s = sc(
        "cl-matches",
        &[("POST", "/api/clublog/sync"), ("POST", "/api/clublog/sync")],
    );
    s.rules = vec![
        rule(
            "req.path.endsWith('/matches') && req.query.cursor === 'c2'",
            &format!("return {{ json: {} }};", page2),
        ),
        rule(
            "req.path.endsWith('/matches')",
            &format!("return {{ json: {} }};", page1),
        ),
    ];
    v.push(s);
    let mut s = sc("cl-not-linked", &run);
    s.env = vec![("CLUBLOG_TOKEN", String::new())];
    v.push(s);
    let mut s = sc("cl-lock-held", &run);
    s.sql = vec![format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('lock.clublog', '{{\"at\":\"{}\",\"pid\":1,\"host\":\"x\"}}')",
        w1giv_core::log::iso_from_ms(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        )
    )];
    v.push(s);
    let mut s = sc("cl-hold-until", &run);
    s.sql = vec!["INSERT OR REPLACE INTO state (k, v) VALUES ('clublog.hold_until', '2099-01-01T00:00:00.000Z')".into()];
    v.push(s);
    let mut s = sc("cl-problem-qso", &run);
    s.sql = vec!["UPDATE qsos SET fields = json_set(fields, '$.BAND', '') , band = '' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 2)".into()];
    v.push(s);
    let mut s = sc("cl-busted-and-unassigned", &run);
    s.sql = vec![
        "UPDATE qsos SET fields = json_set(fields, '$.APP_W1GIV_BUSTED', 'Y') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 2)".into(),
        "UPDATE qsos SET station = 'unassigned' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 1 OFFSET 5)".into(),
    ];
    v.push(s);
    let mut s = sc(
        "cl-retry-errors",
        &[
            ("POST", "/api/clublog/sync"),
            ("POST", "/api/clublog/sync?retry=errors"),
        ],
    );
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch') && (state.b = (state.b || 0) + 1) === 1",
        "return { json: { results: req.json.qsos.map(() => ({ status: 'rejected', message: 'no' })) } };",
    )];
    v.push(s);
    // an edit Club Log took as new: the old copy comes off
    let mut s = sc(
        "cl-edit-new-id",
        &[("POST", "/api/clublog/sync"), ("POST", "/api/clublog/sync")],
    );
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch') && (state.b = (state.b || 0) + 1) > 1",
        "return { json: { results: req.json.qsos.map((q, i) => ({ status: 'created', qsoid: 700000 + i })) } };",
    )];
    s.sql = vec!["INSERT INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, at) SELECT id, 'N0CALL', 'p' || id, 'older', 'uploaded', '2025-06-01T00:00:00Z', '2025-06-01T00:00:00Z' FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 5".into()];
    v.push(s);
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn clublog_in_rust_does_what_typescript_does() {
    run_all(clublog_scenarios).await;
}

// ── HamQTH ───────────────────────────────────────────────────────────────────────────────────────────────────────

fn hamqth_scenarios(_seen: &Seen) -> Vec<Sc> {
    let run = [("POST", "/api/hamqth/sync")];
    let theirs = rule(
        "req.path === '/hamqth/v2/verify'",
        "return { json: { log: true, found: false } };",
    );
    let mut v = vec![];
    v.push(sc("ham-ours-each", &run));
    v.push(sc(
        "ham-ours-twice",
        &[("POST", "/api/hamqth/sync"), ("POST", "/api/hamqth/sync")],
    ));
    v.push(sc(
        "ham-status",
        &[
            ("GET", "/api/hamqth"),
            ("POST", "/api/hamqth/sync"),
            ("GET", "/api/hamqth"),
        ],
    ));
    let mut s = sc("ham-theirs-each", &run);
    s.rules = vec![theirs.clone()];
    v.push(s);
    // over 200 changes into a log W1GIV filled: one file
    let mut s = sc(
        "ham-whole-file",
        &[("POST", "/api/hamqth/sync"), ("GET", "/api/hamqth")],
    );
    s.more = 120;
    v.push(s);
    // the same into a log W1GIV did not fill: one at a time, never replaced
    let mut s = sc("ham-whole-but-theirs", &run);
    s.more = 120;
    s.rules = vec![theirs.clone()];
    v.push(s);
    // a log marked ours already, a QSO edited since, many others new: one file again with the unchanged ones kept
    let mut s = sc(
        "ham-whole-then-edit",
        &[("POST", "/api/hamqth/sync"), ("POST", "/api/hamqth/sync")],
    );
    s.more = 120;
    s.sql = vec!["INSERT INTO state (k, v) VALUES ('hamqth.N0CALL.log', 'ours')".into()];
    v.push(s);
    let mut s = sc("ham-whole-rejected", &run);
    s.more = 120;
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/uploads/77'",
        "return { json: { status: 'done', rejected: { total: 4, records: [{ message: 'bad band', record: 'CALL=M1AB QSO_DATE=20250601 TIME_ON=1200 BAND=20M MODE=FT8' }, { message: 'no such call invented-hamqth-key-0001', record: 'CALL=M2AB QSO_DATE=20250601 TIME_ON=1200 BAND=20M' }] } } };",
    )];
    v.push(s);
    let mut s = sc("ham-whole-failed", &run);
    s.more = 120;
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/uploads/77'",
        "return { json: { status: 'failed', error: 'bad file' } };",
    )];
    v.push(s);
    let mut s = sc(
        "ham-replace-flag-needs-theirs-note",
        &[("POST", "/api/hamqth/sync?replace=1")],
    );
    s.rules = vec![theirs.clone()];
    v.push(s);
    // per-QSO answers: 409 on POST (it is there: PUT), 422, a 404 on PUT, 500
    let mut s = sc("ham-answers", &run);
    s.rules = vec![
        rule(
            "req.path === '/hamqth/v2/log/qso' && req.method === 'POST' && (state.p = (state.p || 0) + 1) % 5 === 0",
            "return { status: 409, json: { title: 'duplicate', detail: 'already there' } };",
        ),
        rule(
            "req.path === '/hamqth/v2/log/qso' && req.method === 'POST' && (state.q = (state.q || 0) + 1) % 7 === 0",
            "return { status: 422, json: { title: 'bad', detail: 'no good invented-hamqth-key-0001' } };",
        ),
        rule(
            "req.path === '/hamqth/v2/log/qso' && req.method === 'PUT' && (state.u = (state.u || 0) + 1) % 3 === 0",
            "return { status: 404, json: { title: 'gone' } };",
        ),
    ];
    v.push(s);
    let mut s = sc(
        "ham-edit-then-put",
        &[("POST", "/api/hamqth/sync"), ("POST", "/api/hamqth/sync")],
    );
    s.rules = vec![];
    v.push(s);
    let mut s = sc(
        "ham-401",
        &[
            ("POST", "/api/hamqth/sync"),
            ("GET", "/api/hamqth"),
            ("POST", "/api/hamqth/sync"),
        ],
    );
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/qso' && (state.n = (state.n || 0) + 1) === 1",
        "return { status: 401, json: { title: 'unauthorized' } };",
    )];
    v.push(s);
    let mut s = sc(
        "ham-429",
        &[("POST", "/api/hamqth/sync"), ("POST", "/api/hamqth/sync")],
    );
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/qso'",
        "return { status: 429, headers: { 'retry-after': '30' }, json: { title: 'slow down' } };",
    )];
    v.push(s);
    let mut s = sc("ham-403-note", &run);
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/qso'",
        "return { status: 403, json: { detail: 'not your callsign' } };",
    )];
    v.push(s);
    let mut s = sc("ham-500", &run);
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/qso'",
        "return { status: 500, body: 'oops' };",
    )];
    v.push(s);
    let mut s = sc("ham-no-json", &run);
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/log/qso'",
        "return { status: 200, body: '' };",
    )];
    v.push(s);
    let mut s = sc("ham-verify-fails", &run);
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/verify'",
        "return { status: 500, body: 'oops' };",
    )];
    v.push(s);
    // username and password: a login first, a token for the rest, one refused
    let mut s = sc("ham-login-user", &run);
    s.env = vec![
        ("HAMQTH_API_KEY", String::new()),
        ("HAMQTH_USERNAME", "N0CALLA".into()),
        ("HAMQTH_PASSWORD", "invented-password-1".into()),
    ];
    v.push(s);
    let mut s = sc("ham-login-refused", &run);
    s.env = vec![
        ("HAMQTH_API_KEY", String::new()),
        ("HAMQTH_USERNAME", "N0CALLB".into()),
        ("HAMQTH_PASSWORD", "invented-password-2".into()),
    ];
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/login'",
        "return { status: 401, json: { title: 'unauthorized', detail: 'bad invented-password-2' } };",
    )];
    v.push(s);
    let mut s = sc("ham-token-expires", &run);
    s.env = vec![
        ("HAMQTH_API_KEY", String::new()),
        ("HAMQTH_USERNAME", "N0CALLC".into()),
        ("HAMQTH_PASSWORD", "invented-password-3".into()),
    ];
    s.rules = vec![
        rule(
            "req.path === '/hamqth/v2/log/qso' && (state.t = (state.t || 0) + 1) === 3",
            "return { status: 401, json: { title: 'token expired' } };",
        ),
        rule(
            "req.path === '/hamqth/v2/login'",
            "return { json: { token: 'invented-session-token-' + n + 'x', expiresIn: 3600 } };",
        ),
    ];
    v.push(s);
    let mut s = sc("ham-not-linked", &run);
    s.env = vec![("HAMQTH_API_KEY", String::new())];
    v.push(s);
    let mut s = sc("ham-lock-held", &run);
    s.sql = vec![format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('lock.hamqth', '{{\"at\":\"{}\",\"pid\":1,\"host\":\"x\"}}')",
        w1giv_core::log::iso_from_ms(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        )
    )];
    v.push(s);
    let mut s = sc(
        "ham-gone-and-moved",
        &[("POST", "/api/hamqth/sync"), ("POST", "/api/hamqth/sync")],
    );
    s.sql = vec!["INSERT INTO hamqth_qsos (qso_id, call, key, hash, status, uploaded_at) SELECT 800000 + id, 'N0CALL', 'W9ZZZ|20250101|0101|20M|FT8', 'old', 'uploaded', '2025-06-01T00:00:00Z' FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 3".into()];
    v.push(s);
    let mut s = sc("ham-problem-and-busted", &run);
    s.sql = vec![
        "UPDATE qsos SET fields = json_set(fields, '$.BAND', ''), band = '' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 2)".into(),
        "UPDATE qsos SET fields = json_set(fields, '$.APP_W1GIV_BUSTED', 'Y') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 2 OFFSET 3)".into(),
    ];
    v.push(s);
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn hamqth_in_rust_does_what_typescript_does() {
    run_all(hamqth_scenarios).await;
}

// ── World Radio League ───────────────────────────────────────────────────────────────────────────────────────────

fn wrl_scenarios(_seen: &Seen) -> Vec<Sc> {
    let run = [("POST", "/api/wrl/sync")];
    let mut v = vec![];
    v.push(sc("wrl-full", &run));
    v.push(sc(
        "wrl-twice",
        &[("POST", "/api/wrl/sync"), ("POST", "/api/wrl/sync")],
    ));
    v.push(sc(
        "wrl-status",
        &[
            ("GET", "/api/wrl"),
            ("POST", "/api/wrl/sync"),
            ("GET", "/api/wrl"),
        ],
    ));
    // a duplicate in another of the account's books: that copy counts
    let mut s = sc("wrl-duplicate-409", &run);
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST' && (state.d = (state.d || 0) + 1) % 4 === 0",
        "return { status: 409, json: { error: { code: 'DUPLICATE_CONTACT', message: 'already there', existingContactId: 'old-' + state.d } } };",
    )];
    v.push(s);
    let mut s = sc("wrl-refused-422", &run);
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST' && (state.d = (state.d || 0) + 1) % 3 === 0",
        "return { status: 422, json: { error: { code: 'INVALID', message: 'bad band invented-wrl-key-0001', field: 'band' } } };",
    )];
    v.push(s);
    // a change after the first run: PATCH with only what changed; a 404 there goes again as new
    let mut s = sc(
        "wrl-edit-patch",
        &[("POST", "/api/wrl/sync"), ("POST", "/api/wrl/sync")],
    );
    s.rules = vec![];
    v.push(s);
    let mut s = sc(
        "wrl-patch-404-then-post",
        &[("POST", "/api/wrl/sync"), ("POST", "/api/wrl/sync")],
    );
    s.sql = vec!["INSERT INTO wrl_qsos (qso_id, wrl_id, book, sent, status, uploaded_at) SELECT id, 'gone-' || id, 'book-home', '{\"call\":\"X\"}', 'uploaded', '2025-06-01T00:00:00Z' FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 3".into()];
    s.rules = vec![
        rule(
            "req.path.startsWith('/wrl/v1/contacts/') && req.method === 'PATCH' && req.path.includes('gone-')",
            "return { status: 404, json: { error: { code: 'NOT_FOUND', message: 'no' } } };",
        ),
        rule(
            "req.path === '/wrl/v1/logbooks' && req.method === 'GET'",
            "return { json: { data: [{ id: 'book-home', name: 'home', isLocked: false }], meta: { nextCursor: null } } };",
        ),
    ];
    s.env = vec![];
    v.push(s);
    // an existing logbook named for the profile; a locked one is not used; pages of logbooks
    let mut s = sc("wrl-logbooks-paged", &run);
    s.rules = vec![
        rule(
            "req.path === '/wrl/v1/logbooks' && req.method === 'GET' && req.query.cursor === 'p2'",
            "return { json: { data: [{ id: 'book-b', name: 'Home', isLocked: true }, { id: 'book-c', name: 'Home', isLocked: false }], meta: { nextCursor: null } } };",
        ),
        rule(
            "req.path === '/wrl/v1/logbooks' && req.method === 'GET'",
            "return { json: { data: [{ id: 'book-a', name: 'Other', isLocked: false }], meta: { nextCursor: 'p2' } } };",
        ),
    ];
    v.push(s);
    let mut s = sc(
        "wrl-more-than-200-as-file",
        &[("POST", "/api/wrl/sync"), ("GET", "/api/wrl")],
    );
    s.more = 120;
    s.rules = wrl_file_rules("complete");
    v.push(s);
    let mut s = sc("wrl-file-partial", &run);
    s.more = 120;
    s.rules = wrl_file_rules("complete_with_errors");
    v.push(s);
    let mut s = sc("wrl-file-failed", &run);
    s.more = 120;
    s.rules = wrl_file_rules("failed");
    v.push(s);
    let mut s = sc("wrl-file-put-refused", &run);
    s.more = 120;
    s.rules = {
        let mut r = vec![rule(
            "req.path.startsWith('/wrl/upload/') && req.method === 'PUT'",
            "return { status: 403, body: 'no' };",
        )];
        r.extend(wrl_file_rules("complete"));
        r
    };
    v.push(s);
    // a QSO with no frequency goes by file even in a short run
    let mut s = sc("wrl-no-freq-by-file", &run);
    s.sql = vec!["UPDATE qsos SET fields = json_remove(fields, '$.FREQ'), freq = NULL WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 4)".into()];
    s.rules = wrl_file_rules("complete");
    v.push(s);
    let mut s = sc(
        "wrl-401",
        &[
            ("POST", "/api/wrl/sync"),
            ("GET", "/api/wrl"),
            ("POST", "/api/wrl/sync"),
        ],
    );
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && (state.n = (state.n || 0) + 1) === 1",
        "return { status: 401, json: { error: { code: 'UNAUTHORIZED', message: 'bad' } } };",
    )];
    v.push(s);
    // a short 429 is waited out and tried again, a long one stops the run and holds it
    let mut s = sc("wrl-429-short", &run);
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST' && (state.n = (state.n || 0) + 1) <= 2",
        "return { status: 429, headers: { 'retry-after': '3' }, json: { error: { code: 'RATE', message: 'wait' } } };",
    )];
    v.push(s);
    let mut s = sc(
        "wrl-429-long",
        &[("POST", "/api/wrl/sync"), ("POST", "/api/wrl/sync")],
    );
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST'",
        "return { status: 429, headers: { 'retry-after': '600' }, json: { error: { code: 'RATE', message: 'day' } } };",
    )];
    v.push(s);
    let mut s = sc("wrl-429-gives-up", &run);
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST'",
        "return { status: 429, headers: { 'retry-after': '1' }, json: { error: { code: 'RATE', message: 'wait' } } };",
    )];
    v.push(s);
    let mut s = sc("wrl-500", &run);
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST'",
        "return { status: 500, body: 'oops' };",
    )];
    v.push(s);
    let mut s = sc("wrl-logbook-required", &run);
    s.rules = vec![rule(
        "req.path === '/wrl/v1/contacts' && req.method === 'POST'",
        "return { status: 422, json: { error: { code: 'LOGBOOK_REQUIRED', message: 'choose one' } } };",
    )];
    v.push(s);
    let mut s = sc("wrl-not-linked", &run);
    s.env = vec![("WRL_API_KEY", String::new())];
    v.push(s);
    let mut s = sc("wrl-lock-held", &run);
    s.sql = vec![format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('lock.wrl', '{{\"at\":\"{}\",\"pid\":1,\"host\":\"x\"}}')",
        w1giv_core::log::iso_from_ms(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        )
    )];
    v.push(s);
    let mut s = sc("wrl-gone-held", &run);
    s.sql = vec!["WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40) INSERT INTO wrl_qsos (qso_id, wrl_id, book, sent, status, uploaded_at) SELECT 900000 + i, 'g' || i, 'book-home', '{}', 'uploaded', '2025-06-01T00:00:00Z' FROM n".into()];
    v.push(s);
    let mut s = sc("wrl-gone-few", &run);
    s.sql = vec!["WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5) INSERT INTO wrl_qsos (qso_id, wrl_id, book, sent, status, uploaded_at) SELECT 900000 + i, 'g' || i, 'book-home', '{}', 'uploaded', '2025-06-01T00:00:00Z' FROM n".into()];
    v.push(s);
    let mut s = sc("wrl-problem-and-busted", &run);
    s.sql = vec![
        "UPDATE qsos SET fields = json_set(fields, '$.BAND', ''), band = '' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 2)".into(),
        "UPDATE qsos SET fields = json_set(fields, '$.APP_W1GIV_BUSTED', 'Y') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 2 OFFSET 3)".into(),
    ];
    v.push(s);
    // one profile: the account's default logbook is used, or its only one
    let mut s = sc("wrl-one-profile", &run);
    s.env = vec![(
        "W1GIV_STATIONS",
        support()
            .join("sync-stations-one.yaml")
            .to_string_lossy()
            .into_owned(),
    )];
    s.rules = vec![
        rule(
            "req.path === '/wrl/v1/me'",
            "return { json: { data: { defaultLogbook: { logbookId: 'book-d' } } } };",
        ),
        rule(
            "req.path === '/wrl/v1/logbooks' && req.method === 'GET'",
            "return { json: { data: [{ id: 'book-d', name: 'Mine', isLocked: false }, { id: 'book-e', name: 'Other', isLocked: false }], meta: { nextCursor: null } } };",
        ),
    ];
    v.push(s);
    let mut s = sc("wrl-one-profile-ambiguous", &run);
    s.env = vec![(
        "W1GIV_STATIONS",
        support()
            .join("sync-stations-one.yaml")
            .to_string_lossy()
            .into_owned(),
    )];
    s.rules = vec![
        rule(
            "req.path === '/wrl/v1/me'",
            "return { json: { data: {} } };",
        ),
        rule(
            "req.path === '/wrl/v1/logbooks' && req.method === 'GET'",
            "return { json: { data: [{ id: 'book-d', name: 'Mine', isLocked: false }, { id: 'book-e', name: 'Other', isLocked: false }], meta: { nextCursor: null } } };",
        ),
    ];
    v.push(s);
    // a QSO moved to the other profile: out of one logbook, into the other
    let mut s = sc(
        "wrl-moved-profile",
        &[("POST", "/api/wrl/sync"), ("POST", "/api/wrl/sync")],
    );
    s.sql = vec!["INSERT INTO wrl_qsos (qso_id, wrl_id, book, sent, status, uploaded_at) SELECT id, 'was-' || id, 'book-old', '{}', 'uploaded', '2025-06-01T00:00:00Z' FROM qsos WHERE station = 'home' ORDER BY ts LIMIT 3".into()];
    v.push(s);
    v
}

/// The import endpoints: start, the file's address, the status, and the contacts listed from what was put.
fn wrl_file_rules(end: &'static str) -> Vec<Value> {
    vec![
        rule(
            "req.path === '/wrl/v1/imports' && req.method === 'POST'",
            "return { json: { data: { id: 'imp-' + n, upload: { url: 'http://' + req.headers.host + '/wrl/upload/' + n } } } };",
        ),
        rule(
            "req.path.startsWith('/wrl/upload/') && req.method === 'PUT'",
            "state.put = (state.put || '') + req.text; return { body: 'ok' };",
        ),
        rule(
            "req.path.startsWith('/wrl/v1/imports/') && req.method === 'GET'",
            &format!(
                "return {{ json: {{ data: {{ status: n === 0 ? 'processing' : '{end}', errorCode: '{end}' === 'failed' ? 'BAD_FILE' : null }} }} }};"
            ),
        ),
        rule(
            "req.path === '/wrl/v1/contacts' && req.method === 'GET'",
            "const recs = (state.put || '').split(/<eor>/i).filter((r) => /<CALL:/i.test(r)); const f = (r, k) => { const m = new RegExp('<' + k + ':(\\\\d+)>', 'i').exec(r); return m ? r.substr(m.index + m[0].length, Number(m[1])) : ''; }; return { json: { data: recs.filter((r, i) => i % 5 !== 4).map((r, i) => ({ id: 'f-' + i, call: f(r, 'CALL'), timestamp: f(r, 'QSO_DATE').replace(/(\\d{4})(\\d\\d)(\\d\\d)/, '$1-$2-$3') + 'T' + f(r, 'TIME_ON').replace(/(\\d\\d)(\\d\\d)(\\d\\d)?/, '$1:$2:' + '00') + 'Z', band: null, mode: f(r, 'MODE'), stationCallsign: f(r, 'STATION_CALLSIGN') || null })), meta: { nextCursor: null } } };",
        ),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn wrl_in_rust_does_what_typescript_does() {
    run_all(wrl_scenarios).await;
}

// ── the kicks, the nightly run and the not-linked answers ────────────────────────────────────────────────────────

fn kick_scenarios(_seen: &Seen) -> Vec<Sc> {
    let mut v = vec![];
    // a burst of kicks is one run, 300 ms after the last
    let mut s = sc(
        "kick-both",
        &[
            ("POST", "/api/internal/kick-uploads"),
            ("POST", "/api/internal/kick-uploads"),
        ],
    );
    s.wait_ms = 4_000;
    s.expect = true;
    v.push(s);
    let mut s = sc(
        "kick-clublog-only",
        &[("POST", "/api/internal/kick-uploads?only=clublog")],
    );
    s.wait_ms = 4_000;
    s.expect = true;
    v.push(s);
    let mut s = sc(
        "kick-delay-param",
        &[("POST", "/api/internal/kick-uploads?delay=800")],
    );
    s.wait_ms = 5_000;
    s.expect = true;
    v.push(s);
    // the live uploads off
    let mut s = sc("kick-live-off", &[("POST", "/api/internal/kick-uploads")]);
    s.env = vec![
        ("W1GIV_QRZ_LIVE", "0".into()),
        ("W1GIV_CLUBLOG_LIVE", "0".into()),
    ];
    s.wait_ms = 2_000;
    v.push(s);
    // a kick run that fails says so once; one refused earlier says nothing
    let mut s = sc(
        "kick-clublog-401-then-kick",
        &[("POST", "/api/internal/kick-uploads?only=clublog")],
    );
    s.rules = vec![rule(
        "req.path.endsWith('/qso/batch')",
        "return { status: 401, json: { error: { message: 'bad' } } };",
    )];
    s.wait_ms = 4_000;
    s.expect = true;
    v.push(s);
    let mut s = sc("kick-qrz-fails", &[("POST", "/api/internal/kick-uploads")]);
    s.rules = vec![rule(
        "req.form && req.form.ACTION === 'STATUS'",
        "return { body: 'RESULT=FAIL&REASON=down' };",
    )];
    s.wait_ms = 4_000;
    s.expect = true;
    v.push(s);
    let mut s = sc(
        "kick-nothing-linked",
        &[("POST", "/api/internal/kick-uploads")],
    );
    s.env = vec![
        ("QRZ_LOGBOOKS", String::new()),
        ("CLUBLOG_TOKEN", String::new()),
    ];
    s.wait_ms = 2_000;
    v.push(s);
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn the_kicks_in_rust_do_what_typescript_does() {
    run_all(kick_scenarios).await;
}

fn nightly_scenarios(_seen: &Seen) -> Vec<Sc> {
    let mut v = vec![];
    let mut s = sc("nightly-all-four", &[]);
    s.nightly = true;
    s.expect = true;
    s.needs = vec!["qrz.last", "clublog.last", "hamqth.last", "wrl.last"];
    // the other station's HamQTH log is asked about: half have it
    s.rules = vec![rule(
        "req.path === '/hamqth/v2/verify'",
        "return { json: { log: true, found: req.query.hiscall.length % 2 === 0 } };",
    )];
    v.push(s);
    v
}

/// Both servers run the nightly run themselves: LoTW is not linked, so it fails, and the four services follow it.
#[tokio::test(flavor = "multi_thread")]
async fn the_nightly_run_runs_the_four_services_alike() {
    harness::WIDE.store(true, std::sync::atomic::Ordering::SeqCst);
    run_all(nightly_scenarios).await;
}
