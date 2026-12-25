//! The noise scan (`src/features/noise.ts`): receive only, across 1.8 to 30 MHz with the preamp and attenuator off and
//! the tuner in bypass, everything put back at the end; a later start puts back what a dead run left; and the log of
//! the FT8 gaps.

use super::rig_client::Keying;
use super::rig_client::{Link, RigErr};
use super::rig_lease::{Lease, lk};
use super::rig_tune_jobs::{Watched, rescue_with, watched};
use super::rig_vfo::{
    PTT_FRESH, Restored, Side, Snap, Snapshot, read_ptt, receiving, restore, snapshot,
    unkey_confirmed, wait_receiving,
};
use super::{
    Done, Fail, JobLink, R, acquire, active_rig, bad, clock_ms, db, nap, quiet, state_get,
    state_set, target,
};
use crate::state::AppState;
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns, to_fixed};
use w1giv_core::log::iso_from_ms;
use w1giv_core::radio::noise::{SCAN_MODE, SCAN_PASSBAND, ham_band, quiet_gap};
use w1giv_core::radio::parse_address;

pub const OWNER: &str = "the noise scan";
const UNKNOWN_MS: u64 = 30_000;
const TX_MS: u64 = 5 * 60_000;

/// The meter settles in about 200 ms after a retune.
fn dwell(app: &AppState) -> u64 {
    let d = app
        .settings
        .var("W1GIV_NOISE_DWELL_MS")
        .map_or(0.0, jsutil::number);
    if d > 0.0 { d as u64 } else { 200 }
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn strength(c: &dyn Link) -> Option<f64> {
    let v = jsutil::number(&c.command("l STRENGTH").ok()?.first());
    v.is_finite().then_some(v)
}

/// A command again after a short wait when the first try fails (one rigctld timeout must not end a scan).
fn twice(c: &dyn Link, cmd: &str) -> Result<(), RigErr> {
    c.command(cmd).or_else(|_| {
        pause(300);
        c.command(cmd)
    })?;
    Ok(())
}

/// A level or function the rig may not have: None when it cannot be read.
fn soft(c: &dyn Link, cmd: &str) -> Option<String> {
    c.command(cmd)
        .ok()
        .map(|r| r.first())
        .filter(|v| !v.is_empty())
}

/// What the radio was set to before a scan: the JSON of `before`, shared with the TypeScript server through the log.
fn number(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

/// The radio is on the air after its tuner was switched: unkey first, then the tuner off (it must not wait for the
/// tuner's answer), and have the radio's own word. False when it cannot be had: the rescue must take the radio.
fn off_after_tuner(c: &dyn Link) -> bool {
    let _ = c.command("T 0");
    let _ = c.command("U TUNER 0");
    unkey_confirmed(c)
}

/// Each band's preamp and attenuator, frequency and mode (unless `retune` is false), preamp, attenuator and tuner as
/// they were. The caller has seen the radio receive. True with the result: the radio may still be transmitting.
fn put_back(
    app: &Arc<AppState>,
    rig: i64,
    c: &dyn Link,
    at: (String, u32),
    b: &Value,
    snap: Option<&Snapshot>,
    retune: bool,
) -> (Restored, bool, Option<Watched>) {
    let mut stuck = false;
    let mut watch = None;
    let mut other = vec![];
    if retune {
        for x in b
            .get("bands")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let hz = number(x, "hz").unwrap_or(0.0);
            let went = (|| -> Result<(), RigErr> {
                twice(c, &format!("F {}", ns(hz)))?;
                if let Some(p) = number(x, "preamp").filter(|p| *p != 0.0) {
                    twice(c, &format!("L PREAMP {}", ns(p)))?;
                }
                if let Some(a) = number(x, "att").filter(|a| *a != 0.0) {
                    twice(c, &format!("L ATT {}", ns(a)))?;
                }
                Ok(())
            })();
            if went.is_err() {
                other.push(format!(
                    "the preamp or attenuator at {} MHz could not be put back on",
                    to_fixed(hz / 1e6, 3)
                ));
            }
        }
    }
    let mut r = if retune {
        let own;
        let snap = match snap {
            Some(s) => s,
            None => {
                own = Snapshot {
                    a: Side {
                        freq: number(b, "freq").unwrap_or(0.0),
                        mode: b.get("mode").and_then(Value::as_str).map(String::from),
                        passband: number(b, "passband"),
                    },
                    ..Snapshot::default()
                };
                &own
            }
        };
        if snap.a.freq > 0.0 {
            restore(c, snap, false)
        } else {
            Restored::failed("the saved frequency is missing: check the radio")
        }
    } else {
        Restored {
            ok: true,
            warnings: vec![],
        }
    };
    if !other.is_empty() {
        r.ok = false;
        r.warnings.append(&mut other);
    }
    if let Some(p) = number(b, "preamp").filter(|p| *p != 0.0)
        && twice(c, &format!("L PREAMP {}", ns(p))).is_err()
    {
        r.ok = false;
        r.warnings
            .push("the preamp could not be put back on".into());
    }
    if let Some(a) = number(b, "att").filter(|a| *a != 0.0)
        && twice(c, &format!("L ATT {}", ns(a))).is_err()
    {
        r.ok = false;
        r.warnings
            .push("the attenuator could not be put back on".into());
    }
    if b.get("tuner").and_then(Value::as_str) == Some("1") {
        // the radio's tuner on again. That alone does not transmit; if the radio keys anyway, it is unkeyed. It is
        // remembered before, and Halt finds it, as for the tuner's own job
        match watched(app, rig, Some(at)) {
            Err(e) => {
                r.ok = false;
                r.warnings.push(format!(
                    "the tuner could not be switched back on ({}): press TUNE once on the radio",
                    e.message()
                ));
                return (r, stuck, None);
            }
            Ok(w) => {
                let seen = app.radio.gate.seen();
                let allowed = || !w.stopped().load(Ordering::SeqCst);
                let key = Keying {
                    gate: &app.radio.gate,
                    seen,
                    allowed: &allowed,
                };
                let on = c.keyed("U TUNER 1", &key).or_else(|_| {
                    pause(300);
                    c.keyed("U TUNER 1", &key)
                });
                watch = Some(w);
                if on.is_err() {
                    r.ok = false;
                    r.warnings.push(
                        "the tuner could not be switched back on: press TUNE once on the radio"
                            .into(),
                    );
                }
            }
        }
        // the radio's own answer comes PTT_FRESH after anything else was said to it
        pause(PTT_FRESH.as_millis() as u64);
        if !receiving(c) {
            if !off_after_tuner(c) {
                stuck = true;
                r.warnings
                    .push("the radio may still be transmitting: switch it off".into());
                tracing::error!("the radio may still be transmitting after the noise scan");
            }
            // not retried later (that would key again): the rest is back, so the record is done
            r.warnings.push("the radio keyed when the tuner was switched back on, so it was unkeyed and the tuner left in bypass: press TUNE once on the radio".into());
        }
    }
    (r, stuck, watch)
}

#[derive(Default)]
struct S {
    id: i64,
    status: &'static str,
    finished: Option<String>,
    done: usize,
    hz: Option<f64>,
    db: Option<f64>,
    error: Option<String>,
    /// None: not said yet. Some(None): false.
    tx: Option<Option<&'static str>>,
    before: Option<Value>,
    bypassed: Option<Option<bool>>,
    restore: Option<Restored>,
    agc: Option<String>,
    nb: Option<String>,
    stop: bool,
}

pub struct NoiseScan {
    pub rig: i64,
    started: String,
    plan: Vec<f64>,
    kind: &'static str,
    label: Option<String>,
    s: Mutex<S>,
    /// Audio windows waiting for their blocks: (from, to, give up, hz).
    pending: Mutex<Vec<(f64, f64, f64, f64)>>,
    /// The tuner left the radio on the air and it did not confirm it is off.
    stuck: AtomicBool,
    done: Done,
}

impl NoiseScan {
    pub fn json(&self) -> Value {
        let s = lk(&self.s);
        let mut m = Map::new();
        m.insert("id".into(), json!(s.id));
        m.insert("rig".into(), json!(self.rig));
        m.insert("status".into(), json!(s.status));
        m.insert("started".into(), json!(self.started));
        m.insert("total".into(), json!(self.plan.len()));
        m.insert("done".into(), json!(s.done));
        m.insert("hz".into(), json!(s.hz));
        m.insert("db".into(), json!(s.db));
        m.insert("agc".into(), json!(s.agc));
        m.insert("nb".into(), json!(s.nb));
        m.insert("kind".into(), json!(self.kind));
        m.insert("label".into(), json!(self.label));
        if let Some(b) = &s.before {
            m.insert("before".into(), b.clone());
        }
        if let Some(b) = s.bypassed {
            m.insert("bypassed".into(), json!(b));
        }
        if let Some(t) = s.tx {
            m.insert("tx".into(), t.map_or(Value::Bool(false), |t| json!(t)));
        }
        if let Some(e) = &s.error {
            m.insert("error".into(), json!(e));
        }
        if let Some(r) = &s.restore {
            m.insert("restore".into(), r.json());
        }
        if let Some(f) = &s.finished {
            m.insert("finished".into(), json!(f));
        }
        Value::Object(m)
    }

    pub fn id(&self) -> i64 {
        lk(&self.s).id
    }

    pub fn running(&self) -> bool {
        lk(&self.s).status == "scanning"
    }

    pub fn ask_stop(&self, _app: &AppState) {
        lk(&self.s).stop = true;
    }

    pub fn wait(&self, within: Duration) -> bool {
        self.done.wait(within)
    }

    fn stopping(&self) -> bool {
        lk(&self.s).stop
    }

    /// Fill in the audio of the steps whose blocks have arrived.
    pub fn settle(&self, app: &AppState) {
        let id = self.id();
        let (up, now) = (app.radio.audio.up_to(), clock_ms(app) as f64);
        let mut got = vec![];
        lk(&self.pending).retain(|&(from, to, until, hz)| {
            if to <= up {
                if let Some(db) = app.radio.audio.over(from, to) {
                    got.push((db, hz));
                }
                return false;
            }
            now <= until
        });
        if got.is_empty() {
            return;
        }
        let Ok(c) = db(app) else { return };
        for (a, hz) in got {
            // a frequency read more than once keeps its lowest reading
            let _ = c.execute(
                "UPDATE noise_points SET audio = CASE WHEN audio IS NULL OR ?1 < audio THEN ?1 ELSE audio END WHERE scan = ?2 AND hz = ?3",
                params![a, id, hz],
            );
        }
    }

    fn steps(&self, app: &AppState, c: &dyn Link, snap: &mut Option<Snapshot>) -> R<()> {
        *snap = Some(snapshot(c, Snap::default())?);
        let a = snap.as_ref().map(|s| s.a.clone()).unwrap_or_default();
        let preamp = soft(c, "l PREAMP");
        let att = soft(c, "l ATT");
        let agc = soft(c, "l AGC");
        let nb = soft(c, "u NB");
        let rf = soft(c, "l RF");
        let tuner = soft(c, "u TUNER");
        let n = |v: &Option<String>| v.as_ref().map(|v| jsutil::number(v));
        let mut before = Map::new();
        before.insert("freq".into(), json!(a.freq));
        if let Some(m) = &a.mode {
            before.insert("mode".into(), json!(m));
        }
        if let Some(p) = a.passband {
            before.insert("passband".into(), json!(p));
        }
        before.insert("preamp".into(), json!(n(&preamp)));
        before.insert("att".into(), json!(n(&att)));
        before.insert("tuner".into(), json!(tuner));
        {
            let mut s = lk(&self.s);
            s.agc = agc.clone();
            s.nb = nb.clone();
            s.before = Some(Value::Object(before.clone()));
        }
        let log = db(app)?;
        log.execute(
            "INSERT INTO noise_scans (started, rig, status, total, mode, passband, agc, nb, preamp_before, att_before, tuner_before, kind, label) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![self.started, self.rig, "scanning", self.plan.len() as i64, SCAN_MODE, SCAN_PASSBAND, agc, nb, n(&preamp), n(&att), tuner, self.kind, self.label],
        )?;
        let id = log.last_insert_rowid();
        lk(&self.s).id = id;
        // kept until the radio is back as it was, so a scan or server that dies in the middle still puts it back
        let mut prev: Option<f64> = None;
        let mut bands: Vec<Value> = vec![];
        let mut save =
            |before: &mut Map<String, Value>, bands: &[Value], last: Option<f64>| -> R<()> {
                if !bands.is_empty() || before.contains_key("bands") {
                    before.insert("bands".into(), Value::Array(bands.to_vec()));
                }
                lk(&self.s).before = Some(Value::Object(before.clone()));
                let mut m = Map::new();
                m.insert("rig".into(), json!(self.rig));
                m.insert("at".into(), json!(iso_from_ms(clock_ms(app))));
                m.insert("before".into(), Value::Object(before.clone()));
                m.insert("scan".into(), json!(id));
                if let Some(l) = last {
                    m.insert("last".into(), json!(l));
                }
                if let Some(p) = prev {
                    m.insert("prev".into(), json!(p));
                }
                state_set(
                    app,
                    "noise.restore",
                    &w1giv_core::rigs::stringify(&Value::Object(m)),
                )?;
                if last.is_some() {
                    prev = last;
                }
                Ok(())
            };
        save(&mut before, &bands, None)?;
        if n(&preamp).is_some_and(|v| v != 0.0) {
            let _ = twice(c, "L PREAMP 0");
        }
        if n(&att).is_some_and(|v| v != 0.0) {
            let _ = twice(c, "L ATT 0");
        }
        // the tuner in bypass: its match for the band it was last tuned on would mute every other band
        if tuner.as_deref() == Some("1") {
            let was_receiving = receiving(c);
            let _ = twice(c, "U TUNER 0");
            pause(PTT_FRESH.as_millis() as u64);
            if was_receiving && !receiving(c) {
                return Err(if off_after_tuner(c) {
                    Fail::Other("the radio keyed when the tuner was switched to bypass, so it was unkeyed and the scan stopped".into())
                } else {
                    self.stuck.store(true, Ordering::SeqCst);
                    Fail::Other("the radio may still be transmitting after the tuner was switched: switch it off".into())
                });
            }
        }
        let bypassed = tuner
            .as_ref()
            .map(|_| soft(c, "u TUNER").as_deref() == Some("0"));
        lk(&self.s).bypassed = Some(bypassed);
        log.execute(
            "UPDATE noise_scans SET bypassed = ?, rf = ? WHERE id = ?",
            params![bypassed.map(i64::from), n(&rf), id],
        )?;
        // a level the radio answered at the start is checked after every retune
        let read = |name: &str| -> R<f64> {
            let cmd = format!("l {name}");
            let v = soft(c, &cmd).or_else(|| {
                pause(300);
                soft(c, &cmd)
            });
            let Some(v) = v else {
                return Err(Fail::Other(format!(
                    "the {} could not be read after a retune",
                    if name == "ATT" {
                        "attenuator"
                    } else {
                        "preamp"
                    }
                )));
            };
            let v = jsutil::number(&v);
            Ok(if v.is_nan() { 0.0 } else { v })
        };
        before.insert("bands".into(), json!([]));
        lk(&self.s).before = Some(Value::Object(before.clone()));
        let mut band: Option<Option<&str>> = None;
        let mut held: Option<Instant> = None;
        let mut i = 0;
        let settle = dwell(app);
        while i < self.plan.len() && !self.stopping() {
            // never retune under a transmission: hold while PTT is on or unreadable, and give up after a while
            let ptt = read_ptt(c);
            if ptt.as_deref() != Some("0") {
                lk(&self.s).tx = Some(Some(if ptt.is_none() { "unknown" } else { "tx" }));
                let since = *held.get_or_insert_with(Instant::now);
                if since.elapsed()
                    > Duration::from_millis(if ptt.is_none() { UNKNOWN_MS } else { TX_MS })
                {
                    return Err(Fail::Other(if ptt.is_none() {
                        "PTT could not be read for 30 s, and the scan never retunes without knowing the radio is receiving".into()
                    } else {
                        "the radio transmitted for 5 minutes".into()
                    }));
                }
                nap(Duration::from_millis(300), || self.stopping());
                continue;
            }
            lk(&self.s).tx = Some(None);
            held = None;
            let hz = self.plan[i];
            save(&mut before, &bands, Some(hz))?;
            twice(c, &format!("F {}", ns(hz)))?;
            let tuned = clock_ms(app) as f64;
            // the mode again on each band (and between bands): the operator may have changed it on the radio
            let b = ham_band(hz);
            if band != Some(b) || i % 40 == 0 {
                twice(c, &format!("M {SCAN_MODE} {}", ns(SCAN_PASSBAND)))?;
                band = Some(b);
            }
            // the radio's own setting for the band it is now in: off for the reading, back on at the end
            let p = if preamp.is_none() {
                0.0
            } else {
                read("PREAMP")?
            };
            let at = if att.is_none() { 0.0 } else { read("ATT")? };
            if p != 0.0 || at != 0.0 {
                bands.push(json!({ "hz": hz, "preamp": p, "att": at }));
                save(&mut before, &bands, Some(hz))?;
                if p != 0.0 {
                    twice(c, "L PREAMP 0")?;
                }
                if at != 0.0 {
                    twice(c, "L ATT 0")?;
                }
            }
            lk(&self.s).hz = Some(hz);
            pause(settle);
            let x = strength(c);
            pause(settle.min(80));
            let y = strength(c);
            // keyed during the dwell: a reading under TX means nothing, so this step is done again
            if !receiving(c) {
                continue;
            }
            let v = match (x, y) {
                (Some(x), Some(y)) => Some(x.min(y)),
                (x, y) => x.or(y),
            };
            if let Some(v) = v {
                log.execute(
                    "INSERT INTO noise_points (scan, hz, db) VALUES (?, ?, ?) ON CONFLICT (scan, hz) DO UPDATE SET db = min(db, excluded.db)",
                    params![id, hz, v],
                )?;
                lk(&self.s).db = Some(v);
                let to = clock_ms(app) as f64;
                if to - tuned > 170.0 {
                    lk(&self.pending).push((tuned + 120.0, to, to + 10_000.0, hz));
                    self.settle(app);
                }
            }
            i += 1;
            lk(&self.s).done = i;
        }
        Ok(())
    }

    fn run(&self, app: &Arc<AppState>, lease: Lease) {
        let job = JobLink::new(app, self.rig);
        let mut client = None;
        let mut snap = None;
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<()> {
            // WSJT-X off transmit first: it must not send on a scanned frequency
            quiet(app, self.rig)?;
            let c = job.link()?;
            client = Some(c.clone());
            self.steps(app, &*c, &mut snap)
        }));
        let (mut end, error) = match got {
            Ok(Ok(())) => ("done", None),
            Ok(Err(e)) => ("error", Some(e.message())),
            Err(_) => ("error", Some("the scan failed".into())),
        };
        if end == "done" && self.stopping() {
            end = "stopped";
        }
        let before = lk(&self.s).before.clone();
        let mut stuck = self.stuck.load(Ordering::SeqCst);
        let at = client.as_ref().map(|c| (c.host.clone(), c.port));
        let mut watch = None;
        if let (false, Some(c), Some(snap), Some(before), Some(at)) =
            (stuck, client, snap, before, at.clone())
        {
            // never retuned under a transmission: if it does not stop, the saved settings put the radio back later
            let r = if wait_receiving(
                &*c,
                super::rig_scanner::receive_wait(app),
                Duration::from_millis(300),
            ) {
                let (r, on, w) = put_back(app, self.rig, &*c, at, &before, Some(&snap), true);
                (stuck, watch) = (on, w);
                r
            } else {
                Restored::failed(
                    "the radio was transmitting (or PTT could not be read), so it was not retuned: it is put back once it is receiving, if it is still where the scan left it",
                )
            };
            if r.ok
                && let Err(e) = state_set(app, "noise.restore", "")
            {
                tracing::warn!("noise.restore was not cleared: {}", e.message());
            }
            lk(&self.s).restore = Some(r);
        }
        job.close();
        if stuck {
            // the lease goes straight on to it
            rescue_with(app, self.rig, at, Some(lease));
            drop(watch);
        } else {
            // a Halt's unkeys are over before anyone else may have the rig
            drop(watch);
            drop(lease);
        }
        let finished = iso_from_ms(clock_ms(app));
        {
            let mut s = lk(&self.s);
            s.status = end;
            s.finished = Some(finished.clone());
            s.error = error.clone();
            if s.id != 0
                && let Err(e) = db(app).and_then(|c| {
                    let restore = s.restore.as_ref().map(|r| w1giv_core::rigs::stringify(&r.json()));
                    c.execute(
                        "UPDATE noise_scans SET status = ?, finished = ?, done = ?, error = ?, restore = ? WHERE id = ?",
                        params![end, finished, s.done as i64, error, restore, s.id],
                    )?;
                    Ok(())
                })
            {
                tracing::warn!("the noise scan's row was not saved: {}", e.message());
            }
        }
        self.done.set();
    }
}

