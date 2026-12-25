//! NanoVNA scans, TypeScript against Rust, over invented scans (`tests/support/vna-cases.ts`).
//!
//! `the_analysis_and_the_changes_are_the_same`: the TypeScript writes down what it answers for every seeded scan and
//! for a list of changes (`vna-diff.ts`); the Rust functions must give the same bytes and leave the same tables.
//! `W1GIV_VNA_SEED`, `W1GIV_VNA_SCANS`, `W1GIV_VNA_CHANGES` pick another run.
//!
//! `the_http_routes_answer_alike`: both servers on copies of one log; the Rust one has no server behind it, so a
//! route it does not answer itself shows as 502.
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips both (nothing is proven then).

#[path = "support/harness.rs"]
mod harness;

use harness::{compare_dbs, first_line, mask, root, support};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use w1giv_server::routes::{Req, vna};
use w1giv_server::{Options, serve};

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

struct Group(Child);
impl Drop for Group {
    fn drop(&mut self) {
        // only the process group this test started
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

fn tsx(script: &str, args: &[String]) -> (Group, Value) {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join(script))
        .args(args)
        .current_dir(root())
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start tsx");
    let v = first_line(&mut child);
    (Group(child), v)
}

fn first_difference(a: &str, b: &str) -> String {
    let at = a
        .bytes()
        .zip(b.bytes())
        .position(|(p, q)| p != q)
        .unwrap_or(a.len().min(b.len()));
    let from = at.saturating_sub(120);
    let cut = |t: &str| {
        String::from_utf8_lossy(&t.as_bytes()[from.min(t.len())..(at + 160).min(t.len())])
            .into_owned()
    };
    format!(
        "at byte {at}:\n  TypeScript …{}\n  Rust       …{}",
        cut(a),
        cut(b)
    )
}

fn env_num(k: &str, d: usize) -> usize {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(d)
}

fn req(method: &str, path: &str, query: &str) -> Req {
    Req {
        method: method.parse().unwrap(),
        path: path.into(),
        query: form_urlencoded::parse(query.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
    }
}

fn options(work: &Path, db: &Path, ts_port: u16) -> Options {
    let mut env: HashMap<String, String> = HashMap::new();
    for (k, v) in [
        ("W1GIV_DATA", work.to_str().unwrap().to_string()),
        ("W1GIV_DB", db.to_str().unwrap().to_string()),
        (
            "W1GIV_STATIONS",
            root()
                .join("test/fixtures/stations.yaml")
                .to_str()
                .unwrap()
                .to_string(),
        ),
        ("TZ", "UTC".to_string()),
    ] {
        env.insert(k.into(), v);
    }
    Options {
        env,
        ts_url: format!("http://127.0.0.1:{ts_port}"),
        app_root: root(),
    }
}

#[test]
fn the_analysis_and_the_changes_are_the_same() {
    if skipped() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("diff");
    let (seed, scans, changes) = (
        env_num("W1GIV_VNA_SEED", 1),
        env_num("W1GIV_VNA_SCANS", 1200),
        env_num("W1GIV_VNA_CHANGES", 800),
    );
    let args = [
        work.to_str().unwrap().to_string(),
        seed.to_string(),
        "40".to_string(),
        scans.to_string(),
        changes.to_string(),
    ];
    let (_ts, _ready) = tsx("vna-diff.ts", &args);
    // the script writes its file before the ready line
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(work.join("expected.json")).unwrap())
            .unwrap();
    let before = work.join("b.sqlite");
    let c = Connection::open(&before).unwrap();
    c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();

    // reads
    let mut forwarded = vec![];
    let mut wrong = vec![];
    for s in expected["scans"].as_array().unwrap() {
        let id = s["id"].as_i64().unwrap();
        assert_eq!(s["status"], 200, "TypeScript could not read scan {id}");
        let Some((analysis, s1p)) = vna::scan_texts(&c, id) else {
            forwarded.push(id);
            continue;
        };
        for (name, ts, rs) in [
            ("analysis", s["analysis"].as_str().unwrap(), &analysis),
            (".s1p", s["s1p"].as_str().unwrap(), &s1p),
        ] {
            if ts != rs {
                wrong.push(format!("scan {id} {name} {}", first_difference(ts, rs)));
            }
        }
    }
    let n = expected["scans"].as_array().unwrap().len();
    println!(
        "{n} scans: {} analyses and .s1p files differ, {} passed on",
        wrong.len(),
        forwarded.len()
    );
    assert!(
        wrong.is_empty(),
        "{} differ, first: {}",
        wrong.len(),
        wrong[0]
    );
    assert!(forwarded.is_empty(), "passed on: {forwarded:?}");
    assert_eq!(n, scans);

    // the calibration maths
    let (mut maths, mut problems) = (0, 0);
    for m in expected["maths"].as_array().unwrap() {
        use w1giv_core::vna::cal;
        use w1giv_core::vna::js::{J, nums};
        let scan = |v: &Value| {
            let list = |k: &str| -> Vec<f64> {
                v[k].as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap())
                    .collect()
            };
            cal::Scan {
                f: list("f"),
                re: list("re"),
                im: list("im"),
            }
        };
        let text = |s: &cal::Scan| {
            J::Obj(vec![
                ("f".into(), nums(s.f.clone())),
                ("re".into(), nums(s.re.clone())),
                ("im".into(), nums(s.im.clone())),
            ])
            .text()
        };
        let (open, short, load, raw) = (
            scan(&m["open"]),
            scan(&m["short"]),
            scan(&m["load"]),
            scan(&m["raw"]),
        );
        let t = cal::solve_cal(&open, &short, &load);
        let terms = J::Obj(
            [
                ("f", &t.f),
                ("e00re", &t.e00re),
                ("e00im", &t.e00im),
                ("e11re", &t.e11re),
                ("e11im", &t.e11im),
                ("dere", &t.dere),
                ("deim", &t.deim),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), nums(v.clone())))
            .collect(),
        )
        .text();
        assert_eq!(m["terms"].as_str().unwrap(), terms);
        assert_eq!(
            m["corrected"].as_str().unwrap(),
            text(&cal::correct(&raw, &t))
        );
        let reads: Vec<cal::Scan> = m["reads"].as_array().unwrap().iter().map(scan).collect();
        assert_eq!(m["combined"].as_str().unwrap(), text(&cal::combine(&reads)));
        let p: Vec<&str> = m["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert_eq!(p, cal::check_standards([&open, &short, &load]));
        problems += p.len();
        maths += 1;
    }
    for d in expected["described"].as_array().unwrap() {
        let n = |k: &str| d[k].as_f64().unwrap();
        assert_eq!(
            d["text"].as_str().unwrap(),
            w1giv_core::vna::cal::describe_sweep(n("start"), n("stop"), n("points"))
        );
    }
    println!("{maths} calibrations solved alike ({problems} standards problems)");

    // changes
    let (mut done, mut refused, mut passed) = (0, 0, BTreeMap::new());
    for (i, (op, ts)) in expected["ops"]
        .as_array()
        .unwrap()
        .iter()
        .zip(expected["answers"].as_array().unwrap())
        .enumerate()
    {
        let s = |k: &str| op[k].as_str().unwrap();
        let r = req(s("method"), s("path"), s("query"));
        assert!(vna::is_write(&r));
        let ts_status = ts["status"].as_u64().unwrap() as u16;
        let ts_text = ts["text"].as_str().unwrap();
        match vna::change_text(&c, &r, op["ct"].as_str(), s("body").as_bytes()) {
            Some((status, text)) => {
                assert_eq!(
                    (ts_status, mask(ts_text)),
                    (status, mask(&text)),
                    "change {i}: {op}"
                );
                if status == 200 {
                    done += 1
                } else {
                    refused += 1
                }
            }
            None => {
                assert_ne!(
                    ts_status, 200,
                    "change {i} was passed on though TypeScript did it: {op}"
                );
                *passed.entry(format!("{ts_status} {ts_text}")).or_insert(0) += 1;
            }
        }
    }
    println!("changes: {done} done alike, {refused} refused alike, passed on: {passed:?}");
    drop(c);
    compare_dbs(&work.join("a.sqlite"), &before, &[]).unwrap();
}

