//! A log made by the TypeScript server with one station, for the tests of what the Digital page's side writes
//! (`digital_busy.rs`, `digital_kept.rs`, `digital_rules.rs`). Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips them.

#![allow(dead_code)] // each test file uses its own part

use rusqlite::Connection;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use w1giv_core::adif::AdifRecord;
use w1giv_server::Options;
use w1giv_server::digital::unlogged;
use w1giv_server::state::AppState;

#[path = "ts.rs"]
mod ts;
use ts::harness::*;
use ts::*;

/// One at a time: every write in a process takes the same lock, so a test that writes a lot would make another one's
/// log look busy.
pub static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub struct Log {
    pub dir: PathBuf,
    pub app: std::sync::Arc<AppState>,
}
impl Drop for Log {
    fn drop(&mut self) {
        for f in unlogged::files(&self.app.db.path) {
            let _ = std::fs::remove_file(f);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Log {
    /// A log with every table, made by the TypeScript server, and one station.
    pub fn new(name: &str, extra: &[(&str, &str)]) -> Log {
        let dir = std::env::temp_dir().join(format!("w1giv-busy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("stations.yaml"),
            "callsign: N0CALL\nstations:\n  - id: home\n    name: Home\n    grid: DM79wa\n    from: 2024-01-01\n    dxcc: 291\n    upload: true\n    tqsl_location: Home\n",
        )
        .unwrap();
        let made = Command::new(root().join("node_modules/.bin/tsx"))
            .arg(support().join("setup-serve.ts"))
            .arg(&dir)
            .arg("seed")
            .current_dir(root())
            .env_clear()
            .envs(base_env(&dir))
            .output()
            .expect("start tsx");
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        let mut env: HashMap<String, String> = base_env(&dir).into_iter().collect();
        env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let app = AppState::new(&Options {
            env,
            ts_url: "http://127.0.0.1:9".into(),
            app_root: root(),
        });
        Log { dir, app }
    }

    pub fn open(&self) -> Connection {
        Connection::open(&self.app.db.path).unwrap()
    }

    /// Another program in the middle of a write.
    pub fn hold(&self) -> Connection {
        let c = self.open();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();
        c
    }

    pub fn count(&self, table: &str) -> i64 {
        self.open()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

pub fn rec(call: &str) -> AdifRecord {
    [
        ("CALL", call),
        ("QSO_DATE", "20260615"),
        ("TIME_ON", "170000"),
        ("BAND", "20m"),
        ("MODE", "FT8"),
        ("STATION_CALLSIGN", "N0CALL"),
        ("MY_GRIDSQUARE", "DM79wa"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

impl Log {
    /// The same log, as after a restart.
    pub fn again(&self) -> std::sync::Arc<AppState> {
        AppState::new(&Options {
            env: base_env(&self.dir).into_iter().collect(),
            ts_url: "http://127.0.0.1:9".into(),
            app_root: root(),
        })
    }

    pub fn sql(&self, sql: &str) {
        self.open().execute_batch(sql).unwrap();
    }
}