pub fn current(app: &AppState) -> Option<Arc<NoiseScan>> {
    lk(&app.radio.noise).clone()
}

pub fn start_scan(
    app: &Arc<AppState>,
    plan: Vec<f64>,
    kind: &'static str,
    label: Option<String>,
) -> R<Value> {
    let Some(rig) = active_rig(app)? else {
        return bad("no active rig: set one on the Rigs page");
    };
    let Some(t) = target(app, rig)? else {
        return bad("no such rig");
    };
    if t.control != "rigctld" || parse_address(&t.address).is_none() {
        return bad("the active rig is not computer controlled (no rigctld address)");
    }
    let mut slot = lk(&app.radio.noise);
    if slot.as_ref().is_some_and(|s| s.running()) {
        return bad("a noise scan is already running");
    }
    if state_get(app, "noise.restore")?.is_some_and(|v| !v.is_empty()) {
        return bad(
            "the radio is still to be put back after the last scan (tried every 30 s, once it is receiving)",
        );
    }
    if app.radio.stopping() {
        return bad("the server is stopping");
    }
    let lease = acquire(app, rig, OWNER)?;
    let sc = Arc::new(NoiseScan {
        rig,
        started: iso_from_ms(clock_ms(app)),
        plan,
        kind,
        label,
        s: Mutex::new(S {
            status: "scanning",
            ..S::default()
        }),
        pending: Mutex::new(vec![]),
        stuck: AtomicBool::new(false),
        done: Done::default(),
    });
    *slot = Some(sc.clone());
    drop(slot);
    let answer = sc.json();
    let app = app.clone();
    std::thread::spawn(move || sc.run(&app, lease));
    Ok(answer)
}

