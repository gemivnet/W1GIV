//! Both station apps, the real programs, against the same stand-ins: one fake server, one fake rigctld, one WSJT-X
//! folder, fake PulseAudio tools and a fake AT-SPI helper. The TypeScript app (`station/src`, run with tsx) goes first,
//! then the Rust one, through the same day: pair, start the station, send a picture, lose the server, get an update,
//! lose the radio, stop; then stop it while WSJT-X runs on a radio that refuses 'T 0', and start it again. What each asks the server and does to the computer must be the same.
//!
//! Linux only, and only where no real `wsjtx` or `rigctld` runs: the apps find processes by name and would close them.
//! Needs node and the repository's node_modules (yarn install). Takes about nine minutes (the 60 s of the Halt, and the three starts).
//! Invented data only.
#![cfg(target_os = "linux")]
mod common;
use common::{FakeRigctld, Reply, fake_rigctld, fake_server};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A program this test started, stopped when the test ends.
struct Own(Child);
impl Drop for Own {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Own {
    fn ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}

fn running(name: &str) -> Vec<u32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let line = std::fs::read(e.path().join("cmdline")).ok()?;
            let argv0 = String::from_utf8_lossy(line.split(|b| *b == 0).next()?).into_owned();
            (Path::new(&argv0).file_name()?.to_str()? == name).then_some(pid)
        })
        .collect()
}

