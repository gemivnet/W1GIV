//! Halt, unkeying, CW's stop, the remembered carrier, and never retuning a keyed radio: on this server alone, against a
//! fake rigctld on 127.0.0.1.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use w1giv_server::radio::rig_client::{Keying, Link, RigClient, RigErr, SharedPtt};
use w1giv_server::radio::rig_lease::Gate;
use w1giv_server::radio::rig_tune::{Ctl, TuneAsk, Tuned, run_tune};
use w1giv_server::radio::rig_vfo::{says_receiving, unkey_confirmed, wait_receiving};
use w1giv_server::radio::{self as unit};

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < end, "never {what}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn noted(o: &Ours, text: &str) -> bool {
    o.hub.notes.lock().unwrap().iter().any(|n| n.contains(text))
}

fn marker(o: &Ours) -> String {
    o.side
        .sql_text("SELECT v FROM state WHERE k = 'tune.keyed'")
}

fn client(rig: &FakeRig) -> RigClient {
    RigClient::new("127.0.0.1", u32::from(rig.port), Duration::from_secs(1))
}

/// Everything sent from `from` on that moves the dial or changes what is set.
fn retunes(rig: &FakeRig, from: usize) -> Vec<String> {
    rig.commands()[from..]
        .iter()
        .filter(|c| {
            ["F ", "M ", "I ", "X ", "S ", "E ", "V "]
                .iter()
                .any(|p| c.starts_with(p))
        })
        .cloned()
        .collect()
}

fn cw() -> Option<Value> {
    Some(json!({ "text": "TEST" }))
}

fn stop() -> Option<Value> {
    Some(json!({ "stop": true }))
}

async fn cw_radio() -> Ours {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    o
}

async fn send(o: &Ours) {
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", cw()).await;
    assert_eq!(status, 200, "{text}");
}

// ── what a late answer can fake ─────────────────────────────────────────────────────────────────────────────────

// A `T 0` that got no answer is carried out later and puts "0" into Hamlib's memory, on a radio that ignores it.
safety!(a_late_unkey_is_never_taken_for_the_radio_s_word, {
    let runs: Vec<_> = [0u64, 1600, 1900, 2050, 2300]
        .into_iter()
        .map(|late| {
            std::thread::spawn(move || {
                let rig = FakeRig::start();
                rig.set(|s| (s.ptt, s.stuck) = (1, true));
                rig.rule("T 0", How::Late(late), 1);
                let c = client(&rig);
                assert!(!unkey_confirmed(&c), "{late} ms: {:?}", rig.commands());
                assert!(!says_receiving(&c), "{late} ms");
                assert!(
                    !wait_receiving(&c, Duration::from_secs(3), Duration::from_millis(50)),
                    "{late} ms"
                );
                // still counted, until the radio itself has been heard often enough
                assert_eq!(c.ptt_sets().lock().unwrap().unanswered(), 1);
                rig.set(|s| (s.ptt, s.stuck, s.said) = (0, false, None));
                assert!(says_receiving(&c), "{late} ms");
                assert_eq!(c.ptt_sets().lock().unwrap().unanswered(), 0);
            })
        })
        .collect();
    for r in runs {
        r.join().unwrap();
    }
});

safety!(a_refused_unkey_is_an_answer_and_counts_for_nothing, {
    let rig = FakeRig::start();
    rig.rule("T 0", How::Refuse(-9), 0);
    let c = client(&rig);
    let _ = c.command("T 0");
    assert_eq!(c.ptt_sets().lock().unwrap().unanswered(), 0);
});

safety!(a_press_of_tune_counts_as_keying, {
    let rig = FakeRig::start();
    let c = client(&rig);
    c.command("G TUNE").unwrap();
    let sets = c.ptt_sets();
    let s = sets.lock().unwrap();
    assert_eq!(s.count(), 1);
    assert!(s.wait(unit::rig_vfo::PTT_FRESH) > Duration::ZERO);
});

// ── halt and unkey ──────────────────────────────────────────────────────────────────────────────────────────────

