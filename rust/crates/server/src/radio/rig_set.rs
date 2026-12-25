//! What a person asks of a radio: set frequency, mode and power (with the 60 m rules), select a memory channel, go
//! simplex, send CW (`setRig`, `tuneMemory`, `setSimplex`, `sendMorse` of `src/features/rigs/index.ts`).

use super::rig_client::{Keying, Link, RigClient, RigErr, send_unheard};
use super::rig_lease::lk;
use super::rig_tune_jobs::{class_of, set_class};
use super::rig_vfo::{Live, read_live, read_ptt, read_shift};
use super::rig_watch::{radio_on, watcher};
use super::{
    Fail, R, Target, acquire, bad, db, may_transmit, nap, quiet, real_ms, rig_lock, state_get,
    state_set, target, timeout,
};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::radio::unsupported;
use w1giv_core::radio::{band_max_power, band_of_hz, civ_address, class_allows, parse_address};
use w1giv_core::rigs::{Refusal, collapse_space, fit, memory, num, text};
use w1giv_core::rules60::{RULE_60, check60, is_60m, radio_watts, span_of, where60};

pub const FREQ_MIN: f64 = 100_000.0;
pub const FREQ_MAX: f64 = 10_000_000_000.0;
pub const PASSBAND_MAX: f64 = 20_000.0;
/// The receive filter for data modes.
pub const DATA_HZ: f64 = 3000.0;

/// A rig's morse sender.
#[derive(Default)]
pub struct Morse {
    pub busy: bool,
    /// Stops asked for: a text queued before one is never sent.
    pub stops: u64,
    /// Texts handed to the radio.
    pub sends: u64,
    /// Every rigctld that was sent CW and has not confirmed a stop since. Only a stop that succeeds takes one out.
    pub unstopped: Vec<(String, u32)>,
    /// An address a text is about to go to: already in the log's list.
    pub noting: Option<(String, u32)>,
    /// The last stop was not taken.
    pub refused: bool,
    /// Until when the radio's keyer is likely still sending.
    pub until: Option<Instant>,
    /// Per address: the same by the wall clock, ms, kept in the log with the list, and by the monotonic one while this
    /// process knows it. Long after it, a stop that is not taken is no longer news.
    pub ends: std::collections::HashMap<(String, u32), (i64, Option<Instant>)>,
}

/// The furthest ahead an estimate can lie: twice the longest text's.
const END_AHEAD_MS: i64 = 1_210_000;

/// An end from the log, not taken further ahead than any text could put it (a clock that was wrong).
fn capped(end: i64, now_ms: i64) -> i64 {
    end.min(now_ms.saturating_add(END_AHEAD_MS))
}

/// Past the estimate as this process knows it, and well past it by the wall clock.
fn is_old(end: i64, until: Option<Instant>, now_ms: i64, now: Instant, margin_ms: i64) -> bool {
    until.is_none_or(|u| now > u) && now_ms > end.saturating_add(margin_ms)
}

fn note_end(m: &mut Morse, at: &(String, u32), until: Instant, now: Instant) {
    let e = m.ends.entry(at.clone()).or_insert((0, None));
    let left = until.saturating_duration_since(now);
    e.0 = e.0.max(real_ms() + left.as_millis() as i64);
    e.1 = e.1.max(Some(until));
}

/// Well after the end of the last text to this address: one that died is not warned of for ever.
pub(crate) fn old_at(app: &AppState, m: &Morse, at: &(String, u32)) -> bool {
    let margin = super::env_ms(app, "W1GIV_CW_STALE_MS", 600_000.0, 100.0);
    let margin = margin.as_millis() as i64;
    m.ends
        .get(at)
        .is_some_and(|&(end, until)| is_old(end, until, real_ms(), Instant::now(), margin))
}

/// Halt takes the addresses whose CW is long over off the list: they are stopped once more ([`stop_stale`]), nothing
/// keyed or said.
pub(crate) fn take_old(app: &AppState, id: i64) -> Vec<(String, u32)> {
    let mut morse = lk(&app.radio.morse);
    let Some(m) = morse.get_mut(&id) else {
        return vec![];
    };
    let (stale, live): (Vec<_>, Vec<_>) = m
        .unstopped
        .clone()
        .into_iter()
        .partition(|a| old_at(app, m, a));
    m.unstopped = live;
    if m.unstopped.is_empty() {
        m.refused = false;
    }
    stale
}

pub(crate) fn stop_stale(app: &AppState, id: i64, stale: &[(String, u32)]) {
    let since = sends(app, id);
    for at in stale {
        let _ = stop_at(app, at, &|| sends(app, id) != since, &|| false);
    }
}

/// Halt with no thread to wait in: the stop written to every address, none waited for. Not confirmed, so still listed.
pub(crate) fn stop_unheard(app: &AppState, id: i64) {
    let at = {
        let mut morse = lk(&app.radio.morse);
        let Some(m) = morse.get_mut(&id) else {
            return;
        };
        (m.stops, m.refused) = (m.stops + 1, true);
        m.unstopped.clone()
    };
    for (host, port) in at {
        // the last-resort unkey, only where the stop got through: an address that takes nothing delays nobody twice
        if send_unheard(&host, port, "\\stop_morse")
            && !super::keying_on(app, id, &(host.clone(), port))
        {
            send_unheard(&host, port, "T 0");
        }
    }
}

