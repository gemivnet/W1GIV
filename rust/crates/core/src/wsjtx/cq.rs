//! Calling CQ from the site, its stop, and the twice-a-second ticks of the CQ run and of the queued station.

use super::act::{Act, Outgoing, end_run, stop};
use super::cqrun::{CqRun, CqStep, RunAsked, RunId, cq_next, newest_caller};
use super::queue::{BUSY_MS, QueueStep, queue_next};
use super::slot::whole_by;
use super::spot::cq_spot;
use super::text::{bare, is_final, opens_with_grid, split_ws, words};
use super::types::{Asked, Instance, Level, Status};
use crate::jsutil;

/// How long a call that addressed us, or a contact logged, counts as recent.
pub const CALLED_MS: f64 = 600_000.0;
/// Without a page being used for this long the CQ run ends (47 CFR 97.109, 97.221).
pub const PAGE_MS: f64 = 150_000.0;

/// A page report from further ahead of the clock than this means the clock was set back.
pub const PAGE_AHEAD_MS: f64 = 5_000.0;

/// Nobody is at a page: none has reported for [`PAGE_MS`] (or ever), or the last report is from later than now, which
/// means the clock was set back and counts as none (`nobodyThere`).
pub fn nobody_there(page_at: f64, now: f64) -> bool {
    now - page_at > PAGE_MS || page_at - now > PAGE_AHEAD_MS
}

/// Asked after the Tx frequency move and before the CQ of [`Act::CallCq`] goes out: the same run is still on, it still
/// asks for CQ, and Enable Tx is off.
pub fn still_calls(inst: &Instance, run: RunId) -> bool {
    inst.run
        .as_ref()
        .is_some_and(|r| r.id == run && r.asked == RunAsked::Cq)
        && !inst.status.as_ref().is_some_and(|s| s.tx_enabled)
}

/// The CQ of [`Act::CallCq`] went out or was given up.
pub fn call_done(inst: &mut Instance, run: RunId) {
    if let Some(r) = inst.run.as_mut().filter(|r| r.id == run) {
        r.busy = false;
    }
}

/// The site's own CQ: kept trimmed and in capitals, None when there is none.
pub fn mark_site_cq(inst: &mut Instance, text: Option<&str>) {
    inst.site_cq = text
        .filter(|t| !t.is_empty())
        .map(|t| jsutil::trim(t).to_uppercase());
}

/// Where to move our signal before a CQ: only with the helper there. `next`: it goes out in the period that starts
/// next (up to half a second into one still counts), not in those of our last transmission.
pub fn cq_move(inst: &Instance, helper_on: bool, next: bool, now: f64) -> Option<f64> {
    let slot = inst
        .status
        .as_ref()
        .filter(|_| next)
        .map(|s| ((now - 500.0) / s.period_ms()).ceil().rem_euclid(2.0));
    if helper_on {
        cq_spot(inst, now, slot)
    } else {
        None
    }
}

/// The CQ sent.
#[derive(Debug, Clone, PartialEq)]
pub struct CqSent {
    pub send: Outgoing,
    /// Ask the helper to press Enable Tx.
    pub request_enable: bool,
    /// "helper" or "click" when Enable Tx is off, for the page.
    pub enable_tx: Option<&'static str>,
    /// The new Tx offset, when the signal was moved.
    pub tx_df: Option<f64>,
}

/// Send the CQ, after the move to `spot` (from [`cq_move`]) and once nothing else came first.
pub fn send_cq(
    inst: &mut Instance,
    text: &str,
    spot: Option<f64>,
    helper_on: bool,
    now: f64,
) -> CqSent {
    let st = inst.status.as_ref();
    let tx_df = spot.filter(|&s| st.is_some_and(|x| f64::from(x.tx_df) == s));
    let enabled = st.is_some_and(|x| x.tx_enabled);
    inst.asked = Some(Asked {
        cq: true,
        call: None,
        at: now,
    });
    // its first caller is answered by the server (WSJT-X does not sequence free text)
    mark_site_cq(inst, Some(text));
    CqSent {
        send: Outgoing::FreeText {
            text: text.into(),
            send: true,
        },
        request_enable: !enabled && helper_on,
        enable_tx: (!enabled).then_some(if helper_on { "helper" } else { "click" }),
        tx_df,
    }
}

