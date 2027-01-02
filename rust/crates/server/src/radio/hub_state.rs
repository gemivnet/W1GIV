//! What the WSJT-X link keeps in memory, behind one lock held only for sums: no database call, no radio command and no
//! send that can block happens under it (the socket does not block). [`Env`] is what the rules need of the log and the
//! settings, read off the lock and kept here.

use super::hub_answer::Job;
use crate::state::AppState;
use indexmap::IndexMap;
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::privileges::{ClassSetting, class_setting};
use w1giv_core::wsjtx::Outgoing;
use w1giv_core::wsjtx::answer::Marks;
use w1giv_core::wsjtx::boost::Boost;
use w1giv_core::wsjtx::drive::{AudioState, EnableFor, KeepWide, Restart, TxMove, helper_on};
use w1giv_core::wsjtx::guards::{self, Orphaned, SwrGuard};
use w1giv_core::wsjtx::link::FORGET_MS;
use w1giv_core::wsjtx::status::SwrLimits;
use w1giv_core::wsjtx::types::{Instance, Level};

pub const NOT_LISTENING: &str = "the WSJT-X link is not listening";

/// The active rig as the log names it.
#[derive(Debug, Clone, Default)]
pub struct RigInfo {
    pub model: String,
    pub name: String,
    pub antenna: Option<String>,
}

/// Read from the log and the settings, off the lock; refreshed twice a second and after a route changes one.
#[derive(Debug, Clone)]
pub struct Env {
    pub tries: Option<String>,
    pub tries_first: Option<String>,
    pub swr: Option<String>,
    /// W1GIV_LICENSE_CLASS. A settings file that cannot be read is an unreadable class.
    pub cls: ClassSetting,
    pub gain: f64,
    /// The control operator notice is accepted. What cannot be read is not.
    pub ack: bool,
    pub active: Option<i64>,
    pub rig: RigInfo,
    pub home_dxcc: Option<f64>,
    pub psk_on: bool,
    pub boost_on: bool,
    /// `W1GIV_WSJTX_ALLOW`.
    pub allow: String,
}

impl Default for Env {
    fn default() -> Env {
        Env {
            tries: None,
            tries_first: None,
            swr: None,
            cls: class_setting(Some("")),
            gain: 0.0,
            ack: false,
            active: None,
            rig: RigInfo::default(),
            home_dxcc: None,
            psk_on: false,
            boost_on: false, // until the setting has been read
            allow: String::new(),
        }
    }
}

pub struct Slot {
    pub inst: Instance,
    /// A closed or forgotten instance stays while a timer still holds it, as the TypeScript object does.
    pub listed: bool,
    /// How many of its notices the log has.
    pub noted: u64,
    pub swr: Option<SwrWatch>,
}

/// A sender heard lately, whatever became of its instance.
pub struct Sender {
    pub id: String,
    pub at: SocketAddr,
    /// For how long it was heard, whatever the clock did.
    pub held: f64,
    pub last: f64,
}

/// How many senders a Halt still goes to.
const MAX_HEARD: usize = 256;
pub const CROWDED: &str = "another computer also sends as WSJT-X";

/// The SWR guard of one transmission.
pub struct SwrWatch {
    pub guard: SwrGuard,
    pub limits: SwrLimits,
    /// The interval's number: a later guard is another one.
    pub n: u64,
    pub rid: i64,
    /// A reading is being taken.
    pub reading: bool,
}

pub struct Timer {
    pub due: Instant,
    pub n: u64,
    /// The instance object (`Instance::born`).
    pub born: u64,
    pub job: Job,
}

