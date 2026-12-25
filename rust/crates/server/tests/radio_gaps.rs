//! Rules that a second review's breakages showed to have no test: each of these fails when the line it is about is
//! taken out. This server alone, and the TypeScript beside it where both have the rule.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};
use w1giv_server::radio::rig_client::{Link, RigClient};
use w1giv_server::radio::rig_lease::Gate;
use w1giv_server::radio::rig_tune_jobs as jobs;
use w1giv_server::radio::rig_vfo::{read_ptt, wait_receiving};
use w1giv_server::radio::{self as unit};

async fn until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "not {what} in {secs} s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn client(rig: &FakeRig, ms: u64) -> RigClient {
    RigClient::new("127.0.0.1", u32::from(rig.port), Duration::from_millis(ms))
}

fn marker(o: &Ours) -> String {
    o.side
        .sql_text("SELECT v FROM state WHERE k = 'tune.keyed'")
}

fn noted(o: &Ours, text: &str) -> bool {
    o.hub.notes.lock().unwrap().iter().any(|n| n.contains(text))
}

fn second(o: &Ours, port: u16, active: bool) {
    o.side.sql(&format!(
        "UPDATE rigs_rigs SET active = {}; INSERT INTO rigs_rigs (name, model, control, rigctld, active, max_power, created_at, updated_at) \
         SELECT 'B', model, control, '127.0.0.1:{port}', {}, max_power, created_at, updated_at FROM rigs_rigs WHERE id = 1",
        u8::from(!active),
        u8::from(active)
    ));
}

async fn refused(o: &Ours, path: &str, body: Option<Value>, want: &str) {
    let (status, text) = o.side.call("POST", path, body).await;
    assert!(
        status != 200 && text.contains(want),
        "{path}: {status} {text}, wanted {want:?}"
    );
}

fn test_text() -> Option<Value> {
    Some(json!({ "text": "TEST" }))
}

/// One invented radio whose memory still says "receiving" while it transmits, after an unkey nobody answered.
fn doubtful() -> (FakeRig, RigClient) {
    let rig = FakeRig::start();
    let c = client(&rig, 700);
    rig.rule("T 0", How::Silent, 1);
    assert!(c.command("T 0").is_err());
    rig.set(|s| (s.ptt, s.said) = (1, Some((0, Instant::now()))));
    (rig, c)
}

// ── what "receiving" takes ──────────────────────────────────────────────────────────────────────────────────────

safety!(a_zero_after_an_unanswered_unkey_is_not_read_as_it_is, {
    let (_rig, c) = doubtful();
    let got = tokio::task::spawn_blocking(move || read_ptt(&c))
        .await
        .unwrap();
    assert_eq!(got.as_deref(), Some("1"));
});

safety!(waiting_for_receive_does_not_take_that_zero_either, {
    let (rig, c) = doubtful();
    // it waits 600 ms before its first reading: the memory answers that one, and none of the later ones
    rig.set(|s| s.said = Some((0, Instant::now() + Duration::from_millis(500))));
    let got = tokio::task::spawn_blocking(move || {
        wait_receiving(&c, Duration::from_millis(100), Duration::from_millis(50))
    })
    .await
    .unwrap();
    assert!(!got);
});

safety!(an_answer_nobody_asked_for_is_not_read_as_the_next_one, {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (sent, stale) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut out = s.try_clone().unwrap();
        for (n, line) in BufReader::new(s).lines().enumerate() {
            line.unwrap();
            let _ = write!(out, "get_freq:\nFrequency: {}\nRPRT 0\n", 14_000_001 + n);
            if n == 0 {
                let _ = sent.send(out.try_clone().unwrap());
            }
        }
    });
    let c = RigClient::new("127.0.0.1", u32::from(port), Duration::from_secs(5));
    assert_eq!(c.command("f").unwrap().first(), "14000001");
    let mut out: std::net::TcpStream = stale.recv().unwrap();
    out.write_all(b"get_freq:\nFrequency: 1\nRPRT 0\n").unwrap();
    out.flush().unwrap();
    // (on the loopback the bytes are there once written)
    assert_eq!(c.command("f").unwrap().first(), "14000002");
});

safety!(an_answer_that_came_too_late_is_not_read_as_the_next_one, {
    let rig = FakeRig::start();
    let c = client(&rig, 600);
    rig.rule("f", How::Slow(900), 1);
    assert!(c.command("f").is_err());
    let got = c.command("m").unwrap();
    assert_eq!(got.first(), "USB", "{:?}", got.lines);
});

