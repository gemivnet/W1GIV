//! The built program itself, `run`: against a fake server that answers nothing it can use, so no job touches a radio
//! or WSJT-X. Linux only (the CI runners' Windows would need a paired home with an ACL). Invented data only.
#![cfg(unix)]
mod common;
use common::{Reply, fake_server};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A program this test started, stopped when the test ends.
struct Own(std::process::Child);
impl Drop for Own {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run_app(home: &std::path::Path, stdout: Stdio, stderr: Stdio) -> Own {
    Own(Command::new(env!("CARGO_BIN_EXE_w1giv-station"))
        .arg("run")
        .env("W1GIV_STATION_HOME", home)
        .env_remove("W1GIV_SERVER")
        .env_remove("W1GIV_PAIR_CODE")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap())
}

async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn paired_home() -> (tempfile::TempDir, common::FakeServer) {
    let srv = fake_server(Arc::new(|_: &str, _: Option<&serde_json::Value>| {
        Reply::Err(500, "not now".into())
    }))
    .await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("pairing.json"),
        format!(
            r#"{{"server":"{}","token":"invented-token","id":1,"pairedAt":""}}"#, // gitleaks:allow (invented)
            srv.url()
        ),
    )
    .unwrap();
    (home, srv)
}

#[tokio::test]
async fn a_second_app_for_the_same_folder_does_not_run() {
    let (home, srv) = paired_home().await;
    let mut first = run_app(home.path(), Stdio::null(), Stdio::null());
    wait_for("the first app says hello", || {
        srv.count("/api/station/hello") > 0
    })
    .await;
    let mut second = run_app(home.path(), Stdio::null(), Stdio::piped());
    wait_for("the second app ends", || {
        second.0.try_wait().unwrap().is_some()
    })
    .await;
    assert_eq!(second.0.try_wait().unwrap().unwrap().code(), Some(1));
    let mut said = String::new();
    std::io::Read::read_to_string(&mut second.0.stderr.take().unwrap(), &mut said).unwrap();
    assert!(said.contains("already running"), "{said}");
    let file = std::fs::read_to_string(home.path().join("station.log")).unwrap();
    assert!(file.contains("already running"), "{file}");
    assert!(
        first.0.try_wait().unwrap().is_none(),
        "the first one runs on"
    );
    // and when it is gone, the folder is free again
    drop(first);
    let n = srv.count("/api/station/hello");
    let _third = run_app(home.path(), Stdio::null(), Stdio::null());
    wait_for("the next app says hello", || {
        srv.count("/api/station/hello") > n
    })
    .await;
}

#[tokio::test]
async fn an_app_whose_output_nobody_reads_goes_on_working() {
    let (home, srv) = paired_home().await;
    let (read, write) = std::io::pipe().unwrap();
    drop(read);
    let mut app = run_app(home.path(), write.into(), Stdio::null());
    wait_for("it says hello although its log has nowhere to go", || {
        assert!(app.0.try_wait().unwrap().is_none(), "the app ended");
        srv.count("/api/station/hello") > 0
    })
    .await;
}

/// The TypeScript app (through tsx, as differential.rs runs it) on the same folder.
fn run_ts(home: &std::path::Path, stderr: Stdio) -> Own {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    assert!(repo.join("node_modules/tsx").exists(), "yarn install first");
    Own(Command::new("node")
        .args(["--import", "tsx", "station/src/main.ts", "run"])
        .current_dir(repo)
        .env("W1GIV_STATION_HOME", home)
        .env_remove("W1GIV_SERVER")
        .env_remove("W1GIV_PAIR_CODE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .unwrap())
}

/// Each app refuses to run while the other holds the folder.
#[tokio::test]
async fn the_typescript_and_the_rust_app_never_both_run() {
    for rust_first in [true, false] {
        let (home, srv) = paired_home().await;
        let start = |rust: bool, stderr: Stdio| {
            if rust {
                run_app(home.path(), Stdio::null(), stderr)
            } else {
                run_ts(home.path(), stderr)
            }
        };
        let mut first = start(rust_first, Stdio::null());
        wait_for("the first app says hello", || {
            srv.count("/api/station/hello") > 0
        })
        .await;
        let mut second = start(!rust_first, Stdio::piped());
        wait_for("the second app ends", || {
            second.0.try_wait().unwrap().is_some()
        })
        .await;
        assert_eq!(second.0.try_wait().unwrap().unwrap().code(), Some(1));
        let mut said = String::new();
        std::io::Read::read_to_string(&mut second.0.stderr.take().unwrap(), &mut said).unwrap();
        assert!(said.contains("already running"), "{said}");
        assert!(first.0.try_wait().unwrap().is_none(), "the first runs on");
        // killed outright, the folder is free again
        drop(first);
        let n = srv.count("/api/station/hello");
        let _next = start(!rust_first, Stdio::null());
        wait_for("the next app says hello", || {
            srv.count("/api/station/hello") > n
        })
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_closed_terminal_ends_the_app_in_order() {
    let (home, _srv) = paired_home().await;
    let mut app = std::process::Command::new(env!("CARGO_BIN_EXE_w1giv-station"))
        .arg("run")
        .env("W1GIV_STATION_HOME", home.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let log = home.path().join("station.log");
    let said = |part: &str| std::fs::read_to_string(&log).is_ok_and(|t| t.contains(part));
    wait_for("the app is running", || said("W1GIV station")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    // SAFETY: a signal to the child this test started.
    unsafe { libc::kill(app.id() as i32, libc::SIGHUP) };
    wait_for("the app ended", || app.try_wait().unwrap().is_some()).await;
    assert_eq!(app.try_wait().unwrap().unwrap().code(), Some(0));
    assert!(said("SIGHUP: stopping"));
}
