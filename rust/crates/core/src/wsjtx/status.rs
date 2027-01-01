//! What a Status changes before any guard looks at it, the limit on tries, and the check for a station that never
//! called (`handle`'s status case, `watchTries` and `watchStale` of the TypeScript's Hub).
//!
//! The hub's order for a Status (`inst.status` is still the one before until the end): `last_decode_at` when
//! `decoding` or unset; [`status_edges`]; [`super::cq::hand_stop`]; [`super::cq::run_sends`] when [`runs_send`];
//! [`record_tx_start`]; [`band_change`]; Halt Tx when transmitting is held and Enable Tx or a transmission is on;
//! [`super::guards::watch60`], [`super::guards::watch_privileges`], [`super::guards::watch_shift`], [`watch_stale`],
//! [`super::guards::watch_tx`], [`watch_tries`], the SWR guard ([`super::guards::swr_start`]); `inst.status = next`;
//! then [`super::boost::Boost::on_status`].

use super::act::{Act, halt, stop};
use super::cq::CALLED_MS;
use super::slot::{band_of, tx_period_utc};
use super::text::{bare, is_final, is_r_report, is_real_grid, is_report, split_ws, words};
use super::types::{Instance, LastTx, Level, Sent, Status, Tries, Wait};
use crate::jsutil;

/// The end of the site's CQ (Enable Tx went off) and of a transmission.
pub fn status_edges(inst: &mut Instance, next: &Status, now: f64) {
    if !next.transmitting {
        inst.outside = None; // the next transmission stopped as outside the rules is said again
    }
    let same_port = inst.status_port.replace(inst.port) == Some(inst.port);
    let Some(st) = &inst.status else { return };
    if st.tx_enabled && !next.tx_enabled {
        inst.site_cq = None;
    }
    // this soon after the server asked for it, it is the server's doing
    if same_port
        && !st.tx_enabled
        && next.tx_enabled
        && inst.keyed_at.is_none_or(|t| now - t > 15_000.0)
    {
        inst.hand_at = Some(now);
    }
    if st.transmitting && !next.transmitting {
        inst.last_tx = Some(LastTx {
            start: inst.sent.last().map_or(now, |s| s.at),
            end: now,
            message: jsutil::trim(&st.tx_message).to_string(),
        });
    }
}

/// A transmission starts, or its message changes: [`super::cq::run_sends`] is to hear of it.
pub fn runs_send(inst: &Instance, next: &Status) -> bool {
    next.transmitting
        && !jsutil::trim(&next.tx_message).is_empty()
        && inst
            .status
            .as_ref()
            .is_none_or(|s| !s.transmitting || s.tx_message != next.tx_message)
}

fn to_key(message: &str, dial_hz: f64) -> String {
    format!("{}|{}", bare(split_ws(message)[0]), band_of(dial_hz))
}

/// Note our transmission as it starts, or the message WSJT-X changed it to half way.
pub fn record_tx_start(inst: &mut Instance, next: &Status, now: f64) {
    let message = jsutil::trim(&next.tx_message).to_string();
    let was_tx = inst.status.as_ref().is_some_and(|s| s.transmitting);
    if next.transmitting && !was_tx && !message.is_empty() {
        let pm = next.period_ms();
        inst.sent.push(Sent {
            utc: tx_period_utc(now, pm),
            message: message.clone(),
            df: next.tx_df,
            at: now,
        });
        inst.sent_on = Some((next.dial_hz, next.mode.clone()));
        if inst.sent.len() > 8 {
            inst.sent.remove(0);
        }
        if inst.tried.len() > 300 {
            inst.tried.clear();
        }
        let key = to_key(&message, next.dial_hz);
        inst.tried.insert(key, now);
        return;
    }
    let was = inst
        .status
        .as_ref()
        .map(|s| jsutil::trim(&s.tx_message).to_string())
        .unwrap_or_default();
    if next.transmitting && was_tx && !message.is_empty() && message != was {
        // WSJT-X restarted the transmission under way with another message: what went out is the new one
        if let Some(s) = inst.sent.last_mut() {
            s.message = message.clone();
        }
        if let Some(a) = &mut inst.tx_acc {
            a.msg = message.clone();
        }
        if inst.tried.len() > 300 {
            inst.tried.clear();
        }
        let key = to_key(&message, next.dial_hz);
        inst.tried.insert(key, now);
        inst.note(
            now,
            format!("WSJT-X changed the message going out from \"{was}\" to \"{message}\"."),
            Some(Level::Warn),
        );
    }
}

/// A dial job (a scan, a memory write) has the radio, or had it in the last minute; `freed_ms`: how long ago the radio
/// was let go (infinite when never).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DialJob {
    pub job: bool,
    pub freed_ms: f64,
}

