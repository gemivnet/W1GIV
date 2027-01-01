//! What the advice reads from the live WSJT-X link, the rig watcher and boost, as plain values. The hub fills these
//! in; the names are those of `Instance` and `DecodeOut` in `src/features/wsjtx.ts`, so a test can build them from
//! the same JSON.

use serde::Deserialize;
use serde_json::Value;
use w1giv_core::wsjtx::slot::{self, band_of};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct View {
    /// `hub.pick(id)`: the instance asked for, else the one heard from last.
    pub instance: Option<Instance>,
    /// `hub.pick()`: the one heard from last. Only needed when it is not `instance` (an id was asked for).
    pub latest: Option<Box<Instance>>,
    /// `hub.heldReason()` says something.
    pub held: bool,
    /// `hub.boost?.active`.
    pub boost_active: bool,
    /// The active rig as its watcher sees it; None with no active rig.
    pub rig: Option<Rig>,
    /// `quietSpots(inst)` (`digital/bands.ts`, the choice of a clear spot): `[{df, text}]`.
    pub quiet: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Rig {
    pub online: bool,
    pub power: Option<f64>,
    pub freq: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Instance {
    pub id: String,
    /// ISO time of its last packet.
    pub last_seen: String,
    pub status: Option<Status>,
    pub decodes: Vec<Decode>,
    pub logged: Vec<Logged>,
    pub band_since: Option<String>,
    pub notices: Vec<Notice>,
    pub wait: Option<Wait>,
    pub tries: Option<Tries>,
    /// The transmission going out now.
    pub tx_acc: Option<TxAcc>,
    pub meter: Option<Meter>,
    /// The last fresh decode from each call that addressed us, in the order first kept (`addressed.values()`).
    pub addressed: Vec<Caller>,
    /// Since when (ms) this instance's decodes have been received without a gap.
    pub watch_since: Option<i64>,
    /// What the server last asked WSJT-X to send.
    pub asked: Option<Asked>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Asked {
    pub cq: bool,
    pub call: Option<String>,
    pub at: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    pub dial_hz: f64,
    pub mode: String,
    pub tx_message: String,
    pub tx_enabled: bool,
    pub transmitting: bool,
    pub de_call: String,
    pub de_grid: String,
    pub tr_period: Option<f64>,
}

impl Status {
    /// `bandOf(st.dialHz)`.
    pub fn band(&self) -> String {
        band_of(self.dial_hz)
    }

    /// `periodS`.
    pub fn period_s(&self) -> f64 {
        slot::period_s(&self.mode, self.tr_period)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Decode {
    pub seq: i64,
    /// HHMMSS.
    pub utc: String,
    pub at: String,
    pub band: Option<String>,
    pub call: Option<String>,
    pub grid: Option<String>,
    pub message: String,
    pub snr: i64,
    pub cq: bool,
    pub to_me: bool,
    pub low_confidence: bool,
    pub is_new: bool,
    pub off_air: bool,
    pub dupe: bool,
    pub moved: bool,
    pub no_grid: bool,
    /// Set for a CQ that is not for us.
    pub not_for_me: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Logged {
    pub at: String,
    pub call: String,
    pub band: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Notice {
    pub at: String,
    pub text: String,
    pub level: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Wait {
    pub dx: String,
    pub until: i64,
    pub replied: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Tries {
    pub key: String,
    pub n: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TxAcc {
    pub start: i64,
    pub band: String,
    pub freq: f64,
    pub mode: String,
    pub msg: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Meter {
    pub band: Option<String>,
    pub peak_swr: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Caller {
    pub call: String,
    pub band: String,
    pub at: i64,
    pub message: String,
}
