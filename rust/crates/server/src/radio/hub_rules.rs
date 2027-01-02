//! What a packet changes: who is listed, a Status, a decode. The database is read before the lock is taken ([`Facts`])
//! and written after it is given up ([`Effect`], [`Note`]).

use super::hub_answer::{Effect, Job};
use super::hub_state::{Ctx, Inner, Slot, SwrWatch};
use std::net::SocketAddr;
use std::sync::Arc;
use w1giv_core::dxcc::Cty;
use w1giv_core::spots::Worked;
use w1giv_core::wsjtx::Parsed;
use w1giv_core::wsjtx::contact::{self, React};
use w1giv_core::wsjtx::cq;
use w1giv_core::wsjtx::decodes::{self, QthLog};
use w1giv_core::wsjtx::guards::{self, Act60, ActShift};
use w1giv_core::wsjtx::link;
use w1giv_core::wsjtx::status;
use w1giv_core::wsjtx::text::{self, Entity};
use w1giv_core::wsjtx::types::{Decode, DecodeOut, Instance, Status};

/// What a Status needs of the radio and the leases.
#[derive(Debug, Clone, Default)]
pub struct RadioFacts {
    /// The power set, when the watcher shows the radio online.
    pub watts: Option<f64>,
    pub holder: Option<String>,
    /// When a job that moves the dial last let go.
    pub freed_at: Option<f64>,
}

/// What a decode needs of the log, read before the lock.
pub struct Facts {
    /// What was worked, as last read. A log that cannot be read at all gives none, and then the notice cannot be
    /// read either, so nothing is sent ([`Inner::gate`]).
    pub marks: Arc<Worked>,
    /// The log could not be read for this one: it is listed, and nothing is answered by itself.
    pub unread: bool,
    pub cty: Arc<Cty>,
    pub me: String,
    pub band: String,
    /// The grid this call last sent (3 hours).
    pub recent_grid: Option<String>,
    /// Spotted on POTA now.
    pub pota: bool,
}

struct Qth<'a>(&'a Facts);
impl QthLog for Qth<'_> {
    fn pota_active(&self, _call: &str) -> bool {
        self.0.pota
    }
    fn recent_grid(&self, _call: &str) -> Option<String> {
        self.0.recent_grid.clone()
    }
    fn worked_from_here(&self, call: &str, band: &str, grid: Option<&str>, data: bool) -> bool {
        self.0
            .marks
            .worked_from(call, band, grid, data.then_some("DATA"))
    }
}

/// What a decode leaves to be kept.
pub struct Heard {
    pub at: f64,
    pub band: String,
    pub dial: f64,
    pub df: f64,
    pub mode: String,
    pub snr: f64,
    pub dt: f64,
    pub message: String,
    pub call: Option<String>,
    pub grid: Option<String>,
}

impl Inner {
    /// The instance a packet belongs to, made when a packet may start one. None: it is not for any.
    pub fn admit(&mut self, cx: &Ctx, m: &Parsed, from: SocketAddr) -> Option<usize> {
        let now = cx.now;
        let id = m.id().to_string();
        // nothing can be sent to port 0
        if id.is_empty() || !link::readable_id(&id) || from.port() == 0 {
            return None;
        }
        self.settle_clock(cx);
        self.evict(now);
        self.remember(&id, from, now);
        let address = from.ip().to_string();
        if self.pins.get(&id).is_some_and(|p| p.0 != address) {
            return None;
        }
        let k = match self.find(&id) {
            Some(k) => k,
            None => {
                let status = match m {
                    Parsed::Status { status, .. } => Some(status.as_ref()),
                    _ => None,
                };
                let close = matches!(m, Parsed::Close { .. });
                if !link::may_start(self.pins.contains_key(&id), close, status)
                    || !self.room(&address, now)
                {
                    return None;
                }
                let inst = Instance::new(&id, &address, from.port(), now);
                let born = inst.born;
                self.slots.push(Slot {
                    inst,
                    listed: true,
                    noted: 0,
                    swr: None,
                });
                self.crowd_note(&address, now);
                self.timer(500.0, born, Job::Replay);
                self.slots.len() - 1
            }
        };
        self.pins.insert(id, (address, now));
        self.last_heard = Some(w1giv_core::log::iso_from_ms(now as i64));
        self.slots[k].inst.port = from.port();
        self.slots[k].inst.last_seen = now;
        Some(k)
    }

