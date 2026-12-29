//! `w1giv <command>` against the same words given to `w1giv-server`: each on its own copy of the same data folder, the
//! same output, exit code and log. LoTW and the helper are stand-ins; nothing leaves this machine. Invented data only.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::{Data, dump_of};
use axum::http::Uri;
use harness::root;
use regex::Regex;
use std::process::Command;

async fn lotw() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(|uri: Uri| async move {
        if uri.path().ends_with("upload") {
            "<!-- .UPL. accepted -->".to_string()
        } else {
            std::fs::read_to_string(root().join("test/fixtures/lotw-report.adi")).unwrap()
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

struct Said {
    code: i32,
    out: String,
    err: String,
}

/// The times, and the folder the run was in.
fn plain(text: &str, d: &Data) -> String {
    let times = Regex::new(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d(:\d\d(\.\d+)?)?Z?").unwrap();
    let text = text.replace(&d.path(), "<dir>");
    times.replace_all(&text, "<time>").into_owned()
}

fn said(d: &Data, mut c: Command, env: &[(&str, String)]) -> Said {
    let o = c
        .current_dir(root())
        .env_clear()
        .envs(d.env())
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .output()
        .unwrap();
    Said {
        code: o.status.code().unwrap_or(-1),
        out: plain(&String::from_utf8_lossy(&o.stdout), d),
        err: plain(&String::from_utf8_lossy(&o.stderr), d)
            .lines()
            // node's own notes, and the Rust server's log lines
            .filter(|l| !l.contains("ExperimentalWarning") && !l.contains("--trace-warnings"))
            .map(|l| format!("{l}\n"))
            .collect(),
    }
}

fn ts(d: &Data, words: &[&str], env: &[(&str, String)]) -> Said {
    let mut c = Command::new("node");
    c.args(["--import", "tsx", "src/cli.ts"]).args(words);
    said(d, c, env)
}

fn rs(d: &Data, words: &[&str], env: &[(&str, String)]) -> Said {
    let mut c = Command::new(env!("CARGO_BIN_EXE_w1giv-server"));
    c.args(words);
    said(d, c, env)
}

/// Every row of the log without the times.
fn rows(d: &Data) -> Vec<(String, Vec<String>)> {
    dump_of(&d.db_path())
        .into_iter()
        .map(|(t, rows)| {
            // an import's mark of a new row is a hash over the time it was made
            let hash = Regex::new(r"[0-9a-f]{40}").unwrap();
            let rows = rows
                .iter()
                .map(|r| {
                    let r = plain(r, d);
                    match t.as_str() {
                        "log_import_rows" => hash.replace_all(&r, "<hash>").into_owned(),
                        _ => r,
                    }
                })
                .collect();
            (t, rows)
        })
        .filter(|(t, _)| !matches!(t.as_str(), "part97_meta" | "sats_meta"))
        .collect()
}

fn same_rows(a: &Data, b: &Data, words: &[&str]) {
    for ((t, x), (_, y)) in rows(a).iter().zip(&rows(b)) {
        let at = x
            .iter()
            .zip(y)
            .position(|(x, y)| x != y)
            .unwrap_or(x.len().min(y.len()));
        assert!(
            x == y,
            "{words:?}: table {t}, {} rows against {}, first difference at {at}:\n{:?}\n{:?}",
            x.len(),
            y.len(),
            x.get(at),
            y.get(at)
        );
    }
}

fn same(a: &Data, b: &Data, words: &[&str], env: &[(&str, String)]) -> Said {
    let (x, y) = (ts(a, words, env), rs(b, words, env));
    assert_eq!(
        x.code, y.code,
        "{words:?}\n{}{}\n{}{}",
        x.out, x.err, y.out, y.err
    );
    assert_eq!(x.out, y.out, "{words:?}");
    assert_eq!(x.err, y.err, "{words:?}");
    same_rows(a, b, words);
    y
}

#[tokio::test(flavor = "multi_thread")]
async fn every_command_says_and_does_what_w1giv_does() {
    let base = lotw().await;
    let a = Data::seeded().await;
    let adi = a.dir.path().join("in.adi");
    std::fs::copy(root().join("test/fixtures/logger.adi"), &adi).unwrap();
    let b = a.copy();
    let env: Vec<(&str, String)> = vec![
        ("LOTW_BASE_URL", base),
        ("LOTW_USERNAME", "N0CALL".into()),
        ("LOTW_PASSWORD", "invented".into()), // gitleaks:allow (invented)
        ("TQSL_KEY_PASSWORD", "invented".into()), // gitleaks:allow (invented)
        ("W1GIV_CONFIRM_DELAY_MS", "0".into()),
    ];
    let file = |d: &Data| d.dir.path().join("in.adi").to_string_lossy().into_owned();
    // the file's own name goes into the log, so both import one of the same name
    let (x, y) = (
        ts(&a, &["import", &file(&a)], &env),
        rs(&b, &["import", &file(&b)], &env),
    );
    assert_eq!((x.code, &x.out, &x.err), (y.code, &y.out, &y.err), "import");
    same_rows(&a, &b, &["import"]);
    assert!(
        y.out.contains("\"read\"") || y.out.contains("added"),
        "{}",
        y.out
    );
    let lines: &[&[&str]] = &[
        &["status"],
        &["status", "--json"],
        &["qsos"],
        &["qsos", "-n", "3"],
        &["qsos", "--station", "home", "--limit=2"],
        &["qsos", "--call", "K1ABC"],
        &["export"],
        &["export", "-s", "home"],
        &["stations"],
        &["reassign"],
        &["upload", "--dry-run"],
        &["upload"],
        &["pull"],
        &["sync", "--no-upload"],
        &["sync"],
        &["requeue", "--hours", "0"],
        &["inbox"],
        &["cert", "list"],
        &["qrz", "sync"],
        &["qrz", "status"],
        &["qrz", "status", "--json"],
        &["clublog", "sync"],
        &["clublog", "status"],
        &["clublog", "status", "--json"],
        &["wrl", "status"],
        &["wrl", "status", "--json"],
        &["hamqth", "status"],
        &["hamqth", "status", "--json"],
        &["cert", "request", "out.tq5"],
        &["cert", "backup", "out.p12"],
        &["import"],
        &["import", "/nonexistent/x.adi"],
        &["nonsense"],
        &["--version"],
        &["status", "--nonsense"],
    ];
    for words in lines {
        same(&a, &b, words, &env);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_services_and_certificates_like_w1giv() {
    let closed = "http://127.0.0.1:9".to_string();
    let a = Data::seeded().await;
    let b = a.copy();
    let env: Vec<(&str, String)> = vec![
        ("QRZ_LOGBOOKS", "home=ABCD-1234-EFGH-5678".into()), // gitleaks:allow (invented)
        ("CLUBLOG_TOKEN", "invented-token".into()),          // gitleaks:allow (invented)
        ("HAMQTH_API_KEY", "invented-hamqth".into()),        // gitleaks:allow (invented)
        ("WRL_API_KEY", "invented-wrl".into()),              // gitleaks:allow (invented)
        ("HAMQTH_API_URL", closed.clone()),
        ("WRL_API_URL", closed.clone()),
        ("TQSL_KEY_PASSWORD", "invented".into()), // gitleaks:allow (invented)
        ("P12_PASSWORD", "invented-too".into()),  // gitleaks:allow (invented)
        ("CRQ_CALL", "N0CALL".into()),
        ("CRQ_NAME", "Test Operator".into()),
        ("CRQ_ADDR1", "1 Invented Road".into()),
        ("CRQ_CITY", "Exampletown".into()),
        ("CRQ_STATE", "CO".into()),
        ("CRQ_ZIP", "00000".into()),
        ("CRQ_EMAIL", "n0call@example.org".into()),
        ("CRQ_NOT_BEFORE", "2024-01-01".into()),
    ];
    for words in [
        &["qrz", "status"][..],
        &["qrz", "status", "--json"],
        &["clublog", "status"],
        &["clublog", "status", "--json"],
        &["hamqth", "status"],
        &["hamqth", "status", "--json"],
        &["wrl", "status"],
        &["wrl", "status", "--json"],
        &["qrz", "sync"],
        &["clublog", "sync"],
        &["hamqth", "sync"],
        &["wrl", "sync"],
        &["clublog", "status"],
        &["wrl", "status"],
    ] {
        same(&a, &b, words, &env);
    }
    std::fs::create_dir_all(a.dir.path().join("out")).unwrap();
    std::fs::create_dir_all(b.dir.path().join("out")).unwrap();
    let request = |d: &Data| {
        d.dir
            .path()
            .join("out/r.tq5")
            .to_string_lossy()
            .into_owned()
    };
    let p12 = |d: &Data| {
        d.dir
            .path()
            .join("out/b.p12")
            .to_string_lossy()
            .into_owned()
    };
    for (words, path) in [
        (["cert", "request"], &request as &dyn Fn(&Data) -> String),
        (["cert", "backup"], &p12),
        (["cert", "import"], &request),
    ] {
        let (pa, pb) = (path(&a), path(&b));
        let x = ts(&a, &[words[0], words[1], &pa], &env);
        let y = rs(&b, &[words[0], words[1], &pb], &env);
        assert_eq!(
            (x.code, &x.out, &x.err),
            (y.code, &y.out, &y.err),
            "{words:?}"
        );
        let made = |p: &str| std::fs::read(p).ok().map(|v| !v.is_empty());
        assert_eq!(made(&pa), made(&pb), "{words:?}");
    }
}
