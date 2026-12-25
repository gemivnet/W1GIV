//! What the second review found: a moved radio let go while it transmits, a late watch that ended without a word from
//! the radio, CW warned of for ever, and more. Invented data, fake rigs on 127.0.0.1 only.
#[macro_use]
#[path = "support/radio.rs"]
mod radio;
use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::json;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_server::radio::rig_client::{Keying, Link, RigClient};
use w1giv_server::radio::rig_lease::{Gate, Leases};
use w1giv_server::radio::rig_tune_jobs as jobs;
use w1giv_server::radio::{self as unit};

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
fn st(o: &Ours, k: &str) -> String {
    o.side
        .sql_text(&format!("SELECT v FROM state WHERE k = '{k}'"))
}
fn point(o: &Ours, port: u16) {
    o.side.sql(&format!(
        "UPDATE rigs_rigs SET rigctld = '127.0.0.1:{port}' WHERE id = 1"
    ));
    let _ = unit::target(&o.app, 1);
}
fn second(o: &Ours, addr: &str) {
    o.side.sql(&format!("INSERT INTO rigs_rigs (name, model, control, rigctld, active, max_power, created_at, updated_at) \
      SELECT 'B', model, control, '{addr}', 0, max_power, created_at, updated_at FROM rigs_rigs WHERE id = 1"));
}
fn notes(o: &Ours) -> Vec<String> {
    o.hub.notes.lock().unwrap().clone()
}

// the Pi got a new address while its radio is stuck on the air
safety!(a_moved_radio_is_not_let_go_while_it_says_it_transmits, {
    let o = ours(&[("W1GIV_LAST_ADDRESS_MS", "3000")]).await;
    o.side.rig.set(|s| s.stuck = true);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    let two = FakeRig::start();
    two.set(|s| (s.ptt, s.stuck) = (1, true));
    for c in ["T 0", "t", "\\stop_morse"] {
        o.side.rig.rule(c, How::Close, 0);
    }
    point(&o, two.port);
    assert!(until("unkeyed there", 30, || two.count("T 0") > 0).await);
    // well past the time the old address is tried for
    tokio::time::sleep(Duration::from_secs(6)).await;
    let n = two.count("T 0");
    assert!(until("still tried", 10, || two.count("T 0") > n).await);
    assert!(unit::unconfirmed(&o.app), "{:?}", notes(&o));
    assert_eq!(st(&o, "tune.keyed"), "1");
    assert!(o.app.radio.holder(1).is_some());
    // and once it lets go of its transmitter, the site lets go of it
    two.set(|s| (s.ptt, s.stuck) = (0, false));
    assert!(until("let go", 30, || o.app.radio.holder(1).is_none()).await);
    assert!(until("over", 5, || st(&o, "tune.keyed").is_empty()).await);
});

// the new address is another, healthy radio
safety!(another_radio_at_the_new_address_is_asked_and_not_unkeyed, {
    let o = ours(&[("W1GIV_LAST_ADDRESS_MS", "3000")]).await;
    o.side.rig.set(|s| s.stuck = true);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    for c in ["T 0", "t"] {
        o.side.rig.rule(c, How::Close, 0);
    }
    let two = FakeRig::start();
    point(&o, two.port);
    assert!(until("let go", 40, || o.app.radio.holder(1).is_none()).await);
    assert!(two.count("t") > 0, "never asked");
    assert_eq!(two.count("T 0"), 0, "unkeyed although it receives");
    assert!(notes(&o).iter().any(|n| n.contains("has stopped trying")));
});

safety!(the_late_watch_does_not_end_without_a_word_from_the_radio, {
    let o = ours(&[("W1GIV_LATE_MS", "4000")]).await;
    o.side.rig.rule("T 1", How::Late(7000), 1);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    for c in ["t", "T 0"] {
        o.side.rig.rule(c, How::Silent, 0);
    }
    // the watch is 4 s; then the rescue has the rig
    assert!(
        until("with the rescue", 60, || o.app.radio.tune.stuck() == [1]).await,
        "forgotten although the radio said nothing during the whole watch: {:?}",
        notes(&o)
    );
    assert!(until("keyed", 10, || o.side.rig.state().ptt == 1).await);
    assert!(unit::unconfirmed(&o.app));
    assert_eq!(st(&o, "tune.keyed"), "1");
    assert!(o.app.radio.holder(1).is_some());
});