/// The rigs that were sent CW and not stopped since: Halt and shutdown stop it on each.
pub fn unstopped(app: &AppState) -> Vec<i64> {
    lk(&app.radio.morse)
        .iter()
        .filter(|(_, m)| !m.unstopped.is_empty())
        .map(|(i, _)| *i)
        .collect()
}

/// The list of every rigctld sent CW and not stopped since, kept in the log (`cw.keyed`: [rig, host, port]) so that
/// Halt stops it after a restart too.
const KEYERS: &str = "cw.keyed";

/// Into memory, once. `loaded` is the lock around the list.
fn read_keyers(app: &AppState, loaded: &mut bool) -> R<()> {
    if *loaded {
        return Ok(());
    }
    let text = state_get(app, KEYERS)?.unwrap_or_default();
    // (rows written before the end was kept have three fields: their time starts now)
    let rows =
        jsutil::js_value(&text).and_then(|v| serde_json::from_value::<Vec<Vec<Value>>>(v).ok());
    let parsed = rows.and_then(|rows| {
        rows.iter()
            .map(|r| {
                Some((
                    r.first()?.as_i64()?,
                    r.get(1)?.as_str()?.to_string(),
                    u32::try_from(r.get(2)?.as_u64()?).ok()?,
                    r.get(3).and_then(Value::as_i64).unwrap_or_else(real_ms),
                ))
            })
            .collect::<Option<Vec<_>>>()
    });
    let list: Vec<(i64, String, u32, i64)> = match parsed {
        Some(list) => list,
        None if text.is_empty() => vec![],
        // which radios were sent CW is not known: every one on rigctld may have been (a stop too many harms nothing)
        None => {
            tracing::error!("{KEYERS} cannot be understood: Halt stops CW on every radio");
            every_rigctld(app)?
        }
    };
    let mut morse = lk(&app.radio.morse);
    for (rig, host, port, end) in list {
        let m = morse.entry(rig).or_default();
        let e = m.ends.entry((host.clone(), port)).or_insert((0, None));
        e.0 = e.0.max(capped(end, real_ms()));
        if !m.unstopped.contains(&(host.clone(), port)) {
            m.unstopped.push((host, port));
        }
    }
    *loaded = true;
    Ok(())
}

fn every_rigctld(app: &AppState) -> R<Vec<(i64, String, u32, i64)>> {
    let ids = db(app).and_then(|c| {
        let mut q = c.prepare("SELECT id FROM rigs_rigs")?;
        let ids = q.query_map([], |r| r.get::<_, i64>(0))?;
        Ok(ids.collect::<Result<Vec<_>, _>>()?)
    })?;
    let mut all = vec![];
    for id in ids {
        if let Some((host, port)) = target(app, id)?.and_then(|t| t.rigctld()) {
            all.push((id, host, port, real_ms()));
        }
    }
    Ok(all)
}

fn save_keyers(app: &AppState) -> R<()> {
    let mut loaded = lk(&app.radio.keyers);
    read_keyers(app, &mut loaded)?;
    let mut list: Vec<(i64, String, u32, i64)> = vec![];
    for (rig, m) in lk(&app.radio.morse).iter() {
        for a in m.unstopped.iter().chain(&m.noting) {
            let end = m.ends.get(a).map_or_else(real_ms, |e| e.0);
            let one = (*rig, a.0.clone(), a.1, end);
            if !list.contains(&one) {
                list.push(one);
            }
        }
    }
    list.sort();
    state_set(app, KEYERS, &json!(list).to_string())
}

/// Off the caller's thread: nothing that stops a transmission waits for the log.
pub(crate) fn save_keyers_later(app: &Arc<AppState>) {
    let app = app.clone();
    // no thread to be had: not saved. Saving here would have a Halt wait for the log.
    if let Err(e) = std::thread::Builder::new().spawn(move || {
        if let Err(e) = save_keyers(&app) {
            tracing::warn!("{KEYERS} was not saved: {}", e.message());
        }
    }) {
        tracing::warn!("{KEYERS} was not saved: {e}");
    }
}

/// At the start. A log that cannot be read is asked again until it can; Halt never waits for it.
pub(crate) fn load_keyers(app: &Arc<AppState>) {
    let load = |app: &AppState| {
        let mut loaded = lk(&app.radio.keyers);
        read_keyers(app, &mut loaded)
    };
    if load(app).is_ok() {
        return;
    }
    let app = app.clone();
    if let Err(e) = std::thread::Builder::new().spawn(move || {
        while !app.radio.stopping() && load(&app).is_err() {
            nap(Duration::from_millis(1000), || app.radio.stopping());
        }
    }) {
        tracing::warn!("{KEYERS} is not read again: {e}");
    }
}

pub fn gain(app: &AppState) -> f64 {
    app.settings
        .var("W1GIV_60M_GAIN_DBD")
        .map_or(0.0, jsutil::number)
}

fn refusal(r: Refusal) -> Fail {
    match r {
        Refusal::Bad(m) => Fail::Bad(m),
        Refusal::Forward => Fail::Bad("send it as a number or plain text".into()),
    }
}

/// The checks every command to a rig starts with.
fn computer_rig(app: &AppState, id: i64) -> R<Target> {
    let t = target(app, id)?.ok_or(Fail::Missing)?;
    if t.control != "rigctld" {
        return bad("this rig is not computer controlled");
    }
    if parse_address(&t.address).is_none() {
        return bad("set the rigctld address (the shack Pi) for this rig first");
    }
    Ok(t)
}

fn check_busy(app: &AppState, id: i64) -> R<()> {
    match app.radio.holder(id) {
        Some(h) => Err(Fail::Busy(h)),
        None => Ok(()),
    }
}

