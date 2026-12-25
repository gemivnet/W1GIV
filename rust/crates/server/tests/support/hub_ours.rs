//! What the tests of this server's hub alone share.
#![allow(dead_code)]

use super::sides::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::codec;
use w1giv_core::wsjtx::types::Status;
use w1giv_server::radio::hub::Hub;

pub fn hub(o: &Ours) -> Arc<Hub> {
    o.app.radio.wsjtx().unwrap()
}

pub fn on(f: impl FnOnce(&mut Status)) -> Status {
    let mut s = idle();
    f(&mut s);
    s
}

/// Transmitting a call to K1ABC.
pub fn keyed() -> Status {
    on(|s| {
        s.tx_enabled = true;
        s.transmitting = true;
        s.tx_message = "K1ABC N0CALL DM79".into();
        s.dx_call = "K1ABC".into();
    })
}

pub async fn nap(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Waits for a condition; never a fixed time as proof.
pub async fn wait_for(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < end, "waited for {what}");
        nap(5).await;
    }
}

/// `n` more of the hub's twice-a-second ticks: what a tick or a shorter timer would have sent is out.
pub async fn ticks(o: &Ours, n: u64) {
    let h = hub(o);
    let to = h.test_ticks() + n;
    wait_for("ticks", || h.test_ticks() >= to).await;
}

/// The packet is handled.
pub async fn give(o: &Ours, packet: &[u8]) {
    let h = hub(o);
    o.wsjtx.send(packet);
    // every packet sent so far, not one more than now: an earlier one may still be in the line
    let to = o.wsjtx.sent();
    wait_for("the packet", || h.handled() >= to).await;
}

pub async fn say(o: &Ours, s: &Status) {
    give(o, &status(s)).await;
}

pub async fn post(o: &Side, path: &str, body: Value) -> (u16, String) {
    o.call("POST", path, Some(body)).await
}

pub async fn ok(o: &Side, path: &str, body: Value) -> Value {
    let (s, t) = post(o, path, body).await;
    assert_eq!(s, 200, "{path}: {t}");
    serde_json::from_str(&t).unwrap()
}

pub async fn halt(o: &Side) -> (u16, String) {
    post(o, "/api/wsjtx/halt", json!({})).await
}

/// The station app's poll, answered at once (the route holds an idle one open): what it is told to do.
pub async fn poll(o: &Ours) -> Value {
    hub(o).audio_poll(0.5, 0, Some(true)).await
}

pub async fn click(o: &Side, seq: u64) -> (u16, String) {
    post(o, "/api/wsjtx/reply", json!({ "seq": seq })).await
}

/// A linked WSJT-X and a CQ heard from K1ABC (decode number 1).
pub async fn heard(extra: &[(&str, &str)]) -> Ours {
    let o = ours(extra, "").await;
    o.connect(&idle()).await;
    fresh_slot().await;
    give(&o, &decode_at("CQ K1ABC FN42", -7, 2200.0)).await;
    o
}

