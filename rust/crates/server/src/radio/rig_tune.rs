//! The tune carrier and the radio's TUNE button (`runTune` and `pressTuner` of `src/features/tune.ts`).
//!
//! Where this differs from the TypeScript, each time towards receive: a carrier the radio does not confirm off after a
//! job ended by a panic is handed to the rescue, and a `T` command that got no answer makes "receiving" harder to
//! believe (`rig_vfo`).

use super::rig_client::{Keying, Link, RigErr};
use super::rig_lease::Gate;
use super::rig_vfo::{
    Live, Snap, level, read_live, read_ptt, restore, says_receiving, snapshot, unkey_confirmed,
};
use super::rig_watch::num_line;
use super::{R, bad, nap};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns, to_fixed};
use w1giv_core::radio::{band_of_hz, carrier_mode, class_allows};
use w1giv_core::rules60::{RULE_60, check60, is_60m, span_of};

#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub freq: f64,
    pub swr: Option<f64>,
    pub fwd: Option<f64>,
    pub alc: Option<f64>,
}

impl Point {
    pub fn json(&self) -> Value {
        json!({ "freq": self.freq, "swr": self.swr, "fwd": self.fwd, "alc": self.alc })
    }
}

pub struct TuneAsk<'a> {
    pub freqs: Option<Vec<f64>>,
    pub mode: &'a str,
    pub level: f64,
    pub seconds: f64,
    pub watts: f64,
    pub class: Option<&'a str>,
    pub gain: f64,
}

/// What can stop a carrier job from outside.
pub struct Ctl<'a> {
    pub gate: &'a Gate,
    pub seen: u64,
    pub stopped: &'a AtomicBool,
}

impl Ctl<'_> {
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.gate.seen() != self.seen
    }

    fn keyed(&self, c: &dyn Link, cmd: &str) -> Result<(), RigErr> {
        let allowed = || !self.stopped.load(Ordering::SeqCst);
        c.keyed(
            cmd,
            &Keying {
                gate: self.gate,
                seen: self.seen,
                allowed: &allowed,
            },
        )
        .map(drop)
    }
}

#[derive(Debug, Default)]
pub struct Tuned {
    pub points: Vec<Point>,
    pub warnings: Vec<String>,
    /// The radio has not confirmed that it is receiving again.
    pub stuck: bool,
    /// The key command had no answer: it may still be carried out.
    pub late: bool,
    /// Set by the unkey of a job that ended by a panic, when that was not confirmed.
    lost: Arc<AtomicBool>,
}

impl Tuned {
    /// The radio may still be transmitting.
    pub fn stuck(&self) -> bool {
        self.stuck || self.lost.load(Ordering::SeqCst)
    }
}

/// The carrier comes off if the job ends in any way that skipped its own unkey.
struct Armed<'a> {
    c: &'a dyn Link,
    on: bool,
    lost: Arc<AtomicBool>,
}

impl Drop for Armed<'_> {
    fn drop(&mut self) {
        if self.on && !unkey_confirmed(self.c) {
            self.lost.store(true, Ordering::SeqCst);
            tracing::error!("a tune carrier may still be on: check the radio");
        }
    }
}

fn mhz(f: f64, n: usize) -> String {
    to_fixed(f / 1e6, n)
}

