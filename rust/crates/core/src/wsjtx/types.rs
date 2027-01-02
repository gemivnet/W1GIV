//! What WSJT-X says and what the server keeps about each instance. [`Instance`] holds the plain fields of the
//! TypeScript's `Instance`; timers, sockets and promises are the hub's. All times are milliseconds since 1970 (the
//! TypeScript keeps some as ISO text: [`iso`] writes it back).

use super::cqrun::CqRun;
use super::queue::Queued;
use crate::jsutil::Num;
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

/// `new Date(ms).toISOString()`.
pub fn iso(ms: f64) -> String {
    crate::log::iso_from_ms(ms as i64)
}

/// A Status message.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The dial frequency; 0 while the radio does not answer.
    pub dial_hz: f64,
    pub mode: String,
    /// The DX Call box. It keeps the last station through a CQ.
    pub dx_call: String,
    pub report: String,
    pub tx_mode: String,
    /// Enable Tx.
    pub tx_enabled: bool,
    pub transmitting: bool,
    pub decoding: bool,
    pub rx_df: u32,
    pub tx_df: u32,
    pub de_call: String,
    pub de_grid: String,
    pub dx_grid: String,
    pub tx_watchdog: bool,
    pub sub_mode: String,
    pub fast_mode: bool,
    /// Seconds; None when not set.
    pub tr_period: Option<u32>,
    pub config: String,
    /// The message sent last until the next transmission starts: it never says what goes out next.
    pub tx_message: String,
    /// 0 none, 1 NA VHF, 2 EU VHF, 3 Field Day, 4 RTTY Roundup, 5 WW Digi, 6 Fox, 7 Hound, 8 ARRL Digi. None: an old
    /// version that does not send it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub special_op: Option<u8>,
    /// Hz. The outer None: not sent; the inner: not set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freq_tolerance: Option<Option<u32>>,
}

impl Status {
    /// Seconds per T/R period.
    pub fn period_s(&self) -> f64 {
        super::slot::period_s(&self.mode, self.tr_period.map(f64::from))
    }
    pub fn period_ms(&self) -> f64 {
        self.period_s() * 1000.0
    }
    /// The RF span of the signal.
    pub fn tx_span(&self) -> (f64, f64) {
        super::slot::tx_span(
            self.dial_hz,
            f64::from(self.tx_df),
            &self.mode,
            &self.sub_mode,
            self.tr_period.map(f64::from),
        )
    }
    pub fn band(&self) -> String {
        super::slot::band_of(self.dial_hz)
    }
}

/// A decode as WSJT-X sends it, and as a Reply sends it back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decode {
    /// False: band activity sent again (after a Replay).
    pub is_new: bool,
    /// Time of day, ms.
    pub time_ms: u32,
    pub snr: i32,
    pub dt: f64,
    /// Audio offset in Hz. A WSPR line's can be negative.
    pub df: f64,
    pub mode: String,
    pub message: String,
    pub low_confidence: bool,
    pub off_air: bool,
}

/// A WSPR decode.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WsprSpot {
    pub is_new: bool,
    pub time_ms: u32,
    pub snr: i32,
    pub dt: f64,
    pub freq_hz: f64,
    pub drift: i32,
    pub call: String,
    pub grid: String,
    pub power: i32,
    pub off_air: bool,
}

/// What a WSPR line adds to a decode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WsprExtra {
    pub freq_hz: f64,
    pub drift: i32,
    pub dbm: i32,
}

/// A decode with what the page needs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DecodeOut {
    pub d: Decode,
    pub seq: u64,
    /// The period it was sent in, "HHMMSS".
    pub utc: String,
    /// When it arrived, ms.
    pub at: f64,
    /// None on a WSPR line.
    pub band: Option<String>,
    pub cq: bool,
    pub call: Option<String>,
    pub grid: Option<String>,
    pub to_me: bool,
    /// Why the log still needs them.
    pub needed: Option<String>,
    pub dx: Option<bool>,
    pub dxcc: Option<f64>,
    /// A directed CQ that is not for us, in words.
    pub not_for_me: Option<String>,
    pub wspr: Option<WsprExtra>,
    /// Worked from this QTH on this band in a data mode: never shown, never answered by itself.
    pub dupe: bool,
    /// Worked on this band, but from another grid, or activating POTA now.
    pub moved: bool,
    /// No grid known from a call that could send one: nothing answers it by itself.
    pub no_grid: bool,
}

