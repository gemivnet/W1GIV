//! The station app's side of the link and the other features' holds: what `src/features/station.ts`, the audio poll and
//! SSTV call. None of those routes is here; these are the functions they need.
//!
//! - [`Hub::audio_poll`] answers the app's poll (`GET` or `POST` of its audio level): call it from the async route with
//!   the app's `volume` (0 to 1, checked by the route), `hold_ms` 3500 and `hold` (whether Hold Tx Freq is ticked, when
//!   the app said).
//! - [`Hub::hold_feature`] and [`Hub::release_feature`] are the TypeScript's `hub.holds` (SSTV): while held, WSJT-X
//!   may not transmit, though the tuner may still key.
//! - [`Hub::hold_reason`] is `heldReason`.

use super::hub::Hub;
use super::hub_answer::Effect;
use super::hub_state::{Ctx, Inner};
use super::rig_lease::lk;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::jsutil::Num;
use w1giv_core::log::iso_from_ms;
use w1giv_core::wsjtx::Outgoing;
use w1giv_core::wsjtx::drive::{self, RestartStep};
use w1giv_core::wsjtx::link::STALE_MS;
use w1giv_core::wsjtx::types::{Instance, Level};

/// `Math.trunc`ed ms of the rules' clock as the page reads it.
#[allow(clippy::cast_possible_truncation)]
pub(super) fn iso(ms: f64) -> String {
    iso_from_ms(ms as i64)
}

/// The answer to the app's poll, in the TypeScript's key order.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioAnswer {
    pub volume: Option<f64>,
    pub poll_ms: u32,
    pub enable_tx: bool,
    /// The period in ms: tick even or odd so the next one to start is ours.
    pub tx_next: Option<f64>,
    pub tx_df: Option<f64>,
    pub tick_hold: bool,
    pub restart_wsjtx: bool,
    pub restart_rig: bool,
    pub start_wsjtx: bool,
}

impl AudioAnswer {
    /// Nothing for the app to do soon.
    fn idle(&self) -> bool {
        self.volume.is_none()
            && self.poll_ms >= 5000
            && !self.restart_rig
            && !self.restart_wsjtx
            && !self.start_wsjtx
            && !self.enable_tx
            && self.tx_next.is_none()
            && self.tx_df.is_none()
    }

    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert(
            "volume".into(),
            self.volume.map_or(Value::Null, |v| json!(Num(v))),
        );
        m.insert("pollMs".into(), json!(self.poll_ms));
        if self.enable_tx {
            m.insert("enableTx".into(), json!(true));
        }
        if let Some(p) = self.tx_next {
            m.insert("txNext".into(), json!(Num(p)));
        }
        if let Some(df) = self.tx_df {
            m.insert("txDf".into(), json!(Num(df)));
        }
        for (key, on) in [
            ("tickHold", self.tick_hold),
            ("restartWsjtx", self.restart_wsjtx),
            ("restartRig", self.restart_rig),
            ("startWsjtx", self.start_wsjtx),
        ] {
            if on {
                m.insert(key.into(), json!(true));
            }
        }
        Value::Object(m)
    }
}

impl Inner {
    /// The first instance heard in the last minute that has a Status.
    fn live(&self, now: f64) -> Option<usize> {
        self.listed()
            .into_iter()
            .find(|&k| drive::live(&self.slots[k].inst, now))
    }

    fn audio_inner(&mut self, cx: &Ctx, volume: f64) -> AudioAnswer {
        let now = cx.now;
        self.audio.volume = Some(volume);
        self.audio.at = Some(now);
        let k = self.live(now);
        let held =
            self.held_reason(cx, true).is_some() || self.gate(cx).is_some() || self.crowded(now);
        let (press, done) = drive::enable_tx(
            self.enable_at,
            k.map(|k| &self.slots[k].inst),
            self.enable_for.as_ref(),
            held,
            now,
        );
        if press && let Some(k) = k {
            self.slots[k].inst.keyed_at = Some(now);
            self.slots[k].inst.late_press = None;
        }
        let poll_ms = drive::poll_ms(self.enable_at, k.map(|k| &self.slots[k].inst), now);
        if done {
            self.enable_at = None;
            self.enable_for = None;
        }
        let volume = k.and_then(|k| {
            drive::drive_step(
                &mut self.slots[k].inst,
                &mut self.audio,
                &mut self.no_power_band,
                volume,
                now,
            )
        });
        AudioAnswer {
            volume,
            poll_ms,
            enable_tx: press,
            tx_next: None,
            tx_df: None,
            tick_hold: false,
            restart_wsjtx: false,
            restart_rig: false,
            start_wsjtx: false,
        }
    }

