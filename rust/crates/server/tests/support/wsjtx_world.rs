//! A small hub over `w1giv_core::wsjtx`, in the TypeScript Hub's order, with the same made-up log and radio as
//! `support/wsjtx-fuzz.ts`: what goes on the wire and what becomes of the instances, event by event. It decides
//! nothing itself: every "may it go out" is the core's.

use serde_json::{Value, json};
use std::collections::HashMap;
use w1giv_core::privileges::{ClassSetting, class_setting};
use w1giv_core::rules60::gain_dbd;
use w1giv_core::wsjtx::answer::{Disturb, Marks, MoveWait, SlotWait};
use w1giv_core::wsjtx::codec::{self, Parsed};
use w1giv_core::wsjtx::contact::Decided;
use w1giv_core::wsjtx::cqrun::RunId;
use w1giv_core::wsjtx::drive::{AudioState, EnableFor, Restart, TxMove};
use w1giv_core::wsjtx::guards::{self, SwrGuard};
use w1giv_core::wsjtx::link;
use w1giv_core::wsjtx::status;
use w1giv_core::wsjtx::types::{Decode, DecodeOut, Instance};
use w1giv_core::wsjtx::{act, answer};

#[path = "wsjtx_world_events.rs"]
mod events;
#[path = "wsjtx_world_hub.rs"]
mod hub;
#[path = "wsjtx_world_log.rs"]
mod log;
#[path = "wsjtx_world_view.rs"]
mod view;

enum Job {
    Replay,
    EnableCheck {
        call: String,
        halts: u64,
    },
    Wait(Box<Waiting>),
    /// The app has set the Tx frequency.
    Moved {
        df: f64,
    },
    MoveStep(Box<Moving>),
    ClearShift {
        rid: i64,
    },
    CqAuto {
        d: Box<Decode>,
        call: String,
        decided: Decided,
    },
    Resend {
        then: Marks,
        auto: bool,
    },
    Swr,
}

struct Waiting {
    wait: SlotWait,
    go: Going,
}

/// An answer on its way.
struct Going {
    d: DecodeOut,
    disturb: Disturb,
    ps: f64,
    next: bool,
}

struct Moving {
    wait: MoveWait,
    ask: u64,
    then: Then,
}

/// What a move of the Tx frequency is for.
enum Then {
    Answer(Box<Going>),
    Cq {
        text: String,
        run: Option<RunId>,
        spot: f64,
        helper: bool,
    },
}

struct Timer {
    at: f64,
    n: u64,
    /// The instance it belongs to: its place in [`World::slots`].
    k: usize,
    job: Job,
}

/// One instance object. The TypeScript's timers go on holding one that is no longer listed, so none is removed.
struct Slot {
    inst: Instance,
    listed: bool,
    swr: Option<(SwrGuard, status::SwrLimits, u64)>,
    last: HashMap<&'static str, Value>,
}

pub struct World {
    now: f64,
    timers: Vec<Timer>,
    order: u64,
    slots: Vec<Slot>,
    /// Which address an id is pinned to: only when it was last heard is needed here.
    pins: HashMap<String, f64>,
    out: Vec<String>,
    state: HashMap<String, String>,
    cls: ClassSetting,
    gain: f64,
    cq_wait: f64,
    seq: u64,
    holder: Option<String>,
    freed_at: Option<f64>,
    reading: Value,
    shift: Value,
    power: Value,
    held: Option<String>,
    helper: bool,
    audio: AudioState,
    no_power_band: Option<String>,
    hold_asked_at: f64,
    replied_at: f64,
    clock_at: f64,
    halted_at: f64,
    job_at: f64,
    halts: u64,
    calls: u64,
    page_at: f64,
    enable_at: Option<f64>,
    enable_for: Option<EnableFor>,
    restart: Restart,
    move_ask: Option<(u64, TxMove)>,
    /// How long the app takes to set the Tx frequency; None: it never does.
    move_ms: Option<f64>,
    poll: Option<Value>,
    last: HashMap<&'static str, Value>,
}

fn state_of(v: &Value) -> HashMap<String, String> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
        .collect()
}

