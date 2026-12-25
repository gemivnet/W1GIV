//! The tune jobs (`tune`, `tuner`, `keepUnkeying`, auto-tune and `tuneFeature` of `src/features/tune.ts`).

use super::rig_client::Link;
use super::rig_lease::{Lease, lk};
use super::rig_tune::{Ctl, Point, TuneAsk, Tuned, press_tuner, run_tune};
use super::rig_vfo::{read_live, says_receiving, unkey_confirmed};
use super::rig_watch::radio_on;
use super::{
    Done, Fail, JobLink, R, acquire, active_rig, bad, db, fresh_link, may_transmit, nap, real_ms,
    state_get, state_set, target,
};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::log::iso_from_ms;
use w1giv_core::privileges::{ClassSetting, LicenseClass, UNREADABLE_CLASS, class_setting};
use w1giv_core::qso::band_edges;
use w1giv_core::radio::{band_max_power, band_of_hz, on_phone, sweep_freqs};
use w1giv_core::rigs::js_number;

/// A tune carrier job on the air now.
struct Running {
    rig: i64,
    stopped: AtomicBool,
    done: Done,
}

#[derive(Default)]
pub struct TuneState {
    busy: AtomicBool,
    running: Mutex<Vec<Arc<Running>>>,
    /// Rigs whose carrier could not be switched off, until it is.
    stuck: Mutex<Vec<i64>>,
    /// Bumped to cancel a pending auto-tune.
    auto: AtomicU64,
}

impl TuneState {
    pub fn stuck(&self) -> Vec<i64> {
        lk(&self.stuck).clone()
    }

    pub fn cancel_auto(&self) {
        self.auto.fetch_add(1, Ordering::SeqCst);
    }
}

/// One tune at a time: freed when dropped.
struct Busy(Arc<AppState>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.radio.tune.busy.store(false, Ordering::SeqCst);
    }
}

fn busy(app: &Arc<AppState>) -> R<Busy> {
    if app.radio.tune.busy.swap(true, Ordering::SeqCst) {
        return bad(if app.radio.tune.stuck().is_empty() {
            "a tune is already running"
        } else {
            "the server is still switching off a tune carrier: wait until the radio answers, or switch it off"
        });
    }
    Ok(Busy(app.clone()))
}

/// Remember (or forget) that a tune carrier is on. Never stands in the way of switching it off.
fn marked(app: &AppState, v: &str) {
    if let Err(e) = state_set(app, "tune.keyed", v) {
        tracing::warn!("tune.keyed was not saved: {}", e.message());
    }
}

fn tell(app: &AppState, text: &str, level: &str) {
    tracing::warn!("{text}");
    if let Some(h) = app.radio.hub() {
        h.note(text, Some(level));
    }
}

/// Unkey on a connection of its own, read back; said when the radio does not confirm it.
fn take_off(app: &AppState, rig: i64) {
    match fresh_link(app, rig) {
        Ok(c) if unkey_confirmed(&c) => {}
        _ => {
            tracing::error!("the tune carrier on rig {rig} may still be on");
            tell(
                app,
                "The radio has not confirmed that the tune carrier is off. Check the radio.",
                "bad",
            );
        }
    }
}

/// Every tune carrier comes off: the unkey goes at once on a connection of its own, then the job is waited for (at most
/// `wait`).
pub fn stop_tunes(app: &Arc<AppState>, wait: Duration) {
    app.radio.tune.cancel_auto();
    let running = lk(&app.radio.tune.running).clone();
    let mut rigs: Vec<i64> = app.radio.tune.stuck();
    for r in &running {
        app.radio
            .gate
            .with(|| r.stopped.store(true, Ordering::SeqCst));
        rigs.push(r.rig);
    }
    let threads: Vec<_> = rigs
        .into_iter()
        .map(|rig| {
            let app = app.clone();
            std::thread::spawn(move || {
                take_off(&app, rig);
            })
        })
        .collect();
    for t in threads {
        let _ = t.join();
    }
    let end = Instant::now() + wait;
    for r in running {
        r.done.wait(end.saturating_duration_since(Instant::now()));
    }
}

