//! Queue next (`src/features/queuenext.ts`): a station clicked while our contact is under way, or while it is busy with
//! somebody else, is called once both are over. One at a time, the newest click wins.

use super::slot::band_of;
use super::text::{bare, is_any_report, is_final, is_r_report, is_real_grid, words};
use super::types::{DecodeOut, Instance};

/// The station waiting to be called.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Queued {
    /// The row he clicked.
    pub d: DecodeOut,
    pub call: String,
    pub band: String,
    /// When he clicked (or it was queued).
    pub at: f64,
    /// When the station was first seen busy since then: waited on for [`BUSY_MS`].
    pub busy_since: Option<f64>,
    /// Who they were working when the page was last told.
    pub told: Option<String>,
    /// The hub's last click at the time (another one since drops this).
    pub click_at: f64,
    /// The instance's stop count at the time.
    pub stops: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueueStep {
    Wait,
    Busy(String),
    Go(Box<DecodeOut>),
    Drop(String),
}

/// How long a station busy with someone else is waited for.
pub const BUSY_MS: f64 = 180_000.0;
/// How long a queued call lasts at all.
pub const QUEUE_MS: f64 = 900_000.0;

/// Who `call` is in a QSO with on `band`: its newest message of the last 2 minutes is a report, R-report or grid to
/// another station. A CQ, or an RR73, RRR or 73, means it is free, and so does a message to us.
pub fn working_with(inst: &Instance, call: &str, band: &str, me: &str, now: f64) -> Option<String> {
    for x in inst.decodes.iter().rev() {
        if x.d.off_air
            || x.wspr.is_some()
            || x.band.as_deref() != Some(band)
            || x.call
                .as_deref()
                .is_none_or(|c| c.is_empty() || bare(c) != call)
        {
            continue;
        }
        if now - x.at > 120_000.0 {
            return None;
        }
        let w = words(&x.d.message);
        if w[0] == "CQ" || w[0] == "QRZ" || w.len() < 3 {
            return None;
        }
        let to = bare(&w[0]);
        let last = w[w.len() - 1].as_str();
        if to == bare(me) || is_final(last) {
            return None;
        }
        return (is_any_report(last) || is_real_grid(last)).then_some(to);
    }
    None
}

/// Our own contact is under way: something is about to go out or going out, the server still gives them their two slots
/// to answer late, or we sent RR73 and their turn to ask for it again has not gone by.
pub fn contact_on(inst: &Instance, now: f64) -> bool {
    let Some(st) = &inst.status else { return true };
    if st.transmitting || st.tx_enabled {
        return true;
    }
    if inst
        .wait
        .as_ref()
        .is_some_and(|w| !w.replied && now <= w.until)
    {
        return true;
    }
    let Some(last) = &inst.last_tx else {
        return false;
    };
    let w = words(&last.message);
    let kind = w[w.len() - 1].as_str();
    if kind != "RR73" && kind != "RRR" {
        return false;
    }
    let p = st.period_s() * 1000.0;
    let slot = ((last.start + 1000.0) / p).floor() * p;
    let key = format!("{}|{}", bare(&w[0]), band_of(st.dial_hz));
    match inst.addressed.get(&key) {
        Some(t) if t.at > last.end => {
            let w = words(&t.message);
            !is_final(&w[w.len() - 1]) && now <= t.at + p
        }
        _ => now < slot + 2.0 * p + 300.0,
    }
}

/// The station our transmission under way is part of a contact with: a report, R-report, RR73 or RRR to them.
pub fn sending_to(inst: &Instance) -> Option<String> {
    let st = inst.status.as_ref()?;
    if !st.transmitting {
        return None;
    }
    let w = words(&st.tx_message);
    let exchange = |x: &str| is_any_report(x) || x == "RR73" || x == "RRR";
    (w.len() == 3 && w[0] != "CQ" && exchange(&w[2])).then(|| bare(&w[0]))
}

/// The station we are partway through a contact with, which an answer to anybody else would cut off.
pub fn exchange_with(inst: &Instance, now: f64) -> Option<String> {
    let st = inst.status.as_ref()?;
    if st.transmitting {
        return sending_to(inst);
    }
    // our messages sent only once they have given us a report
    let theirs_in = |x: &str| is_r_report(x) || x == "RR73" || x == "RRR";
    if let Some(w) = &inst.wait
        && !w.replied
        && now <= w.until
        && theirs_in(words(&w.last).last().map_or("", String::as_str))
    {
        return Some(bare(&w.dx));
    }
    let dx = bare(&st.dx_call);
    if !st.tx_enabled || dx.is_empty() {
        return None;
    }
    let t = inst
        .addressed
        .get(&format!("{dx}|{}", band_of(st.dial_hz)))?;
    let report = words(&t.message).last().is_some_and(|x| is_any_report(x));
    (now - t.at < 2.0 * st.period_s() * 1000.0 && report).then_some(dx)
}

/// The message to answer now: their newest CQ (or call to us) on the band, else the one he clicked.
fn freshest<'a>(inst: &'a Instance, q: &'a Queued) -> &'a DecodeOut {
    for x in inst.decodes.iter().rev() {
        if x.seq <= q.d.seq {
            break;
        }
        if x.d.off_air
            || x.d.low_confidence
            || x.band.as_deref() != Some(q.band.as_str())
            || x.call
                .as_deref()
                .is_none_or(|c| c.is_empty() || bare(c) != q.call)
        {
            continue;
        }
        if x.cq || x.to_me {
            return x;
        }
    }
    &q.d
}

/// What becomes of the queued call now.
pub fn queue_next(inst: &Instance, q: &Queued, me: &str, now: f64) -> QueueStep {
    let drop = |why: &str| QueueStep::Drop(why.to_string());
    let st = match &inst.status {
        Some(st) if now - inst.last_seen <= 60_000.0 => st,
        _ => return drop("WSJT-X went quiet"),
    };
    if st.dial_hz != 0.0 && band_of(st.dial_hz) != q.band {
        return drop("the radio went to another band");
    }
    if now - q.at > QUEUE_MS {
        return drop("it waited 15 minutes");
    }
    if contact_on(inst, now) {
        return QueueStep::Wait;
    }
    if let Some(other) = working_with(inst, &q.call, &q.band, me, now) {
        if q.busy_since.is_some_and(|s| now - s > BUSY_MS) {
            return QueueStep::Drop(format!(
                "{} was still working {other} after 3 minutes",
                q.call
            ));
        }
        return QueueStep::Busy(other);
    }
    QueueStep::Go(Box::new(freshest(inst, q).clone()))
}