#[derive(Debug, Clone, Default)]
pub struct Asked {
    pub requested: Option<String>,
    pub taken: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Listening {
    pub port: u16,
    pub error: Option<String>,
}

/// The presses and clicks counted when a CQ was asked for: any later one takes its place.
pub type CqStamp = (u64, u64);

pub struct CqWait {
    pub born: u64,
    pub text: String,
    pub at: f64,
    /// Enable Tx was on then: seen off while still transmitting, somebody turned it off.
    pub enabled: bool,
    /// Stops, halts, clicks, the dial and the mode as they were: any change drops it.
    pub disturb: w1giv_core::wsjtx::answer::Disturb,
}

pub struct Inner {
    /// A CQ pressed on the page went out: the station app is to tick even or odd so it starts with the next period.
    pub cq_slot: Option<(f64, CqStamp)>,
    /// Stop CQ was pressed since the last Call CQ: one still moving its signal does not go out.
    pub cq_off: bool,
    /// The station app ticks even or odd when asked (1.21 on).
    pub app_slot: bool,
    /// A CQ pressed while a transmission was going out, sent when that one ends (never in its middle).
    pub cq_wait: Option<CqWait>,
    /// The number of the settings reading `env` comes from, and of the last change to the PSK switch: an older reading
    /// never undoes a newer one.
    pub env_read: u64,
    pub gate_read: u64,
    pub psk_set: u64,
    /// What a rule under the lock asked for without being handed the list ([`super::hub::Hub::with`] runs it).
    pub fx: Vec<super::hub_answer::Effect>,
    /// What was pressed or done, for the log: [`super::hub::Hub::with`] hands it over.
    pub acted: Vec<crate::digital::actions::Action>,
    /// What sent the Halt being carried out.
    pub halt_by: String,
    pub slots: Vec<Slot>,
    /// Every sender heard in the last 10 minutes: a Halt goes to all of them, so neither a forged goodbye nor packets
    /// from other ports can draw it away from the real WSJT-X.
    pub heard: Vec<Sender>,
    /// When a sender last had to make way: more pose as WSJT-X than a Halt can go to.
    pub overflow_at: f64,
    /// Fresh decodes written to the log in the 15 seconds that began then, and QSOs taken in that minute.
    pub kept: (f64, u32),
    pub taken: (f64, u32),
    /// Which address each id was first heard from, and when last.
    pub pins: HashMap<String, (String, f64)>,
    pub timers: Vec<Timer>,
    pub order: u64,
    pub seq: u64,
    pub log_changed: bool,
    pub last_heard: Option<String>,
    pub sock: Option<Arc<UdpSocket>>,
    pub listening: Listening,
    pub env: Env,
    // ── what the operator, a Halt and a job did last ──
    pub replied_at: f64,
    /// `replied_at` as of the last answer or call that did go out: what a click that fails to go out is put back to.
    pub replied_ok: f64,
    /// The clock as last seen by a packet, a click, a Halt or a job.
    pub clock_at: f64,
    pub halted_at: f64,
    pub job_at: f64,
    pub halts: u64,
    pub calls: u64,
    // ── the station app ──
    pub audio: AudioState,
    pub no_power_band: Option<String>,
    pub hold_asked_at: f64,
    pub page_at: f64,
    pub enable_at: Option<f64>,
    pub enable_for: Option<EnableFor>,
    pub move_ask: Option<(u64, TxMove)>,
    pub restart: Restart,
    pub restart_rig_at: Option<f64>,
    pub restart_rig: Asked,
    pub start_wsjtx_at: Option<f64>,
    pub start_wsjtx: Asked,
    // ── holds ──
    pub hold: Option<(String, f64)>,
    pub features: IndexMap<String, String>,
    // ── radio side ──
    pub boost: Boost,
    pub boost_busy: bool,
    /// The timer of each instance's report (boost).
    pub boost_timer: HashMap<u64, u64>,
    pub orphans: HashMap<u64, Orphaned>,
    pub keep_wide: KeepWide,
    pub awards: Option<(Instant, serde_json::Value)>,
    pub awards_sent: f64,
    /// Halts pressed, counted before anything is locked.
    pub pressed: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Test hook: a Halt is pressed between the first and the second packet of the next answer.
    pub halt_between: bool,
    /// For tests: the next packet cannot be sent.
    pub fail_send: std::sync::atomic::AtomicBool,
}

impl Default for Inner {
    fn default() -> Inner {
        Inner {
            fx: vec![],
            acted: vec![],
            halt_by: String::new(),
            env_read: 0,
            gate_read: 0,
            psk_set: 0,
            slots: Vec::new(),
            heard: vec![],
            overflow_at: f64::NEG_INFINITY,
            kept: (f64::NEG_INFINITY, 0),
            taken: (f64::NEG_INFINITY, 0),
            pins: HashMap::new(),
            timers: Vec::new(),
            order: 0,
            seq: 0,
            log_changed: false,
            last_heard: None,
            sock: None,
            listening: Listening {
                port: 0,
                error: None,
            },
            env: Env::default(),
            replied_at: f64::NEG_INFINITY,
            replied_ok: f64::NEG_INFINITY,
            clock_at: f64::NEG_INFINITY,
            halted_at: f64::NEG_INFINITY,
            job_at: f64::NEG_INFINITY,
            halts: 0,
            calls: 0,
            audio: AudioState::default(),
            no_power_band: None,
            hold_asked_at: f64::NEG_INFINITY,
            page_at: f64::NEG_INFINITY,
            enable_at: None,
            enable_for: None,
            cq_slot: None,
            cq_wait: None,
            cq_off: false,
            app_slot: false,
            move_ask: None,
            restart: Restart::default(),
            restart_rig_at: None,
            restart_rig: Asked::default(),
            start_wsjtx_at: None,
            start_wsjtx: Asked::default(),
            hold: None,
            features: IndexMap::new(),
            boost: Boost::default(),
            boost_busy: false,
            boost_timer: HashMap::new(),
            orphans: HashMap::new(),
            keep_wide: KeepWide::default(),
            awards: None,
            awards_sent: 0.0,
            pressed: Default::default(),
            halt_between: false,
            fail_send: false.into(),
        }
    }
}

/// The lock, the clock and the server it belongs to: what a rule's caller needs.
pub struct Ctx<'a> {
    pub app: &'a AppState,
    pub now: f64,
}