/// A dial job counts for this long after it let the radio go.
pub const JOB_SETTLE_MS: f64 = 60_000.0;

/// The new band and mode when WSJT-X's band really changed, for the tuner: not a radio coming back, nor a job's dial
/// coming back.
pub fn band_change(
    inst: &mut Instance,
    next: &Status,
    job: DialJob,
    now: f64,
) -> Option<(String, String)> {
    let before = inst.status.as_ref().map(|s| s.dial_hz);
    if next.dial_hz != 0.0 && before.is_none_or(|d| d == 0.0) {
        inst.dial_since = Some(now);
    }
    let was = band_of(before?);
    let band = band_of(next.dial_hz);
    if was == band {
        return None;
    }
    inst.band_since = Some(now);
    let mut back = false;
    if job.job {
        match &inst.job_band {
            None => inst.job_band = Some(was.clone()),
            Some(b) if *b == band => inst.job_band = None,
            Some(_) => {}
        }
    } else if let Some(b) = inst.job_band.take() {
        back = band == b && job.freed_ms < 600_000.0;
    }
    let settled = now - inst.dial_since.unwrap_or(f64::INFINITY) > 60_000.0;
    (!was.is_empty() && !band.is_empty() && !job.job && !back && settled)
        .then(|| (band, next.mode.clone()))
}

/// How many times to call a station that does not answer (state `wsjtx.tries`); 0 = never stop.
pub fn tries_limit(state: Option<&str>) -> u32 {
    let v = state.map_or(1.0, jsutil::number);
    if v.fract() == 0.0 && (0.0..=20.0).contains(&v) {
        v as u32
    } else {
        1
    }
}

/// The same for the first call (state `wsjtx.tries.first`); follows the other until it is set.
pub fn first_tries(first: Option<&str>, tries: Option<&str>) -> u32 {
    if let Some(s) = first.filter(|s| !s.is_empty()) {
        let v = jsutil::number(s);
        if v.fract() == 0.0 && (0.0..=20.0).contains(&v) {
            return v as u32;
        }
    }
    tries_limit(tries)
}

/// SWR that earns a warning, and SWR that stops transmitting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwrLimits {
    pub warn: f64,
    pub stop: f64,
}

/// State `wsjtx.swr` = "warn,stop".
pub fn swr_limits(state: Option<&str>) -> SwrLimits {
    let mut it = state.unwrap_or("2,3").split(',').map(jsutil::number);
    let w = it.next().unwrap_or(f64::NAN);
    let s = it.next().unwrap_or(f64::NAN);
    SwrLimits {
        warn: if (1.2..=5.0).contains(&w) { w } else { 2.0 },
        stop: if (1.5..=10.0).contains(&s) { s } else { 3.0 },
    }
}

/// A fresh decode from `call` to us on `band` at or after `since`.
pub fn called_since(inst: &Instance, call: &str, band: &str, since: f64) -> bool {
    inst.addressed
        .get(&format!("{call}|{band}"))
        .map_or(-1.0, |c| c.at)
        >= since
}

