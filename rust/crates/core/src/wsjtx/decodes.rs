//! What becomes of a decode before anything answers it (`onDecode`, `qthOf`, `gridUnknown` and `ignoredOf` of the
//! TypeScript's Hub): its times and mode, who was heard, and whether it is a dupe or a random.
//!
//! The order the hub keeps: [`decode_utc`]; `needed` from the log with [`needed_mode`]; [`is_dx`]; when the decode is
//! [`fresh`], `inst.watch_since` (unless low confidence), the message kept with [`decode_md`] and [`period_at`], then
//! [`note_heard`] (its `true` means log a contact that waited for their 73); [`super::text::cq_not_for_me`];
//! [`qth_verdict`]; [`grid_unknown`]; [`push_decode`]; then [`super::contact::busy_dx`],
//! [`super::contact::wait_reply`], [`super::contact::late_answer`] and [`super::contact::cq_auto`].

use super::link::MAX_DECODES;
use super::slot::hhmmss;
use super::text::{ParsedMessage, bare, can_send_grid, is_final, split_ws};
use super::types::{Caller, Decode, DecodeOut, Instance, WsprExtra, WsprSpot};
use crate::jsutil;

/// A grid heard from a station counts for 3 hours (the operator, 2027-01-01), on the page and for the log alike.
pub const GRID_KNOWN_MS: f64 = 3.0 * 3_600_000.0;
/// The mode "data" asked of the log for a dupe.
pub const DATA: &str = "DATA";

/// The period a decode was sent in, "HHMMSS".
pub fn decode_utc(time_ms: u32) -> String {
    hhmmss(f64::from(time_ms))
}

/// The mode a decode is kept under. WSJT-X marks it with one character.
pub fn decode_md(mode: &str, status_mode: Option<&str>) -> String {
    match mode {
        "~" => "FT8".into(),
        "+" => "FT4".into(),
        "`" => "FST4".into(),
        _ => status_mode.unwrap_or(mode).to_string(),
    }
}

/// The mode the log is asked about for "needed".
pub fn needed_mode(mode: &str, status_mode: Option<&str>) -> String {
    match mode {
        "~" => "FT8".into(),
        "+" => "FT4".into(),
        _ => status_mode.unwrap_or("FT8").to_string(),
    }
}

/// The period start in ms: today's date with WSJT-X's time of day (yesterday's when that is ahead of the clock).
pub fn period_at(time_ms: u32, wall: f64) -> f64 {
    // no time of day is a day or more (Qt's "no time" is all ones): what is heard then counts as heard now
    if time_ms >= 86_400_000 {
        return wall;
    }
    let day = (wall / 86_400_000.0).floor() * 86_400_000.0;
    let t = f64::from(time_ms);
    if day + t > wall + 60_000.0 {
        day - 86_400_000.0 + t
    } else {
        day + t
    }
}

/// The caller is outside the live station's own DXCC entity.
pub fn is_dx(entity: Option<f64>, home: Option<f64>) -> bool {
    let t = |x: Option<f64>| x.filter(|v| *v != 0.0 && !v.is_nan());
    matches!((t(entity), t(home)), (Some(a), Some(b)) if a != b)
}

/// A replayed decode is old and maybe from another band: it is listed, but it is no evidence of who called.
pub fn fresh(d: &Decode) -> bool {
    d.is_new && !d.off_air
}

/// Keep a decode line, at most 400.
pub fn push_decode(inst: &mut Instance, d: DecodeOut) {
    inst.decodes.push(d);
    if inst.decodes.len() > MAX_DECODES {
        let n = inst.decodes.len() - MAX_DECODES;
        inst.decodes.drain(..n);
    }
}

