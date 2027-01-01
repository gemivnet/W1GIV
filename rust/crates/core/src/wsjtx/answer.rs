//! What goes out when a station is answered: the packets of a double-click, the slot it goes in, and the checks on the
//! way (`answer`, `answerClick`, `sendAnswer` and `clearSpot` of the TypeScript's Hub).

use super::act::Outgoing;
use super::queue::{Queued, ended, exchange_with, working_with};
use super::slot::{NO_START, TOO_LATE, band_of, into_slot, whole_by};
use super::spot::answer_spot;
use super::text::{bare, ends_73, has_73_word, is_r_report, opens_with_grid, split_ws};
use super::types::{Answered, Asked, DecodeOut, Instance, Level, Status, WConfigure};
use crate::jsutil;
use std::collections::VecDeque;

/// How long after an answer the server looks whether WSJT-X turned Enable Tx on.
pub const ENABLE_CHECK_MS: u64 = 300;
/// How long [`Act::SendAnswer`] waits for the helper to move our signal before the answer goes out.
pub const ANSWER_MOVE_MS: u64 = 800;
/// The same before a CQ.
pub const CQ_MOVE_MS: u64 = 1500;

/// The hub's two marks, as they are at the moment of asking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marks {
    /// The operator's last click that may transmit (an answer, a CQ).
    pub replied_at: f64,
    /// The later of the last Halt and the last job on the radio.
    pub stop_at: f64,
    /// Halts and jobs on the radio so far. A count: a clock set back cannot hide one.
    pub halts: u64,
    /// Clicks that call someone now so far: the CQ button, and a click answered at once ([`Click::Send`]). One that
    /// only queues a station is not counted.
    pub calls: u64,
}

/// What stops the rest of an answer: a Halt, a job, a newer click, or any Halt Tx the server sent for the instance.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Since {
    halts: u64,
    calls: u64,
    stop_at: f64,
    stops: u32,
    halt_sent: Option<f64>,
    stopped_at: Option<f64>,
}

impl Since {
    fn of(inst: &Instance, m: Marks) -> Since {
        Since {
            halts: m.halts,
            calls: m.calls,
            stop_at: m.stop_at,
            stops: inst.stops,
            halt_sent: inst.halt_sent,
            stopped_at: inst.stopped_at,
        }
    }
}

/// What [`answer`] sends: take the packets one at a time with [`Answer::next`], asking again before each.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    sends: VecDeque<Outgoing>,
    since: Since,
    /// Look after [`ENABLE_CHECK_MS`] whether Enable Tx came on, for this call ([`may_press_enable`]).
    pub enable_watch: Option<String>,
}

impl Answer {
    /// The next packet, or None when there is no more or something has stopped transmitting since the answer was made
    /// (then the rest is dropped, and nobody presses Enable Tx for it).
    pub fn next(&mut self, inst: &Instance, marks: Marks) -> Option<Outgoing> {
        if Since::of(inst, marks) != self.since {
            self.sends.clear();
            self.enable_watch = None;
        }
        self.sends.pop_front()
    }
}

/// A run's next step is now the answer under way.
pub fn answering(inst: &mut Instance, now: f64) {
    if let Some(run) = &mut inst.run {
        run.asked_at = now;
        run.asked = super::cqrun::RunAsked::Answer;
        run.gave_up = None;
        inst.wait = None;
    }
}

/// `/^(CQ|CQDX|QRZ) /` on the trimmed, upper-cased message.
fn cq_like(message: &str) -> bool {
    let up = jsutil::trim(message).to_uppercase();
    ["CQ ", "CQDX ", "QRZ "].iter().any(|p| up.starts_with(p))
}

