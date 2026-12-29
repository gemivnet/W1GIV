//! The fetches of the TypeScript server that no unit names, in the server that runs alone: the same requests, the same
//! rows, the same errors.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::{Data, Kind, dump_of};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use harness::root;
use std::collections::BTreeSet;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STATIONS: &str = "callsign: N0CALL\nstations:\n  - id: home\n    name: Home\n    grid: DM79wa\n    from: 2024-01-01\n    upload: true\n    tqsl_location: Home\n";

#[derive(Clone)]
struct Fake {
    /// How often the LoTW users list was asked for.
    lists: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    base: String,
    /// Path and query of everything asked, and whether it was refused.
    asked: Arc<Mutex<BTreeSet<String>>>,
    broken: Arc<Mutex<bool>>,
}

fn answer(path: &str, query: &str) -> (&'static str, String) {
    let fixture = |f: &str| std::fs::read_to_string(root().join("test/fixtures").join(f)).unwrap();
    match path {
        "/cty.csv" => (
            "text/csv",
            std::fs::read_to_string(root().join("rust/crates/core/src/cty_fallback.csv")).unwrap(),
        ),
        "/directory.csv" => ("text/csv", fixture("net-directory.csv")),
        "/hamfests.csv" => ("text/csv", fixture("hamfests.csv")),
        "/api/versioner/v1/titles.json" => (
            "application/json",
            r#"{"titles":[{"number":46},{"number":47,"up_to_date_as_of":"2026-02-03"}]}"#.into(),
        ),
        "/api/versioner/v1/full/2026-02-03/title-47.xml" => ("application/xml", part97()),
        "/lotw.csv" => (
            "text/csv",
            (0..10_010)
                .map(|i| format!("K{}A{i:05},2026-01-0{},00:00:00\n", i % 10, 1 + i % 9))
                .collect(),
        ),
        "/wspr" if query.contains("tx_loc") => (
            "application/json",
            r#"{"data":[[1767322800,14,"k1abc","FM18",["x"],-10,37],[1767322800,"14","K2DEF","FM19","w9xyz","-12",30],[1767322800,999,"K2DEF","FM19","W9XYZ",-12,30]]}"#
                .replace(r#"["x"]"#, r#""w1aaa""#),
        ),
        "/wspr" => (
            "application/json",
            r#"{"data":[[1767322800,14,"14097100","k1abc","FM18",-18,23],[1767322920,"7",7040100,"K2DEF",null,"-3","37"],[1767323040,99,"50294500","K3GHI","FN42",-20,23],[1767323160,99,1,"K4JKL","FM18",-20,23]]}"#
                .into(),
        ),
        _ => ("text/plain", String::new()),
    }
}

/// The fixture's few sections, with enough more for both servers to take it as the whole part.
fn part97() -> String {
    let xml = std::fs::read_to_string(root().join("test/fixtures/part97.xml")).unwrap();
    let more: String = (0..45)
        .map(|i| {
            format!(
                "<DIV8 N=\"97.{n}\" TYPE=\"SECTION\"><HEAD>§ 97.{n}   Invented &amp; numbered {i}.</HEAD>\
                 <P>(a) One <I>italic</I> word&#8212;and &#x201C;quotes&#x201D;.</P><P>(1) First.</P><P>(i) Roman.</P><P>(ii) Roman.</P>\
                 <P>(A) Capital.</P><P>(b) Back.<br/>Next</P><P>(h) Eight.</P><P>(i) Nine.</P><P>(aa) Double.</P>\
                 <NOTE><HED>Note:</HED><P>Text of the note.</P></NOTE>\
                 <DIV><TABLE><THEAD><TR><TH>Band</TH></TR></THEAD><TBODY><TR><TD><E T=\"03\">m</E></TD></TR></TBODY></TABLE></DIV>\
                 <CITA TYPE=\"N\">[Invented]</CITA></DIV8>",
                n = 900 + i
            )
        })
        .collect();
    let at = xml.rfind("</DIV6>").expect("a subpart");
    format!("{}{more}{}", &xml[..at], &xml[at..])
}

async fn fake() -> Fake {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let f = Fake {
        base: format!("http://{}", listener.local_addr().unwrap()),
        asked: Default::default(),
        broken: Default::default(),
        lists: Default::default(),
    };
    let me = f.clone();
    let app = axum::Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
        let me = me.clone();
        async move {
            let query = uri.query().unwrap_or_default();
            // the two WSPR queries differ by the times in them
            let what = if uri.path() == "/wspr" {
                format!("/wspr neighbors={}", query.contains("tx_loc"))
            } else {
                uri.path().to_string()
            };
            assert_eq!(headers[header::USER_AGENT], "w1giv-station-manager");
            if what == "/lotw.csv" {
                me.lists.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            me.asked.lock().unwrap().insert(what);
            let (kind, body) = answer(uri.path(), query);
            let status = if *me.broken.lock().unwrap() {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::OK
            };
            (status, [(header::CONTENT_TYPE, kind)], body)
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    f
}

fn env(f: &Fake) -> Vec<(&'static str, String)> {
    let b = &f.base;
    vec![
        ("W1GIV_CTY_URL", format!("{b}/cty.csv")),
        ("W1GIV_NET_DIRECTORY_CSV", format!("{b}/directory.csv")),
        ("W1GIV_HAMFEST_CSV", format!("{b}/hamfests.csv")),
        ("W1GIV_ECFR_URL", b.clone()),
        ("RIGS_WSPR_URL", format!("{b}/wspr")),
        ("W1GIV_WSPR_POLL", "on".into()),
        ("W1GIV_LOTW_USERS", "on".into()),
        ("W1GIV_LOTW_USERS_URL", format!("{b}/lotw.csv")),
        ("W1GIV_BACKGROUND_FIRST_MS", "50".into()),
        ("W1GIV_LOTW_FIRST_MS", "50".into()),
    ]
}

/// The tables the fetches write, without the times they were made at.
fn kept(d: &Data) -> Vec<(String, Vec<String>)> {
    let wanted = [
        "dxcc_cty",
        "nets_directory",
        "nets_hamfests",
        "nets_sources",
        "part97_meta",
        "part97_sections",
        "part97_subparts",
        "perf_wspr",
        "perf_wspr_ref",
        "digital_lotw",
    ];
    let c = d.db();
    let strip = |sql: &str| -> Vec<String> {
        let mut st = c.prepare(sql).unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let mut out: Vec<(String, Vec<String>)> = dump_of(&d.db_path())
        .into_iter()
        .filter(|(t, _)| wanted.contains(&t.as_str()))
        .filter(|(t, _)| !matches!(t.as_str(), "dxcc_cty" | "nets_sources" | "part97_meta"))
        .collect();
    out.push(("dxcc_cty".into(), strip("SELECT url || ' ' || length(text) || ' ' || COALESCE(last_modified, '-') FROM dxcc_cty")));
    out.push(("nets_sources".into(), strip("SELECT source || ' ' || COALESCE(error, '-') || ' ' || COALESCE(rows, '-') || ' ' || COALESCE(updated, '-') || ' ' || (ok_at IS NOT NULL) FROM nets_sources ORDER BY source")));
    out.push(("part97_meta".into(), strip("SELECT key || ' ' || CASE key WHEN 'as_of' THEN value WHEN 'error' THEN value ELSE '' END FROM part97_meta ORDER BY key")));
    out.sort();
    out
}

fn by_typescript(d: &Data, f: &Fake) {
    let status = Command::new("node")
        .args(["--import", "tsx"])
        .arg(root().join("rust/crates/server/tests/support/background-ts.ts"))
        .arg(d.db_path())
        .args([f.base.as_str(), "N0CALL", "DM79"])
        .current_dir(root())
        .envs(env(f))
        .status()
        .unwrap();
    assert!(status.success());
}

/// The server that runs alone, until `done` holds; then what it kept.
async fn by_rust(d: &Data, f: &Fake, done: impl Fn(&Data) -> bool) {
    let env = env(f);
    let more: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let run = d.start(Kind::Alone, &more).await;
    let end = Instant::now() + Duration::from_secs(60);
    while !done(d) {
        assert!(
            Instant::now() < end,
            "not kept: {:?}\n{}",
            kept(d),
            run.log_text()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    run.stop();
}

fn count(d: &Data, sql: &str) -> i64 {
    d.db().query_row(sql, [], |r| r.get(0)).unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_fetched_is_kept_as_the_typescript_server_keeps_it() {
    let f = fake().await;
    let ts = Data::new(Some(STATIONS));
    let rs = ts.copy();
    by_typescript(&ts, &f);
    let asked_by_ts = std::mem::take(&mut *f.asked.lock().unwrap());
    by_rust(&rs, &f, |d| {
        count(d, "SELECT count(*) FROM dxcc_cty") == 1
            && count(d, "SELECT count(*) FROM nets_sources") == 2
            && count(
                d,
                "SELECT count(*) FROM part97_meta WHERE key = 'fetched_at'",
            ) == 1
            && count(d, "SELECT count(*) FROM perf_wspr_ref") >= 2
            && count(d, "SELECT count(*) FROM digital_lotw") > 10_000
    })
    .await;
    assert_eq!(asked_by_ts, *f.asked.lock().unwrap(), "what was asked for");
    assert_eq!(
        f.lists.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "one by each server"
    );
    let (a, b) = (kept(&ts), kept(&rs));
    for ((t, x), (_, y)) in a.iter().zip(&b) {
        assert!(!x.is_empty(), "{t}: nothing to compare");
        assert_eq!(x, y, "{t}");
    }
    assert_eq!(a.len(), 10);
    // the Map page's heard days, from the spots the first run kept
    by_rust(&rs, &f, |d| {
        count(d, "SELECT count(*) FROM state WHERE k = 'heard.done'") == 1
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_that_fails_says_what_the_typescript_server_says() {
    let f = fake().await;
    *f.broken.lock().unwrap() = true;
    let ts = Data::new(Some(STATIONS));
    let rs = ts.copy();
    by_typescript_failing(&ts, &f);
    by_rust(&rs, &f, |d| {
        count(
            d,
            "SELECT count(*) FROM nets_sources WHERE error IS NOT NULL",
        ) == 2
            && count(d, "SELECT count(*) FROM part97_meta WHERE key = 'error'") == 1
            && d.db()
                .query_row("SELECT v FROM state WHERE k = 'perf.wspr'", [], |r| {
                    r.get::<_, String>(0)
                })
                .is_ok_and(|v| v.contains("wspr.live answered HTTP 500"))
    })
    .await;
    assert_eq!(kept(&ts), kept(&rs));
}

/// The same run, where the calls that throw are passed over as the server's timers pass them.
fn by_typescript_failing(d: &Data, f: &Fake) {
    let status = Command::new("node")
        .args(["--import", "tsx"])
        .arg(root().join("rust/crates/server/tests/support/background-ts.ts"))
        .arg(d.db_path())
        .args([f.base.as_str(), "N0CALL", "DM79", "failing"])
        .current_dir(root())
        .envs(env(f))
        .status()
        .unwrap();
    assert!(status.success());
}
