//! SSTV: a radio that may key late, a station app that never answers, and CW beside a picture. Against this server with
//! its real WSJT-X link and a fake rigctld. Only 127.0.0.1.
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
use sides::fake_rig::{FakeRig, How};
use sides::*;
use std::time::{Duration, Instant};
use w1giv_server::radio::sstv_send::picture_on_air;
use w1giv_server::radio::{keying, shutdown, unconfirmed};

/// What the station app says when its `T 1` was never answered (`crates/station/src/agent.rs`).
const LOST: &str = "the radio did not key (rigctld), and the key command got no answer: it is not sure the radio stays on receive";
const NOBODY: &str = "no WSJT-X is linked now";

async fn stop(t: &T) {
    let (c, v) = post(&t.rs, "/api/sstv/stop", json!({})).await;
    assert_eq!((c, v), (200, json!({ "stopped": true })));
}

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

async fn halt(t: &T) -> (u16, Value) {
    post(&t.rs, "/api/wsjtx/halt", json!({})).await
}

fn stuck(t: &T) -> bool {
    !t.rs.app.radio.tune.stuck().is_empty()
}

/// The radio has said it receives after a picture ended here; the app is still silent.
async fn off_the_air(t: &T) {
    soon("the radio's word", || !picture_on_air(&t.rs.app)).await;
}

async fn late_watch() -> T {
    T::with(&[("W1GIV_LATE_MS", "8000")], "").await
}

/// The rescue has let go of the radio, which said it receives, and only now does the radio key.
async fn keys_late_and_is_unkeyed(t: &T) {
    soon("the rescue done", || !stuck(t)).await;
    assert_eq!(t.holder().as_deref(), Some(RESCUER), "watched meanwhile");
    assert!(keying(&t.rs.app).is_some(), "it counts as a job that keys");
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.said = None;
    });
    soon_within(Duration::from_secs(10), || t.rs.rig.state().ptt == 0).await;
    t.receiving_again().await;
}

// ── a key command with no answer: the late watch ───────────────────────────────────────────────────────────────

safety!(a_key_command_lost_as_the_picture_ends_is_watched_for, {
    let t = late_watch().await;
    let id = t.taken().await;
    t.rs.rig.rule("T 0", How::Slow(700), 0);
    says_lost(&t, id).await;
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    keys_late_and_is_unkeyed(&t).await;
});

safety!(
    a_key_command_lost_said_after_the_rig_was_let_go_is_watched_for,
    {
        let t = late_watch().await;
        let id = t.taken().await;
        stop(&t).await;
        soon("the rig free", || t.holder().is_none()).await;
        t.rs.rig.rule("T 0", How::Slow(700), 0);
        says_lost(&t, id).await;
        soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
        keys_late_and_is_unkeyed(&t).await;
    }
);

safety!(
    a_key_command_lost_said_while_the_rescue_is_at_it_is_watched_for,
    {
        let t = late_watch().await;
        let id = t.on_the_air().await;
        t.rs.rig.set(|s| s.stuck = true);
        stop(&t).await;
        soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
        says_lost(&t, id).await;
        t.rs.rig.set(|s| s.stuck = false);
        keys_late_and_is_unkeyed(&t).await;
    }
);

// The report comes between the look at the picture and its being forgotten: the log is kept busy there.
safety!(alone a_key_command_lost_said_as_the_rig_is_let_go_is_watched_for, {
    let t = late_watch().await;
    let id = t.taken().await;
    stop(&t).await;
    off_the_air(&t).await;
    let lock = t.lock_the_log();
    t.app.says(&t.rs, Some((id, "stopped"))).await;
    // past the last reading, into the write of the note
    tokio::time::sleep(Duration::from_millis(2000)).await;
    says_lost(&t, id).await;
    drop(lock);
    soon("the rescue", || t.holder().as_deref() == Some(RESCUER)).await;
    keys_late_and_is_unkeyed(&t).await;
});

// ── a station app that never answers, and Halt ─────────────────────────────────────────────────────────────────

