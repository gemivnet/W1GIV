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
        }
    }
}

pub struct Slot {
    pub inst: Instance,
    /// A closed or forgotten instance stays while a timer still holds it, as the TypeScript object does.
    pub listed: bool,
    pub swr: Option<SwrWatch>,
}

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

pub struct Inner {
    /// The number of the settings reading `env` comes from, and of the last change to the PSK switch: an older reading
    /// never undoes a newer one.
    pub env_read: u64,
    pub gate_read: u64,
    pub psk_set: u64,
    /// What a rule under the lock asked for without being handed the list ([`super::hub::Hub::with`] runs it).
    pub fx: Vec<super::hub_answer::Effect>,
    pub slots: Vec<Slot>,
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
            env_read: 0,
            gate_read: 0,
            psk_set: 0,
            slots: Vec::new(),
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

    pub fn note(&mut self, k: usize, now: f64, text: impl Into<String>, level: Option<Level>) {
        self.slots[k].inst.note(now, text, level);
    }

    pub fn presses(&self) -> u64 {
        self.pressed.load(std::sync::atomic::Ordering::SeqCst)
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
        let bytes = o.bytes(&self.slots[k].inst.id);
        self.send_bytes(k, &bytes)
            .inspect_err(|e| eprintln!("wsjtx: {e}"))
    }
}
