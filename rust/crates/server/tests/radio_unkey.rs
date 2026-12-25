//! The TypeScript's later rules for unkeying, CW's stop and Halt (branch fix-live5), on this server alone, against a
//! fake rigctld on 127.0.0.1.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use w1giv_server::radio::rig_client::{Link, RigClient};
use w1giv_server::radio::rig_vfo::unkey_confirmed;
use w1giv_server::radio::{self as unit};

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < end, "never {what}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn client(rig: &FakeRig, ms: u64) -> RigClient {
    RigClient::new("127.0.0.1", u32::from(rig.port), Duration::from_millis(ms))
}

fn noted(o: &Ours, text: &str) -> bool {
    o.hub.notes.lock().unwrap().iter().any(|n| n.contains(text))
}

fn marker(o: &Ours) -> String {
    o.side
        .sql_text("SELECT v FROM state WHERE k = 'tune.keyed'")
}

fn text() -> Option<Value> {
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
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", text()).await;
    assert_eq!(status, 200, "{text}");
}

async fn halted(o: &Ours) -> (bool, Option<String>) {
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || unit::halt(&app).ended(Duration::from_secs(30)))
        .await
        .unwrap()
}

fn kept(o: &Ours) -> bool {
    !unit::rig_set::unstopped(&o.app).is_empty()
}

// ── which answers mean what ─────────────────────────────────────────────────────────────────────────────────────

safety!(only_not_implemented_and_not_available_mean_never, {
    for (code, tries, forgotten) in [
        (-1, 3, false),
        (-9, 3, false),
        (-4, 1, true),
        (-11, 1, true),
    ] {
        let o = cw_radio().await;
        send(&o).await;
        o.side.rig.rule("\\stop_morse", How::Refuse(code), 0);
        let (status, _) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
        assert!(status != 200, "{code}");
        assert_eq!(o.side.rig.count("\\stop_morse"), tries, "{code}");
        assert_eq!(o.side.rig.count("T 0"), 1, "{code}");
        assert_eq!(!kept(&o), forgotten, "{code}");
    }
});

safety!(a_long_silence_costs_four_more_readings_not_one_each, {
    let rig = FakeRig::start();
    rig.rule("T 0", How::Silent, 0);
    let c = client(&rig, 200);
    for _ in 0..12 {
        let _ = c.command("T 0");
    }
    assert_eq!(c.ptt_sets().lock().unwrap().unanswered(), 12);
    rig.reset();
    assert!(unkey_confirmed(&client(&rig, 1000)));
    assert_eq!(rig.count("t"), 5);
});

safety!(
    an_unkey_from_another_connection_of_ours_is_not_the_radio_s_word,
    {
        let rig = FakeRig::start();
        rig.set(|s| (s.ptt, s.stuck) = (1, true));
        let over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (done, other) = (over.clone(), client(&rig, 1000));
        let every = std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let _ = other.command("T 0");
                std::thread::sleep(Duration::from_millis(400));
            }
        });
        let confirmed = unkey_confirmed(&client(&rig, 1000));
        over.store(true, Ordering::SeqCst);
        every.join().unwrap();
        assert!(!confirmed);
    }
);

// ── CW ──────────────────────────────────────────────────────────────────────────────────────────────────────────

safety!(cw_is_stopped_where_it_was_sent_whatever_the_rig_is_now, {
    let other = FakeRig::start();
    let moved = format!("UPDATE rigs_rigs SET rigctld = '127.0.0.1:{}'", other.port);
    for sql in [
        moved.as_str(),
        "UPDATE rigs_rigs SET control = 'manual'",
        "DELETE FROM rigs_rigs",
    ] {
        let o = cw_radio().await;
        send(&o).await;
        o.side.sql(sql);
        o.app.radio.forget(1);
        let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
        assert_eq!(status, 200, "{sql}: {text}");
        assert_eq!(o.side.rig.count("\\stop_morse"), 1, "{sql}");
        assert!(!kept(&o), "{sql}");
        if sql.contains("manual") {
            let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
            assert!(
                status != 200 && text.contains("not computer controlled"),
                "{text}"
            );
        }
    }
});

safety!(the_last_resort_unkey_is_not_sent_under_a_keying_job, {
    let o = cw_radio().await;
    send(&o).await;
    o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
    let _lease = unit::acquire(&o.app, 1, "the SSTV sender")
        .map_err(|e| e.message())
        .unwrap();
    let (status, _) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
    assert!(status != 200);
    assert_eq!(o.side.rig.count("T 0"), 0);
    assert!(kept(&o));
});