/// One call, then stop: the moment our last allowed transmission of a message ends, Enable Tx is turned off. `tries`,
/// `first`: [`tries_limit`] and [`first_tries`].
pub fn watch_tries(
    inst: &mut Instance,
    next: &Status,
    tries: u32,
    first: u32,
    now: f64,
) -> Vec<Act> {
    let prev_tx = inst.status.as_ref().is_some_and(|s| s.transmitting);
    let w = words(&next.tx_message);
    let msg = jsutil::trim(&next.tx_message).to_uppercase();
    let tail = w[w.len() - 1].as_str();
    // the opening call has its own number of tries
    let limit = if is_final(tail) {
        1 // our RR73 or 73 goes out once a go, whatever the number of tries is (2027-01-01)
    } else if w.len() == 2 || is_real_grid(tail) {
        first
    } else {
        tries
    };
    let dx = bare(&next.dx_call);
    let calling = !dx.is_empty() && w.len() >= 2 && bare(&w[0]) == dx;
    let key = if calling {
        format!("{dx}|{msg}")
    } else {
        String::new()
    };
    if inst.wait.as_ref().is_some_and(|w| w.dx != dx) {
        inst.wait = None; // another station picked
    }
    // a click during our own transmission changes the message in the middle of it: that one counts as a call
    if inst.tries.as_ref().map(|t| t.key.as_str()) != Some(key.as_str()) {
        inst.tries = Some(Tries {
            key,
            n: u32::from(next.transmitting && prev_tx),
            ..Tries::default()
        });
    }
    let Some(mut t) = inst.tries.clone() else {
        return Vec::new();
    };
    if !calling || limit == 0 {
        return Vec::new();
    }
    if t.stopped {
        if !next.tx_enabled {
            t.off = true;
        } else if t.off {
            t.manual = true;
            t.off = false;
        }
    }
    if next.transmitting && !prev_tx {
        if t.stopped {
            if !t.manual
                && !called_since(inst, &dx, &band_of(next.dial_hz), t.tx_end.unwrap_or(0.0))
            {
                inst.tries = Some(t);
                inst.halt_sent = Some(now);
                inst.note(
                    now,
                    format!("WSJT-X started calling {dx} again with no answer: halted."),
                    Some(Level::Warn),
                );
                return vec![halt(false)];
            }
            (t.stopped, t.manual, t.off) = (false, false, false);
        }
        t.n += 1;
        inst.tries = Some(t);
        return Vec::new();
    }
    // An R-report is answered with RR73 or RRR, and a Reply to that sets WSJT-X's 73 without turning Enable Tx back
    // on: so Enable Tx stays on after it and WSJT-X sends 73 by itself
    let r_report = u32::from(is_r_report(tail));
    let mut out = Vec::new();
    if prev_tx && !next.transmitting && t.n >= limit + r_report && !t.stopped {
        (t.stopped, t.off, t.manual) = (true, false, false);
        t.tx_end = Some(now);
        if next.tx_enabled {
            inst.wait = Some(Wait {
                dx: dx.clone(),
                since: now,
                until: now + 2.0 * next.period_ms() + 3_000.0,
                last: msg,
                replied: false,
            });
            inst.halt_sent = Some(now);
            out.push(halt(true));
            let times = if t.n == 1 {
                "once".to_string()
            } else {
                format!("{} times", t.n)
            };
            inst.note(
                now,
                if is_final(tail) {
                    format!("Sent {tail} to {dx}: Enable Tx is off.")
                } else {
                    format!("Called {dx} {times}: Enable Tx is off until {dx} answers.")
                },
                None,
            );
        }
    }
    inst.tries = Some(t);
    out
}

/// Never answer a station that did not call: a report or later message goes only to one decoded calling us on this band
/// in the last 10 minutes (a plain report: or decoded at all).
pub fn watch_stale(inst: &mut Instance, next: &Status, now: f64) -> Vec<Act> {
    if !next.transmitting || inst.status.as_ref().is_some_and(|s| s.transmitting) {
        return Vec::new();
    }
    let w = words(&next.tx_message);
    let dx = bare(&next.dx_call);
    if dx.is_empty() || bare(&w[0]) != dx || w.len() < 3 {
        return Vec::new();
    }
    let last = w[w.len() - 1].as_str();
    let report = is_report(last);
    if !report && !(is_r_report(last) || is_final(last)) {
        return Vec::new(); // a first call ends in a grid (or nothing)
    }
    if inst
        .watch_since
        .is_none_or(|w| w == 0.0 || now - w < 120_000.0)
    {
        return Vec::new();
    }
    let band = band_of(next.dial_hz);
    if called_since(inst, &dx, &band, now - CALLED_MS) {
        return Vec::new();
    }
    if report
        && inst
            .seen
            .get(&format!("{dx}|{band}"))
            .copied()
            .unwrap_or(-1.0)
            >= now - CALLED_MS
    {
        return Vec::new();
    }
    let out = stop(inst, false, now);
    inst.note(
        now,
        format!(
            "WSJT-X started \"{}\" but {dx} has not called you on {}: stopped. A leftover DX call; pick a station or call CQ again.",
            jsutil::trim(&next.tx_message),
            band.to_lowercase()
        ),
        Some(Level::Warn),
    );
    out
}

/// The SWR warn and stop levels the page asks for, as they are stored.
pub fn swr_setting(warn: f64, stop: f64) -> Result<String, &'static str> {
    if !(1.2..=5.0).contains(&warn) || !(1.5..=10.0).contains(&stop) || stop <= warn {
        return Err("warn 1.2 to 5, stop 1.5 to 10, stop above warn");
    }
    Ok(format!(
        "{},{}",
        jsutil::number_to_string(warn),
        jsutil::number_to_string(stop)
    ))
}

/// A free text as it goes out: capitals, trimmed, 13 characters at most (cut short, "CQ N0CALL DM79" goes out with a
/// wrong grid).
pub fn free_text_check(text: &str) -> Result<String, String> {
    let text = jsutil::trim(&text.to_uppercase()).to_string();
    let len = jsutil::len16(&text);
    if len > 13 {
        return Err(format!(
            "Free text is 13 characters at most, and that is {len}."
        ));
    }
    if text.is_empty() {
        return Err("free text is empty".into());
    }
    Ok(text)
}
