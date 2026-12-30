//! The LoTW sync in Rust against the TypeScript one, with fakes only (a fake LoTW HTTP server and a fake tqsl-crq):
//! the same requests to LoTW in the same order with the same bodies, the same calls to the helper with the same files,
//! the same rows afterwards and the same answers, in the error cases too (wrong login, a truncated report, TQSL exits,
//! LoTW refusing or busy, the lock held). Needs `tsx` and `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use w1giv_server::{Options, serve};

#[path = "support/harness.rs"]
mod harness;
use harness::*;

fn start_fake_lotw(log: &Path, script: &Path) -> Proc {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new("node")
        .arg(support().join("fake-lotw.mjs"))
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

// ── comparing ─────────────────────────────────────────────────────────────────────────────────────────────────────

// ── scenarios ─────────────────────────────────────────────────────────────────────────────────────────────────────

struct Sc {
    name: &'static str,
    script: Value,
    tqsl: Value,
    env: Vec<(&'static str, String)>,
    sql: Vec<String>,
    requests: Vec<(&'static str, &'static str)>,
}

fn rec(call: &str, band: &str, date: &str, time: &str, qsl: bool) -> String {
    let f = |k: &str, v: &str| format!("<{k}:{}>{v} ", v.len());
    format!(
        "{}{}{}{}{}{}{}{}{}{}<EOR>\n",
        f("CALL", call),
        f("BAND", band),
        f("MODE", "FT8"),
        f("QSO_DATE", date),
        f("TIME_ON", time),
        f("APP_LoTW_OWNCALL", "N0CALL"),
        f("STATION_CALLSIGN", "N0CALL"),
        f("MY_GRIDSQUARE", "DM79wa"),
        f("QSL_RCVD", if qsl { "Y" } else { "N" }),
        if qsl {
            f("QSLRDATE", "20250615")
        } else {
            String::new()
        }
    )
}

fn report(numrec: Option<usize>, mark: &str, recs: &[String]) -> String {
    let n = numrec.unwrap_or(recs.len());
    let m = format!("<APP_LoTW_NUMREC:{}>{n} ", n.to_string().len());
    format!(
        "ARRL Logbook of the World\n{m}<APP_LoTW_LASTQSORX:19>{mark} <EOH>\n{}",
        recs.concat()
    )
}

fn ok(body: String) -> Value {
    json!({ "status": 200, "body": body })
}

const MARK: &str = "2025-06-14 12:00:00";
const CERT: &str = "N0CALL\tdxcc=291\tstatus=active\tserial=1001\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30";
const ACCEPTED: &str = "<html><!-- .UPL. accepted --><!-- .UPLMESSAGE. File queued --></html>";

fn base_script() -> Value {
    json!({
        "qsos": [ok(report(None, MARK, &[
            rec("K1ABC", "20M", "20250601", "120000", false),
            rec("K9NEW", "40M", "20250602", "130500", false),
        ]))],
        "qsls": [ok(report(None, MARK, &[rec("K1ABC", "20M", "20250601", "120000", true)]))],
        "upload": [json!({ "status": 200, "body": ACCEPTED })],
    })
}

fn scenarios() -> Vec<Sc> {
    let sync = vec![("POST", "/api/sync")];
    let base = |name: &'static str| Sc {
        name,
        script: base_script(),
        tqsl: json!({ "certs": [CERT], "sign": { "code": 0 } }),
        env: vec![],
        sql: vec![],
        requests: sync.clone(),
    };
    let mut v = vec![];
    v.push(base("full"));
    let mut s = base("full-twice");
    s.requests = vec![("POST", "/api/sync"), ("POST", "/api/sync")];
    v.push(s);
    // a mark far ahead is not kept: the second sync asks from the old one again, in both
    let mut s = base("future-mark");
    s.script["qsos"] = json!([ok(report(None, "2999-01-01 00:00:00", &[]))]);
    s.requests = vec![("POST", "/api/sync"), ("POST", "/api/sync")];
    v.push(s);
    let mut s = base("no-upload");
    s.requests = vec![("POST", "/api/sync?upload=false")];
    v.push(s);
    let mut s = base("wrong-login");
    s.script["qsos"] = json!([ok(
        "<html><body>Username/password incorrect</body></html>".into()
    )]);
    v.push(s);
    let mut s = base("truncated");
    s.script["qsos"] = json!([ok(report(
        Some(3),
        MARK,
        &[rec("K1ABC", "20M", "20250601", "120000", false)]
    ))]);
    v.push(s);
    let mut s = base("not-adif");
    s.script["qsos"] = json!([ok("<html>hello</html>".into())]);
    v.push(s);
    let mut s = base("report-500");
    s.script["qsos"] = json!([{ "status": 500, "body": "oops" }]);
    v.push(s);
    let mut s = base("qsls-fail-after-qsos");
    s.script["qsls"] = json!([{ "status": 503, "body": "busy" }]);
    v.push(s);
    let mut s = base("skipped-9");
    s.tqsl = json!({ "certs": [CERT], "sign": { "code": 9, "skipEvery": 2, "stdout": "some skipped\n" } });
    v.push(s);
    let mut s = base("skipped-9-no-file");
    s.tqsl = json!({ "certs": [CERT], "sign": { "code": 9, "skipEvery": 2, "noFile": true } });
    v.push(s);
    let mut s = base("nothing-8");
    s.tqsl = json!({ "certs": [CERT], "sign": { "code": 8 } });
    v.push(s);
    for code in [5, 15, 4] {
        let mut s = base(
            ["sign-5", "sign-15", "sign-4"][[5, 15, 4].iter().position(|c| *c == code).unwrap()],
        );
        s.tqsl = json!({ "certs": [CERT], "sign": { "code": code, "stderr": "key problem\n" } });
        v.push(s);
    }
    let mut s = base("rejected");
    s.script["upload"] = json!([{ "status": 200, "body": "<!-- .UPL. rejected -->\n<!-- .UPLMESSAGE. Not a valid file -->" }]);
    v.push(s);
    let mut s = base("unexpected-answer");
    s.script["upload"] = json!([{ "status": 200, "body": "hello there" }]);
    v.push(s);
    let mut s = base("upload-503");
    s.script["upload"] = json!([{ "status": 503, "body": "LoTW is busy" }]);
    v.push(s);
    let mut s = base("upload-400");
    s.script["upload"] = json!([{ "status": 400, "body": "bad" }]);
    v.push(s);
    let mut s = base("upload-dropped");
    s.script["upload"] = json!([{ "close": true }]);
    v.push(s);
    let mut s = base("no-certificate");
    s.tqsl = json!({ "certs": [], "sign": { "code": 0 } });
    v.push(s);
    let mut s = base("certificate-dates");
    s.tqsl = json!({ "certs": ["N0CALL\tdxcc=291\tstatus=active\tserial=1\tqso_from=2024-06-01\tqso_to=2025-01-01\texpires=2028-06-30"], "sign": { "code": 0 } });
    v.push(s);
    let mut s = base("certificate-expired");
    s.tqsl = json!({ "certs": ["N0CALL\tdxcc=291\tstatus=expired\tserial=1\tqso_from=2015-01-01\tqso_to=\texpires=2020-06-30"], "sign": { "code": 0 } });
    v.push(s);
    let mut s = base("list-fails");
    s.tqsl = json!({ "certs": [], "listCode": 3 });
    v.push(s);
    let mut s = base("lock-held");
    s.sql = vec![format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('lock.sync', '{{\"at\":\"{}\",\"pid\":1,\"host\":\"x\"}}')",
        w1giv_core::log::iso_from_ms(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64
        )
    )];
    v.push(s);
    let mut s = base("lock-stale");
    s.sql = vec!["INSERT OR REPLACE INTO state (k, v) VALUES ('lock.sync', '{\"at\":\"2020-01-01T00:00:00.000Z\",\"pid\":1,\"host\":\"x\"}')".into()];
    v.push(s);
    let mut s = base("no-credentials");
    s.env = vec![("LOTW_USERNAME", String::new())];
    v.push(s);
    let mut s = base("no-key-password");
    s.env = vec![("TQSL_KEY_PASSWORD", String::new())];
    v.push(s);
    let mut s = base("stuck");
    s.sql = vec![
        "UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = '2024-01-01T00:00:00.000Z', lotw_attempted_at = '2024-01-01T00:00:00.000Z' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 3)".into(),
    ];
    v.push(s);
    let mut s = base("mobile");
    s.sql = vec![
        "UPDATE qsos SET station = 'rover', lotw_status = 'new', lotw_uploaded_at = NULL, lotw_attempted_at = NULL, fields = json_set(fields, '$.MY_GRIDSQUARE', 'DM78aa', '$.MY_STATE', 'CO') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 3)".into(),
        "UPDATE qsos SET station = 'rover', lotw_status = 'new', lotw_uploaded_at = NULL, lotw_attempted_at = NULL, fields = json_set(fields, '$.MY_GRIDSQUARE', 'DM78ab', '$.MY_STATE', 'WY') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id DESC LIMIT 2)".into(),
        "UPDATE qsos SET station = 'rover', lotw_status = 'new', lotw_uploaded_at = NULL, lotw_attempted_at = NULL, defaults = '{}', fields = json_remove(json_set(fields, '$.MY_GRIDSQUARE', 'DM78ac'), '$.MY_STATE') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 1 OFFSET 4)".into(),
        "UPDATE qsos SET station = 'rover', lotw_status = 'new', lotw_uploaded_at = NULL, lotw_attempted_at = NULL, fields = json_remove(fields, '$.MY_GRIDSQUARE') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 1 OFFSET 5)".into(),
    ];
    v.push(s);
    let mut s = base("busted-and-wrong");
    s.sql = vec![
        "UPDATE qsos SET fields = json_set(fields, '$.APP_W1GIV_BUSTED', 'Y') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 1)".into(),
        "UPDATE qsos SET fields = json_set(fields, '$.BAND', '') WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 1 OFFSET 2)".into(),
    ];
    v.push(s);
    let mut s = base("changed-while-signing");
    // the helper changes a queued QSO's call while it signs: the post must not go out
    s.tqsl = json!({ "certs": [CERT], "sign": { "code": 0 }, "sqlOnSign": "UPDATE qsos SET call = 'K0CHG' WHERE id IN (SELECT id FROM qsos WHERE station = 'home' AND lotw_status = 'new' ORDER BY id LIMIT 1)" });
    v.push(s);
    v
}