safety!(the_last_resort_unkey_does_not_cut_a_call_started_since, {
    let o = cw_radio().await;
    send(&o).await;
    o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
    let halting = unit::halt(&o.app);
    wait_for(&o.side.rig, "\\stop_morse").await;
    o.hub.clicks.fetch_add(1, Ordering::SeqCst);
    assert!(halting.wait(Duration::from_secs(30)));
    assert_eq!(o.side.rig.count("T 0"), 0);
});

safety!(the_last_resort_unkey_does_not_follow_a_new_text, {
    let o = cw_radio().await;
    send(&o).await;
    o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
    let halting = unit::halt(&o.app);
    wait_for(&o.side.rig, "\\stop_morse").await;
    send(&o).await;
    assert!(halting.wait(Duration::from_secs(30)));
    // a text slower than the stop's tries (about 600 ms) goes out after the unkey for the old one, which is right: none
    // may come after it
    let log = o.side.rig.commands();
    let text = log.iter().rposition(|c| c.starts_with("b ")).unwrap();
    assert!(!log[text..].iter().any(|c| c == "T 0"), "{log:?}");
});

safety!(a_text_that_passed_the_stop_and_takes_none_is_said, {
    let o = cw_radio().await;
    o.side.rig.rule("b", How::Slow(900), 1);
    let sending = spawn(&o, "/api/rigs/1/morse", text());
    wait_for(&o.side.rig, "b TEST").await;
    o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
    let _ = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
    let (status, text) = sending.await.unwrap();
    assert!(
        status != 200 && text.contains("CW was stopped, but the radio did not take the stop"),
        "{text}"
    );
    assert!(kept(&o));
});

safety!(cw_keeps_150_hz_from_the_edges_of_the_band, {
    let o = cw_radio().await;
    for f in [14_000_000, 7_299_900, 10_100_100] {
        o.side.rig.set(|s| s.freq = f);
        let (status, text) = o.side.call("POST", "/api/rigs/1/morse", text()).await;
        assert!(
            status != 200 && text.contains("too close to the edge of the band for CW"),
            "{f}: {text}"
        );
    }
    none_keyed(&o.side.rig);
    o.side.rig.set(|s| s.freq = 14_000_200);
    send(&o).await;
});

