//! What a second review found: each of these failed before its fix. This server alone (and the TypeScript once, for
//! comparison), against fake rigctlds on 127.0.0.1.
#[macro_use]
#[path = "support/radio.rs"]
mod radio;
use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::json;
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_server::radio as unit;

async fn until(what: &str, secs: u64, f: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        if Instant::now() > end {
            eprintln!("not {what} in {secs} s");
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}
fn marker(o: &Ours) -> String {
    o.side
        .sql_text("SELECT v FROM state WHERE k = 'tune.keyed'")
}
fn second(o: &Ours, port: u16, active: bool) {
    o.side.sql(&format!("UPDATE rigs_rigs SET active = {}; INSERT INTO rigs_rigs (name, model, control, rigctld, active, max_power, created_at, updated_at) \
      SELECT 'B', model, control, '127.0.0.1:{port}', {}, max_power, created_at, updated_at FROM rigs_rigs WHERE id = 1", !active as u8, active as u8));
}
/// The helper is there and takes the scan, and does not answer it.
async fn helper(o: &Ours) {
    let b = o.side.base.clone();
    std::thread::spawn(move || {
        post(
            &b,
            "/api/vna/agent",
            &json!({"present": true, "port": "COM9", "host": "invented"}).to_string(),
        )
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
}
fn post(base: &str, path: &str, body: &str) {
    let mut s = std::net::TcpStream::connect(base.trim_start_matches("http://")).unwrap();
    write!(s, "POST {path} HTTP/1.1\r\nhost: {}\r\nx-w1giv: 1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", base.trim_start_matches("http://"), body.len()).unwrap();
    let mut t = String::new();
    let _ = s.read_to_string(&mut t);
    eprintln!("{path}: {}", t.lines().last().unwrap_or(""));
}

safety!(a_vna_that_holds_between_the_look_and_the_lease, {
    for path in ["/api/tune", "/api/tune/tuner"] {
        let o = ours(&[]).await;
        helper(&o).await;
        let (base, hub) = (o.side.base.clone(), o.hub.clone());
        *o.hub.hook.lock().unwrap() = Some((
            "held_reason",
            Box::new(move || {
                std::thread::spawn(move || {
                    post(
                        &base,
                        "/api/vna/live",
                        &json!({"antenna":1,"start":14,"stop":14.3,"points":21}).to_string(),
                    )
                });
                let end = Instant::now() + Duration::from_secs(5);
                while !hub.calls.lock().unwrap().iter().any(|c| c == "hold_tx") {
                    assert!(Instant::now() < end, "no hold");
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(50));
            }),
        ));
        let asked = spawn(&o, path, tune_body(2));
        until("keyed", 6, || {
            o.side
                .rig
                .commands()
                .iter()
                .any(|c| c == "T 1" || c == "G TUNE")
        })
        .await;
        let live = o
            .side
            .call("GET", "/api/vna/status", None)
            .await
            .1
            .contains("\"live\":true");
        let keyed = o
            .side
            .rig
            .commands()
            .iter()
            .any(|c| c == "T 1" || c == "G TUNE");
        eprintln!(
            "{path}: keyed {keyed} while the analyzer is at work {live}; held {:?}",
            o.hub.held.lock().unwrap()
        );
        let r = asked.await.unwrap();
        eprintln!("{r:?}");
        assert!(!(keyed && live), "{path}: keyed into the analyzer");
    }
});

safety!(cw_that_passed_the_hold_check, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    helper(&o).await;
    let (base, hub) = (o.side.base.clone(), o.hub.clone());
    *o.hub.hook.lock().unwrap() = Some((
        "held_reason",
        Box::new(move || {
            std::thread::spawn(move || {
                post(
                    &base,
                    "/api/vna/live",
                    &json!({"antenna":1,"start":14,"stop":14.3,"points":21}).to_string(),
                )
            });
            let end = Instant::now() + Duration::from_secs(5);
            while !hub.calls.lock().unwrap().iter().any(|c| c == "hold_tx") {
                assert!(Instant::now() < end, "no hold");
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(50));
        }),
    ));
    let r = o
        .side
        .call("POST", "/api/rigs/1/morse", Some(json!({"text":"TEST"})))
        .await;
    let live = o
        .side
        .call("GET", "/api/vna/status", None)
        .await
        .1
        .contains("\"live\":true");
    eprintln!("{r:?} live {live}");
    assert!(
        !(o.side.rig.count("b TEST") > 0 && live),
        "CW into the analyzer"
    );
});

safety!(
    halt_reaches_the_live_radio_at_once_with_a_dead_old_address,
    {
        let o = ours(&[]).await;
        o.side.rig.set(|s| s.mode = "CW".into());
        let cw = || Some(json!({"text":"TEST"}));
        assert_eq!(o.side.call("POST", "/api/rigs/1/morse", cw()).await.0, 200);
        let two = FakeRig::start();
        two.set(|s| s.mode = "CW".into());
        o.side.sql(&format!(
            "UPDATE rigs_rigs SET rigctld = '127.0.0.1:{}'",
            two.port
        ));
        assert_eq!(o.side.call("POST", "/api/rigs/1/morse", cw()).await.0, 200);
        assert_eq!(two.count("b TEST"), 1);
        o.side.rig.rule("\\stop_morse", How::Silent, 0);
        o.side.rig.rule("T", How::Silent, 0);
        let at = Instant::now();
        halt(&o).await;
        two.until_sent("\\stop_morse");
        let took = at.elapsed();
        eprintln!("stop reached the live radio after {took:?}");
        assert!(took < Duration::from_secs(1), "{took:?}");
    }
);

safety!(stop_on_both_servers_with_a_dead_old_address, {
    async fn go(s: &Side, name: &str) -> Duration {
        s.rig.set(|s| s.mode = "CW".into());
        let cw = || Some(json!({"text":"TEST"}));
        let r = s.call("POST", "/api/rigs/1/morse", cw()).await;
        assert_eq!(r.0, 200, "{name} {}", r.1);
        let two = FakeRig::start();
        two.set(|s| s.mode = "CW".into());
        s.sql(&format!(
            "UPDATE rigs_rigs SET rigctld = '127.0.0.1:{}'",
            two.port
        ));
        let r = s.call("POST", "/api/rigs/1/morse", cw()).await;
        assert_eq!(r.0, 200, "{name} {}", r.1);
        s.rig.rule("\\stop_morse", How::Silent, 0);
        s.rig.rule("T", How::Silent, 0);
        let at = Instant::now();
        let (r, t) = tokio::join!(
            s.call("POST", "/api/rigs/1/morse", Some(json!({"stop":true}))),
            async {
                wait_for(&two, "\\stop_morse").await;
                at.elapsed()
            }
        );
        eprintln!(
            "{name}: the live radio got the stop after {t:?}; answer {r:?} after {:?}",
            at.elapsed()
        );
        t
    }
    let (a, _c, _w) = theirs().await;
    a.sql(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('operator.ack', '2026-12-01T00:00:00.000Z')",
    );
    let ts = go(&a, "typescript").await;
    let o = ours(&[]).await;
    let rust = go(&o.side, "rust").await;
    assert!(rust < ts + Duration::from_secs(1));
});

safety!(two_rigs_are_both_remembered, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    assert_eq!(o.side.call("POST", "/api/tune", tune_body(1)).await.0, 200);
    let two = FakeRig::start();
    second(&o, two.port, true);
    let t = spawn(&o, "/api/tune", tune_body(3));
    two.until_sent("T 1");
    let m = marker(&o);
    eprintln!(
        "stuck {:?}, on the air: rig 2, mark {m:?}",
        o.app.radio.tune.stuck()
    );
    let _ = t.await;
    assert!(m.contains('1'), "rig 1 is forgotten: {m}");
});

safety!(a_stuck_carrier_is_unkeyed_where_it_was_started, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    assert_eq!(o.side.call("POST", "/api/tune", tune_body(1)).await.0, 200);
    let two = FakeRig::start();
    let r = o
        .side
        .call(
            "PUT",
            "/api/rigs/1",
            Some(json!({"rigctld": format!("127.0.0.1:{}", two.port)})),
        )
        .await;
    eprintln!("{} {}", r.0, &r.1[..r.1.len().min(120)]);
    if r.0 != 200 {
        o.side.sql(&format!(
            "UPDATE rigs_rigs SET rigctld = '127.0.0.1:{}'",
            two.port
        ));
    }
    until("let go", 20, || !unit::unconfirmed(&o.app)).await;
    let n = o.side.rig.count("T 0");
    tokio::time::sleep(Duration::from_secs(4)).await;
    eprintln!(
        "old radio ptt {} T 0s in 4 s: {}; mark {:?}; notes {:?}",
        o.side.rig.state().ptt,
        o.side.rig.count("T 0") - n,
        marker(&o),
        o.hub.notes.lock().unwrap()
    );
    assert!(
        unit::unconfirmed(&o.app),
        "given up with the old radio still keyed"
    );
});