/// A link that does something at the key command.
struct AtKey {
    c: RigClient,
    before: Box<dyn Fn() + Send + Sync>,
    after: Box<dyn Fn() + Send + Sync>,
}

impl Link for AtKey {
    fn command(&self, cmd: &str) -> Result<w1giv_core::radio::Reply, RigErr> {
        self.c.command(cmd)
    }
    fn ptt_sets(&self) -> SharedPtt {
        self.c.ptt_sets()
    }
    fn keyed(&self, cmd: &str, key: &Keying<'_>) -> Result<w1giv_core::radio::Reply, RigErr> {
        (self.before)();
        let r = self.c.keyed(cmd, key);
        (self.after)();
        r
    }
}

fn ask() -> TuneAsk<'static> {
    TuneAsk {
        freqs: None,
        mode: "RTTY",
        level: 0.1,
        seconds: 1.0,
        watts: 10.0,
        class: None,
        gain: 0.0,
    }
}

safety!(a_job_stopped_at_the_key_command_does_not_key, {
    let rig = FakeRig::start();
    let stopped = Arc::new(AtomicBool::new(false));
    let set = stopped.clone();
    let link = AtKey {
        c: client(&rig),
        before: Box::new(move || set.store(true, Ordering::SeqCst)),
        after: Box::new(|| {}),
    };
    let gate = Gate::default();
    let ctl = Ctl {
        gate: &gate,
        seen: gate.seen(),
        stopped: &stopped,
    };
    let mut out = Tuned::default();
    let said = run_tune(&link, &ask(), &ctl, &mut out).map_err(|e| e.message());
    assert_eq!(
        said,
        Err("transmitting was stopped before the radio keyed".into())
    );
    none_keyed(&rig);
});

// The carrier is on and the job dies before it has heard back: it was counted as on before it was keyed.
safety!(a_job_that_dies_at_the_key_command_unkeys, {
    for deaf in [false, true] {
        let rig = FakeRig::start();
        rig.set(|s| s.stuck = deaf);
        let link = AtKey {
            c: client(&rig),
            before: Box::new(|| {}),
            after: Box::new(|| panic!("invented failure")),
        };
        let gate = Gate::default();
        let stopped = AtomicBool::new(false);
        let ctl = Ctl {
            gate: &gate,
            seen: gate.seen(),
            stopped: &stopped,
        };
        let mut out = Tuned::default();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_tune(&link, &ask(), &ctl, &mut out).map_err(|e| e.message())
        }));
        assert!(ran.is_err());
        let sent = rig.commands();
        assert!(
            after(&sent, first(&sent, "T 1"), "T 0").is_some(),
            "{sent:?}"
        );
        // and an unkey that was not confirmed is told to whoever holds the lease
        assert_eq!(out.stuck(), deaf);
    }
});

// The job hangs on an answer: the watchdog takes the carrier off without it.
safety!(the_watchdog_unkeys_a_job_that_hangs, {
    let o = ours(&[("RIGS_TIMEOUT_MS", "20000")]).await;
    o.side.rig.rule("l SWR", How::Slow(14_000), 1);
    let tuning = spawn(&o, "/api/tune", tune_body(1));
    wait_for(&o.side.rig, "T 0").await;
    let log = o.side.rig.log();
    let at = |cmd: &str| log.iter().find(|s| s.cmd == cmd).unwrap().clone();
    // the job's own unkey comes on its own connection, and only once the slow answer is in
    assert!(at("T 0").at - at("l SWR").at < Duration::from_secs(13));
    assert_ne!(at("T 0").conn, at("T 1").conn);
    let _ = tuning.await;
    assert_eq!(o.side.rig.state().ptt, 0);
});

safety!(halt_does_not_hold_its_caller, {
    let o = ours(&[]).await;
    o.side.rig.rule("l SWR", How::Slow(1400), 1);
    let tuning = spawn(&o, "/api/tune", tune_body(5));
    wait_for(&o.side.rig, "l SWR").await;
    let halting = unit::halt(&o.app);
    assert!(!halting.wait(Duration::ZERO), "halt waited for its unkeys");
    assert!(halting.wait(Duration::from_secs(30)));
    let _ = tuning.await;
});

