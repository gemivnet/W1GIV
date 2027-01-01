//! The TypeScript server of `setup-serve.ts`, with exactly the environment given.
#![allow(dead_code)]

#[path = "harness.rs"]
pub mod harness;
use harness::*;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn run_ts(dir: &Path, mode: &str, env: &BTreeMap<String, String>) -> Proc {
    use std::os::unix::process::CommandExt;
    let r = root();
    let mut child = Command::new(r.join("node_modules/.bin/tsx"))
        .arg(support().join("setup-serve.ts"))
        .arg(dir)
        .arg(mode)
        .current_dir(&r)
        .env_clear()
        .envs(env)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start tsx");
    let v = first_line(&mut child);
    Proc {
        child,
        port: v["port"].as_u64().unwrap() as u16,
        db: v["db"].as_str().unwrap().into(),
    }
}

/// What every side needs, and nothing of the machine's own settings.
pub fn base_env(dir: &Path) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for (k, v) in [
        ("PATH", std::env::var("PATH").unwrap_or_default()),
        (
            "HOME",
            std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
        ),
        ("TZ", "America/Denver".into()),
        ("W1GIV_DATA", dir.to_str().unwrap().into()),
        ("W1GIV_APP_ROOT", root().to_str().unwrap().to_string()),
        ("W1GIV_CHANCE_FOREST", "off".into()),
        ("W1GIV_POTA", "0".into()),
        ("W1GIV_DXCLUSTER", "off".into()),
        ("W1GIV_CTY_URL", "off".into()),
        ("W1GIV_WSJTX_PORT", "off".into()),
    ] {
        m.insert(k.to_string(), v);
    }
    m
}

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

pub async fn ask(
    c: &reqwest::Client,
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Answer {
    let mut r = c.request(
        method.parse().unwrap(),
        format!("http://127.0.0.1:{port}{path}"),
    );
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    if let Some(b) = body {
        r = r.body(b.to_string());
    }
    let res = r
        .send()
        .await
        .unwrap_or_else(|e| panic!("{method} {path} on {port}: {e}"));
    let status = res.status().as_u16();
    let mut h = BTreeMap::new();
    for (k, v) in res.headers() {
        if ![
            "date",
            "connection",
            "keep-alive",
            "content-length",
            "transfer-encoding",
        ]
        .contains(&k.as_str())
        {
            h.insert(k.to_string(), v.to_str().unwrap_or("<binary>").to_string());
        }
    }
    let body = String::from_utf8_lossy(&res.bytes().await.unwrap()).into_owned();
    Answer {
        status,
        headers: h,
        body,
    }
}

pub const CHANGE: [(&str, &str); 2] = [("x-w1giv", "1"), ("content-type", "application/json")];