safety!(a_healthy_radio_is_not_warned_of_once_it_answered_a_halt, {
    let o = ours(&[]).await;
    o.side.rig.rule("T 1", How::Silent, 1);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    let n = o.side.rig.count("T 0");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(o.side.rig.count("T 0"), n, "unkeyed although it receives");
    assert!(unit::unconfirmed(&o.app), "nobody has asked a Halt yet");
    halt(&o).await;
    assert!(until("heard", 8, || !unit::unconfirmed(&o.app)).await);
    // the watch goes on: the radio is held, and a carrier that comes late is still taken off
    assert!(o.app.radio.holder(1).is_some());
    let n = o.side.rig.count("T 0");
    o.side.rig.set(|s| (s.ptt, s.said) = (1, None));
    assert!(until("cut", 5, || o.side.rig.count("T 0") > n).await);
    assert!(until("free", 45, || o.app.radio.holder(1).is_none()).await);
    assert!(until("over", 5, || st(&o, "tune.keyed").is_empty()).await);
});

// a CW entry whose address is dead: warned of while the text may still be going out, not for ever
safety!(cw_of_a_radio_that_is_gone_ends_some_day, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    let body = Some(json!({"text":"E"}));
    assert_eq!(o.side.call("POST", "/api/rigs/1/morse", body).await.0, 200);
    let end = |o: &Ours| -> i64 {
        let list: serde_json::Value = serde_json::from_str(&st(o, "cw.keyed")).unwrap();
        list[0][3].as_i64().unwrap()
    };
    let now = unit::real_ms();
    assert!(
        end(&o) > now + 2000 && end(&o) < now + 60_000,
        "{}",
        end(&o)
    );
    for c in ["T 0", "t", "\\stop_morse"] {
        o.side.rig.rule(c, How::Close, 0);
    }
    let two = FakeRig::start();
    point(&o, two.port);
    let again = |o: &Ours| {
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
            ts_url: ts,
            app_root: root(),
        });
        app.radio.provide_hub(Arc::new(FakeHub::default()));
        app
    };
    // within the text's time: still warned of, and still listed
    let app = again(&o);
    let a = app.clone();
    tokio::task::spawn_blocking(move || unit::halt(&a).ended(Duration::from_secs(30)))
        .await
        .unwrap();
    assert!(unit::unconfirmed(&app));
    assert_ne!(st(&o, "cw.keyed"), "[]");
    // long after it (the list as a server of an hour ago left it)
    o.side.sql(
        "UPDATE state SET v = json_set(v, '$[0][3]', json_extract(v, '$[0][3]') - 3600000) \
         WHERE k = 'cw.keyed'",
    );
    let app = again(&o);
    assert!(!unit::unconfirmed(&app));
    let a = app.clone();
    let before = o.side.rig.count("\\stop_morse");
    tokio::task::spawn_blocking(move || unit::halt(&a).ended(Duration::from_secs(30)))
        .await
        .unwrap();
    assert!(
        o.side.rig.count("\\stop_morse") > before,
        "stopped once more"
    );
    assert!(!unit::unconfirmed(&app));
    assert!(until("dropped", 10, || st(&o, "cw.keyed") == "[]").await);
});

