//! The hub's side of each rule: what the TypeScript's methods do with a socket or a timer.

use super::log::{Log, entity_dxcc, needed_for, recent_grid, resolve_call};
use super::{Going, Job, Moving, Then, Waiting, World};
use serde_json::json;
use w1giv_core::jsutil::Num;
use w1giv_core::wsjtx::act::{Act, Outgoing, halt};
use w1giv_core::wsjtx::answer::{self, Answer, Disturb, MoveStep, MoveWait, SlotWait, WaitStep};
use w1giv_core::wsjtx::contact::{self, Decided, LateEnv, React};
use w1giv_core::wsjtx::cq;
use w1giv_core::wsjtx::cqrun::RunId;
use w1giv_core::wsjtx::decodes;
use w1giv_core::wsjtx::drive::{EnableFor, Restart, TxMove};
use w1giv_core::wsjtx::guards::{self, Act60, ActShift, Reading};
use w1giv_core::wsjtx::slot::band_of;
use w1giv_core::wsjtx::status;
use w1giv_core::wsjtx::text;
use w1giv_core::wsjtx::types::{Decode, DecodeOut, Status};

impl World {
    pub(super) fn fire(&mut self, t: super::Timer) {
        let k = t.k;
        match t.job {
            Job::Replay => {
                let id = self.slots[k].inst.id.clone();
                self.out
                    .push(super::codec_hex(&w1giv_core::wsjtx::codec::replay(&id)));
            }
            Job::EnableCheck { call, halts } => {
                let i = &self.slots[k].inst;
                if answer::may_press_enable(i, &call, halts, self.halts) {
                    self.enable_for = Some(EnableFor { born: i.born, call });
                    self.enable_at = Some(self.now);
                }
            }
            Job::Wait(mut w) => {
                let marks = self.marks();
                let inst = &self.slots[k].inst;
                let why =
                    w.go.disturb
                        .check(inst, marks)
                        .map(str::to_string)
                        .or_else(|| self.held.clone());
                match w.wait.step(inst, self.now, self.now, why.as_deref()) {
                    WaitStep::Wait => {
                        self.timer(100.0, k, Job::Wait(w));
                    }
                    WaitStep::Drop(why) => {
                        let name = answer::who(&w.go.d);
                        let now = self.now;
                        answer::dropped(&mut self.slots[k].inst, &name, &why, now);
                    }
                    WaitStep::Go => self.go(k, w.go),
                }
            }
            Job::Moved { df } => self.set_tx_df(k, df),
            Job::MoveStep(m) => self.move_step(k, *m),
            Job::ClearShift { rid } => {
                self.out.push(format!("clearShift {rid}"));
                self.slots[k].inst.shift = Some("None".into());
            }
            Job::CqAuto { d, call, decided } => self.cq_auto_go(k, &d, &call, decided),
            Job::Resend { then, auto } => {
                if !guards::halt_again_due(&then, &self.marks()) {
                    return;
                }
                for k in self.listed() {
                    if guards::still_on(&self.slots[k].inst, auto) {
                        self.acts(k, vec![halt(auto)]);
                    }
                }
            }
            Job::Swr => self.swr_tick(k),
        }
    }

    fn swr_tick(&mut self, k: usize) {
        // an interval: armed again before it runs, unless it stops itself
        let next = self.timer(1000.0, k, Job::Swr);
        let (now, gain) = (self.now, self.gain);
        let r = &self.reading;
        let reading = (r["status"] == "online").then(|| Reading {
            online: true,
            ptt: r["ptt"].as_bool().unwrap_or(false),
            swr: r["swr"].as_f64(),
            fwd: r["fwd"].as_f64(),
            alc: r["alc"].as_f64(),
            power: r["power"].as_f64(),
        });
        let slot = &mut self.slots[k];
        let Some((g, lim, id)) = &mut slot.swr else {
            return;
        };
        *id = next;
        let acts = guards::swr_tick(&mut slot.inst, g, reading.as_ref(), *lim, gain, now);
        if !acts.is_empty() {
            slot.swr = None;
            self.timers.retain(|t| t.n != next);
            self.acts(k, acts);
        }
    }

