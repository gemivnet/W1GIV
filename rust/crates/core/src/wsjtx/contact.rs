//! Which decode the server answers by itself (`onDecode`'s end, `busyDx` and `lateAnswer` of the TypeScript's Hub):
//! their answer after our last try, a late answer, a call out of the blue, the first answer to our CQ, and the station
//! that went to work someone else.

use super::act::{Act, halt};
use super::answer::{Answer, Marks, answer, answering, queue};
use super::cq::CALLED_MS;
use super::cqrun::RunAsked;
use super::queue::{ended, exchange_with};
use super::slot::band_of;
use super::text::{
    bare, is_any_report, is_final, is_grid, is_r_report, opens_qso, opens_with_grid, split_ws,
    words,
};
use super::types::{
    Asked, AutoReplies, Decode, DecodeOut, Instance, Level, Passed, Status, Untouched,
};
use crate::jsutil;

/// How often the server answers one station by itself after one click: enough for a whole contact with repeats.
pub const MAX_AUTO_REPLIES: u32 = 4;
/// How long after our last transmission to a station its answer is still switched to.
pub const LATE_MS: f64 = 5.0 * 60_000.0;
/// How long the CQ auto-answer waits for WSJT-X's own "Call 1st" before it replies.
pub const CQ_WAIT_MS: u64 = 400;
/// How long a Reply waits for a slow radio to take the raised power.
pub const BOOST_WAIT_MS: u64 = 700;

fn last_of(m: &str) -> String {
    words(m).pop().unwrap_or_default()
}

fn auto_count(inst: &Instance, call: &str) -> u32 {
    inst.auto_replies
        .as_ref()
        .filter(|a| a.dx == call)
        .map_or(0, |a| a.n)
}

/// The station we are calling, and that has not answered us, was decoded working someone else: Enable Tx goes off and
/// the page says who. For a fresh decode that is not to us.
fn busy_dx(inst: &mut Instance, message: &str, me: &str, click_at: f64, now: f64) -> Vec<Act> {
    let Some(st) = inst.status.clone() else {
        return Vec::new();
    };
    let dx = bare(&st.dx_call);
    if dx.is_empty() || !st.tx_enabled {
        return Vec::new();
    }
    let w = words(message);
    if w.len() < 3 || w[0] == "CQ" || bare(&w[1]) != dx || bare(&w[0]) == bare(me) {
        return Vec::new();
    }
    let last = w[w.len() - 1].as_str();
    // RR73 looks like a grid but ends a QSO
    if last == "RR73" || !(is_any_report(last) || is_grid(last)) {
        return Vec::new();
    }
    // only while we are calling them, not mid-QSO with them
    let first_call = inst.answered.as_ref().is_some_and(|a| {
        a.call == dx && a.at > inst.last_tx.as_ref().map_or(f64::NEG_INFINITY, |l| l.start)
    });
    if bare(split_ws(jsutil::trim(&st.tx_message))[0]) != dx && !first_call {
        return Vec::new();
    }
    let band = band_of(st.dial_hz);
    if inst
        .addressed
        .get(&format!("{dx}|{band}"))
        .is_some_and(|t| now - t.at < 180_000.0)
    {
        return Vec::new();
    }
    let other = bare(&w[0]);
    let key = format!("{dx}|{other}");
    inst.halt_sent = Some(now);
    let out = vec![halt(true)];
    // he asked for them: call them again once they are free, from their newest CQ or call to us
    let d = inst
        .decodes
        .iter()
        .rev()
        .find(|x| {
            x.band.as_deref() == Some(band.as_str())
                && !x.d.off_air
                && x.call
                    .as_deref()
                    .is_some_and(|c| !c.is_empty() && bare(c) == dx)
                && (x.cq || x.to_me)
        })
        .cloned();
    let queued = d.is_some() && inst.queued.as_ref().is_none_or(|q| q.call == dx);
    if queued
        && inst.queued.is_none()
        && let Some(d) = &d
    {
        queue(inst, d, &dx, &band, click_at, now);
    }
    if inst.busy_dx.as_deref() == Some(key.as_str()) {
        return out;
    }
    inst.busy_dx = Some(key);
    let text = if queued {
        format!("{dx} is working {other}: stopped calling. You call them again when they are free.")
    } else {
        format!("{dx} is working {other}: stopped calling. Answer {dx} again when they are free.")
    };
    inst.note(now, text, Some(Level::Warn));
    out
}

