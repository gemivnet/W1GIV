//! US 60 m rules (47 CFR 97.303(h)), the port of `src/rules60.ts`: enforced wherever the server can make the radio
//! transmit.
//!
//! - the segment 5351.5 to 5366.5 kHz: any Part 97 mode up to 2.8 kHz wide, at most 9.15 W ERP;
//! - the channels centred on 5332, 5348, 5373 and 5405 kHz: 2.8 kHz wide, USB voice, CW and data, 100 W PEP ERP, the
//!   signal's middle within [`CENTRE_TOL_HZ`] of the channel centre;
//! - nothing else on 60 m.

use crate::jsutil;
use crate::v8math;

/// The segment's lower edge, Hz.
pub const SEGMENT_LO: f64 = 5_351_500.0;
/// The segment's upper edge, Hz.
pub const SEGMENT_HI: f64 = 5_366_500.0;
/// The segment's power limit, W ERP.
pub const SEGMENT_ERP_W: f64 = 9.15;
/// The channel centres, Hz.
pub const CHANNELS_60: [f64; 4] = [5_332_000.0, 5_348_000.0, 5_373_000.0, 5_405_000.0];
/// Half a channel's width, Hz.
pub const CHANNEL_HALF_HZ: f64 = 1_400.0;
/// How far a channel signal's middle may sit from the channel centre.
pub const CENTRE_TOL_HZ: f64 = 50.0;
/// The channels' power limit, W ERP.
pub const CHANNEL_ERP_W: f64 = 100.0;
/// The words every refusal ends with.
pub const RULE_60: &str = "US 60 m: the 5351.5 to 5366.5 kHz segment (9.15 W ERP, up to 2.8 kHz wide) or the channels at 5332, 5348, 5373 and 5405 kHz (USB voice, CW, data; 100 W ERP)";

/// The USB dial for each channel (1.5 kHz below its centre).
pub fn channel_dials() -> [f64; 4] {
    CHANNELS_60.map(|c| c - 1_500.0)
}

pub fn is_60m(hz: f64) -> bool {
    (5_250_000.0..=5_450_000.0).contains(&hz)
}

/// The antenna gain over a dipole from `W1GIV_60M_GAIN_DBD` (`Number(env ?? 0)`, 0 when that is no finite number).
pub fn gain_dbd(env: Option<&str>) -> f64 {
    let g = env.map_or(0.0, jsutil::number);
    if g.is_finite() { g } else { 0.0 }
}

/// The most the radio may put out for an ERP limit, rounded down to 0.1 W.
pub fn radio_watts(erp_w: f64, gain_dbd: f64) -> f64 {
    let g = if gain_dbd.is_finite() { gain_dbd } else { 0.0 };
    ((erp_w / v8math::pow10(g / 10.0)) * 10.0).floor() / 10.0
}

/// Segment or channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Segment,
    Channel,
}

/// Where a signal may legally sit on 60 m.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Where {
    pub kind: Kind,
    /// The most the radio may put out there.
    pub max_w: f64,
    /// The channel centre, for a channel.
    pub channel: Option<f64>,
}

/// Where a signal occupying `lo..hi` Hz sits: the segment, a channel, or nowhere legal.
pub fn where60(lo: f64, hi: f64, gain_dbd: f64) -> Option<Where> {
    if lo >= SEGMENT_LO && hi <= SEGMENT_HI {
        return Some(Where {
            kind: Kind::Segment,
            max_w: radio_watts(SEGMENT_ERP_W, gain_dbd),
            channel: None,
        });
    }
    CHANNELS_60
        .into_iter()
        .find(|c| lo >= c - CHANNEL_HALF_HZ && hi <= c + CHANNEL_HALF_HZ)
        .map(|c| Where {
            kind: Kind::Channel,
            max_w: radio_watts(CHANNEL_ERP_W, gain_dbd),
            channel: Some(c),
        })
}

/// The spectrum a hamlib mode occupies with the dial at `dial` (audio from 300 Hz to 2.7 kHz for sideband). None for
/// AM, FM and the rest: wider than 2.8 kHz or not allowed.
pub fn span_of(dial: f64, mode: &str) -> Option<(f64, f64)> {
    match mode.to_uppercase().as_str() {
        "CW" | "CWR" | "RTTY" | "RTTYR" => Some((dial - 150.0, dial + 150.0)),
        "USB" | "PKTUSB" => Some((dial + 300.0, dial + 2_700.0)),
        "LSB" | "PKTLSB" => Some((dial - 2_700.0, dial - 300.0)),
        _ => None,
    }
}

fn khz(hz: f64) -> String {
    let n = hz / 1000.0;
    if n.abs() >= 1e21 {
        jsutil::number_to_string(n)
    } else {
        jsutil::to_fixed(n, 1)
    }
}

/// Why a transmission would break the 60 m rules, or None when it is fine (or not on 60 m). `lo..hi` is the signal;
/// `watts` the radio's output when known.
pub fn check60(lo: f64, hi: f64, mode: &str, watts: Option<f64>, gain_dbd: f64) -> Option<String> {
    if !is_60m(lo) && !is_60m(hi) {
        return None;
    }
    let m = mode.to_uppercase();
    if matches!(
        m.as_str(),
        "AM" | "FM" | "WFM" | "AMS" | "PKTFM" | "PKTAM" | "FMN"
    ) {
        return Some(format!("{m} is not allowed on 60 m ({RULE_60})."));
    }
    let Some(w) = where60(lo, hi, gain_dbd) else {
        return Some(format!(
            "{} to {} kHz is outside the 60 m allocation ({RULE_60}).",
            khz(lo),
            khz(hi)
        ));
    };
    if let Some(c) = w.channel {
        if m.contains("LSB") {
            return Some(
                "LSB is not allowed in the 60 m channels: USB voice, CW and data only.".into(),
            );
        }
        if ((lo + hi) / 2.0 - c).abs() > CENTRE_TOL_HZ {
            let how = if m.starts_with("CW") {
                format!("put the CW carrier on {} kHz", khz(c))
            } else if m.starts_with("RTTY") {
                format!("centre the signal on {} kHz", khz(c))
            } else {
                let audio = if m.contains("PKT") {
                    " with the audio centred on 1500 Hz"
                } else {
                    ""
                };
                format!("set the USB dial to {} kHz{audio}", khz(c - 1_500.0))
            };
            return Some(format!(
                "In the 60 m channels the signal must be centred on the channel centre ({} kHz): {how}.",
                khz(c)
            ));
        }
    }
    match watts {
        Some(watts) if watts > w.max_w + 0.05 => {
            let (kind, erp) = match w.kind {
                Kind::Segment => ("segment", "9.15"),
                Kind::Channel => ("channel", "100"),
            };
            Some(format!(
                "{} W is over the 60 m {kind} limit of {} W from the radio ({erp} W ERP).",
                jsutil::number_to_string(watts),
                jsutil::number_to_string(w.max_w)
            ))
        }
        _ => None,
    }
}

/// The radio power limit at a dial frequency for a mode, or None when not on 60 m or not legal there at all.
pub fn limit60(dial: f64, mode: &str, gain_dbd: f64) -> Option<f64> {
    if !is_60m(dial) {
        return None;
    }
    let (lo, hi) = span_of(dial, mode)?;
    if check60(lo, hi, mode, None, gain_dbd).is_some() {
        return None;
    }
    where60(lo, hi, gain_dbd).map(|w| w.max_w)
}