// a radio that takes nothing off the line, and a command longer than the line holds: the write itself lasts
#[test]
fn a_halt_waits_for_a_key_command_being_written() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = u32::from(l.local_addr().unwrap().port());
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let peer = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let _ = rx.recv();
        let mut b = [0u8; 10];
        let _ = s.read(&mut b);
    });
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    let (inside, entered) = std::sync::mpsc::channel();
    let w = std::thread::spawn(move || {
        let c = RigClient::new("127.0.0.1", port, Duration::from_millis(1500));
        let allowed = || {
            let _ = inside.send(());
            true
        };
        let _ = c.keyed(
            &format!("T 1{}", " ".repeat(64 << 20)),
            &Keying {
                gate: &g,
                seen: g.seen(),
                allowed: &allowed,
            },
        );
    });
    entered.recv().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let at = Instant::now();
    gate.halt();
    let took = at.elapsed();
    let _ = tx.send(());
    w.join().unwrap();
    peer.join().unwrap();
    assert!(
        took > Duration::from_millis(500),
        "a halt returned with the key command half written: {took:?}"
    );
}

safety!(a_mark_of_a_removed_rig_does_not_hide_the_next, {
    let o = ours(&[]).await;
    o.side
        .sql("INSERT OR REPLACE INTO state (k, v) VALUES ('tune.keyed', '7')");
    jobs::resume_unkeying(&o.app);
    let t = spawn(&o, "/api/tune", tune_body(2));
    wait_for(&o.side.rig, "T 1").await;
    let a = st(&o, "tune.keyed");
    let _ = t.await;
    assert_eq!(a, "1", "the TypeScript would not find rig 1");
});

safety!(one_radio_under_two_spellings, {
    let o = ours(&[]).await;
    second(&o, &format!("localhost:{}", o.side.rig.port));
    let _l = unit::acquire(&o.app, 1, "the scanner")
        .map_err(|e| e.message())
        .unwrap();
    assert!(
        unit::acquire(&o.app, 2, "the tuner").is_err(),
        "two jobs on one radio"
    );
});

safety!(the_noise_job_keeps_the_rig_until_a_halt_s_unkey_is_over, {
    let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
    let v = json!({ "rig": 1, "before": { "freq": 14074000, "mode": "USB", "passband": 2400, "tuner": "1" }, "last": 14074000 });
    o.side.sql(&format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('noise.restore', '{v}')"
    ));
    let app = o.app.clone();
    let j = tokio::task::spawn_blocking(move || {
        let _ = unit::rig_noise::restore_leftover(&app);
    });
    wait_for(&o.side.rig, "U TUNER 1").await;
    let own = o
        .side
        .rig
        .log()
        .iter()
        .find(|s| s.cmd == "U TUNER 1")
        .unwrap()
        .conn;
    // the Halt's own connections are slow: its unkey outlasts the job's readings
    o.side.rig.rule("T 0", How::Others(1300), 0);
    halt(&o).await;
    until("free", 40, || o.app.radio.holder(1).is_none()).await;
    let at = Instant::now();
    let _ = j.await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let late: Vec<_> = o
        .side
        .rig
        .log()
        .into_iter()
        .filter(|s| s.conn != own && s.at > at)
        .map(|s| (s.cmd, s.at - at))
        .collect();
    assert!(
        !late.iter().any(|c| c.0.starts_with("T ")),
        "an unkey after the rig was let go: {late:?}"
    );
});

/// A log that takes no write of the named rows.
fn refuse_writes(o: &Ours, like: &str) {
    o.side.sql(&format!(
        "CREATE TRIGGER refused BEFORE INSERT ON state WHEN NEW.k LIKE '{like}' \
         BEGIN SELECT RAISE(ABORT, 'refused'); END"
    ));
}

safety!(a_tuner_that_cannot_be_remembered_is_not_started, {
    let o = ours(&[]).await;
    refuse_writes(&o, "tune.keyed%");
    let (status, text) = o.side.call("POST", "/api/tune/tuner", None).await;
    assert_ne!(status, 200, "{text}");
    assert!(text.contains("could not be written"), "{text}");
    let keyed = |c: &String| c.starts_with("U TUNER") || c.starts_with("G TUNE") || c == "T 1";
    assert!(!o.side.rig.commands().iter().any(keyed));
});