/// A WSPR spot as a decode line: "K1ABC FN42 37" (dBm), offset from the dial in Hz, drift kept.
pub fn wspr_line(w: &WsprSpot, dial_hz: f64, seq: u64, now: f64) -> DecodeOut {
    let t = f64::from(w.time_ms);
    let full = hhmmss(t);
    let utc = format!("{}00", &full[..full.len() - 2]);
    let message = jsutil::trim(&format!("{} {} {}", w.call, w.grid, w.power)).to_string();
    DecodeOut {
        d: Decode {
            is_new: w.is_new,
            time_ms: w.time_ms,
            snr: w.snr,
            dt: w.dt,
            df: if dial_hz != 0.0 {
                w.freq_hz - dial_hz
            } else {
                w.freq_hz
            },
            mode: "WSPR".into(),
            message,
            low_confidence: false,
            off_air: w.off_air,
        },
        seq,
        utc,
        at: now,
        call: Some(w.call.clone()).filter(|c| !c.is_empty()),
        grid: Some(w.grid.clone()).filter(|g| !g.is_empty()),
        wspr: Some(WsprExtra {
            freq_hz: w.freq_hz,
            drift: w.drift,
            dbm: w.power,
        }),
        ..DecodeOut::default()
    }
}

/// Forget who was heard over 15 minutes ago.
pub fn prune(inst: &mut Instance, now: f64) {
    inst.seen.retain(|_, t| now - *t <= 900_000.0);
    inst.addressed.retain(|_, c| now - c.at <= 900_000.0);
}

/// A fresh decode of a call on a band: note when it was heard, and whether it addressed us. True when it is their 73 to
/// us (the hub logs a contact that waited for it). Only for fresh decodes that are not low confidence.
pub fn note_heard(
    inst: &mut Instance,
    p: &ParsedMessage,
    band: &str,
    d: &Decode,
    utc: &str,
    now: f64,
) -> bool {
    let Some(call) = p.call.as_deref().filter(|c| !c.is_empty()) else {
        return false;
    };
    if band.is_empty() {
        return false;
    }
    let key = format!("{call}|{band}");
    inst.seen.insert(key.clone(), now);
    let up = jsutil::trim(&d.message).to_uppercase();
    let got73 = p.to_me && split_ws(&up).last().is_some_and(|x| is_final(x));
    if p.to_me {
        inst.addressed.insert(
            key,
            Caller {
                call: call.into(),
                band: band.into(),
                at: now,
                utc: utc.into(),
                snr: d.snr,
                message: jsutil::trim(&d.message).to_string(),
            },
        );
    }
    if inst.seen.len() > 3000 {
        prune(inst, now);
    }
    got73
}

/// `/^CQ POTA\b/i` on the trimmed message.
pub fn is_cq_pota(message: &str) -> bool {
    let b = jsutil::trim(message).as_bytes();
    b.len() >= 7
        && b[..7].eq_ignore_ascii_case(b"CQ POTA")
        && b.get(7)
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
}

/// The decodes kept from a call (bare) on a band.
fn of_call<'a>(
    inst: &'a Instance,
    c: &'a str,
    band: &'a str,
) -> impl DoubleEndedIterator<Item = &'a DecodeOut> {
    inst.decodes.iter().filter(move |x| {
        x.call
            .as_deref()
            .is_some_and(|k| !k.is_empty() && bare(k) == c)
            && x.band.as_deref() == Some(band)
    })
}

/// Worked from where they are now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Qth {
    pub dupe: bool,
    pub moved: bool,
}

/// What [`qth_verdict`] asks of the log and the spots.
pub trait QthLog {
    /// Spotted on POTA now.
    fn pota_active(&self, call: &str) -> bool;
    /// The grid it last sent, on any band, within [`GRID_KNOWN_MS`].
    fn recent_grid(&self, call: &str) -> Option<String>;
    /// Worked from this QTH on this band (in a data mode, or in any).
    fn worked_from_here(&self, call: &str, band: &str, grid: Option<&str>, data: bool) -> bool;
}