const MAY_BE_ON: &str = "The radio did not confirm that a tune carrier is off, and it may still be transmitting. Switch it off at the radio. The site keeps trying to stop it.";

/// The link died with the carrier on. Keep trying on fresh connections, for as long as it takes, until the radio itself
/// says it is receiving; nothing else may use the rig meanwhile (the lease and the tune slot go with it).
fn keep_unkeying(
    app: &Arc<AppState>,
    rig: i64,
    lease: Option<Lease>,
    busy: Option<Busy>,
    at_start: bool,
) {
    {
        let mut s = lk(&app.radio.tune.stuck);
        if s.contains(&rig) {
            return;
        }
        s.push(rig);
    }
    if !at_start {
        tell(app, MAY_BE_ON, "bad");
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let (_lease, _busy) = (lease, busy);
        let mut look = at_start;
        let mut told = !at_start;
        loop {
            if app.radio.stopping() {
                return; // tune.keyed stays: the next start goes on trying
            }
            // the rig was removed, or is no longer run through rigctld: there is nothing to reach
            if target(&app, rig).is_ok_and(|t| t.is_none_or(|t| t.rigctld().is_none())) {
                break;
            }
            let job = JobLink::new(&app, rig);
            let mut quietly = false;
            let off = job.link().is_ok_and(|c| {
                // after a restart the radio may long be receiving: asked first, so nothing of WSJT-X's is cut
                if std::mem::take(&mut look) && says_receiving(&*c) {
                    quietly = true;
                    return true;
                }
                let went = match c.command("T 0") {
                    Ok(_) => true,
                    Err(e) => e.said_no(), // refused, not lost: ask anyway
                };
                went && says_receiving(&*c)
            });
            job.close();
            if quietly {
                break;
            }
            // after a restart: said once somebody can see it
            if !told && let Some(h) = app.radio.hub().filter(|h| h.status().is_some()) {
                h.note(MAY_BE_ON, Some("bad"));
                told = true;
            }
            if off {
                tell(
                    &app,
                    "The radio answers again and the tune carrier is off. Check its frequency and power before transmitting.",
                    "warn",
                );
                break;
            }
            nap(Duration::from_millis(1000), || app.radio.stopping());
        }
        marked(&app, "");
        lk(&app.radio.tune.stuck).retain(|r| *r != rig);
    });
}

/// At the start: the last run died in the middle of a tune, so its carrier may still be on.
pub fn resume_unkeying(app: &Arc<AppState>) {
    let left = state_get(app, "tune.keyed")
        .ok()
        .flatten()
        .map_or(0.0, |v| jsutil::number(&v));
    if left.fract() != 0.0 || left == 0.0 {
        return;
    }
    let rig = left as i64;
    if matches!(target(app, rig), Ok(None)) {
        return;
    }
    keep_unkeying(
        app,
        rig,
        acquire(app, rig, "the tune carrier").ok(),
        busy(app).ok(),
        true,
    );
}

/// The operator's license class: the one set in Settings, else what the FCC build says.
fn class_of(app: &AppState) -> R<Option<String>> {
    match class_setting(app.settings.get("W1GIV_LICENSE_CLASS").as_deref()) {
        // set, but to nothing we know: nobody can say where this station may transmit
        ClassSetting::Unreadable => bad(UNREADABLE_CLASS),
        ClassSetting::Set(set) => Ok(match set {
            LicenseClass::Technician => Some("Technician".into()),
            LicenseClass::General => Some("General".into()),
            LicenseClass::Advanced => Some("Advanced".into()),
            LicenseClass::Extra => Some("Amateur Extra".into()),
            LicenseClass::Other => None,
        }),
        ClassSetting::NotSet => Ok(fcc_class(app)),
    }
}

/// What the FCC license data on disk says, when there is any.
fn fcc_class(app: &AppState) -> Option<String> {
    let dir = app
        .settings
        .var("W1GIV_LICENSES_DIR")
        .map(jsutil::trim)
        .filter(|d| !d.is_empty())?;
    let stations = app.stations()?;
    let call = stations
        .first()?
        .callsign
        .split('/')
        .next()
        .filter(|c| !c.is_empty())?;
    crate::routes::lookup::fcc_license_class(dir, call)
}

