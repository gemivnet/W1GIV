//! The guards that keep WSJT-X, which keys the radio by itself, inside the rules: 60 m, the license class, a repeater
//! shift, SWR, a transmitter with no output, and the holds (`watch60`, `watchPrivileges`, `watchShift`, `watchSwr`,
//! `watchTx`, `heldReason` and `unkeyOrphan` of the TypeScript's Hub).

use super::act::{Act, stop};
use super::answer::Marks;
use super::slot::band_of;
use super::status::SwrLimits;
use super::types::{Instance, Level, Meter, Power60, Sample, Status, TxAcc};
use crate::jsutil;
use crate::privileges::{ClassSetting, check_privileges};
use crate::rules60::{check60, is_60m, where60};

/// What the 60 m guard asks of the hub.
#[derive(Debug, Clone, PartialEq)]
pub enum Act60 {
    /// Read the radio's power ([`power_read`] when it is back), unless a read is under way.
    Probe,
    /// Set the radio's power.
    SetPower {
        rid: i64,
        watts: f64,
    },
    Do(Act),
}

fn wrap(a: Vec<Act>) -> Vec<Act60> {
    a.into_iter().map(Act60::Do).collect()
}

/// US 60 m rules for WSJT-X. `gain_dbd`: [`crate::rules60::gain_dbd`].
pub fn watch60(inst: &mut Instance, next: &Status, gain_dbd: f64, now: f64) -> Vec<Act60> {
    if !is_60m(next.dial_hz) {
        return Vec::new();
    }
    let (lo, hi) = next.tx_span();
    let wrong = check60(lo, hi, "PKTUSB", None, gain_dbd);
    let pw = inst.power60.filter(|p| now - p.at < 20_000.0);
    let mut out = Vec::new();
    if pw.is_none_or(|p| now - p.at > 5_000.0) && !inst.power60_busy {
        inst.power60_busy = true;
        out.push(Act60::Probe);
    }
    if next.transmitting {
        // started now, or found on 60 m only now (the dial could not be read before): the power must be known. Later in
        // the same transmission one lost reading is no reason to stop, a frequency outside or a power over the limit is.
        let first = !inst
            .status
            .as_ref()
            .is_some_and(|was| was.transmitting && is_60m(was.dial_hz));
        let why = wrong.or_else(|| match pw.and_then(|p| p.watts) {
            Some(w) => check60(lo, hi, "PKTUSB", Some(w), gain_dbd),
            None => first.then(|| {
                "the server cannot read the radio's power, so the 60 m power limit cannot be checked."
                    .into()
            }),
        });
        if let Some(why) = why {
            out.extend(wrap(stop_outside(inst, why, now)));
        }
        return out;
    }
    out.extend(idle60(inst, next, wrong, pw, gain_dbd, now));
    out
}

/// A transmission outside the rules: halted on every status until it is off (a Halt can get lost), said once a
/// transmission ([`super::status::status_edges`] forgets it).
fn stop_outside(inst: &mut Instance, why: String, now: f64) -> Vec<Act> {
    let out = stop(inst, false, now);
    if inst.outside.is_none() {
        inst.note(now, format!("Transmit stopped: {why}"), Some(Level::Bad));
        inst.outside = Some(why);
    }
    out
}

