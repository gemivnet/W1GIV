//! What a program that only says it is WSJT-X can do: a UDP sender proves nothing. Made-up packets on 127.0.0.1 and
//! 127.0.0.2, and a fake rigctld. Needs `tsx` for the seed.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use serde_json::json;
use sides::*;
use std::net::UdpSocket;
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::codec;

/// A sender on another address, which is allowed to send too.
async fn stranger(o: &Ours, addr: &str) -> UdpSocket {
    let s = UdpSocket::bind((addr, 0)).unwrap();
    let port = o.view().await["listening"]["port"].as_u64().unwrap() as u16;
    s.connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s
}

/// Waits for a Halt Tx on this socket.
fn halted(s: &UdpSocket) -> bool {
    let mut b = [0u8; 4096];
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if let Ok(n) = s.recv(&mut b)
            && n >= 12
            && u32::from_be_bytes(b[8..12].try_into().unwrap()) == HALT
        {
            return true;
        }
    }
    false
}

/// A made-up band change with auto-tune on: the radio is not on that band, so its tuner is not pressed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_band_the_radio_is_not_on_never_presses_the_tuner() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "100")], "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/tune/auto", json!({"on": true})).await;
    hub(&o).test_age_asks(120_000.0);
    say(&o, &on(|s| s.dial_hz = 7_074_000.0)).await; // the radio itself stays on 20 m
    let end = Instant::now() + Duration::from_secs(20);
    while !noted(&o, "not on 40m").await {
        assert!(Instant::now() < end, "{:?}", notes(&o.view().await));
        nap(20).await;
    }
    assert_eq!(count_cmd(&o, "G TUNE"), 0, "{:?}", sets(&o));
    assert_eq!(count_cmd(&o, "U TUNER"), 0, "{:?}", sets(&o));
}

/// While a second computer says it is WSJT-X, Enable Tx is not pressed and nothing is tuned, and the page says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_wsjtx_on_another_address_stops_every_press() {
    if skip() {
        return;
    }
    let o = ours(&[("W1GIV_AUTOTUNE_MS", "100")], "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/tune/auto", json!({"on": true})).await;
    let s = stranger(&o, "127.0.0.2").await;
    s.send(&codec::status("evil", &idle())).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !noted(&o, "Another computer (127.0.0.2)").await {
        assert!(Instant::now() < end, "{:?}", notes(&o.view().await));
        nap(20).await;
    }
    let h = hub(&o);
    say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
    fresh_slot().await;
    say(&o, &on(|s| s.dx_call = "K1ABC".into())).await;
    o.wsjtx.send(&decode_at("N0CALL K1ABC -07", -7, 2200.0));
    o.until("the decode", |v| {
        v["instances"][0]["decodes"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    })
    .await;
    assert_eq!(click(&o, 1).await.0, 200);
    wait_for("the press", || h.test_asked().1).await;
    let told = poll(&o).await;
    assert_ne!(told["enableTx"], true, "{told}");
    // a band change on the real one, with the radio on that band
    h.test_age_asks(120_000.0);
    o.rig.set(|r| r.freq = 7_074_000);
    s.send(&codec::status("evil", &idle())).unwrap();
    o.wsjtx.send(&status(&on(|s| s.dial_hz = 7_074_000.0)));
    nap(1500).await;
    assert_eq!(count_cmd(&o, "G TUNE"), 0, "{:?}", sets(&o));
}

/// A packet with WSJT-X's id from another port, and a goodbye from there, do not draw the Halt away from the real one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_heartbeat_or_goodbye_does_not_keep_the_halt_from_wsjtx() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let h = hub(&o);
    let s = stranger(&o, "127.0.0.1").await;
    let before = h.handled();
    s.send(&codec::heartbeat("w", "3.0.0")).unwrap();
    wait_for("the heartbeat", || h.handled() > before).await;
    let n = o.count(HALT);
    assert_eq!(halt(&o).await.0, 200);
    o.sent(HALT, n + 1).await;
    assert!(halted(&s), "and to the port heard last");
    // the goodbye: the list is empty, the Halt still goes out
    say(&o, &keyed()).await;
    let before = h.handled();
    let mut bye = codec::heartbeat("w", "");
    bye[8..12].copy_from_slice(&6u32.to_be_bytes());
    s.send(&bye).unwrap();
    wait_for("the goodbye", || h.handled() > before).await;
    assert_eq!(h.json(0.0)["instances"].as_array().map(Vec::len), Some(0));
    let n = o.count(HALT);
    let _ = h.halt(false);
    o.sent(HALT, n + 1).await;
}

