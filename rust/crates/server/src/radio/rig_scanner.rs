//! The scanner (`src/features/scanner.ts`): steps a rig through memory groups or a frequency range, stops on a signal,
//! logs each hit. It never retunes while the rig transmits or PTT cannot be read, and puts the radio back at the end.
//! One difference from the TypeScript: putting it back also waits until the radio says it is receiving (the TypeScript
//! retunes under a transmission the operator started before pressing Stop).

use super::rig_client::{Link, RigErr};
use super::rig_lease::{Lease, lk};
use super::rig_vfo::{Restored, Snap, read_ptt, restore, snapshot, wait_receiving};
use super::{Done, Fail, JobLink, R, acquire, active_rig, bad, clock_ms, db, nap, quiet, target};
use crate::state::AppState;
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::log::iso_from_ms;
use w1giv_core::radio::{hamlib_mode, parse_address};
use w1giv_core::rigs::{fit, js_number};

pub const MIN_DWELL_MS: f64 = 150.0;
const OWNER: &str = "the scanner";

#[derive(Debug, Clone)]
pub struct Channel {
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub group: String,
}

impl Channel {
    fn json(&self) -> Value {
        json!({ "name": self.name, "freq": self.freq, "mode": self.mode, "group": self.group })
    }
}

struct S {
    // the answer, field for field
    index: i64,
    current: Option<usize>,
    status: &'static str,
    error: Option<String>,
    level: Option<f64>,
    since: Option<String>,
    peak: Option<f64>,
    lockouts: Vec<f64>,
    levels: Vec<(f64, f64, String)>,
    steps: u64,
    hits: u64,
    untunable: Vec<(String, f64, &'static str)>,
    tx: Option<bool>,
    note: Option<&'static str>,
    restore: Option<Restored>,
    // not shown
    stop: bool,
    skip: bool,
    last_above: i64,
    since_ms: i64,
}

pub struct Scanner {
    pub id: i64,
    pub rig: i64,
    source: &'static str,
    label: String,
    channels: Vec<Channel>,
    threshold: f64,
    dwell: f64,
    hang: f64,
    started: String,
    s: Mutex<S>,
    done: Done,
}

impl Scanner {
    pub fn json(&self) -> Value {
        let s = lk(&self.s);
        let mut m = Map::new();
        m.insert("rig".into(), json!(self.rig));
        m.insert("source".into(), json!(self.source));
        m.insert("label".into(), json!(self.label));
        m.insert(
            "channels".into(),
            Value::Array(self.channels.iter().map(Channel::json).collect()),
        );
        if !s.untunable.is_empty() {
            let u = s
                .untunable
                .iter()
                .map(|(n, f, w)| json!({ "name": n, "freq": f, "why": w }))
                .collect();
            m.insert("untunable".into(), Value::Array(u));
        }
        m.insert("threshold".into(), json!(self.threshold));
        m.insert("dwellMs".into(), json!(self.dwell));
        m.insert("hangMs".into(), json!(self.hang));
        m.insert("id".into(), json!(self.id));
        m.insert("status".into(), json!(s.status));
        m.insert("index".into(), json!(s.index));
        m.insert(
            "current".into(),
            s.current.map_or(Value::Null, |i| self.channels[i].json()),
        );
        m.insert("level".into(), json!(s.level));
        m.insert("since".into(), json!(s.since));
        m.insert("peak".into(), json!(s.peak));
        m.insert("lockouts".into(), json!(s.lockouts));
        let levels: Map<String, Value> = s
            .levels
            .iter()
            .map(|(f, db, at)| (ns(*f), json!({ "db": db, "at": at })))
            .collect();
        m.insert("levels".into(), Value::Object(levels));
        m.insert("steps".into(), json!(s.steps));
        m.insert("hits".into(), json!(s.hits));
        m.insert("startedAt".into(), json!(self.started));
        if let Some(t) = s.tx {
            m.insert("tx".into(), json!(t));
        }
        if let Some(n) = s.note {
            m.insert("note".into(), json!(n));
        }
        if let Some(r) = &s.restore {
            m.insert("restore".into(), r.json());
        }
        if let Some(e) = &s.error {
            m.insert("error".into(), json!(e));
        }
        Value::Object(m)
    }

    pub fn running(&self) -> bool {
        matches!(lk(&self.s).status, "scanning" | "holding" | "paused")
    }

    pub fn ask_stop(&self) {
        lk(&self.s).stop = true;
    }

    pub fn wait(&self, within: Duration) -> bool {
        self.done.wait(within)
    }

    fn stopping(&self) -> bool {
        lk(&self.s).stop
    }

