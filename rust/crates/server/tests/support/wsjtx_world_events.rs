//! What happens to the made-up station: the events, and the station app's poll.

use super::World;
use serde_json::{Value, json};
use w1giv_core::jsutil::Num;
use w1giv_core::wsjtx::answer::{self, Click};
use w1giv_core::wsjtx::cq::{self, CqEnv, QueueEnv};
use w1giv_core::wsjtx::drive::{self, RestartStep};
use w1giv_core::wsjtx::types::{Instance, Level, Logged};
use w1giv_core::wsjtx::{decodes, logged};

impl World {
    /// Do one event and say what changed.
    pub fn event(&mut self, e: &Value, bytes: Option<&[u8]>) -> Value {
        self.advance(e["at"].as_f64().unwrap());
        if let Some(h) = e["helper"].as_bool() {
            self.helper = h;
        }
        self.audio.at = self.helper.then_some(self.now);
        self.audio.hold = Some(self.helper);
        let now = self.now;
        let k = self.find(e["id"].as_str().unwrap_or("w"));
        match e["ev"].as_str().unwrap() {
            "status" | "decode" | "close" => self.handle(bytes.unwrap()),
            "click" => {
                let back = e["back"].as_u64().unwrap() as usize;
                let queue = e["queue"].as_bool().unwrap();
                let Some(k) = k else { return self.snapshot() };
                let list = &self.slots[k].inst.decodes;
                let d = list.len().checked_sub(1 + back).map(|n| list[n].clone());
                if let Some(d) = d.filter(|d| d.call.as_deref().is_some_and(|c| !c.is_empty())) {
                    self.settle_clock();
                    self.replied_at = now;
                    if answer::answer_click(&mut self.slots[k].inst, &d, queue, now) == Click::Send
                    {
                        self.calls += 1;
                        self.slots[k].inst.late_press = None;
                        self.send_answer(k, &d);
                    }
                }
            }
            "tick" => self.tick(),
            "cq" => {
                if let Some(k) = k {
                    self.settle_clock();
                    self.slots[k].inst.late_press = None;
                    self.replied_at = now;
                    self.calls += 1;
                    answer::clicked(&mut self.slots[k].inst);
                    self.slots[k].inst.run = None;
                    self.call_cq(k, e["text"].as_str().unwrap().into(), None);
                }
            }
            "stopcq" => {
                if let Some(k) = k {
                    let s = cq::stop_cq(&mut self.slots[k].inst, now);
                    self.restart.resume_cq = None;
                    if s.halt_all {
                        self.halt_all(false);
                    }
                }
            }
            "halt" => self.halt_all(e["auto"].as_bool().unwrap()),
            "job" => self.job_took_radio(),
            "page" => self.page_at = now,
            "held" => self.held = e["v"].as_str().map(str::to_string),
            "logged" => {
                if let Some(k) = k {
                    logged::add_logged(
                        &mut self.slots[k].inst,
                        Logged {
                            at: now,
                            call: e["call"].as_str().unwrap().into(),
                            band: e["band"].as_str().unwrap().into(),
                            mode: "FT8".into(),
                            id: Some(1),
                            ..Default::default()
                        },
                    );
                }
            }
            "radio" => {
                self.holder = e["holder"].as_str().map(str::to_string);
                self.freed_at = e["freed"].as_f64().map(|f| now - f);
                self.reading = e["reading"].clone();
                self.shift = e["shift"].clone();
                self.power = e["power"].clone();
                self.state = super::state_of(&e["state"]);
                if let Some(m) = e.get("moveMs") {
                    self.move_ms = m.as_f64();
                }
            }
            // the machine's clock is set: what waits for a time goes on waiting as long
            "step" => {
                let by = e["by"].as_f64().unwrap();
                self.now += by;
                for t in &mut self.timers {
                    t.at += by;
                }
            }
            "poll" => {
                let r = self.app_poll(e["volume"].as_f64().unwrap(), e["hold"].as_bool());
                self.poll = Some(r);
            }
            other => panic!("event {other}"),
        }
        self.snapshot()
    }

    fn tick(&mut self) {
        let now = self.now;
        for k in self.listed() {
            let env = CqEnv {
                crowded: None,
                held: self.held.clone(),
                page_at: self.page_at,
                helper_on: self.helper_on(),
            };
            let acts = cq::cq_tick(&mut self.slots[k].inst, &env, now, decodes::ignored_of);
            self.acts(k, acts);
            let env = QueueEnv {
                replied_at: self.replied_at,
                stop_at: self.marks().stop_at,
                held: self.held.clone(),
            };
            let acts = cq::queue_tick(&mut self.slots[k].inst, &env, now);
            self.acts(k, acts);
        }
    }

    /// `audioReport`: what the app's poll is answered.
    fn app_poll(&mut self, volume: f64, hold: Option<bool>) -> Value {
        let now = self.now;
        self.audio.volume = Some(volume);
        self.audio.at = Some(now);
        let live = self
            .listed()
            .into_iter()
            .find(|&k| drive::live(&self.slots[k].inst, now));
        let inst = live.map(|k| &self.slots[k].inst);
        let (press, done) = drive::enable_tx(
            self.enable_at,
            inst,
            self.enable_for.as_ref(),
            self.held.is_some(),
            now,
        );
        let mut poll_ms = drive::poll_ms(self.enable_at, inst, now);
        if press && let Some(k) = live {
            self.slots[k].inst.keyed_at = Some(now);
            self.slots[k].inst.late_press = None;
        }
        if done {
            self.enable_at = None;
            self.enable_for = None;
        }
        let next = live.and_then(|k| {
            drive::drive_step(
                &mut self.slots[k].inst,
                &mut self.audio,
                &mut self.no_power_band,
                volume,
                now,
            )
        });
        let mut r = json!({ "volume": next.map(Num) });
        if press {
            r["enableTx"] = json!(true);
        }
        self.audio.hold = hold;
        let all: Vec<&Instance> = self.slots.iter().map(|s| &s.inst).collect();
        let (id, mut ask) = match self.move_ask.take() {
            Some((id, m)) => (id, Some(m)),
            None => (0, None),
        };
        if let Some(df) = drive::take_move(&mut ask, &all, now) {
            r["txDf"] = json!(Num(df));
            poll_ms = 100;
        }
        self.move_ask = ask.map(|m| (id, m));
        let listed = self.listed();
        let st = listed
            .iter()
            .find(|&&k| drive::live(&self.slots[k].inst, now))
            .and_then(|&k| self.slots[k].inst.status.as_ref());
        if drive::tick_hold(hold, st, self.hold_asked_at, now) {
            self.hold_asked_at = now;
            r["tickHold"] = json!(true);
            poll_ms = 100;
        }
        let insts: Vec<&Instance> = listed.iter().map(|&k| &self.slots[k].inst).collect();
        let step = drive::restart_step(
            &mut self.restart,
            &insts,
            self.held.is_some(),
            self.page_at,
            now,
        );
        match step {
            RestartStep::Nothing => {}
            RestartStep::Restart => r["restartWsjtx"] = json!(true),
            RestartStep::Unattended { index, note } => {
                self.slots[listed[index]]
                    .inst
                    .note(now, note, Some(Level::Warn));
            }
            RestartStep::Resume { index, text, run } => {
                let k = listed[index];
                let sent = drive::resume_cq(&mut self.slots[k].inst, &text, run, now);
                self.send(k, &sent.send);
                if sent.request_enable {
                    r["enableTx"] = json!(true);
                }
            }
        }
        r["pollMs"] = json!(poll_ms);
        r
    }
}