/// (method, path, headers, body).
type Change = (
    &'static str,
    String,
    Vec<(&'static str, &'static str)>,
    &'static str,
);

struct Answer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

async fn ask(
    client: &reqwest::Client,
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Answer {
    let mut b = client.request(
        method.parse().unwrap(),
        format!("http://127.0.0.1:{port}{path}"),
    );
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    if let Some(body) = body {
        b = b.body(body.to_string());
    }
    let res = b
        .send()
        .await
        .unwrap_or_else(|e| panic!("{method} {path} on {port}: {e}"));
    let status = res.status().as_u16();
    let headers = res
        .headers()
        .iter()
        .filter(|(k, _)| {
            ![
                "date",
                "connection",
                "keep-alive",
                "transfer-encoding",
                "content-length",
            ]
            .contains(&k.as_str())
        })
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    let body = res.bytes().await.unwrap().to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_http_routes_answer_alike() {
    if skipped() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let tsdir = tmp.path().join("ts");
    let (_ts, ready) = tsx("vna-serve.ts", &[tsdir.to_str().unwrap().to_string()]);
    let ts_port = ready["port"].as_u64().unwrap() as u16;
    let ts_db = std::path::PathBuf::from(ready["db"].as_str().unwrap());
    let rdir = tmp.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&ts_db, &rdb).unwrap();
    // nothing behind the Rust server: what it passes on is a 502
    // a port nothing listens on: one that was free a moment ago is soon another test's server
    let dead = 9;
    let (addr, _task) = serve(&options(&rdir, &rdb, dead), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = reqwest::Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .build()
        .unwrap();

    let ids: Vec<i64> = ready["scans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    let ant: Vec<i64> = ready["antennas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    let app = [("x-w1giv", "1"), ("content-type", "application/json")];
    let mut reads = vec![
        "/api/vna/profiles".to_string(),
        "/api/vna/scans".to_string(),
        "/api/vna/scans?antenna=zzz".to_string(),
        "/api/vna/scans/999999".to_string(),
        "/api/vna/scans/999999.s1p".to_string(),
    ];
    reads.extend(ant.iter().map(|a| format!("/api/vna/scans?antenna={a}")));
    for id in ids.iter().take(12) {
        reads.push(format!("/api/vna/scans/{id}"));
        reads.push(format!("/api/vna/scans/{id}.s1p"));
    }
    let mut asked = 0;
    let check = |method: &str, path: &str, a: &Answer, b: &Answer| {
        assert_eq!(a.status, b.status, "{method} {path}");
        let (x, y) = (
            mask(&String::from_utf8_lossy(&a.body)),
            mask(&String::from_utf8_lossy(&b.body)),
        );
        // compressed bytes differ with the library; they are unpacked below
        if !a.headers.contains_key("content-encoding") {
            assert!(x == y, "{method} {path} {}", first_difference(&x, &y));
        }
        // a body with a time of its own (made a few milliseconds apart) has a tag of its own
        let (mut ah, mut bh) = (a.headers.clone(), b.headers.clone());
        if a.body != b.body && x == y {
            ah.remove("etag");
            bh.remove("etag");
        }
        assert_eq!(ah, bh, "{method} {path}");
    };
    for path in &reads {
        let mut tag = None;
        for (method, headers) in [
            ("GET", vec![]),
            ("HEAD", vec![]),
            ("GET", vec![("accept-encoding", "gzip")]),
            ("GET", vec![("sec-fetch-site", "cross-site")]),
        ] {
            let a = ask(&client, ts_port, method, path, &headers, None).await;
            let b = ask(&client, addr.port(), method, path, &headers, None).await;
            check(method, path, &a, &b);
            asked += 1;
            if tag.is_none() {
                tag = a.headers.get("etag").cloned();
            }
        }
        if let Some(t) = tag {
            let h = [("if-none-match", t.as_str())];
            let a = ask(&client, ts_port, "GET", path, &h, None).await;
            let b = ask(&client, addr.port(), "GET", path, &h, None).await;
            assert_eq!(a.status, 304);
            check("GET (etag)", path, &a, &b);
            asked += 1;
        }
    }

    let (a0, s0, s1) = (ant[0], ids[0], ids[1]);
    let writes: Vec<Change> = vec![
        (
            "PUT",
            format!("/api/vna/profiles/{a0}"),
            app.to_vec(),
            r#"{"template":"tv"}"#,
        ),
        (
            "PUT",
            format!("/api/vna/profiles/{a0}"),
            app.to_vec(),
            r#"{"profile":{"z0":75,"markers":[14.1],"coax":{"lengthFt":"60"}}}"#,
        ),
        (
            "PUT",
            format!("/api/vna/profiles/{a0}"),
            app.to_vec(),
            r#"{"profile":{"bands":["11m"]}}"#,
        ),
        ("PUT", "/api/vna/profiles/999999".into(), app.to_vec(), "{}"),
        (
            "PUT",
            format!("/api/vna/profiles/{a0}"),
            vec![("content-type", "application/json")],
            "{}",
        ),
        (
            "PUT",
            format!("/api/vna/profiles/{a0}"),
            vec![("x-w1giv", "1"), ("origin", "http://elsewhere.example")],
            "{}",
        ),
        (
            "DELETE",
            format!("/api/vna/profiles/{}", ant[1]),
            app.to_vec(),
            "",
        ),
        (
            "POST",
            format!("/api/vna/scans/{s0}/baseline"),
            app.to_vec(),
            "{}",
        ),
        (
            "POST",
            "/api/vna/scans/999999/baseline".into(),
            app.to_vec(),
            "{}",
        ),
        ("DELETE", format!("/api/vna/scans/{s0}"), app.to_vec(), ""),
        ("DELETE", format!("/api/vna/scans/{s0}"), app.to_vec(), ""),
        (
            "POST",
            format!("/api/vna/import?antenna={a0}&name=a.s1p&location=Junction"),
            vec![("x-w1giv", "1"), ("content-type", "text/plain")],
            "# MHz S RI R 50\n7 0.1 0.2\n7.1 0.2 0.1\n7.2 0.3 0\n",
        ),
        (
            "POST",
            format!("/api/vna/import?antenna={a0}"),
            app.to_vec(),
            r#"{"importKey":"once","taken":"2025-05-05T05:05:05Z","sweeps":[{"name":"w","f":[1000000,2000000],"re":[0.5,0.25],"im":[0,0.000001]}]}"#,
        ),
        (
            "POST",
            format!("/api/vna/import?antenna={a0}"),
            app.to_vec(),
            r#"{"importKey":"once","sweeps":[]}"#,
        ),
        ("POST", "/api/vna/import".into(), app.to_vec(), "{}"),
    ];
    for (method, path, headers, body) in &writes {
        let a = ask(&client, ts_port, method, path, headers, Some(body)).await;
        let b = ask(&client, addr.port(), method, path, headers, Some(body)).await;
        check(method, path, &a, &b);
        asked += 1;
        compare_dbs(&ts_db, &rdb, &[]).unwrap_or_else(|e| panic!("after {method} {path}: {e}"));
    }
    // the reads agree after the changes too
    for path in [
        format!("/api/vna/scans/{s1}"),
        "/api/vna/scans".into(),
        "/api/vna/profiles".into(),
    ] {
        let a = ask(&client, ts_port, "GET", &path, &[], None).await;
        let b = ask(&client, addr.port(), "GET", &path, &[], None).await;
        check("GET", &path, &a, &b);
        asked += 1;
    }

    // the routes that are the TypeScript server's, and what this one does not answer exactly: passed on, nothing written
    let kept = tmp.path().join("kept.sqlite");
    Connection::open(&rdb)
        .unwrap()
        .execute("VACUUM INTO ?", [kept.to_str().unwrap()])
        .unwrap();
    let put = format!("/api/vna/profiles/{a0}");
    let import = format!("/api/vna/import?antenna={a0}");
    for (method, path, body) in [
        ("GET", "/api/vna/status", ""),
        ("GET", "/api/vna/job", ""),
        ("POST", "/api/vna/agent", r#"{"present":false}"#),
        ("POST", "/api/vna/agent/result", "{}"),
        ("POST", "/api/vna/calibrate", r#"{"standard":"open"}"#),
        ("POST", "/api/vna/calibrate/cancel", "{}"),
        ("POST", "/api/vna/measure", r#"{"antenna":1}"#),
        ("POST", "/api/vna/live", r#"{"antenna":1}"#),
        ("PUT", put.as_str(), r#"{"template":"constructor"}"#),
        ("PUT", put.as_str(), "{not json"),
        // a time only JavaScript's looser date reader takes
        (
            "POST",
            import.as_str(),
            r#"{"taken":"2025-04-02 about noon","sweeps":[{"f":[1]}]}"#,
        ),
        // two sweeps of one name break the table's key after the scan's row is in: it must not stay
        (
            "POST",
            import.as_str(),
            r#"{"sweeps":[{"name":"w","f":[1]},{"name":"w","f":[1]}]}"#,
        ),
    ] {
        let b = ask(
            &client,
            addr.port(),
            method,
            path,
            &app,
            (!body.is_empty()).then_some(body),
        )
        .await;
        assert_eq!(b.status, 502, "{method} {path} should be passed on");
    }
    compare_dbs(&kept, &rdb, &[]).unwrap();
    println!("{asked} requests answered alike over HTTP");
}