safety!(a_command_holds_no_second_one, {
    let rig = FakeRig::start();
    assert!(client(&rig, 600).command("T 0\nT 1").is_err());
    assert_eq!(rig.count("T 1"), 0);
});

safety!(a_stop_flag_is_not_set_under_a_keying_command, {
    let gate = std::sync::Arc::new(Gate::default());
    let (inside, entered) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let g = gate.clone();
    let writing = std::thread::spawn(move || {
        g.pass(
            g.seen(),
            || true,
            || {
                let _ = inside.send(());
                let _ = wait.recv();
            },
        )
    });
    entered.recv().unwrap();
    let (set, done) = std::sync::mpsc::channel();
    let g = gate.clone();
    let setting = std::thread::spawn(move || g.with(|| set.send(()).unwrap()));
    assert!(
        done.recv_timeout(Duration::from_millis(500)).is_err(),
        "set while the command was being written"
    );
    release.send(()).unwrap();
    done.recv().unwrap();
    writing.join().unwrap();
    setting.join().unwrap();
});

// ── Halt, the unkeys of a job and the rescue ────────────────────────────────────────────────────────────────────

async fn stuck_carrier() -> Ours {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    let r = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    o
}

safety!(shutting_down_unkeys_a_stuck_carrier_once_more, {
    let o = stuck_carrier().await;
    // right after a round of the rescue: its next is over a second away, and a stopping server starts none
    let n = o.side.rig.count("T 0");
    o.side.rig.until("a round", |l| {
        l.iter().filter(|s| s.cmd == "T 0").count() > n
    });
    let n = o.side.rig.count("T 0");
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || unit::shutdown(&app, Duration::from_secs(20)))
        .await
        .unwrap();
    assert!(
        o.side.rig.count("T 0") > n,
        "Halt left the stuck carrier out"
    );
});

safety!(the_rescue_does_not_believe_a_radio_it_could_not_unkey, {
    let o = stuck_carrier().await;
    o.side.rig.rule("T 0", How::Silent, 0);
    // a round under the rule first: one already on its way could still be answered
    let n = o.side.rig.count("T 0");
    o.side.rig.until("a silent round", |l| {
        l.iter().filter(|s| s.cmd == "T 0").count() > n
    });
    o.side
        .rig
        .set(|s| (s.stuck, s.ptt, s.said) = (false, 0, None));
    let n = o.side.rig.count("T 0");
    o.side.rig.until("three more rounds", |l| {
        l.iter().filter(|s| s.cmd == "T 0").count() >= n + 3
    });
    assert!(!o.app.radio.tune.stuck().is_empty(), "let go unheard");
});

safety!(
    a_halt_unkeys_where_the_tune_started_and_where_the_rig_is_now,
    {
        let o = ours(&[]).await;
        let tuning = spawn(&o, "/api/tune", tune_body(8));
        wait_for(&o.side.rig, "T 1").await;
        let own = o
            .side
            .rig
            .log()
            .iter()
            .find(|s| s.cmd == "T 1")
            .unwrap()
            .conn;
        let two = FakeRig::start();
        o.side.sql(&format!(
            "UPDATE rigs_rigs SET rigctld = '127.0.0.1:{}'",
            two.port
        ));
        unit::target(&o.app, 1).map_err(|e| e.message()).unwrap();
        halt(&o).await;
        two.until_sent("T 0");
        o.side.rig.until("unkeyed by Halt where it was keyed", |l| {
            l.iter().any(|s| s.cmd == "T 0" && s.conn != own)
        });
        let _ = tuning.await;
    }
);

safety!(an_unkey_of_a_halt_that_is_not_confirmed_is_said, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    let tuning = spawn(&o, "/api/tune", tune_body(8));
    wait_for(&o.side.rig, "T 1").await;
    halt(&o).await;
    until("said", 30, || {
        noted(&o, "has not confirmed that the tune carrier is off")
    })
    .await;
    let _ = tuning.await;
});

/// After the rig was let go, nothing of the job (its own unkey, a Halt's, the watchdog's) is still being sent.
async fn nothing_after_letting_go(o: &Ours, own: usize) {
    until("let go", 90, || o.app.radio.holder(1).is_none()).await;
    let at = Instant::now();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let late: Vec<_> = o
        .side
        .rig
        .log()
        .into_iter()
        .filter(|s| s.conn != own && s.at > at)
        .map(|s| s.cmd)
        .collect();
    assert!(
        late.is_empty(),
        "still unkeying a rig that was let go: {late:?}"
    );
}