async fn wait_for(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// What the site says and wants, changed by the test as the day goes on.
#[derive(Default)]
struct Site {
    down: AtomicBool,
    idle: AtomicBool,
    pressed: AtomicBool,
    job_given: AtomicBool,
    picture_over: AtomicBool,
}

fn wav() -> Vec<u8> {
    let mut b = vec![0u8; 244];
    b[0..4].copy_from_slice(b"RIFF");
    b[8..16].copy_from_slice(b"WAVEfmt ");
    b[36..40].copy_from_slice(b"data");
    b[16..20].copy_from_slice(&16u32.to_le_bytes());
    b[24..28].copy_from_slice(&12000u32.to_le_bytes());
    b[40..44].copy_from_slice(&200u32.to_le_bytes());
    b
}

/// What one app did, in a form two apps can be compared by.
#[derive(Debug, PartialEq)]
struct Day {
    pair_body: Value,
    pairing_keys: Vec<String>,
    asked: BTreeSet<String>,
    first_hello: Value,
    update_hello: Value,
    sstv_states: Vec<String>,
    sstv_first: Value,
    ptt: Vec<String>,
    presses: BTreeSet<String>,
    halted_for_outage: bool,
    /// 'T 0' followed the Halt of the outage.
    unkeyed_after_outage: bool,
    stop_with_wsjtx_running: Stop,
    volume: Vec<String>,
    ini: String,
    desired: String,
}

/// A stop while WSJT-X runs on a radio that refuses 'T 0', and the start after it.
#[derive(Debug, Default, PartialEq)]
struct Stop {
    halted: bool,
    unkey_tried: bool,
    noted_as_keyed: bool,
    start_says_refused: bool,
    on_receive_after: bool,
    note_gone_after: bool,
}

fn end_wsjtx() {
    for pid in running("wsjtx") {
        // (started by the app under test, from this test's own script)
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// The keys and values of a hello that do not depend on this computer or this run.
fn steady(hello: &Value, dir: &Path, server: &str) -> Value {
    let mut h = hello.clone();
    let o = h.as_object_mut().unwrap();
    for k in ["host", "arch", "platform_version"] {
        o.remove(k);
    }
    if let Some(r) = o.get_mut("rigctld").and_then(Value::as_object_mut) {
        r.remove("addresses");
        r.remove("port");
    }
    let text = h.to_string().replace(dir.to_str().unwrap(), "$DIR");
    serde_json::from_str(&text.replace(server, "$SERVER")).unwrap()
}

/// What the app and the stand-ins said, printed when a day fails.
struct Said(PathBuf);
impl Drop for Said {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for f in ["app.log", "calls"] {
                println!("--- {f}\n{}", text(&self.0.join(f)));
            }
        }
    }
}

async fn a_day(mut app: impl FnMut() -> Command, rig: &FakeRigctld) -> Day {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let _said = Said(dir.clone());
    let (bin, home, user) = (dir.join("bin"), dir.join("station"), dir.join("user"));
    for d in [&bin, &user] {
        std::fs::create_dir_all(d).unwrap();
    }
    let calls = dir.join("calls");
    let radio = dir.join("ttyRADIO");
    std::fs::write(&radio, "").unwrap();
    let c = calls.display();
    script(
        &bin,
        "pactl",
        &format!(
            r#"#!/bin/sh
case "$*" in
  *"list sinks") echo '[{{"name":"radio_out","description":"Radio out","volume":{{"mono":{{"value_percent":"100%"}}}}}}]' ;;
  *"list sources") echo '[{{"name":"radio_in","description":"Radio in"}}]' ;;
  set-sink-volume*) echo "pactl $*" >> {c} ;;
esac
"#
        ),
    );
    script(
        &bin,
        "parec",
        "#!/bin/sh\nwhile :; do head -c 2400 /dev/zero || exit; sleep 0.1; done\n",
    );
    script(&bin, "paplay", "#!/bin/sh\nsleep 2\n");
    script(&bin, "dpkg-query", "#!/bin/sh\necho 3.0.2\n");
    let wsjtx = script(
        &bin,
        "wsjtx-start",
        "#!/bin/bash\nexec -a wsjtx sleep 600\n",
    );
    let atspi = script(
        &dir,
        "atspi.py",
        &format!(
            "import json, sys\nfor line in sys.stdin:\n    m = json.loads(line)\n    a = m.get('args') or {{}}\n    with open('{c}', 'a') as f:\n        f.write('atspi %s %s\\n' % (m['cmd'], json.dumps(a, sort_keys=True)))\n    r = bool(a.get('tick')) if m['cmd'] == 'uia.hold' else 'pressed'\n    print(json.dumps({{'id': m['id'], 'ok': True, 'result': r}}), flush=True)\n"
        ),
    );
    // a rigctld that is "already running", so neither app needs hamlib installed; it is ours to be stopped
    let mut rigctld = Own(Command::new("sleep")
        .arg0("rigctld")
        .arg("600")
        .spawn()
        .unwrap());

    let site: Arc<Site> = Default::default();
    let s2 = site.clone();
    let config = json!({
        "radio": { "model": 1, "port": radio, "rigctldPort": rig.port },
        "audio": { "playback": "radio_out", "capture": "radio_in" },
        "wsjtx": { "path": wsjtx },
    });
    let srv = fake_server(Arc::new(move |path, body| {
        if s2.down.load(Ordering::SeqCst) {
            return Reply::Err(503, "down".into());
        }
        match path {
            "/api/station/pair" => Reply::Json(json!({ "id": 1, "name": "ci", "token": "invented-token" })), // gitleaks:allow (invented)
            "/api/station/hello" => {
                let idle = s2.idle.load(Ordering::SeqCst);
                Reply::Json(json!({
                    "id": 1, "name": "ci", "config": config, "server": { "version": "9.9.9" },
                    "update": { "version": "9.9.9" },
                    "idle": { "idle": idle, "reason": if idle { "quiet" } else { "transmitting" } },
                    "station": { "callsign": "N0CALL", "grid": "DM79wa" },
                    "udp": { "host": "127.0.0.1", "port": 2337 },
                }))
            }
            "/api/wsjtx/audio" => {
                if s2.pressed.swap(true, Ordering::SeqCst) {
                    Reply::Json(json!({ "volume": null, "pollMs": 1000 }))
                } else {
                    Reply::Json(json!({ "volume": 0.5, "tickHold": true, "txDf": 1500, "enableTx": true, "pollMs": 1000 }))
                }
            }
            "/api/sstv/agent" => {
                let b = body.cloned().unwrap_or_default();
                if b["playing"]["state"] == "done" {
                    s2.picture_over.store(true, Ordering::SeqCst);
                }
                if b["canPlay"] == true && !s2.job_given.swap(true, Ordering::SeqCst) {
                    Reply::Json(json!({ "listen": true, "job": { "id": 9, "seconds": 30 }, "pollMs": 500 }))
                } else {
                    Reply::Json(json!({ "listen": true, "pollMs": 500 }))
                }
            }
            "/api/sstv/agent/wav/9" => Reply::Bytes(wav()),
            "/api/noise/audio" => Reply::Json(json!({ "pollMs": 1000 })),
            "/api/vna/agent" => Reply::Json(json!({ "job": null })),
            _ => Reply::Json(json!({ "ok": true })),
        }
    }))
    .await;

    let run = |mut cmd: Command| {
        cmd.env("W1GIV_STATION_HOME", &home)
            .env("W1GIV_STATION_ATSPI", &atspi)
            .env("HOME", &user)
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .env_remove("W1GIV_SERVER")
            .env_remove("W1GIV_PAIR_CODE")
            .env_remove("W1GIV_STATION_NO_UPDATE")
            .stdin(Stdio::null());
        cmd
    };
    let mut pair = app();
    pair.args([
        "pair",
        "--server",
        &srv.url(),
        "--code",
        "ABCD-EFGH",
        "--name",
        "ci",
    ]);
    let out = run(pair).output().unwrap();
    assert!(
        out.status.success(),
        "pair: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let log = std::fs::File::create(dir.join("app.log")).unwrap();
    let mut start = app();
    start.arg("run");
    let mut start = run(start);
    start
        .stdout(log.try_clone().unwrap())
        .stderr(log.try_clone().unwrap());
    let mut running_app = Own(start.spawn().unwrap());
    let said = || format!("{}\n{}", text(&dir.join("app.log")), text(&calls));
    let lines = || text(&calls).lines().map(str::to_string).collect::<Vec<_>>();
    let pressed = |what: &str| {
        lines()
            .iter()
            .filter(|l| l.starts_with(&format!("atspi {what} ")))
            .count()
    };
    let ini = user.join(".config/WSJT-X.ini");

    // the radio is there: WSJT-X is set up and started, the levels set, the presses made, the picture sent
    wait_for("WSJT-X started", 60, || !running("wsjtx").is_empty()).await;
    wait_for("the picture sent and reported", 60, || {
        site.picture_over.load(Ordering::SeqCst)
    })
    .await;
    wait_for("the presses", 30, || {
        pressed("uia.enableTx") > 0 && pressed("uia.txdf") > 0
    })
    .await;
    wait_for("the noise meter", 30, || srv.count("/api/noise/audio") > 0).await;
    assert!(ini.exists(), "no WSJT-X.ini: {}", said());
    assert_eq!(
        pressed("uia.haltTx"),
        0,
        "nothing halted while the server answers: {}",
        said()
    );

    // the server goes: Halt, after a minute and not before
    let gone = Instant::now();
    site.down.store(true, Ordering::SeqCst);
    wait_for("Halt Tx with the server gone", 100, || {
        pressed("uia.haltTx") > 0
    })
    .await;
    let after = gone.elapsed();
    let tried = || {
        rig.log
            .lock()
            .unwrap()
            .iter()
            .filter(|l| *l == "T 0")
            .count()
    };
    let before = tried();
    wait_for("'T 0' after the Halt", 30, || tried() > before).await;
    assert!(
        after >= Duration::from_secs(55),
        "Halt after only {after:?}"
    );
    assert!(
        !home.join("desired-version").exists(),
        "no update while it transmits"
    );
    site.idle.store(true, Ordering::SeqCst);
    site.down.store(false, Ordering::SeqCst);

    // back, and idle: the update is asked for
    wait_for("the update asked for", 100, || {
        home.join("desired-version").exists()
    })
    .await;
    let hellos = srv.count("/api/station/hello");
    wait_for("a hello that says so", 90, || {
        srv.count("/api/station/hello") > hellos
    })
    .await;

    // the radio is switched off: WSJT-X is closed and rigctld stopped
    std::fs::remove_file(&radio).unwrap();
    wait_for("WSJT-X closed", 60, || running("wsjtx").is_empty()).await;
    wait_for("rigctld stopped", 60, || rigctld.ended()).await;

    assert!(!running_app.ended(), "the app ended by itself: {}", said());
    let ok = Command::new("kill")
        .arg(running_app.0.id().to_string())
        .status()
        .unwrap();
    assert!(ok.success());
    wait_for("the app stopped", 30, || running_app.ended()).await;
    assert!(
        running_app.0.wait().unwrap().success(),
        "a clean stop: {}",
        said()
    );

    let seen = srv.seen();
    let bodies = |path: &str| {
        seen.iter()
            .filter(|s| s.path == path)
            .filter_map(|s| s.body.clone())
            .collect::<Vec<_>>()
    };
    let hello = bodies("/api/station/hello");
    let sstv = bodies("/api/sstv/agent");
    let mut states: Vec<String> = sstv
        .iter()
        .filter_map(|b| b["playing"]["state"].as_str().map(str::to_string))
        .collect();
    states.dedup();
    let pairing: Value = serde_json::from_str(&text(&home.join("pairing.json"))).unwrap();
    let mut ptt = rig
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with('T') || *l == "t")
        .cloned()
        .collect::<Vec<_>>();
    ptt.dedup();
    // how often an unkey is repeated depends on which job's turn came first: one 'T 0' and its read back in a row count
    let mut at = 2;
    while at + 1 < ptt.len() {
        if ptt[at - 2..at] == ["T 0", "t"] && ptt[at..at + 2] == ["T 0", "t"] {
            ptt.drain(at..at + 2);
        } else {
            at += 1;
        }
    }
    rig.log.lock().unwrap().clear();
    let update = hello
        .iter()
        .rev()
        .find(|h| h["update"]["state"] == "waiting")
        .unwrap_or_else(|| panic!("no hello says the update waits: {hello:?}"));
    let mut day = Day {
        pair_body: bodies("/api/station/pair")[0].clone(),
        pairing_keys: pairing.as_object().unwrap().keys().cloned().collect(),
        asked: seen.iter().map(|s| s.path.clone()).collect(),
        // (which of these two jobs has run before the first report is a matter of which loop went first)
        first_hello: {
            let mut h = steady(&hello[0], &dir, &srv.url());
            for job in ["sstv", "vna"] {
                if let Some(j) = h.pointer_mut("/jobs").and_then(Value::as_object_mut) {
                    j.remove(job);
                }
            }
            h
        },
        update_hello: steady(update, &dir, &srv.url()),
        sstv_states: states,
        sstv_first: sstv[0].clone(),
        ptt,
        presses: lines()
            .into_iter()
            .filter(|l| l.starts_with("atspi "))
            .collect(),
        halted_for_outage: true,
        unkeyed_after_outage: true,
        stop_with_wsjtx_running: Stop::default(),
        volume: lines()
            .into_iter()
            .filter(|l| l.starts_with("pactl "))
            .collect(),
        ini: text(&ini)
            .replace(dir.to_str().unwrap(), "$DIR")
            .replace(&rig.port.to_string(), "$RIG"),
        desired: text(&home.join("desired-version")),
    };

    // The radio is back and WSJT-X runs again; it is left keyed and the radio refuses 'T 0'. The app is stopped (on
    // Linux WSJT-X goes with it), and started again.
    std::fs::write(&radio, "").unwrap();
    let mut again = app();
    again.arg("run");
    let mut again = run(again);
    again
        .stdout(log.try_clone().unwrap())
        .stderr(log.try_clone().unwrap());
    let mut second = Own(again.spawn().unwrap());
    wait_for("WSJT-X started again", 90, || !running("wsjtx").is_empty()).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let halts = pressed("uia.haltTx");
    rig.ptt.store(1, Ordering::SeqCst);
    rig.stuck.store(true, Ordering::SeqCst);
    let before = tried();
    let ok = Command::new("kill")
        .arg(second.0.id().to_string())
        .status()
        .unwrap();
    assert!(ok.success());
    wait_for("the app stopped, keyed", 60, || second.ended()).await;
    let halted = pressed("uia.haltTx") > halts;
    let unkey_tried = tried() > before;
    let noted_as_keyed = home.join("keyed").exists();
    end_wsjtx();
    let mut third = app();
    third.arg("run");
    let mut third = run(third);
    third.stdout(log.try_clone().unwrap()).stderr(log);
    let third = Own(third.spawn().unwrap());
    let refused = || {
        srv.seen().iter().any(|s| {
            s.path == "/api/station/hello"
                && s.body
                    .as_ref()
                    .is_some_and(|b| b["problems"].to_string().contains("refuses to be switched"))
        })
    };
    wait_for("the refusal reported", 90, refused).await;
    let start_says_refused = refused();
    rig.stuck.store(false, Ordering::SeqCst);
    wait_for("back on receive", 30, || {
        rig.ptt.load(Ordering::SeqCst) == 0
    })
    .await;
    wait_for("the note gone", 10, || !home.join("keyed").exists()).await;
    day.stop_with_wsjtx_running = Stop {
        halted,
        unkey_tried,
        noted_as_keyed,
        start_says_refused,
        on_receive_after: rig.ptt.load(Ordering::SeqCst) == 0,
        note_gone_after: !home.join("keyed").exists(),
    };
    drop(third);
    end_wsjtx();
    day
}

