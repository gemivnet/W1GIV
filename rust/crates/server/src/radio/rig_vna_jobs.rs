//! Calibrate, measure, the live view and the status (`src/features/vna/index.ts`). While the analyzer works,
//! transmitting is held (the hub's `hold_tx`): it may be on the radio's own coax.

use super::rig_lease::lk;
use super::rig_vna::Device;
use super::{Fail, R, bad, db};
use crate::routes::vna::{radio_antenna_name, radio_profile, radio_save_scan, radio_terms};
use crate::state::AppState;
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::log::iso_from_ms;
use w1giv_core::rigs::js_number;
use w1giv_core::vna::cal::{self, CalTerms, Scan};
use w1giv_core::vna::js::J;
use w1giv_core::vna::profiles::{self, MHZ, Profile, Sweep};
use w1giv_core::vna::rf;

const STANDARDS: [&str; 3] = ["open", "short", "load"];
const HOLD_REASON: &str = "the NanoVNA is measuring (it may be on the radio's coax)";

#[derive(Clone)]
struct Job {
    id: u64,
    kind: &'static str,
    label: String,
    started: String,
    finished: Option<String>,
    done: u64,
    total: usize,
    text: String,
    error: Option<String>,
    result: Option<Value>,
}

impl Job {
    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), json!(self.id));
        m.insert("kind".into(), json!(self.kind));
        m.insert("label".into(), json!(self.label));
        m.insert("started".into(), json!(self.started));
        m.insert("done".into(), json!(self.done));
        m.insert("total".into(), json!(self.total));
        m.insert("text".into(), json!(self.text));
        if let Some(r) = &self.result {
            m.insert("result".into(), r.clone());
        }
        if let Some(e) = &self.error {
            m.insert("error".into(), json!(e));
        }
        if let Some(f) = &self.finished {
            m.insert("finished".into(), json!(f));
        }
        Value::Object(m)
    }
}

/// Raw readings of the standards so far, per grid, for the calibration in progress.
struct Cal {
    grids: Vec<Sweep>,
    /// Held by a standard's job too: cancelled meanwhile, it still ends as it would have.
    raw: Arc<Mutex<HashMap<&'static str, HashMap<String, Scan>>>>,
}

#[derive(Default)]
struct S {
    job: Option<Job>,
    jobs: u64,
    cal: Option<Cal>,
    live_busy: bool,
}

#[derive(Default)]
pub struct VnaState {
    pub device: Device,
    s: Mutex<S>,
}

fn now() -> String {
    iso_from_ms(super::real_ms())
}

fn key(s: &Sweep) -> String {
    profiles::grid_key(s.start, s.stop, s.points)
}

fn describe(s: &Sweep) -> String {
    cal::describe_sweep(s.start, s.stop, s.points)
}

fn profile(app: &AppState, antenna: i64) -> R<Option<Profile>> {
    radio_profile(&db(app)?, antenna).map_err(Fail::Other)
}

fn terms(
    app: &AppState,
    sweep: (f64, f64, f64),
    f: &[f64],
) -> R<Option<(CalTerms, String, &'static str)>> {
    radio_terms(&db(app)?, sweep, f).map_err(Fail::Other)
}

fn idle(app: &AppState) -> R<()> {
    let s = lk(&app.radio.vna.s);
    if let Some(j) = s.job.as_ref().filter(|j| j.finished.is_none()) {
        return bad(format!("the NanoVNA is busy: {}", j.label));
    }
    if s.live_busy {
        return bad("the live view is using the NanoVNA");
    }
    Ok(())
}

/// None of our own jobs that key may hold a radio: the analyzer may be on its coax.
fn not_keying(app: &AppState) -> R<()> {
    if let Some(who) = super::keying(app) {
        return bad(format!(
            "{who} has the radio, which may be transmitting: wait for it to stop"
        ));
    }
    if !super::rig_set::morse_left(app).is_zero() {
        return bad("the radio may still be sending CW: wait for it, or press Stop");
    }
    Ok(())
}