/// What a decode to us is to the wait after our last allowed call.
#[derive(Debug, Clone, PartialEq)]
enum WaitReply {
    /// Not the station waited for: the other rules have it.
    No,
    /// Theirs, and nothing more is sent.
    Done,
    /// Answer it.
    Reply { note: String },
}

/// At most `ms` ago; one later than now means the clock was set back, and counts as long ago.
fn lately(at: f64, now: f64, ms: f64) -> bool {
    (-5_000.0..=ms).contains(&(now - at))
}

/// Somebody clicked, here or in WSJT-X, or had the page open lately, or a CQ run (which needs that itself) is on: without
/// it nothing the server decides by itself may start a transmission (97.109). A contact under way is finished for a few
/// minutes after the last sign of somebody at a page.
fn attended(inst: &Instance, env: &LateEnv, now: f64) -> bool {
    inst.run.is_some()
        || lately(env.replied_at, now, 2.0 * LATE_MS)
        || inst
            .hand_at
            .is_some_and(|at| lately(at, now, 2.0 * LATE_MS))
        || lately(env.page_at, now, LATE_MS)
}

fn untouched(inst: &Instance, st: &Status, halts: u64, calls: u64) -> Untouched {
    Untouched {
        halts,
        calls,
        stops: inst.stops,
        stopped_at: inst.stopped_at,
        halt_sent: inst.halt_sent,
        dial_hz: st.dial_hz,
        mode: st.mode.clone(),
    }
}

/// Nothing is being transmitted, was stopped or was picked since the wait was given up.
fn may_go_back(inst: &Instance, p: &Passed, halts: u64, calls: u64) -> bool {
    inst.status.as_ref().is_some_and(|st| {
        let dx = bare(&st.dx_call);
        !st.transmitting
            && p.then == untouched(inst, st, halts, calls)
            && (dx == bare(&p.wait.dx) || dx == p.to)
    })
}

/// The station we called answers in the same period as somebody who was decoded a moment earlier and is being answered:
/// the wait for the one we called is on again, unless a transmission has begun, anything was stopped, or
/// the operator picked another station, band or mode since.
/// Their 73, or our RR73 or 73, has ended that contact: there is nothing to go back for.
fn back_to_called(
    inst: &mut Instance,
    call: &str,
    message: &str,
    utc: &str,
    env: &LateEnv,
    now: f64,
) {
    let free = inst
        .passed
        .as_ref()
        .is_some_and(|p| may_go_back(inst, p, env.halts, env.calls));
    if last_of(message) == "73" {
        return;
    }
    let held = env.held.as_deref().is_some_and(|h| !h.is_empty());
    if let Some(p) = inst.passed.as_mut()
        && p.back.is_none()
        && p.wait.dx == call
        && p.utc == utc
        && !is_final(&last_of(&p.wait.last))
        && free
        && !held
    {
        p.back = Some(now);
        inst.wait = Some(p.wait.clone());
    }
}