safety!(
    a_halted_tune_keeps_the_rig_until_the_halt_s_unkey_is_over,
    {
        let o = ours(&[("RIGS_TIMEOUT_MS", "10000")]).await;
        let tuning = spawn(&o, "/api/tune", tune_body(8));
        wait_for(&o.side.rig, "T 1").await;
        let own = o
            .side
            .rig
            .log()
            .iter()
            .find(|s| s.cmd == "T 1")
            .unwrap()
            .conn;
        // only the Halt's read-back is slow: the connection that keyed is not held up by it
        o.side.rig.rule("t", How::Others(4000), 0);
        halt(&o).await;
        nothing_after_letting_go(&o, own).await;
        let _ = tuning.await;
    }
);

safety!(
    the_watchdog_stops_the_job_and_the_job_waits_for_its_unkey,
    {
        let o = ours(&[("RIGS_TIMEOUT_MS", "16000")]).await;
        // two points: the watchdog is due after 13 s, the job hangs for 16 in the first one's meter
        o.side.rig.rule("l SWR", How::Silent, 1);
        let mut body = tune_body(1).unwrap();
        body["lo"] = json!(14_010_000);
        body["hi"] = json!(14_060_000);
        body["points"] = json!(2);
        let tuning = spawn(&o, "/api/tune", Some(body));
        wait_for(&o.side.rig, "T 1").await;
        let on = Instant::now();
        let own = o
            .side
            .rig
            .log()
            .iter()
            .find(|s| s.cmd == "T 1")
            .unwrap()
            .conn;
        // only the watchdog's read-back is slow: the first one on a connection that did not key
        o.side.rig.rule("t", How::Others(7000), 1);
        let _ = tuning.await;
        assert_eq!(o.side.rig.count("T 1"), 1, "the second point was keyed");
        until("let go", 90, || o.app.radio.holder(1).is_none()).await;
        let log = o.side.rig.log();
        let slow = log
            .iter()
            .find(|s| s.cmd == "t" && s.conn != own && s.at > on);
        let waited = slow.expect("the watchdog read nothing back").at.elapsed();
        assert!(
            waited >= Duration::from_millis(6900),
            "let go {waited:?} in"
        );
        nothing_after_letting_go(&o, own).await;
    }
);

safety!(the_watchdog_takes_a_hung_tuner_off, {
    let o = ours(&[("RIGS_TIMEOUT_MS", "20000"), ("W1GIV_TUNER_MS", "300")]).await;
    o.side.rig.set(|s| s.keys_on = Some("G TUNE"));
    o.side.rig.rule("G TUNE", How::Slow(100), 1);
    let pressing = spawn(&o, "/api/tune/tuner", None);
    wait_for(&o.side.rig, "G TUNE").await;
    o.side.rig.rule("t", How::Silent, 1);
    until("unkeyed by the watchdog", 15, || {
        o.side.rig.count("T 0") > 0
    })
    .await;
    let _ = pressing.await;
});

safety!(the_tuner_unkeys_before_it_switches_the_tuner_off, {
    let o = ours(&[("W1GIV_TUNER_MS", "700")]).await;
    o.side.rig.set(|s| s.keys_on = Some("G TUNE"));
    let r = o.side.call("POST", "/api/tune/tuner", None).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let sent = o.side.rig.commands();
    assert!(first(&sent, "T 0") < first(&sent, "U TUNER 0"), "{sent:?}");
});

safety!(a_late_tune_press_is_caught, {
    let o = ours(&[]).await;
    o.side.rig.rule("G TUNE", How::Late(5000), 1);
    let r = o.side.call("POST", "/api/tune/tuner", None).await;
    assert_ne!(r.0, 200, "{}", r.1);
    let n = o.side.rig.count("U TUNER 0");
    until("switched off after it came on late", 30, || {
        o.side.rig.count("U TUNER 0") > n
    })
    .await;
    assert!(o.app.radio.holder(1).is_some(), "the rig was let go");
});

// ── what is remembered ──────────────────────────────────────────────────────────────────────────────────────────

safety!(a_tune_is_refused_while_the_marks_cannot_be_read, {
    let o = ours(&[]).await;
    o.side.sql("ALTER TABLE state RENAME TO state_away");
    jobs::resume_unkeying(&o.app);
    o.side.sql("ALTER TABLE state_away RENAME TO state");
    // (asked again a second later at the soonest)
    refused(&o, "/api/tune", tune_body(1), "the log cannot be read yet").await;
    none_keyed(&o.side.rig);
});