pub fn stop_scan(app: &AppState) -> R<Value> {
    let Some(s) = current(app).filter(|s| s.running()) else {
        return bad("no noise scan is running");
    };
    s.ask_stop(app);
    s.wait(Duration::from_secs(120));
    Ok(s.json())
}

/// A scan that could not put the radio back saved what it changed: put it back, if that was in the last 30 minutes, the
/// radio is receiving, and it is still on the last frequency the scan set.
pub fn restore_leftover(app: &Arc<AppState>) -> R<Option<&'static str>> {
    let Some(raw) = state_get(app, "noise.restore")?.filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if current(app).is_some_and(|s| s.running()) {
        return Ok(None);
    }
    let clear = || state_set(app, "noise.restore", "");
    let saved: Value = match jsutil::js_value(&raw) {
        Some(v) if v["before"].is_object() && v["rig"].is_number() => v,
        _ => {
            clear()?;
            return Ok(None);
        }
    };
    let at = saved["at"].as_str().and_then(w1giv_core::adif::iso_ms);
    if at.is_some_and(|at| clock_ms(app) - at > 30 * 60_000) {
        clear()?;
        return Ok(Some("too long ago: the radio is left as it is"));
    }
    let rig = saved["rig"].as_f64().unwrap_or(0.0) as i64;
    // the checks only read, without taking the rig: a pending record must not hold WSJT-X or auto-tune every 30 s
    if app.radio.holder(rig).is_some() {
        return Ok(None);
    }
    let job = JobLink::new(app, rig);
    let done = (|| -> R<Option<&'static str>> {
        let c = job.link()?;
        let at = (c.host.clone(), c.port);
        let c: &dyn Link = &*c;
        if !receiving(c) {
            return Ok(None); // transmitting, or no answer: next time
        }
        let f = jsutil::round(jsutil::number(&c.command("f")?.first()));
        let near = |hz: Option<f64>| hz.is_some_and(|hz| (f - hz).abs() <= 100.0);
        let b = &saved["before"];
        let (last, prev) = (number(&saved, "last"), number(&saved, "prev"));
        let stepped = last.is_some();
        // anywhere but where the scan left it (or, if it never retuned, where it started): the operator has moved it
        let moved = if stepped {
            !near(last) && !near(prev)
        } else {
            !near(number(b, "freq"))
        };
        if moved {
            clear()?;
            return Ok(Some("the radio was moved since the scan: left where it is"));
        }
        let Ok(lease) = acquire(app, rig, OWNER) else {
            return Ok(None);
        };
        if stepped {
            quiet(app, rig)?;
        }
        // never retuned: only the preamp, attenuator and tuner were changed
        let (r, stuck, watch) = put_back(app, rig, c, at.clone(), b, None, stepped);
        if stuck {
            // first of all: a busy log must not stand in its way
            rescue_with(app, rig, Some(at), Some(lease));
            drop(watch);
        } else {
            drop(watch);
            drop(lease);
        }
        if r.ok {
            clear()?;
            if let Some(scan) = saved["scan"].as_i64().filter(|s| *s != 0) {
                db(app)?.execute(
                    "UPDATE noise_scans SET restore = ? WHERE id = ?",
                    params![w1giv_core::rigs::stringify(&r.json()), scan],
                )?;
            }
        }
        Ok(r.ok.then_some("put back"))
    })();
    job.close();
    Ok(done.unwrap_or(None))
}