/// Key at each frequency for `seconds` (the first 0.8 s is skipped while the power settles), reading the meters every
/// 300 ms; each point keeps its median SWR and forward power. `out.stuck` is set even when this returns Err.
pub fn run_tune(c: &dyn Link, o: &TuneAsk<'_>, ctl: &Ctl<'_>, out: &mut Tuned) -> R<()> {
    let Some(ptt) = read_ptt(c) else {
        return bad(
            "could not tell whether the radio is transmitting, so nothing was keyed: try again",
        );
    };
    if ptt != "0" {
        return bad("the radio is transmitting now; stop it first");
    }
    let snap = snapshot(c, Snap::default())?;
    let lvl = level(c, "l RFPOWER");
    let all = o.freqs.clone().unwrap_or_else(|| vec![snap.a.freq]);
    let targets: Vec<f64> = all
        .iter()
        .copied()
        .filter(|f| class_allows(o.class, *f, 500.0))
        .collect();
    let class = o.class.unwrap_or("");
    let Some(_) = targets.first() else {
        return bad(format!(
            "{} MHz is outside a {class} license's part of the band (47 CFR 97.301)",
            mhz(all[0], 4)
        ));
    };
    if targets.len() < all.len() {
        out.warnings.push(format!(
            "Left out {} of {} points: outside a {class} license's part of the band.",
            all.len() - targets.len(),
            all.len()
        ));
    }
    // judged on the frequency the radio is really on, before anything changes
    for &f in &targets {
        if band_of_hz(f).is_none() {
            return bad(format!("{} MHz is outside the amateur bands", mhz(f, 4)));
        }
        if !is_60m(f) {
            continue;
        }
        let why = match span_of(f, o.mode) {
            Some(sp) => check60(sp.0, sp.1, o.mode, Some(o.watts), o.gain),
            None => Some(format!("{} is not allowed on 60m ({RULE_60}).", o.mode)),
        };
        if let Some(why) = why {
            return bad(why);
        }
    }
    let mut ever = false;
    let mut armed = Armed {
        c,
        on: false,
        lost: out.lost.clone(),
    };
    let swept = (|| -> R<()> {
        let mut set = "";
        if ctl.stopped() {
            return bad(HALTED);
        }
        c.command(&format!("L RFPOWER {}", to_fixed(o.level, 3)))?;
        for &f in &targets {
            if ctl.stopped() && !ever {
                return bad(HALTED);
            }
            if ctl.stopped() || out.stuck {
                break;
            }
            c.command(&format!("F {}", ns(f)))?;
            let m = carrier_mode(f, o.mode);
            if m != o.mode && !out.warnings.iter().any(|w| w.contains("phone segment")) {
                out.warnings.push(format!("{} is legal only in the phone segments, so a plain carrier (RTTY) was used outside them.", o.mode));
            }
            if m != set {
                c.command(&format!("M {m} 0"))?;
                set = match m {
                    "FM" => "FM",
                    "AM" => "AM",
                    _ => "RTTY",
                };
            }
            if ctl.stopped() {
                if !ever {
                    return bad(HALTED);
                }
                break;
            }
            // armed BEFORE the key command: a timed-out reply may still have keyed the radio
            armed.on = true;
            match ctl.keyed(c, "T 1") {
                Ok(()) => ever = true,
                // a sweep stopped between two points keeps what it measured
                Err(e) if e.halted && ever => break,
                Err(e) if e.halted => return bad(HALTED),
                Err(e) => {
                    ever = true;
                    out.late = e.code.is_none();
                    return Err(e.into());
                }
            }
            nap(Duration::from_millis(800), || ctl.stopped());
            let (mut swrs, mut fwds, mut alcs) = (vec![], vec![], vec![]);
            let mut high: Option<f64> = None;
            let end = Instant::now()
                + Duration::from_millis((o.seconds * 1000.0 - 800.0).max(400.0) as u64);
            loop {
                let num = |cmd: &str| {
                    c.command(cmd)
                        .ok()
                        .map(|r| num_line(&r, 0))
                        .filter(|v| v.is_finite())
                };
                let (s, w, a) = (num("l SWR"), num("l RFPOWER_METER_WATTS"), num("l ALC"));
                // SWR means nothing without RF going out
                if let Some(s) = s.filter(|s| *s >= 1.0 && w.is_none_or(|w| w >= 1.0)) {
                    swrs.push(s);
                }
                if let (Some(s), Some(w)) = (s, w)
                    && s >= 3.0
                    && w > 0.1
                {
                    high = Some(high.unwrap_or(0.0).max(s));
                }
                fwds.extend(w);
                alcs.extend(a);
                // a bad match: unkey now rather than hold the carrier into it
                if s.is_some_and(|s| s >= 3.0) && w.is_some_and(|w| w >= 1.0) {
                    break;
                }
                nap(Duration::from_millis(300), || ctl.stopped());
                if Instant::now() >= end || ctl.stopped() {
                    break;
                }
            }
            // read back before the next point: never retune on a carrier that is still on
            if unkey_confirmed(c) {
                armed.on = false;
            } else {
                out.stuck = true;
                out.warnings.push("could not unkey: check the radio".into());
            }
            let med = |mut xs: Vec<f64>| {
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                xs.get(xs.len() >> 1).copied()
            };
            let fwd = med(fwds);
            let no_rf = fwd.is_some_and(|w| w < 1.0);
            let alc = med(alcs);
            let r2 = |v: f64| jsutil::round(v * 100.0) / 100.0;
            let r1 = |v: f64| jsutil::round(v * 10.0) / 10.0;
            // a bad match makes the radio fold its power back below 1 W: an SWR problem, not a silent mode
            if let (true, Some(high), Some(w)) = (no_rf, high, fwd.filter(|w| *w > 0.1)) {
                out.warnings.push(format!(
                    "The radio cut its power to {} W, which it does into a bad match: SWR reads about {} at {} MHz.",
                    to_fixed(w, 1),
                    to_fixed(high, 1),
                    mhz(f, 3)
                ));
                out.points.push(Point {
                    freq: f,
                    swr: Some(r2(high)),
                    fwd: Some(r1(w)),
                    alc,
                });
                break;
            }
            let swr = if no_rf { None } else { med(swrs) };
            out.points.push(Point {
                freq: f,
                swr: swr.map(r2),
                fwd: fwd.map(r1),
                alc,
            });
            if out.stuck {
                break; // never retune or key again on a carrier that may still be on
            }
            if no_rf && !out.warnings.iter().any(|w| w.starts_with("No RF")) {
                out.warnings.push(format!(
                    "No RF out in {set}: no SWR reading. Try another tune mode."
                ));
            }
            if let Some(s) = swr.filter(|s| *s >= 3.0) {
                out.warnings.push(format!(
                    "SWR {} at {} MHz: stopped the tune there.",
                    to_fixed(s, 1),
                    mhz(f, 3)
                ));
                break;
            }
        }
        Ok(())
    })();
    // always, whatever happened
    let rx = if ever {
        unkey_confirmed(c)
    } else {
        let _ = c.command("T 0");
        says_receiving(c)
    };
    armed.on = false;
    if rx {
        out.stuck = false;
    } else if ever {
        if !out.stuck {
            out.warnings.push("could not unkey: check the radio".into());
        }
        out.stuck = true;
    }
    // never retune or raise the power on a carrier that may still be on
    if !rx {
        out.warnings.push("the radio may still be transmitting, so its frequency, mode and power were left as they are: check the radio".into());
    } else {
        out.warnings.extend(restore(c, &snap, false).warnings);
        if let Some(l) = lvl
            && c.command(&format!("L RFPOWER {}", to_fixed(l, 3))).is_err()
        {
            out.warnings.push("power could not be put back".into());
        }
    }
    swept
}