/// Begin a run.
pub fn start_run(inst: &mut Instance, text: &str, now: f64) {
    inst.run = inst.status.as_ref().map(|st| CqRun {
        id: RunId::fresh(),
        text: text.into(),
        dial_hz: st.dial_hz,
        mode: st.mode.clone(),
        since: now,
        asked_at: now,
        asked: RunAsked::Cq,
        ..CqRun::default()
    });
}

/// What Stop CQ does.
#[derive(Debug, Clone, PartialEq)]
pub struct StopCq {
    /// The station whose contact is finished first.
    pub contact: Option<String>,
    /// Halt every WSJT-X (no contact under way). Either way the CQ to resume after a restart is dropped.
    pub halt_all: bool,
}

pub fn stop_cq(inst: &mut Instance, now: f64) -> StopCq {
    let st = inst.status.clone();
    let on = st.as_ref().is_some_and(|s| s.tx_enabled || s.transmitting);
    let contact = inst
        .run
        .as_ref()
        .is_some_and(|r| r.asked == RunAsked::Answer)
        || st.as_ref().is_some_and(|s| {
            s.transmitting
                && !jsutil::trim(&s.tx_message)
                    .to_uppercase()
                    .starts_with("CQ ")
        });
    inst.run = None;
    if !contact {
        return StopCq {
            contact: None,
            halt_all: true,
        };
    }
    inst.no_cold_at = Some(now);
    let call = st
        .filter(|_| on || inst.wait.is_some())
        .map(|s| bare(&s.dx_call))
        .filter(|c| !c.is_empty());
    StopCq {
        contact: call,
        halt_all: false,
    }
}

/// Logged on this band a few minutes ago.
pub fn recently_logged(inst: &Instance, call: &str, band: &str, now: f64) -> bool {
    inst.logged
        .iter()
        .any(|l| bare(&l.call) == call && l.band.to_uppercase() == band && now - l.at < CALLED_MS)
}

/// Somebody stopped transmitting in WSJT-X: our signal ended well before its time with Enable Tx off, or Enable Tx went
/// off and neither the server did it nor WSJT-X by itself. Like a Halt, nothing goes out on its own after it. `next` is
/// the Status that just arrived, `inst.status` the one before.
pub fn hand_stop(inst: &mut Instance, next: &Status, now: f64) -> Vec<Act> {
    let Some(st) = &inst.status else {
        return Vec::new();
    };
    if next.tx_enabled || now - inst.halt_sent.unwrap_or(f64::NEG_INFINITY) < 5_000.0 {
        return Vec::new();
    }
    let mut why = "";
    if st.transmitting && !next.transmitting && matches!(next.mode.as_str(), "FT8" | "FT4") {
        // counted from the slot it began in: a status packet lost at its end is no Halt
        let ps = next.period_s();
        let began = inst.sent.last().map_or(f64::NAN, |s| s.at) / 1000.0 + 1.0;
        if now / 1000.0 - (began / ps).floor() * ps < whole_by(ps) {
            why = "transmit was stopped in WSJT-X";
        }
    }
    if why.is_empty() && st.tx_enabled {
        let msg = jsutil::trim(&next.tx_message);
        let to = bare(split_ws(msg)[0]);
        let last = words(&next.tx_message);
        let last = &last[last.len() - 1];
        // after the next CQ was asked for, an old RR73 says nothing, unless they asked for it again since
        let end = inst.last_tx.as_ref().map_or(f64::INFINITY, |l| l.end);
        let again = inst.addressed.values().any(|c| {
            let w = words(&c.message);
            bare(&c.call) == to && c.at > end && !is_final(&w[w.len() - 1])
        });
        let run_cq = inst.run.as_ref().is_some_and(|r| r.asked == RunAsked::Cq);
        if !is_final(last) || (run_cq && !again) {
            why = if next.tx_watchdog {
                "nobody answered for as long as WSJT-X allows"
            } else {
                "transmit was turned off in WSJT-X"
            };
        }
    }
    if why.is_empty() {
        return Vec::new();
    }
    inst.stopped_at = Some(now);
    if inst.run.is_some() {
        end_run(inst, why, true, now)
    } else {
        inst.site_cq = None;
        vec![Act::DropPress]
    }
}

