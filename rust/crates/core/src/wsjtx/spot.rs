//! Where to put our signal (`quietSpots`, `cqSpot` and `answerSpot` of `src/features/digital/bands.ts`): the widest gaps
//! between what was decoded lately.

use super::slot::{decode_at, signal_hz};
use super::types::{DecodeOut, Instance};
use crate::jsutil;
use crate::rules60::is_60m;

/// The flat part of the audio passband, and the gap past which a wider one is no better.
const SPAN_LO: f64 = 400.0;
const SPAN_HI: f64 = 2600.0;
const ENOUGH_HZ: f64 = 200.0;
/// How far up to go: past it only where something was heard.
const SURE_HZ: f64 = 2400.0;
/// Near enough clear to stay where we are.
const STAY_HZ: f64 = 50.0;

/// A clear offset.
#[derive(Debug, Clone, PartialEq)]
pub struct QuietSpot {
    pub df: f64,
    pub text: String,
}

fn counts(d: &DecodeOut) -> bool {
    d.d.is_new && !d.d.off_air && !d.d.low_confidence
}

fn heard_to(inst: &Instance) -> f64 {
    let top = inst
        .decodes
        .iter()
        .filter(|d| counts(d))
        .fold(SURE_HZ, |m, d| m.max(d.d.df));
    SPAN_HI.min(top)
}

fn parity(ms: f64, p: f64) -> f64 {
    jsutil::round((ms % 86_400_000.0) / p) % 2.0
}

struct Spots {
    out: Vec<QuietSpot>,
    /// Signal width and the frequencies in use, when enough was heard to say.
    clear: Option<(f64, Vec<f64>)>,
}

/// Clear Hz on the nearer side of a signal `w` wide that starts at f (negative: it would sit on somebody).
fn clear_at(f: f64, w: f64, used: &[f64]) -> f64 {
    used.iter().fold(ENOUGH_HZ, |m, &u| {
        m.min(if u >= f { u - (f + w) } else { f - (u + w) })
    })
}

/// `slot`: the odd (1) or even (0) periods we will transmit in, else those of our last transmission. `also`: a
/// frequency to keep off.
fn spots(inst: &Instance, now: f64, slot: Option<f64>, also: Option<f64>) -> Spots {
    let none = Spots {
        out: Vec::new(),
        clear: None,
    };
    let Some(st) = &inst.status else { return none };
    let p = st.period_s() * 1000.0;
    let w = signal_hz(&st.mode, &st.sub_mode, st.tr_period.map(f64::from)).ceil();
    let band = inst.decodes.last().and_then(|d| d.band.as_deref());
    let recent: Vec<&DecodeOut> = inst
        .decodes
        .iter()
        .filter(|d| {
            d.d.is_new
                && !d.d.off_air
                && d.band.as_deref() == band
                && now - decode_at(&d.utc, now) < 20.0 * p
                && inst.band_since.is_none_or(|s| d.at >= s)
        })
        .collect();
    let par = |utc: &str| parity(decode_at(utc, now), p);
    let ours = slot.or_else(|| inst.sent.last().map(|m| par(&m.utc)));
    let own: Vec<&DecodeOut> = match ours {
        Some(ours) => recent
            .iter()
            .copied()
            .filter(|d| par(&d.utc) == ours)
            .collect(),
        None => Vec::new(),
    };
    let use_own = own.len() >= 8;
    let ds = if use_own { own } else { recent };
    if ds.len() < 8 {
        return none;
    }
    let used: Vec<f64> = ds.iter().map(|d| d.d.df).chain(also).collect();
    let mut all: Vec<(f64, f64)> = Vec::new();
    let hi = heard_to(inst);
    let mut f = SPAN_LO;
    while f + w <= hi {
        let gap = clear_at(f, w, &used);
        if gap >= 15.0 {
            all.push((f, gap));
        }
        f += 10.0;
    }
    all.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then((a.0 - 1500.0).abs().total_cmp(&(b.0 - 1500.0).abs()))
    });
    let mut out: Vec<(f64, f64)> = Vec::new();
    for c in all {
        if out.iter().all(|o| (o.0 - c.0).abs() >= 150.0) {
            out.push(c);
        }
        if out.len() == 3 {
            break;
        }
    }
    let out = out
        .into_iter()
        .map(|(df, gap)| {
            let text = if gap >= ENOUGH_HZ {
                "nobody heard within 200 Hz".to_string()
            } else {
                format!("{} Hz clear on each side", jsutil::number_to_string(gap))
            };
            let other = if use_own {
                ""
            } else {
                ", going by the other slot"
            };
            QuietSpot {
                df,
                text: text + other,
            }
        })
        .collect();
    Spots {
        out,
        clear: Some((w, used)),
    }
}

/// Clear offsets to transmit on, at most three.
pub fn quiet_spots(inst: &Instance, now: f64) -> Vec<QuietSpot> {
    spots(inst, now, None, None).out
}

fn move_to(inst: &Instance, now: f64, slot: Option<f64>, also: Option<f64>) -> Option<f64> {
    let st = inst.status.as_ref()?;
    if !matches!(st.mode.as_str(), "FT8" | "FT4") || st.special_op.is_some_and(|s| s != 0) {
        return None;
    }
    let s = spots(inst, now, slot, also);
    let (w, used) = s.clear?;
    let first = s.out.first()?.df;
    let tx = f64::from(st.tx_df);
    let stay = tx >= 200.0 && tx <= heard_to(inst) && clear_at(tx, w, &used) >= STAY_HZ;
    (!stay).then_some(first)
}

/// Where to move our signal before a CQ: the clearest spot, or None to stay. `slot`: the odd (1) or even (0) periods
/// it will go out in, when that is known.
pub fn cq_spot(inst: &Instance, now: f64, slot: Option<f64>) -> Option<f64> {
    move_to(inst, now, slot, None)
}

/// The same before answering a station: what counts is the slot we answer in, which is the one they do not transmit in,
/// and their own frequency is taken. 60 m keeps its spot.
pub fn answer_spot(inst: &Instance, time_ms: u32, df: f64, now: f64) -> Option<f64> {
    let st = inst.status.as_ref()?;
    if is_60m(st.dial_hz) {
        return None;
    }
    let theirs = parity(f64::from(time_ms), st.period_s() * 1000.0);
    move_to(inst, now, Some(1.0 - theirs), Some(df))
}
