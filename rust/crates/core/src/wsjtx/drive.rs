//! The audio drive, what the station app's poll is answered, and the receive filter (`src/features/txaudio.ts`,
//! `rxwidth.ts`, and `audioReport` of the TypeScript's Hub).

use super::cq::{CqSent, nobody_there, send_cq, start_run};
use super::guards::upper_median;
use super::link::STALE_MS;
use super::slot::band_of;
use super::text::bare;
use super::types::{Instance, Level, Status};
use crate::jsutil;
use crate::rules60::is_60m;
use std::collections::BTreeMap;

/// ALC above this (0..1 of the meter) is too much drive.
pub const ALC_HIGH: f64 = 0.3;
/// ALC under this leaves room to raise the drive.
pub const ALC_NONE: f64 = 0.15;
pub const VOL_MIN: f64 = 0.05;

/// The next playback level, or None to leave it.
pub fn audio_step(
    volume: f64,
    alc: Option<f64>,
    fwd: Option<f64>,
    set_w: Option<f64>,
) -> Option<f64> {
    if !(0.0..=1.0).contains(&volume) {
        return None;
    }
    let alc = alc?;
    let clamp = |v: f64| jsutil::round(v.clamp(VOL_MIN, 1.0) * 100.0) / 100.0;
    if alc > ALC_HIGH {
        let next = clamp(volume * if alc > 0.6 { 0.7 } else { 0.85 });
        return (next < volume).then_some(next);
    }
    // nothing at all out is no load, not a quiet drive: more audio would not help
    if fwd.is_some_and(|f| f < 1.0) {
        return None;
    }
    match (fwd, set_w) {
        (Some(fwd), Some(set_w))
            if alc < ALC_NONE && set_w > 0.0 && fwd < set_w * 0.8 && volume < 1.0 =>
        {
            let next = clamp((volume * 1.08).max(volume + 0.02));
            (next > volume).then_some(next)
        }
        _ => None,
    }
}

/// The station app's playback level and the server's last change to it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioState {
    pub volume: Option<f64>,
    pub at: Option<f64>,
    pub changed_at: Option<f64>,
    pub from: Option<f64>,
    pub reason: Option<String>,
    /// Hold Tx Freq in WSJT-X, as the app last saw it.
    pub hold: Option<bool>,
    /// The level each band was last left at: one level does not fit all of them (20 m takes more than 40 m).
    pub levels: BTreeMap<String, f64>,
    /// The band the level was last set for.
    pub band: Option<String>,
}

impl AudioState {
    /// For state `wsjtx.drive`: `20M=0.41,40M=0.3`.
    pub fn stored(&self) -> String {
        let one = |(b, v): (&String, &f64)| format!("{b}={}", jsutil::number_to_string(*v));
        self.levels.iter().map(one).collect::<Vec<_>>().join(",")
    }

    /// From state `wsjtx.drive`. What is not a level is left out: that band is then learned again.
    pub fn restore(&mut self, stored: &str) {
        self.levels = stored
            .split(',')
            .filter_map(|x| {
                let (b, v) = x.split_once('=')?;
                let v: f64 = v.parse().ok()?;
                (!b.is_empty() && (VOL_MIN..=1.0).contains(&v)).then(|| (b.to_string(), v))
            })
            .collect();
    }
}

/// The dial is on another band than the level was set for: the level that band was left at, once. None when it is not
/// known yet or is the one already set.
fn band_level(audio: &mut AudioState, dial_hz: f64, volume: f64, now: f64) -> Option<f64> {
    let band = band_of(dial_hz);
    if band.is_empty() || audio.band.as_deref() == Some(band.as_str()) {
        return None;
    }
    let level = audio.levels.get(&band).copied();
    let reason = format!("{}: the drive it had last time", band.to_lowercase());
    audio.band = Some(band);
    let level = level.filter(|l| (l - volume).abs() >= 0.005)?;
    audio.changed_at = Some(now);
    audio.from = Some(volume);
    audio.reason = Some(reason);
    Some(level)
}

/// The station app is there: it polled in the last 15 s.
pub fn helper_on(audio: &AudioState, now: f64) -> bool {
    audio.at.is_some_and(|at| now - at < 15_000.0)
}

