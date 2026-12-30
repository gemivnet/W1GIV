//! SSTV: what the review of the sending rules found, and each check that no other test failed without. Against this
//! server with its real WSJT-X link and a fake rigctld. Only 127.0.0.1.
//!
//! Needs `tsx` (to make the log); `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/sstv_rig.rs"]
mod rig;
#[path = "support/hub_sides.rs"]
mod sides;

use app::*;
use rig::*;
use serde_json::{Value, json};
use sides::fake_rig::How;
use sides::*;
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use w1giv_server::radio::sstv_send::picture_on_air;

const FINISHING: &str =
    "the station app is still finishing the last picture: try again in a moment";

fn error_of(v: &Value) -> &str {
    v["send"]["error"].as_str().unwrap_or("")
}

async fn stop(t: &T) {
    let (c, v) = post(&t.rs, "/api/sstv/stop", json!({})).await;
    assert_eq!((c, v), (200, json!({ "stopped": true })));
}

async fn wav_of(t: &T, id: i64, token: Option<&str>) -> u16 {
    let path = format!("/api/sstv/agent/wav/{id}");
    raw(&t.rs, token, "GET", &path, "text/plain", vec![])
        .await
        .0
}

fn held(rs: &Ours) -> Option<String> {
    rs.app.radio.hub().unwrap().held_reason(true)
}

// ── a "done" is the radio's word only from an app that waited ──────────────────────────────────────────────────

safety!(a_done_from_an_app_that_did_not_wait_is_not_believed, {
    for version in ["1.14.11", "0.0.0-dev"] {
        let mut t = T::new().await;
        t.app = App::pair_as(&t.rs, version).await;
        t.app.says(&t.rs, None).await;
        let id = t.on_the_air().await;
        // its `T 0` was ignored, and it read PTT out of Hamlib's memory
        t.rs.rig.set(|s| s.stuck = true);
        t.app.says(&t.rs, Some((id, "done"))).await;
        soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
        assert_eq!(t.keyed(), "1", "{version}");
        t.rs.rig.set(|s| s.stuck = false);
        t.receiving_again().await;
    }
});

// ── a tune never keys beside a picture ──────────────────────────────────────────────────────────────────────────

fn second_rig(t: &T) {
    t.rs.sql(
        "CREATE TEMP TABLE r AS SELECT * FROM rigs_rigs WHERE id = 1;
         UPDATE r SET id = 2, name = 'Second radio';
         UPDATE rigs_rigs SET active = 0;
         INSERT INTO rigs_rigs SELECT * FROM r;
         DROP TABLE r;",
    );
}

safety!(no_tune_on_another_rig_while_a_picture_goes_out, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    second_rig(&t);
    let (c, v) = post(&t.rs, "/api/tune", json!({})).await;
    assert_ne!(c, 200, "{v}");
    assert_eq!(v["error"], "a tune is already running");
    assert_eq!(t.keyed(), "1", "the note of the rig that transmits");
    t.app.says(&t.rs, Some((id, "done"))).await;
    soon("the rig free", || t.holder().is_none()).await;
    soon("the note gone", || t.keyed().is_empty()).await;
    assert!(!t.rs.app.radio.tune.going(), "the picture is over");
});

safety!(the_note_of_another_radio_stays, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    // another job has noted its radio since
    w1giv_server::radio::rig_tune_jobs::keying(&t.rs.app, 2).unwrap();
    assert_eq!(t.keyed(), "1,2");
    t.app.says(&t.rs, Some((id, "done"))).await;
    soon("the rig free", || t.holder().is_none()).await;
    assert_eq!(t.keyed(), "2");
});

safety!(a_radio_left_to_the_rescue_is_noted_by_it, {
    let t = T::new().await;
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.stuck = true;
    });
    w1giv_server::radio::sstv_send::abandon(&t.rs.app, 1);
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    soon("its note", || t.keyed() == "1").await;
    assert!(!t.rs.app.radio.tune.going(), "stuck, not tuning");
    t.rs.rig.set(|s| s.stuck = false);
    t.receiving_again().await;
});

// ── a picture the app has not said is over ─────────────────────────────────────────────────────────────────────