/// 60 m while not transmitting: turn Enable Tx off, or the power down, before WSJT-X keys.
fn idle60(
    inst: &mut Instance,
    next: &Status,
    wrong: Option<String>,
    pw: Option<Power60>,
    gain_dbd: f64,
    now: f64,
) -> Vec<Act60> {
    if next.transmitting || !next.tx_enabled || now - inst.last60.unwrap_or(0.0) < 20_000.0 {
        return Vec::new();
    }
    let (lo, hi) = next.tx_span();
    let off = |inst: &mut Instance, why: &str| {
        inst.last60 = Some(now);
        let out = wrap(stop(inst, true, now));
        inst.note(
            now,
            format!("Enable Tx turned off: {why}"),
            Some(Level::Bad),
        );
        out
    };
    if let Some(w) = wrong {
        return off(inst, &format!("{w} Move the Tx offset or the dial."));
    }
    let Some(pw) = pw else {
        return Vec::new(); // reading now; decided when it comes back
    };
    let Some(watts) = pw.watts else {
        return off(
            inst,
            "the server cannot read the radio's power on 60 m, so it cannot keep to the 9.15 W ERP limit. Check the radio link on Tune & SWR.",
        );
    };
    let Some(over) = check60(lo, hi, "PKTUSB", Some(watts), gain_dbd) else {
        return Vec::new();
    };
    let Some(lim) = where60(lo, hi, gain_dbd).map(|w| w.max_w) else {
        return Vec::new();
    };
    let Some(rid) = pw.rid.filter(|&r| r != 0) else {
        return off(inst, &over);
    };
    inst.last60 = Some(now);
    inst.power60 = None;
    inst.note(
        now,
        format!(
            "Power turned down to {} W: the 60 m limit.",
            jsutil::number_to_string(lim)
        ),
        Some(Level::Warn),
    );
    vec![Act60::SetPower { rid, watts: lim }]
}

/// The radio's power has been read (`None, None` when it could not be).
pub fn power_read(
    inst: &mut Instance,
    rid: Option<i64>,
    watts: Option<f64>,
    gain_dbd: f64,
    now: f64,
) -> Vec<Act60> {
    inst.power60_busy = false;
    let p = Power60 {
        rid,
        watts,
        at: now,
    };
    inst.power60 = Some(p);
    match inst.status.clone() {
        Some(st) if is_60m(st.dial_hz) => {
            let (lo, hi) = st.tx_span();
            let wrong = check60(lo, hi, "PKTUSB", None, gain_dbd);
            idle60(inst, &st, wrong, Some(p), gain_dbd, now)
        }
        _ => Vec::new(),
    }
}

/// A data signal outside the class's privileges turns Enable Tx off before WSJT-X keys, and a transmission outside them
/// is halted at once, also when it moves there. A class that is set and cannot be read: nothing may go out.
pub fn watch_privileges(
    inst: &mut Instance,
    next: &Status,
    class: ClassSetting,
    now: f64,
) -> Vec<Act> {
    let unread = class.unreadable();
    if unread.is_none() && (class.class().is_none() || next.dial_hz == 0.0) {
        return Vec::new();
    }
    let (lo, hi) = next.tx_span();
    let why = unread
        .map(str::to_string)
        .or_else(|| check_privileges(class.class(), lo, hi));
    let Some(why) = why else {
        return Vec::new();
    };
    if next.transmitting {
        return stop_outside(inst, why, now);
    }
    if !next.tx_enabled || now - inst.last_priv.unwrap_or(0.0) < 20_000.0 {
        return Vec::new();
    }
    inst.last_priv = Some(now);
    let out = stop(inst, true, now);
    inst.note(
        now,
        format!("Enable Tx turned off: {why} Change the license class in Settings if it is wrong."),
        Some(Level::Bad),
    );
    out
}

/// How often a shift that will not clear is tried again, and how long between.
pub const SHIFT_CLEAR_TRIES: u32 = 5;
pub const SHIFT_CLEAR_WAIT_MS: u64 = 3_000;
pub const SHIFT_NOT_CLEARED: &str =
    "The repeater shift could not be cleared: set DUP off on the radio.";

