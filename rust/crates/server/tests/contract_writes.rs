//! The contract test of the routes that change the log: the same requests go to the TypeScript server (on one seeded
//! invented log) and to this one (on a copy of it, with a second TypeScript server behind it for what it hands back),
//! and every answer must be alike byte for byte, and every table of the two logs must be alike after each one (times
//! within ten minutes of now are one value: the two servers write them a few milliseconds apart).
//!
//! `cargo test -p w1giv-server --test contract_writes` needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use regex::Regex;
use rusqlite::{Connection, types::ValueRef};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use w1giv_server::{Options, serve};

struct Ts {
    child: Child,
    port: u16,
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

fn start_ts(work: &Path, serve_only: bool) -> Ts {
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
        .env("W1GIV_SEED_SERVE_ONLY", if serve_only { "1" } else { "0" })
        .env("W1GIV_INTERNAL_TOKEN", TOKEN)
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
    let v: Value = serde_json::from_slice(&line).unwrap_or_else(|e| {
        panic!(
            "the seed script printed {:?}: {e}",
            String::from_utf8_lossy(&line)
        )
    });
    Ts {
        child,
        port: v["port"].as_u64().unwrap() as u16,
        db: v["db"].as_str().unwrap().into(),
        tmp: v["tmp"].as_str().unwrap().into(),
    }
}

const TOKEN: &str = "invented-internal-token-0001";

#[derive(Debug)]
struct Answer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct Step {
    method: &'static str,
    path: String,
    ct: Option<&'static str>,
    body: Option<Vec<u8>>,
    /// Without the X-W1GIV header.
    bare: bool,
}

fn step(method: &'static str, path: &str, ct: Option<&'static str>, body: Option<&str>) -> Step {
    Step {
        method,
        path: path.into(),
        ct,
        body: body.map(|b| b.as_bytes().to_vec()),
        bare: false,
    }
}
fn json_step(method: &'static str, path: &str, body: &str) -> Step {
    step(method, path, Some("application/json"), Some(body))
}

async fn ask(
    client: &reqwest::Client,
    port: u16,
    s: &Step,
    fill: &dyn Fn(&str) -> String,
) -> Answer {
    let mut b = client.request(
        s.method.parse().unwrap(),
        format!("http://127.0.0.1:{port}{}", fill(&s.path)),
    );
    if !s.bare {
        b = b.header("X-W1GIV", "1");
    }
    if let Some(ct) = s.ct {
        b = b.header("Content-Type", ct);
    }
    if let Some(body) = &s.body {
        // text is filled per side; raw bytes (a file) go as they are
        b = match std::str::from_utf8(body) {
            Ok(t) => b.body(fill(t)),
            Err(_) => b.body(body.clone()),
        };
    }
    let res = b
        .send()
        .await
        .unwrap_or_else(|e| panic!("{} {} on {port}: {e}", s.method, s.path));
    let status = res.status().as_u16();
    let mut headers = BTreeMap::new();
    for (k, v) in res.headers() {
        let e = headers
            .entry(k.as_str().to_string())
            .or_insert_with(String::new);
        if !e.is_empty() {
            e.push_str(", ");
        }
        e.push_str(v.to_str().unwrap_or("<binary>"));
    }
    let body = res.bytes().await.unwrap().to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

const SKIP: [&str; 7] = [
    "etag",
    "date",
    "connection",
    "keep-alive",
    "content-length",
    "transfer-encoding",
    "x-powered-by",
];

/// Times within ten minutes of now are one value.
fn mask(text: &str) -> String {
    use std::sync::LazyLock;
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d{3})?Z").unwrap());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    RE.replace_all(text, |c: &regex::Captures| {
        match w1giv_core::adif::iso_ms(&c[0]) {
            Some(t) if (t - now).abs() < 600_000 => "<now>".to_string(),
            _ => c[0].to_string(),
        }
    })
    .into_owned()
}

