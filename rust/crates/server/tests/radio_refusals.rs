//! What must refuse, on this server alone: nothing is keyed when it may not be. Fake rigctld on 127.0.0.1 only.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::fake_rig::How;
use radio::*;
use serde_json::{Value, json};
use std::time::Duration;
use w1giv_server::radio::{self as unit, WsjtxStatus};

/// The three ways a person keys: the tune carrier, the radio's tuner, CW.
fn three() -> [(&'static str, Option<Value>); 3] {
    [
        ("/api/tune", tune_body(1)),
        ("/api/tune/tuner", None),
        ("/api/rigs/1/morse", Some(json!({ "text": "TEST" }))),
    ]
}

async fn cw_radio(extra: &[(&str, &str)]) -> Ours {
    let o = ours(extra).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    o
}

async fn refused(o: &Ours, path: &str, body: Option<Value>, want: &str) {
    let (status, text) = o.side.call("POST", path, body).await;
    assert!(
        status != 200 && text.contains(want),
        "{path}: {status} {text}, wanted {want:?}"
    );
}

async fn all_refused(o: &Ours, want: &str) {
    for (path, body) in three() {
        refused(o, path, body, want).await;
    }
    none_keyed(&o.side.rig);
}

safety!(the_notice_is_asked_for_before_anything_else, {
    let o = cw_radio(&[]).await;
    o.side.sql("DELETE FROM state WHERE k = 'operator.ack'");
    // even before what is wrong with the request
    refused(
        &o,
        "/api/tune",
        Some(json!({ "watts": 500 })),
        "operator warning",
    )
    .await;
    refused(&o, "/api/rigs/1/morse", Some(json!({})), "operator warning").await;
    all_refused(&o, "operator warning").await;
});

safety!(what_the_other_side_holds_is_not_keyed, {
    let o = cw_radio(&[]).await;
    *o.hub.held.lock().unwrap() = Some("an invented reason".into());
    all_refused(&o, "transmitting is held: an invented reason").await;
});

safety!(nothing_keys_while_the_two_servers_disagree, {
    let o = cw_radio(&[("W1GIV_OWNS_CHECK_MS", "600000")]).await;
    // the unit `radio`'s bit
    let bit = w1giv_server::owns::UNITS
        .iter()
        .position(|u| *u == "radio")
        .unwrap();
    o.app
        .owns_held
        .store(1 << bit, std::sync::atomic::Ordering::SeqCst);
    all_refused(&o, "disagree").await;
});

safety!(a_server_that_is_stopping_keys_nothing, {
    let o = cw_radio(&[]).await;
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || unit::shutdown(&app, Duration::from_secs(2)))
        .await
        .unwrap();
    all_refused(&o, "the server is stopping").await;
});

safety!(the_license_class_is_kept_to, {
    let o = cw_radio(&[("W1GIV_LICENSE_CLASS", "technician")]).await;
    all_refused(
        &o,
        "outside a Technician license's part of the band (47 CFR 97.301)",
    )
    .await;
});

safety!(cw_is_150_hz_each_side_at_the_edge_of_a_class_s_part, {
    let o = cw_radio(&[("W1GIV_LICENSE_CLASS", "general")]).await;
    let send = || Some(json!({ "text": "TEST" }));
    for hz in [14_025_100, 14_149_900] {
        o.side.rig.set(|s| s.freq = hz);
        refused(&o, "/api/rigs/1/morse", send(), "outside a General license").await;
    }
    none_keyed(&o.side.rig);
    for hz in [14_025_200, 14_149_800] {
        o.side.rig.set(|s| s.freq = hz);
        let (status, text) = o.side.call("POST", "/api/rigs/1/morse", send()).await;
        assert_eq!(status, 200, "{hz}: {text}");
    }
});

safety!(cw_with_a_class_that_cannot_be_read_is_not_sent, {
    let o = cw_radio(&[("W1GIV_LICENSE_CLASS", "genral")]).await;
    refused(
        &o,
        "/api/rigs/1/morse",
        Some(json!({ "text": "TEST" })),
        "cannot be read",
    )
    .await;
    none_keyed(&o.side.rig);
});

