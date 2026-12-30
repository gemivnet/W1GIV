//! Satellite Doppler tracking over rigctld (`src/features/doppler.ts`): armed for one pass, it waits for AOS, follows
//! the downlink (and the uplink with split) until LOS, then puts the rig back unless the operator retuned it. It never
//! retunes while the rig transmits, and puts it back only once it says it is receiving.

use super::rig_client::{Link, RigErr};
use super::rig_lease::{Lease, lk};
use super::rig_scanner::receive_wait;
use super::rig_vfo::{
    Restored, Snap, Snapshot, believed, read_ptt, restore, snapshot, wait_receiving,
};
use super::{Done, JobLink, R, acquire, active_rig, bad, clock_ms, db, nap, quiet, target};
use crate::sats::{all_passes, load_tle, load_transmitters, observer};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use w1giv_core::jsutil::{self, number_to_string as ns, to_fixed};
use w1giv_core::log::iso_from_ms;
use w1giv_core::radio::parse_address;
use w1giv_core::rigs::js_number;
use w1giv_core::sats::{
    SatRec, Transmitter, doppler, look, primary_transmitter, sat_info, twoline2satrec,
};

const PTT_FAIL_LIMIT: u32 = 5;
const ARM_LEAD_MS: i64 = 15 * 60_000;
/// At the end the rig counts as untouched when VFO A is this close to the last frequency the tracker set.
const MOVED_HZ: f64 = 100.0;
const OWNER: &str = "the Doppler tracker";

fn rig_mode(m: Option<&str>, fallback: &str) -> String {
    let x = m.unwrap_or("").to_uppercase();
    if x.contains("FM") {
        "FM".into()
    } else if matches!(x.as_str(), "USB" | "LSB" | "CW") {
        x
    } else if x.contains("SSB") {
        "USB".into()
    } else {
        fallback.into()
    }
}

/// Retune only when the frequency moved by at least this much.
fn min_step(mode: &str) -> f64 {
    if mode == "FM" { 1000.0 } else { 20.0 }
}

/// Where an Earth station may transmit, in MHz: the segments of 47 CFR 97.209(b) from 17 m to 6 cm that satellites use (the
/// rule also lists 7.0 to 7.1 and 14.0 to 14.25 MHz), and the amateur band around each.
const UPLINKS: [(f64, f64, f64, f64); 9] = [
    (18.068, 18.168, 18.068, 18.168),
    (21.0, 21.45, 21.0, 21.45),
    (24.89, 24.99, 24.89, 24.99),
    (28.0, 29.7, 28.0, 29.7),
    (144.0, 146.0, 144.0, 148.0),
    (435.0, 438.0, 420.0, 450.0),
    (1260.0, 1270.0, 1240.0, 1300.0),
    (2400.0, 2450.0, 2390.0, 2450.0),
    (5650.0, 5670.0, 5650.0, 5925.0),
];
/// The most a satellite's speed shifts a frequency (8 km/s), and half the width of an FM signal: both must fit in the band.
const MOST_SHIFT: f64 = 2.7e-5;
const HALF_WIDTH_HZ: f64 = 8_000.0;

/// Whether the transmit VFO may be put there (the nominal frequency, as the satellite hears it). The list of
/// frequencies is a download anybody can propose changes to, and the operator only presses PTT.
fn uplink_ok(hz: f64) -> bool {
    let m = hz * MOST_SHIFT + HALF_WIDTH_HZ;
    UPLINKS.iter().any(|(lo, hi, from, to)| {
        (lo * 1e6..=hi * 1e6).contains(&hz) && hz - m >= from * 1e6 && hz + m <= to * 1e6
    })
}

/// The uplink CTCSS tone a transmitter description asks for: `/CTCSS\s*([\d.]+)\s*Hz/i`, 60 to 260 Hz.
fn uplink_tone(description: &str) -> Option<f64> {
    let low = description.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = low[from..].find("ctcss") {
        from += at + 5;
        let rest = low[from..].trim_start_matches(w1giv_core::rigs::is_space);
        let n: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if !n.is_empty()
            && rest[n.len()..]
                .trim_start_matches(w1giv_core::rigs::is_space)
                .starts_with("hz")
        {
            let hz = jsutil::number(&n);
            return (60.0..=260.0).contains(&hz).then_some(hz);
        }
    }
    None
}

