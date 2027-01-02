//! Calling CQ goes on after each contact, until the operator stops it (`src/features/cqrun.ts`): what to do next, from
//! what WSJT-X says. It only calls again when the contact is over or the station gave up.

use super::slot::band_of;
use super::text::{bare, is_report, opens_qso, words};
use super::types::{Caller, DecodeOut, Instance};
use std::sync::atomic::{AtomicU64, Ordering};

/// What the server last had WSJT-X send. WSJT-X's own txMessage will not do: until the next transmission starts it is
/// still the last one's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RunAsked {
    #[default]
    Cq,
    Answer,
}

/// Which run a CQ on its way belongs to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RunId(u64);

impl RunId {
    /// One no run has had since this program started.
    pub fn fresh() -> RunId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        RunId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A CQ run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CqRun {
    pub id: RunId,
    pub text: String,
    pub dial_hz: f64,
    pub mode: String,
    pub since: f64,
    /// When the server last had WSJT-X send something: what went out before that says nothing about now.
    pub asked_at: f64,
    pub asked: RunAsked,
    /// A station that does not get our answer.
    pub gave_up: Option<String>,
    /// A CQ is being sent.
    pub busy: bool,
    /// Callers left for a newer one: not called again while the run lasts, unless they answer our report after all.
    pub dropped: Vec<String>,
}

impl CqRun {
    pub fn left(&self, call: &str) -> bool {
        self.dropped.iter().any(|c| c == call)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CqStep {
    Wait,
    Cq,
    Answer(Box<DecodeOut>),
    End(String),
}

/// Their decode of this caller's message, the newest.
fn decode_of<'a>(inst: &'a Instance, c: &Caller) -> Option<&'a DecodeOut> {
    inst.decodes.iter().rev().find(|x| {
        x.to_me
            && x.call.as_deref() == Some(c.call.as_str())
            && x.utc == c.utc
            && !x.d.low_confidence
    })
}

/// What a running CQ does now. `recent`: in the log on this band a few minutes ago (or ignored), so a call of theirs is
/// the end of that contact.
pub fn cq_next(
    inst: &Instance,
    run: &CqRun,
    now: f64,
    recent: impl Fn(&str, &str) -> bool,
) -> CqStep {
    let end = |why: &str| CqStep::End(why.to_string());
    let Some(st) = &inst.status else {
        return CqStep::Wait;
    };
    if now - inst.last_seen > 60_000.0 {
        return end("WSJT-X went quiet");
    }
    if (st.dial_hz != 0.0 && (st.dial_hz - run.dial_hz).abs() > 100.0) || st.mode != run.mode {
        return end("the radio was tuned somewhere else");
    }
    if st.dial_hz == 0.0 || st.transmitting || st.tx_enabled {
        return CqStep::Wait;
    }
    let at = inst.last_tx.as_ref().map_or(f64::NEG_INFINITY, |l| l.end);
    let last = match &inst.last_tx {
        Some(l) if at >= run.asked_at => l,
        _ => {
            return if now - run.asked_at > 15_000.0 {
                end("transmit did not come on in WSJT-X")
            } else {
                CqStep::Wait
            };
        }
    };

    let w = words(&last.message);
    let to = bare(&w[0]);
    let kind = w[w.len() - 1].as_str();
    if w[0] == "CQ" {
        return end(if st.tx_watchdog {
            "nobody answered for as long as WSJT-X allows"
        } else {
            "transmit was turned off in WSJT-X"
        });
    }
    // the slot it began in (a second early is the clocks): its end may have been heard of late
    let p = st.period_s() * 1000.0;
    let slot = ((last.start + 1000.0) / p).floor() * p;
    let band = band_of(st.dial_hz);
    let callers: Vec<&Caller> = inst.addressed.values().filter(|c| c.band == band).collect();
    let mut theirs: Vec<&Caller> = callers
        .iter()
        .copied()
        .filter(|c| bare(&c.call) == to)
        .collect();
    theirs.sort_by(|a, b| b.at.total_cmp(&a.at));
    let theirs = theirs.first().copied();
    let over = if kind == "73" {
        true
    } else if kind == "RR73" || kind == "RRR" {
        // in our next slot, unless they asked for our RR73 again: then that goes first (contact.rs `rr73_again`)
        match theirs {
            Some(t) if t.at > at => true,
            _ => now >= slot + 2.0 * p + 300.0 && (!st.decoding || now > slot + 2.0 * p + 2500.0),
        }
    } else {
        run.gave_up.as_deref() == Some(to.as_str())
            || inst
                .wait
                .as_ref()
                .is_some_and(|w| w.dx == to && !w.replied && now > w.until)
    };
    if !over {
        return if now - at > 6.0 * p {
            CqStep::End(format!("the contact with {to} stopped halfway"))
        } else {
            CqStep::Wait
        };
    }
    // never a transmission that begins in the middle of our slot: moving the signal takes up to 2 s more
    let phase = ((now - slot) % (2.0 * p)) / p;
    if phase >= (if p < 10_000.0 { 0.0 } else { 0.12 }) && phase <= 0.76 {
        return CqStep::Wait;
    }

    // somebody is calling already (they heard us finish): they come before the next CQ
    let mut next: Vec<&Caller> = callers
        .iter()
        .copied()
        .filter(|c| {
            let b = bare(&c.call);
            b != to
                && !run.left(&b)
                && now - c.at < 1.5 * p
                && opens_qso(&c.message)
                && !recent(&b, &band)
        })
        .collect();
    next.sort_by_key(|c| std::cmp::Reverse(c.snr));
    match next.first().and_then(|c| decode_of(inst, c)) {
        Some(d) => CqStep::Answer(Box::new(d.clone())),
        None => CqStep::Cq,
    }
}

/// The operator's rule (2026-12-15, two reports since 2027-01-02: "I gave up on him too quickly"): two reports in a row to
/// a station that answered the CQ went unheard and somebody else called us in the last of those slots: answer the newest
/// of those. One unheard report is sent again first. Returns the decode to answer and the station left.
pub fn newest_caller(
    inst: &Instance,
    run: &CqRun,
    now: f64,
    recent: impl Fn(&str, &str) -> bool,
) -> Option<(DecodeOut, String)> {
    let st = inst.status.as_ref()?;
    let last = inst.last_tx.as_ref()?;
    if run.asked != RunAsked::Answer
        || st.transmitting
        || st.decoding
        || !matches!(st.mode.as_str(), "FT8" | "FT4")
    {
        return None;
    }
    let w = words(&last.message);
    if w.len() != 3 || !is_report(&w[2]) || last.end < run.asked_at {
        return None;
    }
    let from = bare(&w[0]);
    let band = band_of(st.dial_hz);
    if bare(&st.dx_call) != from {
        return None;
    }
    // Enable Tx on, or turned off by our own number of tries while their answer is still waited for
    let waits = inst
        .wait
        .as_ref()
        .is_some_and(|w| w.dx == from && !w.replied && now <= w.until);
    if !st.tx_enabled && !waits {
        return None;
    }
    // after the slot after our report is decoded, and before our next one starts
    let p = st.period_s() * 1000.0;
    let slot = ((last.start + 1000.0) / p).floor() * p;
    if now < slot + 2.0 * p - (if p < 10_000.0 { 1500.0 } else { 2200.0 })
        || now > slot + 2.0 * p - 150.0
    {
        return None;
    }
    // tuned away (`cq_next` ends the run), or the operator queued a station: that one goes first
    if (st.dial_hz != 0.0 && (st.dial_hz - run.dial_hz).abs() > 100.0)
        || st.mode != run.mode
        || inst.queued.is_some()
    {
        return None;
    }
    // the report before this one, in our turn before: the first is always sent again
    let before = inst.sent.iter().find(|s| {
        let w = words(&s.message);
        let ago = last.start - s.at;
        w.len() == 3 && bare(&w[0]) == from && is_report(&w[2]) && ago > p && ago < 3.0 * p
    });
    // not when they called again in between: only the second went unheard
    let since = before?.at + p;
    if inst
        .addressed
        .values()
        .any(|c| c.band == band && bare(&c.call) == from && c.at > since)
    {
        return None;
    }
    let callers: Vec<&Caller> = inst
        .addressed
        .values()
        .filter(|c| c.band == band && c.at > last.end)
        .collect();
    let mut next: Vec<&Caller> = callers
        .into_iter()
        .filter(|c| {
            let b = bare(&c.call);
            opens_qso(&c.message) && !run.left(&b) && !recent(&b, &band)
        })
        .collect();
    next.sort_by(|a, b| b.at.total_cmp(&a.at).then(b.snr.cmp(&a.snr)));
    let d = decode_of(inst, next.first()?)?;
    Some((d.clone(), from))
}