safety!(no_next_picture_until_the_app_has_answered, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    stop(&t).await;
    assert_eq!(t.rs.rig.state().ptt, 0);
    // a poll that says nothing of the picture is no answer
    t.app.says(&t.rs, None).await;
    assert_eq!(t.refused().await, FINISHING);
    assert_eq!(t.holder().as_deref(), Some(SENDER));
    t.app.says(&t.rs, Some((id, "stopped"))).await;
    soon("the rig free", || t.holder().is_none()).await;
    t.app.says(&t.rs, None).await;
    let next = t.send().await;
    assert!(next > id);
});

safety!(an_app_that_dies_as_it_keys_is_unkeyed, {
    for stuck in [false, true] {
        let t = T::new().await;
        t.taken().await;
        stop(&t).await;
        // it keys after our unkey, and is never heard again
        let from = Instant::now();
        t.rs.rig.set(|s| {
            s.ptt = 1;
            s.stuck = stuck;
            s.said = None;
        });
        if stuck {
            soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
            t.rs.rig.set(|s| s.stuck = false);
        } else {
            soon("the unkey", || t.rs.rig.state().ptt == 0).await;
            assert!(from.elapsed() < Duration::from_secs(9));
            assert_eq!(t.holder().as_deref(), Some(SENDER), "kept meanwhile");
        }
        t.receiving_again().await;
    }
});

// An older app keys late, unkeys, reads "receiving" out of Hamlib's memory and says it has stopped.
safety!(an_answer_is_followed_by_a_reading, {
    let t = T::new().await;
    let id = t.on_the_air().await;
    stop(&t).await;
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.stuck = true;
        s.said = Some((0, Instant::now()));
    });
    t.app.says(&t.rs, Some((id, "stopped"))).await;
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    t.rs.rig.set(|s| s.stuck = false);
    t.receiving_again().await;
});

safety!(a_stop_on_a_job_not_begun_unkeys_at_once, {
    let t = T::new().await;
    t.taken().await;
    stop(&t).await;
    assert!(t.unkeys() >= 1);
});

// The app comes back after the server has stopped waiting for it, and only then keys.
safety!(an_app_that_keys_long_after_is_unkeyed_again, {
    let t = T::new().await;
    let id = t.taken().await;
    stop(&t).await;
    free(&t.rs).await;
    let before = t.unkeys();
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.said = None;
    });
    let v = t.app.says(&t.rs, Some((id, "playing"))).await;
    assert_eq!(v["cancel"].as_i64(), Some(id), "{v}");
    soon("the unkey", || t.rs.rig.state().ptt == 0).await;
    assert!(t.unkeys() > before);
    t.receiving_again().await;
});

safety!(a_picture_this_server_never_sent_is_cancelled, {
    let t = T::new().await;
    let v = t.app.says(&t.rs, Some((999, "playing"))).await;
    assert_eq!(v["cancel"].as_i64(), Some(999), "{v}");
    assert_eq!(t.refused().await, FINISHING);
});

safety!(an_app_that_is_playing_gets_no_job, {
    let t = T::new().await;
    t.send().await;
    let v = t.app.says(&t.rs, Some((999, "playing"))).await;
    assert!(v.get("job").is_none(), "{v}");
    assert_eq!(v["cancel"].as_i64(), Some(999), "{v}");
});

safety!(the_rig_is_kept_until_the_unkey_is_answered, {
    let t = T::new().await;
    t.on_the_air().await;
    t.rs.rig.rule("T", How::Slow(1500), 1);
    let look = async {
        soon("the unkey sent", || t.unkeys() > 0).await;
        assert_eq!(t.holder().as_deref(), Some(SENDER));
    };
    let ((), ()) = tokio::join!(stop(&t), look);
});

// ── the job and the log ────────────────────────────────────────────────────────────────────────────────────────

safety!(alone no_note_no_job, {
    let t = T::new().await;
    t.send().await;
    let lock = t.lock_the_log();
    let v = tokio::time::timeout(Duration::from_secs(20), t.app.says(&t.rs, None))
        .await
        .expect("the poll waited too long");
    assert!(v.get("job").is_none(), "{v}");
    drop(lock);
    let v = until(&t.rs, "the end of it", |v| v["send"]["state"] == "error").await;
    assert_eq!(error_of(&v), "the log is busy");
    free(&t.rs).await;
    assert_eq!((t.unkeys(), t.keyed().as_str()), (0, ""), "nothing was keyed");
});

