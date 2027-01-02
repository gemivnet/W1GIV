//! Halt and Stop CQ: what they end, and that nothing holds them up. A made-up WSJT-X and a fake rigctld on 127.0.0.1.
//! Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::fake_rig::How;
use sides::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

/// Stop CQ halts everything a Halt does: morse stops, nothing asked earlier is keyed, and a raised power goes back at
/// once. "Stop auto TX" leaves what is on the air alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_cq_stops_what_a_halt_stops_and_stop_auto_tx_does_not() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    send_cw(&o).await;
    let gate = o.app.radio.gate.seen();
    ok(&o, "/api/wsjtx/halt", json!({"autoOnly": true})).await;
    o.sent(HALT, 1).await;
    ticks(&o, 3).await;
    assert_eq!(count_cmd(&o, "\\stop_morse"), 0, "{:?}", sets(&o));
    assert_eq!(o.app.radio.gate.seen(), gate, "Stop auto TX moved the gate");
    ok(&o, "/api/wsjtx/stop-cq", json!({})).await;
    until_cmd(&o, "\\stop_morse", 1).await;
    assert!(o.app.radio.gate.seen() > gate);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_cq_puts_a_raised_power_back_at_once() {
    if skip() {
        return;
    }
    // one in force from before a restart, and the once-a-second look so far off that only the Halt's own can do it
    let boosted = r#"{"rid":1,"from":29,"to":50,"level":0.29,"raised":0.5,"inst":"w","dx":"K1ABC","band":"20M","at":1}"#;
    let before =
        format!("INSERT OR REPLACE INTO state (k, v) VALUES ('wsjtx.boosted', '{boosted}')");
    let o = ours(&[("W1GIV_BOOST_TICK_MS", "3600000")], &before).await;
    o.rig.set(|r| {
        r.levels.insert("RFPOWER".into(), "0.5".into());
    });
    o.connect(&idle()).await;
    ticks(&o, 2).await;
    assert_eq!(count_cmd(&o, "L RFPOWER"), 0);
    ok(&o, "/api/wsjtx/stop-cq", json!({})).await;
    until_cmd(&o, "L RFPOWER 0.290", 1).await;
}

/// A listener that hangs holds up neither Halt Tx nor the radio's own stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listener_that_hangs_holds_up_nothing_that_stops_the_radio() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    send_cw(&o).await;
    let (go, wait) = mpsc::channel::<()>();
    let told = Arc::new(Mutex::new(vec![]));
    let (wait, keep) = (Mutex::new(wait), told.clone());
    hub(&o).on_halt(Arc::new(move |why: &str| {
        keep.lock().unwrap().push(why.to_string());
        // until the test has seen the Halt go out
        let _ = wait
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(60));
    }));
    let (client, url) = (o.client.clone(), format!("{}/api/wsjtx/halt", o.base));
    let asked = tokio::spawn(async move {
        client
            .post(url)
            .header("x-w1giv", "1")
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .map(|r| r.status().as_u16())
    });
    o.sent(HALT, 1).await;
    until_cmd(&o, "\\stop_morse", 1).await;
    wait_for("the listener", || !told.lock().unwrap().is_empty()).await;
    assert!(
        !asked.is_finished(),
        "the listener was not the one waited on"
    );
    go.send(()).unwrap();
    assert_eq!(asked.await.unwrap().unwrap(), 200);
    assert_eq!(*told.lock().unwrap(), ["Halt pressed"]);
}

/// A Halt counts the moment its headers are in: a click that was on its way is refused, whatever the body does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_counts_on_its_headers() {
    if skip() {
        return;
    }
    // the body is waited for so long that only the headers can have counted it
    let o = heard(&[("W1GIV_HALT_BODY_WAIT_MS", "600000")]).await;
    let body = r#"{"seq":1}"#;
    let click = headers(&o, "/api/wsjtx/reply", body.len()).await;
    let presses = hub(&o).test_presses();
    let stop = headers(&o, "/api/wsjtx/halt", 2).await;
    let h = hub(&o);
    wait_for("the Halt to count", || h.test_presses() > presses).await;
    assert_eq!(o.count(HALT), 0, "the Halt went before its body");
    let said = finish(click, body).await;
    assert!(said.contains("422") && said.contains("Halt"), "{said}");
    assert_eq!(o.count(REPLY), 0);
    let said = finish(stop, "{}").await;
    assert!(said.starts_with("HTTP/1.1 200"), "{said}");
    o.sent(HALT, 1).await;
}