fn not_transmitting(app: &AppState) -> R<()> {
    if app.radio.hub().is_some_and(|h| h.transmitting()) {
        return bad("WSJT-X is transmitting: wait for it to stop");
    }
    Ok(())
}

type Work = Box<dyn FnOnce(&Arc<AppState>) -> Result<Value, String> + Send>;

fn start_job(
    app: &Arc<AppState>,
    kind: &'static str,
    label: String,
    total: usize,
    first: String,
    work: Work,
) -> R<Value> {
    idle(app)?;
    not_transmitting(app)?;
    not_keying(app)?;
    let job = {
        let mut s = lk(&app.radio.vna.s);
        if s.job.as_ref().is_some_and(|j| j.finished.is_none()) || s.live_busy {
            return bad("the NanoVNA is busy");
        }
        s.jobs += 1;
        let job = Job {
            id: s.jobs,
            kind,
            label,
            started: now(),
            finished: None,
            done: 0,
            total,
            text: first,
            error: None,
            result: None,
        };
        s.job = Some(job.clone());
        job
    };
    if let Some(h) = app.radio.hub() {
        h.hold_tx(HOLD_REASON, 15 * 60_000);
    }
    // one that started between the first look and the hold
    if let Err(e) = not_keying(app) {
        lk(&app.radio.vna.s).job = None;
        if let Some(h) = app.radio.hub() {
            h.release_tx();
        }
        return Err(e);
    }
    let answer = job.json();
    let app = app.clone();
    std::thread::spawn(move || {
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&app)));
        let mut s = lk(&app.radio.vna.s);
        if let Some(j) = s.job.as_mut() {
            match got.unwrap_or_else(|_| Err("the job failed".into())) {
                Ok(v) => {
                    j.result = Some(v);
                    j.text = "done".into();
                }
                Err(e) => {
                    j.error = Some(e);
                    j.text = "failed".into();
                }
            }
            j.finished = Some(now());
        }
        drop(s);
        if let Some(h) = app.radio.hub() {
            h.release_tx();
        }
    });
    Ok(answer)
}

fn progress(app: &AppState, f: impl FnOnce(&mut Job)) {
    if let Some(j) = lk(&app.radio.vna.s).job.as_mut() {
        f(j);
    }
}

/// Grids the calibration covers: every sweep of the chosen antennas' profiles (all profiled antennas by default).
fn cal_grids(app: &AppState, antennas: &[i64]) -> R<Vec<Sweep>> {
    let ids = if antennas.is_empty() {
        let c = db(app)?;
        let mut q = c.prepare("SELECT antenna_id FROM vna_profiles")?;
        q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?
    } else {
        antennas.to_vec()
    };
    let mut grids: Vec<(String, Sweep)> = vec![];
    for id in ids {
        if let Some(p) = profile(app, id)? {
            for s in p.sweeps_of() {
                let k = key(&s);
                match grids.iter_mut().find(|g| g.0 == k) {
                    Some(g) => g.1 = s,
                    None => grids.push((k, s)),
                }
            }
        }
    }
    let mut out: Vec<Sweep> = grids.into_iter().map(|g| g.1).collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.stop.total_cmp(&b.stop)));
    Ok(out)
}

fn terms_json(t: &CalTerms) -> String {
    let list = |v: &[f64]| J::Arr(v.iter().map(|x| J::Num(*x)).collect());
    J::Obj(vec![
        ("f".into(), list(&t.f)),
        ("e00re".into(), list(&t.e00re)),
        ("e00im".into(), list(&t.e00im)),
        ("e11re".into(), list(&t.e11re)),
        ("e11im".into(), list(&t.e11im)),
        ("dere".into(), list(&t.dere)),
        ("deim".into(), list(&t.deim)),
    ])
    .text()
}

