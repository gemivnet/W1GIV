//! The pure parts of the contact under way (`digital/strip.ts`): what was sent and got, and when a decode was.

use super::messages::{Read, What};

/// One of our transmissions.
#[derive(Debug, Clone)]
pub struct Sent {
    pub r: Read,
    pub at: i64,
    pub msg: String,
    pub band: String,
    pub freq: f64,
    pub mode: String,
}

/// A saved message of theirs to us.
#[derive(Debug, Clone)]
pub struct Got {
    pub r: Read,
    pub at: i64,
    pub msg: String,
}

/// The last run of messages between us and a station.
#[derive(Debug, Clone)]
pub struct Exchange {
    pub call: String,
    pub band: String,
    pub mine: Vec<Sent>,
    pub theirs: Vec<Got>,
    pub start: i64,
}

/// Whether both reports went across: (sent, received).
pub fn both_reports(x: &Exchange) -> Option<(String, String)> {
    let sent = x.mine.iter().rev().find_map(|m| m.r.report.clone())?;
    let rcvd = x.theirs.iter().rev().find_map(|m| m.r.report.clone())?;
    let first = x.mine.iter().find(|s| s.r.report.is_some())?.at;
    x.theirs
        .iter()
        .any(|m| {
            m.at > first && matches!(m.r.what, What::Rreport | What::Roger | What::SeventyThree)
        })
        .then_some((sent, rcvd))
}

const DAY: i64 = 86_400_000;

/// When a decode's period started, from its HHMMSS.
pub fn decode_at(utc: &str, now: i64) -> Option<i64> {
    let b = utc.as_bytes();
    if b.len() != 6 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = |i: usize| i64::from((b[i] - b'0') * 10 + (b[i + 1] - b'0'));
    let t = now.div_euclid(DAY) * DAY + (n(0) * 3600 + n(2) * 60 + n(4)) * 1000;
    Some(if t > now + 60_000 { t - DAY } else { t })
}
