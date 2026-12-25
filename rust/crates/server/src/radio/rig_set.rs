//! What a person asks of a radio: set frequency, mode and power (with the 60 m rules), select a memory channel, go
//! simplex, send CW (`setRig`, `tuneMemory`, `setSimplex`, `sendMorse` of `src/features/rigs/index.ts`).

use super::rig_client::{Keying, Link, RigErr};
use super::rig_lease::lk;
use super::rig_vfo::{Live, read_live, read_ptt, read_shift};
use super::rig_watch::{radio_on, watcher};
use super::{Fail, R, Target, acquire, bad, db, fresh_link, may_transmit, quiet, rig_lock, target};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::radio::{band_max_power, band_of_hz, civ_address, parse_address};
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
    pub sent: Option<Instant>,
}

impl Morse {
    /// Text may still be going out of the radio's keyer.
    pub fn recent(&self) -> bool {
        self.busy
            || self
                .sent
                .is_some_and(|t| t.elapsed() < Duration::from_secs(180))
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
    if !legal {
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

/// Stop sending CW. Waits for no lock, no queue and no job: a connection of its own, tried again when the link fails.
pub fn stop_morse(app: &AppState, id: i64) -> R<()> {
    app.radio
        .gate
        .with(|| lk(&app.radio.morse).entry(id).or_default().stops += 1);
    let c = fresh_link(app, id)?;
    let mut last = RigErr::link("not sent");
    for _ in 0..3 {
        match c.command("\\stop_morse") {
            Ok(_) => return Ok(()),
            Err(e) if e.said_no() => return Err(e.into()),
            Err(e) => last = e,
        }
    }
    // the last resort, and said so
    let _ = c.command("T 0");
    if let Some(h) = app.radio.hub() {
        h.note(
            "The radio did not confirm that CW sending stopped. Check the radio.",
            Some("bad"),
        );
    }
    Err(last.into())
}

/// Stop, on every address the rig is known by: the one used last at once, then the one in the log if it differs.
fn stop_now(app: &Arc<AppState>, id: i64) -> R<()> {
    let before = app.radio.cached(id);
    let first = before
        .as_ref()
        .filter(|t| t.rigctld().is_some())
        .map(|_| stop_morse(app, id));
    let t = computer_rig(app, id)?;
    match first {
        Some(r) if before.is_some_and(|b| b.rigctld() == t.rigctld()) => r,
        _ => stop_morse(app, id),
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
    may_transmit(app)?;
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
    let allowed = || !app.radio.stopping() && !stopped();
    lk(&app.radio.morse).entry(id).or_default().sent = Some(Instant::now());
    // should anything below fail or panic once the text is out, the sender is stopped
    struct Unsent<'a> {
        app: &'a AppState,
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
    let r = c.keyed(
        &format!("b {said}"),
        &Keying {
            gate: &app.radio.gate,
            seen,
            allowed: &allowed,
        },
    );
    let halted_meanwhile = app.radio.gate.seen() != seen || stopped() || app.radio.stopping();
    match r {
        Ok(_) => {
            guard.armed = false;
            if halted_meanwhile {
                stop_morse(app, id)?;
            }
            Ok(json!({ "sent": said }))
        }
        Err(e) => {
            // refused or never written: nothing is keyed
            guard.armed = !(e.said_no() || e.halted) || (halted_meanwhile && !e.halted);
            if e.halted {
                return Err(Fail::Refused(
                    "not sent: transmitting was stopped meanwhile".into(),
                ));
            }
            Err(e.into())
        }
    }
}