// The class comes from the settings file: once that cannot be read, what it held before permits nothing.
safety!(
    a_settings_file_that_breaks_is_not_read_as_the_class_it_had,
    {
        let o = cw_radio(&[("W1GIV_LICENSE_CLASS", "")]).await;
        let file = o.side.db.parent().unwrap().join("settings.json");
        std::fs::write(&file, r#"{"values":{"W1GIV_LICENSE_CLASS":"extra"}}"#).unwrap();
        let send = || Some(json!({ "text": "TEST" }));
        let (status, text) = o.side.call("POST", "/api/rigs/1/morse", send()).await;
        assert_eq!(status, 200, "{text}");
        std::fs::write(&file, r#"{"values":{"W1GIV_LIC"#).unwrap();
        refused(&o, "/api/rigs/1/morse", send(), "cannot be read").await;
    }
);

safety!(a_sweep_leaves_out_what_the_class_does_not_have, {
    let o = ours(&[("W1GIV_LICENSE_CLASS", "general")]).await;
    let body = json!({ "watts": 10, "seconds": 1, "lo": 14000000, "hi": 14350000, "points": 3 });
    let (status, text) = o.side.call("POST", "/api/tune", Some(body)).await;
    assert!(
        status == 200 && text.contains("Left out 2 of 3"),
        "{status} {text}"
    );
    assert_eq!(o.side.rig.count("T 1"), 1);
});

safety!(nothing_keys_outside_the_amateur_bands, {
    let o = cw_radio(&[]).await;
    o.side.rig.set(|s| s.freq = 13_000_000);
    all_refused(&o, "outside the amateur bands").await;
});

safety!(sixty_metres_keeps_its_rules, {
    let o = cw_radio(&[]).await;
    o.side.rig.set(|s| s.freq = 5_340_000);
    let [tune, tuner, cw] = three();
    refused(&o, tune.0, tune.1, "60 m").await;
    refused(&o, tuner.0, tuner.1, "channel centre").await;
    refused(&o, cw.0, cw.1, "60 m").await;
    none_keyed(&o.side.rig);
});

safety!(a_tune_lasts_ten_seconds_at_most, {
    let o = ours(&[]).await;
    refused(&o, "/api/tune", tune_body(11), "seconds: 1 to 10").await;
    let sweep = json!({ "watts": 10, "seconds": 5, "lo": 14000000, "hi": 14350000 });
    refused(&o, "/api/tune", Some(sweep), "up to 4 seconds").await;
    none_keyed(&o.side.rig);
});

safety!(one_tune_at_a_time_and_nothing_else_meanwhile, {
    let o = cw_radio(&[]).await;
    let tuning = spawn(&o, "/api/tune", tune_body(4));
    wait_for(&o.side.rig, "T 1").await;
    refused(&o, "/api/tune", tune_body(1), "a tune is already running").await;
    refused(&o, "/api/tune/tuner", None, "a tune is already running").await;
    refused(
        &o,
        "/api/rigs/1/morse",
        Some(json!({ "text": "TEST" })),
        // as the TypeScript: the job that has the radio is a hold, asked before the lease
        "transmitting is held: the tune carrier is using the radio",
    )
    .await;
    assert_eq!(o.side.rig.count("T 1"), 1);
    assert!(!o.side.rig.commands().iter().any(|c| c.starts_with("b ")));
    halt(&o).await;
    let _ = tuning.await;
});

safety!(a_job_that_took_the_rig_while_cw_waited_its_turn_keeps_it, {
    let o = cw_radio(&[]).await;
    let lock = unit::rig_lock(&o.app, 1);
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _turn = lock.lock();
        let _ = wait.recv();
    });
    let sending = spawn(&o, "/api/rigs/1/morse", Some(json!({ "text": "TEST" })));
    // past the first look, and now waiting its turn
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while unit::keying(&o.app).as_deref() != Some("a morse send") {
        assert!(std::time::Instant::now() < end, "never waiting");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let lease = unit::acquire(&o.app, 1, "the tuner")
        .map_err(|e| e.message())
        .unwrap();
    release.send(()).unwrap();
    let (status, text) = sending.await.unwrap();
    // refused by whichever look came after the lease: the hold (the second look) or the taken lease
    assert!(
        matches!(status, 400 | 422)
            && (text.contains("the tuner") || text.contains("transmitting is held")),
        "{status} {text}"
    );
    assert!(!o.side.rig.commands().iter().any(|c| c.starts_with("b ")));
    none_keyed(&o.side.rig);
    drop(lease);
    holder.join().unwrap();
});

// ... and one that finds the rig taken says so at once, without waiting for a turn.
safety!(cw_on_a_rig_that_is_taken_does_not_wait_its_turn, {
    let o = cw_radio(&[]).await;
    let lock = unit::rig_lock(&o.app, 1);
    let _turn = lock.lock();
    let _lease = unit::acquire(&o.app, 1, "a manual tune")
        .map_err(|e| e.message())
        .unwrap();
    let sending = spawn(&o, "/api/rigs/1/morse", Some(json!({ "text": "TEST" })));
    let (status, text) = tokio::time::timeout(Duration::from_secs(20), sending)
        .await
        .expect("it waited for the turn")
        .unwrap();
    assert!(
        status == 422 && text.contains("a manual tune"),
        "{status} {text}"
    );
});

fn status(dial: f64, transmitting: bool) -> Option<WsjtxStatus> {
    Some(WsjtxStatus {
        mode: "FT8".into(),
        dial_hz: dial,
        transmitting,
    })
}

async fn called(o: &Ours, name: &'static str) {
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !o.hub.calls.lock().unwrap().iter().any(|c| c == name) {
        assert!(std::time::Instant::now() < end, "never called {name}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn times(o: &Ours, name: &str) -> usize {
    o.hub
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| *c == name)
        .count()
}

safety!(no_auto_tune_on_a_voice_frequency_or_while_transmitting, {
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "100")]).await;
    for (dial, tx) in [(14_250_000.0, false), (14_074_000.0, true)] {
        *o.hub.status.lock().unwrap() = status(dial, tx);
        o.hub.calls.lock().unwrap().clear();
        unit::rig_tune_jobs::band_changed(&o.app, "20M", "FT8");
        called(&o, "status").await;
        // the next one, which may: had the first gone on, there would be two
        *o.hub.status.lock().unwrap() = status(14_074_000.0, false);
        unit::rig_tune_jobs::band_changed(&o.app, "20M", "FT8");
        called(&o, "halt_auto").await;
        let end = std::time::Instant::now() + Duration::from_secs(40);
        while !o
            .hub
            .notes
            .lock()
            .unwrap()
            .iter()
            .any(|n| n.starts_with("Auto-tune"))
        {
            assert!(std::time::Instant::now() < end, "never pressed");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(times(&o, "halt_auto"), 1, "{dial} {tx}");
        // the one that pressed is the second: had the first, the second would have found a tune running
        let notes = o.hub.notes.lock().unwrap().clone();
        assert!(
            notes.iter().any(|n| n.starts_with("Auto-tuned")),
            "{notes:?}"
        );
        o.hub.notes.lock().unwrap().clear();
        o.side.rig.reset();
    }
});

