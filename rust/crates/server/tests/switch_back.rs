//! The cutover and the way back (rust/SWITCH.md), with the real TypeScript server: one database, the units switched on
//! one after another in the order of the plan. At every step the supervised pair writes to the log, is stopped, and the
//! TypeScript server alone starts on what is there: it must show the same, change nothing by starting, and write on. The
//! next step reads that back. Then the same for the Rust server alone (`W1GIV_SERVER=rust-only`), with settings and
//! station profiles changed in it, and back to both other ways. Fakes only, on 127.0.0.1; the TypeScript servers cannot connect anywhere else. Needs `tsx`
//! and `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose. Invented data only.

#[path = "support/harness.rs"]
mod harness;

use harness::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::{Decode, Status};

/// The order of rust/SWITCH.md. `services` needs `sync`.
const ORDER: [&str; 8] = [
    "solar", "psk", "spots", "lookup", "sats", "sync", "services", "radio",
];

/// `World::start`: the Rust server with no TypeScript server at all.
const ALONE: &str = "rust-only";

const TLE: &str = "ISS (ZARYA)\r\n1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993\r\n2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736\r\n";

struct Proc(Child);
impl Drop for Proc {
    fn drop(&mut self) {
        // its own group: the supervisor's two servers go with it
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

fn spawn(cmd: &mut Command) -> Proc {
    use std::os::unix::process::CommandExt;
    Proc(cmd.process_group(0).spawn().expect("start"))
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn fake(script: &str, args: &[&Path]) -> (Proc, u16) {
    let mut p = spawn(
        Command::new("node")
            .arg(support().join(script))
            .args(args)
            .stdout(Stdio::piped()),
    );
    let port = first_line(&mut p.0)["port"].as_u64().unwrap() as u16;
    (p, port)
}

fn rule(when: &str, reply: &str) -> Value {
    json!({ "when": when, "reply": reply })
}

/// Every outside service of the services, the feeds and the lookup.
fn rules() -> Value {
    let solar = "<?xml version=\"1.0\"?><solar><solardata><updated> 01 Jun 2025 1200 GMT </updated><solarflux>150</solarflux><aindex>5</aindex><kindex>2</kindex></solardata></solar>";
    let psk = "<?xml version=\"1.0\"?><receptionReports currentSeconds=\"1750000000\"></receptionReports>";
    let qrz_xml = "<?xml version=\"1.0\"?><QRZDatabase version=\"1.34\"><Callsign><call>K1ABC</call><fname>Invented</fname><name>Person</name><grid>FN42aa</grid></Callsign><Session><Key>invented</Key></Session></QRZDatabase>";
    let text = |s: &str| format!("return {{ body: {} }};", json!(s));
    json!({ "rules": [
        rule("req.path === '/solar'", &text(solar)),
        rule("req.path === '/psk'", &text(psk)),
        rule("req.path === '/tle'", &text(TLE)),
        rule("req.path === '/pota'", "return { json: [{ activator: 'K1ABC', frequency: '14074', mode: 'FT8', reference: 'US-0001', spotter: 'N0CALL', spotTime: new Date().toISOString().slice(0, 19) }] };"),
        rule("req.path === '/qrzxml'", &text(qrz_xml)),
        rule("req.path === '/qrz/api' && req.form.ACTION === 'STATUS'", &text("RESULT=OK&CALLSIGN=N0CALL&COUNT=0")),
        rule("req.path === '/qrz/api' && req.form.ACTION === 'INSERT'", "return { body: 'RESULT=OK&COUNT=1&LOGID=' + (5000 + ++state.seq) };"),
        rule("req.path === '/qrz/api' && req.form.ACTION === 'FETCH'", &text("RESULT=OK&COUNT=0&ADIF=")),
        rule("req.path === '/qrz/api' && req.form.ACTION === 'DELETE'", &text("RESULT=OK&COUNT=1")),
        rule("req.path === '/clublog/v1/qso/batch'", "return { json: { results: req.json.qsos.map(() => ({ status: 'created', qsoid: 100000 + ++state.seq })) } };"),
        rule("req.path === '/clublog/v1/qso/deletions'", "return { json: { deleted: req.json.qsoids.length } };"),
        rule("req.path.startsWith('/clublog/v1/logs/')", "return { json: { matches: [], next_cursor: null } };"),
    ] })
}

fn lotw_script() -> Value {
    let f = |k: &str, v: &str| format!("<{k}:{}>{v} ", v.len());
    let rec = [
        ("CALL", "K9LOTW"),
        ("BAND", "40M"),
        ("MODE", "FT8"),
        ("QSO_DATE", "20250602"),
        ("TIME_ON", "130500"),
        ("APP_LoTW_OWNCALL", "N0CALL"),
        ("STATION_CALLSIGN", "N0CALL"),
        ("MY_GRIDSQUARE", "DM79wa"),
        ("QSL_RCVD", "N"),
    ]
    .map(|(k, v)| f(k, v))
    .concat();
    let body = format!(
        "ARRL Logbook of the World\n<APP_LoTW_NUMREC:1>1 <APP_LoTW_LASTQSORX:19>2025-06-14 12:00:00 <EOH>\n{rec}<EOR>\n"
    );
    let empty = "ARRL Logbook of the World\n<APP_LoTW_NUMREC:1>0 <EOH>\n";
    json!({
        "qsos": [{ "status": 200, "body": body }],
        "qsls": [{ "status": 200, "body": empty }],
        "upload": [{ "status": 200, "body": "<html><!-- .UPL. accepted --><!-- .UPLMESSAGE. File queued --></html>" }],
    })
}

struct World {
    dir: tempfile::TempDir,
    env: BTreeMap<String, String>,
    wsjtx: u16,
    client: reqwest::Client,
    _fakes: Vec<Proc>,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let w = dir.path();
    let data = w.join("data");
    std::fs::create_dir_all(data.join("tqsl")).unwrap();
    std::fs::copy(
        support().join("sync-stations-one.yaml"),
        w.join("stations.yaml"),
    )
    .unwrap();
    std::fs::write(
        data.join("tqsl/fake.json"),
        json!({ "certs": ["N0CALL\tdxcc=291\tstatus=active\tserial=1001\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30"], "sign": { "code": 0 } }).to_string(),
    )
    .unwrap();
    std::fs::write(w.join("svc.json"), rules().to_string()).unwrap();
    std::fs::write(w.join("lotw.json"), lotw_script().to_string()).unwrap();
    std::fs::write(w.join("contests.rss"), "<rss><channel></channel></rss>").unwrap();
    let (svc, sp) = fake("fake-svc.mjs", &[&w.join("svc.log"), &w.join("svc.json")]);
    let (lotw, lp) = fake(
        "fake-lotw.mjs",
        &[&w.join("lotw.log"), &w.join("lotw.json")],
    );
    let wsjtx = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let svc_base = format!("http://127.0.0.1:{sp}");
    let path = |p: PathBuf| p.to_string_lossy().into_owned();
    let mut env = BTreeMap::new();
    for (k, v) in [
        ("PATH", std::env::var("PATH").unwrap()),
        ("HOME", path(w.to_path_buf())),
        ("TZ", "America/Denver".into()),
        ("HOST", "127.0.0.1".into()),
        ("W1GIV_DATA", path(data.clone())),
        ("W1GIV_STATIONS", path(w.join("stations.yaml"))),
        ("TQSLDIR", path(data.join("tqsl"))),
        ("TQSL_CRQ_BIN", path(support().join("fake-tqsl.mjs"))),
        ("TQSL_KEY_PASSWORD", "invented-pass".into()), // gitleaks:allow (invented)
        ("LOTW_USERNAME", "n0call".into()),
        ("LOTW_PASSWORD", "invented-pass".into()), // gitleaks:allow (invented)
        ("LOTW_BASE_URL", format!("http://127.0.0.1:{lp}")),
        ("QRZ_LOGBOOKS", "home=invented-qrz-key-0001".into()), // gitleaks:allow (invented)
        ("QRZ_FROM", "2025-01-01".into()),
        ("QRZ_LOGBOOK_URL", format!("{svc_base}/qrz/api")),
        ("CLUBLOG_TOKEN", "invented-clublog-token-0001".into()), // gitleaks:allow (invented)
        ("CLUBLOG_API_URL", format!("{svc_base}/clublog/v1")),
        ("QRZ_USERNAME", "n0call".into()),
        ("QRZ_PASSWORD", "invented-pass".into()), // gitleaks:allow (invented)
        ("W1GIV_QRZ_XML_URL", format!("{svc_base}/qrzxml")),
        ("W1GIV_SOLAR_URL", format!("{svc_base}/solar")),
        ("W1GIV_PSK_URL", format!("{svc_base}/psk")),
        ("W1GIV_PSK_MQTT", "off".into()),
        ("W1GIV_PSK_FIRST_MS", "200".into()),
        ("W1GIV_POTA_URL", format!("{svc_base}/pota")),
        ("W1GIV_DXCLUSTER", "off".into()),
        ("W1GIV_RBN", "0".into()),
        ("SATS_TLE_URL", format!("{svc_base}/tle")),
        ("SATS_TX_URL", "off".into()),
        ("W1GIV_CALLOOK", "off".into()),
        ("W1GIV_CTY_URL", "off".into()),
        ("W1GIV_LOTW_USERS", "off".into()),
        ("W1GIV_WSPR_POLL", "off".into()),
        ("W1GIV_WSJTX_WHO", "off".into()),
        ("W1GIV_WSJTX_PORT", wsjtx.to_string()),
        ("W1GIV_CONTESTS_FILE", path(w.join("contests.rss"))),
        // uploads only when asked, so that nothing changes a row between two looks
        ("W1GIV_KICK_DELAY_MS", "86400000".into()),
        ("W1GIV_SERVICE_GAP_MS", "0".into()),
        ("W1GIV_CONFIRM_DELAY_MS", "10".into()),
        (
            "NODE_OPTIONS",
            format!(
                "--import file://{}",
                support().join("no-outside.mjs").display()
            ),
        ),
    ] {
        env.insert(k.to_string(), v);
    }
    World {
        dir,
        env,
        wsjtx,
        client: reqwest::Client::new(),
        _fakes: vec![svc, lotw],
    }
}

struct Running {
    proc: Proc,
    base: String,
    log: PathBuf,
}

impl World {
    fn db(&self) -> Connection {
        let c = Connection::open(self.dir.path().join("data/w1giv.sqlite")).unwrap();
        c.busy_timeout(Duration::from_secs(20)).unwrap();
        c
    }

    /// `units` None: the TypeScript server alone, as an image with today's settings runs it.
    async fn start(&self, name: &str, units: Option<&str>) -> Running {
        let port = free_port();
        let log = self.dir.path().join(format!("{name}.log"));
        let out = std::fs::File::create(&log).unwrap();
        let ts = ["--import", "tsx", "src/cli.ts", "serve"];
        let mut c = match units {
            None => {
                let mut c = Command::new("node");
                c.args(ts);
                c
            }
            Some(ALONE) => {
                let mut c = Command::new(env!("CARGO_BIN_EXE_w1giv-server"));
                c.arg("serve");
                c
            }
            Some(_) => {
                let mut c = Command::new(env!("CARGO_BIN_EXE_w1giv-server"));
                c.args(["supervise", "node"]).args(ts);
                c
            }
        };
        c.current_dir(root())
            .env_clear()
            .envs(&self.env)
            .env("PORT", port.to_string())
            .stdout(out.try_clone().unwrap())
            .stderr(out);
        if let Some(u) = units.filter(|u| *u != ALONE) {
            c.env("W1GIV_TS_PORT", free_port().to_string())
                .env("W1GIV_RUST_OWNS", u);
        }
        let run = Running {
            proc: spawn(&mut c),
            base: format!("http://127.0.0.1:{port}"),
            log,
        };
        // the front answers before the server behind it does: wait for one of its routes
        self.until(&run, "/api/version", |v| v["version"].is_string())
            .await;
        // and for one only the server behind answers, when there is one
        self.until(&run, "/api/wsjtx", |v| v.is_object()).await;
        run
    }

    async fn ask(
        &self,
        r: &Running,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, String) {
        let mut q = self
            .client
            .request(method.parse().unwrap(), format!("{}{path}", r.base))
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

    async fn until(&self, r: &Running, path: &str, done: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let (status, text) = self.ask(r, "GET", path, None).await;
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if status == 200 && done(&v) {
                return v;
            }
            assert!(
                Instant::now() < end,
                "{path}: {status} {text}\n{}",
                std::fs::read_to_string(&r.log).unwrap_or_default()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn ok(&self, r: &Running, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, text) = self.ask(r, method, path, body).await;
        assert!(
            status == 200,
            "{method} {path}: {status} {text}\n{}",
            std::fs::read_to_string(&r.log).unwrap_or_default()
        );
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// Ends as a container is stopped: SIGTERM, and it goes by itself.
    fn stop(&self, mut r: Running) {
        unsafe { libc::kill(r.proc.0.id() as i32, libc::SIGTERM) };
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = r.proc.0.try_wait().unwrap() {
                let log = std::fs::read_to_string(&r.log).unwrap_or_default();
                assert!(status.success(), "{status}: {log}");
                assert!(!log.contains("killing it"), "{log}");
                return;
            }
            assert!(Instant::now() < end, "did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Add two contacts, change one, delete the other. The first call stays.
    async fn write(&self, r: &Running, tag: &str) {
        let n = tag.len();
        for (call, time) in [
            (format!("K1{tag}"), "120000"),
            (format!("K2{tag}"), "121000"),
        ] {
            let rec = json!({ "CALL": call, "BAND": "20m", "MODE": "FT8", "FREQ": "14.074", "QSO_DATE": format!("202506{:02}", 1 + n), "TIME_ON": time,
                "STATION_CALLSIGN": "N0CALL", "MY_GRIDSQUARE": "DM79wa", "GRIDSQUARE": "FN42" });
            self.ok(r, "POST", "/api/qsos", Some(rec)).await;
        }
        let id = |call: String| async move {
            let v = self
                .ok(r, "GET", &format!("/api/qsos?call={call}"), None)
                .await;
            let rows = v
                .as_array()
                .or_else(|| v["qsos"].as_array())
                .cloned()
                .unwrap_or_default();
            assert_eq!(rows.len(), 1, "{call}: {v}");
            rows[0]["id"].as_i64().unwrap()
        };
        let keep = id(format!("K1{tag}")).await;
        self.ok(
            r,
            "PUT",
            &format!("/api/qsos/{keep}"),
            Some(json!({ "COMMENT": format!("changed at {tag} \u{00e9}") })),
        )
        .await;
        let gone = id(format!("K2{tag}")).await;
        self.ok(r, "DELETE", &format!("/api/qsos/{gone}"), None)
            .await;
    }

    /// What both servers must show alike.
    async fn seen(&self, r: &Running) -> Vec<(String, String)> {
        let mut out = vec![];
        for path in [
            "/api/qsos?limit=1000",
            "/api/qsos.adi",
            "/api/awards",
            "/api/stations",
            "/api/facets",
            "/api/grids",
        ] {
            let (status, mut text) = self.ask(r, "GET", path, None).await;
            assert_eq!(status, 200, "{path}: {text}");
            if path.ends_with(".adi") {
                // the header says when the file was made
                text = text
                    .split_once("<EOH>")
                    .map(|(_, t)| t.to_string())
                    .unwrap_or(text);
            }
            out.push((path.to_string(), text));
        }
        out
    }

    fn log_tables(&self) -> Vec<String> {
        let c = self.db();
        [
            "qsos",
            "lotw_records",
            "qrz_deletes",
            "clublog_qsos",
            "clublog_deletes",
        ]
        .iter()
        .flat_map(|t| table_rows(&c, t))
        .collect()
    }

    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// Make the unit just switched on do its work.
    async fn exercise(&self, r: &Running, unit: &str) {
        match unit {
            "solar" => {
                self.until(r, "/api/solar", |v| {
                    v["sfi"] == 150 || v["solarFlux"] == 150 || v["fetchedAt"].is_string()
                })
                .await;
            }
            "psk" => {
                self.until(r, "/api/psk", |v| {
                    !v["fetchedAt"].is_null()
                        || !v["updatedAt"].is_null()
                        || v.to_string().contains("\"okAt\":\"")
                })
                .await;
            }
            "spots" => {
                self.until(r, "/api/spots", |v| v.to_string().contains("US-0001"))
                    .await;
            }
            "lookup" => {
                self.until(r, "/api/lookup/K1ABC", |v| {
                    v.to_string().contains("Invented")
                })
                .await;
            }
            "sats" => {
                self.until(r, "/api/sats/passes?hours=48", |v| {
                    v.to_string().contains("25544")
                })
                .await;
            }
            "sync" => {
                self.ok(r, "POST", "/api/sync", None).await;
                assert_eq!(
                    self.count("SELECT COUNT(*) FROM qsos WHERE call = 'K9LOTW'"),
                    1
                );
                assert!(self.count("SELECT COUNT(*) FROM qsos WHERE lotw_status = 'uploaded'") > 0);
            }
            "services" => {
                self.ok(r, "POST", "/api/qrz/sync", None).await;
                self.ok(r, "POST", "/api/clublog/sync", None).await;
                assert!(self.count("SELECT COUNT(*) FROM qsos WHERE qrz_logid IS NOT NULL") > 0);
                assert!(self.count("SELECT COUNT(*) FROM clublog_qsos") > 0);
            }
            "radio" => {
                // a contact as WSJT-X reports it (status, the call that answered us, the logged record): the link is
                // the Rust server's now
                let s = UdpSocket::bind("127.0.0.1:0").unwrap();
                // the link opens once both servers have agreed who runs it
                let port = u64::from(self.wsjtx);
                self.until(r, "/api/wsjtx", |v| v["listening"]["port"] == port)
                    .await;
                let to = ("127.0.0.1", self.wsjtx);
                let status = codec::status(
                    "w",
                    &Status {
                        dial_hz: 14_074_000.0,
                        mode: "FT8".into(),
                        tx_mode: "FT8".into(),
                        de_call: "N0CALL".into(),
                        de_grid: "DM79".into(),
                        rx_df: 1500,
                        tx_df: 1500,
                        ..Status::default()
                    },
                );
                let now = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
                let end = Instant::now() + Duration::from_secs(30);
                loop {
                    s.send_to(&status, to).unwrap();
                    let (_, v) = self.ask(r, "GET", "/api/wsjtx", None).await;
                    if v.contains("K3UDP") {
                        break;
                    }
                    s.send_to(
                        &codec::decode(
                            "w",
                            &Decode {
                                is_new: true,
                                time_ms: (now.timestamp_millis() / 15_000 * 15_000 % 86_400_000)
                                    as u32,
                                snr: -5,
                                dt: 0.1,
                                df: 1500.0,
                                mode: "~".into(),
                                message: "N0CALL K3UDP FM18".into(),
                                low_confidence: false,
                                off_air: false,
                            },
                        ),
                        to,
                    )
                    .unwrap();
                    assert!(Instant::now() < end, "the decode never showed: {v}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let adif = format!(
                    "<CALL:5>K3UDP<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075500<QSO_DATE:8>{}<TIME_ON:6>{}<STATION_CALLSIGN:6>N0CALL<MY_GRIDSQUARE:6>DM79wa<EOR>",
                    now.format("%Y%m%d"),
                    now.format("%H%M%S")
                );
                s.send_to(&codec::adif("w", &adif), to).unwrap();
                while self.count("SELECT COUNT(*) FROM qsos WHERE call = 'K3UDP'") == 0 {
                    assert!(
                        Instant::now() < end,
                        "the logged contact never came: {}",
                        std::fs::read_to_string(&r.log).unwrap_or_default()
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            u => panic!("no work for {u}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_unit_in_turn_and_back_to_typescript_alone() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the switch-back test did NOT run");
        return;
    }
    let w = world();
    // today: the TypeScript server alone
    let ts = w.start("today", None).await;
    w.write(&ts, "A").await;
    w.stop(ts);

    // the front with no unit, then one more unit each time
    let mut tags = "AB".to_string();
    for step in 0..=ORDER.len() {
        let owned = ORDER[..step].join(",");
        let name = step.checked_sub(1).map_or("front", |i| ORDER[i]);
        let both = w.start(&format!("{step}-{name}"), Some(&owned)).await;
        let rows = w.seen(&both).await;
        assert!(
            rows[0].1.contains(&format!("K9T{}", tags.len() - 1)) || step == 0,
            "the TypeScript server's contact is not shown"
        );
        w.write(&both, &tags).await;
        if step > 0 {
            w.exercise(&both, name).await;
        }
        let shown = w.seen(&both).await;
        w.stop(both);
        let tables = w.log_tables();

        // back: the TypeScript server alone on the same database
        let ts = w.start(&format!("{step}-{name}-back"), None).await;
        for ((path, rust), (_, alone)) in shown.iter().zip(w.seen(&ts).await) {
            assert_eq!(*rust, alone, "after {name}: {path}");
        }
        assert_eq!(
            tables,
            w.log_tables(),
            "after {name}: starting TypeScript alone changed the log"
        );
        assert_eq!(
            w.count("SELECT COUNT(*) FROM pragma_integrity_check WHERE integrity_check <> 'ok'"),
            0
        );
        // it works what the Rust server left: a change to one of its contacts, a sync, a contact of its own
        if step >= 6 {
            w.ok(&ts, "POST", "/api/sync", None).await;
        }
        let v = w
            .ok(&ts, "GET", &format!("/api/qsos?call=K1{tags}"), None)
            .await;
        let rows = v
            .as_array()
            .or_else(|| v["qsos"].as_array())
            .cloned()
            .unwrap();
        w.ok(
            &ts,
            "PUT",
            &format!("/api/qsos/{}", rows[0]["id"]),
            Some(json!({ "COMMENT": "changed again by TypeScript" })),
        )
        .await;
        let rec = json!({ "CALL": format!("K9T{}", tags.len()), "BAND": "15m", "MODE": "FT8", "FREQ": "21.074", "QSO_DATE": "20250611",
            "TIME_ON": format!("{:02}0000", tags.len()), "STATION_CALLSIGN": "N0CALL", "MY_GRIDSQUARE": "DM79wa" });
        w.ok(&ts, "POST", "/api/qsos", Some(rec)).await;
        w.stop(ts);
        tags.push('B');
    }
    // every unit's service was really asked, and nothing but the fakes was
    let asked = std::fs::read_to_string(w.dir.path().join("svc.log")).unwrap();
    for url in [
        "\"/solar",
        "\"/psk",
        "\"/pota",
        "\"/tle",
        "\"/qrzxml",
        "\"/qrz/api",
        "\"/clublog/",
    ] {
        assert!(asked.contains(url), "{url} was never asked");
    }
    assert!(
        !std::fs::read_to_string(w.dir.path().join("lotw.log"))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_alone_and_back_to_both_other_ways() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the switch-back test did NOT run");
        return;
    }
    let w = world();
    let ts = w.start("today", None).await;
    w.write(&ts, "A").await;
    let before = w.seen(&ts).await;
    w.stop(ts);

    let alone = w.start("alone", Some(ALONE)).await;
    for ((path, ts), (_, rust)) in before.iter().zip(w.seen(&alone).await) {
        assert_eq!(*ts, rust, "alone: {path}");
    }
    w.write(&alone, "AB").await;
    for unit in ["sync", "services"] {
        w.exercise(&alone, unit).await;
    }
    w.ok(
        &alone,
        "PUT",
        "/api/settings",
        Some(json!({ "HAMQTH_USERNAME": "n0call-alone" })),
    )
    .await;
    w.ok(
        &alone,
        "POST",
        "/api/stations",
        Some(json!({ "name": "Cabin", "grid": "DN70aa", "state": "CO", "upload": false })),
    )
    .await;
    let mut shown = w.seen(&alone).await;
    let mut settings = w.ok(&alone, "GET", "/api/settings", None).await["settings"].clone();
    w.stop(alone);

    let others = ORDER[..ORDER.len() - 1].join(",");
    let ways: [(&str, Option<&str>); 4] = [
        ("back-typescript", None),
        ("back-rust", Some(&others)),
        ("alone-again", Some(ALONE)),
        ("back-typescript-again", None),
    ];
    for (i, (name, units)) in ways.into_iter().enumerate() {
        let tables = w.log_tables();
        let run = w.start(name, units).await;
        for ((path, was), (_, is)) in shown.iter().zip(w.seen(&run).await) {
            assert_eq!(*was, is, "{name}: {path}");
        }
        assert_eq!(tables, w.log_tables(), "{name}: starting changed the log");
        let now = w.ok(&run, "GET", "/api/settings", None).await["settings"].clone();
        assert_eq!(settings, now, "{name}: the settings");
        assert!(now.to_string().contains("n0call-alone"), "{name}: {now}");
        let stations = w.ok(&run, "GET", "/api/stations", None).await.to_string();
        assert!(stations.contains("\"Cabin\""), "{name}: {stations}");
        // it works on: a contact, and a setting and a profile changed for the next way to find
        w.write(&run, &"C".repeat(i + 3)).await;
        w.ok(
            &run,
            "PUT",
            "/api/settings",
            Some(json!({ "HAMQTH_USERNAME": format!("n0call-alone-{i}") })),
        )
        .await;
        w.ok(
            &run,
            "PUT",
            "/api/stations/cabin",
            Some(json!({ "name": "Cabin", "grid": "DN70aa", "state": "CO", "rig": format!("Example {i}"), "upload": false })),
        )
        .await;
        shown = w.seen(&run).await;
        settings = w.ok(&run, "GET", "/api/settings", None).await["settings"].clone();
        w.stop(run);
    }
    assert_eq!(
        w.count("SELECT COUNT(*) FROM pragma_integrity_check WHERE integrity_check <> 'ok'"),
        0
    );
}