safety!(alone a_busy_log_does_not_hold_the_apps_poll, {
    let t = T::new().await;
    let id = t.taken().await;
    let lock = t.lock_the_log();
    tokio::time::timeout(Duration::from_secs(20), t.app.says(&t.rs, Some((id, "playing"))))
        .await
        .expect("the poll waited for the log");
    assert_eq!(t.state().await["send"]["state"], "playing");
    drop(lock);
    soon("the row", || {
        t.rs.text("SELECT state FROM sstv_images WHERE dir = 'tx'") == "playing"
    })
    .await;
});

// The app says "done" of a picture in the very poll that finds it may no longer go out: the ending stands.
safety!(an_ending_the_app_reports_is_not_lost, {
    let t = T::new().await;
    let id = t.send().await;
    t.rs.sql("UPDATE state SET v = '' WHERE k = 'operator.ack'");
    t.app.says(&t.rs, Some((id, "done"))).await;
    soon("the row", || {
        t.rs.text("SELECT state FROM sstv_images WHERE dir = 'tx'") == "sent"
    })
    .await;
});

safety!(a_picture_is_numbered_after_its_row, {
    let t = T::new().await;
    t.rs.sql("INSERT INTO sstv_images (id, at, dir, mode, width, height, lines, png) VALUES (40, '2025-01-01T00:00:00.000Z', 'rx', 'M2', 1, 1, 1, x'00')");
    assert_eq!(t.send().await, 41);
});

// ── what is asked before a picture, and again as it is handed over ─────────────────────────────────────────────

safety!(a_radio_that_cannot_say_whether_it_transmits_gets_nothing, {
    let t = T::new().await;
    t.rs.rig.rule("t", How::Refuse(-11), 0);
    assert_eq!(
        t.refused().await,
        "could not tell whether the radio is transmitting, so nothing was sent"
    );
});

safety!(a_picture_goes_out_in_usb_or_fm_only, {
    let t = T::new().await;
    t.rs.rig.set(|s| s.mode = "LSB".into());
    let why = t.refused().await;
    assert!(why.starts_with("the radio is in LSB:"), "{why}");
});