safety!(wsjtx_is_quieted_and_stopped_before_the_radio_is_used, {
    let o = ours(&[]).await;
    let (status, text) = o
        .side
        .call("POST", "/api/rigs/1/set", Some(json!({ "freq": 14076000 })))
        .await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(times(&o, "quiet 1"), 1);
    for (path, body) in [("/api/tune", tune_body(1)), ("/api/tune/tuner", None)] {
        o.side.rig.reset();
        o.hub.calls.lock().unwrap().clear();
        let rig = o.side.rig.clone();
        let early = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = early.clone();
        *o.hub.hook.lock().unwrap() = Some((
            "halt_auto",
            Box::new(move || {
                let keyed = rig.commands().iter().any(|c| keying(c));
                seen.store(!keyed, std::sync::atomic::Ordering::SeqCst);
            }),
        ));
        let (status, text) = o.side.call("POST", path, body).await;
        assert_eq!(status, 200, "{path}: {text}");
        assert!(
            early.load(std::sync::atomic::Ordering::SeqCst),
            "{path}: WSJT-X was not halted before the radio was keyed"
        );
    }
});

// A halt that lands before the job is on the list of running ones: only the halt count stands in the way.
safety!(a_halt_while_a_job_is_being_set_up_keys_nothing, {
    for (path, body) in [("/api/tune", tune_body(1)), ("/api/tune/tuner", None)] {
        let o = ours(&[]).await;
        let app = o.app.clone();
        *o.hub.hook.lock().unwrap() = Some((
            "halt_auto",
            Box::new(move || {
                unit::halt(&app);
            }),
        ));
        o.side.call("POST", path, body).await;
        none_keyed(&o.side.rig);
    }
});