/// One packet full of contacts, and many packets: few are taken, and a Halt is answered in the middle of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_of_contacts_neither_fills_the_log_nor_holds_up_a_halt() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let rec = |i: u32| {
        format!("<CALL:6>K1A{i:03}<MODE:3>FT8<BAND:3>20m<QSO_DATE:8>20260101<TIME_ON:6>130000<EOR>")
    };
    let all = || {
        ["qsos", "wsjtx_pending"]
            .iter()
            .map(|t| {
                o.text(&format!(
                    "SELECT COUNT(*) FROM {t} WHERE call LIKE 'K1A%' AND call <> 'K1ABC'"
                ))
                .parse::<u32>()
                .unwrap_or(0)
            })
            .sum::<u32>()
    };
    give(
        &o,
        &codec::adif("w", &(0..150).map(rec).collect::<String>()),
    )
    .await;
    for i in 150..300 {
        o.wsjtx.send(&codec::adif("w", &rec(i)));
    }
    let asked = Instant::now();
    assert_eq!(halt(&o).await.0, 200);
    assert!(
        asked.elapsed() < Duration::from_millis(1500),
        "{:?}",
        asked.elapsed()
    );
    let end = Instant::now() + Duration::from_secs(40);
    while !noted(&o, "Too many contacts").await {
        assert!(Instant::now() < end, "{} in the log", all());
        nap(50).await;
    }
    nap(1000).await;
    assert_eq!(all(), 60);
}

/// Only a page of ours says that somebody is there: a GET (a picture, a redirect of a download) does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_get_does_not_count_as_somebody_at_the_page() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let there = |i: &w1giv_server::radio::hub::Hub| i.test_page_at() > 0.0;
    let (_, said) = o.call("GET", "/api/wsjtx/watching", None).await;
    assert!(!there(&hub(&o)), "{said}");
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    assert!(there(&hub(&o)));
}

fn bye(id: &str) -> Vec<u8> {
    let mut b = codec::heartbeat(id, "");
    b[8..12].copy_from_slice(&6u32.to_be_bytes());
    b
}
async fn sent(o: &Ours, s: &UdpSocket, b: &[u8]) {
    let h = hub(o);
    let n = h.handled();
    s.send(b).unwrap();
    wait_for("the packet", || h.handled() > n).await;
}
async fn count_after_halt(o: &Ours) -> usize {
    let n = o.count(HALT);
    let _ = hub(o).halt(false);
    nap(2500).await;
    o.count(HALT) - n
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_of_ports_does_not_push_the_real_one_out() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    for _ in 0..300 {
        let s = stranger(&o, "127.0.0.1").await;
        sent(&o, &s, &codec::heartbeat("w", "3")).await;
    }
    let n = count_after_halt(&o).await;
    assert!(n > 0, "no Halt reached the real WSJT-X");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_instance_with_the_same_id_does_not_draw_the_halt_away() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let s = stranger(&o, "127.0.0.1").await;
    sent(&o, &s, &bye("w")).await;
    sent(&o, &s, &codec::status("w", &idle())).await;
    let n = count_after_halt(&o).await;
    assert!(n > 0, "no Halt reached the real WSJT-X");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_repeats_go_to_one_that_said_goodbye_too() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let s = stranger(&o, "127.0.0.1").await;
    sent(&o, &s, &bye("w")).await;
    assert_eq!(count_after_halt(&o).await, 3);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn made_up_ids_do_not_make_it_forgotten() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let s = stranger(&o, "127.0.0.1").await;
    sent(&o, &s, &bye("w")).await;
    let e = stranger(&o, "127.0.0.9").await;
    for i in 0..300 {
        sent(&o, &e, &codec::status(&format!("e{i}"), &idle())).await;
        sent(&o, &e, &bye(&format!("e{i}"))).await;
    }
    let n = count_after_halt(&o).await;
    assert!(n > 0, "no Halt reached the real WSJT-X");
}
/// Two computers: Call CQ says to click Enable Tx in WSJT-X, since it is not pressed. Named one by one, both are the operator's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_two_computers_call_cq_says_it_presses_nothing() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let e = stranger(&o, "127.0.0.9").await;
    sent(&o, &e, &codec::status("JTDX", &idle())).await;
    ok(&o, "/api/wsjtx/watching", json!({})).await;
    poll(&o).await;
    let cq = json!({"text": "CQ N0CALL", "send": true, "id": "w"});
    let r = o.call("POST", "/api/wsjtx/freetext", Some(cq)).await;
    assert!(r.1.contains("\"enableTx\":\"click\""), "{r:?}");
}