/// `+` or `-`.
pub fn shifted(x: Option<&str>) -> bool {
    matches!(x, Some("+" | "-"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActShift {
    /// Read the radio's shift, then [`shift_read`].
    Read,
    /// Set the radio to simplex (tried [`SHIFT_CLEAR_TRIES`] more times); `inst.shift = "None"` once done.
    Clear {
        rid: i64,
    },
    Do(Act),
}

/// A repeater shift left on the radio: while Enable Tx is on it is read at most every 15 s.
pub fn watch_shift(inst: &mut Instance, next: &Status, now: f64) -> Vec<ActShift> {
    if !next.tx_enabled && !next.transmitting {
        return Vec::new();
    }
    let started = next.transmitting && !inst.status.as_ref().is_some_and(|s| s.transmitting);
    let age = now - inst.shift_at.unwrap_or(0.0);
    if started && shifted(inst.shift.as_deref()) && age < 30_000.0 {
        let out = stop(inst, false, now);
        inst.note(
            now,
            format!(
                "Transmit stopped: the radio has a repeater shift (DUP{}) set, which moves the transmit frequency.",
                inst.shift.as_deref().unwrap_or_default()
            ),
            Some(Level::Bad),
        );
        return out.into_iter().map(ActShift::Do).collect();
    }
    if inst.shift_busy || age < 15_000.0 {
        return Vec::new();
    }
    inst.shift_busy = true;
    vec![ActShift::Read]
}

/// The shift as read (`None, None` when it could not be).
pub fn shift_read(
    inst: &mut Instance,
    rid: Option<i64>,
    shift: Option<String>,
    now: f64,
) -> Vec<ActShift> {
    inst.shift_busy = false;
    inst.shift_at = Some(now);
    inst.shift = shift.clone();
    let Some(rid) = rid.filter(|&r| r != 0) else {
        return Vec::new();
    };
    if !shifted(shift.as_deref()) {
        return Vec::new();
    }
    let on = inst.status.as_ref().is_some_and(|s| s.transmitting);
    let mut out: Vec<ActShift> = stop(inst, !on, now).into_iter().map(ActShift::Do).collect();
    inst.note(
        now,
        format!(
            "{}: the radio had a repeater shift (DUP{}) set, which moves the transmit frequency. W1GIV is setting it to simplex: press Enable Tx again.",
            if on { "Transmit stopped" } else { "Enable Tx turned off" },
            shift.unwrap_or_default()
        ),
        Some(Level::Bad),
    );
    out.push(ActShift::Clear { rid });
    out
}

/// What the SWR guard counts over one transmission's readings.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SwrGuard {
    high: u32,
    hot: u32,
}

/// A transmission is under way and no guard runs yet: the new meter. The hub then reads once a second.
pub fn swr_start(inst: &mut Instance, next: &Status, now: f64) -> SwrGuard {
    inst.meter = Some(Meter {
        at: now,
        band: band_of(next.dial_hz),
        ..Meter::default()
    });
    SwrGuard::default()
}

/// One reading of the radio's watcher.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub online: bool,
    pub ptt: bool,
    pub swr: Option<f64>,
    pub fwd: Option<f64>,
    pub alc: Option<f64>,
    pub power: Option<f64>,
}

/// A reading with PTT on: SWR at or above `warn` leaves a notice; at or above `stop` twice in a row halts; on 60 m,
/// forward power over 1.1 times the limit twice in a row halts too.
/// `lim` is as it was when the guard started. A non-empty answer ends the guard: drop it (the next Status of a
/// transmission starts a new one).
pub fn swr_tick(
    inst: &mut Instance,
    g: &mut SwrGuard,
    r: Option<&Reading>,
    lim: SwrLimits,
    gain_dbd: f64,
    now: f64,
) -> Vec<Act> {
    let Some(r) =
        r.filter(|r| r.online && r.ptt && inst.status.as_ref().is_some_and(|s| s.transmitting))
    else {
        return Vec::new();
    };
    let Some(st) = inst.status.clone() else {
        return Vec::new();
    };
    let Some(mut meter) = inst.meter.take() else {
        return Vec::new();
    };
    let out = tick(inst, &mut meter, g, r, &st, lim, gain_dbd, now);
    inst.meter = Some(meter);
    out
}

#[allow(clippy::too_many_arguments)]
fn tick(
    inst: &mut Instance,
    meter: &mut Meter,
    g: &mut SwrGuard,
    r: &Reading,
    st: &Status,
    lim: SwrLimits,
    gain_dbd: f64,
    now: f64,
) -> Vec<Act> {
    meter.at = now;
    meter.samples.push(Sample {
        t: now,
        alc: r.alc,
        fwd: r.fwd,
    });
    if let Some(fwd) = r.fwd {
        meter.fwd = Some(fwd);
        if let Some(a) = &mut inst.tx_acc {
            a.fwd.push(fwd);
        }
        let (lo, hi) = st.tx_span();
        let max = is_60m(st.dial_hz)
            .then(|| where60(lo, hi, gain_dbd))
            .flatten()
            .map(|w| w.max_w);
        match max {
            Some(max) if fwd > max * 1.1 => g.hot += 1,
            _ => g.hot = 0,
        }
        if let Some(max) = max
            && g.hot >= 2
        {
            let out = stop(inst, false, now);
            inst.note(
                now,
                format!(
                    "Transmit stopped: the radio reads {} W forward on 60 m, over the {} W limit. Check the power setting.",
                    jsutil::to_fixed(fwd, 1),
                    jsutil::number_to_string(max)
                ),
                Some(Level::Bad),
            );
            return out;
        }
    }
    if let Some(alc) = r.alc {
        meter.alc = Some(alc);
        if let Some(a) = &mut inst.tx_acc {
            a.alc.push(alc);
        }
    }
    meter.set_w = r.power;
    let Some(swr) = r.swr else {
        return Vec::new();
    };
    if let Some(a) = &mut inst.tx_acc {
        a.swr.push(swr);
    }
    meter.swr = Some(swr);
    // Math.max: a NaN stays
    let peak = meter.peak_swr.unwrap_or(0.0);
    meter.peak_swr = Some(if swr.is_nan() || peak.is_nan() {
        f64::NAN
    } else {
        peak.max(swr)
    });
    if swr >= lim.stop {
        g.high += 1;
    } else {
        g.high = 0;
    }
    let band = meter.band.to_lowercase();
    if g.high >= 2 {
        let out = stop(inst, false, now);
        inst.note(
            now,
            format!(
                "SWR {} on {band}: transmit stopped. Check the antenna and tuner before you transmit again.",
                jsutil::to_fixed(swr, 1)
            ),
            Some(Level::Bad),
        );
        return out;
    }
    let warned = inst
        .notice
        .as_ref()
        .is_some_and(|n| n.level == Some(Level::Warn) && now - n.at < 60_000.0);
    if swr >= lim.warn && !warned {
        inst.note(
            now,
            format!(
                "SWR {} on {band}: high. The server stops TX at {}.",
                jsutil::to_fixed(swr, 1),
                jsutil::number_to_string(lim.stop)
            ),
            Some(Level::Warn),
        );
    }
    Vec::new()
}

/// A finished transmission, as the performance table keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct TxRow {
    pub start: f64,
    pub end: f64,
    pub band: String,
    pub freq: f64,
    pub mode: String,
    pub msg: String,
    pub watts: Option<f64>,
    pub fwd: Option<f64>,
    pub swr: Option<f64>,
    pub swr_peak: Option<f64>,
    pub alc: Option<f64>,
}