/// Answer a decode. With Tx off (or on for someone else) their last CQ is answered first, which turns it on, and then
/// their message itself; a 73 that ends our contact is never answered.
pub fn answer(inst: &mut Instance, d: &DecodeOut, marks: Marks, now: f64) -> Answer {
    let mut out = Answer {
        since: Since::of(inst, marks),
        ..Answer::default()
    };
    let st = inst.status.clone();
    let call = d.call.as_deref().map_or_else(String::new, bare);
    let is_cq = cq_like(&d.d.message);
    let dx = st.as_ref().map(|s| bare(&s.dx_call)).unwrap_or_default();
    let ready = st.as_ref().is_some_and(|s| s.tx_enabled) && dx == call;
    // it ends our own contact: nothing to send
    let theirs73 = d.to_me && has_73_word(jsutil::trim(&d.d.message));
    if call.is_empty() {
        return out;
    }
    let back = inst
        .passed
        .as_ref()
        .filter(|p| bare(&p.wait.dx) == call)
        .filter(|p| {
            p.back
                .is_some_and(|at| (0.0..2_000.0).contains(&(now - at)))
        })
        .map(|p| p.to.clone());
    // a Reply or Configure now would replace the rest of a contact with someone else
    if let Some(mid) = exchange_with(inst, now)
        && !mid.is_empty()
        && mid != call
        // nothing has gone out to the one answered a moment ago instead of the station we called
        && back.as_ref() != Some(&mid)
    {
        inst.note(
            now,
            format!("Not sent to {call}: it would have cut off your contact with {mid}."),
            Some(Level::Warn),
        );
        return out;
    }
    if theirs73 {
        if let Some(s) = &st
            && dx != call
        {
            out.sends.push_back(Outgoing::Configure(WConfigure {
                fast_mode: Some(s.fast_mode),
                dx_call: d.call.clone(),
                generate: Some(true),
                ..WConfigure::default()
            }));
        }
        return out;
    }
    answering(inst, now);
    inst.answered = Some(Answered {
        call: call.clone(),
        at: now,
    });
    inst.asked = Some(Asked {
        cq: false,
        call: Some(call.clone()),
        at: now,
    });
    if is_cq || ready {
        out.sends.push_back(Outgoing::Reply(d.d.clone()));
        return out;
    }
    let pm = st.as_ref().map_or(15_000.0, Status::period_ms);
    let slot = |x: &DecodeOut| (f64::from(x.d.time_ms) / pm).floor() % 2.0;
    let cq = inst
        .decodes
        .iter()
        .rev()
        .find(|x| {
            let gap = i64::from(d.d.time_ms) - i64::from(x.d.time_ms);
            let up = jsutil::trim(&x.d.message).to_uppercase();
            x.cq && !x.d.off_air
                && x.call
                    .as_deref()
                    .is_some_and(|c| !c.is_empty() && bare(c) == call)
                && x.band == d.band
                && slot(x) == slot(d)
                && (up.starts_with("CQ ") || up.starts_with("QRZ "))
                && (0..900_000).contains(&gap)
        })
        .map(|x| x.d.clone());
    if let Some(cq) = cq {
        out.sends.push_back(Outgoing::Reply(cq));
    } else if let Some(s) = &st
        && d.to_me
        // gone back to: WSJT-X may hold the other one already, though its Status has not said so
        && (dx != call || back.is_some())
        && !opens_with_grid(&d.d.message)
    {
        // WSJT-X takes a report as part of our contact only from the station in its DX Call box. Without "Generate
        // Std Msgs": that button queues a click on Tx1 which can land after our Reply.
        out.sends.push_back(Outgoing::Configure(WConfigure {
            fast_mode: Some(s.fast_mode),
            dx_call: d.call.clone(),
            ..WConfigure::default()
        }));
    }
    out.sends.push_back(Outgoing::Reply(d.d.clone()));
    let trimmed = jsutil::trim(&d.d.message);
    if ends_73(trimmed) {
        let mut again = d.d.clone();
        again.message = format!("{trimmed} ");
        out.sends.push_back(Outgoing::Reply(again));
    }
    // after our RR73 WSJT-X has its CQ picked until it takes the Reply: with Enable Tx pressed it would call CQ
    let rr73_out = inst.sent.last().is_some_and(|s| ended(&s.message, &call))
        && split_ws(trimmed).last().is_some_and(|x| is_r_report(x));
    if !rr73_out {
        out.enable_watch = Some(call);
    }
    out
}

/// Whether the helper is to press Enable Tx for an answer sent at `asked`: Tx is still off, the DX call is theirs and
/// there was no Halt or job since (`asked_halts`: [`Marks::halts`] when it was sent; `halts`: now).
pub fn may_press_enable(inst: &Instance, call: &str, asked_halts: u64, halts: u64) -> bool {
    halts == asked_halts
        && inst
            .status
            .as_ref()
            .is_some_and(|s| !s.tx_enabled && !s.transmitting && bare(&s.dx_call) == call)
}