struct Rig {
    id: i64,
    max: Option<f64>,
    model: String,
}

fn rig(app: &AppState) -> R<Rig> {
    let t = match active_rig(app)? {
        Some(id) => target(app, id)?,
        None => None,
    };
    let Some(t) = t else {
        return bad("no active rig");
    };
    Ok(Rig {
        id: t.id,
        max: t.max_power.filter(|m| *m != 0.0),
        model: t.model,
    })
}

fn halt_auto(app: &AppState) {
    if let Some(h) = app.radio.hub() {
        h.halt_auto();
    }
}

/// `POST /api/tune`. `seen` is the halt count when the request came in.
pub fn tune(app: &Arc<AppState>, b: &Map<String, Value>, seen: u64) -> R<Value> {
    let rig = rig(app)?;
    let Some(max) = rig.max else {
        return bad("set this rig's max power first, so watts can be turned into its power level");
    };
    let num = |k: &str, d: f64| match b.get(k) {
        None | Some(Value::Null) => d,
        Some(v) => js_number(v),
    };
    let watts = num("watts", 10.0);
    let most = 25f64.min(max);
    if !(watts >= 1.0 && watts <= most) {
        return bad(format!(
            "watts: 1 to {} (tuning needs little power)",
            ns(most)
        ));
    }
    let seconds = num("seconds", 3.0);
    if !(1.0..=10.0).contains(&seconds) {
        return bad("seconds: 1 to 10");
    }
    let mode = match b.get("mode") {
        None | Some(Value::Null) => "RTTY".into(),
        Some(v) => v
            .as_str()
            .map_or_else(|| w1giv_core::rigs::stringify(v), String::from)
            .to_uppercase(),
    };
    if !["RTTY", "FM", "AM"].contains(&mode.as_str()) {
        return bad("mode: RTTY, FM, AM");
    }
    let mut freqs = None;
    if b.contains_key("lo") || b.contains_key("hi") {
        let get = |k: &str| b.get(k).map_or(f64::NAN, js_number);
        let (lo, hi, n) = (get("lo"), get("hi"), num("points", 5.0));
        let band = band_of_hz(lo);
        let (true, Some(band)) = (lo > 100_000.0 && hi > lo && band == band_of_hz(hi), band) else {
            return bad("lo and hi: two frequencies in one band");
        };
        if !(n.fract() == 0.0 && (2.0..=9.0).contains(&n)) {
            return bad("points: 2 to 9");
        }
        if seconds > 4.0 {
            return bad("a sweep keys up to 4 seconds a point");
        }
        // keep the carrier (and its sidebands) off the band edges
        let e = band_edges(band);
        freqs = Some(sweep_freqs(
            e.map_or(lo, |e| lo.max(e.0 * 1e6 + 3000.0)),
            e.map_or(hi, |e| hi.min(e.1 * 1e6 - 3000.0)),
            n as usize,
        ));
    }
    may_transmit(app)?;
    radio_on(app, rig.id)?;
    let slot = busy(app)?;
    if let Some(why) = super::held_for_tune(app) {
        return bad(format!("transmitting is held: {why}"));
    }
    let lease = acquire(app, rig.id, "the tune carrier")?;
    // so WSJT-X does not key up in the middle
    halt_auto(app);
    let run = Arc::new(Running {
        rig: rig.id,
        stopped: AtomicBool::new(false),
        done: Done::default(),
    });
    lk(&app.radio.tune.running).push(run.clone());
    struct Ended(Arc<AppState>, Arc<Running>);
    impl Drop for Ended {
        fn drop(&mut self) {
            lk(&self.0.radio.tune.running).retain(|r| !Arc::ptr_eq(r, &self.1));
            self.1.done.set();
        }
    }
    let ended = Ended(app.clone(), run.clone());
    let job = JobLink::new(app, rig.id);
    let mut out = Tuned::default();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<()> {
        let c = job.link()?;
        marked(app, &rig.id.to_string()); // a server that dies now switches the carrier off when it starts again
        let hz = match &freqs {
            Some(f) => f[0],
            None => read_live(&*c)?.freq,
        };
        let top = band_max_power(&rig.model, Some(max), Some(hz)).unwrap_or(max);
        let class = class_of(app)?;
        let ask = TuneAsk {
            freqs: freqs.clone(),
            mode: &mode,
            level: jsutil::round((watts / top) * 1000.0) / 1000.0,
            seconds,
            watts,
            class: class.as_deref(),
            gain: super::rig_set::gain(app),
        };
        // the watchdog: the carrier comes off even if the job hangs
        let dog = Duration::from_millis(
            (freqs.as_ref().map_or(1, Vec::len) as f64 * (seconds + 3.0) * 1000.0 + 5000.0) as u64,
        );
        let (watched, a) = (run.clone(), app.clone());
        std::thread::spawn(move || {
            if !watched.done.wait(dog) {
                a.radio
                    .gate
                    .with(|| watched.stopped.store(true, Ordering::SeqCst));
                take_off(&a, watched.rig);
            }
        });
        let ctl = Ctl {
            gate: &app.radio.gate,
            seen,
            stopped: &run.stopped,
        };
        run_tune(&*c, &ask, &ctl, &mut out)
    }));
    job.close();
    drop(ended);
    if out.stuck {
        keep_unkeying(app, rig.id, Some(lease), Some(slot), false);
    } else {
        marked(app, "");
        drop((lease, slot));
    }
    match ran {
        Ok(r) => r?,
        Err(_) => return Err(Fail::Other("the tune failed".into())),
    }
    let at = iso_from_ms(real_ms());
    let f0 = out.points.first().map_or(0.0, |p| p.freq);
    let band = band_of_hz(f0).unwrap_or("").to_string();
    let points = Value::Array(out.points.iter().map(Point::json).collect());
    let mut r = Map::new();
    r.insert("at".into(), json!(at));
    r.insert("band".into(), json!(band));
    r.insert("mode".into(), json!(mode));
    r.insert("watts".into(), json!(watts));
    r.insert("points".into(), points.clone());
    r.insert("warnings".into(), json!(out.warnings));
    // a busy log must not turn a finished tune into an error
    if !band.is_empty() {
        let text = w1giv_core::rigs::stringify(&Value::Object(r.clone()));
        let saved = state_set(app, &format!("tune.{band}"), &text).and_then(|()| {
            db(app)?.execute(
                "INSERT OR REPLACE INTO perf_tune (at, band, mode, watts, points) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![w1giv_core::adif::iso_ms(&at), band.to_uppercase(), mode, watts, w1giv_core::rigs::stringify(&points)],
            )?;
            Ok(())
        });
        if let Err(e) = saved {
            out.warnings
                .push(format!("This reading was not saved: {}", e.message()));
            r.insert("warnings".into(), json!(out.warnings));
        }
    }
    Ok(Value::Object(r))
}