/// Heard in the last minute and has a Status: the first such instance is the one the app's poll is about.
pub fn live(inst: &Instance, now: f64) -> bool {
    now - inst.last_seen < STALE_MS && inst.status.is_some()
}

/// Whether to have Hold Tx Freq ticked: without it a Reply takes our signal to the station's own frequency. `st` is the
/// first live instance's; `asked_at` when it was last asked for.
pub fn tick_hold(hold: Option<bool>, st: Option<&Status>, asked_at: f64, now: f64) -> bool {
    hold == Some(false)
        && now - asked_at > 60_000.0
        && st.is_some_and(|s| {
            matches!(s.mode.as_str(), "FT8" | "FT4")
                && s.special_op.is_none_or(|x| x == 0)
                && !s.transmitting
        })
}

/// A wanted Tx frequency is given up after this.
pub const MOVE_TX_MS: f64 = 5_000.0;
/// A press of Enable Tx, a radio restart or a WSJT-X start asked for is good this long.
pub const ENABLE_MS: f64 = 10_000.0;
pub const ASKED_MS: f64 = 60_000.0;

/// A WSJT-X restart and the CQ to send after it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Restart {
    pub at: Option<f64>,
    pub sent: bool,
    pub resume_cq: Option<String>,
    pub resume_run: bool,
    pub resume_band: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RestartStep {
    Nothing,
    /// Tell the app to restart WSJT-X.
    Restart,
    /// WSJT-X is back (the instance at this index): send this CQ again, mark it, start the run when asked and have
    /// Enable Tx pressed when it is off.
    Resume {
        index: usize,
        text: String,
        run: bool,
    },
    /// WSJT-X is back and nobody is at a page: the CQ is not sent. Note this on the instance at this index (warn).
    Unattended {
        index: usize,
        note: &'static str,
    },
}

pub const NOT_RESUMED: &str =
    "WSJT-X restarted. The CQ was not resumed: nobody is at a W1GIV page.";

/// What the app's poll does about a restart. `held`: transmitting is held; `page_at`: when a page last said someone is
/// at it. A CQ is called again only while somebody is ([`nobody_there`]).
pub fn restart_step(
    r: &mut Restart,
    instances: &[&Instance],
    held: bool,
    page_at: f64,
    now: f64,
) -> RestartStep {
    if r.at.is_some_and(|at| !r.sent && now - at < 60_000.0) {
        r.sent = true;
        return RestartStep::Restart;
    }
    let wanted = r.resume_cq.as_ref().is_some_and(|c| !c.is_empty());
    if wanted && r.at.is_none_or(|at| now - at > 180_000.0) {
        r.resume_cq = None; // too long ago: nobody is waiting for that CQ any more
        return RestartStep::Nothing;
    }
    if !(r.sent && wanted && r.at.is_some_and(|at| now - at > 25_000.0)) {
        return RestartStep::Nothing;
    }
    let back = instances.iter().position(|i| {
        now - i.last_seen < 5_000.0 && i.status.as_ref().is_some_and(|s| s.dial_hz > 0.0)
    });
    let Some(index) = back else {
        return RestartStep::Nothing;
    };
    let Some(text) = r.resume_cq.take() else {
        return RestartStep::Nothing;
    };
    let Some(st) = &instances[index].status else {
        return RestartStep::Nothing;
    };
    // only into the situation it was calling in: the operator may have moved on meanwhile
    if held || st.tx_enabled || st.transmitting || band_of(st.dial_hz) != r.resume_band {
        return RestartStep::Nothing;
    }
    if nobody_there(page_at, now) {
        return RestartStep::Unattended {
            index,
            note: NOT_RESUMED,
        };
    }
    RestartStep::Resume {
        index,
        text,
        run: r.resume_run,
    }
}

/// The CQ of [`RestartStep::Resume`]: sent at once, on the frequency WSJT-X has, its run started again when it had one.
/// `request_enable` goes into this poll's answer as `enableTx`.
pub fn resume_cq(inst: &mut Instance, text: &str, run: bool, now: f64) -> CqSent {
    let sent = send_cq(inst, text, None, true, now);
    if run {
        start_run(inst, text, now);
    }
    inst.note(now, "WSJT-X restarted: calling CQ again.", None);
    sent
}