    /// The CQ waiting for a transmission to end, and the even or odd tick of the one that went out.
    fn cq_steps(&mut self, cx: &Ctx, r: &mut AudioAnswer) {
        let now = cx.now;
        if let Some(w) = self.cq_wait.take()
            && let Some(k) = self.slots.iter().position(|s| s.inst.born == w.born)
        {
            let disturbed = w.disturb.check(&self.slots[k].inst, self.marks());
            let held = self.no_tx(cx);
            let inst = &self.slots[k].inst;
            // the number of tries ran out as it ended: Enable Tx is about to go off, and must be seen off to be pressed
            let going_off = inst
                .halt_sent
                .is_some_and(|t| (0.0..1500.0).contains(&(now - t)));
            let (sending, ps) = inst.status.as_ref().map_or((false, 15.0), |s| {
                (s.transmitting || s.tx_enabled && going_off, s.period_s())
            });
            // Enable Tx went off in the middle of it, and not by the server: somebody did that in WSJT-X
            let by_hand = w.enabled
                && inst.halt_sent.is_none_or(|t| now - t > 5_000.0)
                && inst
                    .status
                    .as_ref()
                    .is_some_and(|s| s.transmitting && !s.tx_enabled);
            if by_hand {
                let why = "The CQ was not sent: transmit was turned off in WSJT-X.";
                self.slots[k].inst.note(now, why, Some(Level::Warn));
            } else if let Some(why) = disturbed {
                if why != w1giv_core::wsjtx::answer::OTHER {
                    let why = format!("The CQ was not sent: {why}.");
                    self.slots[k].inst.note(now, why, Some(Level::Warn));
                }
            } else if now - w.at > 2000.0 * ps + 5000.0 {
                let why = "The CQ was not sent: the transmission before it did not end.";
                self.slots[k].inst.note(now, why, Some(Level::Warn));
            } else if sending {
                self.cq_wait = Some(w);
            } else if let Some(why) = held {
                let why = format!("The CQ was not sent: transmitting is held: {why}");
                self.slots[k].inst.note(now, why, Some(Level::Warn));
            } else {
                self.call_cq(cx, k, w.text, None, None);
            }
        }
        let held =
            self.held_reason(cx, true).is_some() || self.gate(cx).is_some() || self.crowded(now);
        let stamp = self.cq_stamp();
        if let Some((at, asked)) = self.cq_slot {
            let st = self
                .live(now)
                .and_then(|k| self.slots[k].inst.status.as_ref());
            // once the CQ is going out its slot is settled: a tick now would move the next one
            if asked != stamp || held || now - at >= 10_000.0 || st.is_some_and(|s| s.transmitting)
            {
                self.cq_slot = None;
            } else if let Some(s) = st
                && (r.enable_tx || s.tx_enabled)
            {
                r.tx_next = Some(s.period_s() * 1000.0);
                self.cq_slot = None;
            }
        }
        if self.cq_wait.is_some() || self.cq_slot.is_some() {
            r.poll_ms = r.poll_ms.min(100);
        }
    }

    /// `audioReport`: one poll of the station app.
    pub fn audio_report(&mut self, cx: &Ctx, volume: f64, hold: Option<bool>) -> AudioAnswer {
        let now = cx.now;
        let mut r = self.audio_inner(cx, volume);
        self.audio.hold = hold;
        self.cq_steps(cx, &mut r);
        let listed = self.listed();
        let insts: Vec<&Instance> = listed.iter().map(|&k| &self.slots[k].inst).collect();
        // the move asked for: given up after a while, held back while that one transmits
        if let Some((n, m)) = self.move_ask.take() {
            let mut ask = Some(m);
            if let Some(df) = drive::take_move(&mut ask, &insts, now) {
                r.tx_df = Some(df);
                r.poll_ms = 100; // back at once: Enable Tx may be next
            }
            self.move_ask = ask.map(|m| (n, m));
        }
        let first = insts
            .iter()
            .find(|i| now - i.last_seen < STALE_MS && i.status.is_some())
            .and_then(|i| i.status.as_ref());
        if drive::tick_hold(hold, first, self.hold_asked_at, now) {
            self.hold_asked_at = now;
            r.tick_hold = true;
            r.poll_ms = 100;
        }
        let held =
            self.held_reason(cx, true).is_some() || self.gate(cx).is_some() || self.crowded(now);
        let listed = self.listed();
        let insts: Vec<&Instance> = listed.iter().map(|&k| &self.slots[k].inst).collect();
        match drive::restart_step(&mut self.restart, &insts, held, self.page_at, now) {
            RestartStep::Nothing => {}
            RestartStep::Restart => r.restart_wsjtx = true,
            RestartStep::Unattended { index, note } => {
                self.note(listed[index], now, note, Some(Level::Warn));
                return r;
            }
            RestartStep::Resume { index, text, run } => {
                let k = listed[index];
                let sent = drive::resume_cq(&mut self.slots[k].inst, &text, run, now);
                if self.send(cx, k, &sent.send).is_err() {
                    self.slots[k].inst.site_cq = None;
                    self.slots[k].inst.run = None;
                } else if matches!(&sent.send, Outgoing::FreeText { .. })
                    && self.slots[k]
                        .inst
                        .status
                        .as_ref()
                        .is_some_and(|s| !s.tx_enabled)
                {
                    r.enable_tx = true;
                }
            }
        }
        if let Some(at) = self.restart_rig_at.take()
            && now - at < drive::ASKED_MS
        {
            self.restart_rig.taken = Some(iso(now));
            r.restart_rig = true;
            return r;
        }
        if let Some(at) = self.start_wsjtx_at.take()
            && now - at < drive::ASKED_MS
        {
            self.start_wsjtx.taken = Some(iso(now));
            r.start_wsjtx = true;
        }
        r
    }