safety!(a_job_on_the_air_keeps_its_mark, {
    let o = ours(&[]).await;
    let tuning = spawn(&o, "/api/tune", tune_body(5));
    wait_for(&o.side.rig, "T 1").await;
    jobs::keying_over(&o.app, 1);
    assert_eq!(marker(&o), "1");
    halt(&o).await;
    let _ = tuning.await;
});

safety!(every_rig_in_the_log_is_unkeyed_at_the_start, {
    let o = ours(&[]).await;
    let two = FakeRig::start();
    second(&o, two.port, false);
    o.side.sql(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('tune.keyed', '1'), ('tune.keyed.more', '2')",
    );
    o.side.rig.set(|s| s.ptt = 1);
    two.set(|s| s.ptt = 1);
    jobs::resume_unkeying(&o.app);
    two.until_sent("T 0");
    o.side.rig.until_sent("T 0");
    until("forgotten", 30, || marker(&o).is_empty()).await;
});

safety!(
    a_rig_taken_off_rigctld_is_reached_by_the_address_in_its_row,
    {
        let o = ours(&[]).await;
        o.side
            .sql("INSERT OR REPLACE INTO state (k, v) VALUES ('tune.keyed', '1')");
        o.side.sql("UPDATE rigs_rigs SET control = 'manual'");
        o.side.rig.set(|s| s.ptt = 1);
        jobs::resume_unkeying(&o.app);
        o.side.rig.until_sent("T 0");
    }
);

safety!(a_rescue_is_known_before_the_log_takes_its_mark, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| (s.ptt, s.stuck) = (1, true));
    let busy = rusqlite::Connection::open(&o.side.db).unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (app, port) = (o.app.clone(), u32::from(o.side.rig.port));
    let rescue =
        std::thread::spawn(move || jobs::rescue(&app, 1, Some(("127.0.0.1".into(), port))));
    until("on the list", 2, || unit::unconfirmed(&o.app)).await;
    o.side.rig.until_sent("T 0");
    busy.execute_batch("ROLLBACK").unwrap();
    rescue.join().unwrap();
});

safety!(a_job_that_keys_some_other_way_is_counted_and_remembered, {
    let o = ours(&[]).await;
    jobs::keying(&o.app, 1).map_err(|e| e.message()).unwrap();
    assert_eq!(marker(&o), "1");
    assert!(unit::unconfirmed(&o.app));
    refused(&o, "/api/tune", tune_body(1), "a tune is already running").await;
    jobs::keying_over(&o.app, 1);
    assert_eq!(marker(&o), "");
    assert!(!unit::unconfirmed(&o.app));
    o.side.sql("ALTER TABLE state RENAME TO state_away");
    assert!(
        jobs::keying(&o.app, 1).is_err(),
        "keyed with nothing remembered"
    );
    assert!(!unit::unconfirmed(&o.app));
});

safety!(one_address_is_one_radio, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    second(&o, o.side.rig.port, false);
    let _lease = unit::acquire(&o.app, 1, "a manual tune")
        .map_err(|e| e.message())
        .unwrap();
    assert!(unit::acquire(&o.app, 2, "the scanner").is_err());
    refused(&o, "/api/rigs/2/morse", test_text(), "a manual tune").await;
    none_keyed(&o.side.rig);
});

safety!(a_carrier_still_stuck_gets_no_readings_said_about_it, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| (s.stuck, s.swr) = (true, 5.0));
    let r = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    assert!(r.1.contains("could not unkey"), "{}", r.1);
    assert!(!r.1.contains("stopped the tune there"), "{}", r.1);
});

// ── what a tune keys ────────────────────────────────────────────────────────────────────────────────────────────

safety!(nothing_is_keyed_on_top_of_a_transmission, {
    for (path, key) in [("/api/tune", "T 1"), ("/api/tune/tuner", "G TUNE")] {
        let o = ours(&[]).await;
        o.side.rig.set(|s| s.ptt = 1);
        refused(&o, path, tune_body(1), "the radio is transmitting now").await;
        assert_eq!(o.side.rig.count(key), 0, "{path}");
    }
});

fn sweep(points: u32) -> Option<Value> {
    let mut body = tune_body(1).unwrap();
    body["lo"] = json!(14_000_000);
    body["hi"] = json!(14_350_000);
    body["points"] = json!(points);
    Some(body)
}