/// The Tx frequency the server wants set, for the app's next poll.
#[derive(Debug, Clone, PartialEq)]
pub struct TxMove {
    /// [`Instance::born`] of the one it is for.
    pub born: u64,
    pub df: f64,
    pub at: f64,
}

/// The `txDf` of this poll, if any. Given up after [`MOVE_TX_MS`]; held back while that instance transmits.
pub fn take_move(ask: &mut Option<TxMove>, instances: &[&Instance], now: f64) -> Option<f64> {
    let m = ask.as_ref()?;
    if now - m.at > MOVE_TX_MS {
        *ask = None;
        return None;
    }
    let st = instances
        .iter()
        .find(|i| i.born == m.born)
        .and_then(|i| i.status.as_ref())?;
    if st.transmitting {
        return None;
    }
    let df = m.df;
    *ask = None;
    Some(df)
}

/// The Enable Tx press an answer asked for: that instance, that call.
#[derive(Debug, Clone, PartialEq)]
pub struct EnableFor {
    /// [`Instance::born`] of the one it is for.
    pub born: u64,
    pub call: String,
}

/// Whether the app is to press Enable Tx now, and whether the asked press is done with. `live`: the first instance for
/// which [`live`] is true; `for_answer`: whom the press is for, when it is an answer's and not a CQ's.
pub fn enable_tx(
    asked_at: Option<f64>,
    live: Option<&Instance>,
    for_answer: Option<&EnableFor>,
    held: bool,
    now: f64,
) -> (bool, bool) {
    let want = asked_at.is_some_and(|at| now - at < ENABLE_MS);
    let st = live.and_then(|i| i.status.as_ref().map(|s| (i, s)));
    let press = want
        && !held
        && st.is_some_and(|(i, s)| {
            !s.tx_enabled
                && (i.site_cq.as_ref().is_some_and(|c| !c.is_empty())
                    || for_answer.is_some_and(|f| f.born == i.born && f.call == bare(&s.dx_call)))
        });
    let done = press || (want && st.is_some_and(|(_, s)| s.tx_enabled));
    (press, done)
}

/// How soon the app polls again.
pub fn poll_ms(asked_at: Option<f64>, live: Option<&Instance>, now: f64) -> u32 {
    let st = live.and_then(|i| i.status.as_ref());
    let want = asked_at.is_some_and(|at| now - at < ENABLE_MS);
    if st.is_some_and(|s| s.transmitting || s.tx_enabled) || want {
        1000
    } else {
        5000
    }
}

/// The drive level to set now, or None. `inst` is the first live instance; `no_power_band` the band 0 W was last noted
/// on. On a band change the level that band was left at; else changes only on readings of this transmission from 4 s in,
/// at most one change per transmission.
pub fn drive_step(
    inst: &mut Instance,
    audio: &mut AudioState,
    no_power_band: &mut Option<String>,
    volume: f64,
    now: f64,
) -> Option<f64> {
    let st = inst.status.clone()?;
    if let Some(level) = band_level(audio, st.dial_hz, volume, now) {
        return Some(level);
    }
    let m = inst.meter.clone()?;
    if !st.transmitting || now - m.at > 2500.0 {
        return None;
    }
    if audio.changed_at.is_some_and(|c| now - c < 1500.0) {
        return None;
    }
    let acc = inst.tx_acc.clone();
    let fwds: &[f64] = match &acc {
        Some(a) if now - a.start >= 4000.0 => &a.fwd,
        _ => &[],
    };
    let med_fwd = (fwds.len() >= 3).then(|| upper_median(fwds)).flatten();
    match med_fwd {
        Some(f) if f < 1.0 => {
            let band = band_of(st.dial_hz);
            if no_power_band.as_deref() != Some(band.as_str()) {
                inst.note(
                    now,
                    format!(
                        "0 W out on {} while transmitting. If the next one is 0 W too, WSJT-X is restarted (its audio to the radio stops now and then).",
                        band.to_lowercase()
                    ),
                    Some(Level::Warn),
                );
                *no_power_band = Some(band);
            }
        }
        Some(f) if f >= 1.0 => *no_power_band = None,
        _ => {}
    }
    if let (Some(a), Some(c)) = (&acc, audio.changed_at)
        && c >= a.start
    {
        return None;
    }
    let since = acc.as_ref().map_or(now, |a| a.start) + 4000.0;
    let fresh: Vec<_> = m.samples.iter().filter(|x| x.t >= since).collect();
    let alcs: Vec<f64> = fresh.iter().filter_map(|x| x.alc).collect();
    let fwds: Vec<f64> = fresh.iter().filter_map(|x| x.fwd).collect();
    if alcs.len() < 3 {
        return None;
    }
    let alc = upper_median(&alcs)?;
    let fwd = upper_median(&fwds);
    let next = audio_step(volume, Some(alc), fwd, m.set_w);
    // 0 W says nothing about the level
    let band = band_of(st.dial_hz);
    if fwd.is_some_and(|f| f >= 1.0) && (VOL_MIN..=1.0).contains(&volume) && !band.is_empty() {
        let level = next.unwrap_or(jsutil::round(volume * 100.0) / 100.0);
        audio.levels.insert(band, level);
    }
    let next = next?;
    let pct = jsutil::number_to_string(jsutil::round(alc * 100.0));
    let text = |x: Option<f64>| x.map_or_else(|| "null".to_string(), jsutil::number_to_string);
    audio.changed_at = Some(now);
    audio.from = Some(volume);
    audio.reason = Some(if next < volume {
        format!("ALC {pct}%: drive down")
    } else {
        format!(
            "ALC {pct}%, {} W of {} W: drive up",
            text(fwd),
            text(m.set_w)
        )
    });
    Some(next)
}