safety!(three_lost_ptt_answers_end_a_tuner_tune, {
    let o = ours(&[]).await;
    let pressing = spawn(&o, "/api/tune/tuner", None);
    wait_for(&o.side.rig, "G TUNE").await;
    o.side.rig.rule("t", How::Refuse(-5), 3);
    let (status, text) = pressing.await.unwrap();
    assert_eq!(status, 200, "{text}");
    assert!(text.contains("could not be read during the tune"), "{text}");
    let sent = o.side.rig.commands();
    assert!(
        after(&sent, first(&sent, "G TUNE"), "U TUNER 0").is_some(),
        "{sent:?}"
    );
});

// `T 1` is refused while something else has keyed the radio: the job's `T 0` must not be taken for the radio's word.
safety!(an_unkey_after_nothing_was_keyed_is_not_believed_at_once, {
    let o = ours(&[]).await;
    o.side
        .rig
        .set(|s| (s.stuck, s.keys_on) = (true, Some("T 1")));
    o.side.rig.rule("T 1", How::Refuse(-9), 0);
    let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert!(status != 200, "{text}");
    let sent = o.side.rig.commands();
    let from = first(&sent, "T 1");
    let moved = retunes(&o.side.rig, from);
    assert!(moved.is_empty(), "retuned a keyed radio: {moved:?}");
});

// ── CW ──────────────────────────────────────────────────────────────────────────────────────────────────────────

fn stops(rig: &FakeRig) -> usize {
    rig.count("\\stop_morse")
}

safety!(a_text_still_waiting_when_stop_was_pressed_is_never_sent, {
    let o = cw_radio().await;
    o.side.rig.rule("f", How::Slow(800), 1);
    let sending = spawn(&o, "/api/rigs/1/morse", cw());
    wait_for(&o.side.rig, "f").await;
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
    assert_eq!(status, 200, "{text}");
    let (status, text) = sending.await.unwrap();
    assert!(
        status != 200 && text.contains("CW was stopped meanwhile"),
        "{text}"
    );
    none_keyed(&o.side.rig);
});

safety!(a_send_that_fails_is_followed_by_a_stop, {
    let o = cw_radio().await;
    o.side.rig.rule("b", How::Silent, 1);
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", cw()).await;
    assert!(status != 200, "{text}");
    let sent = o.side.rig.commands();
    assert!(
        after(&sent, first(&sent, "b TEST"), "\\stop_morse").is_some(),
        "{sent:?}"
    );
});

safety!(a_stop_is_tried_again_after_a_lost_link, {
    let o = cw_radio().await;
    send(&o).await;
    o.side.rig.rule("\\stop_morse", How::Close, 1);
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(stops(&o.side.rig), 2);
    assert_eq!(o.side.rig.count("T 0"), 0);
});

safety!(
    three_stops_that_fail_end_in_an_unkey_and_the_radio_is_remembered,
    {
        let o = cw_radio().await;
        send(&o).await;
        o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
        let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
        assert!(status != 200, "{text}");
        let log = o.side.rig.log();
        let at: Vec<_> = log.iter().filter(|s| s.cmd == "\\stop_morse").collect();
        assert_eq!(at.len(), 3);
        for pair in at.windows(2) {
            assert!(pair[1].at - pair[0].at >= Duration::from_millis(300));
            assert_ne!(pair[1].conn, pair[0].conn);
        }
        let sent = o.side.rig.commands();
        assert!(
            after(&sent, first(&sent, "\\stop_morse"), "T 0").is_some(),
            "{sent:?}"
        );
        // still remembered: Halt tries again, and after a stop that is taken no more
        o.side.rig.reset();
        halt(&o).await;
        wait_for(&o.side.rig, "\\stop_morse").await;
        until("stopped", || unit::rig_set::unstopped(&o.app).is_empty()).await;
        halt(&o).await;
        assert_eq!(stops(&o.side.rig), 1);
    }
);