/// All three standards are in: check, solve, save, and read the LOAD again on every grid.
fn finish_cal(
    app: &Arc<AppState>,
    grids: &[Sweep],
    raw: &HashMap<&'static str, HashMap<String, Scan>>,
) -> Result<Value, String> {
    let dev = &app.radio.vna.device;
    let at = |std: &str, k: &str| {
        raw.get(std)
            .and_then(|m| m.get(k))
            .ok_or("a reading is missing".to_string())
    };
    let mut problems: Vec<(String, Vec<String>)> = vec![];
    for g in grids {
        let k = key(g);
        for p in cal::check_standards([at("open", &k)?, at("short", &k)?, at("load", &k)?]) {
            let w = describe(g);
            match problems.iter_mut().find(|x| x.0 == p) {
                Some(x) => x.1.push(w),
                None => problems.push((p, vec![w])),
            }
        }
    }
    let clear = || lk(&app.radio.vna.s).cal = None;
    if !problems.is_empty() {
        clear();
        let p: Vec<String> = problems
            .iter()
            .map(|(p, w)| format!("{p} ({})", w.join("; ")))
            .collect();
        return Ok(json!({ "standard": "load", "ok": false, "problems": p }));
    }
    let device = dev
        .info()
        .map_or(String::new(), |i| format!("{} {}", i.board, i.version));
    let t = now();
    let went = |e: Fail| e.message();
    let sql = |e: rusqlite::Error| e.to_string();
    {
        let _writing = crate::routes::write::WRITE_LOCK.blocking_lock();
        let c = db(app).map_err(went)?;
        for g in grids {
            let k = key(g);
            let solved = cal::solve_cal(at("open", &k)?, at("short", &k)?, at("load", &k)?);
            c.execute(
                "INSERT INTO vna_cal (grid, start, stop, points, terms, taken, device, reads, load_rl) VALUES (?,?,?,?,?,?,?,?,NULL) ON CONFLICT(grid) DO UPDATE SET start=excluded.start, stop=excluded.stop, points=excluded.points, terms=excluded.terms, taken=excluded.taken, device=excluded.device, reads=excluded.reads, load_rl=NULL",
                params![k, g.start, g.stop, g.points, terms_json(&solved), t, device, 3],
            )
            .map_err(sql)?;
        }
    }
    // the LOAD is still on: read it once more on every grid and correct it
    let mut worst = f64::INFINITY;
    for g in grids {
        progress(app, |j| {
            j.text = format!("checking the LOAD: {}", describe(g))
        });
        let again = dev.scan(g.start, g.stop, g.points, true, 1)?;
        let (tm, _, _) = terms(app, (g.start, g.stop, g.points), &again.f)
            .map_err(went)?
            .ok_or("the calibration is gone")?;
        let c = cal::correct(&again, &tm);
        let mut ms = rf::mags(&c.re, &c.im);
        ms.sort_by(f64::total_cmp);
        let i = (0.95 * (ms.len() as f64 - 1.0)).floor().max(0.0) as usize;
        let rl = rf::return_loss(ms.get(i).copied().unwrap_or(f64::NAN));
        db(app)
            .map_err(went)?
            .execute(
                "UPDATE vna_cal SET load_rl = ? WHERE grid = ?",
                params![rl, key(g)],
            )
            .map_err(sql)?;
        worst = worst.min(rl);
    }
    clear();
    Ok(
        json!({ "standard": "load", "ok": true, "problems": [], "loadRlDb": worst, "grids": grids.len() }),
    )
}