fn drain(s: &UdpSocket) -> usize {
    s.set_nonblocking(true).unwrap();
    let (mut b, mut n) = ([0u8; 4096], 0);
    while let Ok(l) = s.recv(&mut b) {
        if l >= 12 && u32::from_be_bytes(b[8..12].try_into().unwrap()) == HALT {
            n += 1;
        }
    }
    n
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wsjtx_started_in_the_middle_of_a_flood_gets_the_halt() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    let mut f = vec![];
    for _ in 0..257 {
        f.push(stranger(&o, "127.0.0.9").await);
    }
    sent(&o, &f[0], &codec::status("w", &idle())).await;
    for s in &f {
        sent(&o, s, &codec::heartbeat("w", "3")).await;
    }
    nap(1000).await;
    for s in &f {
        sent(&o, s, &codec::heartbeat("w", "3")).await;
    }
    let mut miss = 0;
    for _ in 0..5 {
        for _ in 0..3 {
            say(&o, &keyed()).await;
            for s in &f {
                sent(&o, s, &codec::heartbeat("w", "3")).await;
            }
        }
        let n = o.count(HALT);
        let r = halt(&o).await;
        assert!(
            r.1.to_string().contains("could not be sent the Halt"),
            "{r:?}"
        );
        nap(1500).await;
        if o.count(HALT) == n {
            miss += 1;
        }
    }
    assert_eq!(miss, 0, "of 5 Halts, repeats included");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_that_comes_back_after_a_forged_goodbye_gets_the_repeats_too() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    say(&o, &keyed()).await;
    let s = stranger(&o, "127.0.0.1").await;
    sent(&o, &s, &bye("w")).await;
    let n = o.count(HALT);
    let _ = hub(&o).halt(false);
    say(&o, &keyed()).await;
    nap(2500).await;
    assert_eq!(o.count(HALT) - n, 3);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_the_server_decides_on_leaves_a_second_computer_alone() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let s = stranger(&o, "127.0.0.2").await;
    sent(
        &o,
        &s,
        &codec::status(
            "w",
            &on(|s| {
                s.tx_enabled = true;
                s.transmitting = true;
                s.dx_call = "W5ZZC".into();
                s.tx_message = "W5ZZC N0CALL R-10".into();
            }),
        ),
    )
    .await;
    say(&o, &keyed()).await;
    say(
        &o,
        &on(|s| {
            s.tx_enabled = true;
            s.tx_message = "K1ABC N0CALL DM79".into();
            s.dx_call = "K1ABC".into();
        }),
    )
    .await;
    nap(300).await;
    assert_eq!(drain(&s), 0, "{:?}", notes(&o.view().await));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_said_to_have_stopped_is_stopped() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/wsjtx/watching", json!({})).await;
    poll(&o).await;
    let r = o
        .call(
            "POST",
            "/api/wsjtx/freetext",
            Some(json!({"text": "CQ N0CALL", "send": true, "id": "w"})),
        )
        .await;
    assert_eq!(r.0, 200, "{r:?}");
    say(
        &o,
        &on(|s| {
            s.tx_enabled = true;
            s.transmitting = true;
            s.tx_message = "CQ N0CALL".into();
        }),
    )
    .await;
    let n = o.count(HALT);
    let e = stranger(&o, "127.0.0.9").await;
    sent(&o, &e, &codec::status("JTDX", &idle())).await;
    let end = Instant::now() + Duration::from_secs(20);
    while !o.view().await["instances"]
        .to_string()
        .contains("CQ stopped")
    {
        assert!(Instant::now() < end, "{}", o.view().await["instances"]);
        nap(50).await;
    }
    ticks(&o, 3).await;
    let v = o.view().await;
    let real = v["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "w")
        .unwrap();
    assert!(o.count(HALT) > n, "no Halt; {}", real["notices"]);
}

/// An answer waits for its slot and Halt is pressed, with an earlier job's time ahead of now (the clock was set back):
/// nothing goes out, whether the hub noticed the clock or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_is_not_hidden_by_a_clock_set_back() {
    if skip() {
        return;
    }
    let one = async |seen: bool| {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        hub(&o).test_times_ahead(60_000.0, seen);
        next_slot().await;
        give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
        nap(9_000).await;
        assert_eq!(click(&o, 1).await.0, 200);
        assert_eq!(hub(&o).test_waiting(), 1);
        halt(&o).await;
        let h = hub(&o);
        wait_for("the wait to end", || h.test_waiting() == 0).await;
        nap(1500).await;
        assert_eq!(o.count(REPLY), 0, "{:?}", notes(&o.view().await));
    };
    tokio::join!(one(false), one(true));
}