safety!(a_sweep_keeps_off_the_edges_and_ends_at_a_bad_match, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.swr = 5.0);
    let r = o.side.call("POST", "/api/tune", sweep(3)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let sent = o.side.rig.commands();
    assert!(sent.iter().any(|c| c == "F 14003000"), "{sent:?}");
    assert_eq!(o.side.rig.count("T 1"), 1, "went on after a bad match");
});

safety!(a_bad_match_is_not_held_for_the_full_time, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.swr = 5.0);
    let r = o.side.call("POST", "/api/tune", tune_body(10)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let log = o.side.rig.log();
    let on = log.iter().find(|s| s.cmd == "T 1").unwrap().at;
    let off = log.iter().find(|s| s.cmd == "T 0").unwrap().at;
    assert!(off - on < Duration::from_secs(6), "{:?}", off - on);
});

safety!(fm_outside_the_phone_segments_is_a_plain_carrier, {
    let o = ours(&[]).await;
    let mut body = tune_body(1).unwrap();
    body["mode"] = json!("FM");
    let r = o.side.call("POST", "/api/tune", Some(body)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let sent = o.side.rig.commands();
    assert!(sent.iter().any(|c| c == "M RTTY 0"), "{sent:?}");
    assert!(!sent.iter().any(|c| c == "M FM 0"), "{sent:?}");
});

safety!(the_power_level_is_a_share_of_the_band_s_own_maximum, {
    let o = ours(&[]).await;
    o.side
        .sql("UPDATE rigs_rigs SET model = 'IC-7100', max_power = 100");
    o.side.rig.set(|s| s.freq = 146_000_000);
    let r = o.side.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let sent = o.side.rig.commands();
    assert!(sent.iter().any(|c| c == "L RFPOWER 0.200"), "{sent:?}");
});

safety!(a_tune_takes_25_w_at_most, {
    let o = ours(&[]).await;
    refused(
        &o,
        "/api/tune",
        Some(json!({ "watts": 26 })),
        "watts: 1 to 25",
    )
    .await;
    none_keyed(&o.side.rig);
});

safety!(cw_goes_out_in_cw_only, {
    let o = ours(&[]).await;
    refused(&o, "/api/rigs/1/morse", test_text(), "not CW").await;
    assert_eq!(o.side.rig.count("b TEST"), 0);
});

safety!(a_late_stop_does_not_forget_a_newer_text, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    o.side.rig.rule("\\stop_morse", How::Others(1500), 1);
    let stopping = spawn(&o, "/api/rigs/1/morse", Some(json!({ "stop": true })));
    wait_for(&o.side.rig, "\\stop_morse").await;
    let r = o.side.call("POST", "/api/rigs/1/morse", test_text()).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let _ = stopping.await;
    assert_eq!(unit::rig_set::unstopped(&o.app), vec![1]);
});

safety!(a_stop_is_not_repeated_over_a_newer_text, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    o.side.rig.rule("\\stop_morse", How::Silent, 0);
    let stopping = spawn(&o, "/api/rigs/1/morse", Some(json!({ "stop": true })));
    wait_for(&o.side.rig, "\\stop_morse").await;
    let r = o.side.call("POST", "/api/rigs/1/morse", test_text()).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let _ = stopping.await;
    assert_eq!(
        o.side.rig.count("\\stop_morse"),
        1,
        "the newer text was cut"
    );
    assert_eq!(o.side.rig.count("T 0"), 0);
});

safety!(a_log_that_cannot_be_read_is_no_accepted_warning, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    o.side.sql("ALTER TABLE state RENAME TO state_away");
    refused(&o, "/api/rigs/1/morse", test_text(), "operator warning").await;
    refused(&o, "/api/tune", tune_body(1), "operator warning").await;
    none_keyed(&o.side.rig);
});

safety!(
    a_class_that_cannot_be_read_is_said_before_a_stopping_server,
    {
        let o = ours(&[("W1GIV_LICENSE_CLASS", "invented")]).await;
        let app = o.app.clone();
        tokio::task::spawn_blocking(move || unit::shutdown(&app, Duration::from_secs(5)))
            .await
            .unwrap();
        let (_, text) = o.side.call("POST", "/api/rigs/1/morse", test_text()).await;
        assert!(text.to_lowercase().contains("class"), "{text}");
        assert!(!text.contains("stopping"), "{text}");
    }
);

