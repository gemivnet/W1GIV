//! Everything that is planned and then happens: answering (with its waits for a slot and for the Tx frequency), calling
//! CQ, Halt and a job taking the radio, and the timers. The order is that of the TypeScript `Hub`; whether anything may
//! go out is the core's and [`Inner::send`]'s.

use super::hub_state::{CROWDED, CqWait, Ctx, Inner};
use serde_json::{Value, json};
use std::sync::mpsc::Sender;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::wsjtx::act::{Act, Outgoing, halt};
use w1giv_core::wsjtx::answer::{
    self, Answer, Click, Disturb, Marks, MoveStep, MoveWait, SlotWait, WaitStep,
};
use w1giv_core::wsjtx::contact::{self, Decided, LateEnv};
use w1giv_core::wsjtx::cq::{self, CqEnv, QueueEnv};
use w1giv_core::wsjtx::cqrun::RunId;
use w1giv_core::wsjtx::decodes;
use w1giv_core::wsjtx::drive::{EnableFor, TxMove};
use w1giv_core::wsjtx::guards;
use w1giv_core::wsjtx::types::{Decode, DecodeOut, Status};

/// What is to be done with no lock held: threads of their own, and the database.
#[derive(Debug)]
pub enum Effect {
    /// Read the power set on the radio (60 m).
    ProbePower(u64),
    ReadShift(u64),
    ClearShift {
        born: u64,
        rid: i64,
    },
    SetPower {
        rid: i64,
        watts: f64,
    },
    BandChanged {
        band: String,
        mode: String,
        me: u64,
        seen: u64,
    },
    /// One reading for the SWR guard number `n`.
    ReadSwr {
        born: u64,
        n: u64,
        rid: i64,
    },
    /// A transmission that ended, for perf_tx.
    RecordTx(Box<w1giv_core::wsjtx::guards::TxRow>),
    /// Read the radio and raise the power for a repeat; `reply`: a reply waits for this.
    Raise {
        born: u64,
        reply: bool,
    },
    /// The boost changed (a Halt): look at it now.
    BoostTick,
    /// A Halt or Stop: nothing asked for earlier is keyed any more. Unless it is "Stop auto TX" (`auto_only`), CW and
    /// tune carriers stop too. `done` is told how that ended.
    RadioHalt {
        auto_only: bool,
        done: Option<Sender<super::Halting>>,
    },
}

pub enum Job {
    Replay,
    EnableCheck {
        call: String,
        halts: u64,
    },
    Wait(Box<Waiting>),
    MoveStep(Box<Moving>),
    CqAuto {
        d: Box<Decode>,
        call: String,
        decided: Decided,
    },
    /// A Reply that waits for the power to be up, but not for long.
    ReplyGo {
        d: Box<DecodeOut>,
        note: String,
        decided: Decided,
    },
    Resend {
        then: Marks,
        auto: bool,
    },
    Swr(u64),
    /// The boost's timer: the last moment before our next slot.
    BoostRaise,
}

impl Job {
    /// Must happen on time whatever the log is doing.
    pub fn safety(&self) -> bool {
        matches!(self, Job::Resend { .. } | Job::Swr(_))
    }
}

pub struct Waiting {
    pub wait: SlotWait,
    pub go: Going,
}

/// An answer on its way.
pub struct Going {
    pub d: DecodeOut,
    pub disturb: Disturb,
    pub ps: f64,
    pub next: bool,
    /// The click that waits for it.
    pub done: Option<Sender<Result<(), String>>>,
}

pub struct Moving {
    pub wait: MoveWait,
    pub ask: u64,
    pub then: Then,
}

/// What a move of the Tx frequency is for.
pub enum Then {
    Answer(Box<Going>),
    Cq {
        text: String,
        run: Option<RunId>,
        spot: f64,
        helper: bool,
        /// The click that waits for it: what the page is told, or None when something else came first.
        done: Option<Sender<Called>>,
    },
}

/// What a clicked CQ came to: what the page is told (None: something else came first), or why it could not be sent.
pub type Called = Result<Option<Value>, String>;

