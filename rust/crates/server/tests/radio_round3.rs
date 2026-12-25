//! What the third review found. Invented data, fake rigs on 127.0.0.1 only.
#[macro_use]
#[path = "support/radio.rs"]
mod radio;
use radio::fake_rig::{FakeRig, How};
use radio::*;
use serde_json::json;
use std::time::{Duration, Instant};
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
fn notes(o: &Ours) -> Vec<String> {
    o.hub.notes.lock().unwrap().clone()
}

// the radio at the new address cannot be read (yet takes T 0) and is on the air
safety!(a_new_address_that_cannot_be_read_is_unkeyed, {
    for how in [How::Refuse(-11), How::Silent] {
        let o = ours(&[("W1GIV_LAST_ADDRESS_MS", "3000")]).await;
        o.side.rig.set(|s| s.stuck = true);
        let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
        for c in ["T 0", "t"] {
            o.side.rig.rule(c, How::Close, 0);
        }
        let two = FakeRig::start();
        two.set(|s| s.ptt = 1);
        two.rule("t", how, 0);
        point(&o, two.port);
        assert!(until("unkeyed", 30, || two.count("T 0") > 0).await);
    }
});

// a carrier that comes on late and will not go off: said at once, not when the watch is over
safety!(a_late_carrier_that_will_not_stop_is_said_at_once, {
    let o = ours(&[]).await;
    o.side.rig.rule("T 1", How::Late(4000), 1);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    o.side.rig.set(|s| s.stuck = true);
    assert!(until("keyed", 10, || o.side.rig.state().ptt == 1).await);
    assert!(until("told", 12, || !notes(&o).is_empty()).await);
    assert!(
        notes(&o)[0].contains("If it is already off"),
        "{:?}",
        notes(&o)
    );
    assert_eq!(o.app.radio.tune.stuck(), [1]);
});

// one lost answer at the very end of the watch, on a radio that receives
safety!(one_lost_answer_at_the_end_of_the_watch_is_no_alarm, {
    let o = ours(&[("W1GIV_LATE_MS", "4000")]).await;
    o.side.rig.rule("T 1", How::Silent, 1);
    let _ = o.side.call("POST", "/api/tune", tune_body(1)).await;
    tokio::time::sleep(Duration::from_millis(3200)).await;
    o.side.rig.rule("t", How::Silent, 1);
    assert!(until("free", 30, || o.app.radio.holder(1).is_none()).await);
    assert!(notes(&o).is_empty(), "a false alarm: {:?}", notes(&o));
});

// CW at a dead old address, long over, and CW going on at the new one
safety!(new_cw_does_not_renew_a_dead_address, {
    let o = ours(&[("W1GIV_CW_STALE_MS", "1000")]).await;
    o.side.rig.set(|s| s.mode = "CW".into());
    let send = || Some(json!({"text":"E"}));
    assert_eq!(
        o.side.call("POST", "/api/rigs/1/morse", send()).await.0,
        200
    );
    for c in ["T 0", "t", "\\stop_morse"] {
        o.side.rig.rule(c, How::Close, 0);
    }
    let two = FakeRig::start();
    two.set(|s| s.mode = "CW".into());
    point(&o, two.port);
    // past the first text's estimate (8 s) and the margin (1 s)
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        o.side.call("POST", "/api/rigs/1/morse", send()).await.0,
        200
    );
    let before = o.side.rig.count("\\stop_morse");
    let a = o.app.clone();
    let e = tokio::task::spawn_blocking(move || unit::halt(&a).ended(Duration::from_secs(30)))
        .await
        .unwrap();
    assert!(e.1.is_none(), "{e:?}");
    assert!(two.count("\\stop_morse") > 0);
    assert!(
        o.side.rig.count("\\stop_morse") > before,
        "stopped once more"
    );
    assert!(!unit::unconfirmed(&o.app));
    assert!(until("dropped", 10, || st(&o, "cw.keyed") == "[]").await);
});

// a rig that was deleted: asked before it is unkeyed, and said on the page when there is nothing to ask
safety!(a_deleted_rig_s_rescue_at_the_start_asks_first, {
    // the list names a rigctld that receives
    let two = FakeRig::start();
    let before = format!(
        "INSERT OR REPLACE INTO state (k, v) VALUES ('tune.keyed', '7'), \
         ('cw.keyed', '[[7,\"127.0.0.1\",{}]]')",
        two.port
    );
    let o = ours_after(&[], &before).await;
    assert!(until("forgotten", 20, || st(&o, "tune.keyed").is_empty()).await);
    assert!(two.count("t") > 0, "never asked");
    assert_eq!(two.count("T 0"), 0);
    assert!(notes(&o).is_empty(), "{:?}", notes(&o));
});

safety!(a_deleted_rig_that_cannot_be_reached_is_said_on_the_page, {
    let o = ours(&[]).await;
    o.side
        .sql("INSERT OR REPLACE INTO state (k, v) VALUES ('tune.keyed', '7')");
    unit::rig_tune_jobs::resume_unkeying(&o.app);
    assert!(notes(&o).iter().any(|n| n.contains("has been removed")));
});