    pub fn pause(&self, app: &AppState) {
        let status = lk(&self.s).status;
        if status == "scanning" || status == "holding" {
            self.end_hit(app);
            lk(&self.s).status = "paused";
        }
    }

    pub fn resume(&self) {
        let mut s = lk(&self.s);
        if s.status == "paused" {
            s.status = "scanning";
        }
    }

    pub fn skip(&self) {
        lk(&self.s).skip = true;
    }

    pub fn lockout(&self, freq: Option<f64>) {
        let mut s = lk(&self.s);
        let current = s.current.map(|i| self.channels[i].freq);
        let f = freq.or(current);
        if let Some(f) = f
            && !s.lockouts.contains(&f)
        {
            s.lockouts.push(f);
        }
        if current == f {
            s.skip = true;
        }
    }

    pub fn clear_lockouts(&self) {
        lk(&self.s).lockouts.clear();
    }

    /// Close the current hit (signal gone, skipped, paused or stopped) into the hit log.
    fn end_hit(&self, app: &AppState) {
        let (at, secs, ch, peak) = {
            let mut s = lk(&self.s);
            let (true, Some(i)) = (s.status == "holding", s.current) else {
                return;
            };
            let secs =
                jsutil::round((s.last_above.max(s.since_ms) - s.since_ms) as f64 / 1000.0).max(1.0);
            let out = (
                iso_from_ms(s.since_ms),
                secs,
                self.channels[i].clone(),
                s.peak,
            );
            s.hits += 1;
            s.status = "scanning";
            s.since = None;
            s.peak = None;
            out
        };
        let r = db(app).and_then(|c| {
            c.execute(
                "INSERT INTO scanner_hits (at, rig, name, freq_hz, mode, seconds, peak_db) VALUES (?, ?, ?, ?, ?, ?, ?)",
                params![at, self.rig, ch.name, ch.freq, ch.mode, secs, peak],
            )
            .map_err(Fail::from)
        });
        if let Err(e) = r {
            tracing::warn!("a scanner hit was not saved: {}", e.message());
        }
    }

    fn next_channel(&self) -> Option<usize> {
        let mut s = lk(&self.s);
        let n = self.channels.len() as i64;
        for k in 1..=n {
            let i = (s.index + k).rem_euclid(n);
            if !s.lockouts.contains(&self.channels[i as usize].freq) {
                s.index = i;
                return Some(i as usize);
            }
        }
        None
    }

    fn strength(&self, c: &dyn Link) -> Result<f64, RigErr> {
        let v = jsutil::number(&c.command("l STRENGTH")?.first());
        if v.is_finite() {
            Ok(v)
        } else {
            Err(RigErr::link("the rig gave no signal strength"))
        }
    }

    fn level(&self, app: &AppState, i: usize, v: f64) {
        let at = iso_from_ms(clock_ms(app));
        let f = self.channels[i].freq;
        let mut s = lk(&self.s);
        s.level = Some(v);
        match s.levels.iter_mut().find(|l| l.0 == f) {
            Some(l) => *l = (f, v, at),
            None => s.levels.push((f, v, at)),
        }
    }