#[tokio::test(flavor = "multi_thread")]
async fn differential_the_typescript_and_the_rust_app_live_the_same_day() {
    for name in ["wsjtx", "rigctld"] {
        assert!(
            running(name).is_empty(),
            "a {name} is running on this computer: this test would close it, run it elsewhere"
        );
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let repo = repo.canonicalize().unwrap();
    assert!(
        repo.join("node_modules/tsx").exists(),
        "yarn install first: the TypeScript app runs through tsx"
    );
    let rig = fake_rigctld().await;
    let ts = a_day(
        || {
            let mut c = Command::new("node");
            c.args(["--import", "tsx"])
                .arg(repo.join("station/src/main.ts"))
                .current_dir(&repo);
            c
        },
        &rig,
    )
    .await;
    let rust = a_day(|| Command::new(env!("CARGO_BIN_EXE_w1giv-station")), &rig).await;
    // each part by name first, so a difference says where it is
    let as_value = |d: &Day| {
        json!({
            "pair_body": d.pair_body, "pairing_keys": d.pairing_keys, "asked": d.asked,
            "first_hello": d.first_hello, "update_hello": d.update_hello, "sstv_states": d.sstv_states,
            "sstv_first": d.sstv_first, "ptt": d.ptt, "presses": d.presses,
        "halted_for_outage": d.halted_for_outage, "unkeyed_after_outage": d.unkeyed_after_outage,
            "stop": format!("{:?}", d.stop_with_wsjtx_running), "volume": d.volume, "ini": d.ini, "desired": d.desired,
        })
    };
    let (a, b) = (as_value(&ts), as_value(&rust));
    for (k, v) in a.as_object().unwrap() {
        assert_eq!(&b[k], v, "{k}: Rust (left) and TypeScript (right) differ");
    }
    assert_eq!(rust, ts);
}