/// A click from before the clock was set back answers nobody afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_from_before_the_clock_was_set_back_counts_for_nothing() {
    if skip() {
        return;
    }
    let one = async |halted: bool| {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        fresh_slot().await;
        hub(&o).test_times_ahead(3_600_000.0, true);
        if halted {
            halt(&o).await;
        }
        say(&o, &idle()).await;
        give(&o, &decode_at("N0CALL K1ABC FN42", -7, 2200.0)).await;
        nap(1200).await;
        assert_eq!(o.count(REPLY), 0, "{:?}", notes(&o.view().await));
    };
    tokio::join!(one(false), one(true));
}

/// A CQ on the air is halted when the clock is set back: the run is gone, and nobody would watch over it any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_on_the_air_is_halted_when_the_clock_is_set_back() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    ok(&o, "/api/wsjtx/watching", json!({})).await;
    poll(&o).await;
    let body = json!({"text": "CQ N0CALL", "send": true});
    ok(&o, "/api/wsjtx/freetext", body).await;
    let cq = on(|s| {
        s.tx_enabled = true;
        s.transmitting = true;
        s.tx_message = "CQ N0CALL".into();
    });
    say(&o, &cq).await;
    ticks(&o, 2).await;
    assert_eq!(o.count(HALT), 0);
    hub(&o).test_times_ahead(60_000.0, true);
    say(&o, &cq).await;
    ticks(&o, 2).await;
    assert!(o.count(HALT) > 0);
    let v = o.view().await;
    assert!(v["instances"][0]["run"].is_null(), "{v}");
    assert!(notes(&v)[0].contains("clock of the server was set back"));
}

/// A CQ called just after a small step back, with the page gone later or at once while the press is on its way: it is
/// always halted in the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cq_called_after_a_small_step_back_is_watched_over() {
    if skip() {
        return;
    }
    let one = async |gone: bool| {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        poll(&o).await;
        ok(&o, "/api/wsjtx/watching", json!({})).await;
        hub(&o).test_page_away(-3_500.0);
        hub(&o).test_times_ahead(3_500.0, true);
        say(&o, &idle()).await;
        ticks(&o, 1).await;
        let h = hub(&o);
        let open = tokio::spawn(async move { h.audio_poll(0.5, 3500, Some(true)).await });
        nap(200).await;
        let body = json!({"text": "CQ N0CALL", "send": true});
        ok(&o, "/api/wsjtx/freetext", body).await;
        assert_eq!(open.await.unwrap()["enableTx"], true);
        if gone {
            hub(&o).test_page_away(200_000.0);
        }
        ticks(&o, 2).await; // the press is still on its way
        let run = !o.view().await["instances"][0]["run"].is_null();
        assert_eq!(run, !gone, "{:?}", notes(&o.view().await));
        nap(1500).await; // the repeats of the step's Halt
        let before = o.count(HALT);
        let cq = on(|s| {
            s.tx_enabled = true;
            s.tx_message = "CQ N0CALL".into();
        });
        say(&o, &cq).await;
        hub(&o).test_page_away(200_000.0);
        ticks(&o, 3).await;
        assert!(o.count(HALT) > before, "{:?}", notes(&o.view().await));
    };
    tokio::join!(one(false), one(true));
}

/// Halt, with the press of Enable Tx still on its way and landing long after the Halt's own repeats.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_press_that_lands_long_after_a_halt_is_stopped() {
    if skip() {
        return;
    }
    let one = async |again: bool| {
        let o = ours(&[], "").await;
        o.connect(&idle()).await;
        poll(&o).await;
        ok(&o, "/api/wsjtx/watching", json!({})).await;
        let h = hub(&o);
        let open = tokio::spawn(async move { h.audio_poll(0.5, 3500, Some(true)).await });
        nap(200).await;
        let call = || json!({"text": "CQ N0CALL", "send": true});
        ok(&o, "/api/wsjtx/freetext", call()).await;
        assert_eq!(open.await.unwrap()["enableTx"], true);
        ok(&o, "/api/wsjtx/halt", json!({})).await;
        nap(2_000).await; // past its repeats
        if again {
            ok(&o, "/api/wsjtx/freetext", call()).await;
        }
        let before = o.count(HALT);
        let cq = on(|s| {
            s.tx_enabled = true;
            s.tx_message = "CQ N0CALL".into();
        });
        say(&o, &cq).await;
        ticks(&o, 1).await;
        assert_eq!(
            o.count(HALT) > before,
            !again,
            "{:?}",
            notes(&o.view().await)
        );
    };
    tokio::join!(one(false), one(true));
}