    /// Ok(None): stopped. Ok(Some(why)): nothing left to scan.
    fn steps(&self, app: &AppState, c: &dyn Link) -> Result<Option<String>, RigErr> {
        let now = || clock_ms(app);
        let pause = |ms: u64| nap(Duration::from_millis(ms), || self.stopping());
        while !self.stopping() {
            let status = lk(&self.s).status;
            if status == "paused" {
                pause(250);
                continue;
            }
            let ptt = read_ptt(c);
            if ptt.as_deref() != Some("0") {
                {
                    let mut s = lk(&self.s);
                    s.tx = Some(true);
                    s.note = Some(if ptt.is_none() {
                        "PTT cannot be read, so the scan holds here (it never retunes without knowing the rig is receiving)."
                    } else {
                        "Transmitting: the scan holds until PTT is released."
                    });
                    if s.status == "holding" {
                        s.last_above = now();
                    }
                }
                pause(300);
                continue;
            }
            {
                let mut s = lk(&self.s);
                if s.tx == Some(true) {
                    s.tx = Some(false);
                    s.note = None;
                }
            }
            if lk(&self.s).status == "holding" {
                pause(300);
                if read_ptt(c).as_deref() != Some("0") {
                    lk(&self.s).last_above = now();
                    continue;
                }
                let v = self.strength(c)?;
                let i = lk(&self.s).current.unwrap_or(0);
                self.level(app, i, v);
                let over = {
                    let mut s = lk(&self.s);
                    if v >= self.threshold {
                        s.last_above = now();
                        s.peak = Some(s.peak.map_or(v, |p| p.max(v)));
                    }
                    let over = s.skip || (now() - s.last_above) as f64 > self.hang;
                    if over {
                        s.skip = false;
                    }
                    over
                };
                if over {
                    self.end_hit(app);
                }
                continue;
            }
            let Some(i) = self.next_channel() else {
                let s = lk(&self.s);
                let refused = s.untunable.iter().filter(|u| u.2 == "refused").count();
                return Ok(Some(
                    if refused >= self.channels.len() {
                        "the radio would not tune any of these channels"
                    } else {
                        "every channel is locked out"
                    }
                    .into(),
                ));
            };
            let ch = &self.channels[i];
            lk(&self.s).current = Some(i);
            if self.stopping() {
                break;
            }
            // every time: the mode may have been changed on the radio
            let went = c
                .command(&format!("F {}", ns(ch.freq)))
                .and_then(|_| c.command(&format!("M {} 0", ch.mode)));
            if let Err(e) = went {
                if !e.said_no() {
                    return Err(e);
                }
                // the radio answered but will not go there: lock it out, keep scanning
                let mut s = lk(&self.s);
                s.lockouts.push(ch.freq);
                s.untunable.push((ch.name.clone(), ch.freq, "refused"));
                continue;
            }
            nap(Duration::from_millis(self.dwell as u64), || self.stopping());
            // keyed up during the dwell: a reading under TX means nothing, so come back to this channel afterwards
            if read_ptt(c).as_deref() != Some("0") {
                let n = self.channels.len() as i64;
                let mut s = lk(&self.s);
                s.index = (s.index - 1 + n).rem_euclid(n);
                continue;
            }
            let v = self.strength(c)?;
            lk(&self.s).steps += 1;
            self.level(app, i, v);
            let mut s = lk(&self.s);
            if v >= self.threshold && !s.skip {
                s.status = "holding";
                s.since_ms = now();
                s.last_above = s.since_ms;
                s.since = Some(iso_from_ms(s.since_ms));
                s.peak = Some(v);
            }
            s.skip = false;
        }
        Ok(None)
    }

    fn run(&self, app: &Arc<AppState>, lease: Lease) {
        let job = JobLink::new(app, self.rig);
        let mut before = None;
        let mut client = None;
        let got =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<Option<String>> {
                // WSJT-X off transmit first: it must not send its next period on a scanned channel
                quiet(app, self.rig)?;
                let c = job.link()?;
                client = Some(c.clone());
                before = Some(snapshot(&*c, Snap::default())?);
                Ok(self.steps(app, &*c)?)
            }));
        let error = match got {
            Ok(Ok(why)) => why,
            Ok(Err(e)) => Some(e.message()),
            Err(_) => Some("the scan failed".into()),
        };
        self.end_hit(app);
        if let (Some(c), Some(snap)) = (client, before) {
            let r = if wait_receiving(&*c, receive_wait(app), Duration::from_millis(300)) {
                restore(&*c, &snap, false)
            } else {
                Restored::failed(
                    "the radio may still be transmitting, so its frequency and mode were left as they are: check the radio",
                )
            };
            lk(&self.s).restore = Some(r);
        }
        job.close();
        drop(lease);
        {
            let mut s = lk(&self.s);
            s.status = if error.is_some() { "error" } else { "stopped" };
            s.error = error;
        }
        self.done.set();
    }
}

/// How long a job waits for the radio to stop transmitting before it leaves the radio as it is.
pub fn receive_wait(app: &AppState) -> Duration {
    super::env_ms(app, "W1GIV_RECEIVE_WAIT_MS", 30_000.0, 300.0)
}

/// Channels for a range scan; capped so a typo cannot ask for millions of steps.
pub fn range_channels(from: f64, to: f64, step: f64, mode: &str) -> R<Vec<Channel>> {
    if !(from > 0.0 && to > from && step >= 100.0) {
        return bad("a range needs from < to and a step of at least 100 Hz");
    }
    let n = ((to - from) / step).floor() + 1.0;
    if n > 4000.0 {
        return bad(format!(
            "{} steps is too many for one scan (4000 at most); use a bigger step or a smaller range",
            ns(n)
        ));
    }
    let m = hamlib_mode(mode).unwrap_or("FM");
    Ok((0..n as usize)
        .map(|i| {
            let f = from + i as f64 * step;
            Channel {
                name: jsutil::to_fixed(f / 1e6, 4),
                freq: f,
                mode: m.into(),
                group: "range".into(),
            }
        })
        .collect())
}