safety!(a_ptt_that_cannot_be_read_changes_no_frequency, {
    let o = ours(&[]).await;
    o.side.rig.rule("t", How::Refuse(-11), 0);
    let (status, text) = o
        .side
        .call("POST", "/api/rigs/1/set", Some(json!({ "freq": 14076000 })))
        .await;
    assert!(
        status != 200 && text.contains("could not tell whether"),
        "{status} {text}"
    );
    assert_eq!(o.side.rig.count("F 14076000"), 0);
});

// ── other jobs ──────────────────────────────────────────────────────────────────────────────────────────────────

safety!(a_memory_job_does_not_put_the_vfo_back_on_a_keyed_radio, {
    let o = ours(&[("W1GIV_RECEIVE_WAIT_MS", "300")]).await;
    o.side.rig.set(|s| s.keys_on = Some("G "));
    let r = o
        .side
        .call("POST", "/api/rigs/1/radio/write", Some(json!({})))
        .await;
    assert_eq!(r.0, 200, "{}", r.1);
    let v = poll(&o.side, "/api/rigs/1/radio", |v| {
        v["job"]["status"] != "running"
    })
    .await;
    assert!(v.to_string().contains("VFO was not put back"), "{v}");
});

safety!(a_reading_taken_under_a_transmission_is_not_kept, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.keys_on = Some("l STRENGTH"));
    let r = o.side.call("POST", "/api/noise/scan", None).await;
    assert_eq!(r.0, 200, "{}", r.1);
    o.side.rig.until("two readings", |l| {
        l.iter().filter(|s| s.cmd == "l STRENGTH").count() >= 2
    });
    // the scan looks at PTT after the readings and waits there
    let n = o.side.rig.count("t");
    o.side.rig.until("looking at PTT", |l| {
        l.iter().filter(|s| s.cmd == "t").count() >= n + 2
    });
    assert_eq!(
        o.side
            .sql_text("SELECT CAST(count(*) AS TEXT) FROM noise_points"),
        "0"
    );
    let _ = o.side.call("POST", "/api/noise/scan/stop", None).await;
});

safety!(
    what_a_scan_left_is_not_put_back_over_a_job_that_took_the_rig,
    {
        let o = ours(&[("W1GIV_NOISE_BACK_MS", "600000")]).await;
        let v = json!({ "rig": 1, "before": { "freq": 14074000, "mode": "USB", "passband": 2400 }, "last": 14074000 });
        o.side.sql(&format!(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('noise.restore', '{v}')"
        ));
        o.side.rig.rule("f", How::Slow(900), 1);
        let app = o.app.clone();
        let restoring = tokio::task::spawn_blocking(move || {
            let _ = unit::rig_noise::restore_leftover(&app);
        });
        wait_for(&o.side.rig, "f").await;
        let _lease = unit::acquire(&o.app, 1, "a memory write")
            .map_err(|e| e.message())
            .unwrap();
        restoring.await.unwrap();
        assert_eq!(
            o.side.rig.count("M USB 2400"),
            0,
            "{:?}",
            o.side.rig.commands()
        );
    }
);

safety!(the_analyzer_lets_go_of_its_hold_when_a_job_beat_it, {
    let o = ours(&[]).await;
    let app = o.app.clone();
    let kept = std::sync::Arc::new(std::sync::Mutex::new(None));
    let keep = kept.clone();
    *o.hub.hook.lock().unwrap() = Some((
        "hold_tx",
        Box::new(move || *keep.lock().unwrap() = unit::acquire(&app, 1, "the tune carrier").ok()),
    ));
    let body = Some(json!({ "standard": "open", "antennas": [] }));
    let (status, text) = o.side.call("POST", "/api/vna/calibrate", body).await;
    assert_ne!(status, 200, "{text}");
    assert!(
        o.hub.held.lock().unwrap().is_none(),
        "the hold stayed: {text}"
    );
});

safety!(shutting_down_waits_for_the_tune_to_put_the_radio_back, {
    let o = ours(&[]).await;
    let tuning = spawn(&o, "/api/tune", tune_body(8));
    wait_for(&o.side.rig, "T 1").await;
    // only the job's own putting back is slow
    o.side.rig.rule("F", How::Keyer(1300), 0);
    o.side.rig.rule("M", How::Keyer(1300), 0);
    let app = o.app.clone();
    tokio::task::spawn_blocking(move || unit::shutdown(&app, Duration::from_secs(40)))
        .await
        .unwrap();
    assert!(
        jobs::running_done(&o.app).is_empty(),
        "the tune was left running"
    );
    let _ = tuning.await;
});

// ── beside the TypeScript ───────────────────────────────────────────────────────────────────────────────────────