safety!(cw_that_cannot_be_remembered_is_not_sent, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    refuse_writes(&o, "cw.keyed");
    let body = Some(json!({"text":"TEST"}));
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", body).await;
    assert_ne!(status, 200, "{text}");
    assert!(text.contains("could not be written"), "{text}");
    assert!(!o.side.rig.commands().iter().any(|c| c.starts_with("b ")));
});

safety!(
    a_cw_stop_leaves_the_list_in_the_log_and_a_refused_one_is_warned_of,
    {
        let o = ours(&[]).await;
        o.side.rig.set(|s| s.mode = "CW".into());
        let body = Some(json!({"text":"TEST"}));
        assert_eq!(
            o.side
                .call("POST", "/api/rigs/1/morse", body.clone())
                .await
                .0,
            200
        );
        let stop = |o: &Ours| {
            let a = o.app.clone();
            tokio::task::spawn_blocking(move || unit::rig_set::stop_morse(&a, 1).is_ok())
        };
        assert!(stop(&o).await.unwrap());
        assert!(until("list", 5, || st(&o, "cw.keyed") == "[]").await);
        assert!(!unit::unconfirmed(&o.app));
        assert_eq!(o.side.call("POST", "/api/rigs/1/morse", body).await.0, 200);
        o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
        assert!(!stop(&o).await.unwrap());
        assert!(unit::unconfirmed(&o.app));
    }
);

safety!(every_keyed_rig_is_in_the_log, {
    let o = ours(&[]).await;
    second(&o, "127.0.0.1:1");
    jobs::keying(&o.app, 1).map_err(|e| e.message()).unwrap();
    jobs::keying(&o.app, 2).map_err(|e| e.message()).unwrap();
    assert_eq!(st(&o, "tune.keyed"), "1");
    assert_eq!(st(&o, "tune.keyed.more"), "2");
});

safety!(a_rescue_is_in_the_log, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| (s.ptt, s.stuck) = (1, true));
    let a = o.app.clone();
    tokio::task::spawn_blocking(move || jobs::rescue(&a, 1, None))
        .await
        .unwrap();
    assert_eq!(st(&o, "tune.keyed"), "1");
});

// what holds while a key command with no answer is watched for
safety!(
    a_late_watch_holds_the_rig_and_its_mark_and_answers_a_halt,
    {
        let o = ours(&[]).await;
        o.side.rig.rule("T 1", How::Silent, 1);
        let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
        assert_eq!(
            o.app.radio.holder(1).as_deref(),
            Some("switching a tune carrier off")
        );
        assert!(unit::unconfirmed(&o.app));
        // somebody else's note on the rig coming and going does not take the watch's
        jobs::keying(&o.app, 1).map_err(|e| e.message()).unwrap();
        jobs::keying_over(&o.app, 1);
        assert_eq!(st(&o, "tune.keyed"), "1");
        let n = o.side.rig.count("T 0");
        halt(&o).await;
        assert!(until("unkeyed by the halt", 5, || o.side.rig.count("T 0") > n).await);
    }
);

safety!(a_late_carrier_that_will_not_go_is_handed_to_the_rescue, {
    let o = ours(&[("W1GIV_LATE_MS", "3000")]).await;
    o.side.rig.rule("T 1", How::Silent, 1);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    o.side
        .rig
        .set(|s| (s.ptt, s.said, s.stuck) = (1, None, true));
    assert!(until("with the rescue", 30, || o.app.radio.tune.stuck() == [1]).await);
    assert!(unit::unconfirmed(&o.app));
    assert_eq!(st(&o, "tune.keyed"), "1");
});

