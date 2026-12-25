//! What the link asks of the radio and does by itself on a clock: the 60 m power, the repeater shift, the SWR guard's
//! readings, the power boost, unkeying after a WSJT-X that died, and the receive filter. Every one reads or sets the radio
//! with no lock held, on a thread of its own, and brings the answer back under the lock.

use super::hub::{Hub, guarded};
use super::hub_answer::Effect;
use super::rig_lease::lk;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, Num};
use w1giv_core::radio::band_max_power;
use w1giv_core::wsjtx::boost::{Boost, RadioNow};
use w1giv_core::wsjtx::drive::{KeepWide, RigRead};
use w1giv_core::wsjtx::guards::{self, ActShift, OrphanStep, Reading};
use w1giv_core::wsjtx::slot::band_of;
use w1giv_core::wsjtx::status::swr_limits;

const BOOSTED: &str = "wsjtx.boosted";

impl Hub {
    pub(super) fn run(&self, fx: Vec<Effect>) {
        for f in fx {
            match f {
                Effect::RadioHalt { auto_only, done } => self.radio_halt(auto_only, done),
                Effect::BoostTick => {
                    if let Some(me) = self.me() {
                        me.job("boost", |h| h.boost_tick());
                    }
                }
                Effect::RecordTx(row) => {
                    let _ = self.logs.send(super::hub_log::Keep::Tx(row));
                }
                other => {
                    if let Some(me) = self.me() {
                        let (what, born, n) = match &other {
                            Effect::ProbePower(b) => ("power", *b, 0),
                            Effect::ReadShift(b) => ("shift", *b, 0),
                            Effect::ReadSwr { born, n, .. } => ("swr", *born, *n),
                            Effect::Raise { .. } => ("raise", 0, 0),
                            _ => ("a radio job", 0, 0),
                        };
                        // however the job ends, or if it never starts, nothing stays marked as under way
                        let free = Unmark(self.me(), what, born, n);
                        me.job(what, move |h| {
                            h.radio_effect(other);
                            free.done();
                        });
                    }
                }
            }
        }
    }

    /// The rest of a Halt: what keys the radio besides WSJT-X. Waits for nothing but the gate.
    fn radio_halt(&self, auto_only: bool, done: Option<std::sync::mpsc::Sender<super::Halting>>) {
        // "Stop auto TX" leaves what is on the air (CW, a tune): only a pending auto-tune is dropped
        if auto_only {
            super::halt_auto_only(&self.app);
            return;
        }
        // nothing asked earlier is keyed from here on; CW stops and unkeys run on their own, not waited for
        let halting = super::halt(&self.app);
        if let Some(done) = done {
            let _ = done.send(halting);
        }
    }