#[allow(clippy::cast_precision_loss)]
pub fn now_ms(app: &AppState) -> f64 {
    super::clock_ms(app) as f64
}

impl<'a> Ctx<'a> {
    pub fn new(app: &'a AppState) -> Ctx<'a> {
        Ctx {
            app,
            now: now_ms(app),
        }
    }
}

impl Inner {
    pub fn marks(&self) -> Marks {
        Marks {
            replied_at: self.replied_at,
            stop_at: self.halted_at.max(self.job_at),
            halts: self.halts,
            calls: self.calls,
        }
    }

    /// An instance that is in no list: it takes one logged QSO and goes.
    pub fn add_unlisted(&mut self, id: &str, address: &str, port: u16, now: f64) -> u64 {
        let inst = Instance::new(id, address, port, now);
        let born = inst.born;
        self.slots.push(Slot {
            inst,
            listed: false,
            noted: 0,
            swr: None,
        });
        born
    }

    pub fn listed(&self) -> Vec<usize> {
        (0..self.slots.len())
            .filter(|&k| self.slots[k].listed)
            .collect()
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.slots.iter().position(|s| s.listed && s.inst.id == id)
    }

    pub fn by_born(&self, born: u64) -> Option<usize> {
        self.slots.iter().position(|s| s.inst.born == born)
    }

    /// `pick`: the one asked for, else the one heard from last (the first added among equals).
    pub fn pick(&self, id: Option<&str>) -> Option<usize> {
        if let Some(id) = id {
            return self.find(id);
        }
        let mut best: Option<usize> = None;
        for k in self.listed() {
            if best.is_none_or(|b| self.slots[k].inst.last_seen > self.slots[b].inst.last_seen) {
                best = Some(k);
            }
        }
        best
    }

