//! What a rule asks of the hub. The rules change the [`Instance`] themselves; everything that touches the hub's own
//! state, a socket or a timer comes back as an [`Act`], to be done in order. Notes go straight into the instance,
//! except where one has to come after an answer: then it is an [`Act::Note`].

use super::codec;
use super::cqrun::RunId;
use super::types::{Decode, DecodeOut, Instance, Level, WConfigure};

/// A packet for WSJT-X.
#[derive(Debug, Clone, PartialEq)]
pub enum Outgoing {
    Reply(Decode),
    HaltTx { auto_only: bool },
    Configure(WConfigure),
    FreeText { text: String, send: bool },
}

impl Outgoing {
    /// The bytes for the instance `id`.
    pub fn bytes(&self, id: &str) -> Vec<u8> {
        match self {
            Outgoing::Reply(d) => codec::reply(id, d, 0),
            Outgoing::HaltTx { auto_only } => codec::halt_tx(id, *auto_only),
            Outgoing::Configure(c) => codec::configure(id, c),
            Outgoing::FreeText { text, send } => codec::free_text(id, text, *send),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Send(Outgoing),
    /// Nor is Enable Tx pressed for what was dropped: forget the asked press (its answer too) and the Tx frequency
    /// still to be set.
    DropPress,
    /// Answer this decode ([`super::answer::answer`]).
    Answer(Box<DecodeOut>),
    /// Answer it in this slot or the next ([`super::answer::SlotPlan`]).
    SendAnswer(Box<DecodeOut>),
    /// Call CQ with this text again, for the run `run`; `run.busy` is set until [`super::cq::call_done`]. The hub moves
    /// our signal first ([`super::cq::cq_move`], [`super::answer::MoveWait`]), then sends only when the move was not
    /// disturbed and [`super::cq::still_calls`] says so.
    CallCq {
        text: String,
        run: RunId,
    },
    Note {
        text: String,
        level: Option<Level>,
    },
}

/// A halt as a plain send: the instance's plans stay.
pub fn halt(auto_only: bool) -> Act {
    Act::Send(Outgoing::HaltTx { auto_only })
}

/// Nothing waiting to go out may go out: a held answer, the next CQ.
pub fn drop_plans(inst: &mut Instance) {
    inst.stops += 1;
    inst.run = None;
    inst.wait = None;
    inst.site_cq = None;
}

/// The server stops transmitting for a reason (SWR, 60 m, the dial moved): the plans go and Halt Tx is sent.
pub fn stop(inst: &mut Instance, auto_only: bool, now: f64) -> Vec<Act> {
    drop_plans(inst);
    inst.stopped_at = Some(now);
    inst.halt_sent = Some(now);
    vec![Act::DropPress, halt(auto_only)]
}

/// End the CQ run and say why.
pub fn end_run(inst: &mut Instance, why: &str, stopped: bool, now: f64) -> Vec<Act> {
    inst.run = None;
    if stopped {
        inst.stopped_at = Some(now);
    }
    inst.site_cq = None;
    inst.note(now, format!("CQ stopped: {why}."), Some(Level::Warn));
    vec![Act::DropPress]
}