    /// A second computer started to send as WSJT-X: the operator is told on every one, since one of them is not his.
    fn crowd_note(&mut self, address: &str, now: f64) {
        if !self.crowded(now) {
            return;
        }
        let text = format!(
            "Another computer ({address}) now also sends as WSJT-X. While two do, W1GIV does not press Enable Tx, tune by itself, call CQ again or report to PSK Reporter. If both are yours, name both addresses in W1GIV_WSJTX_ALLOW; if not, name only yours."
        );
        for k in self.listed() {
            self.note(
                k,
                now,
                text.clone(),
                Some(w1giv_core::wsjtx::types::Level::Warn),
            );
        }
    }

    pub fn evict(&mut self, now: f64) {
        for k in self.listed() {
            if link::forgotten(&self.slots[k].inst, now) {
                self.slots[k].listed = false;
            }
        }
        self.pins.retain(|_, p| now - p.1 <= link::PIN_MS);
        self.sweep();
    }

    /// Whether another instance fits, from this address. A silent one makes way; one that is being heard never does.
    fn room(&mut self, address: &str, now: f64) -> bool {
        let list: Vec<(String, String, f64)> = self
            .listed()
            .into_iter()
            .map(|k| {
                let i = &self.slots[k].inst;
                (i.id.clone(), i.address.clone(), i.last_seen)
            })
            .collect();
        let borrowed: Vec<(&str, &str, f64)> = list
            .iter()
            .map(|(a, b, c)| (a.as_str(), b.as_str(), *c))
            .collect();
        let (gone, ok) = link::make_room(&borrowed, address, now);
        for id in gone {
            if let Some(k) = self.find(&id) {
                self.slots[k].listed = false;
            }
        }
        ok
    }

    pub fn on_status(
        &mut self,
        cx: &Ctx,
        k: usize,
        next: Status,
        radio: &RadioFacts,
        fx: &mut Vec<Effect>,
    ) {
        let now = cx.now;
        let held = self.held_reason(cx, true).is_some();
        let env = self.env.clone();
        let job = status::DialJob {
            job: env.active.is_some()
                && (radio
                    .holder
                    .as_deref()
                    .is_some_and(|h| super::rig_lease::DIAL_JOBS.contains(&h))
                    || radio.freed_at.is_some_and(|f| now - f < 60_000.0)),
            freed_ms: radio
                .freed_at
                .filter(|_| env.active.is_some())
                .map_or(f64::INFINITY, |f| now - f),
        };
        let limit = status::tries_limit(env.tries.as_deref());
        let first = status::first_tries(env.tries_first.as_deref(), env.tries.as_deref());
        let restart_at = self.restart.at;
        let i = &mut self.slots[k].inst;
        if next.decoding || i.last_decode_at.is_none() {
            i.last_decode_at = Some(now);
        }
        status::status_edges(i, &next, now);
        let mut acts = cq::hand_stop(i, &next, now);
        acts.extend(cq::late_press(i, &next, now));
        if status::runs_send(i, &next) {
            acts.extend(cq::run_sends(i, &next, now));
        }
        status::record_tx_start(i, &next, now);
        let band = status::band_change(i, &next, job, now);
        self.acts(cx, k, acts);
        if let Some((band, mode)) = band.filter(|_| !self.crowded(now)) {
            let (me, seen) = (cx.app.radio.tune.ticket(), cx.app.radio.gate.seen());
            fx.push(Effect::BandChanged {
                band,
                mode,
                me,
                seen,
            });
        }
        if (next.tx_enabled || next.transmitting) && held {
            self.halt_on_status(cx, k);
        }
        let born = self.slots[k].inst.born;
        for a in guards::watch60(&mut self.slots[k].inst, &next, env.gain, now) {
            match a {
                Act60::Probe => fx.push(Effect::ProbePower(born)),
                other => self.act60(cx, k, other, fx),
            }
        }
        let acts = guards::watch_privileges(&mut self.slots[k].inst, &next, env.cls, now);
        self.acts(cx, k, acts);
        for a in guards::watch_shift(&mut self.slots[k].inst, &next, now) {
            self.act_shift(cx, k, a, fx);
        }
        let acts = status::watch_stale(&mut self.slots[k].inst, &next, now);
        self.acts(cx, k, acts);
        let tx = guards::watch_tx(&mut self.slots[k].inst, &next, radio.watts, restart_at, now);
        if let Some(r) = tx.row {
            fx.push(Effect::RecordTx(Box::new(r)));
        }
        if let Some(r) = tx.restart {
            self.restart = w1giv_core::wsjtx::drive::Restart {
                at: Some(now),
                sent: false,
                resume_cq: r.resume_cq,
                resume_run: r.resume_run,
                resume_band: r.resume_band,
            };
        }
        self.acts(cx, k, tx.acts);
        let acts = status::watch_tries(&mut self.slots[k].inst, &next, limit, first, now);
        self.acts(cx, k, acts);
        if !next.transmitting {
            self.slots[k].swr = None;
        } else if self.slots[k].swr.is_none()
            && let Some(rid) = env.active
        {
            let guard = guards::swr_start(&mut self.slots[k].inst, &next, now);
            let limits = status::swr_limits(env.swr.as_deref());
            let born = self.slots[k].inst.born;
            let n = self.order + 1;
            self.timer(1000.0, born, Job::Swr(n));
            self.slots[k].swr = Some(SwrWatch {
                guard,
                limits,
                n,
                rid,
                reading: false,
            });
        }
        let before = self.slots[k].inst.status.replace(next);
        let id = self.slots[k].inst.id.clone();
        if let Some(st) = self.slots[k].inst.status.clone() {
            self.boost_status(&id, born, before.as_ref(), &st, now, fx);
        }
    }