safety!(a_radio_with_no_stop_gets_one_try_and_an_unkey, {
    for (unkey, kept) in [(None, false), (Some(How::Refuse(-9)), true)] {
        let o = cw_radio().await;
        send(&o).await;
        o.side.rig.rule("\\stop_morse", How::Refuse(-11), 0);
        if let Some(how) = unkey {
            o.side.rig.rule("T 0", how, 0);
        }
        let (status, _) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
        assert!(status != 200);
        assert_eq!((stops(&o.side.rig), o.side.rig.count("T 0")), (1, 1));
        assert_eq!(!unit::rig_set::unstopped(&o.app).is_empty(), kept);
    }
});

safety!(halt_and_shutdown_stop_cw_however_long_ago_it_was_sent, {
    let o = cw_radio().await;
    send(&o).await;
    halt(&o).await;
    wait_for(&o.side.rig, "\\stop_morse").await;
    until("forgotten", || unit::rig_set::unstopped(&o.app).is_empty()).await;
    send(&o).await;
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || unit::shutdown(&app, Duration::from_secs(8)))
        .await
        .unwrap();
    assert_eq!(stops(&o.side.rig), 2, "{:?}", o.side.rig.commands());
});

safety!(a_stop_needs_no_log, {
    let o = cw_radio().await;
    send(&o).await;
    o.side.sql("ALTER TABLE rigs_rigs RENAME TO rigs_away");
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(stops(&o.side.rig), 1);
});

// ── the remembered carrier ──────────────────────────────────────────────────────────────────────────────────────

safety!(a_carrier_is_remembered_while_it_is_on, {
    for (path, body, sign) in [
        ("/api/tune", tune_body(3), "l SWR"),
        ("/api/tune/tuner", None, "G TUNE"),
    ] {
        let o = ours(&[]).await;
        let tuning = spawn(&o, path, body);
        wait_for(&o.side.rig, sign).await;
        assert_eq!(marker(&o), "1", "{path}");
        let (status, text) = tuning.await.unwrap();
        assert_eq!(status, 200, "{text}");
        assert_eq!(marker(&o), "", "{path}");
    }
});

safety!(a_carrier_that_will_not_stop_stays_remembered_over_a_stop, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(marker(&o), "1");
    w1giv_server::stop(&o.app, Duration::from_secs(8)).await;
    assert_eq!(marker(&o), "1");
});

safety!(a_server_stopped_on_a_deaf_radio_remembers_the_carrier, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    let tuning = spawn(&o, "/api/tune", tune_body(10));
    wait_for(&o.side.rig, "l SWR").await;
    w1giv_server::stop(&o.app, Duration::from_secs(8)).await;
    assert_eq!(marker(&o), "1");
    let _ = tuning.await;
});

safety!(
    a_radio_removed_while_its_carrier_may_be_on_is_tried_a_while_longer,
    {
        for sql in [
            "DELETE FROM rigs_rigs WHERE id = 1",
            "UPDATE rigs_rigs SET control = 'manual' WHERE id = 1",
        ] {
            let o = ours(&[("W1GIV_LAST_ADDRESS_MS", "3000")]).await;
            o.side.rig.set(|s| s.stuck = true);
            let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
            assert_eq!(status, 200, "{text}");
            o.side.sql(sql);
            o.app.radio.forget(1);
            until("told", || noted(&o, "was removed or taken off rigctld")).await;
            let n = o.side.rig.count("T 0");
            let rig = o.side.rig.clone();
            until("tried at the last address", || rig.count("T 0") > n).await;
            until("given up", || noted(&o, "has stopped trying")).await;
            until("forgotten", || marker(&o).is_empty()).await;
        }
    }
);