// ── the NanoVNA ─────────────────────────────────────────────────────────────────────────────────────────────────

fn live_body() -> Option<Value> {
    Some(json!({ "antenna": 1, "start": 7, "stop": 7.3, "points": 21 }))
}

async fn analyzer_profile(o: &Ours) {
    let (status, text) = o
        .side
        .call(
            "PUT",
            "/api/vna/profiles/1",
            Some(json!({ "template": "hfWire" })),
        )
        .await;
    assert_eq!(status, 200, "{text}");
}

fn open() -> Option<Value> {
    Some(json!({ "standard": "open" }))
}

safety!(the_analyzer_does_nothing_while_something_transmits, {
    let o = ours(&[]).await;
    analyzer_profile(&o).await;
    o.hub
        .on_air
        .store(true, std::sync::atomic::Ordering::SeqCst);
    refused(&o, "/api/vna/calibrate", open(), "WSJT-X is transmitting").await;
    refused(&o, "/api/vna/live", live_body(), "WSJT-X is transmitting").await;
    o.hub
        .on_air
        .store(false, std::sync::atomic::Ordering::SeqCst);
    // one of our own keying jobs
    let lease = unit::acquire(&o.app, 1, "the tuner")
        .map_err(|e| e.message())
        .unwrap();
    refused(
        &o,
        "/api/vna/calibrate",
        open(),
        "the tuner has the radio, which may be transmitting",
    )
    .await;
    refused(
        &o,
        "/api/vna/live",
        live_body(),
        "the tuner has the radio, which may be transmitting",
    )
    .await;
    assert_eq!(times(&o, "hold_tx"), 0);
    drop(lease);
});

