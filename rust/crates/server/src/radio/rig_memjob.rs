//! Writing a radio's channel plan into its memories over rigctld, or reading them back (`src/features/radio-memories.ts`).
//! It reads and switches the VFO only on a receiving radio: a PTT that cannot be read is not taken as receiving,
//! unless the radio says it has no such reading at all.

use super::rig_client::{Link, RigErr};
use super::rig_lease::{Lease, lk};
use super::rig_vfo::{Restored, Snap, believed, read_ptt, restore, snapshot, wait_receiving};
use super::{Fail, JobLink, R, acquire, bad, clock_ms, db, nap, quiet, target};
use crate::routes::rigs::{PlanEntry, channel_plan, import_channel};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::log::iso_from_ms;
use w1giv_core::radio::{hamlib_mode, parse_address, unsupported};
use w1giv_core::rigs::{chirp, js_number, memory};

const BANK_NOTE: &str = "Channels go into the memory group (bank) currently selected on the radio: hamlib has no portable bank select for the IC-7100.";

pub struct Job {
    rig: i64,
    write: bool,
    status: &'static str,
    error: Option<String>,
    total: f64,
    done: f64,
    results: Vec<Value>,
    read: Vec<Value>,
    started: String,
    ended: Option<String>,
    note: &'static str,
    restore: Option<Restored>,
}

impl Job {
    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("rig".into(), json!(self.rig));
        m.insert(
            "kind".into(),
            json!(if self.write { "write" } else { "read" }),
        );
        m.insert("status".into(), json!(self.status));
        m.insert("total".into(), json!(self.total));
        m.insert("done".into(), json!(self.done));
        m.insert("results".into(), Value::Array(self.results.clone()));
        m.insert("read".into(), Value::Array(self.read.clone()));
        m.insert("startedAt".into(), json!(self.started));
        m.insert("endedAt".into(), json!(self.ended));
        m.insert("note".into(), json!(self.note));
        if let Some(r) = &self.restore {
            m.insert("restore".into(), r.json());
        }
        if let Some(e) = &self.error {
            m.insert("error".into(), json!(e));
        }
        Value::Object(m)
    }
}

type Shared = Arc<Mutex<Job>>;

pub fn any_running(app: &AppState) -> bool {
    lk(&app.radio.memjobs)
        .values()
        .any(|j| lk(j).status == "running")
}

/// Wait until the radio is receiving before a retune (WSJT-X does not hold the rig's lease and may be sending).
fn wait_rx(app: &AppState, c: &dyn Link) -> Result<(), RigErr> {
    let max = super::env_ms(app, "W1GIV_RECEIVE_WAIT_MS", 60_000.0, 300.0);
    let step = Duration::from_millis(500).min(max);
    // by the clock: on a link that hangs every question takes its whole timeout
    let end = Instant::now() + max;
    loop {
        match c.command("t") {
            // a radio with no PTT reading at all is taken as receiving
            Err(e) if e.code.is_some_and(unsupported) => return Ok(()),
            Ok(r) => {
                let v = r.value("PTT").map_or_else(|| r.first(), String::from);
                if jsutil::trim(&v) == "0" && believed(c) {
                    return Ok(());
                }
            }
            // the link is gone: the job ends with that
            Err(e) if !e.said_no() => return Err(e),
            Err(_) => {}
        }
        if Instant::now() >= end {
            return Err(RigErr::link(if read_ptt(c).is_none() {
                "PTT could not be read for a minute, so the job stopped: check the radio"
            } else {
                "the radio stayed in transmit for a minute, so the job stopped: try again when it is receiving"
            }));
        }
        nap(step, || app.radio.stopping());
        if app.radio.stopping() {
            return Err(RigErr::link("the server is stopping"));
        }
    }
}

fn no_ptt(c: &dyn Link) -> bool {
    matches!(c.command("t"), Err(e) if e.code.is_some_and(unsupported))
}

/// A command whose failure (the rig does not do it) is a warning; a lost link still fails.
fn soft(c: &dyn Link, cmd: &str, warn: &mut Vec<String>, what: &str) -> Result<(), RigErr> {
    match c.command(cmd) {
        Ok(_) => Ok(()),
        Err(e) if e.said_no() => {
            warn.push(format!("{what} not supported"));
            Ok(())
        }
        Err(e) => Err(e),
    }
}