safety!(a_halt_after_a_stop_with_a_dead_app_says_nothing_false, {
    let t = T::new().await;
    t.on_the_air().await;
    stop(&t).await;
    off_the_air(&t).await;
    assert_eq!(t.holder().as_deref(), Some(SENDER), "kept for the app");
    assert!(!unconfirmed(&t.rs.app));
    // "Stop auto TX" has nothing to stop: no picture is on the air
    let (c, v) = post(&t.rs, "/api/wsjtx/halt", json!({ "autoOnly": true })).await;
    assert_eq!(c, 422, "{v}");
    assert!(v["error"].as_str().unwrap().starts_with(NOBODY), "{v}");
    // and Halt is answered at once, with no warning
    let (c, v) = halt(&t).await;
    assert_eq!((c, v), (200, json!({ "ok": true })));
    assert_eq!(t.holder().as_deref(), Some(SENDER), "kept for the app");
});

safety!(a_halt_in_mid_picture_with_a_dead_app_is_answered_ok, {
    let t = T::new().await;
    t.on_the_air().await;
    let (c, v) = halt(&t).await;
    assert_eq!((c, v), (200, json!({ "ok": true })));
    assert_eq!(t.rs.rig.state().ptt, 0);
    assert_eq!(t.holder().as_deref(), Some(SENDER), "kept for the app");
});

safety!(a_late_key_is_not_called_off_while_it_is_being_unkeyed, {
    let t = T::new().await;
    t.on_the_air().await;
    stop(&t).await;
    off_the_air(&t).await;
    let before = t.unkeys();
    t.rs.rig.rule("T 0", How::Slow(1200), 1);
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.said = None;
    });
    soon("the unkey sent", || t.unkeys() > before).await;
    assert!(picture_on_air(&t.rs.app));
    assert!(unconfirmed(&t.rs.app));
    off_the_air(&t).await;
    assert_eq!(t.rs.rig.state().ptt, 0);
});

// The app says its key command was lost after the radio had said it receives: the rescue has not begun yet.
safety!(
    a_lost_key_command_is_not_called_off_before_the_rescue_has_it,
    {
        let t = T::new().await;
        let id = t.taken().await;
        stop(&t).await;
        off_the_air(&t).await;
        says_lost(&t, id).await;
        assert!(picture_on_air(&t.rs.app));
        assert!(unconfirmed(&t.rs.app) || stuck(&t));
    }
);

// ── a second unkey while the first is still at it ──────────────────────────────────────────────────────────────

safety!(no_second_unkey_for_a_picture_that_is_still_waited_for, {
    let t = T::new().await;
    let id = t.taken().await;
    stop(&t).await;
    off_the_air(&t).await;
    let before = t.unkeys();
    let v = t.app.says(&t.rs, Some((id, "playing"))).await;
    assert_eq!(v["cancel"].as_i64(), Some(id), "{v}");
    t.app.says(&t.rs, Some((id, "stopped"))).await;
    // (over a second after the app's word: a second unkey would have gone long ago)
    soon("the rig free", || t.holder().is_none()).await;
    assert_eq!(t.unkeys(), before, "{:?}", t.rs.rig.commands());
});

safety!(
    an_app_that_keyed_while_waited_for_and_again_after_is_unkeyed,
    {
        let t = T::new().await;
        let id = t.taken().await;
        stop(&t).await;
        off_the_air(&t).await;
        t.app.says(&t.rs, Some((id, "playing"))).await;
        soon("the rig free", || t.holder().is_none()).await;
        t.rs.rig.set(|s| {
            s.ptt = 1;
            s.said = None;
        });
        t.app.says(&t.rs, Some((id, "playing"))).await;
        soon_within(Duration::from_secs(10), || t.rs.rig.state().ptt == 0).await;
        t.receiving_again().await;
    }
);

// ── the wait for the app, and a server stop during it ──────────────────────────────────────────────────────────

safety!(an_app_that_may_still_key_is_given_its_ten_seconds, {
    let t = T::new().await;
    t.on_the_air().await;
    let from = Instant::now();
    stop(&t).await;
    soon("the rig free", || t.holder().is_none()).await;
    // the two looks before the wait, the wait, and the two after it (about 13 s; with 9 s of waiting, 12)
    let took = from.elapsed();
    assert!(took >= Duration::from_millis(12_600), "{took:?}");
});