/// After our last allowed call: their answer turns Enable Tx back on through a Reply. Nothing is sent when both sides
/// have already signed, nor when nobody is there.
fn wait_reply(
    inst: &mut Instance,
    call: &str,
    message: &str,
    attended: bool,
    now: f64,
) -> WaitReply {
    let Some(w) = inst
        .wait
        .as_mut()
        .filter(|w| !w.replied && w.dx == call && now <= w.until)
    else {
        return WaitReply::No;
    };
    w.replied = true;
    let ours = split_ws(&w.last).last().is_some_and(|x| is_final(x));
    let theirs = last_of(message);
    if ours && is_final(&theirs) {
        inst.note(
            now,
            format!("{call} sent {theirs}: the QSO is complete."),
            None,
        );
        return WaitReply::Done;
    }
    if ours {
        // it goes out once more at most ([`rr73_again`]); after that the page offers it
        let text = format!(
            "{call} sent {theirs} again: they may still need your RR73. Nothing more goes out unless you pick them up."
        );
        inst.note(now, text, None);
        return WaitReply::Done;
    }
    if !attended {
        let text = format!(
            "{call} answered ({}), but nobody is at a W1GIV page: not replied. Click to go on.",
            jsutil::trim(message)
        );
        inst.note(now, text, Some(Level::Warn));
        return WaitReply::Done;
    }
    let auto = auto_count(inst, call);
    if auto >= MAX_AUTO_REPLIES {
        let text = format!(
            "{call} keeps sending \"{}\" and is not getting your answer: stopped. Click to try again.",
            jsutil::trim(message)
        );
        inst.note(now, text, Some(Level::Warn));
        if let Some(run) = &mut inst.run {
            run.gave_up = Some(bare(call));
        }
        return WaitReply::Done;
    }
    inst.auto_replies = Some(AutoReplies {
        dx: call.into(),
        n: auto + 1,
    });
    WaitReply::Reply {
        note: format!("{call} answered ({}): replying.", jsutil::trim(message)),
    }
}

/// They send their R-report again after our RR73, so they did not copy it: it goes out once more by itself, and only
/// once (the operator, 2027-01-01). Only while that RR73 is the last thing we sent, Tx is off, and nothing was stopped,
/// answered, queued or retuned since; in a CQ run before the next CQ is asked for. Returns what to tell him.
fn rr73_again(
    inst: &mut Instance,
    call: &str,
    message: &str,
    utc: &str,
    env: &LateEnv,
    attended: bool,
    now: f64,
) -> Option<String> {
    let st = inst.status.as_ref()?;
    let theirs = last_of(message);
    let rogers = |m: &str| ended(m, call) && last_of(m) != "73";
    let at = inst.sent.last().filter(|s| rogers(&s.message))?.at;
    let times = inst
        .sent
        .iter()
        .rev()
        .filter(|s| bare(split_ws(&s.message)[0]) == call)
        .take_while(|s| rogers(&s.message))
        .count();
    let p = st.period_ms();
    let since = |t: Option<f64>| t.is_some_and(|t| t >= at);
    let auto = auto_count(inst, call);
    let go = is_r_report(&theirs)
        && times == 1
        // their next two turns, not a late decode of the one our RR73 answered
        && now - at > p
        && now - at <= 4.0 * p + 3_000.0
        && !st.transmitting
        && !st.tx_enabled
        && bare(&st.dx_call) == call
        && env.stop_at < at
        && !since(inst.stopped_at)
        && !since(inst.no_cold_at)
        && inst
            .sent_on
            .as_ref()
            .is_some_and(|(hz, mode)| (st.dial_hz - hz).abs() <= 100.0 && st.mode == *mode)
        // his click goes first, also while it still waits for its slot or for the signal to move
        && env.replied_at < at
        && !since(inst.released_at)
        && !since(inst.answered.as_ref().map(|a| a.at))
        && inst.queued.is_none()
        && inst
            .run
            .as_ref()
            .is_none_or(|r| r.asked == RunAsked::Answer && !r.left(call))
        && inst.answered_utc.as_deref() != Some(utc)
        && env.held.as_deref().is_none_or(str::is_empty)
        && attended
        && auto < MAX_AUTO_REPLIES;
    if !go {
        return None;
    }
    inst.auto_replies = Some(AutoReplies {
        dx: call.into(),
        n: auto + 1,
    });
    inst.answered_utc = Some(utc.into());
    if let Some(w) = inst.wait.as_mut().filter(|w| w.dx == call) {
        w.replied = true;
    }
    answering(inst, now); // the run's next CQ waits for it
    Some(format!(
        "{call} sent {theirs} again: sending RR73 once more."
    ))
}

/// When an answer the server sends a moment later was decided.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decided {
    /// [`Marks::halts`] and [`Marks::calls`] then.
    pub halts: u64,
    pub calls: u64,
}