fn freq_of(c: &dyn Link) -> Result<f64, RigErr> {
    let n = jsutil::round(jsutil::number(&c.command("f")?.first()));
    Ok(n)
}

/// A channel's current contents: Some(Null) when it is blank, None when the rig cannot say.
fn read_channel(c: &dyn Link, ch: f64) -> Result<Option<Value>, RigErr> {
    let said_no = |r: Result<_, RigErr>| -> Result<bool, RigErr> {
        match r {
            Ok(()) => Ok(false),
            Err(e) if e.said_no() => Ok(true),
            Err(e) => Err(e),
        }
    };
    if said_no(c.command(&format!("E {}", ns(ch))).map(drop))? {
        return Ok(None);
    }
    if said_no(c.command("G TO_VFO").map(drop))? {
        return Ok(Some(Value::Null)); // Icom: a blank memory
    }
    let got = (|| -> Result<Value, RigErr> {
        let f = freq_of(c)?;
        if f == 0.0 || f.is_nan() {
            return Ok(Value::Null);
        }
        let m = c.command("m")?;
        let mode = m.value("Mode").map_or_else(|| m.first(), String::from);
        Ok(json!({ "freq": f, "mode": mode }))
    })();
    match got {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.said_no() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Why a channel is not written, or the link failure that ends the job.
enum Skip {
    Why(String),
    Link(RigErr),
}

impl From<RigErr> for Skip {
    fn from(e: RigErr) -> Skip {
        if e.said_no() {
            Skip::Why(e.message)
        } else {
            Skip::Link(e)
        }
    }
}

fn tone_note(p: &PlanEntry) -> Option<String> {
    match p.tone_mode.as_str() {
        "DTCS" => {
            let d = p.dtcs.map_or(String::new(), ns);
            let pol = if p.dtcs_polarity.is_empty() {
                "NN"
            } else {
                &p.dtcs_polarity
            };
            Some(format!("DCS {d:0>3} {pol}"))
        }
        "Cross" => Some(format!("Cross {}", p.cross_mode)),
        _ => chirp::chirp_tone_note(&p.notes),
    }
}

fn write_one(
    app: &AppState,
    c: &dyn Link,
    p: &PlanEntry,
    warn: &mut Vec<String>,
    res: &mut Map<String, Value>,
) -> Result<(), Skip> {
    let Some(mode) = hamlib_mode(&p.mode) else {
        return Err(Skip::Why(format!(
            "{} is a digital mode hamlib cannot set",
            p.mode
        )));
    };
    // entries saved before the checks existed: never plant a channel the radio must not transmit on
    if let Some(why) = memory::problem(p.freq, mode, p.offset, &p.notes, "") {
        return Err(Skip::Why(why));
    }
    wait_rx(app, c).map_err(Skip::Link)?;
    if chirp::is_rx_only(&p.notes, &p.duplex) {
        return Err(Skip::Why("this channel is receive only (duplex off), which hamlib cannot set: program it with CHIRP".into()));
    }
    if p.duplex == "split" {
        return Err(Skip::Why("this channel has its own transmit frequency (split), which hamlib cannot set: program it with CHIRP".into()));
    }
    if p.rx_only {
        warn.push(
            "this radio can still transmit here: W1GIV's receive only mark is not written".into(),
        );
    }
    if let Some(t) = tone_note(p).filter(|t| !t.is_empty()) {
        warn.push(format!(
            "it has {t}, which is not written: set that tone on the radio or with CHIRP"
        ));
    }
    c.command("V VFOA")?;
    if let Some(prev) = read_channel(c, p.channel)? {
        res.insert("previous".into(), prev);
    }
    c.command("V VFOA")?;
    c.command(&format!("F {}", ns(p.freq)))?;
    c.command(&format!("M {mode} 0"))?;
    let shift = if p.offset > 0.0 {
        "+"
    } else if p.offset < 0.0 {
        "-"
    } else {
        "0"
    };
    soft(
        c,
        &format!("\\set_rptr_shift {shift}"),
        warn,
        "repeater shift",
    )?;
    if p.offset != 0.0 && !p.offset.is_nan() {
        soft(
            c,
            &format!("\\set_rptr_offs {}", ns(p.offset.abs())),
            warn,
            "repeater offset",
        )?;
    }
    let tone10 = p
        .tone
        .filter(|t| *t != 0.0)
        .map_or(0.0, |t| jsutil::round(t * 10.0));
    let tone = p.tone_mode == "Tone";
    let tsql = p.tone_mode == "TSQL";
    soft(
        c,
        &format!("\\set_func TONE {}", u8::from(tone)),
        warn,
        "tone",
    )?;
    soft(
        c,
        &format!("\\set_func TSQL {}", u8::from(tsql)),
        warn,
        "tone squelch",
    )?;
    if tone10 != 0.0 && tone {
        soft(
            c,
            &format!("\\set_ctcss_tone {}", ns(tone10)),
            warn,
            "CTCSS tone",
        )?;
    }
    if tone10 != 0.0 && tsql {
        soft(
            c,
            &format!("\\set_ctcss_sql {}", ns(tone10)),
            warn,
            "CTCSS squelch tone",
        )?;
    }
    c.command(&format!("E {}", ns(p.channel)))?;
    c.command("G FROM_VFO")?;
    // check: move the VFO off, load the memory back into it, read the frequency
    let back = (|| -> Result<(), RigErr> {
        let away = p.freq + 5000.0;
        c.command(&format!("F {}", ns(away)))?;
        c.command("G TO_VFO")?;
        let f = freq_of(c)?;
        if f == p.freq {
            res.insert("verified".into(), json!(true));
        } else if f == away {
            warn.push("the rig did not load the memory back, so it is not verified".into());
        } else {
            warn.push(format!("read back {} Hz", ns(f)));
        }
        Ok(())
    })();
    match back {
        Ok(()) => Ok(()),
        Err(e) if e.said_no() => {
            warn.push("could not read it back".into());
            Ok(())
        }
        Err(e) => Err(Skip::Link(e)),
    }
}

fn write_plan(
    app: &AppState,
    job: &Shared,
    c: &dyn Link,
    plan: &[PlanEntry],
) -> Result<(), RigErr> {
    for p in plan {
        if app.radio.stopping() {
            return Err(RigErr::link("the server is stopping"));
        }
        let mut warn = vec![];
        let mut res = Map::new();
        res.insert("channel".into(), json!(p.channel));
        res.insert("name".into(), json!(p.name));
        res.insert("freq".into(), json!(p.freq));
        res.insert("ok".into(), json!(false));
        // here in the order of keys
        res.insert("warnings".into(), json!([]));
        let done = write_one(app, c, p, &mut warn, &mut res);
        res.insert("warnings".into(), json!(warn));
        let lost = match done {
            Ok(()) => {
                res.insert("ok".into(), json!(true));
                None
            }
            Err(Skip::Why(m)) => {
                res.insert("error".into(), json!(m));
                None
            }
            Err(Skip::Link(e)) => {
                res.insert("error".into(), json!(e.message));
                Some(e)
            }
        };
        let mut j = lk(job);
        j.results.push(Value::Object(res));
        if let Some(e) = lost {
            return Err(e);
        }
        j.done += 1.0;
    }
    Ok(())
}

fn read_one(c: &dyn Link, ch: f64) -> Result<Option<Value>, RigErr> {
    c.command(&format!("E {}", ns(ch)))?;
    c.command("G TO_VFO")?;
    let freq = freq_of(c)?;
    if freq == 0.0 || freq.is_nan() {
        return Ok(None); // a blank memory
    }
    let m = c.command("m")?;
    let mode = m.value("Mode").map_or_else(|| m.first(), String::from);
    let (mut offset, mut tone_mode, mut tone) = (0.0, "", None);
    let ask = |cmd: &str| c.command(cmd).map(|r| r.first());
    // not supported: leave as none
    if let Ok(sh) = ask("\\get_rptr_shift")
        && let Ok(off) = ask("\\get_rptr_offs")
    {
        let off = jsutil::round(jsutil::number(&off));
        offset = if sh.contains('-') {
            -off
        } else if sh.contains('+') {
            off
        } else {
            0.0
        };
    }
    let level = |cmd: &str| {
        ask(cmd).map(|v| Some(jsutil::number(&v) / 10.0).filter(|x| *x != 0.0 && !x.is_nan()))
    };
    let _ = (|| -> Result<(), RigErr> {
        if ask("\\get_func TSQL")? == "1" {
            tone_mode = "TSQL";
            tone = level("\\get_ctcss_sql")?;
        } else if ask("\\get_func TONE")? == "1" {
            tone_mode = "Tone";
            tone = level("\\get_ctcss_tone")?;
        }
        Ok(())
    })();
    Ok(Some(
        json!({ "channel": ch, "freq": freq, "mode": mode, "offset": offset, "toneMode": tone_mode, "tone": tone }),
    ))
}

fn read_range(
    app: &AppState,
    job: &Shared,
    c: &dyn Link,
    from: f64,
    to: f64,
) -> Result<(), RigErr> {
    let mut ch = from;
    while ch <= to {
        if app.radio.stopping() {
            return Err(RigErr::link("the server is stopping"));
        }
        wait_rx(app, c)?;
        match read_one(c, ch) {
            Ok(Some(v)) => lk(job).read.push(v),
            Ok(None) => {}
            Err(e) if !e.said_no() => return Err(e), // the link is gone
            Err(_) => {} // a blank or invalid memory: Icom answers TO_VFO with an error
        }
        lk(job).done += 1.0;
        ch += 1.0;
    }
    Ok(())
}

enum Work {
    Write(Vec<PlanEntry>),
    Read(f64, f64),
}

/// The job: status changes from running only after the VFO is put back and the rig is released.
fn run(app: &Arc<AppState>, job: Shared, rig: i64, lease: Lease, work: Work) {
    let link = JobLink::new(app, rig);
    let mut client = None;
    let mut snap = None;
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<()> {
        quiet(app, rig)?;
        let c = link.link()?;
        client = Some(c.clone());
        // reading the VFO switches it (`V VFOA`), so never on a keyed radio
        wait_rx(app, &*c)?;
        snap = Some(snapshot(
            &*c,
            Snap {
                vfo: true,
                b: false,
                memory: true,
            },
        )?);
        match &work {
            Work::Write(plan) => write_plan(app, &job, &*c, plan)?,
            Work::Read(from, to) => read_range(app, &job, &*c, *from, *to)?,
        }
        Ok(())
    }));
    let (mut status, mut error) = match got {
        Ok(Ok(())) => ("done", None),
        Ok(Err(e)) => ("error", Some(e.message())),
        Err(_) => ("error", Some("the job failed".into())),
    };
    if let (Some(c), Some(snap)) = (client, snap) {
        // put the VFO back only on a receiving radio
        let max = super::env_ms(app, "W1GIV_RECEIVE_WAIT_MS", 60_000.0, 300.0);
        // (a radio with no PTT reading at all is taken as receiving; one that only failed to answer is not)
        let back = if wait_receiving(&*c, max, Duration::from_millis(500).min(max)) || no_ptt(&*c) {
            restore(&*c, &snap, false)
        } else {
            Restored::failed(
                "the radio was transmitting or did not answer, so the VFO was not put back: check the radio",
            )
        };
        if !back.ok && status == "done" {
            status = "error";
            error = Some(format!(
                "the channels were done but the VFO was not put back: {}",
                back.warnings.join("; ")
            ));
        }
        lk(&job).restore = Some(back);
    }
    link.close();
    drop(lease);
    let mut j = lk(&job);
    j.ended = Some(iso_from_ms(clock_ms(app)));
    j.error = error;
    j.status = status;
}

