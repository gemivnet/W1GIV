//! WSJT-X over its UDP link, through the server (web/src/api/wsjtx.ts). Every call that changes WSJT-X is here:
//! the Digital screen decides when to send it (screens/digital.rs), nothing else in the app does except `watching`
//! (the heartbeat in app.rs) and `halt`.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WStatus {
    pub dial_hz: f64,
    pub mode: String,
    pub dx_call: String,
    pub report: String,
    pub tx_mode: String,
    pub tx_enabled: bool,
    pub transmitting: bool,
    pub decoding: bool,
    pub rx_df: f64,
    pub tx_df: f64,
    pub de_call: String,
    pub de_grid: String,
    pub dx_grid: String,
    pub tx_watchdog: bool,
    pub sub_mode: String,
    pub fast_mode: bool,
    pub tr_period: Option<f64>,
    pub config: String,
    pub tx_message: String,
    pub special_op: Option<i64>,
    pub freq_tolerance: Option<f64>,
}
pub const SPECIAL_OP: [&str; 9] = [
    "None",
    "NA VHF contest",
    "EU VHF contest",
    "Field Day",
    "RTTY Roundup",
    "WW Digi",
    "Fox",
    "Hound",
    "ARRL Digi",
];
pub fn submodes(mode: &str) -> Option<&'static [&'static str]> {
    match mode {
        "Q65" => Some(&["A", "B", "C", "D", "E"]),
        "JT65" => Some(&["A", "B", "C"]),
        "JT9" => Some(&["A", "B", "C", "D", "E", "F", "G", "H"]),
        _ => None,
    }
}
pub fn tr_periods(mode: &str) -> Option<&'static [i64]> {
    match mode {
        "Q65" => Some(&[15, 30, 60, 120, 300]),
        "FST4" => Some(&[15, 30, 60, 120, 300, 900, 1800]),
        "MSK144" => Some(&[5, 10, 15, 30]),
        _ => None,
    }
}
pub const TOLERANCES: [i64; 7] = [10, 20, 50, 100, 200, 500, 1000];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WWspr {
    pub freq_hz: f64,
    pub drift: f64,
    pub dbm: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WDecode {
    /// False for band activity WSJT-X sent again (after a restart): listed, but old.
    pub is_new: Option<bool>,
    /// A directed CQ not meant for us, with why.
    pub not_for_me: Option<String>,
    pub seq: i64,
    pub utc: String,
    pub at: String,
    pub snr: f64,
    pub dt: f64,
    pub df: f64,
    pub mode: String,
    pub message: String,
    pub low_confidence: bool,
    pub cq: bool,
    pub call: Option<String>,
    pub grid: Option<String>,
    pub to_me: bool,
    /// entity | grid | call | band | mode
    pub needed: Option<String>,
    /// "" when the radio's frequency was unknown, so `needed` says nothing
    pub band: Option<String>,
    pub dx: Option<bool>,
    pub dxcc: Option<i64>,
    pub wspr: Option<WWspr>,
    pub dupe: bool,
    pub moved: bool,
    pub no_grid: bool,
}
impl WDecode {
    pub fn call(&self) -> &str {
        self.call.as_deref().unwrap_or("")
    }
    /// `d.isNew === false`
    pub fn old(&self) -> bool {
        self.is_new == Some(false)
    }
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WLogged {
    pub at: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub id: Option<i64>,
    pub error: Option<String>,
    pub pending: Option<i64>,
}
/// A QSO WSJT-X logged that was kept back. profile: no live station profile took it; unheard: the server never
/// decoded the station calling (or was not watching); await73: RR73 sent, their 73 not heard yet.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WPending {
    pub kind: String,
    pub id: i64,
    pub at: String,
    pub instance: String,
    pub call: String,
    pub reason: String,
    pub band: String,
    pub mode: String,
    pub date: String,
    pub time: String,
    pub my_grid: String,
    pub station_call: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WNotice {
    pub at: String,
    pub text: String,
    pub level: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WSince {
    pub since: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WAsked {
    pub cq: bool,
    pub call: Option<String>,
    pub at: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WQueued {
    pub call: String,
    pub at: String,
    pub busy_with: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WTries {
    pub call: String,
    pub n: i64,
    pub stopped: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WSent {
    pub utc: String,
    pub message: String,
    pub df: f64,
    pub at: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WCaller {
    pub call: String,
    pub at: String,
    pub utc: String,
    pub snr: f64,
    pub message: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WWho {
    pub name: String,
    pub place: String,
    pub grid: Option<String>,
    pub state: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WMeter {
    pub at: String,
    pub swr: Option<f64>,
    pub peak_swr: Option<f64>,
    pub fwd: Option<f64>,
    pub alc: Option<f64>,
    pub band: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WInstance {
    pub id: String,
    pub address: String,
    pub version: String,
    pub last_seen: String,
    pub online: bool,
    pub status: Option<WStatus>,
    pub band: Option<String>,
    pub decodes: Vec<WDecode>,
    pub last_seq: i64,
    pub logged: Vec<WLogged>,
    /// Calling CQ from the site, again after each contact, until it is stopped.
    pub run: Option<WSince>,
    pub asked: Option<WAsked>,
    pub queued: Option<WQueued>,
    pub tries: Option<WTries>,
    pub notice: Option<WNotice>,
    pub notices: Vec<WNotice>,
    pub sent: Vec<WSent>,
    pub band_since: Option<String>,
    pub callers: Vec<WCaller>,
    pub period_s: Option<f64>,
    pub first_seq: Option<i64>,
    pub stalled_s: Option<f64>,
    pub no_audio_s: Option<f64>,
    pub who: BTreeMap<String, WWho>,
    pub meter: Option<WMeter>,
}
impl WInstance {
    pub fn period(&self) -> f64 {
        self.period_s.unwrap_or(15.0)
    }
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WListening {
    pub port: i64,
    pub error: Option<String>,
    pub advertise: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WBoostActive {
    pub call: String,
    pub from: f64,
    pub to: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WBoost {
    pub on: bool,
    pub active: Option<WBoostActive>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WSwr {
    pub warn: f64,
    pub stop: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WSet {
    pub worked: Vec<String>,
    pub confirmed: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WAwards {
    pub dxcc: WSet,
    pub states: WSet,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WAudio {
    pub volume: Option<f64>,
    pub at: Option<String>,
    pub changed_at: Option<String>,
    pub from: Option<f64>,
    pub reason: Option<String>,
    pub helper: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WStart {
    pub requested_at: Option<String>,
    pub taken_at: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WsjtxReply {
    /// Changes when the server restarts: fetch everything again.
    pub boot: Option<String>,
    pub last_heard: Option<String>,
    pub listening: WListening,
    pub instances: Vec<WInstance>,
    pub tries_limit: i64,
    pub first_tries: Option<i64>,
    pub boost: Option<WBoost>,
    pub swr: WSwr,
    pub audio: Option<WAudio>,
    pub start_wsjtx: Option<WStart>,
    pub awards: Option<WAwards>,
}

/// POST and ignore the body (React's `send`: the answer only matters when it is an error).
async fn send_ok(path: &str, body: Value) -> ApiResult<()> {
    request_raw(
        "POST",
        path,
        Some(("application/json".into(), body.to_string())),
    )
    .await
    .map(|_| ())
}
async fn send_json(path: &str, body: Value) -> ApiResult<Value> {
    let r = request_raw(
        "POST",
        path,
        Some(("application/json".into(), body.to_string())),
    )
    .await?;
    Ok(serde_json::from_str(&r.text).unwrap_or(Value::Null))
}

/// The link's state; with `since`, only decodes newer than that number. (wsjtx.ts get)
pub async fn get_state(since: i64) -> ApiResult<WsjtxReply> {
    get(&if since > 0 {
        format!("/api/wsjtx?since={since}")
    } else {
        "/api/wsjtx".to_string()
    })
    .await
}
pub async fn pending() -> ApiResult<Vec<WPending>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct P {
        pending: Vec<WPending>,
    }
    Ok(get::<P>("/api/wsjtx/pending").await?.pending)
}
/// Returns the number logged.
pub async fn retry(id: Option<i64>) -> ApiResult<i64> {
    let b = match id {
        Some(i) if i != 0 => json!({ "id": i }),
        _ => json!({}),
    };
    let v = send_json("/api/wsjtx/pending/retry", b).await?;
    Ok(v.get("logged").and_then(|x| x.as_i64()).unwrap_or(0))
}
/// Log one held QSO the server never heard the station call for.
pub async fn log_anyway(id: i64) -> ApiResult<()> {
    send_ok("/api/wsjtx/pending/log", json!({ "id": id })).await
}
pub async fn drop_pending(id: i64) -> ApiResult<()> {
    request_raw("DELETE", &format!("/api/wsjtx/pending/{id}"), None)
        .await
        .map(|_| ())
}
/// Answer a decode; with `queue`, once the contact under way is over. Returns who the queued station waits for
/// (`Some(None)` queued, no one named; `None` not queued).
pub async fn reply(
    id: &str,
    seq: i64,
    message: &str,
    queue: bool,
) -> ApiResult<Option<Option<String>>> {
    let v = send_json(
        "/api/wsjtx/reply",
        json!({ "id": id, "seq": seq, "message": message, "queue": queue }),
    )
    .await?;
    Ok(match v.get("queued") {
        Some(q) if !q.is_null() => Some(q.get("with").and_then(|w| w.as_str()).map(String::from)),
        _ => None,
    })
}
/// Forget the queued station.
pub async fn unqueue(id: &str) -> ApiResult<()> {
    send_ok("/api/wsjtx/unqueue", json!({ "id": id })).await
}
/// Halt TX: the one call that must always work.
/// `by`: what sent it (the button, Esc...), for the record.
pub async fn halt(id: &str, auto_only: bool, by: &str) -> ApiResult<Value> {
    post(
        "/api/wsjtx/halt",
        &json!({ "id": id, "autoOnly": auto_only, "by": by }),
    )
    .await
}
/// Keep a press that sent nothing, and why: nothing else would ever know of it. Not waited for, and never an error.
pub fn lost_press(id: &str, call: &str, message: &str, why: &str) {
    let b = json!({ "id": id, "call": call, "message": message, "why": why });
    leptos::task::spawn_local(async move {
        let _ = send_json("/api/wsjtx/press", b).await;
    });
}
/// Tells the server someone is at this page (calling CQ again stops without it).
pub async fn watching() -> ApiResult<()> {
    post_empty::<serde_json::Value>("/api/wsjtx/watching")
        .await
        .map(|_| ())
}
/// Stop calling CQ again. Returns the contact under way, which goes on.
pub async fn stop_cq(id: &str) -> ApiResult<Option<String>> {
    let v = send_json("/api/wsjtx/stop-cq", json!({ "id": id })).await?;
    Ok(v.get("contact").and_then(|c| c.as_str()).map(String::from))
}
/// A change to WSJT-X's settings (`mode`, `freqTolerance`, `submode`, `fastMode`, `trPeriod`, `rxDf`, `dxCall`,
/// `dxGrid`, `generate`): only the fields that are set go.
pub async fn configure(id: &str, mut c: Value) -> ApiResult<()> {
    if let Some(o) = c.as_object_mut() {
        o.insert("id".into(), json!(id));
    }
    send_ok("/api/wsjtx/configure", c).await
}
pub async fn configure_mode(id: &str, mode: &str) -> ApiResult<()> {
    configure(id, json!({ "mode": mode })).await
}
pub async fn clear(id: &str, window: i64) -> ApiResult<()> {
    send_ok("/api/wsjtx/clear", json!({ "id": id, "window": window })).await
}
/// Have the station app start WSJT-X (it quit, or runs without sending: that one is closed first).
pub async fn start() -> ApiResult<Value> {
    post("/api/wsjtx/start", &json!({})).await
}
pub async fn restart_rig() -> ApiResult<Value> {
    post("/api/wsjtx/restart-rig", &json!({})).await
}
pub async fn set_boost(on: bool) -> ApiResult<()> {
    send_ok("/api/wsjtx/boost", json!({ "on": on })).await
}
pub async fn set_tries(tries: i64, first: bool) -> ApiResult<()> {
    send_ok(
        "/api/wsjtx/tries",
        if first {
            json!({ "tries": tries, "first": true })
        } else {
            json!({ "tries": tries })
        },
    )
    .await
}
pub async fn set_swr(warn: f64, stop: f64) -> ApiResult<()> {
    send_ok("/api/wsjtx/swr", json!({ "warn": warn, "stop": stop })).await
}
pub async fn replay(id: &str) -> ApiResult<()> {
    send_ok("/api/wsjtx/replay", json!({ "id": id })).await
}
pub async fn location(id: &str, grid: &str) -> ApiResult<()> {
    send_ok("/api/wsjtx/location", json!({ "id": id, "grid": grid })).await
}
pub async fn configuration(id: &str, name: &str) -> ApiResult<()> {
    send_ok(
        "/api/wsjtx/configuration",
        json!({ "id": id, "name": name }),
    )
    .await
}
pub struct FreeTextReply {
    /// "helper" when the PC helper ticks WSJT-X's Enable Tx, "click" when it was off and nobody can but you.
    pub enable_tx: Option<String>,
    /// The clear spot our signal was moved to first.
    pub tx_df: Option<f64>,
}
pub async fn free_text(id: &str, text: &str, send_now: bool) -> ApiResult<FreeTextReply> {
    let v = send_json(
        "/api/wsjtx/freetext",
        json!({ "id": id, "text": text, "send": send_now }),
    )
    .await?;
    Ok(FreeTextReply {
        enable_tx: v.get("enableTx").and_then(|x| x.as_str()).map(String::from),
        tx_df: v.get("txDf").and_then(|x| x.as_f64()),
    })
}

/// A message that opens a QSO with you ("W1XYZ K1ABC", a grid or a plain report), not an R-report, RR73, RRR or 73.
pub fn opens_qso(msg: &str) -> bool {
    let up = msg.trim().to_uppercase();
    let w: Vec<&str> = up.split_whitespace().collect();
    if w.first() == Some(&"CQ") || w.get(1).is_some_and(|x| x.ends_with(';')) {
        return false;
    }
    if w.len() == 2 {
        return true;
    }
    let Some(last) = w.last() else { return false };
    w.len() == 3 && ((is_grid4(last) && *last != "RR73") || is_plain_report(last))
}
/// /^[A-R]{2}\d{2}$/
pub fn is_grid4(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 4
        && b[..2].iter().all(|c| (b'A'..=b'R').contains(c))
        && b[2..].iter().all(|c| c.is_ascii_digit())
}
/// /^[+-]\d{2}$/
pub fn is_plain_report(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 3 && (b[0] == b'+' || b[0] == b'-') && b[1].is_ascii_digit() && b[2].is_ascii_digit()
}

pub fn needed_label(n: &str) -> &'static str {
    match n {
        "entity" => "New DXCC",
        "grid" => "New grid",
        "call" => "Never contacted",
        "band" => "Not contacted on this band",
        "mode" => "Not contacted in this mode",
        _ => "",
    }
}

/// "14.074.000"
pub fn dial(hz: f64) -> String {
    let s = format!("{:0>7}", hz.round() as i64);
    let n = s.len();
    format!("{}.{}.{}", &s[..n - 6], &s[n - 6..n - 3], &s[n - 3..])
}

/// Modes WSJT-X can be switched to from the page.
pub const WSJTX_MODES: [&str; 8] = ["FT8", "FT4", "WSPR", "JT65", "JT9", "Q65", "FST4", "MSK144"];

/// Standard dial frequencies (Hz) by mode and band, from WSJT-X's own default list.
pub fn dial_table(mode: &str) -> &'static [(&'static str, i64)] {
    match mode {
        "FT8" => &[
            ("160m", 1_840_000),
            ("80m", 3_573_000),
            ("60m", 5_357_000),
            ("40m", 7_074_000),
            ("30m", 10_136_000),
            ("20m", 14_074_000),
            ("17m", 18_100_000),
            ("15m", 21_074_000),
            ("12m", 24_915_000),
            ("10m", 28_074_000),
            ("6m", 50_313_000),
            ("2m", 144_174_000),
            ("70cm", 432_174_000),
        ],
        "FT4" => &[
            ("80m", 3_575_000),
            ("40m", 7_047_500),
            ("30m", 10_140_000),
            ("20m", 14_080_000),
            ("17m", 18_104_000),
            ("15m", 21_140_000),
            ("12m", 24_919_000),
            ("10m", 28_180_000),
            ("6m", 50_318_000),
            ("2m", 144_170_000),
        ],
        "WSPR" => &[
            ("160m", 1_836_600),
            ("80m", 3_568_600),
            ("60m", 5_364_700),
            ("40m", 7_038_600),
            ("30m", 10_138_700),
            ("20m", 14_095_600),
            ("17m", 18_104_600),
            ("15m", 21_094_600),
            ("12m", 24_924_600),
            ("10m", 28_124_600),
            ("6m", 50_293_000),
            ("2m", 144_489_000),
        ],
        "JT65" => &[
            ("80m", 3_570_000),
            ("40m", 7_076_000),
            ("30m", 10_138_000),
            ("20m", 14_076_000),
            ("17m", 18_102_000),
            ("15m", 21_076_000),
            ("12m", 24_917_000),
            ("10m", 28_076_000),
            ("6m", 50_310_000),
        ],
        "JT9" => &[
            ("80m", 3_572_000),
            ("40m", 7_078_000),
            ("30m", 10_140_000),
            ("20m", 14_078_000),
            ("17m", 18_104_000),
            ("15m", 21_078_000),
            ("12m", 24_919_000),
            ("10m", 28_078_000),
            ("6m", 50_312_000),
        ],
        _ => &[],
    }
}
pub const DIAL_MODES: [&str; 5] = ["FT8", "FT4", "WSPR", "JT65", "JT9"];
/// The band a dial frequency sits in, for the band picker ("20m"), from any mode's list (within 150 kHz).
pub fn band_of(hz: f64) -> Option<&'static str> {
    for m in DIAL_MODES {
        for (b, f) in dial_table(m) {
            if (*f as f64 - hz).abs() < 150_000.0 {
                return Some(b);
            }
        }
    }
    None
}

/// Start of the period a decode or transmission belongs to (HHMMSS of today, yesterday's when that is ahead of now), ms.
pub fn period_start(utc: &str, now: f64) -> f64 {
    let b = utc.as_bytes();
    if b.len() != 6 || !b.iter().all(|c| c.is_ascii_digit()) {
        return f64::NAN;
    }
    let day = (now / 86_400_000.0).floor() * 86_400_000.0;
    let n = |a: usize, z: usize| utc[a..z].parse::<f64>().unwrap_or(0.0);
    let t = day + (n(0, 2) * 3600.0 + n(2, 4) * 60.0 + n(4, 6)) * 1000.0;
    if t > now + 60_000.0 {
        t - 86_400_000.0
    } else {
        t
    }
}
/// The same to the half second: WSJT-X sends FT4's 7.5 s as 7.
fn slot_start(utc: &str, p: f64, now: f64) -> f64 {
    let t = period_start(utc, now);
    if p % 1000.0 != 0.0 {
        (t / p).round() * p
    } else {
        t
    }
}
/// The last moment an answer to a decode still goes out in the next period (src/features/wsjtx.ts answerDeadline).
pub fn answer_deadline(utc: &str, period_s: f64, now: f64) -> f64 {
    let p = period_s * 1000.0;
    let late = p * 0.1;
    slot_start(utc, p, now) + p + late
}
/// A click now waits for the next slot: more than a third of ours has gone (5 s on FT8). The server's rule: TOO_LATE.
pub fn waits_for_next(utc: &str, period_s: f64, now: f64) -> bool {
    let p = period_s * 1000.0;
    // JS `%` keeps the sign of the dividend, as Rust's does
    let x = (now - slot_start(utc, p, now)) % (2.0 * p) - p;
    period_s <= 15.0 && x >= p / 3.0
}