// ── the log while FT8 or FT4 runs ───────────────────────────────────────────────────────────────────────────────

struct Sample {
    at: i64,
    hz: f64,
    band: &'static str,
    mode: String,
    db: f64,
    reads: usize,
    preamp: Option<f64>,
    att: Option<f64>,
    from: i64,
    to: i64,
}

/// One reading in the quiet end of the current period, or None when the radio is not where WSJT-X says, transmitting at
/// any point, or a job has the dial.
fn sample_gap(app: &AppState, c: &dyn Link, dial: f64, mode: &str) -> R<Option<Sample>> {
    let Some((period, from, to)) = quiet_gap(mode) else {
        return Ok(None);
    };
    let now = || clock_ms(app);
    let t = now();
    let start = t.div_euclid(period) * period;
    // a period we transmit in is skipped
    if t - start > from - 1000 {
        return Ok(None);
    }
    let until = |at: i64| {
        nap(Duration::from_millis((at - now()).max(0) as u64), || {
            app.radio.stopping()
        });
    };
    until(start + from - 1000);
    if !receiving(c) {
        return Ok(None);
    }
    let f = jsutil::round(jsutil::number(&c.command("f")?.first()));
    let off = (f - dial).abs();
    if off.is_nan() || off > 100.0 {
        return Ok(None);
    }
    let m = c.command("m")?;
    let md = jsutil::trim(m.value("Mode").or(m.line(0)).unwrap_or("")).to_string();
    let pb = m
        .value("Passband")
        .or(m.line(1))
        .map_or(f64::NAN, jsutil::number);
    if md != SCAN_MODE || pb.is_nan() || pb < SCAN_PASSBAND - 200.0 {
        return Ok(None);
    }
    let preamp = soft(c, "l PREAMP");
    let att = soft(c, "l ATT");
    until(start + from);
    let mut xs: Vec<f64> = vec![];
    while now() < start + to && !app.radio.stopping() {
        if !receiving(c) {
            return Ok(None);
        }
        xs.extend(strength(c));
        pause(250);
    }
    let Some(db) = xs.iter().copied().reduce(f64::min) else {
        return Ok(None);
    };
    let Some(band) = ham_band(dial) else {
        return Ok(None);
    };
    Ok(Some(Sample {
        at: start,
        hz: dial,
        band,
        mode: mode.into(),
        db,
        reads: xs.len(),
        preamp: preamp.map(|v| jsutil::number(&v)),
        att: att.map(|v| jsutil::number(&v)),
        from: start + from,
        to: start + to,
    }))
}