    /// `holdTx`: Enable Tx is turned off whenever WSJT-X shows it on, for `ms` at most.
    pub fn hold_tx(&mut self, cx: &Ctx, reason: &str, ms: f64) {
        self.hold = Some((reason.to_string(), cx.now + ms));
        for k in self.listed() {
            let i = &mut self.slots[k].inst;
            w1giv_core::wsjtx::cq::press_under_way(i, cx.now);
            w1giv_core::wsjtx::act::drop_plans(i);
            self.enable_at = None;
            self.enable_for = None;
            self.move_ask = None;
            self.cq_slot = None;
            self.cq_wait = None;
            let i = &mut self.slots[k].inst;
            i.stopped_at = Some(cx.now);
            if i.status
                .as_ref()
                .is_some_and(|s| s.tx_enabled || s.transmitting)
            {
                let _ = self.send(cx, k, &Outgoing::HaltTx { auto_only: false });
            }
        }
    }
}

impl Hub {
    /// The station app's poll, held open while idle: a press of Enable Tx is wanted within a moment of the click.
    pub async fn audio_poll(
        self: &Arc<Self>,
        volume: f64,
        hold_ms: u64,
        hold: Option<bool>,
    ) -> Value {
        let end = Instant::now() + Duration::from_millis(hold_ms);
        // this poll may tell the app to press Enable Tx, or send a CQ again
        let report = async || {
            let me = self.clone();
            let _ = tokio::task::spawn_blocking(move || me.refresh_gate()).await;
            self.with(|i, cx, _: &mut Vec<Effect>| i.audio_report(cx, volume, hold))
        };
        let mut r = report().await;
        let heard = self.look(|i, cx| {
            i.listed()
                .iter()
                .any(|&k| drive::live(&i.slots[k].inst, cx.now))
        });
        if !r.idle() || !heard {
            return r.json();
        }
        while r.idle() && Instant::now() < end && !self.stopped() {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let asked = {
                let i = lk(&self.inner);
                i.listed().iter().any(|&k| {
                    i.slots[k]
                        .inst
                        .status
                        .as_ref()
                        .is_some_and(|s| s.tx_enabled || s.transmitting)
                }) || i.move_ask.is_some()
                    || i.enable_at.is_some()
                    || i.cq_slot.is_some()
                    || i.cq_wait.is_some()
                    || i.restart_rig_at.is_some()
                    || i.start_wsjtx_at.is_some()
            };
            if asked {
                r = report().await;
            }
        }
        if r.idle() {
            r.poll_ms = 100;
        }
        r.json()
    }

    /// A feature (SSTV) keeps WSJT-X quiet until it lets go.
    pub fn hold_feature(&self, name: &str, reason: &str) {
        lk(&self.inner)
            .features
            .insert(name.to_string(), reason.to_string());
    }

    pub fn release_feature(&self, name: &str) {
        lk(&self.inner).features.shift_remove(name);
    }

    /// `heldReason`: why WSJT-X may not transmit (`for_wsjtx`), or why nothing may (the tuner).
    pub fn hold_reason(&self, for_wsjtx: bool) -> Option<String> {
        self.look(|i, cx| i.held_reason(cx, for_wsjtx))
    }
}
