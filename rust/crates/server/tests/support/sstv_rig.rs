//! One SSTV test's server, fake radio and station app.
#![allow(dead_code)]

use super::app::*;
use super::sides::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub const HOLD: &str = "SSTV is on: WSJT-X will not transmit until Back to FT8";
pub const SENDER: &str = "the SSTV sender";
pub const RESCUER: &str = "switching a tune carrier off";

pub struct T {
    pub rs: Ours,
    pub app: App,
}

impl T {
    /// SSTV on and a station app that can play.
    pub async fn with(env: &[(&str, &str)], before: &str) -> T {
        let rs = ours(env, before).await;
        let app = App::pair(&rs).await;
        let (c, v) = post(&rs, "/api/sstv/on", json!({})).await;
        assert_eq!(c, 200, "{v}");
        app.says(&rs, None).await;
        T { rs, app }
    }

    pub async fn new() -> T {
        T::with(&[], "").await
    }

    pub async fn send(&self) -> i64 {
        let (c, v) = post(&self.rs, "/api/sstv/send", card("M2")).await;
        assert_eq!(c, 200, "{v}");
        v["id"].as_i64().unwrap()
    }

    pub async fn refused(&self) -> String {
        let (c, v) = post(&self.rs, "/api/sstv/send", card("M2")).await;
        assert_eq!(c, 422, "{v}");
        v["error"].as_str().unwrap().into()
    }

    /// A picture sent and its job taken by the app.
    pub async fn taken(&self) -> i64 {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let id = self.send().await;
            let v = self.app.says(&self.rs, None).await;
            if v["job"]["id"] == id {
                return id;
            }
            // one test process has one write lock for all its servers: with a slow disk the restart note can miss its
            // two seconds, and then there is no job (`no_note_no_job`). Sent again, as the operator would.
            let why = self.state().await["send"]["error"].clone();
            assert!(
                why == "the log is busy" && Instant::now() < end,
                "{v} {why}"
            );
            free(&self.rs).await;
            self.app.says(&self.rs, None).await;
        }
    }

    /// The job is taken and played: the app has keyed the radio.
    pub async fn on_the_air(&self) -> i64 {
        let id = self.taken().await;
        self.app.says(&self.rs, Some((id, "playing"))).await;
        self.rs.rig.set(|s| s.ptt = 1);
        id
    }

    pub async fn state(&self) -> Value {
        get(&self.rs, "/api/sstv").await
    }

    pub fn holder(&self) -> Option<String> {
        self.rs.app.radio.holder(1)
    }

    /// Every rig the log remembers as keyed.
    pub fn keyed(&self) -> String {
        self.rs.text(
            "SELECT group_concat(v) FROM (SELECT v FROM state WHERE k IN ('tune.keyed', 'tune.keyed.more') AND v <> '' ORDER BY k)",
        )
    }

    pub fn unkeys(&self) -> usize {
        self.rs.rig.count("T 0")
    }

    pub async fn receiving_again(&self) {
        free(&self.rs).await;
        assert_eq!(self.rs.rig.state().ptt, 0, "{:?}", self.rs.rig.commands());
        // the note goes just after the rig is given back
        soon("the note gone", || self.keyed().is_empty()).await;
    }

    /// Another program holds the log: nothing can be written.
    pub fn lock_the_log(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(&self.rs.db).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();
        c
    }
}

/// Waits for `f`; far less than the 30 s a write waits for a busy log.
pub async fn soon(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < end, "waited for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The servers of these tests are one process, so they share its one write lock: a test that keeps the log busy would
/// keep the others waiting. Those run alone.
pub static LOG: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

#[macro_export]
macro_rules! safety {
    ($name:ident, $body:block) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            if skip() {
                return;
            }
            let _with_others = $crate::rig::LOG.read().await;
            $body
        }
    };
    (alone $name:ident, $body:block) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            if skip() {
                return;
            }
            let _alone = $crate::rig::LOG.write().await;
            $body
        }
    };
}

pub async fn soon_within(d: Duration, f: impl Fn() -> bool) {
    let end = Instant::now() + d;
    while !f() {
        assert!(Instant::now() < end, "too long");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