/// The radio says it receives, or nothing is changed.
fn must_receive(c: &dyn Link, live: &Live) -> R<()> {
    let ptt = live.ptt.clone().or_else(|| read_ptt(c));
    match ptt.as_deref() {
        None => bad(
            "could not tell whether the radio is transmitting, so nothing was changed: try again",
        ),
        Some("0") => Ok(()),
        Some(_) => Err(Fail::OnAir(
            "the radio is transmitting: wait until it stops, then change it".into(),
        )),
    }
}

fn watts(w: f64) -> String {
    format!("{} W", ns(jsutil::round(w * 10.0) / 10.0))
}

/// The 60 m verdict for a radio state about to be set: the power level to put (or keep), or a refusal.
fn plan60(
    f: f64,
    m: Option<&str>,
    max_power: Option<f64>,
    asked: Option<f64>,
    cur: Option<f64>,
    gain: f64,
) -> R<(Option<f64>, Option<String>)> {
    let Some(m) = m.filter(|m| !m.is_empty()) else {
        return bad(
            "could not read the radio's mode, so the 60 m rules cannot be checked: set the mode with the frequency",
        );
    };
    let Some(max) = max_power.filter(|x| *x != 0.0) else {
        return bad(
            "set this rig's max power first: on 60 m the power has to be checked against the limit",
        );
    };
    let Some(sp) = span_of(f, m) else {
        return bad(format!("{m} is not allowed on 60 m ({RULE_60})."));
    };
    if let Some(why) = check60(sp.0, sp.1, m, None, gain) {
        return bad(why);
    }
    // (the TypeScript fails with a 500 here: a dial in the range whose signal is wholly outside it)
    let Some(w) = where60(sp.0, sp.1, gain) else {
        return bad(format!(
            "that signal is outside the 60 m allocation ({RULE_60})."
        ));
    };
    let lim = w.max_w;
    let lim_level = ((lim / max) * 1000.0).floor() / 1000.0;
    if let Some(a) = asked {
        if a * max > lim + 0.05 {
            return bad(format!(
                "{} is over the 60 m limit of {} W from the radio here ({RULE_60}).",
                watts(a * max),
                ns(lim)
            ));
        }
        return Ok((Some(a), None));
    }
    // the raw level, not rounded watts: 9.4 W must not pass as "9 W"
    if cur.is_none_or(|c| c > lim_level + 0.0005) {
        return Ok((
            Some(lim_level),
            Some(format!("Power set to {} W: the 60 m limit here.", ns(lim))),
        ));
    }
    Ok((None, None))
}

fn is_fm(m: &str) -> bool {
    matches!(
        m,
        "FM" | "FMN" | "WFM" | "PKTFM" | "PKTFMN" | "C4FM" | "DSTAR"
    )
}

/// After a command failed halfway: if the radio now sits on 60 m where the rules do not allow, put it right.
fn rescue60(c: &dyn Link, max_power: Option<f64>, before: &Live, gain: f64) -> Option<String> {
    let unchecked = || {
        Some(
            "the radio could not be checked afterwards: look at it before transmitting".to_string(),
        )
    };
    let Ok(now) = read_live(c) else {
        return unchecked();
    };
    if !is_60m(now.freq) {
        return None;
    }
    let sp = now.mode.as_deref().and_then(|m| span_of(now.freq, m));
    let legal = match (sp, now.mode.as_deref()) {
        (Some(sp), Some(m)) => check60(sp.0, sp.1, m, None, gain).is_none(),
        _ => false,
    };
    let lim = if legal {
        match sp.and_then(|sp| where60(sp.0, sp.1, gain)) {
            Some(w) => w.max_w,
            None => return unchecked(),
        }
    } else {
        radio_watts(w1giv_core::rules60::SEGMENT_ERP_W, gain)
    };
    let mut did: Vec<String> = vec![];
    if let Some(max) = max_power.filter(|x| *x != 0.0)
        && now.level.is_none_or(|l| l * max > lim + 0.05)
    {
        let level = ((lim / max) * 1000.0).floor() / 1000.0;
        if c.command(&format!("L RFPOWER {}", jsutil::to_fixed(level, 3)))
            .is_err()
        {
            return unchecked();
        }
        did.push(format!("power put down to {} W", ns(lim)));
    }
    if !legal && now.ptt.as_deref() != Some("0") {
        did.push("the radio may be transmitting, so it was not retuned: check it".to_string());
    } else if !legal {
        if c.command(&format!("F {}", ns(before.freq))).is_err() {
            return unchecked();
        }
        if let Some(m) = &before.mode
            && c.command(&format!("M {m} 0")).is_err()
        {
            return unchecked();
        }
        did.push(format!(
            "radio put back on {} MHz",
            jsutil::to_fixed(before.freq / 1e6, 4)
        ));
    }
    (!did.is_empty()).then(|| did.join(", "))
}