/// `POST /api/tune/tuner` and auto-tune.
pub fn tuner(app: &Arc<AppState>, seen: u64) -> R<Value> {
    let rig = rig(app)?;
    may_transmit(app)?;
    radio_on(app, rig.id)?;
    let slot = busy(app)?;
    if let Some(why) = super::held_for_tune(app) {
        return bad(format!("transmitting is held: {why}"));
    }
    let lease = acquire(app, rig.id, "the tuner")?;
    halt_auto(app);
    let run = Arc::new(Running {
        rig: rig.id,
        stopped: AtomicBool::new(false),
        done: Done::default(),
    });
    lk(&app.radio.tune.running).push(run.clone());
    let job = JobLink::new(app, rig.id);
    let stuck = std::cell::Cell::new(false);
    // a server that dies now switches the carrier off when it starts again
    marked(app, &rig.id.to_string());
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<_> {
        let c = job.link()?;
        let ctl = Ctl {
            gate: &app.radio.gate,
            seen,
            stopped: &run.stopped,
        };
        press_tuner(&*c, class_of(app)?.as_deref(), &ctl, &stuck)
    }));
    job.close();
    lk(&app.radio.tune.running).retain(|r| !Arc::ptr_eq(r, &run));
    run.done.set();
    // whatever the outcome: a carrier not confirmed off keeps the rig until it is
    if stuck.get() {
        keep_unkeying(app, rig.id, Some(lease), Some(slot), false);
    } else {
        marked(app, "");
    }
    let p = match got {
        Ok(p) => p?,
        Err(_) => return Err(Fail::Other("the tune failed".into())),
    };
    Ok(
        json!({ "at": iso_from_ms(real_ms()), "swr": p.swr, "fwd": p.fwd, "keyed": p.keyed, "warnings": p.warnings }),
    )
}