/// The hub's own `halt`, as other parts of the server call it, is counted too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_from_inside_the_server_is_counted_and_told_to_the_listeners() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    let told = Arc::new(Mutex::new(0));
    let keep = told.clone();
    hub(&o).on_halt(Arc::new(move |_: &str| *keep.lock().unwrap() += 1));
    let before = hub(&o).test_presses();
    let h = hub(&o);
    tokio::task::spawn_blocking(move || {
        let _ = h.halt(false);
    })
    .await
    .unwrap();
    assert_eq!(hub(&o).test_presses(), before + 1);
    assert_eq!(*told.lock().unwrap(), 1);
}

/// With no WSJT-X linked, a Halt that ended CW answers that it did; one the radio did not take says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_wsjtx_a_halt_answers_for_what_it_stopped_as_the_typescript_does() {
    if skip() {
        return;
    }
    for refused in [false, true] {
        let (ts, rs) = (theirs(&[], "").await, ours(&[], "").await);
        let mut answers = vec![];
        for o in [&*ts, &*rs] {
            send_cw(o).await;
            if refused {
                o.rig.rule("\\stop_morse", How::Refuse(-9), 0);
            }
            let auto = post(o, "/api/wsjtx/halt", json!({"autoOnly": true})).await;
            let full = halt(o).await;
            answers.push([auto, full]);
        }
        assert_eq!(answers[1], answers[0], "refused {refused}");
        assert_eq!(answers[1][0].0, 422);
        assert_eq!(answers[1][1].0, if refused { 422 } else { 200 });
    }
}

/// A picture going out keeps the answer until the radio is back, and says so when it never is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_wsjtx_a_halt_waits_for_a_picture_to_end() {
    if skip() {
        return;
    }
    for ends in [true, false] {
        // where the picture ends, a wait no stall of this machine can use up
        let wait = [("W1GIV_PICTURE_WAIT_MS", "600000")];
        let o = ours(if ends { &wait[..] } else { &[] }, "").await;
        let lease = w1giv_server::radio::acquire(&o.app, 1, "the SSTV sender").unwrap();
        let h = hub(&o);
        // told after the Halt has looked whether a picture is going out
        let looked = Arc::new(AtomicBool::new(false));
        let told = looked.clone();
        h.on_halt(Arc::new(move |_: &str| told.store(true, Ordering::SeqCst)));
        let (client, url) = (o.client.clone(), format!("{}/api/wsjtx/halt", o.base));
        let asked = tokio::spawn(async move {
            let r = client
                .post(url)
                .header("x-w1giv", "1")
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        });
        wait_for("the Halt", || looked.load(Ordering::SeqCst)).await;
        if ends {
            nap(300).await;
            if asked.is_finished() {
                panic!("it did not wait for the picture: {:?}", asked.await);
            }
            drop(lease);
            let (s, t) = asked.await.unwrap();
            assert_eq!(s, 200, "{t}");
        } else {
            let (s, t) = asked.await.unwrap();
            assert_eq!(s, 422, "{t}");
            assert!(t.contains("did not confirm"), "{t}");
            drop(lease);
        }
    }
}

/// After a Halt nothing more is halted than asked: a WSJT-X that is not sending gets the one Halt Tx.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_repeats_go_only_to_what_is_still_on_and_not_past_a_new_call() {
    if skip() {
        return;
    }
    // a click on a station calls it, as a free text does
    let o = heard(&[]).await;
    say(&o, &on(|s| s.tx_enabled = true)).await;
    halt(&o).await;
    // the Halt itself has arrived: what comes after it is a repeat
    o.sent(HALT, 1).await;
    let halts = o.count(HALT);
    assert_eq!(click(&o, 1).await.0, 200);
    say(&o, &on(|s| s.tx_enabled = true)).await;
    ticks(&o, 4).await;
    assert_eq!(o.count(HALT), halts, "a repeat cut off the click");
    let o = heard(&[]).await;
    halt(&o).await;
    o.sent(HALT, 1).await;
    // past both repeats (400 and 1200 ms)
    ticks(&o, 4).await;
    assert_eq!(o.count(HALT), 1, "repeated to one that is off");
    let on_air = on(|s| s.tx_enabled = true);
    say(&o, &on_air).await;
    halt(&o).await;
    o.sent(HALT, 2).await;
    let halts = o.count(HALT);
    let (s, t) = post(
        &o,
        "/api/wsjtx/freetext",
        json!({"text": "K1ABC N0CALL", "send": true}),
    )
    .await;
    assert_eq!(s, 200, "{t}");
    say(&o, &on_air).await;
    ticks(&o, 4).await;
    assert_eq!(o.count(HALT), halts, "a repeat cut off the new call");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_repeats_go_to_what_stays_on() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    halt(&o).await;
    o.sent(HALT, 3).await;
}