/// Whether it may still go: no Halt or job since, no click since (the operator's goes first), and nothing holds.
pub fn still_wanted(d: Decided, marks: Marks, held: Option<&str>) -> bool {
    marks.halts == d.halts && marks.calls == d.calls && held.is_none_or(str::is_empty)
}

/// What the late-answer rule is told.
#[derive(Debug, Clone, Default)]
pub struct LateEnv {
    pub stop_at: f64,
    pub replied_at: f64,
    /// When a page last said somebody is at it.
    pub page_at: f64,
    /// [`Marks::halts`] and [`Marks::calls`].
    pub halts: u64,
    pub calls: u64,
    pub held: Option<String>,
}

/// A station called in the last few minutes answers after we gave up on it, or one calls us out of the blue while
/// nothing is being sent: switch to it. None: not this rule's. The decode is the newest one (`inst.decodes`' last).
fn late_answer(
    inst: &mut Instance,
    message: &str,
    from: &str,
    band: &str,
    utc: &str,
    env: &LateEnv,
    now: f64,
) -> Option<Vec<Act>> {
    let st = inst.status.clone()?;
    let call = bare(from);
    let last = last_of(message);
    let dx = bare(&st.dx_call);
    let at = inst.tried.get(&format!("{call}|{band}")).copied();
    let stopped = env
        .stop_at
        .max(inst.stopped_at.unwrap_or(f64::NEG_INFINITY));
    let no_cold = inst.no_cold_at.unwrap_or(f64::NEG_INFINITY);
    // ended with our RR73 or 73: only [`rr73_again`] sends any of it again
    let over = inst
        .sent
        .iter()
        .rev()
        .find(|s| bare(split_ws(&s.message)[0]) == call)
        .is_some_and(|s| ended(&s.message, &call));
    let tried = !over
        && at.is_some_and(|at| {
            lately(at, now, LATE_MS) && stopped < at && (no_cold < at || call == dx)
        });
    // a cold call from a dupe or a random is left alone
    let newest = inst.decodes.last();
    let cold = opens_qso(message)
        && !newest.is_some_and(|d| d.dupe)
        && !newest.is_some_and(|d| d.no_grid)
        && !st.tx_enabled
        && !st.transmitting
        && (inst.run.as_ref().is_some_and(|r| {
            inst.last_tx.as_ref().map_or(f64::NEG_INFINITY, |l| l.end) >= r.asked_at
        }) || (lately(env.replied_at, now, LATE_MS) && stopped.max(no_cold) < env.replied_at));
    let answers =
        is_any_report(&last) || last == "RR73" || last == "RRR" || opens_with_grid(message);
    if !(tried && answers) && !cold {
        return None;
    }
    if (inst.run.is_none() && !lately(env.replied_at, now, 2.0 * LATE_MS))
        || env.held.as_deref().is_some_and(|h| !h.is_empty())
        || inst.answered_utc.as_deref() == Some(utc)
    {
        return None;
    }
    if inst.queued.as_ref().is_some_and(|q| bare(&q.call) != call) {
        return None; // the station he queued goes first
    }
    // left for a newer caller: a new call of theirs is not gone back to, the answer to our report is (2027-01-02)
    if opens_qso(message) && inst.run.as_ref().is_some_and(|r| r.left(&call)) {
        return None;
    }
    if inst
        .logged
        .iter()
        .any(|l| bare(&l.call) == call && l.band.to_uppercase() == band && now - l.at < CALLED_MS)
    {
        return None;
    }
    let opening = |m: &str| {
        let t = jsutil::trim(m);
        let w = split_ws(t);
        t.is_empty() || w[0] == "CQ" || w.len() == 2 || opens_with_grid(m)
    };
    let on = st.tx_enabled || st.transmitting;
    let cur = jsutil::trim(&st.tx_message).to_uppercase();
    // WSJT-X goes on by itself; a CQ has its own answer, except for the rest of a contact that came just after it
    // began again
    let free = inst.run.as_ref().is_some_and(|r| r.asked == RunAsked::Cq);
    if on {
        let skip = if free || cur.starts_with("CQ ") {
            !(free && tried && !opens_qso(message))
        } else {
            dx == call
        };
        if skip {
            return None;
        }
    }
    // mid-contact: past our first call to somebody, or they have just answered it
    if !free && on && !opening(&cur) {
        return None;
    }
    let pm = st.period_ms();
    if !free
        && let Some(before) = inst.sent.last()
        && now - before.at < 3.0 * pm
        && bare(split_ws(&before.message)[0]) != call
        && !opening(&before.message)
        && !is_final(&last_of(&before.message))
    {
        return None;
    }
    if !free
        && !dx.is_empty()
        && dx != call
        && inst
            .addressed
            .get(&format!("{dx}|{band}"))
            .is_some_and(|t| now - t.at < 2.0 * pm)
        && !inst.sent.last().is_some_and(|s| ended(&s.message, &dx))
    {
        return None;
    }
    let auto = auto_count(inst, &call);
    if auto >= MAX_AUTO_REPLIES {
        return None;
    }
    inst.auto_replies = Some(AutoReplies {
        dx: call.clone(),
        n: auto + 1,
    });
    if let Some(r) = &mut inst.run {
        r.dropped.retain(|c| *c != call);
    }
    let wait = inst.wait.take();
    inst.passed = wait
        .filter(|w| !w.replied && w.dx != call && now <= w.until)
        .map(|wait| Passed {
            wait,
            utc: utc.into(),
            to: call.clone(),
            then: untouched(inst, &st, env.halts, env.calls),
            back: None,
        });
    inst.answered_utc = Some(utc.into());
    let was: &str = if free || cur.starts_with("CQ ") {
        "CQ"
    } else if dx != call {
        &dx
    } else {
        ""
    };
    let how = if tried {
        "answered your earlier call"
    } else {
        "is calling you"
    };
    let what = if on && !was.is_empty() {
        format!("switched from {was}")
    } else {
        "replying".to_string()
    };
    let text = format!("{from} {how} ({last}): {what}.");
    let mut out = Vec::new();
    if let Some(d) = inst.decodes.last() {
        out.push(Act::Answer(Box::new(d.clone())));
    }
    out.push(Act::Note { text, level: None });
    Some(out)
}

