//! No unit of `W1GIV_RUST_OWNS` may run in both servers, or in neither while both run: every unit, named by either or
//! both, whichever starts first. The TypeScript side is its real start check (`checkOwnsAgree`, needs `tsx`) with a
//! stand-in that then listens as the TypeScript server does; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, Response, StatusCode};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::net::TcpListener;
use w1giv_server::owns::UNITS;
use w1giv_server::{AppState, Options, serve_state};

const TOKEN: &str = "invented-internal-token-0001";

/// `GET /api/internal/owns` as `src/server.ts` answers it.
struct Ts {
    owns: Vec<String>,
    token: Option<&'static str>,
}

async fn ts(State(t): State<Arc<Ts>>, req: Request<Body>) -> Response<Body> {
    let sent = req.headers().get("x-w1giv-internal");
    let ok = t.token.is_some_and(|k| sent.is_some_and(|v| v == k));
    Response::builder()
        .status(if ok {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        })
        .body(Body::from(
            serde_json::json!({ "owns": t.owns }).to_string(),
        ))
        .unwrap()
}

fn list(unit: &str, has: bool) -> Vec<String> {
    let names: &[&str] = match (unit, has) {
        ("services", true) => &["services", "sync"],
        ("services", false) => &["sync"],
        (u, true) => return vec![u.to_string()],
        (_, false) => &[],
    };
    names.iter().map(|s| s.to_string()).collect()
}

async fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The TypeScript server's start: its check, then it listens.
async fn start_ts(
    mine: &[String],
    told_of_rust: bool,
    rust_port: u16,
    port: u16,
) -> Option<tokio::task::JoinHandle<()>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut c = std::process::Command::new(root.join("node_modules/.bin/tsx"));
    c.arg(root.join("rust/crates/server/tests/support/owns-check.ts"))
        .env_remove("W1GIV_RUST_OWNS")
        .env_remove("W1GIV_RUST_URL")
        .env_remove("W1GIV_INTERNAL_TOKEN");
    if !mine.is_empty() {
        c.env("W1GIV_RUST_OWNS", mine.join(","));
    }
    if told_of_rust {
        c.env("W1GIV_RUST_URL", format!("http://127.0.0.1:{rust_port}"))
            .env("W1GIV_INTERNAL_TOKEN", TOKEN);
    }
    let out = tokio::task::spawn_blocking(move || c.output().unwrap())
        .await
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    if said.starts_with("\"refused") {
        return None;
    }
    assert_eq!(
        said.trim(),
        "\"ok\"",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let state = Arc::new(Ts {
        owns: mine.to_vec(),
        token: told_of_rust.then_some(TOKEN),
    });
    let l = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let app = Router::new().fallback(ts).with_state(state);
    Some(tokio::spawn(
        async move { axum::serve(l, app).await.unwrap() },
    ))
}

/// The radios need the WSJT-X side, which is not in this server yet: a stand-in that does nothing.
struct NoHub;

impl w1giv_server::radio::Hub for NoHub {
    fn held_reason(&self, _for_wsjtx: bool) -> Option<String> {
        None
    }
    fn quiet(&self, _rig: i64) -> Result<(), String> {
        Ok(())
    }
    fn power_set(&self, _rig: i64) {}
    fn status(&self) -> Option<w1giv_server::radio::WsjtxStatus> {
        None
    }
    fn transmitting(&self) -> bool {
        false
    }
    fn halt_auto(&self) {}
    fn hold_tx(&self, _reason: &str, _ms: u64) {}
    fn release_tx(&self) {}
    fn note(&self, _text: &str, _level: Option<&str>) {}
    fn calls(&self) -> u64 {
        0
    }
}

struct Rust {
    state: Arc<AppState>,
    task: tokio::task::JoinHandle<()>,
}

