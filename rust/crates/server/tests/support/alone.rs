//! A data folder and a server on it: `w1giv serve`, or the Rust server that runs alone.
#![allow(dead_code)]

use crate::harness::{root, start_ts, support, table_rows};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Ts,
    Alone,
}

pub struct Data {
    pub dir: tempfile::TempDir,
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Every outside service closed or off.
pub fn quiet() -> Vec<(&'static str, String)> {
    let closed = "http://127.0.0.1:9";
    let mut out: Vec<(&str, String)> = [
        "W1GIV_DXCLUSTER",
        "W1GIV_CALLOOK",
        "W1GIV_CTY_URL",
        "W1GIV_WSJTX_PORT",
        "W1GIV_PSK_MQTT",
        "SATS_TX_URL",
        "W1GIV_LOTW_USERS",
        "W1GIV_WSPR_POLL",
        "W1GIV_ECFR_URL",
        "W1GIV_WSJTX_WHO",
    ]
    .map(|k| (k, "off".to_string()))
    .to_vec();
    out.extend(["W1GIV_RBN", "W1GIV_POTA"].map(|k| (k, "0".to_string())));
    out.extend(
        [
            "W1GIV_SOLAR_URL",
            "W1GIV_PSK_URL",
            "SATS_TLE_URL",
            "LOTW_BASE_URL",
            "W1GIV_QRZ_XML_URL",
            "QRZ_LOGBOOK_URL",
            "CLUBLOG_API_URL",
            "HAMQTH_API_URL",
            "WRL_API_URL",
            "W1GIV_CONTESTS_URL",
        ]
        .map(|k| (k, closed.to_string())),
    );
    out
}

pub fn dump_of(db: &Path) -> Vec<(String, Vec<String>)> {
    let c = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let names: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    names
        .into_iter()
        .map(|t| {
            let rows = table_rows(&c, &t);
            (t, rows)
        })
        .collect()
}

pub struct Running {
    child: Child,
    pub base: String,
    log: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

impl Data {
    /// An empty folder, with station profiles when given.
    pub fn new(stations: Option<&str>) -> Data {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        if let Some(s) = stations {
            std::fs::write(dir.path().join("stations.yaml"), s).unwrap();
        }
        Data { dir }
    }

    /// The seeded invented log of the other differential tests.
    pub async fn seeded() -> Data {
        let d = Data::new(None);
        std::fs::copy(
            root().join("test/fixtures/stations.yaml"),
            d.dir.path().join("stations.yaml"),
        )
        .unwrap();
        drop(start_ts(
            &d.dir.path().join("data"),
            false,
            &BTreeMap::new(),
        ));
        d
    }

    pub fn copy(&self) -> Data {
        let d = Data::new(None);
        let ok = Command::new("cp")
            .arg("-a")
            .arg(format!("{}/.", self.path()))
            .arg(d.dir.path())
            .status()
            .unwrap();
        assert!(ok.success());
        d
    }

    /// The log as an older version left it: columns and tables that came later are not there.
    pub fn age(&self) {
        let c = self.db();
        c.execute_batch(
            "DROP TRIGGER IF EXISTS qsos_id_high;
             DROP TRIGGER IF EXISTS qsos_qrz_deleted;
             DROP TRIGGER IF EXISTS qsos_qrz_moved;
             DROP INDEX IF EXISTS qsos_station_qrz;
             ALTER TABLE qsos DROP COLUMN lotw_attempted_at;
             ALTER TABLE qsos DROP COLUMN qrz_hash;
             ALTER TABLE qsos DROP COLUMN qrz_error;
             ALTER TABLE qsos DROP COLUMN qrz_confirmed_at;
             ALTER TABLE qsos DROP COLUMN qrz_uploaded_at;
             ALTER TABLE qsos DROP COLUMN qrz_logid;
             ALTER TABLE qsos DROP COLUMN qrz_status;
             DELETE FROM state WHERE k IN ('qsos.id_high', 'migrate.lotw_wins', 'psk.upload');
             PRAGMA user_version = 3;",
        )
        .unwrap();
        for table in ["qrz_deletes", "digital_tries"] {
            c.execute_batch(&format!("DROP TABLE IF EXISTS {table}"))
                .unwrap();
        }
        // columns that came after the first version of each feature's table
        for (table, column) in [
            ("rigs_memories", "duplex"),
            ("rigs_memories", "cross_mode"),
            ("rigs_memories", "dtcs"),
            ("rigs_memory_slots", "name"),
            ("noise_log", "audio"),
            ("contest_sessions", "to_at"),
            ("wsjtx_pending", "kind"),
            ("psk_reports", "freq"),
        ] {
            let _ = c.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column}"));
        }
    }