/// `setRig`. `only_on`: the band the change was meant for.
pub fn set_rig(
    app: &Arc<AppState>,
    id: i64,
    b: &Map<String, Value>,
    only_on: Option<&str>,
) -> R<Value> {
    let t = computer_rig(app, id)?;
    let freq = match b.get("freq") {
        None => None,
        v => Some(memory::hz(v, "freq").map_err(refusal)?),
    };
    if let Some(f) = freq
        && !(FREQ_MIN..=FREQ_MAX).contains(&f)
    {
        return bad(format!(
            "frequency {} Hz is outside 100 kHz to 10 GHz",
            ns(f)
        ));
    }
    let mode = b.get("mode").map(|v| text(Some(v), 10).to_uppercase());
    let mut asked = None;
    if let Some(p) = b.get("power") {
        let w = num(Some(p)).map_err(refusal)?;
        let Some(max_hf) = t.max_power.filter(|m| *m != 0.0) else {
            return bad(
                "set this rig's max power first, so watts can be turned into its power level",
            );
        };
        // the level is a share of this band's maximum, not the HF figure
        let at = freq.or_else(|| watcher(app, id).state()["freq"].as_f64());
        let max = band_max_power(&t.model, Some(max_hf), at).unwrap_or(max_hf);
        match w {
            Some(w) if w >= 1.0 && w <= max => {
                asked = Some(jsutil::round((w / max) * 1000.0) / 1000.0)
            }
            _ => return bad(format!("power must be 1 to {} W on this band", ns(max))),
        }
    }
    if freq.is_none() && mode.is_none() && asked.is_none() {
        return bad("send freq, mode and/or power");
    }
    if let Some(m) = &mode
        && !(m.len() >= 2 && m.len() <= 8 && m.bytes().all(|c| c.is_ascii_uppercase()))
    {
        return bad(format!("not a hamlib mode: {m}"));
    }
    let pb = match b.get("passband") {
        None => {
            if matches!(mode.as_deref(), Some("PKTUSB" | "PKTLSB")) {
                DATA_HZ
            } else {
                0.0
            }
        }
        v => num(v).map_err(refusal)?.unwrap_or(0.0),
    };
    if !(pb.fract() == 0.0 && (0.0..=PASSBAND_MAX).contains(&pb)) {
        return bad(format!(
            "passband must be 0 to {} Hz (0 = the rig's default)",
            ns(PASSBAND_MAX)
        ));
    }
    check_busy(app, id)?;
    let w = watcher(app, id);
    if freq.is_some() || mode.is_some() {
        let s = w.state();
        // a nudge inside the same sub-band is fine mid-contact; anything more takes WSJT-X off transmit first
        let moved = match s.get("freq") {
            None => true,
            Some(cur) => freq.is_some_and(|f| cur.as_f64().is_some_and(|c| (f - c).abs() > 3000.0)),
        };
        if moved
            || mode
                .as_deref()
                .is_some_and(|m| s["mode"].as_str() != Some(m))
        {
            quiet(app, id)?;
        }
    }
    let gain = gain(app);
    let notice = {
        let lock = rig_lock(app, id);
        let _turn = lock.lock();
        // the lease for the length of the commands: a tune or a scan cannot start in the middle
        let _lease = acquire(app, id, "a manual tune")?;
        let c = w.link(app)?;
        let c: &dyn Link = &*c;
        let live = read_live(c)?;
        must_receive(c, &live)?;
        if let Some(band) = only_on
            && band_of_hz(live.freq) != Some(band)
        {
            return bad(
                "the band changed while the power waited for the transmission to end, so it was not set",
            );
        }
        let f = freq.unwrap_or(live.freq);
        let m = mode.clone().or_else(|| live.mode.clone());
        let (in60, was60) = (is_60m(f), is_60m(live.freq));
        let (mut level, mut notice) = (asked, None);
        if in60 {
            (level, notice) = plan60(f, m.as_deref(), t.max_power, asked, live.level, gain)?;
        }
        // Into 60 m the power comes down first, then the mode, then the dial; out of 60 m the dial and mode move first
        // and the power goes up last.
        let mut steps: Vec<String> = vec![];
        // a radio put on a memory channel goes back to its VFO first; a repeater shift never follows the dial into a
        // mode that is not FM
        let leave_mem = freq.is_some() && lk(&app.radio.in_memory).contains(&id);
        if leave_mem {
            steps.push("V VFO".into());
        }
        if m.as_deref().is_none_or(|m| !is_fm(m))
            && matches!(read_shift(c).as_deref(), Some("+" | "-"))
        {
            steps.push("\\set_rptr_shift None".into());
        }
        let pw = level
            .filter(|l| Some(*l) != live.level)
            .map(|l| format!("L RFPOWER {}", jsutil::to_fixed(l, 3)));
        let fq = freq.map(|f| format!("F {}", ns(f)));
        let md = mode.as_ref().map(|m| format!("M {m} {}", ns(pb)));
        let order = if in60 {
            [pw, md, fq]
        } else if was60 {
            [fq, md, pw]
        } else {
            [pw, fq, md]
        };
        steps.extend(order.into_iter().flatten());
        for s in &steps {
            if let Err(mut e) = c.command(s) {
                if let Some(fix) = rescue60(c, t.max_power, &live, gain) {
                    e.message = format!("{}; {fix}", e.message);
                }
                return Err(e.into());
            }
        }
        if leave_mem {
            lk(&app.radio.in_memory).remove(&id);
        }
        notice
    };
    w.refresh(app);
    let mut out = w.touch(app);
    if let (Some(n), Some(o)) = (notice, out.as_object_mut()) {
        o.insert("notice".into(), json!(n));
    }
    Ok(out)
}