    pub(super) fn acts(&mut self, k: usize, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Send(o) => self.send(k, &o),
                Act::DropPress => {
                    self.enable_at = None;
                    self.enable_for = None;
                    self.move_ask = None;
                }
                Act::Answer(d) => self.answer(k, &d),
                Act::SendAnswer(d) => self.send_answer(k, &d),
                Act::CallCq { text, run } => self.call_cq(k, text, Some(run)),
                Act::Note { text, level } => {
                    let now = self.now;
                    self.slots[k].inst.note(now, text, level);
                }
            }
        }
    }

    /// Send what an answer holds, asking before each whether it still may.
    fn emit(&mut self, k: usize, mut a: Answer) {
        loop {
            let marks = self.marks();
            let Some(o) = a.next(&self.slots[k].inst, marks) else {
                break;
            };
            self.send(k, &o);
        }
        if let Some(call) = a.enable_watch {
            let halts = self.halts;
            self.timer(300.0, k, Job::EnableCheck { call, halts });
        }
    }

    fn answer(&mut self, k: usize, d: &DecodeOut) {
        let (marks, now) = (self.marks(), self.now);
        let a = answer::answer(&mut self.slots[k].inst, d, marks, now);
        self.emit(k, a);
    }

    fn start_move(&mut self, k: usize, df: f64, wait_ms: u64, then: Then) {
        self.out.push(format!("move {}", Num(df).0));
        match self.move_ms {
            Some(0.0) => self.set_tx_df(k, df),
            Some(ms) => {
                self.timer(ms, k, Job::Moved { df });
            }
            None => {}
        }
        let (marks, now) = (self.marks(), self.now);
        let inst = &self.slots[k].inst;
        let wait = MoveWait::start(inst, df, wait_ms, marks, now);
        self.order += 1;
        let ask = self.order;
        self.move_ask = Some((
            ask,
            TxMove {
                born: inst.born,
                df,
                at: now,
            },
        ));
        self.move_step(k, Moving { wait, ask, then });
    }

    fn move_step(&mut self, k: usize, m: Moving) {
        let marks = self.marks();
        match m.wait.step(&self.slots[k].inst, marks, self.now) {
            MoveStep::Wait => {
                self.timer(answer::MOVE_STEP_MS as f64, k, Job::MoveStep(Box::new(m)));
            }
            MoveStep::Done { undisturbed } => {
                if self.move_ask.as_ref().is_some_and(|a| a.0 == m.ask) {
                    self.move_ask = None;
                }
                match m.then {
                    Then::Answer(g) => self.moved_answer(k, *g),
                    Then::Cq {
                        text,
                        run,
                        spot,
                        helper,
                    } => self.finish_cq(k, &text, run, Some(spot), helper, undisturbed),
                }
            }
        }
    }

    fn go(&mut self, k: usize, g: Going) {
        let (marks, now) = (self.marks(), self.now);
        let (helper, hold) = (self.helper_on(), self.audio.hold);
        let i = &mut self.slots[k].inst;
        let disturbed = g.disturb.check(i, marks);
        if !answer::go_check(i, &g.d, disturbed, marks.replied_at, now) {
            return;
        }
        match answer::clear_spot(i, &g.d, g.ps, helper, hold, now) {
            Some(df) => self.start_move(k, df, answer::ANSWER_MOVE_MS, Then::Answer(Box::new(g))),
            None => self.moved_answer(k, g),
        }
    }

    fn moved_answer(&mut self, k: usize, g: Going) {
        let (marks, now) = (self.marks(), self.now);
        let i = &mut self.slots[k].inst;
        if let Some(why) = g.disturb.check(i, marks) {
            answer::dropped(i, &answer::who(&g.d), why, now);
            return;
        }
        self.answer(k, &g.d);
        self.answered_note(k, &g);
    }

    pub(super) fn send_answer(&mut self, k: usize, d: &DecodeOut) {
        let (marks, now) = (self.marks(), self.now);
        let i = &mut self.slots[k].inst;
        let disturb = Disturb::new(i, marks);
        let ps = i.status.as_ref().map_or(15.0, Status::period_s);
        let mode = i
            .status
            .as_ref()
            .map_or("", |s| s.mode.as_str())
            .to_string();
        let plan = answer::slot_plan(&d.utc, ps, now, &mode);
        let going = Going {
            d: d.clone(),
            disturb,
            ps,
            next: plan.next,
        };
        if !plan.wait {
            self.go(k, going);
            return;
        }
        let wait = SlotWait::start(i, d, ps, plan.into, now, now);
        self.timer(100.0, k, Job::Wait(Box::new(Waiting { wait, go: going })));
    }

    /// `run`: the CQ run calling again; None: the operator pressed Call CQ.
    pub(super) fn call_cq(&mut self, k: usize, text: String, run: Option<RunId>) {
        let (helper, now) = (self.helper_on(), self.now);
        match cq::cq_move(&self.slots[k].inst, helper, false, now) {
            Some(spot) => self.start_move(
                k,
                spot,
                answer::CQ_MOVE_MS,
                Then::Cq {
                    text,
                    run,
                    spot,
                    helper,
                },
            ),
            None => self.finish_cq(k, &text, run, None, helper, true),
        }
    }

    fn finish_cq(
        &mut self,
        k: usize,
        text: &str,
        run: Option<RunId>,
        spot: Option<f64>,
        helper: bool,
        undisturbed: bool,
    ) {
        let now = self.now;
        let i = &mut self.slots[k].inst;
        if undisturbed && run.is_none_or(|r| cq::still_calls(i, r)) {
            let sent = cq::send_cq(i, text, spot, helper, now);
            self.send(k, &sent.send);
            if sent.request_enable {
                self.enable_for = None;
                self.enable_at = Some(now);
            }
            let i = &mut self.slots[k].inst;
            match run {
                Some(_) => i.note(now, "Calling CQ again.", None),
                None => cq::start_run(i, text, now),
            }
        }
        if let Some(r) = run {
            cq::call_done(&mut self.slots[k].inst, r);
        }
    }

    pub(super) fn halt_all(&mut self, auto: bool) {
        let now = self.now;
        self.settle_times();
        self.halted_at = now;
        self.halts += 1;
        self.forget_future(now);
        self.restart.resume_cq = None;
        self.enable_at = None;
        self.enable_for = None;
        self.move_ask = None;
        let all = self.listed();
        for &k in &all {
            self.halted(k);
        }
        for ms in [400.0, 1200.0] {
            let job = Job::Resend {
                then: self.marks(),
                auto,
            };
            self.timer(ms, 0, job);
        }
        for k in all {
            self.send(k, &Outgoing::HaltTx { auto_only: auto });
        }
    }

    pub(super) fn job_took_radio(&mut self) {
        let now = self.now;
        self.settle_clock();
        self.job_at = now;
        self.halts += 1;
        self.forget_future(now);
        self.restart.resume_cq = None;
        self.enable_at = None;
        self.enable_for = None;
        self.move_ask = None;
        for k in self.listed() {
            guards::job_took_radio(&mut self.slots[k].inst, now);
        }
    }

    fn cq_auto_go(&mut self, k: usize, d: &Decode, call: &str, decided: Decided) {
        let (marks, now) = (self.marks(), self.now);
        let held = self.held.clone();
        let i = &mut self.slots[k].inst;
        let acts = contact::cq_auto_go(i, d, call, decided, marks, held.as_deref(), now);
        self.acts(k, acts);
    }

    pub(super) fn settle_clock(&mut self) {
        if self.settle_times() {
            self.halt_all(false);
        }
    }

    fn settle_times(&mut self) -> bool {
        let now = self.now;
        if now >= self.clock_at - guards::CLOCK_BACK_MS {
            self.clock_at = self.clock_at.max(now);
            return false;
        }
        self.clock_at = now;
        self.job_at = self.job_at.min(now);
        self.page_at = self.page_at.min(now); // all is halted: only a click goes on, and that is somebody there
        if self.hold_asked_at > now {
            self.hold_asked_at = f64::NEG_INFINITY;
        }
        for at in self.pins.values_mut() {
            *at = at.min(now);
        }
        for s in &mut self.slots {
            guards::clock_back(&mut s.inst, now);
        }
        true
    }

    fn forget_future(&mut self, now: f64) {
        if self.replied_at > now {
            self.replied_at = f64::NEG_INFINITY;
        }
        for s in &mut self.slots {
            guards::forget_future(&mut s.inst, now);
        }
    }

    pub(super) fn on_status(&mut self, k: usize, next: Status) {
        let now = self.now;
        let held = self.held.is_some();
        let job = status::DialJob {
            job: self.holder.as_deref().is_some_and(|h| {
                matches!(
                    h,
                    "the scanner"
                        | "the noise scan"
                        | "the Doppler tracker"
                        | "a memory write"
                        | "a memory read"
                )
            }) || self.freed_at.is_some_and(|f| now - f < 60_000.0),
            freed_ms: self.freed_at.map_or(f64::INFINITY, |f| now - f),
        };
        let tries = self.state.get("wsjtx.tries").map(String::as_str);
        let limit = status::tries_limit(tries);
        let first = status::first_tries(
            self.state.get("wsjtx.tries.first").map(String::as_str),
            tries,
        );
        let watts = (self.reading["status"] == "online")
            .then(|| self.reading["power"].as_f64())
            .flatten();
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
        self.acts(k, acts);
        if let Some((band, mode)) = band {
            self.out.push(format!("band {band} {mode}"));
        }
        if (next.tx_enabled || next.transmitting) && held {
            self.acts(k, vec![halt(false)]);
        }
        let mut probe = false;
        for a in guards::watch60(&mut self.slots[k].inst, &next, self.gain, now) {
            match a {
                Act60::Probe => probe = true,
                other => self.act60(k, other),
            }
        }
        let acts = guards::watch_privileges(&mut self.slots[k].inst, &next, self.cls, now);
        self.acts(k, acts);
        let mut read_shift = false;
        for a in guards::watch_shift(&mut self.slots[k].inst, &next, now) {
            match a {
                ActShift::Read => read_shift = true,
                ActShift::Do(a) => self.acts(k, vec![a]),
                ActShift::Clear { rid } => {
                    self.timer(0.0, k, Job::ClearShift { rid });
                }
            }
        }
        let acts = status::watch_stale(&mut self.slots[k].inst, &next, now);
        self.acts(k, acts);
        self.watch_tx(k, &next, watts);
        let acts = status::watch_tries(&mut self.slots[k].inst, &next, limit, first, now);
        self.acts(k, acts);
        if !next.transmitting {
            if let Some((_, _, id)) = self.slots[k].swr.take() {
                self.timers.retain(|t| t.n != id);
            }
        } else if self.slots[k].swr.is_none() {
            let g = guards::swr_start(&mut self.slots[k].inst, &next, now);
            // the limits are those of the start of the guard
            let lim = status::swr_limits(self.state.get("wsjtx.swr").map(String::as_str));
            let id = self.timer(1000.0, k, Job::Swr);
            self.slots[k].swr = Some((g, lim, id));
        }
        self.slots[k].inst.status = Some(next);
        // what the TypeScript waits for comes back once the status is in: the power, then the shift
        if probe {
            let (rid, w) = (self.power["rid"].as_i64(), self.power["watts"].as_f64());
            for a in guards::power_read(&mut self.slots[k].inst, rid, w, self.gain, now) {
                self.act60(k, a);
            }
        }
        if read_shift {
            let rid = self.shift["rid"].as_i64();
            let shift = self.shift["shift"].as_str().map(str::to_string);
            for a in guards::shift_read(&mut self.slots[k].inst, rid, shift, now) {
                match a {
                    ActShift::Read => {}
                    ActShift::Do(a) => self.acts(k, vec![a]),
                    ActShift::Clear { rid } => {
                        self.out.push(format!("clearShift {rid}"));
                        self.slots[k].inst.shift = Some("None".into());
                    }
                }
            }
        }
    }

    fn watch_tx(&mut self, k: usize, next: &Status, watts: Option<f64>) {
        let now = self.now;
        let tx = guards::watch_tx(&mut self.slots[k].inst, next, watts, self.restart.at, now);
        if let Some(r) = &tx.row {
            self.out.push(format!(
                "tx {}",
                json!({ "start": r.start, "end": r.end, "band": r.band, "freq": Num(r.freq), "mode": r.mode, "msg": r.msg,
                    "watts": r.watts.map(Num), "fwd": r.fwd.map(Num), "swr": r.swr.map(Num), "swrPeak": r.swr_peak.map(Num), "alc": r.alc.map(Num) })
            ));
        }
        if let Some(r) = tx.restart {
            self.restart = Restart {
                at: Some(now),
                sent: false,
                resume_cq: r.resume_cq,
                resume_run: r.resume_run,
                resume_band: r.resume_band,
            };
        }
        self.acts(k, tx.acts);
    }

    fn act60(&mut self, k: usize, a: Act60) {
        match a {
            Act60::Probe => {}
            Act60::SetPower { rid, watts } => self
                .out
                .push(format!("setRig {rid} {}", json!({ "power": Num(watts) }))),
            Act60::Do(a) => self.acts(k, vec![a]),
        }
    }

    pub(super) fn on_decode(&mut self, k: usize, mut d: Decode) {
        let now = self.now;
        if !d.dt.is_finite() {
            d.dt = 0.0;
        }
        let i = &mut self.slots[k].inst;
        let me = i
            .status
            .as_ref()
            .map_or_else(String::new, |s| s.de_call.clone());
        let p = text::parse_message(&d.message, &me);
        let band = i
            .status
            .as_ref()
            .map_or_else(String::new, |s| band_of(s.dial_hz));
        let call = p.call.clone().filter(|c| !c.is_empty());
        let needed = call
            .as_deref()
            .filter(|_| !band.is_empty())
            .and_then(needed_for);
        let utc = decodes::decode_utc(d.time_ms);
        let ent = call.as_deref().map(entity_dxcc).filter(|d| *d != 0.0);
        let dx = decodes::is_dx(ent, Some(291.0));
        let fresh = decodes::fresh(&d);
        if fresh && !d.low_confidence {
            i.watch_since.get_or_insert(now);
        }
        if fresh && !d.low_confidence && call.is_some() && !band.is_empty() {
            decodes::note_heard(i, &p, &band, &d, &utc, now);
        }
        let not_for_me = if p.cq {
            text::cq_not_for_me(&d.message, &me, resolve_call)
        } else {
            None
        };
        let qth = match call.as_deref().filter(|_| !band.is_empty()) {
            Some(c) => {
                decodes::qth_verdict(i, c, &band, p.grid.as_deref(), &d.message, needed, &Log)
            }
            None => decodes::Qth::default(),
        };
        let no_grid = call.as_deref().is_some_and(|c| {
            decodes::grid_unknown(i, c, p.grid.as_deref(), now, |c| recent_grid(c).is_some())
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
        self.react(k);
    }

    fn react(&mut self, k: usize) {
        let now = self.now;
        let env = LateEnv {
            stop_at: self.marks().stop_at,
            replied_at: self.replied_at,
            page_at: self.page_at,
            halts: self.halts,
            calls: self.calls,
            held: self.held.clone(),
        };
        match contact::react(&mut self.slots[k].inst, &env, now) {
            React::Nothing => {}
            React::Do(acts) => self.acts(k, acts),
            React::Reply { d, note, decided } => {
                // the made-up station has no boost: nothing to wait for
                let marks = self.marks();
                let held = self.held.as_deref();
                let i = &mut self.slots[k].inst;
                if let Some(a) = contact::reply_go(i, &d, note, decided, marks, held, now) {
                    self.emit(k, a);
                }
            }
            React::CqAnswer { d, call, decided } => {
                if self.cq_wait == 0.0 {
                    self.cq_auto_go(k, &d, &call, decided);
                } else {
                    self.timer(self.cq_wait, k, Job::CqAuto { d, call, decided });
                }
            }
        }
    }
}