impl DecodeOut {
    /// The object the page gets, keys in the TypeScript's order.
    pub fn to_json(&self) -> Value {
        let d = &self.d;
        let mut m = Map::new();
        let mut put = |k: &str, v: Value| {
            m.insert(k.to_string(), v);
        };
        put("isNew", json!(d.is_new));
        put("timeMs", json!(d.time_ms));
        put("snr", json!(d.snr));
        put("dt", json!(Num(d.dt)));
        put("df", json!(Num(d.df)));
        put("mode", json!(d.mode));
        put("message", json!(d.message));
        put("lowConfidence", json!(d.low_confidence));
        put("offAir", json!(d.off_air));
        put("seq", json!(self.seq));
        put("utc", json!(self.utc));
        put("at", json!(iso(self.at)));
        if let Some(b) = &self.band {
            put("band", json!(b));
        }
        put("cq", json!(self.cq));
        put("call", json!(self.call));
        put("grid", json!(self.grid));
        put("toMe", json!(self.to_me));
        put("needed", json!(self.needed));
        if let Some(x) = self.dx {
            put("dx", json!(x));
        }
        if let Some(x) = self.dxcc {
            put("dxcc", json!(Num(x)));
        }
        if let Some(x) = &self.not_for_me {
            put("notForMe", json!(x));
        }
        if let Some(w) = self.wspr {
            put(
                "wspr",
                json!({ "freqHz": Num(w.freq_hz), "drift": w.drift, "dbm": w.dbm }),
            );
        }
        if self.dupe {
            put("dupe", json!(true));
        }
        if self.moved {
            put("moved", json!(true));
        }
        if self.no_grid {
            put("noGrid", json!(true));
        }
        Value::Object(m)
    }
}

/// A Configure request; anything left out stays as WSJT-X has it. Serialized with the TypeScript's key order.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WConfigure {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tr_period: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rx_df: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freq_tolerance: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dx_call: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dx_grid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generate: Option<bool>,
}

/// The last fresh decode from a call that addressed us on a band.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Caller {
    pub call: String,
    pub band: String,
    pub at: f64,
    pub utc: String,
    pub snr: i32,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Warn,
    Bad,
}

/// Something the server did on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub at: f64,
    pub text: String,
    pub level: Option<Level>,
}

/// A QSO WSJT-X logged, as the page lists it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Logged {
    pub at: f64,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub id: Option<i64>,
    pub error: Option<String>,
    pub pending: Option<i64>,
}

/// Transmissions of the current message to the current call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tries {
    pub key: String,
    pub n: u32,
    /// The server turned Enable Tx off after the last allowed call.
    pub stopped: bool,
    /// Enable Tx went off and then on again: the operator's own try.
    pub off: bool,
    pub manual: bool,
    pub tx_end: Option<f64>,
}

/// After the last allowed call: waiting for their answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Wait {
    pub dx: String,
    pub since: f64,
    pub until: f64,
    /// Our last message to them.
    pub last: String,
    pub replied: bool,
}

/// Where things stood: Halts, jobs, clicks, stops by the server or by hand, the dial and the mode.
#[derive(Debug, Clone, PartialEq)]
pub struct Untouched {
    pub halts: u64,
    pub calls: u64,
    pub stops: u32,
    pub stopped_at: Option<f64>,
    pub halt_sent: Option<f64>,
    pub dial_hz: f64,
    pub mode: String,
}

/// A wait given up for somebody else heard first in the same period: the station called goes first if it answers too.
#[derive(Debug, Clone, PartialEq)]
pub struct Passed {
    pub wait: Wait,
    pub utc: String,
    /// Who was answered instead.
    pub to: String,
    /// What would have changed had anything stopped transmitting or the operator picked something since.
    pub then: Untouched,
    /// When the station called was gone back to.
    pub back: Option<f64>,
}

/// One of our own transmissions, for the passband.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub utc: String,
    pub message: String,
    pub df: u32,
    pub at: f64,
}

/// The transmission in progress.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TxAcc {
    pub start: f64,
    pub band: String,
    pub freq: f64,
    pub mode: String,
    pub msg: String,
    pub watts: Option<f64>,
    pub swr: Vec<f64>,
    pub fwd: Vec<f64>,
    pub alc: Vec<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    pub t: f64,
    pub alc: Option<f64>,
    pub fwd: Option<f64>,
}

/// Meter readings of the current (or last) transmission.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meter {
    pub at: f64,
    pub swr: Option<f64>,
    pub peak_swr: Option<f64>,
    pub fwd: Option<f64>,
    pub alc: Option<f64>,
    pub band: String,
    pub set_w: Option<f64>,
    /// This transmission's readings, for the drive level.
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutoReplies {
    pub dx: String,
    pub n: u32,
}

/// The station the server last sent WSJT-X a Reply for.
#[derive(Debug, Clone, PartialEq)]
pub struct Answered {
    pub call: String,
    pub at: f64,
}