/// The queued station, replacing any other.
pub fn queue(inst: &mut Instance, d: &DecodeOut, call: &str, band: &str, click_at: f64, now: f64) {
    inst.queued = Some(Queued {
        d: d.clone(),
        call: call.into(),
        band: band.into(),
        at: now,
        busy_since: None,
        told: None,
        click_at,
        stops: inst.stops,
    });
}

/// The call and band a decode is about, as a click reads them.
fn call_band(inst: &Instance, d: &DecodeOut) -> (String, String) {
    let call = bare(d.call.as_deref().unwrap_or(""));
    let band = d.band.clone().unwrap_or_else(|| {
        inst.status
            .as_ref()
            .filter(|s| s.dial_hz != 0.0)
            .map_or_else(String::new, |s| band_of(s.dial_hz))
    });
    (call, band)
}

fn de_call(inst: &Instance) -> String {
    inst.status
        .as_ref()
        .map_or_else(String::new, |s| s.de_call.clone())
}

/// What a click on a station does.
#[derive(Debug, Clone, PartialEq)]
pub enum Click {
    /// Queued; who they are working, if anybody.
    Queued { with: Option<String> },
    /// Answer it now ([`SlotPlan`]). The hub counts it in [`Marks::calls`].
    Send,
}

/// The operator clicked a station at `now` (the hub notes `now` as its last click first). `queue_it`: "call next".
pub fn answer_click(inst: &mut Instance, d: &DecodeOut, queue_it: bool, now: f64) -> Click {
    clicked(inst);
    if !d.to_me {
        inst.run = None; // he went looking himself
    }
    inst.queued = None; // the newest click wins
    let (call, band) = call_band(inst, d);
    let known = !call.is_empty() && !band.is_empty();
    let busy = known
        .then(|| working_with(inst, &call, &band, &de_call(inst), now))
        .flatten()
        .filter(|b| !b.is_empty());
    // the page may not know yet that our contact goes on: the server decides
    let mid = (!call.is_empty())
        .then(|| exchange_with(inst, now))
        .flatten();
    let cut = mid.filter(|m| !m.is_empty() && *m != call);
    if known && (queue_it || busy.is_some() || cut.is_some()) {
        queue(inst, d, &call, &band, now, now);
        let text = if queue_it || cut.is_some() {
            let when = cut.as_ref().map_or_else(
                || "this contact".to_string(),
                |c| format!("your contact with {c}"),
            );
            let free = busy.as_ref().map_or_else(String::new, |b| {
                format!(" and {call} is free (working {b} now)")
            });
            format!("{call} is next: called when {when} is over{free}.")
        } else {
            let b = busy.as_deref().unwrap_or_default();
            format!("{call} is working {b}: called when they are free.")
        };
        inst.note(now, text, None);
        return Click::Queued { with: busy };
    }
    Click::Send
}

/// A click that transmits forgets how often the server answered one station by itself.
pub fn clicked(inst: &mut Instance) {
    inst.auto_replies = Some(super::types::AutoReplies {
        dx: String::new(),
        n: 0,
    });
}

/// When an answer goes out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotPlan {
    /// Seconds into our slot now.
    pub into: f64,
    /// It is for the next slot.
    pub next: bool,
    /// Wait until WSJT-X no longer starts one in this slot ([`SlotWait`]); else go now.
    pub wait: bool,
}

pub fn slot_plan(utc: &str, ps: f64, now: f64, mode: &str) -> SlotPlan {
    let into = into_slot(utc, ps, now);
    let ft = matches!(mode, "FT8" | "FT4");
    let next = into >= ps * if ft { TOO_LATE } else { NO_START };
    SlotPlan {
        into,
        next,
        wait: !(!next || into >= ps * NO_START),
    }
}

/// `d.call ?? d.message.trim()`.
pub fn who(d: &DecodeOut) -> String {
    d.call
        .clone()
        .unwrap_or_else(|| jsutil::trim(&d.d.message).to_string())
}

/// What has happened since that a transmission may not follow.
#[derive(Debug, Clone, PartialEq)]
pub struct Disturb {
    marks: (f64, f64, u64),
    stops: u32,
    dial: f64,
    mode: Option<String>,
}

/// Another click or a Halt: nothing is said about it.
pub const OTHER: &str = "other";

