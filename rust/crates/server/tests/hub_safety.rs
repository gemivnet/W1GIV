//! The rules of the hub that must not break, each forced rather than hoped for, over real sockets: a made-up WSJT-X
//! on 127.0.0.1 and a fake rigctld. Nothing here waits a fixed time as proof: a condition is waited for, and "nothing
//! more goes out" is shown after something that goes out later than it would have. Needs `tsx` for the seed.

#[path = "support/hub_sides.rs"]
mod sides;

use serde_json::json;
use sides::fake_rig::How;
use sides::*;
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::Status;
use w1giv_server::radio::hub::Hub;

fn hub(o: &Ours) -> Arc<Hub> {
    o.app.radio.wsjtx().unwrap()
}

fn on(f: impl FnOnce(&mut Status)) -> Status {
    let mut s = idle();
    f(&mut s);
    s
}

fn keyed() -> Status {
    on(|s| {
        s.tx_enabled = true;
        s.transmitting = true;
        s.tx_message = "K1ABC N0CALL DM79".into();
        s.dx_call = "K1ABC".into();
    })
}

/// A linked WSJT-X and a CQ heard from K1ABC.
async fn heard(extra: &[(&str, &str)]) -> Ours {
    let o = ours(extra, "").await;
    o.connect(&idle()).await;
    o.wsjtx.send(&decode_at("CQ K1ABC FN42", -7, 2200.0));
    o.until("the decode", |v| {
        v["instances"][0]["decodes"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    })
    .await;
    o
}

async fn click(o: &Side, seq: u64) -> (u16, String) {
    o.call("POST", "/api/wsjtx/reply", Some(json!({ "seq": seq })))
        .await
}

async fn halt(o: &Side) -> (u16, String) {
    o.call("POST", "/api/wsjtx/halt", Some(json!({}))).await
}

/// Everything queued before now has been handled: a status with a mark of its own is seen on the page. It is sent
/// again until then: a flood can lose a datagram before the server reads it.
async fn caught_up(o: &Ours, rx_df: u32) {
    let mut s = idle();
    s.rx_df = rx_df;
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        o.wsjtx.send(&status(&s));
        let v = o.view().await;
        if v["instances"][0]["status"]["rxDf"] == rx_df {
            return;
        }
        assert!(Instant::now() < end, "waited for the marked status: {v}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ── Halt never waits ────────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_goes_out_while_the_log_is_locked_and_the_radio_hangs() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    o.wsjtx.send(&status(&keyed()));
    o.until("keyed", |v| {
        v["instances"][0]["status"]["transmitting"] == true
    })
    .await;
    // the radio answers nothing, and somebody else holds the log
    o.rig.rule("", How::Silent, 1000);
    let lock = rusqlite::Connection::open(&o.db).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
    // a logged QSO that has to wait for that log
    o.wsjtx.send(&codec::adif(
        "w",
        "<CALL:4>W1AW<MODE:3>FT8<BAND:3>20m<QSO_DATE:8>20260101<TIME_ON:6>130000<EOR>",
    ));
    let before = o.count(HALT);
    let asked = Instant::now();
    let answered = tokio::time::timeout(Duration::from_millis(1500), halt(&o))
        .await
        .expect("the Halt waited for the log or the radio");
    assert_eq!(answered.0, 200, "{}", answered.1);
    o.sent(HALT, before + 1).await;
    // (a wait for the log is 2 s, one for the radio longer still)
    assert!(
        asked.elapsed() < Duration::from_millis(1500),
        "{:?}",
        asked.elapsed()
    );
    // the repeat comes as well, the log still held
    o.sent(HALT, before + 2).await;
    assert!(
        asked.elapsed() < Duration::from_secs(4),
        "{:?}",
        asked.elapsed()
    );
    lock.execute_batch("ROLLBACK").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_with_nothing_linked_says_so_and_a_body_that_cannot_be_read_halts_all() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    let (s, t) = halt(&o).await;
    assert_eq!(s, 422, "{t}");
    assert!(t.contains("no WSJT-X is linked"), "{t}");
    o.connect(&idle()).await;
    for body in ["not json", "{\"autoOnly\":", "[1]", ""] {
        let before = o.count(HALT);
        let r = o
            .client
            .post(format!("{}/api/wsjtx/halt", o.base))
            .header("x-w1giv", "1")
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{body}");
        o.sent(HALT, before + 1).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_that_cannot_be_sent_is_repeated_and_the_others_get_theirs() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let other = Wsjtx::to(o.app.radio.wsjtx().unwrap().port());
    let mut k = keyed();
    other.send(&codec::status("x", &k));
    k.tx_message = "K1ABC N0CALL DM79".into();
    o.wsjtx.send(&status(&k));
    o.until("both keyed", |v| {
        v["instances"].as_array().unwrap().len() == 2
            && v["instances"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["status"]["transmitting"] == true)
    })
    .await;
    // nothing can be sent to port 0
    hub(&o).test_set_port("w", 0);
    let before = o.count(HALT);
    let (s, t) = halt(&o).await;
    assert_eq!(s, 500, "{t}");
    let end = Instant::now() + Duration::from_secs(10);
    while !other.kinds().contains(&HALT) {
        assert!(Instant::now() < end, "the other one got no Halt");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // it speaks again, still transmitting: the repeat that was armed before the first send reaches it
    o.wsjtx.send(&status(&k));
    o.sent(HALT, before + 1).await;
    // and the one that could be reached: the Halt itself and both repeats
    let end = Instant::now() + Duration::from_secs(10);
    while other.kinds().iter().filter(|&&k| k == HALT).count() < 3 {
        assert!(Instant::now() < end, "{:?}", other.kinds());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ── nothing planned goes out after it ───────────────────────────────────────────────────────────────────────────────

/// A station queued during a contact; `stop`: Halt is pressed before the contact ends. What WSJT-X was sent.
async fn queued_then_over(stop: bool) -> usize {
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    assert_eq!(o.call("POST", "/api/wsjtx/watching", None).await.0, 200);
    // Enable Tx on for the contact's last word, which WSJT-X turns off by itself afterwards
    let mut last = on(|s| {
        s.tx_enabled = true;
        s.tx_message = "K1ABC N0CALL 73".into();
    });
    o.wsjtx.send(&status(&last));
    o.wsjtx.send(&decode_at("CQ W1AW EM48", -9, 1900.0));
    o.until("the decode", |v| {
        v["instances"][0]["decodes"]
            .as_array()
            .is_some_and(|d| d.len() == 1)
    })
    .await;
    let (s, t) = o
        .call(
            "POST",
            "/api/wsjtx/reply",
            Some(json!({ "seq": 1, "queue": true })),
        )
        .await;
    assert_eq!(s, 200, "{t}");
    assert!(t.contains("queued"), "{t}");
    if stop {
        assert_eq!(halt(&o).await.0, 200);
    }
    // the contact ends: what was queued goes now
    last.tx_enabled = false;
    last.rx_df = 1111;
    o.wsjtx.send(&status(&last));
    o.until("Enable Tx off", |v| {
        v["instances"][0]["status"]["rxDf"] == 1111
    })
    .await;
    if stop {
        // many times what the call takes without a Halt (the other case)
        tokio::time::sleep(Duration::from_secs(4)).await;
    } else {
        o.sent(REPLY, 1).await;
    }
    o.count(REPLY)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_station_is_not_called_after_a_halt() {
    if skip() {
        return;
    }
    assert_eq!(
        queued_then_over(false).await,
        1,
        "without a Halt it is called"
    );
    assert_eq!(queued_then_over(true).await, 0);
}

/// A click on a station that calls us while another is in the DX Call box: a Configure, then the Reply.
async fn answered(between: bool) -> Vec<u32> {
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    o.wsjtx.send(&decode_at("N0CALL K1ABC -07", -7, 2200.0));
    o.until("the decode", |v| {
        v["instances"][0]["decodes"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    })
    .await;
    if between {
        hub(&o).test_halt_between();
    }
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 200, "{t}");
    if between {
        o.sent(HALT, 1).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    } else {
        o.sent(REPLY, 1).await;
    }
    o.wsjtx.kinds()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halt_between_two_packets_of_an_answer_stops_the_rest() {
    if skip() {
        return;
    }
    // (a new WSJT-X is also asked to send its decodes again: not part of the answer)
    let answer = |v: Vec<u32>| v.into_iter().filter(|&k| k != 7).collect::<Vec<_>>();
    let whole = answer(answered(false).await);
    assert_eq!(
        whole,
        [CONFIGURE, REPLY],
        "this test needs an answer of two packets"
    );
    let got = answer(answered(true).await);
    assert_eq!(got[0], CONFIGURE, "{got:?}");
    assert!(
        got.len() > 1 && got[1..].iter().all(|&k| k == HALT),
        "{got:?}"
    );
}

// ── nothing transmits without leave ─────────────────────────────────────────────────────────────────────────────────

async fn refused_all(o: &Ours, why: &str) {
    let (s, t) = click(o, 1).await;
    assert_eq!(s, 422, "{t}");
    assert!(t.contains(why), "{t}");
    let (s, t) = o
        .call(
            "POST",
            "/api/wsjtx/freetext",
            Some(json!({ "text": "CQ N0CALL", "send": true })),
        )
        .await;
    assert_eq!(s, 422, "{t}");
    // Halt still goes, and only it
    assert_eq!(halt(o).await.0, 200);
    o.sent(HALT, 1).await;
    let kinds = o.wsjtx.kinds();
    assert!(
        kinds.iter().all(|&k| k != REPLY && k != FREE_TEXT),
        "something keying went out: {kinds:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_transmits_before_the_operator_accepted_the_warning() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    o.sql("DELETE FROM state WHERE k = 'operator.ack'");
    refused_all(&o, "transmitting is held").await;
    // and it is taken back at once
    o.sql("INSERT INTO state (k, v) VALUES ('operator.ack', '2025-01-01T00:00:00.000Z')");
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 200, "{t}");
    o.sent(REPLY, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_license_class_that_cannot_be_read_counts_as_none() {
    if skip() {
        return;
    }
    let o = heard(&[("W1GIV_LICENSE_CLASS", "genral")]).await;
    refused_all(&o, "transmitting is held").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hold_stops_clicks_until_it_is_released() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    hub(&o).hold_feature("sstv", "the SSTV sender");
    refused_all(&o, "the SSTV sender").await;
    hub(&o).release_feature("sstv");
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 200, "{t}");
    o.sent(REPLY, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_radio_known_to_be_off_takes_no_click() {
    if skip() {
        return;
    }
    let o = heard(&[("RIGS_POLL_MS", "250")]).await;
    // every command the watcher sends now ends the connection
    let (_, t) = o.call("GET", "/api/rigs/active/state", None).await;
    assert!(t.contains("online"), "{t}");
    for c in o.rig.commands() {
        o.rig.rule(&c, How::Close, 0);
    }
    // somebody looks at the radio: the watcher finds it gone
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let (_, t) = o.call("GET", "/api/rigs/active/state", None).await;
        if t.contains("offline") {
            break;
        }
        assert!(Instant::now() < end, "the radio never read as off: {t}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    refused_all(&o, "transmitting is held").await;
}

// ── one failure stops nothing else ──────────────────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_in_an_event_stops_neither_the_hub_nor_halt() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    for locked in [false, true] {
        hub(&o).test_panic(locked);
        caught_up(&o, if locked { 1203 } else { 1202 }).await;
        let before = o.count(HALT);
        assert_eq!(halt(&o).await.0, 200);
        o.sent(HALT, before + 1).await;
    }
    let (s, t) = click(&o, 1).await;
    assert_eq!(s, 200, "{t}");
    o.sent(REPLY, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn junk_from_the_network_is_dropped_and_takes_no_memory() {
    if skip() {
        return;
    }
    let o = heard(&[]).await;
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let good = status(&idle());
    for n in 0..3000u64 {
        // noise, a cut packet, one with bytes turned over, and thousands of names that are not there
        let b = match n % 4 {
            0 => (0..rnd() % 600).map(|_| rnd() as u8).collect(),
            1 => good[..(rnd() as usize) % good.len()].to_vec(),
            2 => {
                let mut b = good.clone();
                let at = 12 + (rnd() as usize) % (b.len() - 12);
                b[at] ^= rnd() as u8;
                b
            }
            _ => codec::status(&format!("id-{n}"), &idle()),
        };
        o.wsjtx.send(&b);
        if n % 100 == 99 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    caught_up(&o, 1302).await;
    let v = o.view().await;
    let listed = v["instances"].as_array().unwrap().len();
    assert!(listed <= 4, "{listed} instances kept from one address");
    assert!(v.to_string().len() < 200_000);
    // more names than a Halt can go to: it says so, and the real one still gets it
    let before = o.count(HALT);
    let (s, t) = halt(&o).await;
    assert!(
        s == 422 && t.contains("could not be sent the Halt"),
        "{s} {t}"
    );
    o.sent(HALT, before + 1).await;
}

// ── a busy log loses nothing ────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_comes_while_the_log_is_locked_is_written_afterwards() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    let lock = rusqlite::Connection::open(&o.db).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    o.wsjtx.send(&codec::adif(
        "w",
        "<CALL:4>W1AW<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>20260101<TIME_ON:6>130000<STATION_CALLSIGN:6>N0CALL<EOR>",
    ));
    o.wsjtx.send(&status(&keyed()));
    o.wsjtx.send(&decode_at("CQ K1ABC FN42", -7, 2200.0));
    o.wsjtx.send(&status(&idle()));
    // handled while the log is held: the page shows it
    caught_up(&o, 1402).await;
    // longer than any one try waits for the log
    tokio::time::sleep(Duration::from_secs(8)).await;
    lock.execute_batch("ROLLBACK").unwrap();
    let count = |q: &str| o.text(q).parse::<u32>().unwrap_or(0);
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let qso = count("SELECT COUNT(*) FROM qsos WHERE call = 'W1AW'")
            + count("SELECT COUNT(*) FROM wsjtx_pending WHERE call = 'W1AW'");
        let tx = count("SELECT COUNT(*) FROM perf_tx");
        let rx = count("SELECT COUNT(*) FROM perf_rx");
        if qso == 1 && tx == 1 && rx == 1 {
            break;
        }
        assert!(
            Instant::now() < end,
            "lost: {qso} QSO, {tx} transmission, {rx} decode"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