safety!(the_analyzer_looks_again_once_transmitting_is_held, {
    for (path, body) in [
        ("/api/vna/calibrate", open()),
        ("/api/vna/live", live_body()),
    ] {
        let o = ours(&[]).await;
        analyzer_profile(&o).await;
        let app = o.app.clone();
        let kept = std::sync::Arc::new(std::sync::Mutex::new(None));
        let keep = kept.clone();
        *o.hub.hook.lock().unwrap() = Some((
            "hold_tx",
            Box::new(move || {
                *keep.lock().unwrap() = unit::acquire(&app, 1, "the tune carrier").ok();
            }),
        ));
        refused(
            &o,
            path,
            body,
            "the tune carrier has the radio, which may be transmitting",
        )
        .await;
        if path.ends_with("calibrate") {
            let job = o.side.call("GET", "/api/vna/job", None).await.1;
            assert!(job.contains(r#""job":null"#), "{job}");
        }
    }
});

safety!(the_analyzer_takes_one_job_at_a_time, {
    let o = ours(&[]).await;
    analyzer_profile(&o).await;
    // a helper that takes the job and never answers it
    let (side, client) = (o.side.base.clone(), o.side.client.clone());
    let helper = tokio::spawn(async move {
        loop {
            let _ = client
                .post(format!("{side}/api/vna/agent"))
                .header("x-w1giv", "1")
                .header("content-type", "application/json")
                .body(r#"{"present":true,"port":"COM9","host":"invented"}"#)
                .send()
                .await;
        }
    });
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !o
        .side
        .call("GET", "/api/vna/status", None)
        .await
        .1
        .contains(r#""online":true"#)
    {
        assert!(std::time::Instant::now() < end, "no helper");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, text) = o.side.call("POST", "/api/vna/calibrate", open()).await;
    assert_eq!(status, 200, "{text}");
    refused(&o, "/api/vna/calibrate", open(), "the NanoVNA is busy: ").await;
    refused(&o, "/api/vna/live", live_body(), "the NanoVNA is busy").await;
    helper.abort();
});

// Cancelled while the standard is being read: the job still ends as done.
safety!(a_calibration_cancelled_meanwhile_ends_as_done, {
    let o = ours(&[("W1GIV_VNA_POLL_MS", "200")]).await;
    analyzer_profile(&o).await;
    // the station app's side, a step at a time
    let poll_body = json!({ "present": true, "port": "COM9", "host": "invented" });
    let ask = async || -> Value {
        let text = o
            .side
            .call("POST", "/api/vna/agent", Some(poll_body.clone()))
            .await
            .1;
        serde_json::from_str::<Value>(&text).unwrap()["job"].clone()
    };
    ask().await;
    let (status, text) = o.side.call("POST", "/api/vna/calibrate", open()).await;
    assert_eq!(status, 200, "{text}");
    let mut cancelled = false;
    let end = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let v: Value =
            serde_json::from_str(&o.side.call("GET", "/api/vna/job", None).await.1).unwrap();
        if !v["job"]["finished"].is_null() {
            assert!(
                v["job"]["error"].is_null() && v["job"]["text"] == "done",
                "{v}"
            );
            break;
        }
        assert!(std::time::Instant::now() < end, "never finished: {v}");
        let job = ask().await;
        let Some(commands) = job["commands"].as_array() else {
            continue;
        };
        let mut outputs = vec![];
        for c in commands {
            let w: Vec<&str> = c["cmd"].as_str().unwrap().split(' ').collect();
            outputs.push(match w[0] {
                "version" => "version\r\n1.2.3\r\nch>".to_string(),
                "info" => "Board: NanoVNA-H4\r\nBuild [p:401, IF:12k]".to_string(),
                _ => {
                    if !cancelled {
                        let (status, text) =
                            o.side.call("POST", "/api/vna/calibrate/cancel", None).await;
                        assert_eq!(status, 200, "{text}");
                        cancelled = true;
                    }
                    let (f0, f1, n): (f64, f64, usize) = (
                        w[1].parse().unwrap(),
                        w[2].parse().unwrap(),
                        w[3].parse().unwrap(),
                    );
                    (0..n)
                        .map(|i| {
                            let f = f0 + (f1 - f0) * i as f64 / (n as f64 - 1.0).max(1.0);
                            format!("{} 0.98 0.01", f.round())
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            });
        }
        let answer = json!({ "id": job["id"], "outputs": outputs });
        o.side
            .call("POST", "/api/vna/agent/result", Some(answer))
            .await;
    }
    assert!(cancelled);
});

safety!(a_ptt_the_radio_will_not_give_keys_no_tuner, {
    let o = ours(&[]).await;
    o.side.rig.rule("t", How::Refuse(-11), 0);
    refused(&o, "/api/tune/tuner", None, "could not tell").await;
    none_keyed(&o.side.rig);
});

/// A license build with one invented licensee, the fixture stations' N0CALL, a Technician.
fn license_build() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let shard = |what: &str, body: Value| {
        let d = dir.path().join("b1").join(what);
        std::fs::create_dir_all(&d).unwrap();
        let mut z = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        std::io::Write::write_all(&mut z, body.to_string().as_bytes()).unwrap();
        std::fs::write(d.join("0.json.gz"), z.finish().unwrap()).unwrap();
    };
    shard(
        "ids",
        json!({ "N0CALL": [["call", "pl-1", "p-1", "am", "r1"]] }),
    );
    shard(
        "places",
        json!({ "pl-1": { "a": {}, "people": [{ "p": "p-1", "n": { "first": "PAT" },
            "r": [{ "s": "am", "d": { "call": "N0CALL", "cls": "T" } }] }] } }),
    );
    std::fs::write(
        dir.path().join("manifest.json"),
        r#"{"build":"b1","shards":{"ids":{"n":1},"places":{"n":1}}}"#,
    )
    .unwrap();
    dir
}

/// One way to make the license data unreadable.
type Spoil = fn(&std::path::Path);

/// With no class set the FCC data says it. Data that is there and cannot be read refuses tune, the tuner and CW, on
/// this server and on the TypeScript one, in the same words.
#[tokio::test(flavor = "multi_thread")]
async fn license_data_that_cannot_be_read_keys_nothing_on_either_server() {
    if skip() {
        return;
    }
    let spoils: [(&str, Spoil); 3] = [
        ("manifest", |d| {
            std::fs::write(d.join("manifest.json"), "{\"build\":").unwrap()
        }),
        ("ids shard", |d| {
            std::fs::remove_file(d.join("b1/ids/0.json.gz")).unwrap()
        }),
        ("places shard", |d| {
            std::fs::write(d.join("b1/places/0.json.gz"), "x").unwrap()
        }),
    ];
    for (name, spoil) in spoils {
        let lic = license_build();
        spoil(lic.path());
        let env = [
            ("W1GIV_LICENSE_CLASS", ""),
            ("W1GIV_LICENSES_DIR", lic.path().to_str().unwrap()),
        ];
        let o = cw_radio(&env).await;
        let (them, _child, _work) = theirs_with(&env).await;
        them.rig.set(|s| s.mode = "CW".into());
        for (path, body) in three() {
            let ours = o.side.call("POST", path, body.clone()).await;
            let theirs = them.call("POST", path, body).await;
            assert_ne!(ours.0, 200, "{name} {path}: {}", ours.1);
            assert_eq!(ours, theirs, "{name} {path}");
            assert!(
                ours.1.contains("cannot be read from the FCC license data"),
                "{name} {path}: {}",
                ours.1
            );
        }
        none_keyed(&o.side.rig);
        none_keyed(&them.rig);
    }
}

// What is read is kept to, and what is not there checks nothing, as before.
safety!(
    the_class_of_the_license_data_is_kept_to_and_no_data_checks_nothing,
    {
        let lic = license_build();
        let dir = lic.path().to_str().unwrap().to_string();
        let o = cw_radio(&[("W1GIV_LICENSE_CLASS", ""), ("W1GIV_LICENSES_DIR", &dir)]).await;
        all_refused(&o, "outside a Technician license").await;
        let none = format!("{dir}/nothing-here");
        let o = cw_radio(&[("W1GIV_LICENSE_CLASS", ""), ("W1GIV_LICENSES_DIR", &none)]).await;
        let send = Some(json!({ "text": "TEST" }));
        let (status, text) = o.side.call("POST", "/api/rigs/1/morse", send).await;
        assert_eq!(status, 200, "{text}");
    }
);

safety!(a_station_file_that_cannot_be_read_keys_nothing, {
    let lic = license_build();
    let work = tempfile::tempdir().unwrap();
    let file = work.path().join("stations.yaml");
    let good = std::fs::read_to_string(root().join("test/fixtures/stations.yaml")).unwrap();
    std::fs::write(&file, &good).unwrap();
    let o = cw_radio(&[
        ("W1GIV_LICENSE_CLASS", ""),
        ("W1GIV_LICENSES_DIR", lic.path().to_str().unwrap()),
        ("W1GIV_STATIONS", file.to_str().unwrap()),
    ])
    .await;
    all_refused(&o, "outside a Technician license").await;
    std::fs::write(&file, "stations: [").unwrap();
    all_refused(&o, "cannot be read from the FCC license data").await;
});