#[derive(Debug, Clone)]
struct Side {
    nominal: f64,
    hz: f64,
    mode: Option<String>,
    set: Option<f64>,
}

impl Side {
    fn json(&self) -> Value {
        json!({ "nominalHz": self.nominal, "hz": self.hz, "mode": self.mode, "set": self.set })
    }
}

#[derive(Clone)]
struct Listen {
    hz: f64,
    mode: String,
    by: Option<String>,
}

struct Now {
    az: f64,
    el: f64,
    down: Option<Side>,
    up: Option<Side>,
    /// An uplink that is not set, for where it is.
    refused: Option<f64>,
    tone: Option<f64>,
}

const STEP_REFUSED: &str = "The rig refused the last step";

impl S {
    fn step_refused(&self) -> bool {
        (self.note.as_deref()).is_some_and(|n| n.starts_with(STEP_REFUSED))
    }

    /// No step of the uplink is refused any more: the note from before it is back.
    fn step_taken(&mut self) {
        if self.step_refused() {
            self.note = self.before.take();
        }
    }
}

struct S {
    status: &'static str,
    error: Option<String>,
    note: Option<String>,
    /// The note from before a refused step of the uplink, for when that is over.
    before: Option<String>,
    az: Option<f64>,
    el: Option<f64>,
    down: Option<Side>,
    up: Option<Side>,
    split: Option<bool>,
    offset: f64,
    updates: u64,
    last_at: Option<String>,
    tx: Option<bool>,
    restore: Option<Restored>,
    stop: bool,
}

struct SatData {
    version: String,
    rec: SatRec,
    info: Value,
    txs: Vec<Transmitter>,
}

pub struct Tracker {
    norad: i64,
    sat: String,
    pub rig: i64,
    aos: String,
    los: String,
    max_el: Value,
    interval: f64,
    link: Option<String>,
    listen: Option<Listen>,
    s: Mutex<S>,
    data: Mutex<Option<SatData>>,
    done: Done,
}

/// Why the run ends early.
enum End {
    /// stop() was asked for, so no further command goes out.
    Stopped,
    Rig(RigErr),
    Why(String),
}

impl From<RigErr> for End {
    fn from(e: RigErr) -> End {
        End::Rig(e)
    }
}