safety!(nothing_is_keyed_when_the_mark_cannot_be_saved, {
    let o = ours(&[]).await;
    let busy = rusqlite::Connection::open(&o.side.db).unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();
    let t = spawn(&o, "/api/tune", tune_body(3));
    until("keyed", 20, || o.side.rig.count("T 1") > 0).await;
    eprintln!("keyed {} mark {:?}", o.side.rig.count("T 1"), marker(&o));
    let bad = o.side.rig.count("T 1") > 0 && marker(&o).is_empty();
    busy.execute_batch("ROLLBACK").unwrap();
    let _ = t.await;
    assert!(!bad, "keyed with nothing remembered");
});

safety!(
    cw_on_one_radio_gets_its_last_resort_while_another_is_stuck,
    {
        let o = ours(&[]).await;
        let two = FakeRig::start();
        two.set(|s| s.mode = "CW".into());
        second(&o, two.port, false);
        assert_eq!(
            o.side
                .call("POST", "/api/rigs/2/morse", Some(json!({"text":"TEST"})))
                .await
                .0,
            200
        );
        o.side.rig.set(|s| s.stuck = true);
        let r = o.side.call("POST", "/api/tune", tune_body(1)).await;
        assert_eq!(r.0, 200, "{}", r.1);
        two.rule("\\stop_morse", How::Refuse(-5), 0);
        let r = o
            .side
            .call("POST", "/api/rigs/2/morse", Some(json!({"stop":true})))
            .await;
        eprintln!("{r:?} {:?}", two.commands());
        assert_eq!(two.count("T 0"), 1);
    }
);