/// Calling CQ: WSJT-X's Tx message, or our run, says it is a CQ going out.
pub fn cq_now(inst: &Instance, st: &Status) -> bool {
    st.tx_enabled
        && (jsutil::trim(&st.tx_message)
            .to_uppercase()
            .starts_with("CQ ")
            || inst.run.as_ref().is_some_and(|r| r.asked == RunAsked::Cq))
}

/// Calling CQ: the first station that opens a QSO with us in a period gets a report.
fn cq_auto(
    inst: &mut Instance,
    message: &str,
    call: &str,
    band: &str,
    utc: &str,
    now: f64,
) -> bool {
    let Some(st) = &inst.status else {
        return false;
    };
    let newest = inst.decodes.last();
    let go = cq_now(inst, st)
        && inst.answered_utc.as_deref() != Some(utc)
        && opens_qso(message)
        && !inst.run.as_ref().is_some_and(|r| r.left(&bare(call)))
        && !newest.is_some_and(|d| d.dupe)
        && !newest.is_some_and(|d| d.no_grid)
        && !inst.logged.iter().any(|l| {
            l.call.to_uppercase() == call && l.band.to_uppercase() == band && now - l.at < CALLED_MS
        });
    if go {
        inst.answered_utc = Some(utc.into());
    }
    go
}

/// The reply to our CQ, [`CQ_WAIT_MS`] after [`React::CqAnswer`], unless WSJT-X has answered meanwhile. `d`, `call` and
/// `decided` are the ones it carried.
pub fn cq_auto_go(
    inst: &mut Instance,
    d: &Decode,
    call: &str,
    decided: Decided,
    marks: Marks,
    held: Option<&str>,
    now: f64,
) -> Vec<Act> {
    if !still_wanted(decided, marks, held) {
        return Vec::new();
    }
    if !inst.status.as_ref().is_some_and(|s| cq_now(inst, s)) {
        return Vec::new(); // WSJT-X answered, or Tx went off
    }
    if exchange_with(inst, now).is_some_and(|m| !m.is_empty() && m != bare(call)) {
        return Vec::new(); // the rest of another contact goes out first
    }
    answering(inst, now);
    inst.asked = Some(Asked {
        cq: false,
        call: Some(bare(call)),
        at: now,
    });
    inst.note(now, format!("{call} answered your CQ: replying."), None);
    vec![Act::Send(super::act::Outgoing::Reply(d.clone()))]
}