/// `setRigWhenClear`: a change of power alone asked for during a transmission waits for it to end.
pub fn set_rig_when_clear(
    app: &Arc<AppState>,
    id: i64,
    b: &Map<String, Value>,
    wait: Duration,
    step: Duration,
) -> R<Value> {
    if !b.contains_key("power") {
        return set_rig(app, id, b, None);
    }
    let me = {
        let mut asks = lk(&app.radio.power_ask);
        let n = asks.entry(id).or_insert(0);
        *n += 1;
        *n
    };
    let power_set = || {
        if let Some(h) = app.radio.hub() {
            h.power_set(id);
        }
    };
    if b.contains_key("freq") || b.contains_key("mode") {
        let r = set_rig(app, id, b, None)?;
        power_set();
        return Ok(r);
    }
    let until = Instant::now() + wait;
    let mut band: Option<&'static str> = None;
    loop {
        match set_rig(app, id, b, band) {
            Ok(r) => {
                power_set();
                return Ok(r);
            }
            Err(Fail::OnAir(_)) if Instant::now() < until && !app.radio.stopping() => {}
            Err(e) => return Err(e),
        }
        let w = watcher(app, id);
        if band.is_none() {
            w.refresh(app);
            band = band_of_hz(w.state()["freq"].as_f64().unwrap_or(0.0));
        }
        loop {
            std::thread::sleep(step);
            if lk(&app.radio.power_ask).get(&id) != Some(&me) {
                return bad("a newer power setting replaced this one");
            }
            w.refresh(app);
            let s = w.state();
            if !(s["status"] == "online"
                && s["ptt"] == true
                && Instant::now() < until
                && !app.radio.stopping())
            {
                break;
            }
        }
    }
}

/// Repeater shift off, and the VFO again if W1GIV left the rig on a memory channel. Not while it transmits.
pub fn set_simplex(app: &Arc<AppState>, id: i64) -> R<()> {
    let lock = rig_lock(app, id);
    let _turn = lock.lock();
    let c = watcher(app, id).link(app)?;
    if read_ptt(&*c).as_deref() != Some("0") {
        return Err(Fail::OnAir("the radio is transmitting".into()));
    }
    if lk(&app.radio.in_memory).contains(&id) {
        c.command("V VFO")?;
        lk(&app.radio.in_memory).remove(&id);
    }
    c.command("\\set_rptr_shift None")?;
    Ok(())
}

/// Select one of the rig's memory channels (on a radio with banks the bank first, by CI-V).
pub fn tune_memory(app: &Arc<AppState>, id: i64, b: &Map<String, Value>) -> R<Value> {
    computer_rig(app, id)?;
    let row: Option<(String, Option<f64>, String, Option<f64>)> = {
        use rusqlite::OptionalExtension;
        db(app)?
            .query_row(
                "SELECT profile, channels, civ, hamlib_model FROM rigs_rigs WHERE id = ?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
    };
    let (profile, channels, civ_note, model) = row.ok_or(Fail::Missing)?;
    let Ok(p) = fit::stored_profile(&profile) else {
        return bad("this radio's stored profile cannot be read: save its profile again");
    };
    let ch = match b.get("channel") {
        Some(Value::String(s)) if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) => {
            fit::channel_from_label(&p, s)
        }
        Some(v) => Some(w1giv_core::rigs::js_number(v)),
        None => None,
    };
    let ch = match ch {
        Some(n)
            if n != 0.0
                && n.fract() == 0.0
                && n >= 1.0
                && !channels.is_some_and(|max| max != 0.0 && n > max) =>
        {
            n
        }
        _ => return bad("send the channel to select (its number or its label, like A23)"),
    };
    // a radio that numbers straight through is sent its plain number
    let bank = if p.json().get("bankInLabel") == Some(&Value::Bool(false)) {
        None
    } else {
        fit::bank_index(&p, ch)
    };
    let from = p
        .json()
        .get("numberFrom")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let number = match bank {
        None => ch - 1.0 + from,
        Some(_) => {
            let size = p
                .json()
                .get("bankSize")
                .and_then(Value::as_f64)
                .unwrap_or(f64::NAN);
            ((ch - 1.0) % size) + from
        }
    };
    let civ = civ_address(&civ_note);
    let icom = model.is_some_and(|m| (3000.0..4000.0).contains(&m));
    if bank.is_some() && !(icom && civ.is_some()) {
        return bad(if icom {
            "set the radio's CI-V address (like CI-V 0x88) on the rig first: the bank is selected by CI-V"
        } else {
            "selecting a bank is only known for Icom radios so far"
        });
    }
    check_busy(app, id)?;
    quiet(app, id)?;
    let w = watcher(app, id);
    {
        let lock = rig_lock(app, id);
        let _turn = lock.lock();
        let _lease = acquire(app, id, "a manual tune")?;
        let c = w.link(app)?;
        let c: &dyn Link = &*c;
        let live = read_live(c)?;
        must_receive(c, &live)?;
        if let Err(e) = c.command("V MEM") {
            if e.said_no() {
                return bad(format!(
                    "the radio did not take memory mode through rigctld ({}), so Tune cannot select a channel on it",
                    e.message
                ));
            }
            return Err(e.into());
        }
        lk(&app.radio.in_memory).insert(id);
        if let (Some(bank), Some(civ)) = (bank, civ) {
            let frame: [u8; 8] = [0xfe, 0xfe, civ, 0xe0, 0x08, 0xa0, bank as u8 + 1, 0xfd];
            let bytes: Vec<String> = frame.iter().map(|x| format!("x{x:02X}")).collect();
            let r = c.command(&format!(
                "\\send_raw {} {}",
                frame.len() + 6,
                bytes.join(";")
            ))?;
            let all = r
                .value("Send raw answer")
                .map_or_else(|| r.lines.join(" "), String::from);
            let words: Vec<&str> = all
                .split(w1giv_core::rigs::is_space)
                .filter(|x| !x.is_empty())
                .collect();
            let ans = words[words.len().saturating_sub(2)..]
                .join(" ")
                .to_uppercase();
            if ans != "FB FD" {
                let label = fit::channel_label(&p, ch);
                return bad(format!(
                    "the radio did not take bank {} (it answered {})",
                    label.trim_end_matches(|c: char| c.is_ascii_digit()),
                    if ans.is_empty() { "nothing" } else { &ans }
                ));
            }
        }
        c.command(&format!("\\set_mem {}", ns(number)))?;
    }
    w.refresh(app);
    let mut out = w.touch(app);
    if let Some(o) = out.as_object_mut() {
        o.insert(
            "notice".into(),
            json!(format!("On channel {}.", fit::channel_label(&p, ch))),
        );
    }
    Ok(out)
}