safety!(
    the_note_stays_when_the_server_stops_before_the_app_has_answered,
    {
        let t = T::new().await;
        t.on_the_air().await;
        stop(&t).await;
        off_the_air(&t).await;
        let app = t.rs.app.clone();
        tokio::task::spawn_blocking(move || shutdown(&app, Duration::from_secs(10)))
            .await
            .unwrap();
        soon("the rig let go", || t.holder().is_none()).await;
        assert_eq!(t.keyed(), "1", "the next start looks again");
    }
);

// ── CW and a picture ───────────────────────────────────────────────────────────────────────────────────────────

/// A second radio with a rigctld of its own.
fn another_radio(t: &T) -> FakeRig {
    let other = FakeRig::start();
    t.rs.sql(&format!(
        "CREATE TEMP TABLE r AS SELECT * FROM rigs_rigs WHERE id = 1;
         UPDATE r SET id = 2, name = 'Second radio', active = 0, rigctld = '127.0.0.1:{}';
         INSERT INTO rigs_rigs SELECT * FROM r;
         DROP TABLE r;",
        other.port
    ));
    other
}

async fn cw(t: &T, rig: i64) -> (u16, Value) {
    post(
        &t.rs,
        &format!("/api/rigs/{rig}/morse"),
        json!({ "text": "TEST" }),
    )
    .await
}

fn texts(rig: &FakeRig) -> usize {
    rig.commands()
        .iter()
        .filter(|c| c.starts_with("b "))
        .count()
}

safety!(no_cw_on_any_radio_while_a_picture_goes_out, {
    let t = T::new().await;
    t.on_the_air().await;
    let other = another_radio(&t);
    other.set(|s| s.mode = "CW".into());
    for rig in [1, 2] {
        let (c, v) = cw(&t, rig).await;
        assert_eq!(c, 400, "{rig}: {v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .starts_with("transmitting is held"),
            "{rig}: {v}"
        );
    }
    assert_eq!((texts(&t.rs.rig), texts(&other)), (0, 0));
    assert_eq!(t.rs.rig.state().ptt, 1, "the picture goes on");
});

// CW can only be sent with SSTV off. A radio that is sending it gets no picture; another radio is free to send one.
safety!(a_picture_while_cw_is_on_the_air, {
    let t = T::new().await;
    let (c, v) = post(&t.rs, "/api/sstv/off", json!({})).await;
    assert_eq!(c, 200, "{v}");
    let other = another_radio(&t);
    t.rs.rig.set(|s| s.mode = "CW".into());
    let (c, v) = cw(&t, 1).await;
    assert_eq!(c, 200, "{v}");
    assert_eq!(texts(&t.rs.rig), 1);
    t.rs.rig.set(|s| {
        s.ptt = 1;
        s.said = None;
    });
    // the same radio
    let (c, v) = post(&t.rs, "/api/sstv/on", json!({})).await;
    assert_ne!(c, 200, "{v}");
    let before = t.rs.rig.commands();
    assert!(t.refused().await.contains("Switch to SSTV first"));
    assert_eq!(t.rs.rig.state().mode, "CW", "{before:?}");
    // another one
    t.rs.sql("UPDATE rigs_rigs SET active = (id = 2)");
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let (c, v) = post(&t.rs, "/api/sstv/on", json!({})).await;
        if c == 200 {
            break;
        }
        assert!(Instant::now() < end, "{v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    t.app.says(&t.rs, None).await;
    let id = t.send().await;
    assert_eq!(t.app.says(&t.rs, None).await["job"]["id"], id);
    assert_eq!(t.rs.rig.state().ptt, 1, "the CW is not cut");
    assert_eq!(t.rs.rig.state().mode, "CW", "nor retuned");
    // the picture went to the other radio, which sends no CW
    assert_eq!(other.state().mode, "PKTUSB");
    assert_eq!(texts(&other), 0);
    let (c, v) = halt(&t).await;
    assert_eq!(c, 200, "{v}");
});
