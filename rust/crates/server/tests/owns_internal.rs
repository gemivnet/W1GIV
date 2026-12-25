//! W1GIV_RUST_OWNS in the Rust server: the internal routes refuse a missing or wrong token (and, in `app.rs`'s unit
//! test, a peer that is not loopback), and the server refuses to start when its list and the TypeScript server's
//! differ, or names an unknown unit. Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/harness.rs"]
mod harness;
use harness::*;
use std::collections::{BTreeMap, HashMap};
use w1giv_server::{Options, serve};

fn skip() -> bool {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the owns test did NOT run");
        return true;
    }
    false
}

fn options(ts: &Proc, owns: Option<&str>, token: Option<&str>) -> Options {
    let dir = ts.db.parent().unwrap().to_path_buf();
    let mut env: HashMap<String, String> = HashMap::new();
    for (k, v) in [
        ("W1GIV_DATA", dir.to_string_lossy().into_owned()),
        ("W1GIV_DB", ts.db.to_string_lossy().into_owned()),
        ("W1GIV_APP_ROOT", root().to_string_lossy().into_owned()),
        ("W1GIV_RUST_SCHEDULE", "off".to_string()),
        ("PATH", std::env::var("PATH").unwrap_or_default()),
    ] {
        env.insert(k.into(), v);
    }
    if let Some(o) = owns {
        env.insert("W1GIV_RUST_OWNS".into(), o.into());
    }
    if let Some(t) = token {
        env.insert("W1GIV_INTERNAL_TOKEN".into(), t.into());
    }
    Options {
        env,
        ts_url: format!("http://127.0.0.1:{}", ts.port),
        app_root: root(),
    }
}

fn ts_owning(work: &std::path::Path, owns: &str) -> Proc {
    let mut env = BTreeMap::new();
    if !owns.is_empty() {
        env.insert("W1GIV_RUST_OWNS".to_string(), owns.to_string());
    }
    start_ts(work, true, &env)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_internal_routes_want_the_token() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let ts = ts_owning(work.path(), "sync");
    let (addr, task) = serve(
        &options(&ts, Some("sync"), Some(TOKEN)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let c = reqwest::Client::new();
    let url = |p: &str| format!("http://127.0.0.1:{}{p}", addr.port());
    for (method, path) in [
        ("GET", "/api/internal/owns"),
        ("POST", "/api/internal/kick-uploads"),
        ("POST", "/api/internal/run-sync"),
    ] {
        for token in [
            None,
            Some("wrong"),
            Some(""),
            Some(&TOKEN[..TOKEN.len() - 1]),
        ] {
            let mut r = c.request(method.parse().unwrap(), url(path));
            if let Some(t) = token {
                r = r.header("x-w1giv-internal", t);
            }
            let r = r.send().await.unwrap();
            assert_eq!(r.status(), 403, "{method} {path} with token {token:?}");
            assert_eq!(r.text().await.unwrap(), r#"{"error":"refused"}"#);
        }
    }
    let r = c
        .get(url("/api/internal/owns"))
        .header("x-w1giv-internal", TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), r#"{"owns":["sync"]}"#);
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_refuses_to_start_when_the_lists_differ_or_a_unit_is_unknown() {
    if skip() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    // the TypeScript server owns nothing, this one says sync
    let ts_none = ts_owning(&work.path().join("a"), "");
    let e = serve(
        &options(&ts_none, Some("sync"), Some(TOKEN)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .map(|_| ())
    .expect_err("must refuse")
    .to_string();
    assert!(e.contains("disagrees"), "{e}");
    // an unknown unit
    let e = serve(
        &options(&ts_none, Some("sync,rotator"), Some(TOKEN)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .map(|_| ())
    .expect_err("must refuse")
    .to_string();
    assert!(e.contains("names rotator"), "{e}");
    // no token
    let e = serve(
        &options(&ts_none, Some("sync"), None),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .map(|_| ())
    .expect_err("must refuse")
    .to_string();
    assert!(e.contains("W1GIV_INTERNAL_TOKEN"), "{e}");
    // the lists agree: it starts
    let ts_sync = ts_owning(&work.path().join("b"), "sync");
    let (_, task) = serve(
        &options(&ts_sync, Some("sync"), Some(TOKEN)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    task.abort();
}