/// A transmission starts (or its message changes): what it is says what the run is doing, whoever asked for it.
pub fn run_sends(inst: &mut Instance, st: &Status, now: f64) -> Vec<Act> {
    let msg = jsutil::trim(&st.tx_message).to_uppercase();
    let Some(run) = &mut inst.run else {
        return Vec::new();
    };
    run.asked = if msg.starts_with("CQ ") {
        RunAsked::Cq
    } else {
        RunAsked::Answer
    };
    // whoever answers our CQ gets a report: a call with our grid is to a station the operator picked himself
    if run.asked == RunAsked::Answer && opens_with_grid(&msg) {
        let call = bare(split_ws(&msg)[0]);
        return end_run(inst, &format!("you called {call}"), false, now);
    }
    Vec::new()
}

/// What the tick of a CQ run is told.
#[derive(Debug, Clone, Default)]
pub struct CqEnv {
    /// Why transmitting is held.
    pub held: Option<String>,
    /// Two computers say they are WSJT-X: the reason to give.
    pub crowded: Option<String>,
    /// When a page last said someone is at it.
    pub page_at: f64,
    pub helper_on: bool,
}

/// How long a press of Enable Tx the station app was handed may take to show in WSJT-X.
const LATE_PRESS_MS: f64 = 5_000.0;

/// Enable Tx was pressed or a call sent a moment ago and does not show yet: it is stopped when it lands.
pub fn press_under_way(inst: &mut Instance, now: f64) {
    let off = inst.status.as_ref().is_none_or(|s| !s.tx_enabled);
    if off && inst.keyed_at.is_some_and(|t| now - t < LATE_PRESS_MS) {
        inst.late_press = Some(now);
    }
}

/// The press handed over before a stop: it is stopped as it lands.
pub fn late_press(inst: &mut Instance, next: &Status, now: f64) -> Vec<Act> {
    if !next.tx_enabled {
        return Vec::new();
    }
    match inst.late_press.take() {
        Some(at) if now - at < LATE_PRESS_MS => {
            let mut out = stop(inst, false, now);
            out.push(Act::Note {
                text: "Enable Tx came on after it was stopped, so it was turned off again.".into(),
                level: Some(Level::Warn),
            });
            out
        }
        _ => Vec::new(),
    }
}