impl Inner {
    pub fn fire(&mut self, cx: &Ctx, born: u64, job: Job, fx: &mut Vec<Effect>) {
        let Some(k) = self.by_born(born) else {
            // a timer of no instance (the repeats of a Halt)
            if let Job::Resend { then, auto } = job {
                self.resend(cx, &then, auto);
            }
            return;
        };
        match job {
            Job::Replay => {
                let bytes = w1giv_core::wsjtx::codec::replay(&self.slots[k].inst.id);
                if let Err(e) = self.send_bytes(k, &bytes) {
                    eprintln!("wsjtx: {e}");
                }
            }
            Job::EnableCheck { call, halts } => {
                let i = &self.slots[k].inst;
                if answer::may_press_enable(i, &call, halts, self.halts) {
                    self.enable_for = Some(EnableFor { born: i.born, call });
                    self.enable_at = Some(cx.now);
                }
            }
            Job::Wait(mut w) => {
                let marks = self.marks();
                let held = self.held_reason(cx, true);
                let inst = &self.slots[k].inst;
                let why = w.go.disturb.check(inst, marks).map(str::to_string).or(held);
                match w.wait.step(inst, cx.now, cx.now, why.as_deref()) {
                    WaitStep::Wait => {
                        self.timer(100.0, born, Job::Wait(w));
                    }
                    WaitStep::Drop(why) => {
                        let name = answer::who(&w.go.d);
                        answer::dropped(&mut self.slots[k].inst, &name, &why, cx.now);
                        if let Some(d) = w.go.done.take() {
                            let _ = d.send(Ok(()));
                        }
                    }
                    WaitStep::Go => self.go(cx, k, w.go),
                }
            }
            Job::MoveStep(m) => self.move_step(cx, k, *m),
            Job::CqAuto { d, call, decided } => {
                let marks = self.marks();
                let held = self.held_reason(cx, true);
                let acts = contact::cq_auto_go(
                    &mut self.slots[k].inst,
                    &d,
                    &call,
                    decided,
                    marks,
                    held.as_deref(),
                    cx.now,
                );
                self.acts(cx, k, acts);
            }
            Job::ReplyGo { d, note, decided } => self.reply_go(cx, k, &d, note, decided),
            Job::Resend { then, auto } => self.resend(cx, &then, auto),
            Job::Swr(n) => {
                let Some(w) = self.slots[k].swr.as_mut().filter(|w| w.n == n) else {
                    return;
                };
                if !std::mem::replace(&mut w.reading, true) {
                    fx.push(Effect::ReadSwr {
                        born,
                        n,
                        rid: w.rid,
                    });
                }
                self.timer(1000.0, born, Job::Swr(n));
            }
            Job::BoostRaise => {
                self.boost_timer.remove(&born);
                fx.push(Effect::Raise { born, reply: false });
            }
        }
    }

    fn resend(&mut self, cx: &Ctx, then: &Marks, auto: bool) {
        // a newer Halt or job, or the operator has called somebody since
        if !guards::halt_again_due(then, &self.marks()) {
            return;
        }
        // those listed now: one that came back after a forged goodbye is another instance
        let still: Vec<usize> = self
            .listed()
            .into_iter()
            .filter(|&k| guards::still_on(&self.slots[k].inst, auto))
            .collect();
        for &k in &still {
            let _ = self.send(cx, k, &Outgoing::HaltTx { auto_only: auto });
        }
        self.halt_elsewhere(auto, &still, cx.now);
    }