impl Disturb {
    pub fn new(inst: &Instance, m: Marks) -> Disturb {
        Disturb {
            // the count too: a clock set back cannot hide a Halt
            marks: (m.replied_at, m.stop_at, m.halts),
            stops: inst.stops,
            dial: inst.status.as_ref().map_or(0.0, |s| s.dial_hz),
            mode: inst.status.as_ref().map(|s| s.mode.clone()),
        }
    }
    /// None (nothing), [`OTHER`], or why in words. A dial of 0 is the radio not answering for a moment.
    pub fn check(&self, inst: &Instance, m: Marks) -> Option<&'static str> {
        if (m.replied_at, m.stop_at, m.halts) != self.marks {
            return Some(OTHER);
        }
        if inst.stops != self.stops {
            return Some("transmitting was stopped");
        }
        let st = inst.status.as_ref()?;
        let moved = st.dial_hz != 0.0 && self.dial != 0.0 && (st.dial_hz - self.dial).abs() > 100.0;
        (moved || Some(&st.mode) != self.mode.as_ref())
            .then_some("the radio was tuned somewhere else")
    }
}

/// An answer is given up: say why, unless another click did it.
pub fn dropped(inst: &mut Instance, who: &str, why: &str, now: f64) {
    if why != OTHER {
        inst.note(
            now,
            format!("Your answer to {who} was dropped: {why}."),
            Some(Level::Warn),
        );
    }
}

/// The checks when the answer's time has come: false when it was queued instead or is going out already.
/// `disturbed`: [`Disturb::check`] now; `click_at`: the hub's last click.
pub fn go_check(
    inst: &mut Instance,
    d: &DecodeOut,
    disturbed: Option<&str>,
    click_at: f64,
    now: f64,
) -> bool {
    // the station may have gone to work someone else while this waited: wait for them instead
    let (call, band) = call_band(inst, d);
    let known = !call.is_empty() && !band.is_empty();
    let busy = known
        .then(|| working_with(inst, &call, &band, &de_call(inst), now))
        .flatten()
        .filter(|b| !b.is_empty());
    if let Some(busy) = busy
        && disturbed.is_none()
    {
        queue(inst, d, &call, &band, click_at, now);
        inst.note(
            now,
            format!("{call} is working {busy}: not called yet. You call them when they are free."),
            Some(Level::Warn),
        );
        return false;
    }
    if let Some(mid) = exchange_with(inst, now)
        && !mid.is_empty()
        && mid != call
        && known
        && disturbed.is_none()
    {
        queue(inst, d, &call, &band, click_at, now);
        inst.note(
            now,
            format!("{call} is next: called when your contact with {mid} is over."),
            None,
        );
        return false;
    }
    // already going out to them: another Reply would only restart it, shorter
    let sending = inst
        .status
        .as_ref()
        .is_some_and(|s| s.transmitting && bare(split_ws(jsutil::trim(&s.tx_message))[0]) == call);
    if !call.is_empty() && sending {
        inst.note(now, format!("Already sending to {call}."), None);
        return false;
    }
    true
}

/// The note after an answer: how late into our slot it went.
pub fn answered_note(inst: &mut Instance, d: &DecodeOut, ps: f64, next: bool, now: f64) {
    let s = into_slot(&d.utc, ps, now);
    let when = if next {
        "for the next slot".to_string()
    } else if s > 0.0 {
        format!("{} s into the slot", jsutil::to_fixed(s, 1))
    } else {
        format!("{} s before the slot", jsutil::to_fixed(-s, 1))
    };
    let text = format!("Answered {} {when}.", who(d));
    inst.note(now, text, None);
}

/// How often a waiting answer is looked at.
pub const WAIT_STEP_MS: u64 = 100;

/// An answer waiting for the next slot.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotWait {
    /// Not before this.
    pub free: f64,
    /// Given up after this (the wall clock).
    pub give_up: f64,
    /// A transmission, or Enable Tx, that ends before this was stopped by hand in WSJT-X.
    pub early: f64,
    busy_dx: Option<String>,
    was_tx: bool,
    was_on: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WaitStep {
    Wait,
    Drop(String),
    Go,
}