/// A click, then: the answer's check 300 ms later asks the station app to press Enable Tx; a Halt ends that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_drops_the_press_of_enable_tx_and_its_check() {
    if skip() {
        return;
    }
    for (stop, wait) in [(false, 2), (true, 2), (true, 0)] {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        // their report to us: a click on it is answered and then checked for Enable Tx
        say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
        fresh_slot().await;
        give(&o, &decode_at("N0CALL K1ABC -07", -7, 2200.0)).await;
        assert_eq!(click(&o, 1).await.0, 200);
        // wait 2: the check has made the press; 0: it is still to come
        if wait > 0 {
            let h = hub(&o);
            wait_for("the press", || h.test_asked().1).await;
        }
        if stop {
            halt(&o).await;
        }
        ticks(&o, 2).await;
        let told = poll(&o).await;
        assert_eq!(
            told["enableTx"] == true,
            !stop,
            "stop {stop} wait {wait}: {told}"
        );
    }
}

/// A station that answers after a Halt is not answered by itself; without one it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_answer_after_a_halt_is_left_alone() {
    if skip() {
        return;
    }
    for stop in [false, true] {
        let o = heard(&[]).await;
        assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
        assert_eq!(click(&o, 1).await.0, 200);
        o.sent(REPLY, 1).await;
        say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
        if stop {
            halt(&o).await;
        }
        let replies = o.count(REPLY);
        give(&o, &decode_at("N0CALL K1ABC -11", -7, 2200.0)).await;
        ticks(&o, 3).await;
        assert_eq!(
            o.count(REPLY) > replies,
            !stop,
            "stop {stop}: {:?}",
            o.view().await
        );
    }
}

/// A move of the Tx frequency still asked of the station app is dropped by a Halt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_drops_a_move_of_the_tx_frequency() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    busy_band(&o).await;
    let clicked = posting(&o, "/api/wsjtx/reply", json!({"seq": 1}));
    until_move(&o).await;
    halt(&o).await;
    assert!(!hub(&o).test_asked().0, "the move is still asked for");
    let told = poll(&o).await;
    assert!(told.get("txDf").is_none(), "{told}");
    assert_eq!(clicked.await.unwrap().0, 200);
}

/// Every press is kept with what it named and what came of it, and a Halt with what sent it. None waits for the log:
/// here another writer holds it from before the first press until after the Halt has gone out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_pressed_is_kept_and_a_held_log_holds_up_no_halt() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    let held = rusqlite::Connection::open(&o.db).unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    ok(
        &o,
        "/api/wsjtx/press",
        json!({"call": "K1ABC", "message": "CQ K1ABC FN42", "why": "the list had just moved"}),
    )
    .await;
    assert_ne!(click(&o, 999).await.0, 200);
    let started = std::time::Instant::now();
    ok(&o, "/api/wsjtx/halt", json!({"by": "button"})).await;
    o.sent(HALT, 1).await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "the Halt waited {:?}",
        started.elapsed()
    );
    held.execute_batch("ROLLBACK").unwrap();
    let kept = || {
        o.text(
            "SELECT group_concat(kind || '/' || call || '/' || source || '/' || result, '; ')
             FROM (SELECT * FROM digital_actions WHERE kind <> 'notice' ORDER BY id)",
        )
    };
    wait_for("the presses in the log", || kept().contains("halt/")).await;
    let k = kept();
    assert!(
        k.starts_with("lost/K1ABC//the list had just moved; click///refused: "),
        "{k}"
    );
    // the repeats of a Halt are not lines of their own
    assert!(k.ends_with("; halt//button/at once"), "{k}");
}

/// A click that goes out names its station, and a notice is kept once however often the page is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_that_goes_out_and_each_notice_are_kept_once() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    fresh_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    assert_eq!(click(&o, 1).await.0, 200);
    o.sent(REPLY, 1).await;
    ok(&o, "/api/wsjtx/halt", json!({"by": "Esc"})).await;
    let all = || o.text("SELECT count(*) FROM digital_actions WHERE kind = 'halt'");
    wait_for("the Halt in the log", || all() == "1").await;
    ticks(&o, 3).await;
    let view = o.view().await;
    let inst = &view["instances"][0];
    assert_eq!(
        o.text("SELECT call || ' ' || (result <> '') || ' ' || instance FROM digital_actions WHERE kind = 'click'"),
        format!("K1ABC 1 {}", inst["id"].as_str().unwrap())
    );
    let notices = inst["notices"].as_array().map_or(0, Vec::len);
    assert_eq!(
        o.text("SELECT count(*) FROM digital_actions WHERE kind = 'notice'"),
        notices.to_string()
    );
}