    pub fn path(&self) -> String {
        self.dir.path().to_string_lossy().into_owned()
    }
    pub fn db_path(&self) -> PathBuf {
        self.dir.path().join("data/w1giv.sqlite")
    }
    pub fn db(&self) -> Connection {
        let c = Connection::open(self.db_path()).unwrap();
        c.busy_timeout(Duration::from_secs(20)).unwrap();
        c
    }
    pub fn dump(&self) -> Vec<(String, Vec<String>)> {
        dump_of(&self.db_path())
    }
    pub fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join("data").join(file)).ok()
    }

    /// `user_version` and every table, index and trigger with its SQL.
    pub fn schema(&self) -> Vec<String> {
        let c = self.db();
        let version: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        let mut out = vec![format!("user_version {version}")];
        let mut st = c
            .prepare("SELECT type || ' ' || name || ': ' || COALESCE(sql, '') FROM sqlite_master ORDER BY type, name")
            .unwrap();
        out.extend(
            st.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap),
        );
        out
    }

    pub fn backups(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.dir.path().join("data/backups"))
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let p = self.path();
        let mut env: Vec<(String, String)> = [
            ("PATH", std::env::var("PATH").unwrap()),
            ("HOME", p.clone()),
            ("TZ", "America/Denver".into()),
            ("HOST", "127.0.0.1".into()),
            ("W1GIV_DATA", format!("{p}/data")),
            ("W1GIV_STATIONS", format!("{p}/stations.yaml")),
            ("TQSLDIR", format!("{p}/data/tqsl")),
            (
                "TQSL_CRQ_BIN",
                support()
                    .join("fake-tqsl.mjs")
                    .to_string_lossy()
                    .into_owned(),
            ),
            (
                "NODE_OPTIONS",
                format!(
                    "--import file://{}",
                    support().join("no-outside.mjs").display()
                ),
            ),
        ]
        .map(|(k, v)| (k.to_string(), v))
        .to_vec();
        env.extend(quiet().into_iter().map(|(k, v)| (k.to_string(), v)));
        env
    }

    fn command(&self, kind: Kind) -> Command {
        let mut c = match kind {
            Kind::Ts => {
                let mut c = Command::new("node");
                c.args(["--import", "tsx", "src/cli.ts", "serve"]);
                c
            }
            Kind::Alone => {
                let mut c = Command::new(env!("CARGO_BIN_EXE_w1giv-server"));
                c.arg("serve");
                c
            }
        };
        c.current_dir(root()).env_clear().envs(self.env());
        c
    }

    fn spawn(&self, kind: Kind, more: &[(&str, &str)]) -> (Child, u16, PathBuf) {
        use std::os::unix::process::CommandExt;
        let port = free_port();
        let log = self.dir.path().join(format!("{kind:?}.log"));
        let out = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let mut c = self.command(kind);
        c.env("PORT", port.to_string())
            .envs(more.iter().copied())
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(out.try_clone().unwrap())
            .stderr(out);
        (c.spawn().expect("start"), port, log)
    }

    /// Started and answering.
    pub async fn start(&self, kind: Kind, more: &[(&str, &str)]) -> Running {
        let (child, port, log) = self.spawn(kind, more);
        let mut run = Running {
            child,
            base: format!("http://127.0.0.1:{port}"),
            log,
        };
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let (status, _) = run.ask("GET", "/api/version", None).await;
            if status == 200 {
                return run;
            }
            assert!(
                run.child.try_wait().unwrap().is_none() && Instant::now() < end,
                "{kind:?} did not start: {}",
                run.log_text()
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    /// A start that is expected to end by itself: whether it ended well, and what it said.
    pub fn run_to_end(&self, kind: Kind) -> (bool, String) {
        let (mut child, _, log) = self.spawn(kind, &[]);
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(s) = child.try_wait().unwrap() {
                return (
                    s.success(),
                    std::fs::read_to_string(&log).unwrap_or_default(),
                );
            }
            if Instant::now() > end {
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                return (true, std::fs::read_to_string(&log).unwrap_or_default());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn logs(&self) -> String {
        [Kind::Ts, Kind::Alone]
            .iter()
            .filter_map(|k| {
                std::fs::read_to_string(self.dir.path().join(format!("{k:?}.log"))).ok()
            })
            .collect()
    }
}

pub fn rs_said(d: &Data, what: &str) -> bool {
    d.logs().contains(what)
}

impl Running {
    pub async fn ask(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
        let mut q = reqwest::Client::new()
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .header("x-w1giv", "1")
            .timeout(Duration::from_secs(30));
        if let Some(b) = body {
            q = q.json(&b);
        }
        match q.send().await {
            Ok(a) => (a.status().as_u16(), a.text().await.unwrap_or_default()),
            Err(e) => (0, e.to_string()),
        }
    }

    pub fn log_text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// The process ends without being told to, and well.
    pub fn ended_by_itself(&mut self) {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                assert!(s.success(), "{s}: {}", self.log_text());
                return;
            }
            assert!(Instant::now() < end, "did not end: {}", self.log_text());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Ends as a container is stopped: SIGTERM, and it goes by itself.
    pub fn stop(mut self) {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let end = Instant::now() + Duration::from_secs(30);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "did not stop: {}", self.log_text());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