/// What a radio was told that keys, unkeys or stops.
fn switched(rig: &FakeRig) -> Vec<String> {
    let mut all: Vec<String> = rig
        .commands()
        .into_iter()
        .filter(|c| c.starts_with("T ") || c.starts_with("b ") || c == "\\stop_morse")
        .collect();
    all.dedup();
    all
}

async fn accepted(s: &Side) {
    s.sql(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('operator.ack', '2026-12-01T00:00:00.000Z')",
    );
}

/// Both say and send the same: the status, the text and what was keyed.
async fn alike(a: &Side, b: &Side, method: &str, path: &str, body: Option<Value>) {
    let x = a.call(method, path, body.clone()).await;
    let y = b.call(method, path, body).await;
    assert_eq!(
        (x.0, mask(&x.1, a.rig.port)),
        (y.0, mask(&y.1, b.rig.port)),
        "{method} {path}"
    );
}

safety!(refusals_read_as_the_typescript_s, {
    let (a, _child, _work) = theirs().await;
    accepted(&a).await;
    let o = ours(&[]).await;
    let b = &o.side;
    let tune = |k: &str, v: Value| Some(json!({ k: v }));
    alike(&a, b, "POST", "/api/tune", tune("seconds", json!(11))).await;
    alike(
        &a,
        b,
        "POST",
        "/api/rigs/1/set",
        tune("mode", json!("us b!")),
    )
    .await;
    alike(
        &a,
        b,
        "POST",
        "/api/vna/measure",
        Some(json!({ "antenna": 1 })),
    )
    .await;
});

safety!(a_stuck_carrier_and_a_second_tune_go_as_in_the_typescript, {
    let (a, _child, _work) = theirs().await;
    accepted(&a).await;
    let o = ours(&[]).await;
    let b = &o.side;
    a.rig.set(|s| s.stuck = true);
    b.rig.set(|s| s.stuck = true);
    let x = a.call("POST", "/api/tune", tune_body(1)).await;
    let y = b.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!((x.0, y.0), (200, 200), "{} {}", x.1, y.1);
    let warnings = |t: &str| serde_json::from_str::<Value>(t).unwrap()["warnings"].clone();
    assert_eq!(warnings(&x.1), warnings(&y.1));
    let marked = "SELECT v FROM state WHERE k = 'tune.keyed'";
    assert_eq!(a.sql_text(marked), b.sql_text(marked));
    alike(&a, b, "POST", "/api/tune", tune_body(1)).await;
    alike(&a, b, "POST", "/api/tune/tuner", None).await;
    // a second radio is not refused for the first one's carrier
    let two = |s: &Side| {
        let rig = FakeRig::start();
        s.sql(&format!(
            "UPDATE rigs_rigs SET active = 0; INSERT INTO rigs_rigs (name, model, control, rigctld, active, max_power, created_at, updated_at) \
             SELECT 'B', model, control, '127.0.0.1:{}', 1, max_power, created_at, updated_at FROM rigs_rigs WHERE id = 1",
            rig.port
        ));
        rig
    };
    let (ra, rb) = (two(&a), two(b));
    let x = a.call("POST", "/api/tune", tune_body(1)).await;
    let y = b.call("POST", "/api/tune", tune_body(1)).await;
    assert_eq!((x.0, y.0), (200, 200), "{} {}", x.1, y.1);
    assert_eq!(switched(&ra), switched(&rb));
});

safety!(a_stop_the_radio_does_not_take_goes_as_in_the_typescript, {
    let (a, _child, _work) = theirs().await;
    accepted(&a).await;
    let o = ours(&[]).await;
    let b = &o.side;
    for s in [&a, b] {
        s.rig.set(|s| s.mode = "CW".into());
    }
    alike(&a, b, "POST", "/api/rigs/1/morse", test_text()).await;
    for s in [&a, b] {
        s.rig.rule("\\stop_morse", How::Refuse(-5), 0);
    }
    alike(
        &a,
        b,
        "POST",
        "/api/rigs/1/morse",
        Some(json!({ "stop": true })),
    )
    .await;
    assert_eq!(switched(&a.rig), switched(&b.rig));
});