safety!(wsjtx_is_stopped_first, {
    let t = T::new().await;
    let mut on = idle();
    on.tx_enabled = true;
    // it keeps saying Enable Tx is on whatever it is told
    t.rs.connect(&on).await;
    let say = async {
        for _ in 0..80 {
            t.rs.wsjtx.send(&status(&on));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let (why, ()) = tokio::join!(t.refused(), say);
    assert!(why.contains("still set to transmit"), "{why}");
});

safety!(the_file_needs_leave_and_a_token, {
    let t = T::new().await;
    let id = t.send().await;
    assert_eq!(wav_of(&t, id, Some(&t.app.token)).await, 200);
    assert_eq!(wav_of(&t, id, None).await, 401);
    t.rs.sql("UPDATE state SET v = '' WHERE k = 'operator.ack'");
    assert_eq!(wav_of(&t, id, Some(&t.app.token)).await, 404);
});

fn license(rs: &Ours, class: &str) {
    let dir = std::path::Path::new(&rs.db).parent().unwrap();
    std::fs::write(
        dir.join("settings.json"),
        json!({ "values": { "W1GIV_LICENSE_CLASS": class } }).to_string(),
    )
    .unwrap();
}

safety!(a_license_file_that_broke_hands_no_picture_over, {
    let rs = ours(&[("W1GIV_LICENSE_CLASS", "")], "").await;
    license(&rs, "extra");
    let app = App::pair(&rs).await;
    let (c, v) = post(&rs, "/api/sstv/on", json!({})).await;
    assert_eq!(c, 200, "{v}");
    app.says(&rs, None).await;
    let (c, v) = post(&rs, "/api/sstv/send", card("M2")).await;
    assert_eq!(c, 200, "{v}");
    let dir = std::path::Path::new(&rs.db).parent().unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"values":{"W1GIV_LIC"#).unwrap();
    let v = app.says(&rs, None).await;
    assert!(v.get("job").is_none(), "{v}");
    let v = get(&rs, "/api/sstv").await;
    assert!(error_of(&v).contains("cannot be read"), "{v}");
});

safety!(the_license_is_asked_again_as_the_job_is_handed_over, {
    let rs = ours(&[("W1GIV_LICENSE_CLASS", "")], "").await;
    license(&rs, "extra");
    let app = App::pair(&rs).await;
    let (c, v) = post(&rs, "/api/sstv/on", json!({})).await;
    assert_eq!(c, 200, "{v}");
    app.says(&rs, None).await;
    let (c, v) = post(&rs, "/api/sstv/send", card("M2")).await;
    assert_eq!(c, 200, "{v}");
    license(&rs, "technician");
    let v = app.says(&rs, None).await;
    assert!(v.get("job").is_none(), "{v}");
    let v = get(&rs, "/api/sstv").await;
    assert!(error_of(&v).contains("97."), "{v}");
});

safety!(a_radio_gone_off_is_not_handed_the_job, {
    let t = T::with(&[("RIGS_POLL_MS", "100")], "").await;
    t.send().await;
    t.rs.rig.rule("f", How::Refuse(-5), 0);
    until(&t.rs, "the watcher to see it", |v| v["rig"].is_null()).await;
    let v = t.app.says(&t.rs, None).await;
    assert!(v.get("job").is_none(), "{v}");
    assert_eq!(
        error_of(&t.state().await),
        "the radio is off or not answering"
    );
});

safety!(our_own_picture_is_not_listened_to, {
    let t = T::new().await;
    t.send().await;
    let (c, v) = t.app.audio(&t.rs, &[0; 1200]).await;
    assert_eq!((c, v), (200, json!({ "took": 0 })));
});

// The Stop comes while the request's body is still on its way: it counts from when the request came in.
safety!(a_stop_while_the_request_arrives_stops_it, {
    let t = T::new().await;
    let body = card("M2").to_string();
    let host = t.rs.base.trim_start_matches("http://").to_string();
    let mut s = std::net::TcpStream::connect(&host).unwrap();
    write!(
        s,
        "POST /api/sstv/send HTTP/1.1\r\nhost: {host}\r\nx-w1giv: 1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        body.len(),
        &body[..10]
    )
    .unwrap();
    // the headers are in once the server has read them: it answers another request on the same runtime after them
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (c, v) = post(&t.rs, "/api/sstv/stop", json!({})).await;
    assert_eq!((c, v), (200, json!({ "stopped": false })));
    s.write_all(&body.as_bytes()[10..]).unwrap();
    let answer = tokio::task::spawn_blocking(move || {
        let mut a = String::new();
        s.read_to_string(&mut a).unwrap();
        a
    })
    .await
    .unwrap();
    assert!(
        answer.contains("transmitting was stopped before the picture went out"),
        "{answer}"
    );
});

// ── switching over and back ────────────────────────────────────────────────────────────────────────────────────

safety!(
    switching_on_holds_wsjtx_and_switching_back_holds_it_until_the_picture_is_off,
    {
        let t = T::new().await;
        assert_eq!(held(&t.rs).as_deref(), Some(HOLD));
        t.on_the_air().await;
        // what Halt's answer goes by
        assert!(picture_on_air(&t.rs.app));
        t.rs.rig.rule("T", How::Slow(1500), 1);
        let off = post(&t.rs, "/api/sstv/off", json!({}));
        let look = async {
            soon("the unkey sent", || t.unkeys() > 0).await;
            assert_eq!(held(&t.rs).as_deref(), Some(HOLD));
            // the picture is ended, and the app has not answered for it yet: it may still key
            until(&t.rs, "the picture ended", |v| {
                v["send"]["state"] != "playing"
            })
            .await;
            tokio::time::sleep(Duration::from_millis(5000)).await;
            assert_eq!(held(&t.rs).as_deref(), Some(HOLD));
            // the rig is still held, for the app's answer only: the radio has said it receives
            assert_eq!(t.rs.app.radio.holder(1).as_deref(), Some(SENDER));
            assert!(!picture_on_air(&t.rs.app));
        };
        let ((c, v), ()) = tokio::join!(off, look);
        assert_eq!(c, 200, "{v}");
        assert_ne!(held(&t.rs).as_deref(), Some(HOLD));
    }
);

safety!(a_switch_that_fails_holds_nothing, {
    let rs = ours(&[], "").await;
    rs.rig.rule("F", How::Refuse(-1), 0);
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let (c, v) = post(&rs, "/api/sstv/on", json!({ "band": "20m" })).await;
        assert_eq!(c, 422, "{v}");
        let why = v["error"].as_str().unwrap();
        if why.starts_with("the radio could not be set") {
            break;
        }
        // the watcher has not heard the radio yet
        assert!(Instant::now() < end, "{why}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(held(&rs), None);
});

safety!(a_radio_that_does_not_answer_is_not_switched, {
    let rs = ours(&[("RIGS_POLL_MS", "100")], "").await;
    rs.rig.rule("f", How::Refuse(-5), 0);
    until(&rs, "the watcher to see it", |v| v["rig"].is_null()).await;
    let (c, v) = post(&rs, "/api/sstv/on", json!({ "band": "20m" })).await;
    assert_eq!(c, 422, "{v}");
    assert_eq!(
        v["error"],
        "the radio does not answer, so nothing was changed"
    );
    assert_eq!(rs.rig.count("F 14230000"), 0);
});

safety!(switching_band_keeps_where_it_came_from, {
    let t = T::new().await;
    let (c, v) = post(&t.rs, "/api/sstv/on", json!({ "band": "40m" })).await;
    assert_eq!(c, 200, "{v}");
    let (c, v) = post(&t.rs, "/api/sstv/off", json!({})).await;
    assert_eq!(c, 200, "{v}");
    assert_eq!(t.rs.rig.state().freq, 14_074_000);
});

safety!(switching_on_drops_what_was_planned_for_wsjtx, {
    let rs = ours(&[("RIGS_POLL_MS", "100")], "").await;
    // the radio is where SSTV puts it already: nothing is moved, so only the switching itself drops what was planned
    rs.rig.set(|s| {
        s.freq = 14_230_000;
        s.mode = "PKTUSB".into();
    });
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let v = get(&rs, "/api/rigs/1/state").await;
        if v["freq"].as_f64() == Some(14_230_000.0) && v["mode"] == "PKTUSB" {
            break;
        }
        assert!(Instant::now() < end, "the watcher never heard it: {v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    rs.connect(&idle()).await;
    assert_eq!(rs.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    let (c, v) = post(
        &rs,
        "/api/wsjtx/freetext",
        json!({ "text": "CQ N0CALL", "send": true }),
    )
    .await;
    assert_eq!(c, 200, "{v}");
    assert!(!rs.view().await["instances"][0]["run"].is_null());
    // (no status from WSJT-X from here on: only the switching itself can end the run at once)
    let (c, v) = post(&rs, "/api/sstv/on", json!({ "band": "20m" })).await;
    assert_eq!(c, 200, "{v}");
    let v = rs.view().await;
    assert!(v["instances"][0]["run"].is_null(), "{v}");
});

// ── a key command the app never had an answer to ────────────────────────────────────────────────────────────────

/// What the station app says then (`crates/station/src/agent.rs`).
const LOST: &str = "the radio did not key (rigctld), and the key command got no answer: it is not sure the radio stays on receive";

async fn says_lost(t: &T, id: i64) {
    let (c, v) = t
        .app
        .poll(
            &t.rs,
            json!({ "listening": true, "canPlay": true, "playing": { "id": id, "state": "error", "error": LOST } }),
        )
        .await;
    assert_eq!(c, 200, "{v}");
}

/// The radio says it receives every time, and still goes to the rescue (slowed, so that it can be seen there).
async fn rescued(t: &T) {
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    soon("the rig free", || t.holder().is_none()).await;
    soon("the note gone", || t.keyed().is_empty()).await;
    assert!(!t.rs.app.radio.tune.going(), "nothing blocks a tune");
}

safety!(a_lost_key_command_goes_to_the_rescue, {
    let t = T::new().await;
    let id = t.taken().await;
    t.rs.rig.rule("T 0", How::Slow(700), 0);
    says_lost(&t, id).await;
    rescued(&t).await;
    // the app says it again with every poll
    let unkeys = t.unkeys();
    says_lost(&t, id).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!((t.unkeys(), t.holder()), (unkeys, None), "once only");
});

safety!(a_lost_key_command_said_after_a_stop_goes_to_the_rescue, {
    let t = T::new().await;
    let id = t.taken().await;
    t.rs.rig.rule("T 0", How::Slow(700), 0);
    stop(&t).await;
    says_lost(&t, id).await;
    rescued(&t).await;
});

safety!(
    a_lost_key_command_said_after_the_rig_was_let_go_goes_to_the_rescue,
    {
        let t = T::new().await;
        let id = t.taken().await;
        stop(&t).await;
        // the app's time to answer runs out
        soon("the rig free", || t.holder().is_none()).await;
        t.rs.rig.rule("T 0", How::Slow(700), 0);
        says_lost(&t, id).await;
        rescued(&t).await;
    }
);