impl Tracker {
    pub fn json(&self) -> Value {
        let s = lk(&self.s);
        let mut m = Map::new();
        m.insert("norad".into(), json!(self.norad));
        m.insert("sat".into(), json!(self.sat));
        m.insert("rig".into(), json!(self.rig));
        m.insert("aos".into(), json!(self.aos));
        m.insert("los".into(), json!(self.los));
        m.insert("maxEl".into(), self.max_el.clone());
        m.insert("offsetHz".into(), json!(s.offset));
        m.insert("intervalS".into(), json!(self.interval));
        if let Some(l) = &self.link {
            m.insert("link".into(), json!(l));
        }
        m.insert("status".into(), json!(s.status));
        m.insert("az".into(), json!(s.az));
        m.insert("el".into(), json!(s.el));
        m.insert(
            "down".into(),
            s.down.as_ref().map_or(Value::Null, Side::json),
        );
        m.insert("up".into(), s.up.as_ref().map_or(Value::Null, Side::json));
        m.insert("split".into(), json!(s.split));
        m.insert("updates".into(), json!(s.updates));
        m.insert("lastAt".into(), json!(s.last_at));
        if let Some(l) = &self.listen {
            let mut o = Map::new();
            o.insert("hz".into(), json!(l.hz));
            o.insert("mode".into(), json!(l.mode));
            if let Some(by) = &l.by {
                o.insert("by".into(), json!(by));
            }
            m.insert("listen".into(), Value::Object(o));
        }
        if let Some(n) = &s.note {
            m.insert("note".into(), json!(n));
        }
        if let Some(t) = s.tx {
            m.insert("tx".into(), json!(t));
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
        matches!(lk(&self.s).status, "waiting" | "tracking")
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

    /// Move within the passband. Refused when it would take the uplink off the satellite segments: split stays right.
    pub fn set_offset(&self, app: &AppState, hz: &Value) -> R<()> {
        let n = js_number(hz);
        let n = if n.is_nan() { 0.0 } else { n };
        let n = jsutil::round(n).clamp(-100_000.0, 100_000.0);
        let now = clock_ms(app);
        let up = |off: Option<f64>| {
            off.map_or_else(|| self.compute(app, now), |o| self.compute_at(app, now, o))
                .is_some_and(|x| x.up.is_some())
        };
        if up(None) && !up(Some(n)) {
            return bad(format!(
                "an offset of {} Hz would move the uplink off the satellite band",
                ns(n)
            ));
        }
        lk(&self.s).offset = n;
        Ok(())
    }

    /// Frequencies for a moment; None when the elements or the observer are gone.
    fn compute(&self, app: &AppState, at: i64) -> Option<Now> {
        let off = lk(&self.s).offset;
        self.compute_at(app, at, off)
    }

    fn compute_at(&self, app: &AppState, at: i64, off: f64) -> Option<Now> {
        let c = db(app).ok()?;
        let version = format!(
            "{:?},{:?}",
            crate::sats::meta(&c, "tle_fetched"),
            crate::sats::meta(&c, "tx_fetched")
        );
        let mut data = lk(&self.data);
        if data.as_ref().is_none_or(|d| d.version != version) {
            let t = load_tle(&c)?.into_iter().find(|t| t.norad == self.norad)?;
            let txs = load_transmitters(&c)?.remove(&t.norad).unwrap_or_default();
            let info = sat_info(&t, &txs, &crate::sats::active(app))?;
            let rec = twoline2satrec(&t.line1, &t.line2);
            // the frequencies stay those of the pass as it was armed: a download in the middle of it must not move the
            // transmitter
            *data = Some(match data.take() {
                Some(d) => SatData { version, rec, ..d },
                None => SatData {
                    version,
                    rec,
                    info,
                    txs,
                },
            });
        }
        let d = data.as_mut()?;
        let (_, obs) = observer(app)??;
        let l = look(&mut d.rec, obs, at)?;
        if let Some(ls) = &self.listen {
            return Some(Now {
                az: l.az,
                el: l.el,
                down: Some(Side {
                    nominal: ls.hz,
                    hz: jsutil::round(doppler(ls.hz, l.range_rate, false)),
                    mode: Some(ls.mode.clone()),
                    set: None,
                }),
                up: None,
                refused: None,
                tone: None,
            });
        }
        let primary = d.info.get("primary");
        let followed = self.link.as_ref().and_then(|want| {
            d.info
                .get("also")?
                .as_array()?
                .iter()
                .find(|x| x["description"] == want.as_str())
        });
        let p = followed.or(primary);
        let invert = p.is_some_and(|p| p["invert"] == true);
        let linear = d.info["kind"] == "Linear";
        // an inverting linear transponder turns the sideband around: its uplink is LSB unless SatNOGS names a mode
        let inv_up = linear && invert;
        let raw_up: Option<String> = if inv_up {
            let t = if p == primary {
                primary_transmitter(&d.txs)
            } else {
                let low = p.and_then(|p| p["uplink"]["lowHz"].as_f64());
                d.txs
                    .iter()
                    .find(|x| x.uplink_low.is_some() && x.uplink_low.map(|n| n.0) == low)
            };
            t.and_then(|t| t.uplink_mode.clone())
        } else {
            None
        };
        let side = |name: &str, up: bool, shift: f64| -> Option<Side> {
            let s = p?.get(name).filter(|v| v.is_object())?;
            let hz = s["hz"].as_f64().unwrap_or(f64::NAN);
            let mode = if up && inv_up {
                rig_mode(raw_up.as_deref(), "LSB")
            } else {
                rig_mode(s["mode"].as_str(), if linear { "USB" } else { "FM" })
            };
            Some(Side {
                nominal: jsutil::round(hz + shift),
                hz: jsutil::round(doppler(hz + shift, l.range_rate, up)),
                mode: Some(mode),
                set: None,
            })
        };
        let has_up = p.is_some_and(|p| p.get("uplink").is_some_and(Value::is_object));
        let tone = has_up
            .then(|| uplink_tone(p.and_then(|p| p["description"].as_str()).unwrap_or("")))
            .flatten();
        let up = side("uplink", true, if invert { -off } else { off });
        let refused = up.as_ref().map(|u| u.nominal).filter(|n| !uplink_ok(*n));
        Some(Now {
            az: l.az,
            el: l.el,
            down: side("downlink", false, off),
            up: up.filter(|_| refused.is_none()),
            refused,
            tone,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn steps(
        &self,
        app: &AppState,
        c: &dyn Link,
        snap: &mut Option<Snapshot>,
        last_down: &mut f64,
        tone_on: &mut Option<String>,
    ) -> Result<(), End> {
        let mut last_up = 0.0;
        let mut mode_done = false;
        let mut up_done = false;
        let mut split_on = false;
        let mut ptt_fails = 0;
        let cmd = |x: &str| -> Result<w1giv_core::radio::Reply, End> {
            if self.stopping() {
                return Err(End::Stopped);
            }
            Ok(c.command(x)?)
        };
        while !self.stopping() {
            let now = clock_ms(app);
            if w1giv_core::adif::iso_ms(&self.los).is_some_and(|los| now > los + 30_000) {
                let mut s = lk(&self.s);
                s.status = "done";
                s.note = Some(format!(
                    "Pass over at {} UTC.",
                    jsutil::slice16(&self.los, 11, 16)
                ));
                return Ok(());
            }
            let here = self.compute(app, now);
            // aim half an interval ahead: the frequency is right in the middle of the interval
            let ahead = self.compute(app, now + (self.interval * 1000.0 / 2.0) as i64);
            let (Some(f), Some(here)) = (ahead, here) else {
                return Err(End::Why(
                    "lost the orbital elements or the station grid".into(),
                ));
            };
            {
                let mut s = lk(&self.s);
                s.az = Some(jsutil::round(here.az));
                s.el = Some(jsutil::round(here.el * 10.0) / 10.0);
                let keep = |new: Option<Side>, old: &Option<Side>| {
                    new.map(|n| Side {
                        set: old.as_ref().and_then(|o| o.set),
                        ..n
                    })
                };
                s.down = keep(f.down, &s.down);
                s.up = keep(f.up, &s.up);
            }
            if w1giv_core::adif::iso_ms(&self.aos).is_some_and(|aos| now < aos - 15_000) {
                lk(&self.s).status = "waiting";
                nap(Duration::from_millis(1000), || self.stopping());
                continue;
            }
            // what to put back is read at AOS, not at arm: the operator may have used the rig until now
            if snap.is_none() {
                // reading both VFOs switches between them: not while the radio is keyed, or may be
                let mut ptt = match cmd("t") {
                    Ok(r) => Some(
                        jsutil::trim(&r.value("PTT").map_or_else(|| r.first(), String::from))
                            .to_string(),
                    ),
                    Err(End::Rig(e)) if e.said_no() => None,
                    Err(End::Rig(e)) => {
                        return Err(End::Why(format!(
                            "could not read the rig before tracking, so nothing was changed: {}",
                            e.message
                        )));
                    }
                    Err(e) => return Err(e),
                };
                if ptt.as_deref() == Some("0") && !believed(c) {
                    ptt = Some("1".into());
                }
                if ptt.as_deref() != Some("0") {
                    match ptt {
                        None => {
                            ptt_fails += 1;
                            if ptt_fails >= PTT_FAIL_LIMIT {
                                return Err(End::Why(format!(
                                    "PTT could not be read {PTT_FAIL_LIMIT} times in a row, so tracking did not start"
                                )));
                            }
                        }
                        Some(_) => ptt_fails = 0,
                    }
                    lk(&self.s).tx = Some(ptt.is_some());
                    nap(Duration::from_millis(1000), || self.stopping());
                    continue;
                }
                ptt_fails = 0;
                *snap = Some(
                    snapshot(
                        c,
                        Snap {
                            vfo: true,
                            b: true,
                            memory: false,
                        },
                    )
                    .map_err(|e| {
                        End::Why(format!(
                            "could not read the rig before tracking, so nothing was changed: {}",
                            e.message
                        ))
                    })?,
                );
            }
            {
                let mut s = lk(&self.s);
                s.status = "tracking";
                if let Some(hz) = f.refused {
                    s.note = Some(format!(
                        "The uplink {} MHz is outside the segments for satellites (97.209), so it is not set. Do not transmit: the radio would send on the wrong frequency.",
                        to_fixed(hz / 1e6, 3)
                    ));
                } else if s
                    .note
                    .as_deref()
                    .is_some_and(|n| n.starts_with("The uplink "))
                {
                    s.note = None;
                }
            }
            let mut ptt_bad = false;
            let mut receiving = || -> Result<bool, End> {
                if self.stopping() {
                    return Err(End::Stopped);
                }
                let p = read_ptt(c);
                ptt_bad |= p.is_none();
                Ok(p.as_deref() == Some("0"))
            };
            let mut tx = !receiving()?;
            let (down, up, split) = {
                let s = lk(&self.s);
                (s.down.clone(), s.up.clone(), s.split)
            };
            if let Some(d) = down.filter(|d| {
                !tx && (d.hz - *last_down).abs() >= min_step(d.mode.as_deref().unwrap_or("FM"))
            }) {
                if receiving()? {
                    cmd(&format!("F {}", ns(d.hz)))?;
                    if let Some(m) = d.mode.as_ref().filter(|_| !mode_done)
                        && let Err(End::Stopped) = cmd(&format!("M {m} 0"))
                    {
                        return Err(End::Stopped);
                    }
                    *last_down = d.hz;
                    if let Some(side) = lk(&self.s).down.as_mut() {
                        side.set = Some(d.hz);
                    }
                } else {
                    tx = true;
                }
            }
            if up.as_ref().is_some_and(|u| {
                last_up != 0.0
                    && (u.hz - last_up).abs() < min_step(u.mode.as_deref().unwrap_or("FM"))
            }) {
                lk(&self.s).step_taken(); // the last one accepted is right again
            }
            if let Some(u) = up.filter(|u| {
                !tx && split != Some(false)
                    && (u.hz - last_up).abs() >= min_step(u.mode.as_deref().unwrap_or("FM"))
            }) {
                let sent = (|| -> Result<(), End> {
                    if !up_done {
                        cmd("S 1 VFOB")?;
                        split_on = true;
                        if let Some(m) = &u.mode
                            && let Err(End::Stopped) = cmd(&format!("X {m} 0"))
                        {
                            return Err(End::Stopped);
                        }
                        // FM repeaters such as SO-50 and the ISS open only on a CTCSS tone: set it on the transmit VFO
                        if let Some(tone) = f.tone.filter(|_| tone_on.is_none()) {
                            *tone_on = Some(String::new());
                            let set = (|| -> Result<(), End> {
                                cmd("V VFOB")?;
                                let was = cmd("\\get_func TONE")?.first();
                                *tone_on = Some(if was.is_empty() { "0".into() } else { was });
                                cmd(&format!(
                                    "\\set_ctcss_tone {}",
                                    ns(jsutil::round(tone * 10.0))
                                ))?;
                                cmd("\\set_func TONE 1")?;
                                Ok(())
                            })();
                            let out = match set {
                                Ok(()) => {
                                    lk(&self.s).note = Some(format!(
                                        "Uplink tone {} Hz set on the transmit VFO.",
                                        to_fixed(tone, 1)
                                    ));
                                    Ok(())
                                }
                                Err(End::Rig(e)) if e.said_no() => {
                                    lk(&self.s).note = Some(format!(
                                        "The rig did not take the {} Hz uplink tone; set it by hand.",
                                        to_fixed(tone, 1)
                                    ));
                                    Ok(())
                                }
                                Err(e) => Err(e),
                            };
                            let _ = c.command("V VFOA");
                            out?;
                        }
                        up_done = true;
                    }
                    if receiving()? {
                        cmd(&format!("I {}", ns(u.hz)))?;
                        let mut s = lk(&self.s);
                        s.split = Some(true);
                        last_up = u.hz;
                        s.step_taken();
                        if let Some(side) = s.up.as_mut() {
                            side.set = Some(u.hz);
                        }
                    } else {
                        tx = true;
                    }
                    Ok(())
                })();
                match sent {
                    Ok(()) => {}
                    Err(End::Rig(e)) if e.said_no() && last_up != 0.0 => {
                        // it took the uplink before: split stays on the last one, and the next step tries again
                        let mut s = lk(&self.s);
                        if !s.step_refused() {
                            s.before = s.note.take();
                        }
                        s.note = Some(format!(
                            "{STEP_REFUSED} of the uplink, so it is still on {} MHz. It is tried again.",
                            to_fixed(last_up / 1e6, 4)
                        ));
                    }
                    Err(End::Rig(e)) if e.said_no() => {
                        // in split with the old frequency on the transmit VFO: out of it again
                        let off = split_on.then(|| c.command("S 0 VFOA").is_ok());
                        let mut s = lk(&self.s);
                        s.split = Some(false);
                        s.note = Some(match off {
                            None => "The rig refused split, so only the downlink is tracked; set the uplink by hand.",
                            Some(true) => "The rig refused the uplink frequency, so split is off again and only the downlink is tracked; set the uplink by hand.",
                            Some(false) => "The rig refused the uplink frequency and stayed in split. Do not transmit: it would send on the old frequency of VFO B.",
                        }.into());
                    }
                    Err(e) => return Err(e),
                }
            }
            lk(&self.s).tx = Some(tx);
            if ptt_bad {
                ptt_fails += 1;
                if ptt_fails >= PTT_FAIL_LIMIT {
                    return Err(End::Why(format!(
                        "PTT could not be read {PTT_FAIL_LIMIT} times in a row, so tracking stopped (it never retunes without knowing the rig is receiving)"
                    )));
                }
            } else {
                ptt_fails = 0;
            }
            if !tx {
                mode_done = true;
                let mut s = lk(&self.s);
                s.updates += 1;
                s.last_at = Some(iso_from_ms(now));
            }
            nap(Duration::from_secs_f64(self.interval), || self.stopping());
        }
        Ok(())
    }

    fn run(&self, app: &Arc<AppState>, lease: Lease) {
        let job = JobLink::new(app, self.rig);
        let mut snap = None;
        let mut last_down = 0.0;
        let mut tone_on = None;
        let mut client = None;
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), End> {
            // the first retune of the pass takes WSJT-X off transmit; after that its dial only follows the shift
            quiet(app, self.rig).map_err(|e| End::Why(e.message()))?;
            let c = job.link().map_err(|e| End::Why(e.message()))?;
            client = Some(c.clone());
            self.steps(app, &*c, &mut snap, &mut last_down, &mut tone_on)
        }));
        let error = match got {
            Ok(Ok(())) | Ok(Err(End::Stopped)) => None,
            Ok(Err(End::Rig(e))) => Some(e.message),
            Ok(Err(End::Why(m))) => Some(m),
            Err(_) => Some("tracking failed".into()),
        };
        if let (Some(c), Some(snap)) = (client, snap) {
            let r = put_back(app, &*c, &snap, last_down, tone_on.as_deref());
            lk(&self.s).restore = Some(r);
        }
        job.close();
        drop(lease);
        {
            let mut s = lk(&self.s);
            s.step_taken();
            if error.is_some() {
                s.status = "error";
            } else if s.status != "done" {
                s.status = "stopped";
            }
            s.error = error;
            s.tx = Some(false);
        }
        self.done.set();
    }
}

/// The end of a run: tone off again, then the rig as found at AOS, unless the operator retuned it meanwhile.
fn put_back(
    app: &AppState,
    c: &dyn Link,
    snap: &Snapshot,
    last_down: f64,
    tone_on: Option<&str>,
) -> Restored {
    if !wait_receiving(c, receive_wait(app), Duration::from_millis(300)) {
        return Restored::failed(
            "the radio was transmitting (or PTT could not be read), so it was not put back: check the radio",
        );
    }
    let soft = |x: &str| {
        let _ = c.command(x);
    };
    if tone_on == Some("0") {
        soft("V VFOB");
        soft("\\set_func TONE 0");
        soft("V VFOA");
    }
    if last_down != 0.0 {
        let now = c
            .command("V VFOA")
            .and_then(|_| c.command("f"))
            .ok()
            .map(|r| jsutil::round(jsutil::number(&r.first())))
            .filter(|v| v.is_finite());
        if now.is_none_or(|n| (n - last_down).abs() > MOVED_HZ) {
            soft("S 0 VFOA");
            let at = now.filter(|n| *n != 0.0).map_or(String::new(), |n| {
                format!(" ({} MHz)", to_fixed(n / 1e6, 4))
            });
            return Restored {
                ok: true,
                warnings: vec![format!(
                    "The rig was retuned by hand during the pass{at}, so it was left there with split off."
                )],
            };
        }
    }
    restore(c, snap, true)
}

pub fn current(app: &AppState) -> Option<Arc<Tracker>> {
    lk(&app.radio.track).clone()
}

pub fn arm(app: &Arc<AppState>, b: &Map<String, Value>) -> R<Value> {
    let norad = b.get("norad").map_or(f64::NAN, js_number);
    let shown = b.get("norad").map_or("undefined".into(), |v| {
        v.as_str()
            .map_or_else(|| w1giv_core::rigs::stringify(v), String::from)
    });
    let c = db(app)?;
    let t = load_tle(&c)
        .unwrap_or_default()
        .into_iter()
        .find(|t| t.norad as f64 == norad);
    let Some(t) = t else {
        return bad(format!("no orbital elements for NORAD {shown}"));
    };
    let rig = match b.get("rig") {
        Some(v) => Some(js_number(v))
            .filter(|n| n.fract() == 0.0 && *n != 0.0)
            .map(|n| n as i64),
        None => active_rig(app)?,
    };
    let Some(rig) = rig else {
        return bad("no rig: set an active rig on the Rigs page");
    };
    let Some(tg) = target(app, rig)? else {
        return bad("no such rig");
    };
    if tg.control != "rigctld" {
        return bad("this rig is not computer controlled");
    }
    if parse_address(&tg.address).is_none() {
        return bad("set the rigctld address (the shack Pi) for this rig first");
    }
    let Some(Some((grid, obs))) = observer(app) else {
        return bad("no live station grid to compute passes from");
    };
    if jsutil::trim(&grid).len() < 6 {
        return bad(format!(
            "the station grid {grid} has only {} characters: a 4-character grid is up to 2 kHz off on 70 cm; set the 6-character grid in Station Profiles",
            jsutil::trim(&grid).len()
        ));
    }
    let now = clock_ms(app);
    // the pass in progress, else the next one (a specific AOS when the page sends it)
    let passes: Vec<_> = all_passes(app, &c, obs, 48.0, now - 30 * 60_000)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.norad == t.norad && w1giv_core::adif::iso_ms(&p.los).is_some_and(|l| l > now))
        .collect();
    let want = b
        .get("aos")
        .and_then(Value::as_str)
        .and_then(w1giv_core::adif::iso_ms);
    let p = want
        .and_then(|w| {
            passes
                .iter()
                .find(|p| w1giv_core::adif::iso_ms(&p.aos) == Some(w))
        })
        .or(passes.first());
    let Some(p) = p else {
        return bad("no pass of this satellite in the next two days");
    };
    let aos = w1giv_core::adif::iso_ms(&p.aos).unwrap_or(0);
    if aos - now > ARM_LEAD_MS {
        return bad(format!(
            "the {} pass rises at {} UTC; Doppler tracking can be armed from 15 minutes before AOS, so the rig stays yours until then",
            p.sat,
            jsutil::slice16(&p.aos, 11, 16)
        ));
    }
    let txs = load_transmitters(&c)
        .unwrap_or_default()
        .remove(&t.norad)
        .unwrap_or_default();
    let Some(info) = sat_info(&t, &txs, &crate::sats::active(app)) else {
        return Err(super::Fail::Other("Invalid time value".into()));
    };
    let name = info["sat"].as_str().unwrap_or("").to_string();
    // receive only on a frequency the page names (SSTV): an amateur satellite downlink on 2 m or 70 cm
    let listen_hz = b.get("listenHz").map(js_number);
    if let Some(h) = listen_hz
        && !(h.fract() == 0.0 && ((144e6..=148e6).contains(&h) || (420e6..=450e6).contains(&h)))
    {
        return bad("listenHz: a downlink in Hz, on 2 m or 70 cm");
    }
    let has = |k: &str| {
        info.get("primary")
            .and_then(|p| p.get(k))
            .is_some_and(Value::is_object)
    };
    if listen_hz.is_none() && !has("downlink") && !has("uplink") {
        return bad(format!("no frequencies known for {name}"));
    }
    let primary = info.get("primary").and_then(|p| p["description"].as_str());
    let follow = b
        .get("link")
        .and_then(Value::as_str)
        .filter(|l| !l.is_empty() && Some(*l) != primary)
        .map(String::from);
    if let Some(f) = &follow
        && !info
            .get("also")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| x["description"] == f.as_str()))
    {
        return bad(format!("{name} has no transponder called {f}"));
    }
    let _one = lk(&app.radio.arming);
    // re-arming: the previous tracker finishes (and puts its rig back) before the new one starts
    if let Some(prev) = current(app) {
        if prev.running() {
            prev.ask_stop();
        }
        if !prev.wait(Duration::from_secs(120)) {
            return bad("the last tracker is still finishing");
        }
    }
    if app.radio.stopping() {
        return bad("the server is stopping");
    }
    let lease = acquire(app, rig, OWNER)?;
    let interval = {
        let n = match b.get("intervalS") {
            None | Some(Value::Null) => 2.0,
            Some(v) => js_number(v),
        };
        let n = if n == 0.0 || n.is_nan() { 2.0 } else { n };
        n.clamp(1.0, 10.0)
    };
    let tr = Arc::new(Tracker {
        norad: t.norad,
        sat: name,
        rig,
        aos: iso_from_ms(aos),
        los: iso_from_ms(w1giv_core::adif::iso_ms(&p.los).unwrap_or(0)),
        max_el: serde_json::to_value(p.max_el).unwrap_or(Value::Null),
        interval,
        link: follow,
        listen: listen_hz.map(|hz| Listen {
            hz,
            mode: rig_mode(
                Some(b.get("listenMode").and_then(Value::as_str).unwrap_or("FM")),
                "FM",
            ),
            by: b
                .get("by")
                .and_then(Value::as_str)
                .map(|s| jsutil::slice16(s, 0, 20)),
        }),
        s: Mutex::new(S {
            status: "waiting",
            error: None,
            note: None,
            before: None,
            az: None,
            el: None,
            down: None,
            up: None,
            split: None,
            offset: 0.0,
            updates: 0,
            last_at: None,
            tx: None,
            restore: None,
            stop: false,
        }),
        data: Mutex::new(None),
        done: Done::default(),
    });
    *lk(&app.radio.track) = Some(tr.clone());
    let answer = tr.json();
    let app = app.clone();
    std::thread::spawn(move || tr.run(&app, lease));
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::uplink_ok;

    #[test]
    fn an_uplink_is_only_ever_an_amateur_satellite_one() {
        for hz in [145.99e6, 435.25e6, 438e6, 29.4e6, 21.3e6, 18.1e6, 1268e6] {
            assert!(uplink_ok(hz), "{hz}");
        }
        for hz in [
            121.5e6,
            156.8e6,
            155.1e6,
            162.55e6,
            440e6,
            432.15e6,
            438.01e6,
            146.94e6,
            1275e6,
            50.1e6,
            7.1e6,
            14.1e6,
            40.68e6,
            0.0,
            f64::NAN,
            f64::INFINITY,
            -1.0,
        ] {
            assert!(!uplink_ok(hz), "{hz}");
        }
    }
}