impl SlotWait {
    /// Starts at `at` and says so. `wall`: the machine's clock.
    pub fn start(
        inst: &mut Instance,
        d: &DecodeOut,
        ps: f64,
        into: f64,
        at: f64,
        wall: f64,
    ) -> Self {
        inst.note(
            at,
            format!(
                "Your answer to {} waits for the next slot: this one started {} s ago.",
                who(d),
                jsutil::to_fixed(into, 1)
            ),
            None,
        );
        SlotWait {
            free: at + (ps * NO_START - into) * 1000.0 + 200.0,
            give_up: wall + ps * 2000.0,
            early: at + (whole_by(ps) - into) * 1000.0,
            busy_dx: inst.busy_dx.clone(),
            was_tx: inst.status.as_ref().is_some_and(|s| s.transmitting),
            was_on: inst.status.as_ref().is_some_and(|s| s.tx_enabled),
        }
    }

    /// `why`: [`Disturb::check`], else the hub's held reason.
    pub fn step(&mut self, inst: &Instance, now: f64, wall: f64, why: Option<&str>) -> WaitStep {
        if let Some(why) = why {
            return WaitStep::Drop(why.to_string());
        }
        let st = inst.status.as_ref();
        let tx = st.is_some_and(|s| s.transmitting);
        let on = st.is_some_and(|s| s.tx_enabled);
        // the server turning Enable Tx off for a busy station is no Halt
        if now < self.early
            && ((self.was_tx && !tx) || (self.was_on && !on && inst.busy_dx == self.busy_dx))
        {
            return WaitStep::Drop("transmitting was stopped".into());
        }
        (self.was_tx, self.was_on) = (tx, on);
        if wall > self.give_up {
            return WaitStep::Drop("the radio did not get free in time".into());
        }
        if now < self.free || tx || st.is_none_or(|s| s.dial_hz == 0.0) {
            WaitStep::Wait
        } else {
            WaitStep::Go
        }
    }
}

/// How often a move of the Tx frequency is looked at.
pub const MOVE_STEP_MS: u64 = 50;

/// Waiting for the app to set the Tx frequency (`moveTxTo`): what follows goes out either way, unless something else
/// happened meanwhile (a Halt, another click, a stop, the dial moved).
#[derive(Debug, Clone, PartialEq)]
pub struct MoveWait {
    pub df: f64,
    end: f64,
    disturb: Disturb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveStep {
    /// Look again in [`MOVE_STEP_MS`].
    Wait,
    /// Done waiting (drop the ask). `undisturbed` false: nothing that waited for the move may go out.
    Done { undisturbed: bool },
}

impl MoveWait {
    /// Ask at once for [`super::drive::TxMove`] and call [`MoveWait::step`] at once. `wait_ms`: [`ANSWER_MOVE_MS`] or
    /// [`CQ_MOVE_MS`]; `wall`: the machine's clock.
    pub fn start(inst: &Instance, df: f64, wait_ms: u64, marks: Marks, wall: f64) -> MoveWait {
        MoveWait {
            df,
            end: wall + wait_ms as f64,
            disturb: Disturb::new(inst, marks),
        }
    }
    pub fn step(&self, inst: &Instance, marks: Marks, wall: f64) -> MoveStep {
        let other = self.disturb.check(inst, marks).is_some();
        let there = inst
            .status
            .as_ref()
            .is_some_and(|s| f64::from(s.tx_df) == self.df);
        if wall < self.end && !other && !there {
            MoveStep::Wait
        } else {
            MoveStep::Done {
                undisturbed: !other,
            }
        }
    }
}

/// Before an answer: where to move our signal, or None to leave it. Only with the helper there and Hold Tx Freq ticked,
/// and only when there is time.
pub fn clear_spot(
    inst: &Instance,
    d: &DecodeOut,
    ps: f64,
    helper_on: bool,
    hold: Option<bool>,
    now: f64,
) -> Option<f64> {
    let st = inst.status.as_ref()?;
    let call = bare(d.call.as_deref().unwrap_or(""));
    if st.transmitting || !helper_on || hold != Some(true) {
        return None;
    }
    let into = into_slot(&d.utc, ps, now);
    let slot = (now / 1000.0) % ps;
    if into < ps * TOO_LATE && into > ps * TOO_LATE - 1.0 {
        return None;
    }
    if st.tx_enabled && (slot > ps - 2.0 || slot < 0.5) {
        return None;
    }
    if inst
        .sent
        .iter()
        .any(|m| now - m.at < 180_000.0 && bare(split_ws(&m.message)[0]) == call)
    {
        return None;
    }
    answer_spot(inst, d.d.time_ms, d.d.df, now)
}