/// `s[s.length >> 1]` of the sorted readings.
pub fn upper_median(xs: &[f64]) -> Option<f64> {
    let mut s = xs.to_vec();
    s.sort_by(f64::total_cmp);
    s.get(s.len() >> 1).copied()
}

/// A WSJT-X restart for lost TX audio.
#[derive(Debug, Clone, PartialEq)]
pub struct RestartWsjtx {
    /// The CQ to send again once it is back.
    pub resume_cq: Option<String>,
    pub resume_run: bool,
    pub resume_band: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TxWatch {
    /// Keep this row.
    pub row: Option<TxRow>,
    /// Restart WSJT-X (and remember the time).
    pub restart: Option<RestartWsjtx>,
    pub acts: Vec<Act>,
}

/// A transmission starts or ends. `radio_watts`: the power the radio's watcher shows as set, when it is online.
/// `last_restart`: when WSJT-X was last restarted for lost audio.
pub fn watch_tx(
    inst: &mut Instance,
    next: &Status,
    radio_watts: Option<f64>,
    last_restart: Option<f64>,
    now: f64,
) -> TxWatch {
    let mut out = TxWatch::default();
    let was = inst.status.as_ref().is_some_and(|s| s.transmitting);
    if next.transmitting && !was {
        inst.tx_acc = Some(TxAcc {
            start: now,
            band: band_of(next.dial_hz),
            freq: next.dial_hz + f64::from(next.tx_df),
            mode: next.mode.clone(),
            msg: jsutil::trim(&next.tx_message).to_string(),
            watts: radio_watts,
            ..TxAcc::default()
        });
        return out;
    }
    if next.transmitting || !was {
        return out;
    }
    let Some(a) = inst.tx_acc.take() else {
        return out;
    };
    let fwd = upper_median(&a.fwd);
    let peak = (!a.swr.is_empty()).then(|| {
        a.swr.iter().fold(f64::NEG_INFINITY, |m, &x| {
            if m.is_nan() || x.is_nan() {
                f64::NAN
            } else {
                m.max(x)
            }
        })
    });
    out.row = Some(TxRow {
        start: a.start,
        end: now,
        band: a.band.clone(),
        freq: a.freq,
        mode: a.mode.clone(),
        msg: a.msg.clone(),
        watts: a.watts,
        fwd,
        swr: upper_median(&a.swr),
        swr_peak: peak,
        alc: upper_median(&a.alc),
    });
    // Keyed but 0 W, twice running: WSJT-X has lost its audio stream to the radio
    match fwd {
        Some(f) if a.fwd.len() >= 3 && f < 1.0 => inst.dead_tx += 1,
        Some(f) if f >= 1.0 => inst.dead_tx = 0,
        _ => {}
    }
    let recent = last_restart.is_some_and(|t| t != 0.0 && now - t < 300_000.0);
    if inst.dead_tx >= 2 && !recent {
        inst.dead_tx = 0;
        let resume_cq = a
            .msg
            .to_uppercase()
            .starts_with("CQ ")
            .then(|| a.msg.clone());
        let resume_run = inst.run.is_some();
        out.acts = stop(inst, true, now);
        inst.note(
            now,
            format!(
                "0 W out on two transmissions in a row: WSJT-X's audio to the radio has stopped. Restarting WSJT-X{}.",
                if resume_cq.is_some() {
                    ", then calling CQ again"
                } else {
                    ""
                }
            ),
            Some(Level::Bad),
        );
        out.restart = Some(RestartWsjtx {
            resume_cq,
            resume_run,
            resume_band: band_of(next.dial_hz),
        });
    }
    out
}

/// The jobs on the radio that keep WSJT-X from transmitting.
pub const HOLDING_JOBS: [&str; 9] = [
    "the scanner",
    "the noise scan",
    "the tune carrier",
    "the tuner",
    "switching a tune carrier off",
    "switching a picture off",
    "a memory write",
    "a memory read",
    "the SSTV sender",
];

/// Why transmitting is held now, or None. `hold`: the transmit lock and when it lapses; `feature`: the first of the
/// features' own holds, passed as None for the tuner, which may still key; `job`: who holds the radio.
///
/// The order is relied on (`radio::rig_tune_jobs::held_besides`): the lock, then a feature, then the job. A job that
/// asks with the radio already its own gets its own name back only when nothing else holds.
pub fn held_reason(
    hold: Option<(&str, f64)>,
    feature: Option<&str>,
    job: Option<&str>,
    now: f64,
) -> Option<String> {
    if let Some((reason, until)) = hold
        && now < until
    {
        return Some(reason.into());
    }
    if let Some(r) = feature {
        return Some(r.into());
    }
    job.filter(|w| HOLDING_JOBS.contains(w))
        .map(|w| format!("{w} is using the radio"))
}

/// Halt goes again after these, to the instances [`still_on`].
pub const HALT_AGAIN_MS: [u64; 2] = [400, 1200];

/// Whether an instance still needs a Halt.
pub fn still_on(inst: &Instance, auto_only: bool) -> bool {
    inst.status
        .as_ref()
        .is_some_and(|s| s.tx_enabled || (!auto_only && s.transmitting))
}

/// Whether a repeat of a Halt is still due: no newer Halt, no job on the radio, and
/// the operator has called nobody since. `then`: the hub's marks right after this Halt was counted. Both are counts, so
/// a click that only queues a station does not end the repeats, and neither does a clock set back.
pub fn halt_again_due(then: &Marks, now: &Marks) -> bool {
    then.halts == now.halts && then.calls == now.calls
}

/// What Halt does to each instance's plans (the hub drops its own, and tells the boost and the halt listeners).
pub fn halted(inst: &mut Instance, now: f64) {
    super::cq::press_under_way(inst, now);
    forget_future(inst, now);
    inst.wait = None;
    inst.site_cq = None;
    inst.run = None;
    inst.queued = None;
    inst.halt_sent = Some(now);
    super::answer::clicked(inst);
}

/// A clock this much behind the last time seen was set back.
pub const CLOCK_BACK_MS: f64 = 2_000.0;

/// The clock was set back: no time kept lies ahead of now. The hub takes it as a Halt: times from before it no longer
/// say what came first, nor how long nobody has been at a page.
pub fn clock_back(inst: &mut Instance, now: f64) {
    inst.note(
        now,
        "The clock of the server was set back, so transmitting was stopped. Click to go on.",
        Some(Level::Warn),
    );
    inst.last_seen = inst.last_seen.min(now);
    for at in [
        &mut inst.stopped_at,
        &mut inst.no_cold_at,
        &mut inst.last_decode_at,
        &mut inst.dial_since,
        &mut inst.watch_since,
    ] {
        *at = at.map(|t| t.min(now));
    }
    let sent = inst.sent.iter_mut().map(|x| &mut x.at);
    let logged = inst.logged.iter_mut().map(|x| &mut x.at);
    let answered = inst.answered.iter_mut().map(|x| &mut x.at);
    let asked = inst.asked.iter_mut().map(|x| &mut x.at);
    let acc = inst.tx_acc.iter_mut().map(|x| &mut x.start);
    let ends = inst.tries.iter_mut().filter_map(|x| x.tx_end.as_mut());
    for at in sent
        .chain(logged)
        .chain(answered)
        .chain(asked)
        .chain(acc)
        .chain(ends)
    {
        *at = at.min(now);
    }
    inst.last_tx = inst.last_tx.take().filter(|t| t.end <= now);
    inst.addressed.retain(|_, c| c.at <= now);
    inst.seen.retain(|_, at| *at <= now);
    if inst.keyed_at.is_some_and(|t| t > now) && inst.status.as_ref().is_none_or(|s| !s.tx_enabled)
    {
        inst.late_press = Some(now);
    }
    // asked again, not taken for fresh
    for at in [
        &mut inst.keyed_at,
        &mut inst.late_press,
        &mut inst.last_priv,
        &mut inst.last60,
        &mut inst.shift_at,
    ] {
        *at = at.filter(|t| *t <= now);
    }
    inst.power60 = inst.power60.filter(|p| p.at <= now);
}

/// A click or a call later than now came before a stop pressed now (a clock set back by less than that), so it does not
/// count.
pub fn forget_future(inst: &mut Instance, now: f64) {
    inst.hand_at = inst.hand_at.filter(|at| *at <= now);
    inst.tried.retain(|_, at| *at <= now);
}

/// What a job taking the radio does to each instance's plans.
pub fn job_took_radio(inst: &mut Instance, now: f64) {
    super::cq::press_under_way(inst, now);
    forget_future(inst, now);
    super::act::drop_plans(inst);
    inst.stopped_at = Some(now);
    inst.queued = None;
    super::answer::clicked(inst);
}

/// Holders of the rig's lease that key the radio themselves: what transmits then is theirs, and theirs to end. Any
/// other job (satellite tracking, a scan, memory work) never keys.
pub const KEYING_JOBS: [&str; 5] = [
    "the SSTV sender",
    "the tune carrier",
    "the tuner",
    "switching a tune carrier off",
    "switching a picture off",
];

/// How often one crashed WSJT-X is unkeyed: what still transmits then is keyed by hand.
pub const ORPHAN_TRIES: u32 = 12;

/// Kept by the hub for each instance.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Orphaned {
    done: bool,
    tries: u32,
}