/// Twice a second: the next CQ, when the contact is over. `ignored`: a dupe or a random on that band
/// ([`super::contact::ignored_of`]); a contact just logged counts too.
pub fn cq_tick(
    inst: &mut Instance,
    env: &CqEnv,
    now: f64,
    ignored: impl Fn(&Instance, &str, &str) -> bool,
) -> Vec<Act> {
    let Some(run) = inst.run.as_ref().filter(|r| !r.busy) else {
        return Vec::new();
    };
    let tx_on = inst
        .status
        .as_ref()
        .is_some_and(|s| s.tx_enabled || s.transmitting);
    let cq = run.asked == RunAsked::Cq;
    // a CQ already on the air is stopped too; a contact under way is left to end
    let quit = |inst: &mut Instance| {
        if cq && tx_on {
            return stop(inst, false, now);
        }
        if cq {
            press_under_way(inst, now);
        }
        Vec::new()
    };
    if let Some(held) = env.held.as_deref().filter(|h| !h.is_empty()) {
        let mut out = quit(inst);
        out.extend(end_run(inst, held, true, now));
        return out;
    }
    let nobody = nobody_there(env.page_at, now)
        .then_some("nobody is at a W1GIV page (none open, or none used for 10 minutes)");
    if let Some(why) = env.crowded.as_deref().or(nobody) {
        let mut out = quit(inst);
        out.extend(end_run(inst, why, true, now));
        return out;
    }
    // logged a moment ago, or worked from where they are now: not answered by itself
    let recent = |call: &str, band: &str| {
        ignored(inst, call, band) || recently_logged(inst, call, band, now)
    };
    let newer = newest_caller(inst, run, now, recent);
    if let Some((d, from)) = &newer
        && inst.answered_utc.as_deref() != Some(d.utc.as_str())
    {
        let call = d.call.clone().unwrap_or_default();
        let text = format!(
            "{from} did not answer your 2 reports and {call} called you: switched to {call}."
        );
        let (d, from) = (d.clone(), from.clone());
        if let Some(r) = &mut inst.run {
            r.dropped.push(from);
        }
        inst.answered_utc = Some(d.utc.clone());
        return vec![Act::Answer(Box::new(d)), Act::Note { text, level: None }];
    }
    let step = cq_next(inst, run, now, recent);
    if step == CqStep::Wait {
        return Vec::new();
    }
    if let CqStep::End(why) = &step {
        // the CQ itself must not go on somewhere else, with nothing on the page to stop it
        let mut out = quit(inst);
        out.extend(end_run(inst, why, true, now));
        return out;
    }
    if !env.helper_on {
        return end_run(inst, "the PC helper is not running", true, now);
    }
    if let Some(r) = &mut inst.run {
        r.asked_at = now;
        r.gave_up = None;
    }
    if let CqStep::Answer(d) = step {
        inst.answered_utc = Some(d.utc.clone());
        let text = format!(
            "{} called you: replying before the next CQ.",
            d.call.clone().unwrap_or_default()
        );
        return vec![Act::Answer(d), Act::Note { text, level: None }];
    }
    inst.wait = None;
    match &mut inst.run {
        Some(r) => {
            r.asked = RunAsked::Cq;
            r.busy = true;
            vec![Act::CallCq {
                text: r.text.clone(),
                run: r.id,
            }]
        }
        None => Vec::new(),
    }
}

/// What the tick of the queued station is told.
#[derive(Debug, Clone, Default)]
pub struct QueueEnv {
    /// The hub's last click.
    pub replied_at: f64,
    /// The later of the last Halt and the last job on the radio.
    pub stop_at: f64,
    pub held: Option<String>,
}

/// Twice a second: the queued station, once our contact is over and it is free.
pub fn queue_tick(inst: &mut Instance, env: &QueueEnv, now: f64) -> Vec<Act> {
    let Some(q) = inst.queued.clone() else {
        return Vec::new();
    };
    let end = |inst: &mut Instance, why: Option<&str>| {
        inst.queued = None;
        if let Some(why) = why {
            inst.note(
                now,
                format!("Your queued call to {} was dropped: {why}.", q.call),
                Some(Level::Warn),
            );
        }
        Vec::new()
    };
    // another click replaced it; a Halt here or in WSJT-X, a job or a stop by the server ends it
    if env.replied_at != q.click_at {
        return end(inst, None);
    }
    if env.stop_at > q.at
        || inst.stopped_at.unwrap_or(f64::NEG_INFINITY) > q.at
        || inst.stops != q.stops
    {
        return end(inst, Some("transmitting was stopped"));
    }
    if let Some(held) = env.held.as_deref().filter(|h| !h.is_empty()) {
        return end(inst, Some(held));
    }
    let me = inst
        .status
        .as_ref()
        .map_or_else(String::new, |s| s.de_call.clone());
    match queue_next(inst, &q, &me, now) {
        QueueStep::Wait => Vec::new(),
        QueueStep::Drop(why) => end(inst, Some(&why)),
        QueueStep::Busy(with) => {
            let mut tell = false;
            if let Some(x) = &mut inst.queued {
                x.busy_since.get_or_insert(now);
                if x.told.as_deref() != Some(with.as_str()) {
                    x.told = Some(with.clone());
                    tell = true;
                }
            }
            if tell {
                inst.note(
                    now,
                    format!(
                        "{} is working {with}: you call them when they are free (up to {} minutes).",
                        q.call,
                        jsutil::number_to_string(BUSY_MS / 60_000.0)
                    ),
                    None,
                );
            }
            Vec::new()
        }
        QueueStep::Go(d) => {
            inst.queued = None;
            inst.released_at = Some(now);
            vec![Act::SendAnswer(d)]
        }
    }
}