fn memory_channels(c: &rusqlite::Connection, groups: &[String]) -> R<Vec<Channel>> {
    let mut q = c.prepare("SELECT name, CAST(freq_hz AS REAL) AS freq_hz, mode, grp FROM rigs_memories ORDER BY grp, rigs_memories.freq_hz")?;
    let rows = q.query_map([], |r| {
        Ok(Channel {
            name: r.get(0)?,
            freq: r.get(1)?,
            mode: r.get(2)?,
            group: r.get(3)?,
        })
    })?;
    let mut out = vec![];
    for r in rows {
        let mut r = r?;
        if !groups.is_empty() && !groups.contains(&r.group) {
            continue;
        }
        if let Some(m) = hamlib_mode(&r.mode) {
            r.mode = m.into();
            out.push(r);
        }
    }
    Ok(out)
}

fn scan_lists(c: &rusqlite::Connection) -> R<Value> {
    let mut q = c.prepare("SELECT grp, mode, COUNT(*) n, CAST(MIN(freq_hz) AS REAL) lo, CAST(MAX(freq_hz) AS REAL) hi FROM rigs_memories GROUP BY grp, mode ORDER BY grp")?;
    let rows = q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, f64>(3)?,
            r.get::<_, f64>(4)?,
        ))
    })?;
    let mut by: Vec<(String, i64, i64, f64, f64)> = vec![];
    for r in rows {
        let (grp, mode, n, lo, hi) = r?;
        let at = by.iter().position(|g| g.0 == grp).unwrap_or_else(|| {
            by.push((grp, 0, 0, lo, hi));
            by.len() - 1
        });
        let g = &mut by[at];
        if hamlib_mode(&mode).is_some() {
            g.1 += n
        } else {
            g.2 += n
        }
        g.3 = g.3.min(lo);
        g.4 = g.4.max(hi);
    }
    Ok(Value::Array(
        by.into_iter()
            .map(|(g, c, s, lo, hi)| json!({ "group": g, "channels": c, "skipped": s, "lo": lo, "hi": hi }))
            .collect(),
    ))
}

fn hits(c: &rusqlite::Connection) -> R<Value> {
    let mut q = c.prepare("SELECT id, at, rig, name, freq_hz, mode, seconds, peak_db FROM scanner_hits ORDER BY at DESC LIMIT 100")?;
    let rows = q.query_map([], |r| {
        let v = |i: usize| -> rusqlite::Result<Value> { Ok(super::column(r.get_ref(i)?)) };
        Ok(json!({ "id": v(0)?, "at": v(1)?, "rig": v(2)?, "name": v(3)?, "freq": v(4)?, "mode": v(5)?, "seconds": v(6)?, "peak": v(7)? }))
    })?;
    Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
}

pub fn overview(app: &AppState) -> R<Value> {
    let c = db(app)?;
    let scan = lk(&app.radio.scan)
        .clone()
        .map_or(Value::Null, |s| s.json());
    Ok(json!({ "scan": scan, "lists": scan_lists(&c)?, "hits": hits(&c)? }))
}

pub fn availability(app: &AppState) -> R<Value> {
    let c = db(app)?;
    let mut q = c.prepare("SELECT rigctld FROM rigs_rigs WHERE control = 'rigctld'")?;
    let rigs = q
        .query_map([], |r| r.get::<_, Option<String>>(0))?
        .filter_map(Result::ok)
        .filter(|a| parse_address(a.as_deref().unwrap_or("")).is_some())
        .count();
    let channels = memory_channels(&c, &[])?.len();
    let reason = (rigs == 0).then_some("No rig has a rigctld address yet.");
    Ok(
        json!({ "available": reason.is_none(), "rigs": rigs, "channels": channels, "reason": reason }),
    )
}

pub fn clear_hits(app: &AppState) -> R<Value> {
    db(app)?.execute("DELETE FROM scanner_hits", [])?;
    Ok(json!({ "cleared": true }))
}

fn coverage(c: &rusqlite::Connection, rig: i64) -> Option<String> {
    c.query_row("SELECT coverage FROM rigs_rigs WHERE id = ?", [rig], |r| {
        r.get::<_, Option<String>>(0)
    })
    .ok()
    .flatten()
}

fn clamp(v: Option<&Value>, lo: f64, hi: f64, d: f64) -> f64 {
    let n = v.map_or(f64::NAN, js_number);
    if n.is_finite() { hi.min(lo.max(n)) } else { d }
}