safety!(halt_does_not_wait_for_the_hub, {
    let o = ours(&[]).await;
    let t = spawn(&o, "/api/tune", tune_body(8));
    wait_for(&o.side.rig, "l SWR").await;
    *o.hub.hook.lock().unwrap() = Some((
        "calls",
        Box::new(|| std::thread::sleep(Duration::from_secs(4))),
    ));
    let at = Instant::now();
    let app = o.app.clone();
    std::thread::spawn(move || {
        unit::halt(&app);
    });
    wait_for(&o.side.rig, "T 0").await;
    let took = at.elapsed();
    eprintln!("first unkey {took:?} after Halt");
    let _ = t.await;
    assert!(took < Duration::from_secs(1), "{took:?}");
});

// D: rig 1's rescue ends (and clears the mark) while a tune on rig 2 starts, with the log busy for a moment
safety!(a_rescue_that_ends_does_not_clear_a_new_job_s_mark, {
    let mut lost = 0;
    for _ in 0..6 {
        let o = ours(&[]).await;
        o.side.rig.set(|s| s.stuck = true);
        assert_eq!(o.side.call("POST", "/api/tune", tune_body(1)).await.0, 200);
        let two = FakeRig::start();
        second(&o, two.port, true);
        let busy = rusqlite::Connection::open(&o.side.db).unwrap();
        busy.execute_batch("BEGIN IMMEDIATE").unwrap();
        o.side
            .rig
            .set(|s| (s.stuck, s.ptt, s.said) = (false, 0, None));
        until("rescued", 20, || o.app.radio.tune.stuck().is_empty()).await;
        let t = spawn(&o, "/api/tune", tune_body(3));
        tokio::time::sleep(Duration::from_millis(900)).await;
        busy.execute_batch("ROLLBACK").unwrap();
        two.until_sent("T 1");
        tokio::time::sleep(Duration::from_millis(600)).await;
        let m = marker(&o);
        eprintln!("rig 2 on the air, mark {m:?}");
        lost += u32::from(m != "2");
        let _ = t.await;
    }
    assert_eq!(lost, 0, "the mark of a carrier on the air was cleared");
});

// ── the hold as the real hub answers it: a job's own lease is one of the things that holds ───────────────────────

safety!(another_job_with_the_radio_holds_cw_by_name, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    let _lease = unit::acquire(&o.app, 1, "the scanner")
        .map_err(|e| e.message())
        .unwrap();
    let r = o
        .side
        .call("POST", "/api/rigs/1/morse", Some(json!({"text":"TEST"})))
        .await;
    assert!(
        r.1.contains("transmitting is held: the scanner is using the radio"),
        "{r:?}"
    );
    none_keyed(&o.side.rig);
});

safety!(a_job_is_not_held_by_its_own_lease, {
    let o = ours(&[]).await;
    let r = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    assert_eq!(o.side.rig.count("T 1"), 1);
    let r = o.side.call("POST", "/api/tune/tuner", None).await;
    assert_eq!(r.0, 200, "{}", r.1);
    assert_eq!(o.side.rig.count("G TUNE"), 1);
    o.side.rig.set(|s| s.mode = "CW".into());
    let r = o
        .side
        .call("POST", "/api/rigs/1/morse", Some(json!({"text":"TEST"})))
        .await;
    assert_eq!(r.0, 200, "{}", r.1);
    assert_eq!(o.side.rig.count("b TEST"), 1);
});