safety!(a_halt_in_the_middle_of_a_tune_goes_as_in_the_typescript, {
    let (a, _child, _work) = theirs().await;
    accepted(&a).await;
    let o = ours(&[]).await;
    let b = &o.side;
    let (x, _) = tokio::join!(a.call("POST", "/api/tune", tune_body(8)), async {
        wait_for(&a.rig, "l SWR").await;
        // (422: no WSJT-X is linked here; the Halt ends the tune all the same)
        let _ = a.call("POST", "/api/wsjtx/halt", Some(json!({}))).await;
    });
    let y = spawn(&o, "/api/tune", tune_body(8));
    wait_for(&b.rig, "l SWR").await;
    halt(&o).await;
    let y = y.await.unwrap();
    assert_eq!(x.0, y.0, "{} {}", x.1, y.1);
    assert_eq!((a.rig.state().ptt, b.rig.state().ptt), (0, 0));
    assert_eq!(switched(&a.rig), switched(&b.rig));
});

safety!(a_cw_list_nobody_can_read_has_halt_stop_cw_on_every_radio, {
    // in the log before the server starts, as a damaged one would be
    let o = ours_after(
        &[],
        "INSERT OR REPLACE INTO state (k, v) VALUES ('cw.keyed', 'not a list')",
    )
    .await;
    halt(&o).await;
    o.side.rig.until_sent("\\stop_morse");
});

safety!(a_sweep_stops_at_a_carrier_that_will_not_stop, {
    let o = ours(&[]).await;
    o.side.rig.set(|s| s.stuck = true);
    let r = o.side.call("POST", "/api/tune", sweep(3)).await;
    assert_eq!(r.0, 200, "{}", r.1);
    assert_eq!(o.side.rig.count("T 1"), 1, "the next point was keyed");
    assert_eq!(o.side.rig.count("F 14175000"), 0, "retuned on a carrier");
});

safety!(stop_auto_tx_drops_a_pending_auto_tune, {
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "1000")]).await;
    *o.hub.status.lock().unwrap() = Some(unit::WsjtxStatus {
        mode: "FT8".into(),
        dial_hz: 14_074_000.0,
        transmitting: false,
    });
    jobs::band_changed(&o.app, "20M", "FT8");
    unit::halt_auto_only(&o.app);
    // past the time it would have pressed TUNE
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(o.side.rig.count("G TUNE"), 0);
});

safety!(the_tuner_is_over_at_its_own_limit_not_the_watchdog_s, {
    let o = ours(&[("W1GIV_TUNER_MS", "300")]).await;
    o.side.rig.set(|s| s.keys_on = Some("G TUNE"));
    let r = o.side.call("POST", "/api/tune/tuner", None).await;
    assert_eq!(r.0, 200, "{}", r.1);
    let log = o.side.rig.log();
    let on = log.iter().find(|s| s.cmd == "G TUNE").unwrap().at;
    let off = log.iter().find(|s| s.cmd == "T 0").unwrap().at;
    // (the watchdog is 5 s after the limit)
    assert!(off - on < Duration::from_millis(4500), "{:?}", off - on);
});

// (two things each see to this: the pending press is dropped, and it looks at the halt count)
safety!(a_halt_drops_a_pending_auto_tune, {
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "1500")]).await;
    *o.hub.status.lock().unwrap() = Some(unit::WsjtxStatus {
        mode: "FT8".into(),
        dial_hz: 14_074_000.0,
        transmitting: false,
    });
    jobs::band_changed(&o.app, "20M", "FT8");
    halt(&o).await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(o.side.rig.count("G TUNE"), 0);
});

safety!(
    a_tracker_does_not_take_a_doubtful_zero_for_its_first_look,
    {
        let now = during_a_pass().await;
        let o = ours(&[("W1GIV_FAKE_NOW", now.as_str())]).await;
        o.side.sql(ELEMENTS);
        // an unkey on this rigctld had no answer, so a "0" from Hamlib's memory says nothing
        let c = client(&o.side.rig, 700);
        o.side.rig.rule("T 0", How::Silent, 1);
        assert!(
            tokio::task::spawn_blocking(move || c.command("T 0").is_err())
                .await
                .unwrap()
        );
        // the memory answers the tracker's first reading, and none 600 ms later
        o.side
            .rig
            .set(|s| (s.ptt, s.said) = (1, Some((0, Instant::now()))));
        let body = Some(json!({ "norad": 25544, "intervalS": 1 }));
        let (status, text) = o.side.call("POST", "/api/sats/track", body).await;
        assert_eq!(status, 200, "{text}");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let sent = o.side.rig.commands();
        assert!(
            !sent.iter().any(|c| c == "v" || c.starts_with("F ")),
            "went on over a keyed radio: {sent:?}"
        );
        let _ = o.side.call("POST", "/api/sats/track/stop", None).await;
    }
);