pub fn start(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    let rig = match b.get("rig") {
        Some(v) => Some(js_number(v))
            .filter(|n| n.fract() == 0.0 && *n != 0.0)
            .map(|n| n as i64),
        None => active_rig(app)?,
    };
    let Some(rig) = rig else {
        return bad("no rig: pick one, or set an active rig on the Rigs page");
    };
    let Some(t) = target(app, rig)? else {
        return bad("no such rig");
    };
    if t.control != "rigctld" {
        return bad("this rig is not computer controlled");
    }
    if parse_address(&t.address).is_none() {
        return bad("set the rigctld address (the shack Pi) for this rig first");
    }
    let c = db(app)?;
    let (mut channels, label, source) = match b
        .get("range")
        .filter(|r| w1giv_core::rigs::stringify(r) != "null")
    {
        Some(r) => {
            let n = |k: &str| r.get(k).map_or(f64::NAN, js_number);
            let mode = r
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("FM")
                .to_string();
            let ch = range_channels(n("fromHz"), n("toHz"), n("stepHz"), &mode)?;
            let label = format!(
                "{} to {} MHz",
                jsutil::to_fixed(n("fromHz") / 1e6, 3),
                jsutil::to_fixed(n("toHz") / 1e6, 3)
            );
            (ch, label, "range")
        }
        None => {
            let groups: Vec<String> = b
                .get("groups")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|v| {
                            v.as_str()
                                .map_or_else(|| w1giv_core::rigs::stringify(v), String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let ch = memory_channels(&c, &groups)?;
            if ch.is_empty() {
                return bad(if groups.is_empty() {
                    "no memories to scan; add some on the Memories page"
                } else {
                    "those groups have no analog channels"
                });
            }
            let label = if groups.is_empty() {
                "All memories".into()
            } else {
                groups
                    .iter()
                    .map(|g| if g.is_empty() { "Ungrouped" } else { g })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            (ch, label, "memories")
        }
    };
    // channels the radio does not receive are left out before the scan starts
    let cov = coverage(&c, rig).unwrap_or_default();
    let ranges = fit::ranges(&cov).unwrap_or_default();
    let untunable: Vec<(String, f64, &'static str)> = channels
        .iter()
        .filter(|ch| !fit::covers(&ranges, ch.freq))
        .map(|ch| (ch.name.clone(), ch.freq, "coverage"))
        .collect();
    if !untunable.is_empty() {
        channels.retain(|ch| fit::covers(&ranges, ch.freq));
        if channels.is_empty() {
            return bad(format!(
                "this radio does not receive any of those {} channels (its coverage on the Rigs page)",
                untunable.len()
            ));
        }
    }
    let mut slot = lk(&app.radio.scan);
    if slot.as_ref().is_some_and(|s| s.running()) {
        return bad("a scan is already running; stop it first");
    }
    if app.radio.stopping() {
        return bad("the server is stopping");
    }
    let lease = acquire(app, rig, OWNER)?;
    let id = super::real_ms();
    let sc = Arc::new(Scanner {
        id,
        rig,
        source,
        label,
        channels,
        threshold: clamp(b.get("threshold"), -60.0, 60.0, -30.0),
        dwell: clamp(b.get("dwellMs"), MIN_DWELL_MS, 5000.0, 250.0),
        hang: clamp(b.get("hangS"), 0.0, 30.0, 2.0) * 1000.0,
        started: iso_from_ms(clock_ms(app)),
        s: Mutex::new(S {
            index: -1,
            current: None,
            status: "scanning",
            error: None,
            level: None,
            since: None,
            peak: None,
            lockouts: vec![],
            levels: vec![],
            steps: 0,
            hits: 0,
            untunable,
            tx: None,
            note: None,
            restore: None,
            stop: false,
            skip: false,
            last_above: 0,
            since_ms: 0,
        }),
        done: Done::default(),
    });
    *slot = Some(sc.clone());
    drop(slot);
    let (s, a) = (sc.clone(), app.clone());
    std::thread::spawn(move || s.run(&a, lease));
    Ok(sc.json())
}

/// stop, pause, resume, skip and lockout.
pub fn act(app: &AppState, what: &str, b: &Map<String, Value>) -> R<Value> {
    let Some(s) = lk(&app.radio.scan).clone() else {
        return bad("no scan running");
    };
    match what {
        "stop" => {
            s.ask_stop();
            s.wait(Duration::from_secs(120));
        }
        "pause" => s.pause(app),
        "resume" => s.resume(),
        "skip" => s.skip(),
        _ => {
            if b.get("clear") == Some(&Value::Bool(true)) {
                s.clear_lockouts();
            } else {
                s.lockout(b.get("freq").map(js_number));
            }
        }
    }
    Ok(s.json())
}
