//! The station app's routes: what no other test failed without. Only 127.0.0.1.
//!
//! Needs `tsx` (to make the log); `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/hub_sides.rs"]
mod sides;

use app::*;
use serde_json::{Value, json};
use sides::*;
use std::collections::HashSet;

async fn hello(rs: &Ours, a: &App, version: &str) -> Value {
    let body = json!({ "version": version, "platform": "windows", "host": "shack-pc" });
    let (c, v) = call(rs, Some(&a.token), "POST", "/api/station/hello", Some(body)).await;
    assert_eq!(c, 200, "{v}");
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pairing_code_is_strong_and_short_lived() {
    if skip() {
        return;
    }
    let rs = ours(&[], "").await;
    let mut letters = HashSet::new();
    for _ in 0..12 {
        let (c, v) = post(&rs, "/api/station/pair-code", json!({})).await;
        assert_eq!(c, 200, "{v}");
        letters.extend(v["code"].as_str().unwrap().chars().filter(|c| *c != '-'));
    }
    // 32 letters and digits, about 96 drawn here: a handful would mean most of the range is never used
    assert!(letters.len() > 16, "{letters:?}");
    let longest = rs.text(
        "SELECT CAST(MAX((julianday(expires_at) - julianday('now')) * 1440) AS INTEGER) FROM station_pair_codes",
    );
    let minutes: i64 = longest.parse().unwrap();
    assert!((25..=30).contains(&minutes), "{minutes} min");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_update_is_offered_only_for_another_version_and_when_wanted() {
    if skip() {
        return;
    }
    let rs = ours(&[], "").await;
    let a = App::pair(&rs).await;
    let v = hello(&rs, &a, "1.0.0").await;
    let server = v["server"]["version"].as_str().unwrap().to_string();
    assert_eq!(v["update"]["version"], server.as_str(), "{v}");
    assert_eq!(hello(&rs, &a, &server).await["update"], Value::Null);
    let id = v["id"].as_i64().unwrap();
    let (c, v) = call(
        &rs,
        None,
        "PUT",
        &format!("/api/station/agents/{id}"),
        Some(json!({ "config": { "autoUpdate": false } })),
    )
    .await;
    assert_eq!(c, 200, "{v}");
    assert_eq!(hello(&rs, &a, "1.0.0").await["update"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_not_heard_for_minutes_is_offline() {
    if skip() {
        return;
    }
    let rs = ours(&[], "").await;
    let a = App::pair(&rs).await;
    hello(&rs, &a, "1.0.0").await;
    assert_eq!(
        get(&rs, "/api/station/agents").await["agents"][0]["online"],
        true
    );
    rs.sql(
        "UPDATE station_agents SET last_seen = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-5 minutes')",
    );
    assert_eq!(
        get(&rs, "/api/station/agents").await["agents"][0]["online"],
        false
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_that_transmits_is_not_idle() {
    if skip() {
        return;
    }
    let rs = ours(&[], "").await;
    let a = App::pair(&rs).await;
    let mut on = idle();
    // keyed by hand in WSJT-X (Tune): transmitting with Enable Tx off
    on.transmitting = true;
    rs.connect(&on).await;
    let v = hello(&rs, &a, "1.0.0").await;
    assert_eq!(v["idle"]["idle"], false, "{v}");
    assert_eq!(v["idle"]["reason"], "WSJT-X is transmitting", "{v}");
}