#[derive(Debug)]
pub struct Pressed {
    pub swr: Option<f64>,
    pub fwd: Option<f64>,
    pub keyed: bool,
    pub warnings: Vec<String>,
    pub stuck: bool,
}

/// Everything that keeps the TUNE button from being pressed.
fn tuner_allowed(live: &Live, class: Option<&str>) -> R<()> {
    let f = mhz(live.freq, 4);
    if band_of_hz(live.freq).is_none() {
        return bad(format!("{f} MHz is outside the amateur bands"));
    }
    if !class_allows(class, live.freq, 500.0) {
        return bad(format!(
            "{f} MHz is outside a {} license's part of the band (47 CFR 97.301)",
            class.unwrap_or("")
        ));
    }
    if is_60m(live.freq) {
        return bad(format!(
            "the tuner's carrier would sit on the dial, not a channel centre ({RULE_60}): tune on 60m with the carrier above instead"
        ));
    }
    match live.ptt.as_deref() {
        None => {
            bad("could not tell whether the radio is transmitting, so nothing was keyed: try again")
        }
        Some("0") => Ok(()),
        Some(_) => bad("the radio is transmitting now; stop it first"),
    }
}

/// Unkey, and switch the tuner off with it unless it never started. True when the radio says it receives.
fn tuner_off(c: &dyn Link, tuner: bool) -> bool {
    let _ = c.command("T 0"); // first: it must not wait for the tuner's answer
    if tuner {
        let _ = c.command("U TUNER 0");
    }
    unkey_confirmed(c)
}

/// Hamlib's answers for a command the radio never carried out: invalid, not implemented, rejected, not available.
pub(crate) fn never_ran(e: &RigErr) -> bool {
    matches!(e.code, Some(-1 | -4 | -9 | -11))
}

struct Pressing<'a> {
    c: &'a dyn Link,
    /// Set when the radio does not confirm that it receives.
    stuck: &'a std::cell::Cell<bool>,
    on: bool,
    /// The tuner may have started, so it is switched off as well.
    started: bool,
}