fn start(app: &Arc<AppState>, rig: i64, total: f64, work: Work) -> R<Value> {
    let t = target(app, rig)?;
    let Some(t) = t else {
        return bad("no such rig");
    };
    if t.control != "rigctld" {
        return bad("this rig is not computer controlled");
    }
    if parse_address(&t.address).is_none() {
        return bad("set the rigctld address (the shack Pi) for this rig first");
    }
    let mut jobs = lk(&app.radio.memjobs);
    if jobs.get(&rig).is_some_and(|j| lk(j).status == "running") {
        return bad("this radio is already being read or written");
    }
    if app.radio.stopping() {
        return bad("the server is stopping");
    }
    let write = matches!(work, Work::Write(_));
    let lease = acquire(
        app,
        rig,
        if write {
            "a memory write"
        } else {
            "a memory read"
        },
    )?;
    let job = Arc::new(Mutex::new(Job {
        rig,
        write,
        status: "running",
        error: None,
        total,
        done: 0.0,
        results: vec![],
        read: vec![],
        started: iso_from_ms(clock_ms(app)),
        ended: None,
        note: if write {
            BANK_NOTE
        } else {
            "Reads the memory group (bank) currently selected on the radio."
        },
        restore: None,
    }));
    jobs.insert(rig, job.clone());
    drop(jobs);
    let answer = lk(&job).json();
    let app = app.clone();
    std::thread::spawn(move || run(&app, job, rig, lease, work));
    Ok(answer)
}