/// What the newest decode makes the server do.
#[derive(Debug, Clone, PartialEq)]
pub enum React {
    Nothing,
    /// Do these, in order.
    Do(Vec<Act>),
    /// Their answer after our last allowed call. Raise the power first when boost would ([`BOOST_WAIT_MS`] at most),
    /// then [`reply_go`].
    Reply {
        d: Box<DecodeOut>,
        note: String,
        decided: Decided,
    },
    /// The first answer to our CQ: after [`CQ_WAIT_MS`] call [`cq_auto_go`].
    CqAnswer {
        d: Box<Decode>,
        call: String,
        decided: Decided,
    },
}

/// The one way in for a decode, after it has been pushed (it is `inst.decodes`' last; `env.replied_at`: the hub's last
/// click). Only a fresh one that is not low confidence starts anything. Not to us: the station we call may have gone to
/// work someone else. To us, and not our own call: their answer after our last try, else a late answer or a call out of
/// the blue, else the first answer to our CQ.
pub fn react(inst: &mut Instance, env: &LateEnv, now: f64) -> React {
    let Some(x) = inst.decodes.last().cloned() else {
        return React::Nothing;
    };
    let Some(me) = inst.status.as_ref().map(|s| s.de_call.clone()) else {
        return React::Nothing;
    };
    if !x.d.is_new || x.d.off_air || x.d.low_confidence {
        return React::Nothing;
    }
    if !x.to_me {
        return React::Do(busy_dx(inst, &x.d.message, &me, env.replied_at, now));
    }
    let Some(call) = x
        .call
        .clone()
        .filter(|c| !c.is_empty() && bare(c) != bare(&me))
    else {
        return React::Nothing;
    };
    let decided = Decided {
        halts: env.halts,
        calls: env.calls,
    };
    let there = attended(inst, env, now);
    back_to_called(inst, &call, &x.d.message, &x.utc, env, now);
    if let Some(note) = rr73_again(inst, &bare(&call), &x.d.message, &x.utc, env, there, now) {
        return React::Reply {
            d: Box::new(x),
            note,
            decided,
        };
    }
    match wait_reply(inst, &call, &x.d.message, there, now) {
        WaitReply::No => {}
        WaitReply::Done => return React::Nothing,
        WaitReply::Reply { note } => {
            return React::Reply {
                d: Box::new(x),
                note,
                decided,
            };
        }
    }
    let band = x.band.clone().unwrap_or_default();
    if let Some(acts) = late_answer(inst, &x.d.message, &call, &band, &x.utc, env, now) {
        return React::Do(acts);
    }
    if cq_auto(inst, &x.d.message, &call, &band, &x.utc, now) {
        return React::CqAnswer {
            d: Box::new(x.d),
            call,
            decided,
        };
    }
    React::Nothing
}

/// The answer of [`React::Reply`], unless it is no longer wanted. None: nothing goes out.
pub fn reply_go(
    inst: &mut Instance,
    d: &DecodeOut,
    note: String,
    decided: Decided,
    marks: Marks,
    held: Option<&str>,
    now: f64,
) -> Option<Answer> {
    if !still_wanted(decided, marks, held) {
        return None;
    }
    // gone back to a moment ago: this may have waited for the power since
    let call = d.call.as_deref().map_or_else(String::new, bare);
    if inst.passed.as_ref().is_some_and(|p| {
        p.back
            .is_some_and(|at| (0.0..2_000.0).contains(&(now - at)))
            && bare(&p.wait.dx) == call
            && !may_go_back(inst, p, marks.halts, marks.calls)
    }) {
        return None;
    }
    let out = answer(inst, d, marks, now);
    inst.note(now, note, None);
    Some(out)
}