async fn start_rust(
    dir: &std::path::Path,
    mine: &[String],
    port: u16,
    ts_port: u16,
) -> Option<Rust> {
    let dead = "http://127.0.0.1:9/";
    let mut env: HashMap<String, String> = HashMap::new();
    for (k, v) in [
        ("W1GIV_DATA", dir.to_str().unwrap()),
        ("W1GIV_INTERNAL_TOKEN", TOKEN),
        ("W1GIV_OWNS_CHECK_MS", "100"),
        ("W1GIV_RUST_SCHEDULE", "off"),
        ("W1GIV_SOLAR_URL", dead),
        ("SATS_TLE_URL", dead),
        ("SATS_TX_URL", "off"),
        ("W1GIV_PSK", "off"),
        ("W1GIV_PSK_MQTT", "off"),
    ] {
        env.insert(k.into(), v.into());
    }
    if !mine.is_empty() {
        env.insert("W1GIV_RUST_OWNS".into(), mine.join(","));
    }
    let state = AppState::new(&Options {
        env,
        ts_url: format!("http://127.0.0.1:{ts_port}"),
        app_root: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."),
    });
    state.radio.provide_hub(Arc::new(NoHub));
    let addr = format!("127.0.0.1:{port}").parse().unwrap();
    let (_, task) = serve_state(state.clone(), addr).await.ok()?;
    Some(Rust { state, task })
}

async fn case(unit: &str, ts_has: bool, rust_has: bool, rust_first: bool, told: bool) {
    let what = format!(
        "{unit}: ts {ts_has}, rust {rust_has}, rust first {rust_first}, ts told of rust {told}"
    );
    let dir = tempfile::tempdir().unwrap();
    let (ts_list, rust_list) = (list(unit, ts_has), list(unit, rust_has));
    let (rust_port, ts_port) = (free_port().await, free_port().await);
    let (rust, ts) = if rust_first {
        let rust = start_rust(dir.path(), &rust_list, rust_port, ts_port).await;
        let ts = start_ts(&ts_list, told, rust_port, ts_port).await;
        (rust, ts)
    } else {
        let ts = start_ts(&ts_list, told, rust_port, ts_port).await;
        let rust = start_rust(dir.path(), &rust_list, rust_port, ts_port).await;
        (rust, ts)
    };
    let agree = ts_list == rust_list;
    let started = |r: &Rust| r.state.owned_started.load(Ordering::SeqCst);
    // until it has started its loops or stopped (a server that owns nothing has nothing to wait for)
    for _ in 0..100 {
        let settled = match &rust {
            None => true,
            Some(r) => {
                r.task.is_finished()
                    || (started(r) && agree)
                    || rust_list.is_empty()
                    || (!agree && ts.is_none())
            }
        };
        if settled {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    let rust_up = rust.as_ref().is_some_and(|r| !r.task.is_finished());
    let ts_runs = ts.is_some() && !ts_list.iter().any(|u| u == unit);
    let rust_runs =
        rust_up && rust.as_ref().is_some_and(started) && rust_list.iter().any(|u| u == unit);
    assert!(!(ts_runs && rust_runs), "{what}: both run it");
    if agree {
        assert!(rust_up && ts.is_some(), "{what}: both must run");
        assert!(
            ts_runs || rust_runs || (unit == "services" && !ts_has),
            "{what}: nobody runs it"
        );
    } else {
        // the Rust server may serve on, but runs nothing of its own while the lists differ
        assert!(
            !(rust_up && ts.is_some() && rust.as_ref().is_some_and(started)),
            "{what}: both at work with different lists"
        );
    }
    if let Some(r) = rust {
        r.task.abort();
    }
    if let Some(t) = ts {
        t.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_unit_and_every_start_order() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the owns table did NOT run");
        return;
    }
    for unit in UNITS {
        for ts_has in [false, true] {
            for rust_has in [false, true] {
                for rust_first in [false, true] {
                    // a TypeScript server alone is told nothing of the Rust one
                    let told: &[bool] = if list(unit, ts_has).is_empty() {
                        &[true, false]
                    } else {
                        &[true]
                    };
                    for &told in told {
                        case(unit, ts_has, rust_has, rust_first, told).await;
                    }
                }
            }
        }
    }
}
