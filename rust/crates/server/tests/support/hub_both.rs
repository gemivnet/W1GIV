//! The same to two servers. Used by the comparison tests.
#![allow(dead_code)]

use super::harness;
use super::sides::*;
use serde_json::Value;
use std::time::{Duration, Instant};

pub enum Act {
    Packet(Vec<u8>),
    Get(&'static str),
    Post(&'static str, Value),
    Delete(&'static str),
}

/// Put one thing to a server: the answer, if it was a request.
pub async fn apply(s: &Side, a: &Act) -> Option<(u16, Value)> {
    let answer = match a {
        Act::Packet(b) => {
            s.wsjtx.send(b);
            None
        }
        Act::Get(p) => Some(s.call("GET", p, None).await),
        Act::Post(p, b) => Some(s.call("POST", p, Some(b.clone())).await),
        Act::Delete(p) => Some(s.call("DELETE", p, None).await),
    };
    answer.map(|(c, t)| {
        let v = serde_json::from_str(&t).unwrap_or(Value::String(t));
        (c, mask(&v))
    })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

async fn now_of(s: &Side) -> (Vec<String>, Value) {
    let view = mask(&s.view().await);
    (s.wsjtx.got().iter().map(|b| hex(b)).collect(), view)
}

/// Waits until both have been sent the same and show the same, and neither changes any more: longer than the 500 ms
/// tick and than a Halt's repeats at 400 and 1200 ms are apart. Never agreeing is the failure.
pub async fn agree(ts: &Side, rs: &Side, name: &str) -> (Vec<String>, Value) {
    let end = Instant::now() + Duration::from_secs(30);
    let mut last = None;
    let mut since = Instant::now();
    loop {
        let (t, r) = (now_of(ts).await, now_of(rs).await);
        if last.as_ref() != Some(&(t.clone(), r.clone())) {
            last = Some((t.clone(), r.clone()));
            since = Instant::now();
        }
        if t == r && since.elapsed() >= Duration::from_millis(1400) {
            return r;
        }
        if Instant::now() > end {
            assert_eq!(
                r.0, t.0,
                "{name}: what WSJT-X was sent (Rust, then TypeScript)"
            );
            assert_eq!(r.1, t.1, "{name}: the page's view");
            panic!("{name}: the two agree but never stand still: {}", r.1);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The same to both, and the same from both.
pub async fn both(ts: &Side, rs: &Side, name: &str, a: &Act) {
    let (t, r) = tokio::join!(apply(ts, a), apply(rs, a));
    assert_eq!(r, t, "{name}: the answer (Rust, then TypeScript)");
    agree(ts, rs, name).await;
}

pub const TABLES: &[&str] = &["wsjtx_pending", "qsos", "perf_tx", "perf_rx", "state"];

/// Keys of the state table that hold when something was done.
pub fn rows(s: &Side, t: &str) -> Vec<String> {
    let c = rusqlite::Connection::open(&s.db).unwrap();
    let have = c.prepare(&format!("SELECT 1 FROM {t} LIMIT 0")).is_ok();
    if !have {
        return vec![];
    }
    let mut rows = harness::table_rows(&c, t);
    // keys are written as each thing first happens, and the two start in another order
    if t == "state" {
        rows.sort();
    }
    rows.into_iter()
        // the tails of the tries are written by a once-a-minute clock that each server started at another moment
        .filter(|r| {
            !(t == "state"
                && (r.starts_with("s:owns.")
                    || r.starts_with("s:psk.id")
                    || r.contains("tries.tails")))
        })
        .map(|r| {
            let mut r = mask(&Value::String(r)).as_str().unwrap().to_string();
            // the measured power goes on a contact by the same clock as in perf_tx below
            const POWER: &str = ",\"TX_PWR\":\"";
            while let Some(i) = r.find(POWER) {
                let end = r[i + POWER.len()..]
                    .find('"')
                    .map_or(r.len(), |n| i + POWER.len() + n + 1);
                r.replace_range(i..end, "");
            }
            // epoch milliseconds are another value on each side
            r.split('|')
                .map(|c| {
                    if c.len() == 14 && c.starts_with("i1") {
                        "<ms>"
                    } else {
                        c
                    }
                })
                .enumerate()
                // the power set is there when the SWR guard's once-a-second read happened to come before the
                // transmission: a matter of the clock
                .map(|(k, c)| {
                    if t == "perf_tx" && k == 6 {
                        "<watts>"
                    } else {
                        c
                    }
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

pub fn same_tables(ts: &Side, rs: &Side) {
    for t in TABLES {
        let (mine, theirs) = (rows(rs, t), rows(ts, t));
        assert_eq!(mine, theirs, "table {t}");
    }
}