pub fn get(app: &AppState, rig: i64) -> R<Value> {
    let job = lk(&app.radio.memjobs).get(&rig).map(|j| lk(j).json());
    Ok(json!({ "job": job }))
}

fn plan(app: &AppState, rig: i64) -> R<Vec<PlanEntry>> {
    channel_plan(app, &db(app)?, rig as f64).map_err(Fail::Other)
}

pub fn start_write(app: &Arc<AppState>, rig: i64, b: &Map<String, Value>) -> R<Value> {
    let mut plan = plan(app, rig)?;
    if let Some(only) = b.get("channels").and_then(Value::as_array) {
        let only: Vec<f64> = only.iter().map(js_number).collect();
        plan.retain(|p| only.contains(&p.channel));
    }
    if plan.is_empty() {
        return bad("this radio has no channels in its plan");
    }
    start(app, rig, plan.len() as f64, Work::Write(plan))
}

pub fn start_read(app: &Arc<AppState>, rig: i64, b: &Map<String, Value>) -> R<Value> {
    use rusqlite::OptionalExtension;
    let channels: Option<f64> = db(app)?
        .query_row("SELECT channels FROM rigs_rigs WHERE id = ?", [rig], |r| {
            r.get::<_, Option<f64>>(0)
        })
        .optional()?
        .flatten();
    let n = |k: &str, d: f64| match b.get(k) {
        None | Some(Value::Null) => d,
        Some(v) => js_number(v),
    };
    let (from, to) = (
        n("from", 1.0).trunc(),
        n("to", channels.unwrap_or(99.0)).trunc(),
    );
    // (checked before `max` and `min`, which drop a NaN)
    if from.is_nan() || to.is_nan() {
        return bad("read needs from <= to");
    }
    let (from, to) = (from.max(1.0), to.min(from.max(1.0) + 999.0));
    if to < from {
        return bad("read needs from <= to");
    }
    start(app, rig, to - from + 1.0, Work::Read(from, to))
}