    fn boost_status(
        &mut self,
        id: &str,
        born: u64,
        before: Option<&Status>,
        st: &Status,
        now: f64,
        fx: &mut Vec<Effect>,
    ) {
        use w1giv_core::wsjtx::boost::BoostStep;
        match self.boost.on_status(id, before, st, now) {
            BoostStep::Nothing => {}
            BoostStep::Report { in_ms } => {
                if let Some(n) = self.boost_timer.remove(&born) {
                    self.timers.retain(|t| t.n != n);
                }
                if let Some(ms) = in_ms {
                    let n = self.timer(ms, born, Job::BoostRaise);
                    self.boost_timer.insert(born, n);
                }
            }
            BoostStep::Raise => fx.push(Effect::Raise { born, reply: false }),
        }
    }

    pub fn act60(&mut self, cx: &Ctx, k: usize, a: Act60, fx: &mut Vec<Effect>) {
        match a {
            Act60::Probe => fx.push(Effect::ProbePower(self.slots[k].inst.born)),
            Act60::SetPower { rid, watts } => fx.push(Effect::SetPower { rid, watts }),
            Act60::Do(a) => self.acts(cx, k, vec![a]),
        }
    }

    pub fn act_shift(&mut self, cx: &Ctx, k: usize, a: ActShift, fx: &mut Vec<Effect>) {
        let born = self.slots[k].inst.born;
        match a {
            ActShift::Read => fx.push(Effect::ReadShift(born)),
            ActShift::Do(a) => self.acts(cx, k, vec![a]),
            ActShift::Clear { rid } => fx.push(Effect::ClearShift { born, rid }),
        }
    }