    pub fn timer(&mut self, ms: f64, born: u64, job: Job) -> u64 {
        self.order += 1;
        let ms = if ms.is_finite() {
            ms.clamp(0.0, 1e10)
        } else {
            0.0
        };
        self.timers.push(Timer {
            due: Instant::now() + Duration::from_secs_f64(ms / 1000.0),
            n: self.order,
            born,
            job,
        });
        self.order
    }

    /// The timer that is due, oldest first. `safety`: a Halt's repeats and the SWR guard, or all the others.
    pub fn take_due(&mut self, now: Instant, safety: bool) -> Option<Timer> {
        let i = self
            .timers
            .iter()
            .enumerate()
            .filter(|(_, t)| t.due <= now && t.job.safety() == safety)
            .min_by_key(|(_, t)| (t.due, t.n))
            .map(|(i, _)| i)?;
        Some(self.timers.remove(i))
    }

    pub fn next_due(&self, safety: bool) -> Option<Instant> {
        self.timers
            .iter()
            .filter(|t| t.job.safety() == safety)
            .map(|t| t.due)
            .min()
    }

    /// Instances nothing holds any more.
    pub fn sweep(&mut self) {
        let held: std::collections::HashSet<u64> = self.timers.iter().map(|t| t.born).collect();
        self.slots
            .retain(|s| s.listed || held.contains(&s.inst.born));
        let born: std::collections::HashSet<u64> = self.slots.iter().map(|s| s.inst.born).collect();
        self.orphans.retain(|b, _| born.contains(b));
        self.boost_timer.retain(|b, _| born.contains(b));
    }

    pub fn helper_on(&self, now: f64) -> bool {
        helper_on(&self.audio, now)
    }

    /// `heldReason`: a hold, a feature's (not for the tuner), or a job that has the radio.
    pub fn held_reason(&self, cx: &Ctx, for_wsjtx: bool) -> Option<String> {
        let job = self.env.active.and_then(|r| cx.app.radio.holder(r));
        let feature = for_wsjtx
            .then(|| self.features.values().next().map(String::as_str))
            .flatten();
        guards::held_reason(
            self.hold.as_ref().map(|(r, u)| (r.as_str(), *u)),
            feature,
            job.as_deref(),
            cx.now,
        )
    }

    /// Why this server starts no transmission now, apart from a hold. What cannot be read counts as no.
    pub fn gate(&self, cx: &Ctx) -> Option<String> {
        if cx.app.radio.stopping() {
            return Some("the server is stopping".into());
        }
        if crate::owns::held(cx.app, "radio") {
            return Some("the two servers disagree about which of them runs the radio, so nothing is transmitted".into());
        }
        if !self.env.ack {
            return Some(
                "accept the control operator notice on the setup page before transmitting".into(),
            );
        }
        if let Some(why) = self.env.cls.unreadable() {
            return Some(why.to_string());
        }
        if let Some(r) = self.env.active
            && super::rig_watch::radio_on(cx.app, r).is_err()
        {
            return Some("the radio is off or not answering".into());
        }
        None
    }

    /// Why nothing this server sends may key WSJT-X now.
    pub fn no_tx(&self, cx: &Ctx) -> Option<String> {
        self.held_reason(cx, true).or_else(|| self.gate(cx))
    }