safety!(the_analyzer_waits_while_the_keyer_may_still_be_sending, {
    let o = cw_radio().await;
    let (status, text) = o
        .side
        .call(
            "PUT",
            "/api/vna/profiles/1",
            Some(json!({ "template": "hfWire" })),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    assert!(unit::rig_set::morse_left(&o.app).is_zero());
    send(&o).await;
    // 3 s a character and 5 s
    let left = unit::rig_set::morse_left(&o.app);
    assert!(
        left > Duration::from_secs(14) && left <= Duration::from_secs(17),
        "{left:?}"
    );
    let body = json!({ "antenna": 1, "start": 7, "stop": 7.3, "points": 21 });
    let (status, text) = o.side.call("POST", "/api/vna/live", Some(body)).await;
    assert!(
        status != 200 && text.contains("may still be sending CW"),
        "{text}"
    );
    let (status, text) = o.side.call("POST", "/api/rigs/1/morse", stop()).await;
    assert_eq!(status, 200, "{text}");
    assert!(unit::rig_set::morse_left(&o.app).is_zero());
});

// ── Halt ────────────────────────────────────────────────────────────────────────────────────────────────────────

safety!(stop_auto_tx_leaves_cw_and_a_tune_alone, {
    let o = cw_radio().await;
    send(&o).await;
    unit::halt_auto_only(&o.app);
    // and one asked for, not keyed yet
    o.side.rig.rule("f", How::Slow(700), 1);
    let read = o.side.rig.count("f");
    let tuning = spawn(&o, "/api/tune", tune_body(1));
    // the tune's own reading, not the one the CW made
    let rig = o.side.rig.clone();
    until("read", || rig.count("f") > read).await;
    unit::halt_auto_only(&o.app);
    let (status, text) = tuning.await.unwrap();
    assert_eq!(status, 200, "{text}");
    assert!(text.contains("\"swr\":1.2"), "{text}");
    assert_eq!(o.side.rig.count("T 1"), 1);
    assert_eq!(o.side.rig.count("\\stop_morse"), 0);
    assert!(kept(&o));
});

safety!(halt_says_what_it_ended, {
    let o = cw_radio().await;
    assert_eq!(halted(&o).await, (false, None));
    send(&o).await;
    assert_eq!(halted(&o).await, (true, None));
    send(&o).await;
    o.side.rig.rule("\\stop_morse", How::Refuse(-5), 0);
    let (ended, bad) = halted(&o).await;
    assert!(!ended);
    assert!(
        bad.unwrap()
            .contains("did not take the stop for CW (rigctld error -5"),
    );
    assert!(noted(&o, "did not take the stop for CW"));
    let o = ours(&[]).await;
    let tuning = spawn(&o, "/api/tune", tune_body(5));
    wait_for(&o.side.rig, "l SWR").await;
    assert_eq!(halted(&o).await, (true, None));
    let _ = tuning.await;
});

safety!(a_halt_before_the_radio_keys_is_said_and_nothing_keys, {
    for (path, at, key) in [
        ("/api/tune", "f", "T 1"),
        ("/api/tune", "M RTTY 0", "T 1"),
        ("/api/tune/tuner", "f", "G TUNE"),
        ("/api/tune/tuner", "U TUNER 1", "G TUNE"),
    ] {
        let o = ours(&[]).await;
        o.side.rig.rule(at, How::Slow(700), 1);
        let asked = spawn(&o, path, tune_body(1));
        wait_for(&o.side.rig, at).await;
        assert!(halted(&o).await.0, "{path} at {at}");
        let (status, text) = asked.await.unwrap();
        assert!(
            status != 200 && text.contains("stopped before the radio keyed"),
            "{path} at {at}: {status} {text}"
        );
        assert_eq!(o.side.rig.count(key), 0, "{path} at {at}");
    }
});

// ── a carrier being switched off ────────────────────────────────────────────────────────────────────────────────

/// Rig 1 left with a carrier that will not stop.
async fn stuck() -> Ours {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(status, 200, "{text}");
    o
}

safety!(
    a_carrier_stuck_on_one_radio_does_not_stop_a_tune_on_another,
    {
        let o = stuck().await;
        let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
        assert!(
            status != 200 && text.contains("still switching off"),
            "{text}"
        );
        let two = FakeRig::start();
        o.side.sql(&format!(
        "UPDATE rigs_rigs SET active = 0; INSERT INTO rigs_rigs (name, model, control, rigctld, active, max_power, created_at, updated_at) \
         SELECT 'B', model, control, '127.0.0.1:{}', 1, max_power, created_at, updated_at FROM rigs_rigs WHERE id = 1",
        two.port
    ));
        let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
        assert_eq!(status, 200, "{text}");
        assert_eq!(two.count("T 1"), 1);
        // and the one that is stuck is still remembered
        assert_eq!(marker(&o), "1");
        o.side
            .rig
            .set(|s| (s.stuck, s.ptt, s.said) = (false, 0, None));
        until("free", || unit::keying(&o.app).is_none()).await;
        assert_eq!(marker(&o), "");
    }
);

safety!(a_log_that_cannot_be_read_does_not_end_the_unkeying, {
    let o = ours(&[("W1GIV_LAST_ADDRESS_MS", "1500")]).await;
    o.side.rig.set(|s| s.stuck = true);
    let (status, text) = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(status, 200, "{text}");
    o.side.sql("ALTER TABLE rigs_rigs RENAME TO rigs_away");
    o.app.radio.forget(1);
    let n = o.side.rig.count("T 0");
    let rig = o.side.rig.clone();
    until("goes on", || rig.count("T 0") > n + 4).await;
    assert_eq!(unit::keying(&o.app).as_deref(), Some("the tune carrier"));
    o.side
        .rig
        .set(|s| (s.stuck, s.ptt, s.said) = (false, 0, None));
    until("free", || unit::keying(&o.app).is_none()).await;
});

safety!(
    a_busy_log_does_not_lose_a_radio_left_transmitting_by_the_tuner,
    {
        let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
        let v = json!({ "rig": 1, "before": { "freq": 14074000, "mode": "USB", "passband": 2400, "tuner": "1" }, "last": 14074000 });
        o.side.sql(&format!(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('noise.restore', '{v}')"
        ));
        o.side
            .rig
            .set(|s| (s.stuck, s.keys_on) = (true, Some("U TUNER 1")));
        let app = o.app.clone();
        let restoring = tokio::task::spawn_blocking(move || {
            unit::rig_noise::restore_leftover(&app).map_err(|e| e.message())
        });
        // busy from the moment the radio is remembered and the tuner is on its way on
        wait_for(&o.side.rig, "U TUNER 1").await;
        let busy = rusqlite::Connection::open(&o.side.db).unwrap();
        busy.execute_batch("BEGIN IMMEDIATE").unwrap();
        let _ = restoring.await.unwrap();
        assert_eq!(
            unit::rig_lease::Leases::holders(&o.app.radio.leases),
            ["switching a tune carrier off"]
        );
        assert!(noted(&o, "that its transmitter is off"));
        busy.execute_batch("ROLLBACK").unwrap();
        o.side
            .rig
            .set(|s| (s.stuck, s.ptt, s.said, s.keys_on) = (false, 0, None, None));
        until("free", || unit::keying(&o.app).is_none()).await;
    }
);

// ── what came with the release ──────────────────────────────────────────────────────────────────────────────────

safety!(a_halted_tuner_press_ends_after_its_unkey_does, {
    let o = ours(&[]).await;
    let pressing = spawn(&o, "/api/tune/tuner", None);
    wait_for(&o.side.rig, "G TUNE").await;
    // the Halt's unkey, on a connection of its own, is slow to be read back
    o.side.rig.rule("t", How::Others(1400), 0);
    let halting = unit::halt(&o.app);
    let (status, text) = pressing.await.unwrap();
    assert_eq!(status, 200, "{text}");
    assert!(
        halting.wait(Duration::ZERO),
        "the radio was let go with the Halt's unkey still under way"
    );
});

safety!(
    halts_answer_waits_for_the_tune_and_says_when_it_is_not_confirmed,
    {
        let o = ours(&[]).await;
        let tuning = spawn(&o, "/api/tune", tune_body(5));
        wait_for(&o.side.rig, "l SWR").await;
        assert!(unit::unconfirmed(&o.app));
        assert!(halted(&o).await.0);
        assert!(!unit::unconfirmed(&o.app), "answered before the tune ended");
        let _ = tuning.await;
        let tuning = spawn(&o, "/api/tune", tune_body(5));
        o.side.rig.set(|s| s.stuck = true);
        // this tune's own key command, not the one before it
        wait_until(&o.side.rig, "keyed again", |l| {
            l.iter().filter(|s| s.cmd == "T 1").count() == 2
        })
        .await;
        assert!(halted(&o).await.0);
        assert!(unit::unconfirmed(&o.app));
        let _ = tuning.await;
    }
);

safety!(the_estimate_of_cw_being_sent_does_not_add_up_or_shrink, {
    let o = cw_radio().await;
    let left = || unit::rig_set::morse_left(&o.app).as_secs_f64();
    for _ in 0..3 {
        send(&o).await;
    }
    // "TEST" is 17 s: twice that at most
    assert!(left() > 30.0 && left() <= 34.0, "{}", left());
    let (status, text) = o
        .side
        .call("POST", "/api/rigs/1/morse", Some(json!({ "text": "E" })))
        .await;
    assert_eq!(status, 200, "{text}");
    assert!(left() > 30.0, "{}", left());
});

safety!(a_halt_before_the_first_frequency_moves_nothing, {
    // halted while the level is read (before the power is set), and while the power is set
    for (at, powers) in [("l", 1), ("L", 2)] {
        let o = ours(&[]).await;
        o.side.rig.rule(at, How::Slow(700), 1);
        let asked = spawn(&o, "/api/tune", tune_body(1));
        let start = format!("{at} ");
        wait_until(&o.side.rig, "there", move |l| {
            l.iter().any(|s| s.cmd.starts_with(&start))
        })
        .await;
        halted(&o).await;
        let (status, text) = asked.await.unwrap();
        assert!(
            status != 200 && text.contains("stopped before the radio keyed"),
            "{at}: {status} {text}"
        );
        // one `F`: the one that puts the radio back; and no power set for a tune that was over
        let sent = o.side.rig.commands();
        let of = |p: &str| sent.iter().filter(|c| c.starts_with(p)).count();
        assert_eq!((of("F "), of("L ")), (1, powers), "{at}: {sent:?}");
    }
});

// Halted before anything was keyed, while something else has the radio on the air: it must not be retuned on the word of
// Hamlib's memory of our own `T 0`.
safety!(a_job_that_keyed_nothing_does_not_believe_its_own_unkey, {
    let o = ours(&[]).await;
    o.side
        .rig
        .set(|s| (s.stuck, s.keys_on) = (true, Some("M ")));
    o.side.rig.rule("M", How::Slow(700), 1);
    let asked = spawn(&o, "/api/tune", tune_body(1));
    wait_for(&o.side.rig, "M RTTY 0").await;
    halted(&o).await;
    let _ = asked.await;
    let sent = o.side.rig.commands();
    let from = first(&sent, "T 0");
    assert!(
        !sent[from..]
            .iter()
            .any(|c| c.starts_with("F ") || c.starts_with("M ")),
        "{sent:?}"
    );
});

safety!(no_auto_tune_in_the_unattended_modes, {
    let wanted = unit::rig_tune_jobs::auto_tune_wanted;
    assert!(wanted("20M", "FT8", true));
    assert!(!wanted("20M", "WSPR", true));
    assert!(!wanted("20M", "FST4W-120", true));
});