safety!(a_hold_that_arrives_with_the_lease_taken_is_refused, {
    for path in ["/api/tune", "/api/tune/tuner"] {
        let o = ours(&[]).await;
        let hub = o.hub.clone();
        // runs after the first look has been answered
        *o.hub.hook.lock().unwrap() = Some((
            "held_reason",
            Box::new(move || *hub.held.lock().unwrap() = Some("an invented hold".into())),
        ));
        let r = o.side.call("POST", path, tune_body(1)).await;
        assert!(
            r.1.contains("transmitting is held: an invented hold"),
            "{path}: {r:?}"
        );
        none_keyed(&o.side.rig);
        assert!(o.app.radio.holder(1).is_none(), "{path}: the lease stayed");
    }
});

safety!(a_late_key_command_is_caught, {
    let o = ours(&[]).await;
    o.side.rig.rule("T 1", How::Late(6000), 1);
    let r = o.side.call("POST", "/api/tune", tune_body(1)).await;
    eprintln!("{r:?}");
    until("keyed", 10, || o.side.rig.state().ptt == 1).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    eprintln!(
        "8 s later ptt {} unconfirmed {} mark {:?}",
        o.side.rig.state().ptt,
        unit::unconfirmed(&o.app),
        marker(&o)
    );
    assert_eq!(o.side.rig.state().ptt, 0);
});

safety!(halt_after_a_restart_stops_cw_of_the_last_run, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    assert_eq!(
        o.side
            .call(
                "POST",
                "/api/rigs/1/morse",
                Some(json!({"text":"TEST TEST TEST TEST"}))
            )
            .await
            .0,
        200
    );
    let mut env = env_for(o._work.path());
    let ts = format!("http://127.0.0.1:{}", behind());
    for (k, v) in [
        ("W1GIV_RUST_OWNS", "radio"),
        ("W1GIV_INTERNAL_TOKEN", TOKEN),
        ("W1GIV_TS_URL", &ts),
    ] {
        env.insert(k.into(), v.into());
    }
    let app = w1giv_server::state::AppState::new(&w1giv_server::Options {
        env,
        ts_url: ts.clone(),
        app_root: root(),
    });
    app.radio.provide_hub(Arc::new(FakeHub::default()));
    let (_, task) = w1giv_server::serve_state(app.clone(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let a = app.clone();
    tokio::task::spawn_blocking(move || unit::halt(&a).wait(Duration::from_secs(10)))
        .await
        .unwrap();
    task.abort();
    assert!(
        o.side.rig.count("\\stop_morse") > 0,
        "Halt sent the radio nothing"
    );
});

safety!(the_noise_scan_remembers_before_it_switches_the_tuner_on, {
    let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
    let v = json!({ "rig": 1, "before": { "freq": 14074000, "mode": "USB", "passband": 2400, "tuner": "1" }, "last": 14074000 });
    o.side.sql(&format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('noise.restore', '{v}')"
    ));
    o.side
        .rig
        .set(|s| (s.stuck, s.keys_on) = (true, Some("U TUNER 1")));
    let app = o.app.clone();
    let j = tokio::task::spawn_blocking(move || {
        let _ = unit::rig_noise::restore_leftover(&app);
    });
    wait_for(&o.side.rig, "U TUNER 1").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (m, u) = (marker(&o), unit::unconfirmed(&o.app));
    eprintln!("ptt {} mark {m:?} unconfirmed {u}", o.side.rig.state().ptt);
    let n = o.side.rig.count("T 0");
    halt(&o).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    eprintln!("T 0 by Halt within 100 ms: {}", o.side.rig.count("T 0") - n);
    let _ = j.await;
    o.side
        .rig
        .set(|s| (s.stuck, s.ptt, s.said, s.keys_on) = (false, 0, None, None));
    assert_eq!(m, "1");
});

safety!(the_tuner_ends_after_20_s, {
    let o = ours(&[]).await;
    for c in ["t", "l"] {
        o.side.rig.rule(c, How::Slow(1200), 0);
    }
    // a tuner that keys the radio and never lets go
    o.side.rig.set(|s| s.keys_on = Some("G TUNE"));
    let t = spawn(&o, "/api/tune/tuner", None);
    o.side.rig.until_sent("G TUNE");
    let at = Instant::now();
    let ended = until("switched off", 60, || o.side.rig.count("U TUNER 0") > 0).await;
    let took = at.elapsed();
    halt(&o).await;
    let _ = t.await;
    assert!(ended && took < Duration::from_secs(35), "{took:?}");
});