pub fn calibrate(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    let antennas: Vec<i64> = b
        .get("antennas")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(js_number)
                .filter(|n| n.fract() == 0.0 && *n > 0.0)
                .map(|n| n as i64)
                .collect()
        })
        .unwrap_or_default();
    let asked = b.get("standard").and_then(Value::as_str).unwrap_or("");
    let Some(std) = STANDARDS.into_iter().find(|s| *s == asked) else {
        return bad("standard: open, short or load");
    };
    let have = lk(&app.radio.vna.s).cal.is_some();
    if std == "open" || !have {
        if std != "open" {
            return bad("start with the OPEN standard");
        }
        let grids = cal_grids(app, &antennas)?;
        if grids.is_empty() {
            return bad("no antenna has a NanoVNA profile yet: pick a template for one first");
        }
        lk(&app.radio.vna.s).cal = Some(Cal {
            grids,
            raw: Arc::default(),
        });
    }
    let Some((grids, taken)) = lk(&app.radio.vna.s)
        .cal
        .as_ref()
        .map(|c| (c.grids.clone(), c.raw.clone()))
    else {
        return bad("start with the OPEN standard");
    };
    let total = grids.len();
    let first = format!(
        "{}: {}",
        std.to_uppercase(),
        grids.first().map_or_else(String::new, describe)
    );
    // three reads, combined by median: the NanoVNA's own spurs and an odd spike are thrown out
    let work: Work = Box::new(move |app| {
        let mut got = HashMap::new();
        for g in &grids {
            progress(app, |j| {
                j.text = format!("{}: {}", std.to_uppercase(), describe(g))
            });
            got.insert(
                key(g),
                app.radio
                    .vna
                    .device
                    .scan(g.start, g.stop, g.points, true, 3)?,
            );
            progress(app, |j| j.done += 1);
        }
        let raw = {
            let mut all = lk(&taken);
            all.insert(std, got);
            (std == "load" && all.contains_key("open") && all.contains_key("short"))
                .then(|| all.clone())
        };
        match raw {
            Some(raw) => finish_cal(app, &grids, &raw),
            None => {
                let next = match std {
                    "open" => Some("short"),
                    "short" => Some("load"),
                    _ => None,
                };
                Ok(json!({ "standard": std, "next": next }))
            }
        }
    });
    start_job(
        app,
        "calibrate",
        format!("calibrating: {}", std.to_uppercase()),
        total,
        first,
        work,
    )
}

pub fn cancel_cal(app: &AppState) -> R<Value> {
    lk(&app.radio.vna.s).cal = None;
    Ok(json!({ "ok": true }))
}

fn id_of(v: Option<&Value>) -> i64 {
    let n = v.map_or(f64::NAN, js_number);
    if n.fract() == 0.0 { n as i64 } else { -1 }
}

fn text_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => w1giv_core::rigs::stringify(v),
    }
}

/// How the reads of a sweep are combined, for the job's text.
fn how(average: f64) -> String {
    if average >= 3.0 {
        format!(", median of {}", ns(average))
    } else if average == 2.0 {
        ", average of 2".into()
    } else {
        String::new()
    }
}