/// A stop that did not go through, and whether there is anything left to do for that radio.
struct NotStopped {
    error: RigErr,
    /// The radio has no such command and took the unkey: it is not asked again.
    nothing_more: bool,
}

/// The notice for a radio that did not take a stop.
pub(crate) fn not_stopped(why: &str) -> String {
    format!(
        "The radio did not take the stop for CW ({why}), and it may still be sending. Stop it at the radio."
    )
}

/// How long a radio's keyer is likely still sending a text of ours.
pub fn morse_left(app: &AppState) -> Duration {
    let now = Instant::now();
    lk(&app.radio.morse)
        .values()
        .filter_map(|m| m.until)
        .map(|u| u.saturating_duration_since(now))
        .max()
        .unwrap_or_default()
}

/// Marked before the text goes: a lost answer may still have started it. 3 s a character is a text of zeros at 10 words
/// a minute.
fn sent_morse(app: &AppState, id: i64, at: &(String, u32), chars: usize) {
    let mut m = lk(&app.radio.morse);
    let m = m.entry(id).or_default();
    m.sends += 1;
    if !m.unstopped.contains(at) {
        m.unstopped.push(at.clone());
    }
    // the estimates are long on purpose: they must not add up over a contest, nor get shorter
    let now = Instant::now();
    let until = estimate(m.until, now, chars);
    m.until = Some(until);
    note_end(m, at, until, now);
}

fn estimate(was: Option<Instant>, now: Instant, chars: usize) -> Instant {
    let long = Duration::from_millis(chars as u64 * 3000 + 5000);
    let was = was.unwrap_or(now);
    was.max((was.max(now) + long).min(now + 2 * long))
}

fn sends(app: &AppState, id: i64) -> u64 {
    lk(&app.radio.morse).get(&id).map_or(0, |m| m.sends)
}

/// One stop on one rigctld: `\\stop_morse` up to 3 times, 300 ms apart, each on a fresh connection, after a lost link or
/// any error that does not say this radio never can (then once). When none succeeded, `T 0` as the last resort, unless
/// `may_unkey` says something newer is on the air. No repeat once a newer text has gone out (`newer`): it would cut it.
fn stop_at(
    app: &AppState,
    (host, port): &(String, u32),
    newer: &dyn Fn() -> bool,
    may_unkey: &dyn Fn() -> bool,
) -> Result<(), NotStopped> {
    let fresh = || RigClient::new(host, *port, timeout(app));
    let mut last = RigErr::link("not sent");
    let mut never = false;
    for n in 0..3 {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(300));
            if newer() {
                break;
            }
        }
        match fresh().command("\\stop_morse") {
            Ok(_) => return Ok(()),
            Err(e) => {
                never = e.code.is_some_and(unsupported);
                last = e;
                if never {
                    break;
                }
            }
        }
    }
    let off = may_unkey() && fresh().command("T 0").is_ok();
    Err(NotStopped {
        error: last,
        nothing_more: never && off,
    })
}

/// No unkey while a job that keys (and unkeys) a radio itself has this one (by rig or by address), nor after a text
/// sent since `since`.
fn unkey_for_cw(
    app: &AppState,
    id: i64,
    at: &(String, u32),
    since: u64,
    may: &dyn Fn() -> bool,
) -> bool {
    may() && sends(app, id) == since && !super::keying_on(app, id, at)
}

/// Stop sending CW, on every rigctld that was sent some and on the one the rig is reached at now, all at once: a dead
/// address delays no other. Waits for no lock, no queue and no job, and needs the log only when no address is known.
pub fn stop_morse(app: &Arc<AppState>, id: i64) -> R<()> {
    stop_morse_if(app, id, &|| true)
}

