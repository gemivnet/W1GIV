//! A Halt that keeps failing is logged once per silence, not every 5 s. A test binary of its own: the log is one per
//! process.
mod common;

use common::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[tokio::test]
async fn halt_that_keeps_failing_is_logged_once_for_each_silence() {
    let up = Arc::new(AtomicBool::new(true));
    let u = up.clone();
    let c = agent_with(move |_, _| {
        if u.load(Ordering::SeqCst) {
            Reply::Json(hello_json(&hello()))
        } else {
            Reply::Err(502, "down".into())
        }
    })
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some("/usr/bin/wsjtx".into());
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    let logs = tempfile::tempdir().unwrap();
    w1giv_station::log::log_to(logs.path());
    let failures = || {
        std::fs::read_to_string(logs.path().join("station.log"))
            .unwrap_or_default()
            .matches("Halt Tx did not work (no WSJT-X window)")
            .count()
    };
    up.store(false, Ordering::SeqCst);
    c.p.halt_fails.store(2, Ordering::SeqCst);
    c.tick(61_000);
    for _ in 0..5 {
        c.a.link_step().await.unwrap();
        c.tick(5000);
    }
    assert_eq!(failures(), 1, "the same failure is logged once");
    // the next silence says it again
    up.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    up.store(false, Ordering::SeqCst);
    c.p.halt_fails.store(1, Ordering::SeqCst);
    c.tick(61_000);
    c.a.link_step().await.unwrap();
    assert_eq!(failures(), 2);
}