pub fn measure(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    let antenna = id_of(b.get("antenna"));
    let location = text_of(b.get("location"));
    let note = jsutil::slice16(&text_of(b.get("note")), 0, 300);
    let Some(p) = profile(app, antenna)? else {
        return bad("this antenna has no NanoVNA profile yet");
    };
    let sweeps = p.sweeps_of();
    let mut missing = vec![];
    for s in &sweeps {
        let f: Vec<f64> = (0..s.points as usize)
            .map(|i| s.start + ((s.stop - s.start) * i as f64) / (s.points - 1.0).max(1.0))
            .collect();
        if terms(app, (s.start, s.stop, s.points), &f)?.is_none() {
            missing.push(s.name.clone());
        }
    }
    if !missing.is_empty() {
        return bad(format!(
            "calibrate first: no calibration covers {}",
            missing.join(", ")
        ));
    }
    let place = jsutil::slice16(&jsutil::trim(&location).to_lowercase(), 0, 30);
    let place = if place.is_empty() {
        p.location.clone()
    } else {
        place
    };
    let name = radio_antenna_name(&db(app)?, antenna)
        .map_err(Fail::Other)?
        .unwrap_or_else(|| "the antenna".into());
    let total = sweeps.len();
    let first = sweeps.first().map_or_else(
        || "starting".into(),
        |s| format!("{}: {}{}", s.name, describe(s), how(p.average)),
    );
    let work: Work = Box::new(move |app| {
        let dev = &app.radio.vna.device;
        let mut out = vec![];
        let mut used = vec![];
        for s in &sweeps {
            progress(app, |j| {
                j.text = format!("{}: {}{}", s.name, describe(s), how(p.average))
            });
            let raw = dev.scan(s.start, s.stop, s.points, true, p.average as usize)?;
            let (tm, when, how) = terms(app, (s.start, s.stop, s.points), &raw.f)
                .map_err(|e| e.message())?
                .ok_or_else(|| format!("sweep {} lost its calibration", s.name))?;
            used.push((
                s.name.clone(),
                J::Obj(vec![
                    ("when".into(), J::Str(when)),
                    ("how".into(), J::Str(how.into())),
                ]),
            ));
            out.push((s.name.clone(), cal::correct(&raw, &tm)));
            progress(app, |j| j.done += 1);
        }
        let device = dev.info().map_or_else(Vec::new, |i| {
            let mut m = vec![
                ("board".into(), J::Str(i.board)),
                ("firmware".into(), J::Str(i.version)),
            ];
            m.push(("port".into(), i.port.map_or(J::Null, J::Str)));
            m
        });
        let meta = J::Obj(vec![
            ("device".into(), J::Obj(device)),
            ("calibration".into(), J::Obj(used)),
            ("average".into(), J::Num(p.average)),
            ("vf".into(), J::Num(p.coax.vf)),
        ]);
        let _writing = crate::routes::write::WRITE_LOCK.blocking_lock();
        let c = db(app).map_err(|e| e.message())?;
        let saved = radio_save_scan(&c, antenna, &place, &note, meta, out).map_err(|e| e.1)?;
        let J::Obj(fields) = saved else {
            return Err("the scan was not saved".into());
        };
        let id = fields.into_iter().find(|f| f.0 == "id").map(|f| f.1);
        let Some(J::Num(id)) = id else {
            return Err("the scan was not saved".into());
        };
        Ok(json!({ "scanId": id }))
    });
    start_job(
        app,
        "measure",
        format!("measuring {name}"),
        total,
        first,
        work,
    )
}

/// One quick sweep for the live view.
pub fn live(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    let antenna = id_of(b.get("antenna"));
    {
        let s = lk(&app.radio.vna.s);
        if let Some(j) = s.job.as_ref().filter(|j| j.finished.is_none()) {
            return bad(format!("the NanoVNA is busy: {}", j.label));
        }
        if s.live_busy {
            return bad("a live sweep is already running");
        }
    }
    let p = match profile(app, antenna)? {
        Some(p) => p,
        None => profiles::hf_wire(),
    };
    let (start, stop, points) = match b.get("sweep").and_then(Value::as_str) {
        Some(name) => {
            let Some(s) = p.sweeps_of().into_iter().find(|s| s.name == name) else {
                return bad(format!("no sweep {name}"));
            };
            (s.start, s.stop, s.points.min(401.0))
        }
        None => {
            let n = |k: &str| b.get(k).map_or(f64::NAN, js_number);
            let (start, stop) = (n("start") * MHZ, n("stop") * MHZ);
            let points = jsutil::round(match b.get("points") {
                None | Some(Value::Null) => 201.0,
                Some(v) => js_number(v),
            });
            if !(start >= 10e3 && start < stop && stop <= 1500e6) {
                return bad("start and stop in MHz, 0.01 to 1500");
            }
            if !(11.0..=401.0).contains(&points) {
                return bad("points: 11 to 401");
            }
            (start, stop, points)
        }
    };
    not_transmitting(app)?;
    not_keying(app)?;
    {
        let mut s = lk(&app.radio.vna.s);
        if s.live_busy {
            return bad("a live sweep is already running");
        }
        s.live_busy = true;
    }
    struct Free<'a>(&'a AppState);
    impl Drop for Free<'_> {
        fn drop(&mut self) {
            lk(&self.0.radio.vna.s).live_busy = false;
        }
    }
    let _free = Free(app);
    // each frame renews the hold; it lapses 20 s after the live view stops
    if let Some(h) = app.radio.hub() {
        h.hold_tx(HOLD_REASON, 20_000);
    }
    // one that started between the first look and the hold
    not_keying(app)?;
    let raw = app
        .radio
        .vna
        .device
        .scan(start, stop, points, true, 1)
        .map_err(Fail::Bad)?;
    let t = terms(app, (start, stop, points), &raw.f)?;
    let (g, how) = match &t {
        Some((tm, _, how)) => (cal::correct(&raw, tm), Some(*how)),
        None => (raw, None),
    };
    let (re, im) = rf::renormalize(&g.re, &g.im, p.z0, 50.0);
    let swr: Vec<f64> = rf::mags(&re, &im)
        .into_iter()
        .map(rf::swr_from_mag)
        .collect();
    let mut i = 0;
    for k in 1..swr.len() {
        if swr[k] < swr[i] {
            i = k;
        }
    }
    let best = g.f.get(i).map(|f| json!({ "f": f / MHZ, "swr": swr[i] }));
    Ok(json!({
        "f": g.f.iter().map(|x| x / MHZ).collect::<Vec<_>>(),
        "swr": swr.iter().map(|x| jsutil::round(x * 1000.0) / 1000.0).collect::<Vec<_>>(),
        "best": best,
        "calibrated": how,
        "z0": p.z0,
        "markers": p.markers.iter().filter(|m| **m * MHZ >= start && **m * MHZ <= stop).collect::<Vec<_>>(),
    }))
}