/// Whether a station was worked from where it is now: the grid it sends, else the last one it sent; a POTA activator
/// never counts as worked. `needed` is why the log still needs them.
pub fn qth_verdict(
    inst: &Instance,
    call: &str,
    band: &str,
    grid: Option<&str>,
    message: &str,
    needed: Option<&str>,
    log: &impl QthLog,
) -> Qth {
    if needed.is_some_and(|n| n != "mode") {
        return Qth::default(); // not worked on this band at all
    }
    let c = bare(call);
    let moved = Qth {
        dupe: false,
        moved: true,
    };
    let pota = is_cq_pota(message)
        || of_call(inst, &c, band).any(|x| is_cq_pota(&x.d.message))
        || log.pota_active(&c);
    if pota {
        return moved;
    }
    let g = grid
        .map(str::to_string)
        .or_else(|| {
            of_call(inst, &c, band)
                .rev()
                .find_map(|x| x.grid.clone().filter(|g| !g.is_empty()))
        })
        .or_else(|| log.recent_grid(&c));
    if log.worked_from_here(&c, band, g.as_deref(), true) {
        return Qth {
            dupe: true,
            moved: false,
        };
    }
    if log.worked_from_here(&c, band, g.as_deref(), false) {
        Qth::default()
    } else {
        moved
    }
}

/// A random: no grid in the message, none from it in the decodes kept or the last 3 hours, and a call that could send
/// one. `recent_grid`: the log has one from the last [`GRID_KNOWN_MS`].
pub fn grid_unknown(
    inst: &Instance,
    call: &str,
    grid: Option<&str>,
    now: f64,
    recent_grid: impl FnOnce(&str) -> bool,
) -> bool {
    if grid.is_some_and(|g| !g.is_empty()) || !can_send_grid(call) {
        return false;
    }
    let c = bare(call);
    if c == inst.dx_call() {
        return false; // the station being worked
    }
    let heard = inst.decodes.iter().any(|x| {
        now - x.at <= GRID_KNOWN_MS
            && x.grid.as_deref().is_some_and(|g| !g.is_empty())
            && x.call
                .as_deref()
                .is_some_and(|k| !k.is_empty() && bare(k) == c)
    });
    !heard && !recent_grid(&c)
}

/// The newest decode of a call on a band is a dupe or a random: never answered by itself.
pub fn ignored_of(inst: &Instance, call: &str, band: &str) -> bool {
    let c = bare(call);
    of_call(inst, &c, band)
        .next_back()
        .is_some_and(|d| d.dupe || d.no_grid)
}

/// Who called us on `band` in the last 10 minutes, newest first, at most 12: without the dupes and randoms.
pub fn callers<'a>(inst: &'a Instance, band: Option<&str>, now: f64) -> Vec<&'a Caller> {
    let mut out: Vec<&Caller> = inst
        .addressed
        .values()
        .filter(|c| {
            Some(c.band.as_str()) == band
                && now - c.at < super::cq::CALLED_MS
                && !ignored_of(inst, &c.call, &c.band)
        })
        .collect();
    out.sort_by(|a, b| b.at.total_cmp(&a.at));
    out.truncate(12);
    out
}

/// WSJT-X decodes every period it receives: the seconds since the last one when there was none for 3 periods while it
/// is online, which means its audio input stalled.
pub fn stalled_s(inst: &Instance, now: f64) -> Option<f64> {
    let st = inst.status.as_ref()?;
    let last = inst.last_decode_at.filter(|&t| t != 0.0)?;
    (now - inst.last_seen < super::link::STALE_MS && now - last > 3.0 * st.period_ms())
        .then(|| jsutil::round((now - last) / 1000.0))
}

#[cfg(test)]
mod time_tests {
    use super::period_at;

    #[test]
    fn a_time_past_the_end_of_a_day_is_not_believed() {
        let day = 86_400_000.0;
        let wall = 20_000.0 * day + 3_600_000.0;
        assert_eq!(period_at(0, wall), 20_000.0 * day);
        assert_eq!(period_at(86_399_000, wall), 19_999.0 * day + 86_399_000.0);
        for t in [86_400_000, 300_000_000, u32::MAX] {
            assert_eq!(period_at(t, wall), wall, "{t}");
        }
    }
}