    /// A decode as it arrives. Their 73 has been acted on already.
    pub fn on_decode(
        &mut self,
        cx: &Ctx,
        k: usize,
        mut d: Decode,
        facts: &Facts,
        fx: &mut Vec<Effect>,
    ) -> Option<Heard> {
        let now = cx.now;
        if !d.dt.is_finite() {
            d.dt = 0.0;
        }
        let env = self.env.clone();
        let i = &mut self.slots[k].inst;
        let p = text::parse_message(&d.message, &facts.me);
        let band = facts.band.clone();
        let call = p.call.clone().filter(|c| !c.is_empty());
        let needed = call.as_deref().filter(|_| !band.is_empty()).and_then(|c| {
            let mode = decodes::needed_mode(&d.mode, i.status.as_ref().map(|s| s.mode.as_str()));
            facts
                .marks
                .needed_call(c, &band, &mode, p.grid.as_deref().unwrap_or(""), &facts.cty)
        });
        let utc = decodes::decode_utc(d.time_ms);
        let ent = call
            .as_deref()
            .and_then(|c| facts.cty.resolve(c))
            .map(|r| r.dxcc)
            .filter(|d| *d != 0.0);
        let dx = decodes::is_dx(ent, env.home_dxcc);
        let fresh = decodes::fresh(&d);
        if fresh && !d.low_confidence {
            i.watch_since.get_or_insert(now);
        }
        let at = decodes::period_at(d.time_ms, now);
        let md = decodes::decode_md(&d.mode, i.status.as_ref().map(|s| s.mode.as_str()));
        let dial = i.status.as_ref().map_or(0.0, |s| s.dial_hz);
        let keep = (fresh && !d.low_confidence && !band.is_empty()).then(|| Heard {
            at,
            band: band.clone(),
            dial,
            df: d.df,
            mode: md,
            snr: f64::from(d.snr),
            dt: d.dt,
            message: d.message.clone(),
            call: p.call.clone(),
            grid: p.grid.clone(),
        });
        if fresh && !d.low_confidence && call.is_some() && !band.is_empty() {
            decodes::note_heard(i, &p, &band, &d, &utc, now);
        }
        let not_for_me = if p.cq {
            text::cq_not_for_me(&d.message, &facts.me, |c| {
                facts.cty.resolve(c).map(|r| Entity {
                    dxcc: r.dxcc as i64 as _,
                    cont: r.cont,
                })
            })
        } else {
            None
        };
        let qth = match call.as_deref().filter(|_| !band.is_empty()) {
            Some(c) => decodes::qth_verdict(
                i,
                c,
                &band,
                p.grid.as_deref(),
                &d.message,
                needed,
                &Qth(facts),
            ),
            None => decodes::Qth::default(),
        };
        let no_grid = call.as_deref().is_some_and(|c| {
            decodes::grid_unknown(i, c, p.grid.as_deref(), now, |_| {
                facts.recent_grid.is_some()
            })
        });
        self.seq += 1;
        decodes::push_decode(
            i,
            DecodeOut {
                d,
                seq: self.seq,
                utc,
                at: now,
                band: Some(band),
                cq: p.cq,
                call: p.call.clone(),
                grid: p.grid.clone(),
                to_me: p.to_me,
                needed: needed.map(str::to_string),
                dx: Some(dx),
                dxcc: ent,
                not_for_me,
                wspr: None,
                dupe: qth.dupe,
                moved: qth.moved,
                no_grid,
            },
        );
        // nobody knows who was worked: nothing is answered by itself
        if !facts.unread {
            self.react(cx, k, fx);
        }
        keep
    }

    fn react(&mut self, cx: &Ctx, k: usize, fx: &mut Vec<Effect>) {
        let env = self.late_env(cx);
        match contact::react(&mut self.slots[k].inst, &env, cx.now) {
            React::Nothing => {}
            React::Do(acts) => self.acts(cx, k, acts),
            React::Reply { d, note, decided } => {
                // a Reply keys at once, so the power has to be up before it; a slow radio does not hold it up for long
                let on = self.env.boost_on;
                let warn = status::swr_limits(self.env.swr.as_deref()).warn;
                let held = env.held.is_some();
                if self
                    .boost
                    .may_raise(&self.slots[k].inst, on, true, held, warn, cx.now)
                    && !self.boost_busy
                {
                    let born = self.slots[k].inst.born;
                    self.timer(
                        // a test makes the wait endless, to see that the raise ends it
                        super::env_ms(
                            cx.app,
                            "W1GIV_BOOST_WAIT_MS",
                            contact::BOOST_WAIT_MS as f64,
                            1.0,
                        )
                        .as_secs_f64()
                            * 1000.0,
                        born,
                        Job::ReplyGo { d, note, decided },
                    );
                    fx.push(Effect::Raise { born, reply: true });
                } else {
                    self.reply_go(cx, k, &d, note, decided);
                }
            }
            React::CqAnswer { d, call, decided } => {
                if contact::CQ_WAIT_MS == 0 {
                    let marks = self.marks();
                    let acts = contact::cq_auto_go(
                        &mut self.slots[k].inst,
                        &d,
                        &call,
                        decided,
                        marks,
                        env.held.as_deref(),
                        cx.now,
                    );
                    self.acts(cx, k, acts);
                } else {
                    let born = self.slots[k].inst.born;
                    self.timer(
                        contact::CQ_WAIT_MS as f64,
                        born,
                        Job::CqAuto { d, call, decided },
                    );
                }
            }
        }
    }

    /// The other packets.
    pub fn on_other(&mut self, cx: &Ctx, k: usize, m: Parsed) {
        match m {
            Parsed::Heartbeat { version, .. } => self.slots[k].inst.version = version,
            Parsed::Clear { .. } => self.slots[k].inst.decodes.clear(),
            Parsed::Close { .. } => self.slots[k].listed = false,
            Parsed::Wspr { wspr, .. } => {
                self.seq += 1;
                let seq = self.seq;
                let i = &mut self.slots[k].inst;
                let dial = i.status.as_ref().map_or(0.0, |s| s.dial_hz);
                let line = decodes::wspr_line(&wspr, dial, seq, cx.now);
                decodes::push_decode(i, line);
            }
            _ => {}
        }
    }
}