fn same(s: &Step, ts: &Answer, rs: &Answer) -> Result<(), String> {
    let mut why = vec![];
    if ts.status != rs.status {
        why.push(format!(
            "status {} (TypeScript) vs {} (Rust)",
            ts.status, rs.status
        ));
    }
    let keep = |h: &BTreeMap<String, String>| {
        h.iter()
            .filter(|(k, _)| !SKIP.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    if keep(&ts.headers) != keep(&rs.headers) {
        why.push(format!(
            "headers differ:\n  TypeScript {:?}\n  Rust       {:?}",
            keep(&ts.headers),
            keep(&rs.headers)
        ));
    }
    let (x, y) = (
        mask(&String::from_utf8_lossy(&ts.body)),
        mask(&String::from_utf8_lossy(&rs.body)),
    );
    if x != y {
        let at = x
            .bytes()
            .zip(y.bytes())
            .position(|(p, q)| p != q)
            .unwrap_or(x.len().min(y.len()));
        let from = at.saturating_sub(80);
        let cut = |t: &str| {
            t.get(from..(from + 240).min(t.len()))
                .unwrap_or("")
                .to_string()
        };
        why.push(format!(
            "body differs at byte {at}:\n  TypeScript …{}\n  Rust       …{}",
            cut(&x),
            cut(&y)
        ));
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(format!("{} {}: {}", s.method, s.path, why.join("\n")))
    }
}

fn canon(table: &str, v: ValueRef<'_>) -> String {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => "N".into(),
        ValueRef::Integer(i) => format!("i{i}"),
        ValueRef::Real(f) if f == f.trunc() => format!("i{}", f as i64),
        ValueRef::Real(f) => format!("r{f}"),
        // an import's per-row state is a hash that includes the time the row was made (the two servers write it a few
        // milliseconds apart; writes_diff.rs, on a fake clock, compares the hash itself)
        ValueRef::Text(t) if table == "log_import_rows" && t.len() == 40 => "s:<hash>".into(),
        ValueRef::Text(t) => format!("s:{}", mask(&String::from_utf8_lossy(t))),
    }
}

fn tables(c: &Connection) -> Vec<String> {
    c.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(Result::ok)
        .collect()
}

fn rows(c: &Connection, t: &str) -> Vec<String> {
    let order = if c
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE name = ? AND sql LIKE '%WITHOUT ROWID%'",
            [t],
            |_| Ok(()),
        )
        .is_ok()
    {
        "1"
    } else {
        "rowid"
    };
    let mut st = c
        .prepare(&format!("SELECT * FROM \"{t}\" ORDER BY {order}"))
        .unwrap();
    let n = st.column_count();
    let mut q = st.query([]).unwrap();
    let mut out = vec![];
    while let Some(r) = q.next().unwrap() {
        out.push(
            (0..n)
                .map(|i| canon(t, r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|"),
        );
    }
    out
}

fn compare_logs(a: &Path, b: &Path, after: &str) {
    let ca = Connection::open_with_flags(a, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let cb = Connection::open_with_flags(b, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    for t in tables(&ca) {
        if t == "qrz_deletes" {
            // its `at` is SQLite's own clock
            let strip = |c: &Connection| {
                c.prepare("SELECT id, station, logid FROM qrz_deletes ORDER BY id")
                    .unwrap()
                    .query_map([], |r| {
                        Ok(format!(
                            "{}|{}|{}",
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?
                        ))
                    })
                    .unwrap()
                    .filter_map(Result::ok)
                    .collect::<Vec<_>>()
            };
            assert_eq!(strip(&ca), strip(&cb), "qrz_deletes differs after {after}");
            continue;
        }
        let (x, y) = (rows(&ca, &t), rows(&cb, &t));
        if x != y {
            let i = (0..x.len().max(y.len()))
                .find(|i| x.get(*i) != y.get(*i))
                .unwrap();
            panic!(
                "table {t} differs after {after}: {} rows (TypeScript) vs {} (Rust); first differing row {i}:\n  TypeScript {}\n  Rust       {}",
                x.len(),
                y.len(),
                x.get(i).map(String::as_str).unwrap_or("(none)"),
                y.get(i).map(String::as_str).unwrap_or("(none)")
            );
        }
    }
}

fn adif(lines: &[&str]) -> String {
    let mut s = String::from("Test file\n<EOH>\n");
    for l in lines {
        s.push_str(l);
        s.push_str(" <EOR>\n");
    }
    s
}

fn field(k: &str, v: &str) -> String {
    format!("<{k}:{}>{v}", v.len())
}

fn qso(call: &str, date: &str, time: &str, extra: &[(&str, &str)]) -> String {
    let mut s = vec![
        field("CALL", call),
        field("QSO_DATE", date),
        field("TIME_ON", time),
        field("BAND", "20M"),
        field("MODE", "FT8"),
        field("FREQ", "14.074000"),
    ];
    for (k, v) in extra {
        s.push(field(k, v));
    }
    s.join(" ")
}

fn list_ids(ts: &Value) -> BTreeMap<&'static str, i64> {
    let mut m = BTreeMap::new();
    for r in ts.as_array().unwrap() {
        let id = r["id"].as_i64().unwrap();
        let (station, st, conf, sent) = (
            r["station"].as_str().unwrap(),
            r["lotw"]["status"].as_str().unwrap(),
            r["lotw"]["confirmed"].as_bool().unwrap(),
            r["lotw"]["sent"].as_bool().unwrap(),
        );
        let busted = r["fields"]["APP_W1GIV_BUSTED"] == "Y";
        let first_new = m.get("new").copied();
        let mut put = |k: &'static str| {
            m.entry(k).or_insert(id);
        };
        if station == "home" && !sent && !busted && st == "new" {
            put("new");
        }
        if station == "home" && sent && !conf && !busted {
            put("sent");
        }
        if conf && !busted {
            put("confirmed");
        }
        if station == "oldqth" && !sent && !busted {
            put("archive");
        }
        if busted {
            put("busted");
        }
        if station == "home"
            && !sent
            && !busted
            && st == "new"
            && first_new.is_some_and(|n| n != id)
        {
            put("new2");
        }
        if station == "unassigned" && !busted {
            put("unassigned");
        }
    }
    m
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_writes_exactly_like_typescript() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the write contract test did NOT run");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let ts = start_ts(&work.path().join("ts"), false);
    // opening a log tidies it (QRZ status of old QSOs): one more TypeScript server on it, so the copy below starts equal
    let _settle = start_ts(&work.path().join("ts"), true);
    let rdir = work.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&ts.db, &rdb).unwrap();
    // a second TypeScript server on the copy: what the Rust server hands back goes there
    let ts2 = start_ts(&rdir, true);
    assert_eq!(ts2.db, rdb);
    let root = repo_root();
    let mut env: std::collections::HashMap<String, String> = std::collections::HashMap::new();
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
        ("TQSLDIR", rdir.join("tqsl").to_str().unwrap().to_string()),
        (
            "TQSL_CRQ_BIN",
            ts.tmp.join("tqsl-crq").to_str().unwrap().to_string(),
        ),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z".to_string()),
        ("TZ", "America/Denver".to_string()),
        ("QRZ_LOGBOOKS", "home=0000-0000-0000-0001".to_string()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN.to_string()),
        ("PATH", std::env::var("PATH").unwrap_or_default()),
        (
            "HOME",
            std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
        ),
    ] {
        env.insert(k.into(), v);
    }
    let o = Options {
        env,
        ts_url: format!("http://127.0.0.1:{}", ts2.port),
        app_root: root.clone(),
    };
    let (addr, _task) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let client = reqwest::Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // the ids the requests are about, from the seeded log
    let list: Value = serde_json::from_slice(
        &ask(
            &client,
            ts.port,
            &step("GET", "/api/qsos?limit=1000", None, None),
            &|s| s.to_string(),
        )
        .await
        .body,
    )
    .unwrap();
    let ids = list_ids(&list);
    for k in ["new", "new2", "sent", "confirmed", "archive", "busted"] {
        assert!(
            ids.contains_key(k),
            "the seeded log has no QSO like {k}: {ids:?}"
        );
    }
    let id = |k: &str| ids[k].to_string();
    let one = |k: &str| -> Value {
        list.as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == ids[k])
            .unwrap()
            .clone()
    };
    let call_of = |k: &str| one(k)["call"].as_str().unwrap().to_string();
    let (ts_port, rs_port) = (ts.port, addr.port());

    // values that differ per side: the time a QSO was last changed
    let updated = |port: u16, client: reqwest::Client, qid: String| async move {
        let r = ask(
            &client,
            port,
            &step("GET", &format!("/api/qsos/{qid}"), None, None),
            &|s| s.to_string(),
        )
        .await;
        serde_json::from_slice::<Value>(&r.body).unwrap()["updated"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };

    let near = |k: &str| -> String {
        // the time of a QSO, as the entry form takes it
        one(k)["time"]
            .as_str()
            .unwrap()
            .trim_end_matches('Z')
            .to_string()
    };
    let when_new = near("new");
    let mut steps: Vec<Step> = vec![];
    let entry = |extra: &str| {
        format!(
            r#"{{"call":"K9TEST","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8"{extra}}}"#
        )
    };
    // checks
    for body in [
        entry(""),
        entry(r#","state":"co","grid":"dm79wa","power":"5 W""#),
        entry(r#","freq":"14.074","band":"40m""#),
        r#"{"call":"x"}"#.to_string(),
        "{}".to_string(),
        entry(r#","profile":"oldqth""#),
        entry(r#","profile":"nope""#),
        entry(r#","when":"2025-06-14T18:20:00""#),
        entry(r#","when":"2025-06-14T20:00:00Z""#),
        entry(r#","when":"2025-02-30T10:00""#),
        entry(r#","when":"now""#),
        entry(r#","when":"now","profile":"home","rig":"R","antenna":"A""#),
        entry(r#","when":"2023-01-01T12:00""#),
        entry(r#","when":"1900-01-01T12:00""#),
        format!(
            r#"{{"call":"{}","when":"{when_new}","band":"20M","mode":"FT8"}}"#,
            call_of("new")
        ),
        "null".to_string(),
        "[]".to_string(),
        r#""text""#.to_string(),
        entry(r#","call":"N0CALL""#),
    ] {
        steps.push(json_step("POST", "/api/logentry/check", &body));
    }
    steps.push(step(
        "POST",
        "/api/logentry/check",
        Some("text/plain"),
        Some("hello"),
    ));
    steps.push(json_step("POST", "/api/logentry/check", "{not json"));
    // reads
    for p in [
        "/api/logentry/ids",
        "/api/logentry/ids?band=20m",
        "/api/logentry/ids?station=home&sort=qsl&confirmed=true",
        "/api/logentry/ids?q=pat",
        "/api/logentry/ids?archive=false",
        "/api/logentry/neighbors/{{new}}",
        "/api/logentry/neighbors/{{archive}}?station=oldqth",
        "/api/logentry/neighbors/999999",
        "/api/logentry/neighbors/{{sent}}?band=20m",
        "/api/logentry/imports",
    ] {
        steps.push(step("GET", p, None, None));
    }
    // export
    for body in [
        r#"{"ids":[{{new}},{{sent}},{{confirmed}}]}"#,
        r#"{"ids":[]}"#,
        r#"{"ids":["{{archive}}",0,-1,1.5,null,true]}"#,
        "{}",
        r#"{"ids":"x"}"#,
        "null",
    ] {
        steps.push(json_step("POST", "/api/logentry/export", body));
    }
    // saving
    for body in [
        entry(r#","name":"Pat","comment":"c""#),
        entry(""),
        entry(r#","duplicateOk":true"#),
        entry(r#","when":"now","rstSent":"59""#),
        entry(r#","call":"K9TWO","station":"oldqth""#),
        entry(r#","call":"K9THREE","station":"home""#),
        entry(
            r#","call":"K9FOUR","when":"2025-06-14T18:00","profile":"home","state":"wy","power":"100""#,
        ),
        entry(r#","freq":"abc""#),
        entry(r#","call":"K9FIVE","when":"2023-06-01T10:00","profile":"oldqth""#),
        entry(r#","call":"K9SIX","mode":"usb","freq":"14.250""#),
        format!(
            r#"{{"call":"{}","when":"{when_new}","band":"20M","mode":"FT8"}}"#,
            call_of("new")
        ),
        format!(
            r#"{{"call":"{}","when":"{when_new}","band":"20M","mode":"FT8","duplicateOk":true}}"#,
            call_of("new")
        ),
    ] {
        steps.push(json_step("POST", "/api/logentry", &body));
    }
    steps.push(json_step("POST", "/api/logentry", "{nope"));
    // edits
    let put = |p: &str, b: &str| json_step("PUT", p, b);
    for (p, b) in [
        (
            "/api/logentry/{{new}}",
            r#"{"name":"Lee","qth":"Town","comment":" hi ","rstSent":"57","grid":"dm79","state":"co","power":"10","rig":"R2","antenna":"Beam","notes":"n"}"#,
        ),
        (
            "/api/logentry/{{new}}",
            r#"{"call":"K9EDIT","expect":{"call":"{{call:new}}","updated":"{{UPDATED:new}}"}}"#,
        ),
        (
            "/api/logentry/{{new}}",
            r#"{"time":"2025-06-14T18:10:00Z","expect":{"updated":"2000-01-01T00:00:00.000Z"}}"#,
        ),
        (
            "/api/logentry/{{new}}",
            r#"{"time":"2025-06-14T19:30:00Z"}"#,
        ),
        (
            "/api/logentry/{{new}}",
            r#"{"time":"2025-06-14","freq":"7.074"}"#,
        ),
        ("/api/logentry/{{new}}", r#"{"freq":"14.074","band":"40M"}"#),
        ("/api/logentry/{{new}}", r#"{"mode":"FT4"}"#),
        ("/api/logentry/{{new}}", r#"{"call":"xx"}"#),
        ("/api/logentry/{{new}}", r#"{"power":"abc"}"#),
        ("/api/logentry/{{new}}", r#"{"state":"toolong"}"#),
        ("/api/logentry/{{new}}", r#"{"grid":"ZZ99"}"#),
        ("/api/logentry/{{new}}", r#"{"time":"junk"}"#),
        (
            "/api/logentry/{{new}}",
            r#"{"time":"June 14 2025 10:00 UTC"}"#,
        ),
        ("/api/logentry/{{new}}", r#"{"time":""}"#),
        ("/api/logentry/{{new2}}", r#"{"band":"40M"}"#),
        ("/api/logentry/{{sent}}", r#"{"name":"Kim"}"#),
        ("/api/logentry/{{sent}}", r#"{"call":"K9CORR"}"#),
        ("/api/logentry/{{confirmed}}", r#"{"call":"K9LOSE"}"#),
        (
            "/api/logentry/{{confirmed}}",
            r#"{"call":"K9LOSE","loseConfirmation":true}"#,
        ),
        (
            "/api/logentry/{{archive}}",
            r#"{"time":"2024-06-01T12:00:00Z"}"#,
        ),
        ("/api/logentry/{{busted}}", r#"{"name":"x"}"#),
        ("/api/logentry/999999", r#"{"name":"x"}"#),
        ("/api/logentry/{{new}}", "null"),
        ("/api/logentry/{{new}}", "[1]"),
        ("/api/logentry/{{new}}", "{bad"),
        (
            "/api/qsos/{{new2}}",
            r#"{"name":"Dee","qth":"There","state":"ignored","power":"1"}"#,
        ),
        (
            "/api/qsos/{{new2}}",
            r#"{"time":"2025-06-14T18:00:00Z","expect":{"call":"{{call:new2}}"}}"#,
        ),
        ("/api/qsos/{{new2}}", "{bad"),
        ("/api/qsos/{{new2}}", "null"),
        ("/api/qsos/999999", "{}"),
    ] {
        steps.push(put(p, b));
    }
    // deletes, restores, busted
    for p in [
        "/api/qsos/{{new2}}?call=ZZ9ZZ",
        "/api/qsos/{{new2}}?call={{call:new2}}&updated=2000-01-01",
        "/api/qsos/{{new2}}?call={{call:new2}}&updated={{UPDATED:new2}}",
        "/api/qsos/{{sent}}",
        "/api/qsos/{{busted}}",
        "/api/qsos/999999",
        "/api/qsos/{{archive}}",
    ] {
        steps.push(step("DELETE", p, None, None));
    }
    for p in [
        "/api/qsos/restore/1",
        "/api/qsos/restore/2",
        "/api/qsos/restore/999",
        "/api/qsos/restore/3",
    ] {
        steps.push(step("POST", p, None, None));
    }
    for p in [
        "/api/qsos/{{sent}}/unbust",
        "/api/qsos/{{busted}}/unbust",
        "/api/qsos/{{new}}/unbust",
        "/api/qsos/999999/unbust",
    ] {
        steps.push(step("POST", p, None, None));
    }
    // imports
    let small = adif(&[
        &qso(
            "K9IMP",
            "20250601",
            "120000",
            &[
                ("NAME", "Zoë"),
                ("STATE", "CO"),
                ("MY_GRIDSQUARE", "DM79wa"),
            ],
        ),
        &qso(
            "K9IMQ",
            "20250601",
            "120100",
            &[("MY_GRIDSQUARE", "DM79wa")],
        ),
        &qso(
            "K9IMP",
            "20250601",
            "120030",
            &[("QTH", "Fill"), ("MY_GRIDSQUARE", "DM79wa")],
        ),
        "<CALL:3>BAD",
    ]);
    let many: Vec<String> = (0..40)
        .map(|i| {
            qso(
                &format!("K9M{}", (b'A' + (i % 26) as u8) as char),
                &format!("202506{:02}", 1 + i / 4),
                &format!("{:02}0000", 8 + i % 4),
                &[("MY_GRIDSQUARE", "DM79wa")],
            )
        })
        .collect();
    let many_adif = adif(&many.iter().map(String::as_str).collect::<Vec<_>>());
    steps.push(step(
        "POST",
        "/api/import?name=small.adi",
        Some("application/octet-stream"),
        Some(&small),
    ));
    steps.push(step(
        "POST",
        "/api/import?name=small.adi",
        Some("application/octet-stream"),
        Some(&small),
    ));
    steps.push(step(
        "POST",
        "/api/import?name=a%2Fb%3F%20c.adi",
        Some("text/plain"),
        Some(&many_adif),
    ));
    steps.push(step("POST", "/api/import", Some("text/plain"), Some("")));
    steps.push(step(
        "POST",
        "/api/import?name=%E2%82%AC%E2%82%AC",
        Some("text/plain"),
        Some(&adif(&[&qso(
            "K9EUR",
            "20250602",
            "120000",
            &[("MY_GRIDSQUARE", "DM79wa")],
        )])),
    ));
    // a latin-1 file (the bytes are not UTF-8)
    let mut latin = adif(&[&qso(
        "K9LAT",
        "20250603",
        "120000",
        &[("MY_GRIDSQUARE", "DM79wa")],
    )])
    .into_bytes();
    latin.extend_from_slice(b"<NAME:3>Z\xf6e <EOR>\n");
    steps.push(Step {
        method: "POST",
        path: "/api/import?name=latin.adi".into(),
        ct: Some("text/plain"),
        body: Some(latin),
        bare: false,
    });
    steps.push(step("GET", "/api/logentry/imports", None, None));
    for p in [
        "/api/logentry/imports/1/undo",
        "/api/logentry/imports/1/undo",
        "/api/logentry/imports/2/undo",
        "/api/logentry/imports/3/undo",
        "/api/logentry/imports/999/undo",
        "/api/logentry/imports/4/undo",
        "/api/logentry/imports/5/undo",
    ] {
        steps.push(step("POST", p, None, None));
        steps.push(step("GET", "/api/logentry/imports", None, None));
    }
    // POST /api/qsos
    let rec = |call: &str, extra: &str| {
        format!(
            r#"{{"call":"{call}","qso_date":"20250605","time_on":"1200","band":"20m","mode":"FT8","freq":"14.074","station_callsign":"N0CALL","my_gridsquare":"DM79wa"{extra}}}"#
        )
    };
    steps.push(json_step("POST", "/api/qsos", &rec("K9API", "")));
    steps.push(json_step(
        "POST",
        "/api/qsos",
        &format!(
            "[{},{}]",
            rec("K9APJ", r#","name":5,"tx_pwr":null"#),
            rec("K9APK", "")
        ),
    ));
    steps.push(json_step(
        "POST",
        "/api/qsos",
        &rec(
            "K9OLD",
            r#","qso_date":"20210101","my_gridsquare":"FN42aa","station_callsign":"N0CALL""#,
        ),
    ));
    steps.push(json_step(
        "POST",
        "/api/qsos",
        &rec("K9NOGRID", r#","my_gridsquare":"AA00aa""#),
    ));
    steps.push(json_step("POST", "/api/qsos", &rec("N0CALL", "")));
    steps.push(json_step(
        "POST",
        "/api/qsos",
        &rec("K9FUT", r#","qso_date":"20300101""#),
    ));
    steps.push(json_step("POST", "/api/qsos", "[1]"));
    steps.push(json_step("POST", "/api/qsos", "{bad"));
    steps.push(step(
        "POST",
        "/api/qsos",
        Some("text/plain"),
        Some(&adif(&[&qso(
            "K9TXT",
            "20250605",
            "130000",
            &[("MY_GRIDSQUARE", "DM79wa"), ("STATION_CALLSIGN", "N0CALL")],
        )])),
    ));
    steps.push(step("POST", "/api/qsos", Some("text/plain"), Some("")));
    // refusals of the guard and unknown routes
    steps.push(Step {
        bare: true,
        ..json_step("POST", "/api/logentry", &entry(""))
    });
    steps.push(Step {
        bare: true,
        ..step("PUT", "/api/qsos/{{new}}", None, Some("{}"))
    });
    steps.push(step("POST", "/api/logentry/check/", None, None));
    steps.push(step("PUT", "/api/logentry", None, Some("{}")));
    steps.push(step("DELETE", "/api/qsos/abc", None, None));
    // (a body over 20 MB is answered 413 by both servers before they read it, so a client still sending sees the
    // connection reset: that is not something a request/answer comparison can hold steady)

    // input the review of the write model found it wrong on: text that is not ASCII, JSON numbers of every size,
    // lists where a number or a text is expected, digit-only ADIF field names, an import that once panicked halfway
    for body in [
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":14.074,"mode":"FT8","power":5,"rstSent":59,"name":12}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":1e21,"mode":"FT8"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":"7½","mode":"FT8"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":"€14","mode":"FT8"}"#,
        r#"{"call":"K1é","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8é","name":"Zoë 😀","comment":"é","state":"é","grid":"DM7é","power":"5é W"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8","power":"5\u0085w"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8","power":"5\u00a0W"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":[14.074],"mode":["FT8"]}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":9007199254740993,"mode":"FT8"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":-0,"mode":"FT8"}"#,
        r#"{"call":"K9TEST","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8","myGrid":"DM7é","profile":"hömé"}"#,
    ] {
        steps.push(json_step("POST", "/api/logentry/check", body));
        steps.push(json_step("POST", "/api/logentry", body));
    }
    for body in [
        r#"{"freq":"7½"}"#,
        r#"{"freq":"€14"}"#,
        r#"{"power":"5\u0085w"}"#,
        r#"{"power":5}"#,
        r#"{"name":12345678901234567890,"qth":1e21,"comment":0.1,"notes":[1,[2,null],"x"]}"#,
        r#"{"rig":{"a":1},"antenna":true,"state":"é"}"#,
        r#"{"call":"K1é"}"#,
        r#"{"time":"2025-06-10T12:00:00.5é"}"#,
        r#"{"time":"2100-01-01T00:00"}"#,
        r#"{"grid":"DM79é"}"#,
        r#"{"name":"Zoë 😀","qth":"é","notes":"é","rstSent":"5é9"}"#,
    ] {
        steps.push(json_step("PUT", "/api/logentry/{{new2}}", body));
        steps.push(json_step("PUT", "/api/qsos/{{new}}", body));
    }
    for body in [
        r#"{"ids":[{{new}}]}"#,
        r#"{"ids":[[{{new}}]]}"#,
        r#"{"ids":["{{new}}"," {{new2}} ",null,true,1e400]}"#,
        r#"{"ids":[[1,2],{},"0x10",false]}"#,
    ] {
        steps.push(json_step("POST", "/api/logentry/export", body));
    }
    steps.push(json_step(
        "POST",
        "/api/qsos",
        r#"[{"call":"K9NUM","qso_date":"20250605","time_on":1200,"band":"20m","mode":"FT8","freq":14.074,"station_callsign":"N0CALL","my_gridsquare":"DM79wa","9":"b","10":"a","name":9007199254740993,"app_x":[1,2]}]"#,
    ));
    #[allow(clippy::single_element_loop)]
    for lines in [
        // the panic.adi of the review: a frequency a character was cut out of, after a good record
        vec![
            qso(
                "K9PAN1",
                "20250605",
                "140000",
                &[("MY_GRIDSQUARE", "DM79wa"), ("STATION_CALLSIGN", "N0CALL")],
            ),
            qso(
                "K9PAN2",
                "20250605",
                "140100",
                &[
                    ("FREQ", "1é"),
                    ("MY_GRIDSQUARE", "DM79wa"),
                    ("STATION_CALLSIGN", "N0CALL"),
                ],
            ),
            qso(
                "K9PAN3",
                "20250605",
                "140200",
                &[
                    ("FREQ", "7½"),
                    ("MY_GRIDSQUARE", "DM79wa"),
                    ("STATION_CALLSIGN", "N0CALL"),
                ],
            ),
            qso(
                "K9PAN4",
                "20250605",
                "140300",
                &[
                    ("FREQ", "€14"),
                    ("MY_GRIDSQUARE", "DM79wa"),
                    ("STATION_CALLSIGN", "N0CALL"),
                ],
            ),
            qso(
                "K9PAN5",
                "20250605",
                "140400",
                &[
                    ("9", "x"),
                    ("10", "y"),
                    ("NAME", "Zoë 😀"),
                    ("MY_GRIDSQUARE", "DM79wa"),
                    ("STATION_CALLSIGN", "N0CALL"),
                ],
            ),
        ],
    ] {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        steps.push(step(
            "POST",
            "/api/import?name=odd.adi",
            Some("text/plain"),
            Some(&adif(&refs)),
        ));
        steps.push(step(
            "POST",
            "/api/qsos",
            Some("text/plain"),
            Some(&adif(&refs)),
        ));
    }
    steps.push(step("GET", "/api/logentry/imports", None, None));
    let mut statuses: BTreeMap<u16, usize> = BTreeMap::new();
    let (a_db, b_db) = (ts.db.clone(), rdb.clone());
    for (n, s) in steps.iter().enumerate() {
        // placeholders: ids, calls, and the side's own last-change time of a QSO
        let fills = |port: u16, upd: BTreeMap<String, String>| {
            let ids = ids.clone();
            let calls: BTreeMap<String, String> = ["new", "new2", "sent"]
                .iter()
                .map(|k| (k.to_string(), one(k)["call"].as_str().unwrap().to_string()))
                .collect();
            move |t: &str| {
                let _ = port;
                let mut t = t.to_string();
                for (k, v) in &ids {
                    t = t.replace(&format!("{{{{{k}}}}}"), &v.to_string());
                }
                for (k, v) in &calls {
                    t = t.replace(&format!("{{{{call:{k}}}}}"), v);
                }
                for (k, v) in &upd {
                    t = t.replace(&format!("{{{{UPDATED:{k}}}}}"), v);
                }
                t
            }
        };
        let mut upd_ts = BTreeMap::new();
        let mut upd_rs = BTreeMap::new();
        for k in ["new", "new2"] {
            if s.path.contains(&format!("UPDATED:{k}"))
                || s.body
                    .as_ref()
                    .is_some_and(|b| String::from_utf8_lossy(b).contains(&format!("UPDATED:{k}")))
            {
                upd_ts.insert(k.to_string(), updated(ts_port, client.clone(), id(k)).await);
                upd_rs.insert(k.to_string(), updated(rs_port, client.clone(), id(k)).await);
            }
        }
        let a = ask(&client, ts_port, s, &fills(ts_port, upd_ts)).await;
        let b = ask(&client, rs_port, s, &fills(rs_port, upd_rs)).await;
        if let Err(e) = same(s, &a, &b) {
            panic!(
                "step {n}: {e}\nTypeScript answered {}: {}",
                a.status,
                String::from_utf8_lossy(&a.body)
                    .chars()
                    .take(300)
                    .collect::<String>()
            );
        }
        *statuses.entry(a.status).or_default() += 1;
        compare_logs(&a_db, &b_db, &format!("step {n} ({} {})", s.method, s.path));
    }
    // two requests at once for the same new contact, on both servers: the TypeScript server takes one after the other,
    // and so must this one (one 200, one 409, one row)
    for i in 0..12u8 {
        let body = format!(
            r#"{{"call":"K9CC{}","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8","profile":"home"}}"#,
            (b'A' + i) as char
        );
        let st = json_step("POST", "/api/logentry", &body);
        let id = |t: &str| t.to_string();
        let ((t1, t2), (r1, r2)) = tokio::join!(
            async {
                tokio::join!(
                    ask(&client, ts_port, &st, &id),
                    ask(&client, ts_port, &st, &id)
                )
            },
            async {
                tokio::join!(
                    ask(&client, rs_port, &st, &id),
                    ask(&client, rs_port, &st, &id)
                )
            }
        );
        let mut want = [t1.status, t2.status];
        want.sort_unstable();
        let mut got = [r1.status, r2.status];
        got.sort_unstable();
        assert_eq!(want, [200, 409], "TypeScript, pair {i}");
        assert_eq!(
            got, want,
            "pair {i}: Rust answered {got:?}, TypeScript {want:?}"
        );
        compare_logs(&a_db, &b_db, &format!("concurrent pair {i}"));
    }
    eprintln!(
        "{} requests, every answer and every table alike; statuses {statuses:?}",
        steps.len()
    );
    assert!(
        statuses.get(&200).copied().unwrap_or(0) >= 30,
        "too few successes to mean much: {statuses:?}"
    );
    for st in [400u16, 403, 404, 409, 422] {
        assert!(
            statuses.contains_key(&st),
            "no request was answered {st}: {statuses:?}"
        );
    }
}

/// After a change the Rust server calls `POST /api/internal/kick-uploads` on the TypeScript server, with the shared token.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_kicks_the_uploads_and_a_read_does_not() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the kick test did NOT run");
        return;
    }
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let work = tempfile::tempdir().unwrap();
    let ts = start_ts(&work.path().join("ts"), false);
    let rdir = work.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&ts.db, &rdb).unwrap();
    // a stand-in for the TypeScript server that only writes down what it is asked
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = l.local_addr().unwrap().port();
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = l.accept().await else {
                return;
            };
            let s3 = s2.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                s3.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).to_string());
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\nconnection: close\r\n\r\n{\"ok\":true}\n").await;
            });
        }
    });
    let root = repo_root();
    let mk = |token: Option<&str>| {
        let mut env: std::collections::HashMap<String, String> = std::collections::HashMap::new();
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
            ("TZ", "America/Denver".to_string()),
            ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z".to_string()),
        ] {
            env.insert(k.into(), v);
        }
        if let Some(t) = token {
            env.insert("W1GIV_INTERNAL_TOKEN".into(), t.into());
        }
        Options {
            env,
            ts_url: format!("http://127.0.0.1:{mock_port}"),
            app_root: root.clone(),
        }
    };
    let client = reqwest::Client::new();
    let entry = r#"{"call":"K9KICK","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8"}"#;
    // with a token: a saved QSO kicks, a check and a read do not
    let (addr, _t) = serve(&mk(Some(TOKEN)), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    for (m, p, b) in [
        ("POST", "/api/logentry/check", entry),
        ("GET", "/api/logentry/ids", ""),
        ("POST", "/api/logentry", entry),
    ] {
        let r = client
            .request(m.parse().unwrap(), format!("http://{addr}{p}"))
            .header("X-W1GIV", "1")
            .header("Content-Type", "application/json")
            .body(b.to_string())
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{m} {p}: {}", r.status());
    }
    // the kicks only: the stand-in is also asked what it leaves to this server (`GET /api/internal/owns`)
    let kicks = || -> Vec<String> {
        let all = seen.lock().unwrap().clone();
        all.into_iter()
            .filter(|r| r.starts_with("POST /api/internal/kick-uploads "))
            .collect()
    };
    let got = kicks();
    assert_eq!(got.len(), 1, "one kick for one saved QSO: {got:?}");
    assert!(
        got[0]
            .to_lowercase()
            .contains(&format!("x-w1giv-internal: {TOKEN}")),
        "{}",
        got[0]
    );
    // a client that leaves while the log is busy does not drop what follows its write
    let lock = rusqlite::Connection::open(&rdb).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let body = entry.replace("K9KICK", "K9GONE");
    let mut gone = tokio::net::TcpStream::connect(addr).await.unwrap();
    gone.write_all(
        format!("POST /api/logentry HTTP/1.1\r\nHost: w1giv.example\r\nX-W1GIV: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
            .as_bytes(),
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    // closed with a reset, as a page that is torn down may
    gone.set_zero_linger().unwrap();
    drop(gone);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    lock.execute_batch("ROLLBACK").unwrap();
    // (a loaded machine takes its time: wait for both, up to 20 s)
    for _ in 0..200 {
        if kicks().len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let saved: i64 = lock
        .query_row("SELECT COUNT(*) FROM qsos WHERE call = 'K9GONE'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!((saved, kicks().len()), (1, 2), "saved, and its kick");
    // a failed save kicks nothing
    let r = client
        .post(format!("http://{addr}/api/logentry"))
        .header("X-W1GIV", "1")
        .header("Content-Type", "application/json")
        .body(r#"{"call":"x"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 422);
    assert_eq!(kicks().len(), 2);
    // without a token nothing is called, and the save still works
    let (addr2, _t2) = serve(&mk(None), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let r = client
        .post(format!("http://{addr2}/api/logentry"))
        .header("X-W1GIV", "1")
        .header("Content-Type", "application/json")
        .body(r#"{"call":"K9KICK2","when":"2025-06-10T12:00","freq":"14.074","mode":"FT8"}"#)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert_eq!(kicks().len(), 2);
}
