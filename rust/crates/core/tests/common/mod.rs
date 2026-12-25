//! A made-up instance for the rule tests (invented calls only).
#![allow(dead_code)]

use w1giv_core::wsjtx::answer::Marks;
use w1giv_core::wsjtx::types::{Caller, Decode, DecodeOut, Instance, LastTx, Status};

/// A slot boundary of FT8 and FT4.
pub const T: f64 = 1_770_000_000_000.0;
pub const ME: &str = "N0CALL";
pub const NONE: Marks = Marks {
    replied_at: f64::NEG_INFINITY,
    stop_at: f64::NEG_INFINITY,
    halts: 0,
    calls: 0,
};

pub fn status() -> Status {
    Status {
        dial_hz: 14_074_000.0,
        mode: "FT8".into(),
        de_call: ME.into(),
        tx_df: 1500,
        ..Status::default()
    }
}

pub fn calling(dx: &str, message: &str) -> Status {
    Status {
        dx_call: dx.into(),
        tx_message: message.into(),
        tx_enabled: true,
        ..status()
    }
}

pub fn inst(now: f64) -> Instance {
    let mut i = Instance::new("w", "192.0.2.1", 2237, now);
    i.status = Some(status());
    i
}

/// The decode of `message`, heard at `at` (not yet pushed).
pub fn heard(message: &str, at: f64) -> DecodeOut {
    let w: Vec<&str> = message.split(' ').collect();
    let cq = w[0] == "CQ";
    let call = w.get(1).map(|c| (*c).to_string());
    DecodeOut {
        d: Decode {
            is_new: true,
            time_ms: (at % 86_400_000.0) as u32,
            df: 900.0,
            mode: "~".into(),
            message: message.into(),
            ..Decode::default()
        },
        utc: format!("{}", (at / 1000.0) as u64 % 1_000_000),
        at,
        band: Some("20M".into()),
        cq,
        call,
        to_me: w[0] == ME,
        ..DecodeOut::default()
    }
}

/// `call` addressed us with `message` at `at`.
pub fn addressed(i: &mut Instance, call: &str, message: &str, at: f64) {
    i.addressed.insert(
        format!("{call}|20M"),
        Caller {
            call: call.into(),
            band: "20M".into(),
            at,
            utc: format!("{}", (at / 1000.0) as u64 % 1_000_000),
            snr: -5,
            message: message.into(),
        },
    );
}

/// Our last transmission: `message`, from `start` to 12.6 s later.
pub fn sent_last(i: &mut Instance, message: &str, start: f64) {
    i.last_tx = Some(LastTx {
        start,
        end: start + 12_600.0,
        message: message.into(),
    });
}