/// Once a minute while WSJT-X runs FT8 or FT4 on the active rig, and no job has the dial. True when the rig was asked.
fn log_tick(app: &Arc<AppState>) -> R<bool> {
    let Some(st) = app.radio.hub().and_then(|h| h.status()) else {
        return Ok(false);
    };
    let Some(rig) = active_rig(app)? else {
        return Ok(false);
    };
    if quiet_gap(&st.mode).is_none()
        || st.transmitting
        || st.dial_hz == 0.0
        || app.radio.holder(rig).is_some()
    {
        return Ok(false);
    }
    if !target(app, rig)?
        .is_some_and(|t| t.control == "rigctld" && parse_address(&t.address).is_some())
    {
        return Ok(false);
    }
    let job = JobLink::new(app, rig);
    let got = job
        .link()
        .and_then(|c| sample_gap(app, &*c, st.dial_hz, &st.mode));
    job.close();
    // the radio out of reach: next minute
    let Ok(Some(s)) = got else { return Ok(true) };
    if app.radio.holder(rig).is_none() {
        let station = app
            .stations()
            .and_then(|st| {
                w1giv_core::stations::live_station(&st, &app.today()).map(|s| s.id.clone())
            })
            .unwrap_or_default();
        db(app)?.execute(
            "INSERT OR REPLACE INTO noise_log (at, station, hz, band, mode, db, reads, preamp, att) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![s.at, station, s.hz, s.band, s.mode, s.db, s.reads as i64, s.preamp, s.att],
        )?;
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && !app.radio.stopping() {
            if app.radio.audio.up_to() >= s.to as f64 {
                if let Some(a) = app.radio.audio.over(s.from as f64, s.to as f64) {
                    db(app)?.execute(
                        "UPDATE noise_log SET audio = ? WHERE at = ?",
                        params![a, s.at],
                    )?;
                }
                break;
            }
            pause(100);
        }
    }
    Ok(true)
}