    /// A thread of its own for something that waits for the radio.
    pub(super) fn job(
        self: Arc<Self>,
        what: &'static str,
        f: impl FnOnce(&Arc<Hub>) + Send + 'static,
    ) {
        if self.stopped() {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("wsjtx-job".into())
            .spawn(move || {
                guarded(what, || {
                    self.fail_at(what);
                    self.pause_job(what);
                    f(&self);
                });
            });
        if let Err(e) = spawned {
            eprintln!("wsjtx: {what} did not start: {e}");
        }
    }

    fn active(&self) -> Option<i64> {
        super::active_rig(&self.app).ok().flatten()
    }

    fn radio_effect(self: &Arc<Self>, f: Effect) {
        let app = &self.app;
        match f {
            Effect::ProbePower(born) => {
                let rid = self.active();
                let watts = rid.and_then(|r| {
                    let st = super::rig_watch::watcher(app, r).touch(app);
                    online(&st).then(|| st["power"].as_f64()).flatten()
                });
                self.power_read(born, rid, watts);
            }
            Effect::ReadShift(born) => {
                let rid = self.active();
                let shift = rid.and_then(|r| {
                    let c = super::rig_watch::watcher(app, r).link(app).ok()?;
                    super::rig_vfo::read_shift(&*c)
                });
                self.shift_read(born, rid, shift);
            }
            Effect::ClearShift { born, rid } => {
                let mut ok = false;
                for n in 0..=guards::SHIFT_CLEAR_TRIES {
                    if n > 0 {
                        std::thread::sleep(Duration::from_millis(guards::SHIFT_CLEAR_WAIT_MS));
                    }
                    if self.stopped() {
                        return;
                    }
                    if super::rig_set::set_simplex(app, rid).is_ok() {
                        ok = true;
                        break;
                    }
                }
                self.shift_cleared(born, ok);
            }
            Effect::SetPower { rid, watts } => {
                let _ = self.set(rid, &[("power", json!(Num(watts)))]);
            }
            Effect::BandChanged {
                band,
                mode,
                me,
                seen,
            } => super::rig_tune_jobs::band_changed_at(app, &band, &mode, me, seen),
            Effect::ReadSwr { born, n, rid } => {
                let st = super::rig_watch::watcher(app, rid).touch(app);
                let reading = (st.is_object()).then(|| Reading {
                    online: online(&st),
                    ptt: st["ptt"].as_bool().unwrap_or(false),
                    swr: st["swr"].as_f64(),
                    fwd: st["fwd"].as_f64(),
                    alc: st["alc"].as_f64(),
                    power: st["power"].as_f64(),
                });
                self.swr_reading(born, n, reading);
            }
            Effect::Raise { born, reply } => {
                self.raise(born, reply);
                if reply {
                    self.with(|i, cx, _| i.raise_done(cx, born));
                }
            }
            Effect::BoostTick | Effect::RecordTx(_) | Effect::RadioHalt { .. } => {}
        }
    }

    fn set(&self, rid: i64, what: &[(&str, Value)]) -> bool {
        let body = what
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect();
        super::rig_set::set_rig(&self.app, rid, &body, None).is_ok()
    }

    pub(super) fn swr_reading(&self, born: u64, n: u64, reading: Option<Reading>) {
        self.with(|i, cx, _fx| {
            let Some(k) = i.by_born(born) else { return };
            let gain = i.env.gain;
            let slot = &mut i.slots[k];
            let Some(w) = slot.swr.as_mut().filter(|w| w.n == n) else {
                return;
            };
            w.reading = false;
            let acts = guards::swr_tick(
                &mut slot.inst,
                &mut w.guard,
                reading.as_ref(),
                w.limits,
                gain,
                cx.now,
            );
            if !acts.is_empty() {
                slot.swr = None;
                i.acts(cx, k, acts);
            }
        });
    }

    pub(super) fn power_read(&self, born: u64, rid: Option<i64>, watts: Option<f64>) {
        self.with(|i, cx, fx| {
            let Some(k) = i.by_born(born) else { return };
            let gain = i.env.gain;
            for a in guards::power_read(&mut i.slots[k].inst, rid, watts, gain, cx.now) {
                i.act60(cx, k, a, fx);
            }
        });
    }

    pub(super) fn shift_read(&self, born: u64, rid: Option<i64>, shift: Option<String>) {
        self.with(|i, cx, fx| {
            let Some(k) = i.by_born(born) else { return };
            let acts: Vec<ActShift> = guards::shift_read(&mut i.slots[k].inst, rid, shift, cx.now);
            for a in acts {
                i.act_shift(cx, k, a, fx);
            }
        });
    }

    pub(super) fn shift_cleared(&self, born: u64, ok: bool) {
        self.with(|i, cx, _| {
            let Some(k) = i.by_born(born) else { return };
            if ok {
                i.slots[k].inst.shift = Some("None".into());
            } else {
                i.note(
                    k,
                    cx.now,
                    guards::SHIFT_NOT_CLEARED,
                    Some(w1giv_core::wsjtx::types::Level::Bad),
                );
            }
        });
    }

    // ── the power boost ───────────────────────────────────────────────────────────────────────────────────────────

    /// From state `wsjtx.boosted`: one in force across a restart is put back.
    pub(super) fn restore_boost(&self) {
        let stored = super::state_get(&self.app, BOOSTED).ok().flatten();
        match Boost::restored(stored.as_deref()) {
            Ok(b) => lk(&self.inner).boost = b,
            Err(e) => eprintln!(
                "wsjtx: the stored power boost cannot be read ({e}): check the radio's power setting"
            ),
        }
    }

    fn save_boost(&self) -> bool {
        let v = lk(&self.inner).boost.stored();
        super::state_set(&self.app, BOOSTED, &v).is_ok()
    }

    fn radio_now(&self, rid: i64) -> Option<RadioNow> {
        let w = super::rig_watch::watcher(&self.app, rid);
        w.refresh(&self.app);
        let st = w.state();
        let hz = st["freq"].as_f64().unwrap_or(0.0);
        Some(RadioNow {
            online: online(&st),
            band: band_of(hz),
            hz,
            ptt: st["ptt"].as_bool().unwrap_or(false),
            watts: st["power"].as_f64(),
            level: st["powerLevel"].as_f64(),
        })
    }

    /// Raise the power for a report that has to be sent again.
    fn raise(&self, born: u64, replying: bool) {
        let app = &self.app;
        let rid = self.active();
        let Some((inst, sent, rid)) = self.with(|i, cx, _| {
            let k = i.by_born(born)?;
            let held = i.held_reason(cx, true).is_some() || i.gate(cx).is_some();
            let warn = swr_limits(i.env.swr.as_deref()).warn;
            let on = i.env.boost_on;
            if i.boost_busy
                || !i
                    .boost
                    .may_raise(&i.slots[k].inst, on, replying, held, warn, cx.now)
            {
                return None;
            }
            let inst = i.slots[k].inst.id.clone();
            let sent = i.boost.sent.get(&inst)?.clone();
            let rid = rid?;
            if app.radio.holder(rid).is_some() {
                return None;
            }
            i.boost_busy = true;
            Some((inst, sent, rid))
        }) else {
            return;
        };
        let _busy = BoostBusy(self);
        self.pause_at("raising");
        self.fail_at("raising");
        let read = self.radio_now(rid);
        let active = read.and_then(|r| {
            self.with(|i, cx, _| {
                let k = i.by_born(born)?;
                let held = i.held_reason(cx, true).is_some() || i.gate(cx).is_some();
                let due = i.boost.raise_due(&i.slots[k].inst, replying, held, cx.now);
                i.boost.raise(&inst, &sent, rid, &r, due, cx.now)
            })
        });
        if let Some(a) = active {
            // written down first: whatever happens next, the old power is known
            let kept = self.save_boost();
            self.pause_at("kept");
            let still = |h: &Hub| {
                lk(&h.inner)
                    .boost
                    .active
                    .as_ref()
                    .is_some_and(|x| x.at == a.at && x.inst == a.inst && x.end != Some(true))
            };
            // a Halt since it was written down: the radio is not touched
            let ok = kept && still(self) && self.set(rid, &[("power", json!(Num(a.to)))]);
            if ok && still(self) {
                self.with(|i, cx, _| {
                    if let Some(k) = i.by_born(born) {
                        i.note(k, cx.now, Boost::raised_note(&a), None);
                    }
                });
            } else if !ok {
                let mut i = lk(&self.inner);
                if let Some(x) = i.boost.active.as_mut().filter(|x| x.at == a.at) {
                    x.end = Some(true); // it keyed first, or the link dropped
                }
            }
        }
    }

    /// Once a second: puts the power back when the contact is over, trying again until the radio takes it.
    pub(super) fn boost_tick(&self) {
        let Some(a) = ({
            let now = self.now();
            let mut i = lk(&self.inner);
            let on = i.env.boost_on;
            let found = i.boost.active.as_ref().and_then(|a| i.find(&a.inst));
            let w1giv_over = {
                let super::hub_state::Inner { boost, slots, .. } = &mut *i;
                boost.over(found.map(|k| &slots[k].inst), on, now)
            };
            (w1giv_over && !i.boost_busy)
                .then(|| i.boost.active.clone())
                .flatten()
                .inspect(|_| i.boost_busy = true)
        }) else {
            return;
        };
        let _busy = BoostBusy(self);
        self.fail_at("putting back");
        self.put_back(&a);
    }

    fn put_back(&self, a: &w1giv_core::wsjtx::boost::Active) {
        let app = &self.app;
        if app.radio.holder(a.rid).is_some() {
            return;
        }
        let Ok(rig) = super::target(app, a.rid) else {
            return;
        };
        let Some(now) = self.radio_now(a.rid) else {
            return;
        };
        let watts = {
            let mut i = lk(&self.inner);
            if i.boost.active.as_ref().is_none_or(|x| x.at != a.at) {
                return;
            }
            let w = i.boost.restore(&now, |_, level, hz| {
                let r = rig.as_ref()?;
                let top = band_max_power(&r.model, r.max_power, Some(hz))?;
                Some((jsutil::round(level * top * 10.0) / 10.0).max(1.0))
            });
            drop(i);
            w
        };
        let Some(w) = watts else {
            // nothing to put back: the radio's knob or the 60 m rules decide now
            if lk(&self.inner).boost.active.is_none() {
                self.save_boost();
            }
            return;
        };
        if !self.set(a.rid, &[("power", json!(Num(w)))]) {
            return;
        }
        self.with(|i, cx, _| {
            if let Some(k) = i.find(&a.inst) {
                i.note(k, cx.now, Boost::restored_note(w), None);
            }
            if i.boost.active.as_ref().is_some_and(|x| x.at == a.at) {
                i.boost.done();
            }
        });
        self.save_boost();
    }

    // ── on a clock ────────────────────────────────────────────────────────────────────────────────────────────────

    /// WSJT-X went silent in the middle of a transmission: the radio is told to receive.
    pub(super) fn unkey_orphan_now(&self) -> bool {
        let app = &self.app;
        let listed: Vec<u64> = {
            let now = self.now();
            let mut i = lk(&self.inner);
            let mut out = vec![];
            for k in i.listed() {
                let born = i.slots[k].inst.born;
                let mut o = i.orphans.remove(&born).unwrap_or_default();
                if guards::orphan(&i.slots[k].inst, &mut o, now) {
                    out.push(born);
                }
                i.orphans.insert(born, o);
            }
            out
        };
        for born in listed {
            let Some(rid) = self.active() else { continue };
            let link = super::JobLink::new(app, rid);
            // the radio is out of reach: tried again in 5 s
            let Ok(c) = link.link() else { continue };
            let holder = app.radio.holder(rid);
            let ptt = match super::rig_vfo::read_ptt(&*c).as_deref() {
                Some("0") => Some(false),
                Some(_) => Some(true),
                None => None,
            };
            let step = {
                let mut i = lk(&self.inner);
                let o = i.orphans.entry(born).or_default();
                guards::orphan_read(o, holder.as_deref(), ptt)
            };
            let done = match step {
                OrphanStep::Next => None,
                OrphanStep::Done => Some(true),
                OrphanStep::Unkey => {
                    use super::rig_client::Link as _;
                    c.command("T 0").is_ok().then(|| {
                        self.with(|i, cx, _| {
                            if let Some(k) = i.by_born(born) {
                                guards::orphan_note(&mut i.slots[k].inst, cx.now);
                            }
                        });
                        true
                    })
                }
            };
            link.close();
            if let Some(d) = done {
                return d;
            }
        }
        false
    }

    /// Keep the receive filter wide while WSJT-X runs FT8 or FT4.
    fn keep_wide_now(&self) {
        let app = &self.app;
        let now = self.now();
        let Some(rid) = self.active() else { return };
        if app.radio.holder(rid).is_some() {
            return;
        }
        let find = |i: &super::hub_state::Inner| {
            i.listed().into_iter().find(|&k| {
                let x = &i.slots[k].inst;
                x.status.is_some() && now - x.last_seen < 15_000.0
            })
        };
        {
            let i = lk(&self.inner);
            if find(&i).is_none() || !i.keep_wide.due(now) {
                return;
            }
        }
        let st = super::rig_watch::watcher(app, rid).touch(app);
        let read = RigRead {
            online: online(&st),
            ptt: st["ptt"].as_bool().unwrap_or(false),
            mode: st["mode"].as_str().map(str::to_string),
            freq: st["freq"].as_f64(),
            passband: st["passband"].as_f64(),
        };
        let asked = {
            let mut i = lk(&self.inner);
            find(&i).and_then(|k| {
                let status = i.slots[k].inst.status.clone()?;
                let hz = i.keep_wide.step(Some(&status), &read, now)?;
                Some((i.slots[k].inst.born, hz, status.mode))
            })
        };
        let Some((born, hz, mode)) = asked else {
            return;
        };
        if self.set(
            rid,
            &[
                ("mode", json!("PKTUSB")),
                ("passband", json!(Num(w1giv_core::wsjtx::drive::DATA_HZ))),
            ],
        ) {
            self.with(|i, cx, _| {
                if let Some(k) = i.by_born(born) {
                    i.note(k, cx.now, KeepWide::note(hz, &mode), None);
                }
            });
        }
    }

    /// The boost every second, an orphan every 5 s, the receive filter every 10 s; each on a thread of its own, one at a
    /// time, so a radio that hangs holds up neither the others nor the link.
    pub(super) fn radio_loop(self: Arc<Self>) {
        let every = |ms: &str, d: f64| super::env_ms(&self.app, ms, d, 10.0);
        type Run = fn(&Arc<Hub>);
        let jobs: [(&'static str, Duration, Run); 3] = [
            ("boost", every("W1GIV_BOOST_TICK_MS", 1000.0), |h| {
                h.boost_tick()
            }),
            ("orphan", every("W1GIV_ORPHAN_EVERY_MS", 5000.0), |h| {
                h.unkey_orphan_now();
            }),
            ("filter", every("W1GIV_KEEPWIDE_EVERY_MS", 10_000.0), |h| {
                h.keep_wide_now()
            }),
        ];
        let busy: [Arc<AtomicBool>; 3] = Default::default();
        let mut last = [Instant::now(); 3];
        while !self.stopped() {
            std::thread::sleep(Duration::from_millis(50));
            for (n, (what, gap, run)) in jobs.iter().enumerate() {
                if last[n].elapsed() < *gap || busy[n].swap(true, Ordering::SeqCst) {
                    continue;
                }
                last[n] = Instant::now();
                let (flag, run) = (Free(busy[n].clone()), *run);
                self.clone().job(what, move |h| {
                    let _flag = flag;
                    run(h);
                });
            }
        }
    }
}

/// The boost is being looked at, until this goes.
struct BoostBusy<'a>(&'a Hub);
impl Drop for BoostBusy<'_> {
    fn drop(&mut self) {
        lk(&self.0.inner).boost_busy = false;
    }
}

/// A radio job's mark that it is under way (the hub, the job, the instance, the guard's number), taken off again if the
/// job did not bring its answer.
struct Unmark(Option<Arc<Hub>>, &'static str, u64, u64);
impl Unmark {
    fn done(mut self) {
        self.0 = None;
    }
}
impl Drop for Unmark {
    fn drop(&mut self) {
        let Some(hub) = self.0.take() else { return };
        let mut i = lk(&hub.inner);
        let Some(k) = i.by_born(self.2) else { return };
        let slot = &mut i.slots[k];
        match self.1 {
            "power" => slot.inst.power60_busy = false,
            "shift" => slot.inst.shift_busy = false,
            "swr" => {
                if let Some(w) = slot.swr.as_mut().filter(|w| w.n == self.3) {
                    w.reading = false;
                }
            }
            _ => {}
        }
    }
}

struct Free(Arc<AtomicBool>);
impl Drop for Free {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn online(st: &Value) -> bool {
    st["status"] == "online"
}