/// The receive width FT8 and FT4 need, Hz.
pub const DATA_HZ: f64 = 3000.0;

/// What the receive-filter rule reads of the radio.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RigRead {
    pub online: bool,
    pub ptt: bool,
    pub mode: Option<String>,
    pub freq: Option<f64>,
    pub passband: Option<f64>,
}

/// The radio's filter, Hz, when it is too narrow for what WSJT-X is doing; None when it is fine, or nothing may be
/// changed now.
pub fn too_narrow(st: Option<&Status>, s: &RigRead) -> Option<f64> {
    let st = st?;
    if !matches!(st.mode.as_str(), "FT8" | "FT4") || st.transmitting || st.dial_hz == 0.0 {
        return None;
    }
    // 60 m has its own rules, and a mode set there is checked against them
    let freq = s.freq.filter(|f| *f != 0.0 && !f.is_nan())?;
    if !s.online
        || s.ptt
        || s.mode.as_deref() != Some("PKTUSB")
        || (freq - st.dial_hz).abs() > 100.0
        || is_60m(freq)
    {
        return None;
    }
    s.passband.filter(|p| *p != 0.0 && *p < DATA_HZ - 200.0)
}

/// A radio that will not take it is not asked for ever.
pub const WIDE_TRIES: u32 = 3;
pub const WIDE_EVERY_MS: f64 = 60_000.0;
/// The instance must have been heard this lately.
pub const WIDE_HEARD_MS: f64 = 15_000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct KeepWide {
    pub tried: u32,
    pub last: f64,
}

impl Default for KeepWide {
    fn default() -> Self {
        KeepWide {
            tried: 0,
            last: f64::NEG_INFINITY,
        }
    }
}

impl KeepWide {
    /// Whether to look at the radio now (with a live WSJT-X, a radio and nobody holding it).
    pub fn due(&self, now: f64) -> bool {
        now - self.last >= WIDE_EVERY_MS
    }
    /// The radio was read: set PKTUSB at [`DATA_HZ`] when this says so, and then note [`KeepWide::note`].
    pub fn step(&mut self, st: Option<&Status>, s: &RigRead, now: f64) -> Option<f64> {
        let Some(hz) = too_narrow(st, s) else {
            if s.passband.is_some_and(|p| p != 0.0 && p >= DATA_HZ - 200.0) {
                self.tried = 0;
            }
            return None;
        };
        if self.tried >= WIDE_TRIES {
            return None;
        }
        self.tried += 1;
        self.last = now;
        Some(hz)
    }
    pub fn note(hz: f64, mode: &str) -> String {
        format!(
            "The radio's receive filter was at {} Hz: set to 3000 Hz for {mode}.",
            jsutil::number_to_string(hz)
        )
    }
}