/// At the start: nothing scans, so a row still marked as scanning was cut short; then the leftover restore (after 15 s,
/// then every 30 s) and the logger.
pub fn start(app: &Arc<AppState>) {
    if let Err(e) = db(app).and_then(|c| {
        c.execute("UPDATE noise_scans SET status = 'stopped', error = 'the server restarted during the scan' WHERE status = 'scanning'", [])?;
        Ok(())
    }) {
        tracing::warn!("noise scans: {}", e.message());
    }
    let back = app.clone();
    std::thread::spawn(move || {
        let app = back;
        let first = super::env_ms(&app, "W1GIV_NOISE_BACK_MS", 15_000.0, 100.0);
        let mut wait = first;
        while !app.radio.stopping() {
            nap(wait, || app.radio.stopping());
            wait = first * 2;
            if app.radio.stopping() || crate::owns::held(&app, "radio") {
                continue;
            }
            match restore_leftover(&app) {
                Ok(Some(r)) => tracing::info!("noise scan left over: {r}"),
                Ok(None) => {}
                Err(e) => tracing::warn!("noise scan left over: {}", e.message()),
            }
        }
    });
    let log = app.clone();
    std::thread::spawn(move || {
        let app = log;
        let mut last: Option<i64> = None;
        while !app.radio.stopping() {
            nap(Duration::from_secs(5), || app.radio.stopping());
            if app.radio.stopping() || last.is_some_and(|l| clock_ms(&app) - l < 55_000) {
                continue;
            }
            let now = clock_ms(&app);
            if log_tick(&app).unwrap_or(false) {
                last = Some(now);
            }
        }
    });
}