/// [`stop_morse`], with what else must hold for the last-resort unkey.
pub(crate) fn stop_morse_if(
    app: &Arc<AppState>,
    id: i64,
    may_unkey: &(dyn Fn() -> bool + Sync),
) -> R<()> {
    app.radio
        .gate
        .with(|| lk(&app.radio.morse).entry(id).or_default().stops += 1);
    let (sent_to, since) = lk(&app.radio.morse)
        .get(&id)
        .map_or_else(|| (vec![], 0), |m| (m.unstopped.clone(), m.sends));
    let mut at = sent_to.clone();
    let now = match app.radio.cached(id) {
        Some(t) => t.rigctld(),
        None if at.is_empty() => target(app, id)?.ok_or(Fail::Missing)?.rigctld(),
        None => None,
    };
    if let Some(n) = now
        && !at.contains(&n)
    {
        at.push(n);
    }
    if at.is_empty() {
        return Err(RigErr::link("no rigctld address set for this rig").into());
    }
    // (not when another text went out meanwhile)
    let forget = |a: &(String, u32)| {
        if let Some(m) = lk(&app.radio.morse).get_mut(&id)
            && m.sends == since
        {
            m.unstopped.retain(|x| x != a);
            if m.unstopped.is_empty() {
                (m.until, m.refused) = (None, false);
            }
        }
    };
    let failed = std::sync::Mutex::new(None);
    let one = |a: &(String, u32)| {
        let newer = || sends(app, id) != since;
        let may = || unkey_for_cw(app, id, a, since, may_unkey);
        match stop_at(app, a, &newer, &may) {
            Ok(()) => forget(a),
            Err(e) => {
                if e.nothing_more {
                    forget(a);
                }
                // an address that was never sent anything matters only when it is the only one
                if sent_to.is_empty() || sent_to.contains(a) {
                    *lk(&failed) = Some(e.error);
                }
            }
        }
    };
    std::thread::scope(|s| {
        for a in &at {
            let one = &one;
            // no thread to be had: stopped here, the others after it
            if std::thread::Builder::new()
                .spawn_scoped(s, move || one(a))
                .is_err()
            {
                one(a);
            }
        }
    });
    let failed = failed.into_inner().unwrap_or_else(|e| e.into_inner());
    save_keyers_later(app);
    if let Some(m) = lk(&app.radio.morse).get_mut(&id) {
        m.refused = failed.is_some() && !m.unstopped.is_empty();
    }
    failed.map_or(Ok(()), |e| Err(e.into()))
}

/// The page's Stop: on every address the rig is known by. The ones already known at once, without the log; the one in
/// the log, when it differs, as soon as the log gives it.
fn stop_now(app: &Arc<AppState>, id: i64) -> R<()> {
    let cached = app.radio.cached(id).and_then(|t| t.rigctld());
    if cached.is_none() && !unstopped(app).contains(&id) {
        computer_rig(app, id)?;
    }
    let cached = app.radio.cached(id).and_then(|t| t.rigctld());
    let since = sends(app, id);
    let mut known = lk(&app.radio.morse)
        .get(&id)
        .map_or_else(Vec::new, |m| m.unstopped.clone());
    known.extend(cached);
    let a = app.clone();
    let in_log = move || {
        let now = computer_rig(&a, id)
            .ok()
            .and_then(|t| t.rigctld())
            .filter(|n| !known.contains(n))?;
        let newer = || sends(&a, id) != since;
        let may = || unkey_for_cw(&a, id, &now, since, &|| true);
        Some(stop_at(&a, &now, &newer, &may).map_err(|e| e.error))
    };
    let other = Arc::new(Mutex::new(Some(in_log)));
    let theirs = other.clone();
    let spawned = std::thread::Builder::new().spawn(move || lk(&theirs).take().and_then(|f| f()));
    let stopped = stop_morse(app, id);
    let in_log = match spawned {
        Ok(t) => t.join().ok().flatten(),
        Err(_) => lk(&other).take().and_then(|f| f()),
    };
    match stopped {
        Ok(()) => Ok(()),
        Err(e) => match in_log {
            Some(Ok(())) => Ok(()),
            _ => Err(e),
        },
    }
}