// a key command with no answer, on a radio that then would not unkey: the rescue gets it off, and the watch follows
safety!(after_a_rescue_the_late_command_is_still_watched_for, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| (s.ptt, s.stuck) = (1, true));
    o.side.rig.rule("t", How::Slow(0), 0);
    o.side.rig.rule("T 1", How::Silent, 1);
    o.side.rig.set(|s| (s.ptt, s.stuck) = (0, false));
    o.side.rig.rule("T 0", How::Refuse(-5), 4);
    o.side.rig.set(|s| s.keys_on = Some("T 1"));
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert!(until("rescued", 30, || o.app.radio.tune.stuck().is_empty()).await);
    assert!(o.app.radio.holder(1).is_some(), "not watched");
    let n = o.side.rig.count("T 0");
    o.side.rig.set(|s| (s.ptt, s.said) = (1, None));
    assert!(until("cut", 5, || o.side.rig.count("T 0") > n).await);
});

// Halt unkeys a moved rig at both addresses at once: a dead old one delays nothing
safety!(a_dead_old_address_does_not_delay_the_halt_at_the_new_one, {
    let o = ours(&[("RIGS_TIMEOUT_MS", "6000")]).await;
    let t = spawn(&o, "/api/tune", tune_body(5));
    wait_for(&o.side.rig, "T 1").await;
    let two = FakeRig::start();
    point(&o, two.port);
    o.side.rig.rule("T 0", How::Silent, 0);
    let at = Instant::now();
    halt(&o).await;
    assert!(until("unkeyed", 20, || two.count("T 0") > 0).await);
    assert!(at.elapsed() < Duration::from_secs(3), "{:?}", at.elapsed());
    o.side.rig.set(|s| (s.ptt, s.stuck) = (0, false));
    t.abort();
});

safety!(a_halt_does_not_wait_for_the_hub, {
    let o = ours(&[]).await;
    let (let_go, wait) = std::sync::mpsc::channel::<()>();
    *o.hub.hook.lock().unwrap() = Some((
        "calls",
        Box::new(move || {
            let _ = wait.recv_timeout(Duration::from_secs(20));
        }),
    ));
    let a = o.app.clone();
    let at = Instant::now();
    let h = tokio::task::spawn_blocking(move || {
        let h = unit::halt(&a);
        (at.elapsed(), h)
    })
    .await
    .unwrap();
    let_go.send(()).unwrap();
    assert!(h.0 < Duration::from_secs(5), "{:?}", h.0);
});

#[test]
fn a_dial_job_that_hands_its_rig_on_is_noted_as_having_let_go() {
    let leases = Leases::default();
    let now = Arc::new(|| 42i64);
    let l = leases.acquire(1, None, "the noise scan", now).unwrap();
    assert_eq!(leases.freed_at(1), None);
    l.rename("switching a tune carrier off");
    assert_eq!(leases.freed_at(1), Some(42));
}

// the noise scan's rig goes to the rescue with no moment in which another job could take it
safety!(a_scan_that_ends_stuck_never_leaves_its_rig_free, {
    let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
    let v = json!({ "rig": 1, "before": { "freq": 14074000, "mode": "USB", "passband": 2400, "tuner": "1" }, "last": 14074000 });
    o.side.sql(&format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('noise.restore', '{v}')"
    ));
    // the tuner keys the radio and it stays keyed
    o.side
        .rig
        .set(|s| (s.keys_on, s.stuck) = (Some("U TUNER 1"), true));
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let taken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = o.app.clone();
    let j = tokio::task::spawn_blocking(move || {
        let _ = unit::rig_noise::restore_leftover(&app);
    });
    wait_for(&o.side.rig, "U TUNER 1").await;
    let thieves: Vec<_> = (0..8)
        .map(|_| {
            let (app, done, taken) = (o.app.clone(), done.clone(), taken.clone());
            std::thread::spawn(move || {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    if unit::acquire(&app, 1, "a thief").is_ok() {
                        taken.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            })
        })
        .collect();
    let stuck = until("stuck", 40, || o.app.radio.tune.stuck() == [1]).await;
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    for t in thieves {
        t.join().unwrap();
    }
    let _ = j.await;
    assert!(stuck);
    assert_eq!(taken.load(std::sync::atomic::Ordering::SeqCst), 0);
});
