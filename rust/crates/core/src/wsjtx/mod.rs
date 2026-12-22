//! WSJT-X: the UDP link's codec and the rules that decide what a real radio sends, as pure functions of plain values.
//! The port of `src/features/wsjtx.ts` (all but the `Hub` class's sockets, timers and database), `cqrun.ts`,
//! `queuenext.ts`, the decisions of `boost.ts`, `rxwidth.ts`, `txaudio.ts`, `unlogged.ts`, the clear-spot part of
//! `digital/bands.ts`, and the packet and timing rules of `pskupload.ts`. 60 m is [`crate::rules60`].
//!
//! - [`codec`]: the packets
//! - [`types`]: Status, Decode, the instance
//! - [`text`], [`slot`]: what a message says; the slot sums
//! - [`link`]: who may talk, which instances are kept
//! - [`decodes`], [`contact`]: a decode, and what is answered by itself
//! - [`answer`], [`cq`], [`cqrun`], [`queue`], [`spot`]: answering, calling CQ, queue next, the clear spot
//! - [`status`], [`guards`], [`drive`], [`boost`]: what a Status changes and what stops a transmission
//! - [`logged`], [`unlogged`]: a logged QSO
//! - [`configure`], [`psk_upload`]
//!
//! Rules that change an [`types::Instance`] do so themselves and hand back [`act::Act`]s for the rest, in order.
//!
//! # What the hub owes the rules
//!
//! `server/tests/support/wsjtx_world*.rs` is a working small hub, compared with the TypeScript event by event.
//!
//! - **Marks**: the hub keeps its last click, last Halt, last job and the two counts, and passes them as
//!   [`answer::Marks`] as they are at that moment, never as they were when something was planned. A Halt and a job each
//!   count in `halts`; the CQ button, and a click that is answered at once, count in `calls`.
//! - **A packet**: forget instances silent for [`link::FORGET_MS`]; [`link::may_start`]; a Close drops the instance.
//!   An instance object that is gone keeps its timers ([`types::Instance::born`] tells a new one from it).
//! - **A new instance**: ask for a Replay 500 ms later.
//! - **A Status**: the order in [`status`]; after it, hand back what was asked for ([`guards::power_read`],
//!   [`guards::shift_read`]). The SWR guard reads once a second ([`guards::swr_tick`]) until it says something.
//! - **A decode**: push it ([`decodes`]), then [`contact::react`], the only way in. [`contact::React::Reply`]: boost,
//!   then [`contact::reply_go`]. [`contact::React::CqAnswer`]: after the wait, [`contact::cq_auto_go`].
//! - **An answer** ([`answer::answer`]): take each packet with [`answer::Answer::next`] just before sending it.
//! - **A click**: [`answer::answer_click`], [`answer::slot_plan`], [`answer::SlotWait`], [`answer::go_check`],
//!   [`answer::clear_spot`], the move, [`answer::Disturb::check`] again, then the answer.
//! - **A move of the Tx frequency**: [`answer::MoveWait`] with a [`drive::TxMove`] for the app's next poll.
//! - **A CQ** ([`act::Act::CallCq`], or the operator's): [`cq::cq_move`], the move, not when disturbed, and for a run
//!   not unless [`cq::still_calls`]; [`cq::send_cq`]; [`cq::start_run`] for the operator's, [`cq::call_done`] for a
//!   run's, sent or not.
//! - **The app's poll**: [`drive::enable_tx`], [`drive::poll_ms`], [`drive::drive_step`], [`drive::take_move`],
//!   [`drive::tick_hold`], [`drive::restart_step`], [`drive::resume_cq`].
//! - **Twice a second**, per instance: [`cq::cq_tick`], then [`cq::queue_tick`].
//! - **Every 5 s**, per instance until one is done or unkeyed: [`guards::orphan`], then read PTT,
//!   [`guards::orphan_read`] with who holds the radio. Also [`drive::KeepWide`], [`boost::Boost`] (its timer, once a second, Halt).
//! - **A logged QSO** ([`logged`], [`unlogged`]): a copy waiting for a 73 is removed only after the newer one is in;
//!   one the log refuses is kept as still waiting. One the log could not be written for and kept for a
//!   73 goes in without that hold when [`logged::signed_off`].
//! - **Halt**: note the time; drop the CQ to resume, the asked press and move; [`guards::halted`] on every instance;
//!   arm the repeats ([`guards::HALT_AGAIN_MS`], [`guards::halt_again_due`], [`guards::still_on`]) before sending, and
//!   send to each even when one fails. All of it also with no instance.
//! - **A job takes the radio**: the same drops and [`guards::job_took_radio`].
//! - **The license**: [`crate::privileges::class_setting`]; anything that keys refuses
//!   [`crate::privileges::ClassSetting::unreadable`].

pub mod act;
pub mod answer;
pub mod boost;
pub mod codec;
pub mod configure;
pub mod contact;
pub mod cq;
pub mod cqrun;
pub mod decodes;
pub mod drive;
pub mod guards;
pub mod link;
pub mod logged;
pub mod psk_upload;
pub mod queue;
pub mod slot;
pub mod spot;
pub mod status;
pub mod text;
pub mod types;
pub mod unlogged;

pub use act::{Act, Outgoing};
pub use codec::{Parsed, parse};
pub use types::{Decode, DecodeOut, Instance, Status, WConfigure};