const AUTO_TUNE_BANDS: [&str; 10] = [
    "160M", "80M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M",
];

/// Never in WSPR or FST4W, whose band hopping runs unattended.
pub fn auto_tune_wanted(band: &str, mode: &str, on: bool) -> bool {
    let m = mode.to_uppercase();
    on && AUTO_TUNE_BANDS.contains(&band.to_uppercase().as_str())
        && !(m.starts_with("WSPR") || m.starts_with("FST4W"))
}

fn auto_on(app: &AppState) -> bool {
    state_get(app, "tune.auto").is_ok_and(|v| v.as_deref() != Some("0"))
}

pub fn get_auto(app: &AppState) -> R<Value> {
    Ok(json!({ "on": state_get(app, "tune.auto")?.as_deref() != Some("0") }))
}

pub fn set_auto(app: &AppState, b: &Value) -> R<Value> {
    let on = b.get("on") != Some(&Value::Bool(false));
    state_set(app, "tune.auto", if on { "1" } else { "0" })?;
    if !on {
        app.radio.tune.cancel_auto();
    }
    Ok(json!({ "on": on }))
}

/// WSJT-X moved to another band: press the radio's TUNE once the band has held for 3 s and nothing transmits. The hub
/// calls this (`bandListeners`); `band` is upper case.
pub fn band_changed(app: &Arc<AppState>, band: &str, mode: &str) {
    if !auto_tune_wanted(band, mode, auto_on(app)) {
        return;
    }
    let me = app.radio.tune.auto.fetch_add(1, Ordering::SeqCst) + 1;
    let seen = app.radio.gate.seen();
    let (app, band) = (app.clone(), band.to_string());
    let after = super::env_ms(&app, "W1GIV_AUTOTUNE_MS", 3000.0, 100.0);
    std::thread::spawn(move || {
        let current =
            || app.radio.tune.auto.load(Ordering::SeqCst) == me && app.radio.gate.seen() == seen;
        nap(after, || !current() || app.radio.stopping());
        if !current() || app.radio.stopping() {
            return;
        }
        let Some(h) = app.radio.hub() else { return };
        let Some(st) = h.status() else { return };
        if !band_of_hz(st.dial_hz).is_some_and(|b| b.eq_ignore_ascii_case(&band)) || st.transmitting
        {
            return;
        }
        let low = band.to_lowercase();
        // a voice frequency (a spot, a memory): a carrier there lands on somebody's contact
        if on_phone(st.dial_hz) {
            h.note(
                &format!(
                    "Not auto-tuned: {} MHz is a voice frequency. Press Tune when it is clear.",
                    jsutil::to_fixed(st.dial_hz / 1e6, 3)
                ),
                None,
            );
            return;
        }
        match tuner(&app, seen) {
            Ok(r) => {
                let still = r["warnings"].as_array().and_then(|w| {
                    let has = |t: &str| w.iter().filter_map(Value::as_str).find(|w| w.contains(t));
                    has("may still be transmitting").or_else(|| has("tuner was switched off"))
                });
                if let Some(still) = still {
                    h.note(&format!("Auto-tune on {low}: {still}."), Some("bad"));
                } else if r["keyed"] != true {
                    h.note(
                        &format!("Auto-tune on {low}: the radio did not transmit. Press Tune."),
                        Some("warn"),
                    );
                } else {
                    let swr = r["swr"].as_f64();
                    let s = swr.map_or(String::new(), |s| {
                        format!(": SWR {}", jsutil::to_fixed(s, 1))
                    });
                    h.note(
                        &format!("Auto-tuned on {low}{s}."),
                        swr.filter(|s| *s >= 2.0).map(|_| "warn"),
                    );
                }
            }
            Err(e) => h.note(
                &format!("Auto-tune on {low} failed: {}", e.message()),
                Some("warn"),
            ),
        }
    });
}