pub fn notes(v: &Value) -> Vec<String> {
    v["instances"][0]["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| n["text"].as_str().unwrap_or("").to_string())
        .collect()
}

pub async fn noted(o: &Side, part: &str) -> bool {
    notes(&o.view().await).iter().any(|t| t.contains(part))
}

/// The commands that changed something on the radio.
pub fn sets(o: &Side) -> Vec<String> {
    o.rig
        .commands()
        .into_iter()
        .filter(|c| {
            [
                "G ", "T ", "U ", "L ", "M ", "F ", "R ", "b ", "\\set", "\\stop",
            ]
            .iter()
            .any(|p| c.starts_with(p))
        })
        .collect()
}

pub fn count_cmd(o: &Side, start: &str) -> usize {
    o.rig
        .commands()
        .iter()
        .filter(|c| c.starts_with(start))
        .count()
}

pub async fn until_cmd(o: &Side, start: &str, n: usize) {
    let end = Instant::now() + Duration::from_secs(30);
    while count_cmd(o, start) < n {
        assert!(
            Instant::now() < end,
            "waited for {n} of {start:?}: {:?}",
            sets(o)
        );
        nap(10).await;
    }
}

/// Send CW by the radio's keyer: the radio is left in CW with text going out.
pub async fn send_cw(o: &Side) {
    o.rig.set(|r| {
        r.mode = "CW".into();
        r.freq = 14_030_000;
    });
    ok(o, "/api/rigs/active/morse", json!({"text": "TEST"})).await;
    until_cmd(o, "b ", 1).await;
}

/// The next 15 s slot begins (to within a few ms). Returns its start, ms.
pub async fn next_slot() -> u64 {
    let now = ms();
    let at = (now / 15_000 + 1) * 15_000;
    nap(at - now + 30).await;
    at
}

pub fn ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// A QSO as WSJT-X logs it.
pub fn qso(call: &str) -> Vec<u8> {
    codec::adif(
        "w",
        &format!(
            "<CALL:{}>{call}<MODE:3>FT8<BAND:3>20m<FREQ:9>14.075200<QSO_DATE:8>20260101<TIME_ON:6>130000<STATION_CALLSIGN:6>N0CALL<EOR>",
            call.len()
        ),
    )
}

/// Ten stations heard around our own frequency (decode 1 is K1ABC's CQ), and the station app seen: enough to move away
/// from them before a transmission.
pub async fn busy_band(o: &Ours) {
    // early in a slot: between 4 and 5 s into FT8 no move is made before an answer
    next_slot().await;
    give(o, &decode_at("CQ K1ABC FN42", -5, 1500.0)).await;
    for n in 0..9 {
        let m = format!("CQ W{n}AW FM18");
        give(o, &decode_at(&m, -5, 1400.0 + 25.0 * f64::from(n))).await;
    }
    poll(o).await;
}

/// Waits until a Tx frequency is asked of the app (a click too late in its slot waits for the next one first).
pub async fn until_move(o: &Ours) {
    let end = Instant::now() + Duration::from_secs(45);
    let mut reported = ms();
    while !hub(o).test_asked().0 {
        if Instant::now() > end {
            let v = o.view().await;
            panic!(
                "no move was asked for: {:?} replies {}",
                notes(&v),
                o.count(REPLY)
            );
        }
        // the app must be seen to be there (a report takes a move that is asked for, so only while none is)
        if ms() - reported > 5_000 && !hub(o).test_asked().0 {
            reported = ms();
            poll(o).await;
        }
        nap(2).await;
    }
}

/// A POST under way on a task of its own.
pub fn posting(o: &Side, path: &str, body: Value) -> tokio::task::JoinHandle<(u16, String)> {
    let (client, url) = (o.client.clone(), format!("{}{path}", o.base));
    tokio::spawn(async move {
        let r = client
            .post(url)
            .header("x-w1giv", "1")
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    })
}

/// Waits until the page shows a notice holding `part`.
pub async fn until_noted(o: &Side, part: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let all = notes(&o.view().await);
        if all.iter().any(|t| t.contains(part)) {
            return;
        }
        assert!(
            Instant::now() < end,
            "waited for a notice with {part:?}: {all:?}"
        );
        nap(20).await;
    }
}

/// Send the headers of a request and nothing of its body; returns once the server has taken it in.
pub async fn headers(o: &Ours, path: &str, length: usize) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let taken = hub(o).test_taken();
    let addr = o.base.trim_start_matches("http://").to_string();
    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    s.write_all(
        format!("POST {path} HTTP/1.1\r\nhost: {addr}\r\nx-w1giv: 1\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n")
            .as_bytes(),
    )
    .await
    .unwrap();
    // the Halt's own headers are counted as a Halt, not as a request taken in
    if path != "/api/wsjtx/halt" {
        let h = hub(o);
        wait_for("the request to be taken in", || h.test_taken() > taken).await;
    }
    s
}

/// The rest of such a request: its body, and what the server answers.
pub async fn finish(mut s: tokio::net::TcpStream, body: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    s.write_all(body.as_bytes()).await.unwrap();
    let mut said = String::new();
    s.read_to_string(&mut said).await.unwrap();
    said
}

/// Early in a slot, so that a click on what was just decoded goes now and not in the next one.
pub async fn fresh_slot() {
    if ms() % 15_000 > 2_500 {
        next_slot().await;
    }
}

/// `yyyymmdd`, `hhmmss` of now, UTC.
pub fn now_utc() -> (String, String) {
    let t = ms() / 1000;
    let z = (t / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{year:04}{month:02}{day:02}"),
        format!("{:02}{:02}{:02}", t / 3600 % 24, t / 60 % 60, t % 60),
    )
}

impl Ours {
    /// Links a WSJT-X and waits until every packet of it is handled. On a slow machine more than one is sent, and one
    /// that comes late would undo what a test does next (it gives the link its port back, for one).
    pub async fn connect(&self, s: &Status) {
        Side::connect(self, s).await;
        let (h, to) = (hub(self), self.wsjtx.sent());
        wait_for("the packets of the link", || h.handled() >= to).await;
    }
}