    /// What is known at this moment of something pressed or done to this WSJT-X.
    pub fn action(
        &self,
        k: Option<usize>,
        now: f64,
        kind: &'static str,
    ) -> crate::digital::actions::Action {
        let i = k.map(|k| &self.slots[k].inst);
        let st = i.and_then(|i| i.status.as_ref());
        crate::digital::actions::Action {
            at: now,
            kind,
            instance: i.map_or_else(String::new, |i| i.id.clone()),
            band: st.map_or_else(String::new, |s| w1giv_core::wsjtx::slot::band_of(s.dial_hz)),
            dx: st.map_or_else(String::new, |s| s.dx_call.clone()),
            tx: st.map_or_else(String::new, |s| s.tx_message.trim().to_string()),
            tx_on: st.is_some_and(|s| s.tx_enabled),
            transmitting: st.is_some_and(|s| s.transmitting),
            since_click: (self.replied_at.is_finite() && self.replied_at > 0.0)
                .then_some(now - self.replied_at),
            ..Default::default()
        }
    }

    /// What is to be kept since the last time: what was pressed or done, and the notices the log does not have.
    pub fn take_acted(&mut self, now: f64) -> Vec<crate::digital::actions::Action> {
        let mut out = std::mem::take(&mut self.acted);
        for k in 0..self.slots.len() {
            let i = &self.slots[k].inst;
            let n = (i.noted - self.slots[k].noted.min(i.noted)) as usize;
            if n == 0 {
                continue;
            }
            for x in i.notices.iter().take(n).rev() {
                out.push(crate::digital::actions::Action {
                    at: x.at,
                    result: x.text.clone(),
                    source: x
                        .level
                        .map_or_else(String::new, |l| format!("{l:?}").to_lowercase()),
                    ..self.action(Some(k), now, "notice")
                });
            }
            self.slots[k].noted = self.slots[k].inst.noted;
        }
        out
    }

    pub fn note(&mut self, k: usize, now: f64, text: impl Into<String>, level: Option<Level>) {
        self.slots[k].inst.note(now, text, level);
    }

    pub fn cq_stamp(&self) -> CqStamp {
        (self.presses(), self.calls)
    }

    pub fn presses(&self) -> u64 {
        self.pressed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A packet came from there. Full: the address with the most entries gives one up, the one heard over the shortest
    /// time, the newest of those. So neither one heard for long nor one that starts in the middle of another address's
    /// flood is lost.
    pub fn remember(&mut self, id: &str, at: SocketAddr, now: f64) {
        let fresh = |h: &Sender| now - h.last <= FORGET_MS;
        if let Some(h) = self.heard.iter_mut().find(|h| h.id == id && h.at == at)
            && fresh(h)
        {
            h.held += (now - h.last).max(0.0);
            h.last = now;
            return;
        }
        self.heard
            .retain(|h| fresh(h) && !(h.id == id && h.at == at));
        if self.heard.len() >= MAX_HEARD {
            let mut n: HashMap<std::net::IpAddr, usize> = HashMap::new();
            for h in &self.heard {
                *n.entry(h.at.ip()).or_default() += 1;
            }
            // of equals the last one, which is the newest
            let least = (0..self.heard.len()).max_by(|&a, &b| {
                let (a, b) = (&self.heard[a], &self.heard[b]);
                (n[&a.at.ip()].cmp(&n[&b.at.ip()])).then(b.held.total_cmp(&a.held))
            });
            if let Some(least) = least {
                self.heard.remove(least);
            }
            self.overflow_at = now;
        }
        self.heard.push(Sender {
            id: id.to_string(),
            at,
            held: 0.0,
            last: now,
        });
    }

    /// Whether more senders than a Halt can go to were heard lately.
    pub fn flooded(&self, now: f64) -> bool {
        now - self.overflow_at <= FORGET_MS
    }

    /// The senders heard lately that are not where a listed instance is now, the one heard for longest first.
    pub fn elsewhere(&self, now: f64) -> Vec<&Sender> {
        let mut out: Vec<&Sender> = self
            .heard
            .iter()
            .filter(|h| {
                now - h.last <= FORGET_MS
                    && !self.find(&h.id).is_some_and(|k| {
                        let i = &self.slots[k].inst;
                        i.port == h.at.port() && i.address == h.at.ip().to_string()
                    })
            })
            .collect();
        out.sort_by(|a, b| b.held.total_cmp(&a.held));
        out
    }

    /// Halt Tx to them, but for those `send` has just seen to. Nothing is known of whether it arrives.
    pub fn halt_elsewhere(&mut self, auto_only: bool, seen_to: &[usize], now: f64) {
        let Some(sock) = &self.sock else { return };
        let mut full = false;
        for h in self.elsewhere(now) {
            let seen = |&k: &usize| {
                let i = &self.slots[k].inst;
                i.id == h.id && i.address == h.at.ip().to_string()
            };
            if !seen_to.iter().any(seen) {
                let sent = sock.send_to(&Outgoing::HaltTx { auto_only }.bytes(&h.id), h.at);
                full |= sent.is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock);
            }
        }
        // no room left to send: not everybody got it, and the answer says so
        if full {
            self.overflow_at = now;
        }
    }