impl Drop for Pressing<'_> {
    fn drop(&mut self) {
        if self.on && !tuner_off(self.c, self.started) {
            self.stuck.set(true);
            tracing::error!("the tuner may still be transmitting: check the radio");
        }
    }
}

const HALTED: &str = "transmitting was stopped before the radio keyed";

pub const SWITCHED_OFF: &str =
    "the tuner was switched off: press TUNE once the radio is well again";
const STILL: &str = "the radio may still be transmitting: switch it off";

/// Turn the tuner on, start a tune, and follow PTT, SWR and power until the radio stops transmitting (`limit`, 20 s).
/// `stuck` is set, on an error too, when the radio does not confirm that it receives.
pub fn press_tuner(
    c: &dyn Link,
    class: Option<&str>,
    band: Option<&str>,
    ctl: &Ctl<'_>,
    limit: Duration,
    stuck: &std::cell::Cell<bool>,
    late: &std::cell::Cell<bool>,
) -> R<Pressed> {
    let live = read_live(c)?;
    // WSJT-X (or whoever sent as it) said this band: the radio's own dial decides
    if let Some(b) = band
        && !band_of_hz(live.freq).is_some_and(|x| x.eq_ignore_ascii_case(b))
    {
        return bad(format!(
            "the radio is on {} MHz, not on {}",
            mhz(live.freq, 4),
            b.to_lowercase()
        ));
    }
    tuner_allowed(&live, class)?;
    let mut out = Pressed {
        swr: None,
        fwd: None,
        keyed: false,
        warnings: vec![],
        stuck: false,
    };
    // some radios have no on/off: the TUNE press still works
    let _ = ctl.keyed(c, "U TUNER 1");
    let mut guard = Pressing {
        c,
        stuck,
        on: true,
        started: true,
    };
    if let Err(e) = ctl.keyed(c, "G TUNE") {
        if e.halted {
            guard.on = false;
            return bad(HALTED);
        }
        // no answer, or an error from the radio's side: it may have keyed all the same, so the guard takes it off
        // (refused outright: the radio did nothing, and its tuner stays as it is)
        guard.started = !never_ran(&e);
        late.set(e.code.is_none());
        return Err(e.into());
    }
    // one lost answer is no reason to stop a tune: three in a row are
    let (mut lost, mut last) = (0, None);
    // by the clock: slow answers must not stretch it
    let end = Instant::now() + limit;
    for i in 0.. {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        nap(Duration::from_millis(300).min(left), || ctl.stopped());
        if ctl.stopped() {
            break;
        }
        last = read_ptt(c);
        if last.is_none() {
            lost += 1;
            if lost >= 3 {
                break;
            }
            continue;
        }
        lost = 0;
        match last.as_deref() {
            Some(p) if p != "0" => {
                out.keyed = true;
                let num = |cmd: &str| {
                    c.command(cmd)
                        .ok()
                        .map(|r| num_line(&r, 0))
                        .filter(|v| v.is_finite())
                };
                let (s, w) = (num("l SWR"), num("l RFPOWER_METER_WATTS"));
                if let Some(w) = w {
                    out.fwd = Some(out.fwd.unwrap_or(0.0).max(w));
                }
                if let Some(s) = s.filter(|s| *s >= 1.0 && w.is_none_or(|w| w >= 1.0)) {
                    out.swr = Some(s);
                }
            }
            _ if out.keyed || i >= 10 => break,
            _ => {}
        }
    }
    let off = |out: &mut Pressed, why: Option<&str>| {
        out.warnings.extend(why.map(String::from));
        out.warnings.push(SWITCHED_OFF.into());
        out.stuck = !tuner_off(c, true);
    };
    if ctl.stopped() {
        off(&mut out, Some("the tune was stopped"));
    } else if last.is_none() {
        off(
            &mut out,
            Some("PTT could not be read during the tune: check the radio"),
        );
    } else if last.as_deref() != Some("0") {
        off(&mut out, None); // still going after 20 s
    } else if !out.keyed {
        out.warnings.push(
            "the radio did not transmit: check that a tuner is connected and switched on".into(),
        );
    }
    if out.stuck {
        stuck.set(true);
        out.warnings.push(STILL.into());
    }
    guard.on = false;
    let r = |v: f64, k: f64| jsutil::round(v * k) / k;
    out.swr = out.swr.map(|v| r(v, 100.0));
    out.fwd = out.fwd.map(|v| r(v, 10.0));
    Ok(out)
}