impl World {
    pub fn new(c: &Value) -> World {
        let start = c["start"].as_f64().unwrap();
        World {
            now: start,
            timers: Vec::new(),
            order: 0,
            slots: Vec::new(),
            pins: HashMap::new(),
            out: Vec::new(),
            state: state_of(&c["state"]),
            cls: class_setting(c["cls"].as_str()),
            gain: gain_dbd(c["gain"].as_str()),
            cq_wait: c["cqWait"].as_f64().unwrap(),
            seq: 0,
            holder: None,
            freed_at: None,
            reading: json!({ "status": "offline" }),
            shift: json!({ "rid": 1, "shift": "None" }),
            power: json!({ "rid": 1, "watts": null }),
            held: None,
            helper: false,
            audio: AudioState::default(),
            no_power_band: None,
            hold_asked_at: f64::NEG_INFINITY,
            replied_at: f64::NEG_INFINITY,
            clock_at: f64::NEG_INFINITY,
            halted_at: f64::NEG_INFINITY,
            job_at: f64::NEG_INFINITY,
            halts: 0,
            calls: 0,
            page_at: f64::NEG_INFINITY,
            enable_at: None,
            enable_for: None,
            restart: Restart::default(),
            move_ask: None,
            move_ms: c["moveMs"].as_f64(),
            poll: None,
            last: HashMap::new(),
        }
    }

    fn marks(&self) -> Marks {
        Marks {
            replied_at: self.replied_at,
            stop_at: self.halted_at.max(self.job_at),
            halts: self.halts,
            calls: self.calls,
        }
    }

    fn timer(&mut self, ms: f64, k: usize, job: Job) -> u64 {
        self.order += 1;
        self.timers.push(Timer {
            at: self.now + ms,
            n: self.order,
            k,
            job,
        });
        self.order
    }

    fn advance(&mut self, to: f64) {
        loop {
            let due = self
                .timers
                .iter()
                .enumerate()
                .filter(|(_, t)| t.at <= to)
                .min_by(|a, b| a.1.at.total_cmp(&b.1.at).then(a.1.n.cmp(&b.1.n)))
                .map(|(i, _)| i);
            let Some(i) = due else { break };
            let t = self.timers.remove(i);
            self.now = t.at;
            self.fire(t);
        }
        self.now = to;
    }

    fn helper_on(&self) -> bool {
        w1giv_core::wsjtx::drive::helper_on(&self.audio, self.now)
    }
    fn send(&mut self, k: usize, o: &act::Outgoing) {
        let bytes = o.bytes(&self.slots[k].inst.id);
        self.out.push(codec_hex(&bytes));
    }
    fn listed(&self) -> Vec<usize> {
        (0..self.slots.len())
            .filter(|&k| self.slots[k].listed)
            .collect()
    }
    fn find(&self, id: &str) -> Option<usize> {
        self.listed()
            .into_iter()
            .find(|&k| self.slots[k].inst.id == id)
    }

    /// `Hub.handle`: who is listed, and the packet to the rule.
    fn handle(&mut self, bytes: &[u8]) {
        let Some(m) = codec::parse(bytes) else { return };
        let now = self.now;
        let id = m.id().to_string();
        self.settle_clock();
        for s in &mut self.slots {
            if s.listed && link::forgotten(&s.inst, now) {
                s.listed = false;
            }
        }
        self.pins.retain(|_, at| now - *at <= link::PIN_MS);
        let k = match self.find(&id) {
            Some(k) => k,
            None => {
                let status = match &m {
                    Parsed::Status { status, .. } => Some(status.as_ref()),
                    _ => None,
                };
                let close = matches!(m, Parsed::Close { .. });
                if !link::may_start(self.pins.contains_key(&id), close, status) {
                    return;
                }
                self.slots.push(Slot {
                    inst: Instance::new(&id, "127.0.0.1", 2237, now),
                    listed: true,
                    swr: None,
                    last: HashMap::new(),
                });
                let k = self.slots.len() - 1;
                self.timer(500.0, k, Job::Replay);
                k
            }
        };
        self.pins.insert(id, now);
        self.slots[k].inst.last_seen = now;
        match m {
            Parsed::Status { status, .. } => self.on_status(k, *status),
            Parsed::Decode { decode, .. } => self.on_decode(k, decode),
            Parsed::Close { .. } => self.slots[k].listed = false,
            _ => {}
        }
    }

    fn set_tx_df(&mut self, k: usize, df: f64) {
        if let Some(s) = self.slots[k].inst.status.as_mut() {
            s.tx_df = df as u32;
        }
    }

    fn halted(&mut self, k: usize) {
        let now = self.now;
        guards::halted(&mut self.slots[k].inst, now);
    }

    fn answered_note(&mut self, k: usize, g: &Going) {
        let now = self.now;
        answer::answered_note(&mut self.slots[k].inst, &g.d, g.ps, g.next, now);
    }
}

pub fn codec_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