    /// One more in this window, or no: a flood must not fill the log, which is never pruned.
    pub fn one_more(window: &mut (f64, u32), ms: f64, max: u32, now: f64) -> bool {
        if now - window.0 >= ms || now < window.0 {
            *window = (now, 0);
        }
        window.1 = window.1.saturating_add(1);
        window.1 <= max
    }

    pub fn crowded(&self, now: f64) -> bool {
        w1giv_core::wsjtx::link::crowded(
            self.slots.iter().filter(|s| s.listed).map(|s| &s.inst),
            &self.env.allow,
            now,
        )
    }

    /// Send bytes to an instance. Never blocks.
    pub fn send_bytes(&self, k: usize, bytes: &[u8]) -> Result<(), String> {
        if self
            .fail_send
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err("a test's send failure".into());
        }
        let Some(sock) = &self.sock else {
            return Err(NOT_LISTENING.into());
        };
        let i = &self.slots[k].inst;
        let ip = i
            .address
            .parse()
            .map_err(|_| format!("not an address: {}", i.address))?;
        sock.send_to(bytes, SocketAddr::new(ip, i.port))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Every packet for WSJT-X but a Replay goes this way. One that would key the radio is not sent while nothing may:
    /// this is the last word, after whatever the rules decided.
    pub fn send(&mut self, cx: &Ctx, k: usize, o: &Outgoing) -> Result<(), String> {
        let keys = matches!(
            o,
            Outgoing::Reply(_) | Outgoing::FreeText { send: true, .. }
        );
        if keys && let Some(why) = self.no_tx(cx) {
            let text = format!("Nothing was sent to WSJT-X: {why}.");
            if !self.slots[k]
                .inst
                .notices
                .first()
                .is_some_and(|n| n.text == text)
            {
                self.note(k, cx.now, text, Some(Level::Warn));
            }
            return Err(why);
        }
        // the operator's Halt and its repeats are one line (`halt_all`)
        if matches!(o, Outgoing::HaltTx { .. }) && cx.now - self.halted_at > 2000.0 {
            let a = self.action(Some(k), cx.now, "stop");
            self.acted.push(a);
        }
        if keys {
            self.slots[k].inst.keyed_at = Some(cx.now);
            self.slots[k].inst.late_press = None;
        }
        let Instance { id, address, .. } = &self.slots[k].inst;
        let bytes = o.bytes(id);
        let sent = self
            .send_bytes(k, &bytes)
            .inspect_err(|e| eprintln!("wsjtx: {e}"));
        // a Halt also goes to the other ports this id was heard on. Not to other addresses: a Halt the server decides on by
        // itself must not stop a second computer of the operator's. The operator's own goes to everybody (halt_all)
        if let (Outgoing::HaltTx { .. }, Some(sock)) = (o, &self.sock) {
            for h in self.elsewhere(cx.now) {
                if h.id == *id && h.at.ip().to_string() == *address {
                    let _ = sock.send_to(&bytes, h.at);
                }
            }
        }
        sent
    }
}