/// Whether the radio is to be asked for this instance: WSJT-X went silent in the middle of a transmission (it crashed).
/// Every 5 s, per instance; then read PTT and hand it to [`orphan_read`].
pub fn orphan(inst: &Instance, o: &mut Orphaned, now: f64) -> bool {
    let quiet = now - inst.last_seen;
    if quiet < 40_000.0 {
        *o = Orphaned::default();
        return false;
    }
    inst.status.as_ref().is_some_and(|s| s.transmitting) && quiet <= 600_000.0 && !o.done
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrphanStep {
    /// Nothing for this one now: go on to the next instance.
    Next,
    /// Nothing to send, and no other instance is looked at this time.
    Done,
    /// Send `T 0`, add the note ([`orphan_note`]), and look at no other instance this time.
    Unkey,
}

/// `holder`: who has the rig's lease; `ptt`: what the radio says, None when it cannot be read.
pub fn orphan_read(o: &mut Orphaned, holder: Option<&str>, ptt: Option<bool>) -> OrphanStep {
    if holder.is_some_and(|h| KEYING_JOBS.contains(&h)) {
        return OrphanStep::Next;
    }
    match ptt {
        // done only once the radio itself says so
        Some(false) => {
            o.done = true;
            OrphanStep::Done
        }
        None => OrphanStep::Next,
        Some(true) => {
            o.tries += 1;
            if o.tries > ORPHAN_TRIES {
                o.done = true;
                OrphanStep::Done
            } else {
                OrphanStep::Unkey
            }
        }
    }
}

/// [`ORPHAN_NOTE`], unless it was said in the last 10 minutes.
pub fn orphan_note(inst: &mut Instance, now: f64) {
    let said = inst
        .notices
        .iter()
        .any(|n| n.text == ORPHAN_NOTE && now - n.at < 600_000.0);
    if !said {
        inst.note(now, ORPHAN_NOTE, Some(Level::Bad));
    }
}

pub const ORPHAN_NOTE: &str =
    "WSJT-X stopped answering in the middle of a transmission: the radio was told to receive.";

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn no_time_lies_ahead_of_a_clock_set_back() {
        let mut i = Instance::new("WSJT-X", "127.0.0.1", 1, 900.0);
        for at in [
            &mut i.stopped_at,
            &mut i.no_cold_at,
            &mut i.keyed_at,
            &mut i.last_priv,
            &mut i.last60,
        ] {
            *at = Some(500.0);
        }
        i.last_tx = Some(super::super::types::LastTx {
            start: 480.0,
            end: 500.0,
            message: "CQ N0CALL".into(),
        });
        i.asked = Some(super::super::types::Asked {
            cq: true,
            call: None,
            at: 500.0,
        });
        i.dial_since = Some(50.0);
        i.shift_at = Some(500.0);
        i.seen.insert("K1ABC|20M".into(), 400.0);
        clock_back(&mut i, 100.0);
        assert_eq!([i.stopped_at, i.no_cold_at], [Some(100.0); 2]);
        assert_eq!([i.keyed_at, i.last_priv, i.last60], [None; 3]);
        assert_eq!(
            (i.last_tx.clone(), i.asked.as_ref().unwrap().at),
            (None, 100.0)
        );
        assert_eq!(
            (i.last_seen, i.dial_since, i.shift_at),
            (100.0, Some(50.0), None)
        );
        assert!(i.seen.is_empty());
        assert_eq!(i.notices.len(), 1);
    }

    #[test]
    fn a_stop_forgets_what_lies_ahead_of_it() {
        let mut i = Instance::new("WSJT-X", "127.0.0.1", 1, 0.0);
        i.hand_at = Some(500.0);
        i.tried.insert("K1ABC|20M".into(), 400.0);
        i.tried.insert("W1AW|20M".into(), 50.0);
        halted(&mut i, 100.0);
        assert_eq!(i.hand_at, None);
        assert_eq!(i.tried.keys().collect::<Vec<_>>(), ["W1AW|20M"]);
    }
}