pub fn status(app: &AppState) -> R<Value> {
    let c = db(app)?;
    let mut q = c.prepare("SELECT grid, start, stop, points, taken, device, load_rl FROM vna_cal ORDER BY start, stop")?;
    let rows: Vec<Value> = q
        .query_map([], |r| {
            let (start, stop): (f64, f64) = (r.get(1)?, r.get(2)?);
            let taken: String = r.get(4)?;
            let age = w1giv_core::adif::iso_ms(&taken).map(|t| (super::real_ms() - t) as f64 / 86_400_000.0);
            Ok(json!({
                "grid": r.get::<_, String>(0)?, "start": start / MHZ, "stop": stop / MHZ, "points": super::column(r.get_ref(3)?),
                "taken": taken, "ageDays": age, "device": r.get::<_, String>(5)?, "loadRlDb": r.get::<_, Option<f64>>(6)?,
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let v = &app.radio.vna;
    let s = lk(&v.s);
    let calibrating = s.cal.as_ref().map(|c| {
        let done: Vec<&str> = STANDARDS
            .into_iter()
            .filter(|x| lk(&c.raw).contains_key(x))
            .collect();
        json!({ "done": done, "grids": c.grids.len() })
    });
    let held = app.radio.hub().and_then(|h| h.held_reason(true));
    Ok(json!({
        "agent": v.device.agent_json(),
        "device": v.device.info_json(),
        "job": s.job.as_ref().map(Job::json),
        "live": s.live_busy,
        "calibrating": calibrating,
        "calibration": rows,
        "txHeld": held,
    }))
}

pub fn job(app: &AppState) -> Value {
    json!({ "job": lk(&app.radio.vna.s).job.as_ref().map(Job::json) })
}

/// The helper's long poll.
pub fn agent(app: &AppState, b: &Map<String, Value>) -> Value {
    let job = app.radio.vna.device.poll(
        b,
        super::env_ms(app, "W1GIV_VNA_POLL_MS", 20_000.0, 100.0),
        || app.radio.stopping(),
    );
    json!({ "job": job })
}

pub fn agent_result(app: &AppState, b: &Map<String, Value>) -> Value {
    let id = b.get("id").map_or(f64::NAN, js_number);
    json!({ "ok": app.radio.vna.device.result(id, b.get("outputs"), b.get("error")) })
}