/// What the server last asked WSJT-X to send: a CQ, or a call to a station.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub cq: bool,
    pub call: Option<String>,
    pub at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LastTx {
    pub start: f64,
    pub end: f64,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Power60 {
    pub rid: Option<i64>,
    pub watts: Option<f64>,
    pub at: f64,
}

/// How many notices are kept.
pub const MAX_NOTICES: usize = 20;

/// What the server knows of one WSJT-X.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Instance {
    /// Which object this is: a WSJT-X that closed and came back has the same id and another number.
    pub born: u64,
    pub id: String,
    pub address: String,
    pub port: u16,
    pub version: String,
    pub last_seen: f64,
    pub status: Option<Status>,
    pub decodes: Vec<DecodeOut>,
    pub logged: Vec<Logged>,
    pub tries: Option<Tries>,
    pub wait: Option<Wait>,
    pub passed: Option<Passed>,
    /// When our last transmission to each station began, by "call|band".
    pub tried: IndexMap<String, f64>,
    /// "dx|other": the station we were calling went to work someone else.
    pub busy_dx: Option<String>,
    /// Transmissions in a row with the radio keyed but 0 W out.
    pub dead_tx: u32,
    /// How many times the server has stopped a transmission for a reason.
    pub stops: u32,
    pub notice: Option<Notice>,
    pub notices: Vec<Notice>,
    /// How many there have been in all: the log keeps every one (`digital::actions`).
    pub noted: u64,
    pub sent: Vec<Sent>,
    /// The dial and the mode the last of `sent` went out on.
    pub sent_on: Option<(f64, String)>,
    /// When the queued station was last let go to be called: its call may still be on its way.
    pub released_at: Option<f64>,
    /// When the dial last moved to another band.
    pub band_since: Option<f64>,
    pub tx_acc: Option<TxAcc>,
    pub last_decode_at: Option<f64>,
    pub meter: Option<Meter>,
    /// The period in which the server last answered a caller of our CQ.
    pub answered_utc: Option<String>,
    pub auto_replies: Option<AutoReplies>,
    /// The CQ the site last sent as free text.
    pub site_cq: Option<String>,
    pub run: Option<CqRun>,
    pub answered: Option<Answered>,
    pub asked: Option<Asked>,
    pub queued: Option<Queued>,
    pub last_tx: Option<LastTx>,
    /// When the server last turned Enable Tx off by itself.
    pub halt_sent: Option<f64>,
    /// When the server last sent something that turns Enable Tx on, or had it pressed.
    pub keyed_at: Option<f64>,
    /// When a stop came with a press of Enable Tx still on its way to WSJT-X: it is stopped when it lands.
    pub late_press: Option<f64>,
    /// When Enable Tx last went on without the server having done it: somebody at WSJT-X, as good as a click here.
    pub hand_at: Option<f64>,
    /// The port the last Status came from: two programs with one id take turns, and that is no hand on Enable Tx.
    pub status_port: Option<u16>,
    pub dial_since: Option<f64>,
    /// The band WSJT-X was on when a job moved the dial.
    pub job_band: Option<String>,
    /// When transmitting was last stopped other than with Halt on the site.
    pub stopped_at: Option<f64>,
    /// When Stop CQ left a contact to finish: nobody new is answered after it.
    pub no_cold_at: Option<f64>,
    /// When the first fresh decode arrived.
    pub watch_since: Option<f64>,
    /// Who addressed us, by "CALL|BAND" (fresh decodes only, kept 15 minutes), in the order first heard.
    pub addressed: IndexMap<String, Caller>,
    /// When each call was last decoded at all, by "CALL|BAND".
    pub seen: IndexMap<String, f64>,
    pub power60: Option<Power60>,
    pub power60_busy: bool,
    /// The radio's repeater shift as last read ("+", "-", "None").
    pub shift: Option<String>,
    pub shift_at: Option<f64>,
    pub shift_busy: bool,
    pub last60: Option<f64>,
    pub last_priv: Option<f64>,
    /// Why the transmission under way was stopped as outside the rules, once said.
    pub outside: Option<String>,
}

impl Instance {
    /// A new one, heard at `now`.
    pub fn new(id: &str, address: &str, port: u16, now: f64) -> Instance {
        static BORN: AtomicU64 = AtomicU64::new(1);
        Instance {
            born: BORN.fetch_add(1, Ordering::Relaxed),
            id: id.into(),
            address: address.into(),
            port,
            last_seen: now,
            ..Instance::default()
        }
    }

    /// Say what the server did on its own: the latest for the page's banner, the last 20 for its history.
    pub fn note(&mut self, now: f64, text: impl Into<String>, level: Option<Level>) {
        let n = Notice {
            at: now,
            text: text.into(),
            level,
        };
        self.notice = Some(n.clone());
        self.notices.insert(0, n);
        self.noted += 1;
        self.notices.truncate(MAX_NOTICES);
    }

    /// `status.dxCall`, bare; "" without a status.
    pub fn dx_call(&self) -> String {
        self.status
            .as_ref()
            .map_or_else(String::new, |s| super::text::bare(&s.dx_call))
    }
}