    pub fn acts(&mut self, cx: &Ctx, k: usize, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Send(o) => {
                    let _ = self.send(cx, k, &o);
                }
                Act::DropPress => {
                    self.enable_at = None;
                    self.enable_for = None;
                    self.move_ask = None;
                    self.cq_wait = None;
                    self.cq_slot = None;
                }
                Act::Answer(d) => {
                    let _ = self.answer(cx, k, &d);
                }
                Act::SendAnswer(d) => self.send_answer(cx, k, &d, None),
                Act::CallCq { text, run } => self.call_cq(cx, k, text, Some(run), None),
                Act::Note { text, level } => self.note(k, cx.now, text, level),
            }
        }
    }

    /// Send what an answer holds, asking before each whether it still may.
    pub fn emit(&mut self, cx: &Ctx, k: usize, mut a: Answer) -> Result<(), String> {
        let pressed = self.presses();
        let mut waiting = false;
        let mut sent = Ok(());
        let mut went = false;
        // a Halt pressed meanwhile waits for the lock: nothing more of this goes out ahead of it
        while self.presses() == pressed {
            let marks = self.marks();
            let Some(o) = a.next(&self.slots[k].inst, marks) else {
                break;
            };
            sent = self.send(cx, k, &o);
            if sent.is_err() {
                break;
            }
            went = true;
            // for tests: a Halt is pressed now, and its turn at the lock comes after this answer
            if std::mem::take(&mut self.halt_between) {
                self.pressed
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                waiting = true;
            }
        }
        if waiting {
            let _ = self.halt_all(cx, false);
        }
        self.settle_call(&sent, went);
        if let Some(call) = a.enable_watch {
            // what did not go out has no Enable Tx pressed for it, now or from an earlier try
            if sent.is_err() {
                let born = self.slots[k].inst.born;
                if self
                    .enable_for
                    .as_ref()
                    .is_some_and(|e| e.born == born && e.call == call)
                {
                    self.enable_at = None;
                    self.enable_for = None;
                }
                return sent;
            }
            let (halts, born) = (self.halts, self.slots[k].inst.born);
            self.timer(300.0, born, Job::EnableCheck { call, halts });
        }
        sent
    }

    /// A call that did not go out counts for nothing: no later report from anybody is answered on the strength of it.
    pub fn settle_call(&mut self, sent: &Result<(), String>, went: bool) {
        if sent.is_err() {
            self.replied_at = self.replied_ok;
        } else if went {
            self.replied_ok = self.replied_at;
        }
    }

    pub fn answer(&mut self, cx: &Ctx, k: usize, d: &DecodeOut) -> Result<(), String> {
        let marks = self.marks();
        let i = &mut self.slots[k].inst;
        let before = (i.answered.clone(), i.asked.clone());
        let a = answer::answer(i, d, marks, cx.now);
        let sent = self.emit(cx, k, a);
        if sent.is_err() {
            let i = &mut self.slots[k].inst;
            (i.answered, i.asked) = before;
        }
        sent
    }

    /// The Reply to a decode just heard, once the power is up.
    pub fn reply_go(&mut self, cx: &Ctx, k: usize, d: &DecodeOut, note: String, decided: Decided) {
        let marks = self.marks();
        let held = self.held_reason(cx, true);
        if let Some(a) = contact::reply_go(
            &mut self.slots[k].inst,
            d,
            note,
            decided,
            marks,
            held.as_deref(),
            cx.now,
        ) {
            // the failure is printed where it happens; nobody waits for this one
            if self.emit(cx, k, a).is_err() {
                let call = d.call.as_deref().map(w1giv_core::wsjtx::text::bare);
                let i = &mut self.slots[k].inst;
                if i.answered.as_ref().map(|a| &a.call) == call.as_ref() {
                    (i.answered, i.asked) = (None, None);
                }
            }
        }
    }

    /// The raise a reply waited for is over: it goes now.
    pub fn raise_done(&mut self, cx: &Ctx, born: u64) {
        let Some(i) = self
            .timers
            .iter()
            .position(|t| t.born == born && matches!(t.job, Job::ReplyGo { .. }))
        else {
            return;
        };
        let t = self.timers.remove(i);
        if let (Job::ReplyGo { d, note, decided }, Some(k)) = (t.job, self.by_born(born)) {
            self.reply_go(cx, k, &d, note, decided);
        }
    }

    fn start_move(&mut self, cx: &Ctx, k: usize, df: f64, wait_ms: u64, then: Then) {
        let marks = self.marks();
        let inst = &self.slots[k].inst;
        let born = inst.born;
        let wait = MoveWait::start(inst, df, wait_ms, marks, cx.now);
        self.order += 1;
        let ask = self.order;
        self.move_ask = Some((
            ask,
            TxMove {
                born,
                df,
                at: cx.now,
            },
        ));
        self.move_step(cx, k, Moving { wait, ask, then });
    }

    fn move_step(&mut self, cx: &Ctx, k: usize, m: Moving) {
        let marks = self.marks();
        match m.wait.step(&self.slots[k].inst, marks, cx.now) {
            MoveStep::Wait => {
                let born = self.slots[k].inst.born;
                self.timer(
                    answer::MOVE_STEP_MS as f64,
                    born,
                    Job::MoveStep(Box::new(m)),
                );
            }
            MoveStep::Done { undisturbed } => {
                if self.move_ask.as_ref().is_some_and(|a| a.0 == m.ask) {
                    self.move_ask = None;
                }
                match m.then {
                    Then::Answer(g) => self.moved_answer(cx, k, *g),
                    Then::Cq {
                        text,
                        run,
                        spot,
                        helper,
                        done,
                    } => {
                        let r = self.finish_cq(cx, k, &text, run, Some(spot), helper, undisturbed);
                        self.say_unsent(cx, k, run.is_none() && done.is_none(), &r);
                        if let Some(d) = done {
                            let _ = d.send(r);
                        }
                    }
                }
            }
        }
    }

    fn go(&mut self, cx: &Ctx, k: usize, mut g: Going) {
        let marks = self.marks();
        let (helper, hold) = (self.helper_on(cx.now), self.audio.hold);
        let i = &mut self.slots[k].inst;
        let disturbed = g.disturb.check(i, marks);
        if !answer::go_check(i, &g.d, disturbed, marks.replied_at, cx.now) {
            if let Some(d) = g.done.take() {
                let _ = d.send(Ok(()));
            }
            return;
        }
        match answer::clear_spot(i, &g.d, g.ps, helper, hold, cx.now) {
            Some(df) => {
                self.start_move(cx, k, df, answer::ANSWER_MOVE_MS, Then::Answer(Box::new(g)))
            }
            None => self.moved_answer(cx, k, g),
        }
    }

    fn moved_answer(&mut self, cx: &Ctx, k: usize, mut g: Going) {
        let marks = self.marks();
        let i = &mut self.slots[k].inst;
        let why = g.disturb.check(i, marks);
        let mut sent = Ok(());
        if let Some(why) = why {
            answer::dropped(i, &answer::who(&g.d), why, cx.now);
        } else {
            sent = self.answer(cx, k, &g.d);
            if sent.is_ok() {
                answer::answered_note(&mut self.slots[k].inst, &g.d, g.ps, g.next, cx.now);
            }
        }
        if let Some(d) = g.done.take() {
            let _ = d.send(sent);
        }
    }

    /// Answer now, or in the next slot when it is too late in this one. Returns whether it is the next one.
    pub fn send_answer(
        &mut self,
        cx: &Ctx,
        k: usize,
        d: &DecodeOut,
        done: Option<Sender<Result<(), String>>>,
    ) {
        let marks = self.marks();
        let i = &mut self.slots[k].inst;
        let disturb = Disturb::new(i, marks);
        let ps = i.status.as_ref().map_or(15.0, Status::period_s);
        let mode = i
            .status
            .as_ref()
            .map_or("", |s| s.mode.as_str())
            .to_string();
        let plan = answer::slot_plan(&d.utc, ps, cx.now, &mode);
        let mut going = Going {
            d: d.clone(),
            disturb,
            ps,
            next: plan.next,
            done,
        };
        if !plan.wait {
            self.go(cx, k, going);
            return;
        }
        let born = i.born;
        let wait = SlotWait::start(i, d, ps, plan.into, cx.now, cx.now);
        // the click is answered now: it does not wait for the next slot
        if let Some(d) = going.done.take() {
            let _ = d.send(Ok(()));
        }
        self.timer(
            100.0,
            born,
            Job::Wait(Box::new(Waiting { wait, go: going })),
        );
    }

    /// Whether [`Inner::send_answer`] would wait for the next slot.
    pub fn next_slot(&self, k: usize, d: &DecodeOut, now: f64) -> bool {
        let i = &self.slots[k].inst;
        let ps = i.status.as_ref().map_or(15.0, Status::period_s);
        let mode = i.status.as_ref().map_or("", |s| s.mode.as_str());
        answer::slot_plan(&d.utc, ps, now, mode).next
    }

    /// The operator clicked a station. None: it goes now or in the next slot.
    pub fn click(
        &mut self,
        cx: &Ctx,
        k: usize,
        d: &DecodeOut,
        queue: bool,
        done: Sender<Result<(), String>>,
    ) -> Click {
        self.settle_clock(cx);
        self.replied_at = cx.now;
        // any click, a queued one too, takes the place of a CQ still waiting
        self.cq_wait = None;
        self.cq_slot = None;
        let c = answer::answer_click(&mut self.slots[k].inst, d, queue, cx.now);
        if c == Click::Send {
            self.calls += 1;
            self.slots[k].inst.late_press = None;
            self.send_answer(cx, k, d, Some(done));
        }
        c
    }

    /// The operator's click on a CQ: it goes first.
    pub fn clicked(&mut self, cx: &Ctx, k: usize) {
        self.settle_clock(cx);
        self.slots[k].inst.late_press = None;
        self.replied_at = cx.now;
        self.calls += 1;
        answer::clicked(&mut self.slots[k].inst);
    }

    /// `run`: the CQ run calling again; None: the operator pressed Call CQ (the run starts when it has gone).
    pub fn call_cq(
        &mut self,
        cx: &Ctx,
        k: usize,
        text: String,
        run: Option<RunId>,
        done: Option<Sender<Called>>,
    ) {
        if run.is_none() {
            self.cq_off = false;
        }
        if run.is_none() && self.cq_must_wait(cx, k, &text) {
            if let Some(d) = done {
                let _ = d.send(Ok(Some(Value::Object(serde_json::Map::new()))));
            }
            return;
        }
        // with a second computer sending as WSJT-X nothing is pressed: the page then says to click Enable Tx there
        let helper = self.helper_on(cx.now) && !self.crowded(cx.now);
        match cq::cq_move(
            &self.slots[k].inst,
            helper,
            run.is_none() && self.app_slot,
            cx.now,
        ) {
            Some(spot) => self.start_move(
                cx,
                k,
                spot,
                answer::CQ_MOVE_MS,
                Then::Cq {
                    text,
                    run,
                    spot,
                    helper,
                    done,
                },
            ),
            None => {
                let r = self.finish_cq(cx, k, &text, run, None, helper, true);
                self.say_unsent(cx, k, run.is_none() && done.is_none(), &r);
                if let Some(d) = done {
                    let _ = d.send(r);
                }
            }
        }
    }

    /// A CQ that waited and did not go out after all: nobody is asking any more, so the page's notes say it.
    fn say_unsent(&mut self, cx: &Ctx, k: usize, waited: bool, r: &Called) {
        let why = match r {
            Ok(Some(_)) => return,
            Ok(None) => "something else came first",
            Err(e) => e.as_str(),
        };
        if waited {
            let text = format!("The CQ was not sent: {why}.");
            self.slots[k]
                .inst
                .note(cx.now, text, Some(w1giv_core::wsjtx::types::Level::Warn));
        }
    }

    /// A message sent while another goes out restarts it in the middle of the period: a pressed CQ waits for its end.
    /// Without the station app nothing would send it later, so it goes at once as before.
    fn cq_must_wait(&mut self, cx: &Ctx, k: usize, text: &str) -> bool {
        if !self.helper_on(cx.now) {
            return false;
        }
        let marks = self.marks();
        let i = &mut self.slots[k].inst;
        let Some(st) = i.status.as_ref().filter(|s| s.transmitting) else {
            return false;
        };
        // this very CQ is going out and will go on
        if st.tx_enabled && jsutil::trim(&st.tx_message) == text {
            cq::start_run(i, text, cx.now);
            return true;
        }
        let enabled = st.tx_enabled;
        let disturb = Disturb::new(i, marks);
        let born = i.born;
        i.note(cx.now, "The CQ starts when this transmission ends.", None);
        self.cq_wait = Some(CqWait {
            born,
            text: text.into(),
            at: cx.now,
            enabled,
            disturb,
        });
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_cq(
        &mut self,
        cx: &Ctx,
        k: usize,
        text: &str,
        run: Option<RunId>,
        spot: Option<f64>,
        helper: bool,
        undisturbed: bool,
    ) -> Called {
        let mut told = Ok(None);
        let undisturbed = undisturbed && !(run.is_none() && self.cq_off);
        // the move may have run into our own transmission
        if run.is_none() && undisturbed && self.cq_must_wait(cx, k, text) {
            return Ok(Some(Value::Object(serde_json::Map::new())));
        }
        let i = &mut self.slots[k].inst;
        if undisturbed && run.is_none_or(|r| cq::still_calls(i, r)) {
            let sent = cq::send_cq(i, text, spot, helper, cx.now);
            // what did not go out arms nothing
            let out = self.send(cx, k, &sent.send);
            self.settle_call(&out, true);
            if out.is_ok() {
                if run.is_none() && helper {
                    self.cq_slot = Some((cx.now, self.cq_stamp()));
                }
                if sent.request_enable {
                    self.enable_for = None;
                    self.enable_at = Some(cx.now);
                }
                let i = &mut self.slots[k].inst;
                match run {
                    Some(_) => i.note(cx.now, "Calling CQ again.", None),
                    None => cq::start_run(i, text, cx.now),
                }
                let mut m = serde_json::Map::new();
                if let Some(e) = sent.enable_tx {
                    m.insert("enableTx".into(), json!(e));
                }
                if let Some(df) = sent.tx_df {
                    m.insert("txDf".into(), json!(Num(df)));
                }
                told = Ok(Some(Value::Object(m)));
            } else {
                self.slots[k].inst.site_cq = None;
                told = out.map(|()| None);
            }
        }
        if let Some(r) = run {
            cq::call_done(&mut self.slots[k].inst, r);
        }
        told
    }

    /// Every WSJT-X stops, and nothing the server had planned happens afterwards. Waits for nothing. `Err`: a Halt Tx
    /// could not be sent (the others went, and the repeats are armed).
    pub fn halt_all(&mut self, cx: &Ctx, auto: bool) -> Result<(), String> {
        self.settle_times(cx.now);
        let by = std::mem::take(&mut self.halt_by);
        let on = self.listed();
        for k in on
            .iter()
            .copied()
            .map(Some)
            .chain(on.is_empty().then_some(None))
        {
            let mut a = self.action(k, cx.now, "halt");
            a.source = by.clone();
            a.result = if auto {
                "after this transmission"
            } else {
                "at once"
            }
            .into();
            self.acted.push(a);
        }
        self.halted_at = cx.now;
        self.halts += 1;
        self.forget_future(cx.now);
        self.restart.resume_cq = None;
        self.enable_at = None;
        self.enable_for = None;
        self.move_ask = None;
        self.cq_slot = None;
        self.cq_wait = None;
        self.boost.halted();
        self.boost_timer.clear();
        self.timers.retain(|t| !matches!(t.job, Job::BoostRaise));
        // what keys the radio besides WSJT-X, and the power a raise left up: asked for here, so no caller can forget
        self.fx.push(Effect::RadioHalt {
            auto_only: auto,
            done: None,
        });
        self.fx.push(Effect::BoostTick);
        let all = self.listed();
        for &k in &all {
            guards::halted(&mut self.slots[k].inst, cx.now);
        }
        // the repeats are armed before anything is sent
        let then = self.marks();
        for ms in [400.0, 1200.0] {
            self.timer(ms, 0, Job::Resend { then, auto });
        }
        let mut failed = Ok(());
        for &k in &all {
            let sent = self.send(cx, k, &Outgoing::HaltTx { auto_only: auto });
            failed = failed.and(sent);
        }
        self.halt_elsewhere(auto, &all, cx.now);
        failed
    }

    /// The clock was set back: every WSJT-X is halted (a picture under way ends by itself), and
    /// nothing goes out until somebody clicks again
    /// (`guards::clock_back`).
    pub fn settle_clock(&mut self, cx: &Ctx) {
        if self.settle_times(cx.now) {
            let _ = self.halt_all(cx, false); // its repeats are armed
        }
    }

    /// No time kept lies ahead of now. Whether the clock was set back.
    fn settle_times(&mut self, now: f64) -> bool {
        if now >= self.clock_at - guards::CLOCK_BACK_MS {
            self.clock_at = self.clock_at.max(now);
            return false;
        }
        self.clock_at = now;
        self.job_at = self.job_at.min(now);
        self.overflow_at = self.overflow_at.min(now);
        self.page_at = self.page_at.min(now); // all is halted: only a click goes on, and that is somebody there
        if self.hold_asked_at > now {
            self.hold_asked_at = f64::NEG_INFINITY;
        }
        self.audio.at = self.audio.at.map(|at| at.min(now));
        for w in [&mut self.kept, &mut self.taken] {
            if w.0 > now {
                *w = (f64::NEG_INFINITY, 0);
            }
        }
        for h in &mut self.heard {
            h.last = h.last.min(now);
        }
        for p in self.pins.values_mut() {
            p.1 = p.1.min(now);
        }
        for s in &mut self.slots {
            guards::clock_back(&mut s.inst, now);
        }
        true
    }

    /// No click later than now counts (`guards::forget_future`).
    pub fn forget_future(&mut self, now: f64) {
        for at in [&mut self.replied_at, &mut self.replied_ok] {
            if *at > now {
                *at = f64::NEG_INFINITY;
            }
        }
        for s in &mut self.slots {
            guards::forget_future(&mut s.inst, now);
        }
    }

    /// A job (a scan, a memory write) takes the radio: like a Halt for everything the server does by itself.
    pub fn job_took_radio(&mut self, cx: &Ctx) {
        self.settle_clock(cx);
        self.job_at = cx.now;
        self.halts += 1;
        self.forget_future(cx.now);
        self.restart.resume_cq = None;
        self.enable_at = None;
        self.enable_for = None;
        self.move_ask = None;
        self.cq_slot = None;
        self.cq_wait = None;
        for k in self.listed() {
            guards::job_took_radio(&mut self.slots[k].inst, cx.now);
        }
    }

    /// Stop one instance for a reason: its plans go, Halt Tx is sent.
    pub fn stop(&mut self, cx: &Ctx, k: usize, auto: bool) {
        let acts = w1giv_core::wsjtx::act::stop(&mut self.slots[k].inst, auto, cx.now);
        self.acts(cx, k, acts);
    }

    /// Stop CQ: what the page is told. A contact under way is finished; else every WSJT-X is halted.
    pub fn stop_cq(&mut self, cx: &Ctx, k: usize) -> Result<Option<String>, String> {
        self.cq_off = true;
        self.cq_wait = None;
        self.cq_slot = None;
        let s = cq::stop_cq(&mut self.slots[k].inst, cx.now);
        self.restart.resume_cq = None;
        if s.halt_all {
            self.halt_all(cx, false)?;
        }
        Ok(s.contact)
    }

    /// Twice a second: the next CQ and the queued station of every instance.
    pub fn tick(&mut self, cx: &Ctx) {
        for k in self.listed() {
            let env = CqEnv {
                held: self.held_reason(cx, true),
                crowded: self.crowded(cx.now).then(|| CROWDED.to_string()),
                page_at: self.page_at,
                helper_on: self.helper_on(cx.now),
            };
            let acts = cq::cq_tick(&mut self.slots[k].inst, &env, cx.now, decodes::ignored_of);
            self.acts(cx, k, acts);
            let env = QueueEnv {
                replied_at: self.replied_at,
                stop_at: self.marks().stop_at,
                held: self.held_reason(cx, true),
            };
            let acts = cq::queue_tick(&mut self.slots[k].inst, &env, cx.now);
            self.acts(cx, k, acts);
        }
    }

    pub fn late_env(&self, cx: &Ctx) -> LateEnv {
        LateEnv {
            stop_at: self.marks().stop_at,
            replied_at: self.replied_at,
            page_at: self.page_at,
            halts: self.halts,
            calls: self.calls,
            held: self.held_reason(cx, true),
        }
    }

    pub fn halt_on_status(&mut self, cx: &Ctx, k: usize) {
        self.acts(cx, k, vec![halt(false)]);
    }
}