/// `sendMorse`. `seen` is the halt count when the request came in.
pub fn send_morse(app: &Arc<AppState>, id: i64, b: &Map<String, Value>, seen: u64) -> R<Value> {
    // Stopping a transmission is always allowed, whoever holds the rig
    if b.get("stop") == Some(&Value::Bool(true)) {
        stop_now(app, id)?;
        return Ok(json!({ "stopped": true }));
    }
    let t = computer_rig(app, id)?;
    // (the TypeScript's order: the warning, then the class that is set, then a server that is stopping; what the FCC
    // data says is asked once the radio has answered)
    if super::acknowledged(app) {
        set_class(app)?;
    }
    may_transmit(app)?;
    let upper = text(b.get("text"), 200).to_uppercase();
    let collapsed = collapse_space(&upper);
    let said = jsutil::trim(&collapsed).to_string();
    if said.is_empty() {
        return bad("send text");
    }
    if !said
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || "/?.,= ".contains(c))
    {
        return bad("CW text may only hold letters, digits, spaces and / ? . , =");
    }
    radio_on(app, id)?;
    if let Some(why) = super::held(app) {
        return bad(format!("transmitting is held: {why}"));
    }
    check_busy(app, id)?;
    let stops = {
        let mut m = lk(&app.radio.morse);
        let m = m.entry(id).or_default();
        if m.busy {
            return Err(Fail::Busy("another morse send".into()));
        }
        m.busy = true;
        m.stops
    };
    struct Free<'a>(&'a AppState, i64);
    impl Drop for Free<'_> {
        fn drop(&mut self) {
            if let Some(m) = lk(&self.0.radio.morse).get_mut(&self.1) {
                m.busy = false;
            }
        }
    }
    let _free = Free(app, id);
    // again, with the sender marked busy: what began to hold meanwhile looks for that, so one of the two sees the other
    if let Some(why) = super::held(app) {
        return bad(format!("transmitting is held: {why}"));
    }
    let lock = rig_lock(app, id);
    let _turn = lock.lock();
    check_busy(app, id)?;
    // Key only inside an amateur band, and only in CW
    let c = watcher(app, id).link(app)?;
    let live = read_live(&*c)?;
    let f = live.freq;
    if band_of_hz(f).is_none() {
        return bad(format!(
            "the rig is on {} MHz, outside the amateur bands: tune into a band before sending CW",
            jsutil::to_fixed(f / 1e6, 4)
        ));
    }
    let mode = live.mode.clone().unwrap_or_default();
    if mode != "CW" && mode != "CWR" {
        let shown = if mode.is_empty() {
            "an unknown mode"
        } else {
            &mode
        };
        return bad(format!(
            "the rig is in {shown}, not CW: switch it to CW before sending"
        ));
    }
    let class = class_of(app)?;
    // CW keys at most 150 Hz each side of the dial
    let band = band_of_hz(f);
    if [f - 150.0, f + 150.0]
        .iter()
        .any(|x| band_of_hz(*x) != band)
    {
        return bad(format!(
            "{} MHz is too close to the edge of the band for CW",
            jsutil::to_fixed(f / 1e6, 4)
        ));
    }
    if let Some(class) = &class
        && !class_allows(Some(class), f, 150.0)
    {
        return bad(format!(
            "{} MHz is outside a {class} license's part of the band (47 CFR 97.301)",
            jsutil::to_fixed(f / 1e6, 4)
        ));
    }
    if is_60m(f) {
        let (Some(max), Some(level)) = (t.max_power.filter(|x| *x != 0.0), live.level) else {
            return bad(
                "on 60 m the power has to be checked, and it could not be read: set this rig's max power, or send from the radio",
            );
        };
        let w = jsutil::round(level * max * 10.0) / 10.0;
        if let Some(why) = check60(f - 150.0, f + 150.0, &mode, Some(w), gain(app)) {
            return bad(why);
        }
    }
    let stopped = || {
        lk(&app.radio.morse)
            .get(&id)
            .is_some_and(|m| m.stops != stops)
    };
    // Counted just before it is written (a lost answer may still have started it): from then on only a stop forgets it
    let here = (c.host.clone(), c.port);
    let wrote = std::cell::Cell::new(false);
    let allowed = || {
        if app.radio.stopping() || stopped() {
            return false;
        }
        wrote.set(true);
        sent_morse(app, id, &here, said.len());
        true
    };
    // should anything below fail or panic once the text is out, the sender is stopped
    struct Unsent<'a> {
        app: &'a Arc<AppState>,
        rig: i64,
        armed: bool,
    }
    impl Drop for Unsent<'_> {
        fn drop(&mut self) {
            if self.armed {
                let _ = stop_morse(self.app, self.rig);
            }
        }
    }
    let mut guard = Unsent {
        app,
        rig: id,
        armed: true,
    };
    // in the log before it goes: a server that dies now still stops it at the next Halt
    let noting = |a: Option<(String, u32)>| {
        lk(&app.radio.morse).entry(id).or_default().noting = a;
    };
    noting(Some(here.clone()));
    {
        // (the end goes into the log with the address, before anything is sent)
        let now = Instant::now();
        let mut m = lk(&app.radio.morse);
        let m = m.entry(id).or_default();
        let until = estimate(m.until, now, said.len());
        note_end(m, &here, until, now);
    }
    if let Err(e) = save_keyers(app) {
        noting(None);
        guard.armed = false;
        tracing::warn!("{KEYERS} was not saved: {}", e.message());
        return Err(Fail::Refused("the log could not be written, so nothing was sent (a radio that is sent CW has to be remembered first): try again".into()));
    }
    let r = c.keyed(
        &format!("b {said}"),
        &Keying {
            gate: &app.radio.gate,
            seen,
            allowed: &allowed,
        },
    );
    noting(None);
    if !wrote.get() {
        save_keyers_later(app);
    }
    // stopped while it was on its way: the stop may have reached the radio first
    if wrote.get() && (app.radio.gate.seen() != seen || stopped() || app.radio.stopping()) {
        guard.armed = false;
        sent_morse(app, id, &here, said.len());
        if let Err(e) = stop_morse(app, id) {
            return Err(RigErr::link(format!(
                "CW was stopped, but the radio did not take the stop ({}), and it may still be sending. Stop it at the radio.",
                e.message()
            ))
            .into());
        }
    } else {
        // refused or never written: nothing is keyed
        guard.armed = r.as_ref().is_err_and(|e| !(e.said_no() || e.halted));
    }
    match r {
        Ok(_) => Ok(json!({ "sent": said })),
        Err(e) if e.halted => Err(Fail::Refused("not sent: CW was stopped meanwhile".into())),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod end_tests {
    use super::*;

    #[test]
    fn a_text_this_process_knows_to_be_going_out_is_never_old_whatever_the_clock_says() {
        let now = Instant::now();
        let ahead = Some(now + Duration::from_secs(60));
        assert!(!is_old(1_000, ahead, 9_000_000, now, 100));
        let later = now + Duration::from_secs(1);
        assert!(is_old(1_000, Some(now), 9_000_000, later, 100));
        assert!(is_old(1_000, None, 1_101, now, 100));
        assert!(!is_old(1_000, None, 1_100, now, 100));
    }

    #[test]
    fn an_end_too_far_ahead_is_capped() {
        assert_eq!(capped(10_000_000_000, 5_000), 5_000 + END_AHEAD_MS);
        assert_eq!(capped(6_000, 5_000), 6_000);
        let now = Instant::now();
        let long = estimate(None, now, 200).saturating_duration_since(now);
        assert!(long.as_millis() as i64 <= END_AHEAD_MS);
    }
}
