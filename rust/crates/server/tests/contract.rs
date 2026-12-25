//! The contract test: the TypeScript server and this one answer the same requests, on copies of one seeded invented
//! log, and every native route must answer exactly alike (status, headers that matter, and the body byte for byte
//! after decompression).
//!
//! `cargo test -p w1giv-server --test contract` needs `tsx` (the repository's node_modules). Without it the test fails;
//! set `W1GIV_SKIP_CONTRACT=1` to skip on purpose (say so in the report: nothing was proven).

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
        // the whole process group: tsx starts node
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

fn start_ts(work: &Path, services: bool) -> Ts {
    use std::os::unix::process::CommandExt;
    let root = repo_root();
    let tsx = root.join("node_modules/.bin/tsx");
    assert!(
        tsx.exists(),
        "tsx not found at {}: run `yarn install` in the repository, or set W1GIV_SKIP_CONTRACT=1",
        tsx.display()
    );
    let mut child = Command::new(tsx)
        .arg(root.join("rust/crates/server/tests/support/seed-and-serve.ts"))
        .arg(work)
        .current_dir(&root)
        .env("W1GIV_SEED_SERVICES", if services { "1" } else { "0" })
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
    let v: serde_json::Value = serde_json::from_slice(&line).unwrap_or_else(|e| {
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

#[derive(Debug)]
struct Answer {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn decode(encoding: Option<&str>, body: &[u8]) -> Vec<u8> {
    if body.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    match encoding {
        Some("gzip") => {
            flate2::read::GzDecoder::new(body)
                .read_to_end(&mut out)
                .unwrap();
        }
        Some("br") => {
            brotli::Decompressor::new(body, 4096)
                .read_to_end(&mut out)
                .unwrap();
        }
        _ => out = body.to_vec(),
    }
    out
}

struct Req<'a> {
    method: &'a str,
    path: &'a str,
    headers: &'a [(&'a str, &'a str)],
    body: Option<&'a str>,
}

fn get<'a>(path: &'a str) -> Req<'a> {
    Req {
        method: "GET",
        path,
        headers: &[],
        body: None,
    }
}

async fn ask(client: &reqwest::Client, port: u16, r: &Req<'_>) -> Answer {
    let mut b = client.request(
        r.method.parse().unwrap(),
        format!("http://127.0.0.1:{port}{}", r.path),
    );
    for (k, v) in r.headers {
        b = b.header(*k, *v);
    }
    if let Some(body) = r.body {
        b = b.body(body.to_string());
    }
    let res = b
        .send()
        .await
        .unwrap_or_else(|e| panic!("{} {} on {port}: {e}", r.method, r.path));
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
    let raw = res.bytes().await.unwrap().to_vec();
    let body = decode(headers.get("content-encoding").map(|s| s.as_str()), &raw);
    Answer {
        status,
        headers,
        body,
    }
}

/// Headers that legitimately differ between two answers to the same request.
const SKIP: [&str; 6] = [
    "date",
    "connection",
    "keep-alive",
    "content-length",
    "transfer-encoding",
    "x-powered-by",
];

fn same(r: &Req<'_>, ts: &Answer, rs: &Answer) -> Result<(), String> {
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
    let (a, b) = (keep(&ts.headers), keep(&rs.headers));
    if a != b {
        why.push(format!(
            "headers differ:\n  TypeScript {a:?}\n  Rust       {b:?}"
        ));
    }
    if ts.body != rs.body {
        let (x, y) = (
            String::from_utf8_lossy(&ts.body),
            String::from_utf8_lossy(&rs.body),
        );
        let at = x
            .bytes()
            .zip(y.bytes())
            .position(|(p, q)| p != q)
            .unwrap_or(x.len().min(y.len()));
        let from = at.saturating_sub(60);
        let cut = |s: &str| {
            s.get(from..(from + 160).min(s.len()))
                .unwrap_or("")
                .to_string()
        };
        why.push(format!(
            "body differs at byte {at} ({} vs {} bytes):\n  TypeScript …{}\n  Rust       …{}",
            ts.body.len(),
            rs.body.len(),
            cut(&x),
            cut(&y)
        ));
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(format!("{} {}: {}", r.method, r.path, why.join("\n")))
    }
}

fn skip() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_answers_exactly_like_typescript() {
    contract(false).await;
}

/// The same, with Club Log, HamQTH and World Radio League linked and a record of what was sent for a spread of QSOs.
#[tokio::test(flavor = "multi_thread")]
async fn rust_answers_exactly_like_typescript_with_the_log_services_linked() {
    contract(true).await;
}

async fn contract(services: bool) {
    if skip() {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the contract test did NOT run");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let ts = start_ts(&work.path().join("ts"), services);
    // the Rust server reads a copy of the same seeded log (and of the same data folder)
    let rdir = work.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&ts.db, &rdb).unwrap();
    // the log must be at the schema version this server reads, with the fingerprint the TypeScript server wrote
    {
        let c = rusqlite::Connection::open(&rdb).unwrap();
        assert_eq!(w1giv_server::schema::user_version(&c).unwrap(), 7);
        assert_eq!(
            w1giv_server::schema::schema_fingerprint(&c).unwrap(),
            "972c5b97a631702e",
            "the schema fingerprint of the seeded log"
        );
    }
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
        (
            "W1GIV_CONTESTS_FILE",
            ts.tmp.join("contests.rss").to_str().unwrap().to_string(),
        ),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z".to_string()),
        ("TZ", "America/Denver".to_string()),
        ("QRZ_LOGBOOKS", "home=0000-0000-0000-0001".to_string()),
        (
            "CLUBLOG_TOKEN",
            if services {
                "invented-clublog-token-0001"
            } else {
                ""
            }
            .to_string(),
        ),
        (
            "HAMQTH_API_KEY",
            if services {
                "invented-hamqth-key-0001"
            } else {
                ""
            }
            .to_string(),
        ),
        (
            "WRL_API_KEY",
            if services {
                "invented-wrl-key-0001"
            } else {
                ""
            }
            .to_string(),
        ),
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
        ts_url: format!("http://127.0.0.1:{}", ts.port),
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
    let ae =
        |v: &'static str| -> Vec<(&'static str, &'static str)> { vec![("Accept-Encoding", v)] };
    let gz = ae("gzip");
    let br = ae("br, gzip");

    let plain = [
        "/healthz",
        "/api/version",
        "/licenses",
        "/licenses/w1giv",
        "/api/stations",
        "/api/facets",
        "/api/status",
        "/api/contests",
        "/api/qsos",
        "/api/qsos?limit=5",
        "/api/qsos?limit=5&offset=3",
        "/api/qsos?limit=0",
        "/api/qsos?station=home",
        "/api/qsos?station=oldqth",
        "/api/qsos?station=nope",
        "/api/qsos?call=K1ABC",
        "/api/qsos?call=k1abd",
        "/api/qsos?band=20m",
        "/api/qsos?mode=ft8",
        "/api/qsos?mode=usb",
        "/api/qsos?q=100%25",
        "/api/qsos?q=test_town",
        "/api/qsos?q=pat",
        "/api/qsos?q=k1ab",
        "/api/qsos?q=%20",
        "/api/qsos?confirmed=true",
        "/api/qsos?confirmed=false",
        "/api/qsos?confirmed=1",
        "/api/qsos?lotw=in_lotw",
        "/api/qsos?lotw=new",
        "/api/qsos?lotw=not_for_upload",
        "/api/qsos?qrz=new",
        "/api/qsos?sort=qsl&confirmed=true",
        "/api/qsos?archive=false",
        "/api/qsos?ids=1,2,3",
        "/api/qsos?ids=",
        "/api/qsos?ids=x,2,-1,2.5",
        "/api/qsos?since=2025-01-01T00:00:00.000Z",
        "/api/qsos?until=2020-01-01",
        "/api/qsos?limit=abc",
        "/api/qsos?offset=-1",
        "/api/qsos?limit=1000000000",
        "/api/qsos?clublog=matched",
        "/api/qsos?clublog=unmatched",
        "/api/qsos?clublog=error",
        "/api/qsos?hamqth=matched",
        "/api/qsos?hamqth=unmatched",
        "/api/qsos?hamqth=error",
        "/api/qsos?wrl=uploaded",
        "/api/qsos?wrl=error",
        "/api/qsos?wrl=other",
        "/api/qsos/3",
        "/api/qsos/5",
        "/api/qsos/7",
        "/api/qsos/10",
        "/api/qsos/14",
        "/api/qsos/21",
        "/api/qsos/28",
        "/api/qsos?station=home&station=oldqth",
        "/api/qsos.adi",
        "/api/qsos.adi?station=home&limit=7",
        "/api/qsos.adi?internal=1&limit=7",
        "/api/qsos.adi?call=K1ABD",
        "/api/qsos.adi?call=K1ABC&internal=1",
        "/api/qsos/1",
        "/api/qsos/2",
        "/api/qsos/100",
        "/api/qsos/999999",
        "/api/qsos/0",
        "/api/qsos/abc",
        "/api/qsos/1/",
        "/api/qsos/1x",
        "/api/qsos//1",
        "/api/qsos/../healthz",
        "/api/qsos/%31",
        "/api/nonexistent",
        "/api/qsl/summary",
        "/",
        "/api/qsos?limit=%FF",
        "/api/qrz",
        "/api/clublog",
        "/api/hamqth",
        "/api/wrl",
        "/api/awards",
        "/api/awards?station=home",
        "/api/awards?station=oldqth",
        "/api/awards?station=all",
        "/api/awards?via=qrz",
        "/api/awards?via=both",
        "/api/awards?via=zzz&station=nope",
        "/api/awards/missing",
        "/api/awards/missing?station=oldqth",
        "/api/awards/place?call=W0ABC",
        "/api/awards/place?call=w0abd&grid=DM79",
        "/api/awards/place?call=W0ABD&grid=FN42",
        "/api/awards/place?call=KL7ABC",
        "/api/awards/place?call=KH6ABC",
        "/api/awards/place?call=G4ABC",
        "/api/awards/place?call=W4XYZ/P",
        "/api/awards/place?call=W4XYZ",
        "/api/awards/place",
        "/api/awards/place?call=%20",
        "/api/awards/detail?kind=dxcc&key=291&station=oldqth",
        "/api/awards/detail?kind=state&key=CO&station=oldqth",
        "/api/awards/detail?kind=zone&key=4&station=home",
        "/api/awards/detail?kind=grid&key=DM79&station=home&via=qrz",
        "/api/awards/detail?kind=dxcc&key=223&band=20m",
        "/api/awards/detail?kind=nope&key=1",
        "/api/awards/detail?kind=dxcc",
        "/api/awards/detail?kind=state&key=dc&station=home",
        "/api/awards/detail?kind=dxcc&key=291",
        "/api/grids",
        "/api/grids?station=home",
        "/api/grids?station=all",
        "/api/grids?station=oldqth",
        "/api/grids?station=nope",
        "/api/maps",
        "/api/maps?kind=grid",
        "/api/maps?kind=dxcc",
        "/api/maps?kind=cq",
        "/api/maps?kind=itu",
        "/api/maps?kind=state",
        "/api/maps?kind=bad",
        "/api/maps?kind=dxcc&station=all",
        "/api/maps?kind=cq&station=oldqth&via=lotw",
        "/api/maps?kind=state&via=qrz",
        "/api/maps?kind=state&via=all",
        "/api/maps?kind=itu&via=clublog",
        "/api/maps?kind=grid&via=zzz",
        "/api/maps?kind=dxcc&span=constructor",
        "/api/maps?kind=dxcc&span=1d&band=20m",
        "/api/maps?kind=cq&heard=",
        "/api/maps?kind=cq&heard=rx&station=home",
        "/api/maps?kind=cq&heard=zz",
        "/api/dxcc",
        "/api/dxcc/W1AW",
        "/api/dxcc/VP2E/W1AW",
        "/api/dxcc/IT9ABC",
        "/api/dxcc/k1abc/mm",
        "/api/dxcc/NOPE",
        "/api/dxcc/W1AW%20",
        "/api/dxcc/",
        "/api/dxcc/ABCDEFGHIJKLMNOPQRSTU",
        "/api/dxcc/@@",
        "/api/part97",
        "/api/part97/section/97.13",
        "/api/part97/section/97.221",
        "/api/part97/section/97.27-97.29",
        "/api/part97/section/97.999",
        "/api/part97/section/",
        "/api/part97/section/97.13/x",
        "/api/part97/search?q=control",
        "/api/part97/search?q=97.2",
        "/api/part97/search?q=a",
        "/api/part97/search",
        "/api/part97/search?q=station+control",
        "/api/part97/search?q=%C3%A9",
        "/api/part97/search?q=repeater",
        "/api/nets/directory",
        "/api/nets/directory?q=net",
        "/api/nets/directory?q=ZZZ",
        "/api/nets/directory?day=Mon",
        "/api/nets/directory?day=3",
        "/api/nets/directory?day=saturday",
        "/api/nets/directory?band=2m",
        "/api/nets/directory?band=70cm&day=sun",
        "/api/nets/directory?q=repeater&band=2M",
        "/api/nets/mine",
        "/api/nets/checkins",
        "/api/nets/checkins?limit=2",
        "/api/nets/checkins?limit=0",
        "/api/nets/checkins?limit=5000",
        "/api/nets/checkins?limit=1.5",
        "/api/nets/checkins?limit=abc",
        "/api/nets/checkins?source=mine&ref=1",
        "/api/nets/checkins?source=directory",
        "/api/nets/checkins?source=mine&ref=99",
        "/api/hamfests",
        "/api/hamfests?upcoming=1",
        "/api/hamfests?upcoming=true",
        "/api/hamfests?upcoming=0",
        "/api/nets/next",
        "/api/nets/next?limit=1",
        "/api/nets/next?limit=100",
        "/api/nets/next?limit=0",
        "/api/nets/next?limit=x",
        "/api/nets/next?all=1",
        "/api/nets/next?all=1&limit=50",
        "/api/nets/next?limit=-2",
        "/api/nets/calendar?from=2025-06-09&to=2025-06-15",
        "/api/nets/calendar?from=2025-06-09",
        "/api/nets/calendar?to=2025-06-20",
        "/api/nets/calendar?from=2025-06-20&to=2025-06-09",
        "/api/nets/calendar?view=month",
        "/api/nets/calendar",
        "/api/nets/calendar?from=2025-12-20&to=2026-01-05",
        "/api/nets/calendar?from=2026-03-01&to=2026-03-31",
        "/api/nets/calendar?from=2025-03-01&to=2026-12-31",
        "/api/nets/calendar?from=bad&to=2025-06-09",
        "/api/nets/calendar?from=2025-07-01&to=2025-09-30",
        "/api/nets/calendar?from=2026-07-25&to=2026-08-05",
        "/api/nets/calendar?view=month&from=2025-06-01",
        "/api/nets/calendar?view=month&to=2025-08-10",
        "/api/lookup/W1AW",
        "/api/lookup/K1ABC",
        "/api/lookup/k1abc",
        "/api/lookup/VP2E/W1AW",
        "/api/lookup/K1ABC/P",
        "/api/lookup/K1ABC/MM",
        "/api/lookup/VE3XYZ",
        "/api/lookup/JA1ZZZ",
        "/api/lookup/DL1ABC/QRP",
        "/api/lookup/AB",
        "/api/lookup/ABC",
        "/api/lookup/K1ABC%2FP",
        "/api/lookup/K1AB%20C",
        "/api/lookup/%E9",
        "/api/lookup/",
        "/api/lookup/K1ABC?refresh=0",
        "/api/lookup/N0CALL",
        "/api/lookup/KH6ABC",
        "/api/lookup/KL7ABC",
        "/api/lookup/AAAAAAAAAAAAAAAAAAAA1",
        "/api/lookup/123",
        "/api/lookup/5B4ABC",
    ];
    let mut failures = vec![];
    let mut checked = 0;
    let mut variants: Vec<(String, Vec<(&str, &str)>)> = vec![];
    for p in plain {
        variants.push((p.to_string(), vec![]));
        variants.push((p.to_string(), gz.clone()));
    }
    for p in [
        "/api/qsos?limit=200",
        "/api/qsos.adi?limit=200",
        "/api/stations",
        "/api/contests",
        "/licenses",
    ] {
        variants.push((p.to_string(), br.clone()));
        variants.push((p.to_string(), ae("identity")));
        variants.push((p.to_string(), ae("br;q=0, gzip;q=0")));
        variants.push((p.to_string(), ae("*")));
    }
    for (p, h) in &variants {
        let r = Req {
            method: "GET",
            path: p,
            headers: h,
            body: None,
        };
        let a = ask(&client, ts.port, &r).await;
        let b = ask(&client, addr.port(), &r).await;
        checked += 1;
        if let Err(e) = same(&r, &a, &b) {
            failures.push(format!("{e}\n  (request headers {h:?})"));
        }
    }
    // conditional requests: the tag of an answer answers the next with 304, on both
    for p in [
        "/api/qsos?limit=200",
        "/api/stations",
        "/api/qsos.adi?limit=50",
    ] {
        let first = ask(
            &client,
            ts.port,
            &Req {
                method: "GET",
                path: p,
                headers: &gz,
                body: None,
            },
        )
        .await;
        let tag = first.headers.get("etag").cloned().unwrap_or_default();
        for t in [
            tag.clone(),
            "*".to_string(),
            "W/\"nope\"".to_string(),
            format!("W/\"x\", {tag}"),
        ] {
            let h = [("Accept-Encoding", "gzip"), ("If-None-Match", t.as_str())];
            let r = Req {
                method: "GET",
                path: p,
                headers: &h,
                body: None,
            };
            let a = ask(&client, ts.port, &r).await;
            let b = ask(&client, addr.port(), &r).await;
            checked += 1;
            if let Err(e) = same(&r, &a, &b) {
                failures.push(format!("{e}\n  (If-None-Match {t})"));
            }
        }
    }
    // HEAD, the guard, methods that are not GET (proxied), a host that is not allowed
    let probes: Vec<Req> = vec![
        Req {
            method: "HEAD",
            path: "/api/stations",
            headers: &[],
            body: None,
        },
        Req {
            method: "HEAD",
            path: "/api/qsos?limit=300",
            headers: &[("Accept-Encoding", "gzip")],
            body: None,
        },
        Req {
            method: "HEAD",
            path: "/healthz",
            headers: &[],
            body: None,
        },
        Req {
            method: "GET",
            path: "/api/qsos",
            headers: &[("Sec-Fetch-Site", "cross-site")],
            body: None,
        },
        Req {
            method: "GET",
            path: "/licenses",
            headers: &[("Sec-Fetch-Site", "cross-site")],
            body: None,
        },
        Req {
            method: "GET",
            path: "/api/stations",
            headers: &[("Sec-Fetch-Site", "same-origin")],
            body: None,
        },
        Req {
            method: "POST",
            path: "/api/qsos",
            headers: &[],
            body: Some("{}"),
        },
        Req {
            method: "POST",
            path: "/api/qsos",
            headers: &[("X-W1GIV", "1"), ("Origin", "http://evil.example")],
            body: Some("{}"),
        },
        Req {
            method: "DELETE",
            path: "/api/qsos/1",
            headers: &[],
            body: None,
        },
        Req {
            method: "OPTIONS",
            path: "/api/qsos",
            headers: &[],
            body: None,
        },
        Req {
            method: "GET",
            path: "/api/qsos?limit=2",
            headers: &[("Host", "localhost:1234")],
            body: None,
        },
    ];
    for r in &probes {
        let a = ask(&client, ts.port, r).await;
        let b = ask(&client, addr.port(), r).await;
        checked += 1;
        if let Err(e) = same(r, &a, &b) {
            failures.push(e);
        }
    }
    // the same request again after a write that goes through the proxy to the TypeScript server's copy would differ
    // (the two logs are separate copies), so no write is sent here: writes are never native in this phase.
    let _ = get("/");
    // and the routes really are served here: with the TypeScript server unreachable they still answer, and everything
    // else is a 502
    let o2 = Options {
        ts_url: "http://127.0.0.1:9".into(),
        ..o.clone()
    };
    let (alone, _t2) = serve(&o2, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    for p in [
        "/healthz",
        "/api/version",
        "/licenses",
        "/licenses/w1giv",
        "/api/stations",
        "/api/facets",
        "/api/status",
        "/api/contests",
        "/api/qsos?limit=3",
        "/api/part97",
        "/api/part97/search?q=control",
        "/api/qsos.adi?limit=3",
        "/api/nets/directory",
        "/api/nets/mine",
        "/api/nets/checkins",
        "/api/hamfests",
        "/api/nets/next",
        "/api/nets/calendar?from=2025-06-09&to=2025-06-15",
        "/api/lookup/K1ABC",
        "/api/qsos/1",
        "/api/qsos/999999",
    ] {
        let a = ask(&client, alone.port(), &get(p)).await;
        assert!(
            a.status == 200 || a.status == 404,
            "{p} is not served natively: {}",
            a.status
        );
        assert_ne!(a.status, 502, "{p}");
    }
    assert_eq!(
        ask(&client, alone.port(), &get("/api/solar")).await.status,
        502
    );
    // the seeded nets are not empty, so the comparison above compared something
    let json = |p: &'static str| {
        let c = client.clone();
        let port = alone.port();
        async move {
            serde_json::from_slice::<serde_json::Value>(&ask(&c, port, &get(p)).await.body).unwrap()
        }
    };
    let dir = json("/api/nets/directory").await;
    assert!(dir["nets"].as_array().unwrap().len() >= 8, "{dir}");
    assert!(json("/api/nets/mine").await.as_array().unwrap().len() >= 6);
    assert!(json("/api/nets/checkins").await.as_array().unwrap().len() >= 6);
    assert!(
        json("/api/hamfests").await["hamfests"]
            .as_array()
            .unwrap()
            .len()
            >= 5
    );
    assert!(
        json("/api/nets/next?limit=50")
            .await
            .as_array()
            .unwrap()
            .len()
            >= 5
    );
    let cal = json("/api/nets/calendar?from=2025-06-09&to=2025-06-22").await;
    let kinds: std::collections::BTreeSet<&str> = cal["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains("directory") && kinds.contains("mine"),
        "{kinds:?}"
    );
    assert!(
        cal["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["checkedIn"].is_object())
    );
    let l = json("/api/lookup/VP2E/W1AW").await;
    assert_eq!(l["homeCall"], "W1AW", "{l}");
    let n: serde_json::Value = serde_json::from_slice(
        &ask(&client, alone.port(), &get("/api/qsos?limit=1000"))
            .await
            .body,
    )
    .unwrap();
    assert!(
        n.as_array().unwrap().len() > 100,
        "the seeded log is not empty"
    );
    assert!(
        failures.is_empty(),
        "{} of {checked} requests differ:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    eprintln!("contract: {checked} requests, identical");
}