safety!(a_log_that_cannot_be_read_at_start_is_asked_again, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.ptt = 1);
    o.side
        .sql("INSERT INTO state (k, v) VALUES ('tune.keyed', '1')");
    o.side.sql("ALTER TABLE state RENAME TO state_away");
    unit::rig_tune_jobs::resume_unkeying(&o.app);
    assert_eq!(o.side.rig.count("T 0"), 0);
    o.side.sql("ALTER TABLE state_away RENAME TO state");
    wait_for(&o.side.rig, "T 0").await;
    until("forgotten", || marker(&o).is_empty()).await;
});

safety!(
    the_first_look_after_a_restart_waits_for_the_radio_s_own_answer,
    {
        let o = ours(&[]).await;
        o.side
            .sql("INSERT INTO state (k, v) VALUES ('tune.keyed', '1')");
        let asked = Instant::now();
        unit::rig_tune_jobs::resume_unkeying(&o.app);
        wait_for(&o.side.rig, "t").await;
        let at = o.side.rig.log().iter().find(|s| s.cmd == "t").unwrap().at;
        assert!(at - asked >= unit::rig_vfo::PTT_FRESH, "{:?}", at - asked);
    }
);

safety!(there_are_only_so_many_streams, {
    let o = ours(&[("W1GIV_RADIO_STREAMS", "2")]).await;
    let open = async || {
        o.side
            .client
            .get(format!("{}/api/rigs/1/stream", o.side.base))
            .header("x-w1giv", "1")
            .send()
            .await
            .unwrap()
    };
    let (a, b) = (open().await, open().await);
    assert_eq!((a.status().as_u16(), b.status().as_u16()), (200, 200));
    assert_eq!(open().await.status().as_u16(), 503);
    // and a closed one makes room
    drop(a);
    let end = Instant::now() + Duration::from_secs(60);
    while open().await.status().as_u16() != 200 {
        assert!(Instant::now() < end, "never freed");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
});

// One step of the uplink refused in the middle of a pass: split stays on the last uplink (out of split, PTT would send on
// the downlink), and the next step is tried again.
safety!(one_refused_step_of_the_uplink_leaves_split_on, {
    let now = during_a_pass().await;
    let o = ours(&[("W1GIV_FAKE_NOW", now.as_str())]).await;
    o.side.sql(ELEMENTS);
    let body = json!({ "norad": 25544, "intervalS": 1 });
    let (status, text) = o.side.call("POST", "/api/sats/track", Some(body)).await;
    assert_eq!(status, 200, "{text}");
    let ups = |l: &[radio::fake_rig::Sent]| l.iter().filter(|s| s.cmd.starts_with("I ")).count();
    wait_until(&o.side.rig, "an uplink", move |l| ups(l) >= 1).await;
    o.side.rig.rule("I", How::Refuse(-5), 1);
    let body = json!({ "offsetHz": 5000 });
    o.side.call("PUT", "/api/sats/track", Some(body)).await;
    wait_until(&o.side.rig, "the step again", move |l| ups(l) >= 3).await;
    let sent = o.side.rig.commands();
    assert!(!sent.iter().any(|c| c == "S 0 VFOA"), "{sent:?}");
    let mut v = String::new();
    for _ in 0..200 {
        v = o.side.call("GET", "/api/sats/track", None).await.1;
        if !v.contains("refused the last step") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(!v.contains("refused the last step"), "{v}");
    assert!(v.contains("\"split\":true"), "{v}");
    // refused until the end: the note is not left behind
    o.side.rig.rule("I", How::Refuse(-5), 1000);
    let body = json!({ "offsetHz": -5000 });
    o.side.call("PUT", "/api/sats/track", Some(body)).await;
    wait_until(&o.side.rig, "a refused step", move |l| ups(l) >= 4).await;
    for _ in 0..200 {
        v = o.side.call("GET", "/api/sats/track", None).await.1;
        if v.contains("refused the last step") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(v.contains("refused the last step"), "{v}");
    o.side.call("POST", "/api/sats/track/stop", None).await;
    let v = o.side.call("GET", "/api/sats/track", None).await.1;
    assert!(!v.contains("refused the last step"), "{v}");
});