/// Put what was read into the library and this radio's plan (channels already in the plan are left alone).
pub fn import_read(app: &Arc<AppState>, rig: i64, b: &Map<String, Value>) -> R<Value> {
    let read = lk(&app.radio.memjobs).get(&rig).and_then(|j| {
        let j = lk(j);
        (!j.write && j.status != "running").then(|| j.read.clone())
    });
    let Some(read) = read else {
        return bad("read the radio first");
    };
    let group = match b.get("group") {
        None | Some(Value::Null) => "From the radio".into(),
        Some(v) => v
            .as_str()
            .map_or_else(|| w1giv_core::rigs::stringify(v), String::from),
    };
    let group = jsutil::slice16(&group, 0, 60);
    let taken: Vec<f64> = plan(app, rig)?.iter().map(|p| p.channel).collect();
    let _writing = crate::routes::write::WRITE_LOCK.blocking_lock();
    let c = db(app)?;
    let mut added = 0;
    for ch in &read {
        let n = ch["channel"].as_f64().unwrap_or(0.0);
        if taken.contains(&n) {
            continue;
        }
        let freq = ch["freq"].as_f64().unwrap_or(0.0);
        let mut m = Map::new();
        m.insert(
            "name".into(),
            json!(format!("Ch {} {}", ns(n), jsutil::to_fixed(freq / 1e6, 4))),
        );
        for k in ["freq", "mode", "offset", "toneMode", "tone"] {
            m.insert(k.into(), ch[k].clone());
        }
        m.insert("group".into(), json!(group));
        import_channel(app, &c, &m, rig as f64, n).map_err(Fail::Bad)?;
        added += 1;
    }
    Ok(json!({ "added": added, "skipped": read.len() - added }))
}