struct Run {
    answers: Vec<(u16, String)>,
    lotw: Vec<Value>,
    calls: Vec<Value>,
    db: PathBuf,
    _server: Option<Server>,
    _keep: Vec<Proc>,
}

struct Started {
    dir: PathBuf,
    port: u16,
    log_file: PathBuf,
    server: Option<Server>,
    keep: Vec<Proc>,
}

async fn run_side(rust: bool, sc: &Sc, baseline: &Path, work: &Path) -> Run {
    let st = start_side(rust, sc, baseline, work, &[], false).await;
    collect(st, &sc.requests).await
}

async fn start_side(
    rust: bool,
    sc: &Sc,
    baseline: &Path,
    work: &Path,
    extra: &[(&str, String)],
    scheduled: bool,
) -> Started {
    let dir = work.join(sc.name).join(if rust { "rust" } else { "ts" });
    std::fs::create_dir_all(dir.join("tqsl")).unwrap();
    let db = dir.join("w1giv.sqlite");
    std::fs::copy(baseline, &db).unwrap();
    {
        let c = Connection::open(&db).unwrap();
        for q in &sc.sql {
            c.execute(q, []).unwrap();
        }
    }
    std::fs::write(dir.join("lotw-script.json"), sc.script.to_string()).unwrap();
    std::fs::write(dir.join("tqsl/fake.json"), sc.tqsl.to_string()).unwrap();
    let log_file = dir.join("lotw.log");
    let fake = start_fake_lotw(&log_file, &dir.join("lotw-script.json"));
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("LOTW_USERNAME", "invented-user".to_string()),
        ("LOTW_PASSWORD", "p w+d/é~!*".to_string()),
        ("TQSL_KEY_PASSWORD", "invented-key".to_string()),
        ("LOTW_BASE_URL", format!("http://127.0.0.1:{}", fake.port)),
        (
            "TQSL_CRQ_BIN",
            support()
                .join("fake-tqsl.mjs")
                .to_string_lossy()
                .into_owned(),
        ),
        ("TQSLDIR", dir.join("tqsl").to_string_lossy().into_owned()),
        ("QRZ_LOGBOOKS", String::new()),
        ("W1GIV_CONFIRM_DELAY_MS", "100".to_string()),
        (
            "W1GIV_STATIONS",
            support()
                .join("sync-stations.yaml")
                .to_string_lossy()
                .into_owned(),
        ),
    ] {
        env.insert(k.into(), v);
    }
    for (k, v) in &sc.env {
        env.insert((*k).into(), v.clone());
    }
    for (k, v) in extra {
        env.insert((*k).into(), v.clone());
    }
    let mut keep = vec![fake];
    let mut server = None;
    let port;
    if rust {
        let mut e2 = env.clone();
        e2.insert("W1GIV_RUST_OWNS".into(), "sync".into());
        let ts = start_ts(&dir, true, &e2);
        let mut o: std::collections::HashMap<String, String> = e2.into_iter().collect();
        for (k, v) in [
            ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
            ("W1GIV_DB", db.to_string_lossy().into_owned()),
            ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
            ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
            (
                "W1GIV_RUST_SCHEDULE",
                if scheduled { "on" } else { "off" }.to_string(),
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
        if scheduled {
            env.insert("W1GIV_SEED_SCHEDULE".into(), "1".into());
        }
        let ts = start_ts(&dir, true, &env);
        port = ts.port;
        keep.push(ts);
    }
    Started {
        dir,
        port,
        log_file,
        server,
        keep,
    }
}

async fn collect(st: Started, requests: &[(&'static str, &'static str)]) -> Run {
    let Started {
        dir,
        port,
        log_file,
        server,
        keep,
    } = st;
    let db = dir.join("w1giv.sqlite");
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .build()
        .unwrap();
    let mut answers = vec![];
    for (m, p) in requests {
        let r = client
            .request(m.parse().unwrap(), format!("http://127.0.0.1:{port}{p}"))
            .header("X-W1GIV", "1")
            .send()
            .await
            .unwrap();
        let st = r.status().as_u16();
        answers.push((
            st,
            mask(&String::from_utf8_lossy(&r.bytes().await.unwrap())),
        ));
    }
    let lines = |p: &Path| -> Vec<Value> {
        std::fs::read_to_string(p)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    let lotw = lines(&log_file);
    let calls = lines(&dir.join("tqsl/calls.jsonl"));
    Run {
        answers,
        lotw,
        calls,
        db,
        _server: server,
        _keep: keep,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lotw_sync_in_rust_does_what_typescript_does() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the LoTW sync test did NOT run");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let baseline = work.path().join("baseline.sqlite");
    {
        let seed = start_ts(&work.path().join("seed"), false, &BTreeMap::new());
        std::fs::copy(&seed.db, &baseline).unwrap();
    }
    let only = std::env::var("W1GIV_SYNC_ONLY").ok();
    let mut summary = vec![];
    let mut failures = vec![];
    for sc in scenarios() {
        if only.as_deref().is_some_and(|o| o != sc.name) {
            continue;
        }
        let ts = run_side(false, &sc, &baseline, work.path()).await;
        let rs = run_side(true, &sc, &baseline, work.path()).await;
        let mut why = vec![];
        if ts.answers != rs.answers {
            why.push(format!(
                "answers:\n  TypeScript {:?}\n  Rust       {:?}",
                ts.answers, rs.answers
            ));
        }
        if ts.lotw != rs.lotw {
            why.push(format!(
                "requests to LoTW:\n  TypeScript {}\n  Rust       {}",
                Value::Array(ts.lotw.clone()),
                Value::Array(rs.lotw.clone())
            ));
        }
        if ts.calls != rs.calls {
            why.push(format!(
                "calls to the helper:\n  TypeScript {}\n  Rust       {}",
                Value::Array(ts.calls.clone()),
                Value::Array(rs.calls.clone())
            ));
        }
        drop((ts._server, rs._server));
        drop(ts._keep);
        drop(rs._keep);
        if only.is_some() {
            let c = Connection::open(&ts.db).unwrap();
            let mut st = c
                .prepare("SELECT kind, ok, summary FROM events ORDER BY id")
                .unwrap();
            let rows: Vec<(String, i64, String)> = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            for r in rows {
                eprintln!("  event {} {} {}", r.0, r.1, r.2);
            }
        }
        if let Err(e) = compare_dbs(&ts.db, &rs.db, &["qrz_deletes"]) {
            why.push(e);
        }
        summary.push(format!(
            "{}: {:?}, {} LoTW requests, {} helper calls",
            sc.name,
            ts.answers.iter().map(|a| a.0).collect::<Vec<_>>(),
            ts.lotw.len(),
            ts.calls.len()
        ));
        if !why.is_empty() {
            failures.push(format!("scenario {}:\n{}", sc.name, why.join("\n")));
        }
    }
    eprintln!("{}", summary.join("\n"));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ── the schedule's arithmetic ─────────────────────────────────────────────────────────────────────────────────────

#[test]
fn the_schedule_arithmetic_is_the_typescripts() {
    use std::io::{BufRead, BufReader, Write};
    use w1giv_server::lotw::job::Outcome;
    use w1giv_server::lotw::schedule::{last_slot, missed_sync, ms_until, retry_delay};
    use w1giv_server::lotw::upload::UploadSummary;
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the schedule test did NOT run");
        return;
    }
    let mut seed: u64 = 20250309;
    let mut rnd = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut total = 0;
    for tz in [
        "America/Denver",
        "Europe/Berlin",
        "Australia/Lord_Howe",
        "UTC",
        "Pacific/Auckland",
    ] {
        let mut child = Command::new(root().join("node_modules/.bin/tsx"))
            .arg(support().join("sched-runner.ts"))
            .current_dir(root())
            .env("TZ", tz)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut ask = |q: Value| -> Value {
            writeln!(stdin, "{q}").unwrap();
            let mut l = String::new();
            out.read_line(&mut l).unwrap();
            serde_json::from_str::<Value>(&l).unwrap()["out"].clone()
        };
        // moments around the clock changes of 2025 in these zones, and anywhere in the year
        let bases: [i64; 8] = [
            1_741_500_000_000, // 2025-03-09
            1_762_000_000_000, // 2025-11-01..02
            1_743_300_000_000, // 2025-03-30 (Europe)
            1_761_450_000_000, // 2025-10-26 (Europe)
            1_759_000_000_000, // 2025-10-05 (Lord Howe, Auckland)
            1_743_900_000_000, // 2025-04-06
            1_735_689_600_000, // 2025-01-01
            1_767_225_600_000, // 2026-01-01
        ];
        for i in 0..400u64 {
            let sync_at = [
                "03:30", "02:30", "01:30", "00:00", "23:59", "02:00", "12:05", "02:15", "01:59",
            ][rnd(9) as usize];
            let now = bases[rnd(8) as usize]
                + (rnd(3 * 86_400) as i64 - 86_400) * 1000
                + rnd(1000) as i64;
            let a = ask(json!({ "op": "until", "syncAt": sync_at, "now": now }));
            assert_eq!(
                a,
                json!(ms_until(sync_at, now, Some(tz))),
                "msUntil {sync_at} at {now} in {tz}"
            );
            let a = ask(json!({ "op": "slot", "syncAt": sync_at, "now": now }));
            assert_eq!(
                a,
                json!(last_slot(sync_at, now, Some(tz))),
                "lastSlot {sync_at} at {now} in {tz}"
            );
            // missedSync: a last start before, around or after the slot, and a retry waiting or not
            let slot = last_slot(sync_at, now, Some(tz));
            let iso = |ms: i64| w1giv_core::log::iso_from_ms(ms);
            let last: Value = match rnd(6) {
                0 => Value::Null,
                1 => json!({}),
                2 => json!({ "started": "not a time" }),
                3 => json!({ "started": iso(slot - 1000) }),
                4 => json!({ "started": iso(slot) }),
                _ => json!({ "started": iso(slot + rnd(86_400_000) as i64) }),
            };
            let retry: Value = match rnd(7) {
                0 => Value::Null,
                1 => json!({ "at": iso(now + 60_000), "attempt": 1 }),
                2 => json!({ "at": iso(now - 3_600_000), "attempt": 2 }),
                3 => json!({ "at": iso(now + 5_000_000) }),
                4 => json!({ "attempt": 1 }),
                5 => json!({ "at": "x", "attempt": 1 }),
                _ => json!({ "at": iso(now + 30_000), "attempt": "1" }),
            };
            let a = ask(
                json!({ "op": "missed", "syncAt": sync_at, "now": now, "last": last, "retry": retry }),
            );
            let r = missed_sync(
                sync_at,
                last["started"].as_str(),
                retry.as_object().map(|o| {
                    (
                        o.get("at").and_then(Value::as_str),
                        o.get("attempt").and_then(Value::as_i64),
                    )
                }),
                now,
                Some(tz),
            );
            let want = r
                .map(|m| json!({ "inMs": m.in_ms, "nightly": m.nightly, "attempt": m.attempt }))
                .unwrap_or(Value::Null);
            assert_eq!(
                a, want,
                "missedSync {sync_at} at {now} in {tz}: last {last} retry {retry}"
            );
            total += 3;
            if i % 40 == 0 {
                for (err, up, attempt) in [
                    (Some("fetch failed"), None, 0),
                    (Some("LoTW rejected the username/password"), None, 0),
                    (Some("connect ECONNREFUSED 1.2.3.4"), None, 1),
                    (Some("The operation was aborted due to timeout"), None, 2),
                    (None, Some(json!([{ "ok": false, "code": 11 }])), 0),
                    (
                        None,
                        Some(json!([{ "ok": false, "code": 13 }, { "ok": true }])),
                        1,
                    ),
                    (None, Some(json!([{ "ok": true, "code": 11 }])), 0),
                    (None, Some(json!([{ "ok": false, "code": 9 }])), 0),
                    (None, Some(json!([{ "ok": false }])), 0),
                ] {
                    let q = match (err, &up) {
                        (Some(e), _) => {
                            json!({ "op": "delay", "now": 0, "error": e, "attempt": attempt })
                        }
                        (_, Some(u)) => {
                            json!({ "op": "delay", "now": 0, "uploads": u, "attempt": attempt })
                        }
                        _ => unreachable!(),
                    };
                    let a = ask(q);
                    let outcome = match (err, &up) {
                        (Some(e), _) => Outcome::Failed(e.to_string()),
                        (_, Some(u)) => Outcome::Done(
                            json!({}),
                            true,
                            u.as_array()
                                .unwrap()
                                .iter()
                                .map(|x| UploadSummary {
                                    station: String::new(),
                                    count: 0,
                                    ok: x["ok"].as_bool().unwrap(),
                                    sent: false,
                                    meaning: String::new(),
                                    code: x["code"].as_i64().map(|c| c as i32),
                                })
                                .collect(),
                        ),
                        _ => unreachable!(),
                    };
                    assert_eq!(
                        a,
                        json!(retry_delay(&outcome, attempt)),
                        "retryDelay {err:?} {up:?} {attempt}"
                    );
                    total += 1;
                }
            }
        }
        drop(stdin);
        let _ = child.wait();
    }
    eprintln!("{total} schedule answers equal");
}

// ── the schedule, the retry and the inbox, running ────────────────────────────────────────────────────────────────

/// Both servers run their own schedule against the same fakes: the nightly run at a minute from now, the certificate
/// inbox at its first tick, and a transient failure that sets the retry. About two minutes.
#[tokio::test(flavor = "multi_thread")]
async fn the_nightly_run_the_retry_and_the_inbox_run_alike() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the schedule run test did NOT run");
        return;
    }
    WIDE.store(true, std::sync::atomic::Ordering::SeqCst);
    let work = tempfile::tempdir().unwrap();
    let baseline = work.path().join("baseline.sqlite");
    {
        let seed = start_ts(&work.path().join("seed"), false, &BTreeMap::new());
        std::fs::copy(&seed.db, &baseline).unwrap();
    }
    // the next minute that is at least 50 s away, in the zone both servers run in
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let target = ((now + 50_000) / 60_000 + 1) * 60_000;
    let tz: chrono_tz::Tz = "America/Denver".parse().unwrap();
    let hhmm = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(target)
        .unwrap()
        .with_timezone(&tz)
        .format("%H:%M")
        .to_string();
    let mut script = base_script();
    script["upload"] = json!([{ "close": true }]);
    let sc = Sc {
        name: "schedule",
        script,
        tqsl: json!({ "certs": [CERT], "sign": { "code": 0 } }),
        env: vec![],
        sql: vec![],
        requests: vec![],
    };
    let extra = vec![
        ("SYNC_AT", hhmm.clone()),
        ("P12_PASSWORD", "invented-p12".to_string()),
        ("TZ", "America/Denver".to_string()),
    ];
    // each side's inbox holds one certificate file (the same bytes)
    let mut sides = vec![];
    for rust in [false, true] {
        let dir = work
            .path()
            .join(sc.name)
            .join(if rust { "rust" } else { "ts" });
        std::fs::create_dir_all(dir.join("inbox")).unwrap();
        std::fs::write(
            dir.join("inbox/cert.tq6"),
            b"<tqsldata><tqslcerts><usercert>invented</usercert></tqslcerts></tqsldata>",
        )
        .unwrap();
        let mut ex = extra.clone();
        ex.push((
            "W1GIV_INBOX",
            dir.join("inbox").to_string_lossy().into_owned(),
        ));
        sides.push(start_side(rust, &sc, &baseline, work.path(), &ex, true).await);
    }
    // until the nightly run has had time to finish
    let wait = (target - now).max(0) + 25_000;
    tokio::time::sleep(std::time::Duration::from_millis(wait as u64)).await;
    let rs = collect(sides.pop().unwrap(), &[]).await;
    let ts = collect(sides.pop().unwrap(), &[]).await;
    let mut why = vec![];
    if ts.lotw != rs.lotw {
        why.push(format!(
            "requests to LoTW:\n  TypeScript {}\n  Rust       {}",
            Value::Array(ts.lotw.clone()),
            Value::Array(rs.lotw.clone())
        ));
    }
    if ts.calls != rs.calls {
        why.push(format!(
            "calls to the helper:\n  TypeScript {}\n  Rust       {}",
            Value::Array(ts.calls.clone()),
            Value::Array(rs.calls.clone())
        ));
    }
    let (tdb, rdb) = (ts.db.clone(), rs.db.clone());
    drop(ts);
    drop(rs);
    if let Err(e) = compare_dbs(&tdb, &rdb, &["qrz_deletes"]) {
        why.push(e);
    }
    let c = Connection::open(&tdb).unwrap();
    let kinds: Vec<String> = c
        .prepare("SELECT kind || ' ' || summary FROM events WHERE kind IN ('certificate', 'sync', 'upload') ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    eprintln!("{}", kinds.join("\n"));
    assert!(
        kinds.iter().any(|k| k.starts_with("certificate installed")),
        "the inbox ran"
    );
    assert!(
        kinds
            .iter()
            .any(|k| k.contains("trying again at") || k.contains("syncing again at")),
        "the retry was set"
    );
    assert!(why.is_empty(), "{}", why.join("\n"));
}
