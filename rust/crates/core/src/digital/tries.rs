//! Our calls to stations as runs of transmissions, and what our own transmissions show (`digital/tries.ts`, without its
//! queries).

use super::messages::{Read, What, read};
use crate::jsutil::to_fixed;

pub const GAP_MS: i64 = 5 * 60_000;
pub const HOUR: i64 = 3_600_000;

pub fn period_ms(mode: &str) -> i64 {
    match mode.to_uppercase().as_str() {
        "FT4" => 7500,
        "FT8" => 15_000,
        _ => 60_000,
    }
}

pub fn same_call(a: Option<&str>, b: &str) -> bool {
    a.is_some_and(|a| a == b.to_uppercase())
}

/// A transmission as `perf_tx` holds it.
#[derive(Debug, Clone)]
pub struct Tx {
    pub start: i64,
    pub end: i64,
    pub band: String,
    pub mode: String,
    pub msg: String,
    pub fwd: Option<f64>,
    pub swr: Option<f64>,
    pub what: What,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub call: String,
    pub band: String,
    pub mode: String,
    pub txs: Vec<Tx>,
}

/// Runs of transmissions to one station on one band; a CQ or 5 minutes ends a run, and so does another station unless
/// `interleaved`: then working someone in between and coming back is one try.
pub fn group_tries(txs: Vec<Tx>, me: &str, interleaved: bool) -> Vec<Group> {
    let mut out: Vec<Group> = vec![];
    // the first run that a CQ has not closed
    let mut open = 0;
    for mut t in txs {
        let r = read(&t.msg, "");
        let call =
            r.to.filter(|_| r.what != What::Cq && same_call(r.from.as_deref(), me));
        let Some(call) = call else {
            open = out.len();
            continue;
        };
        t.what = r.what;
        let from = if interleaved {
            open
        } else {
            open.max(out.len().saturating_sub(1))
        };
        let run = out[from..].iter_mut().rfind(|g| {
            g.call == call
                && g.band == t.band
                && g.txs.last().is_some_and(|l| t.start - l.start <= GAP_MS)
        });
        match run {
            Some(g) => g.txs.push(t),
            None => out.push(Group {
                call,
                band: t.band.clone(),
                mode: t.mode.clone(),
                txs: vec![t],
            }),
        }
    }
    out
}

/// A tail-end: the last heard of the station before our first call, at most two periods earlier, was its RR73, RRR or
/// 73 to someone else.
pub fn is_tail(last: Option<(&Read, i64)>, first_at: i64, p: i64, me: &str) -> bool {
    last.is_some_and(|(r, at)| {
        first_at - at <= 2 * p + 2000
            && matches!(r.what, What::Roger | What::SeventyThree)
            && r.to.is_some()
            && !same_call(r.to.as_deref(), me)
    })
}

/// A notice the server gave, with its time in ms.
#[derive(Debug, Clone)]
pub struct Notice {
    pub at: Option<i64>,
    pub text: String,
    pub bad: bool,
}

/// `text.split(/(?<=[.:]) /)[0].replace(/:$/, '.')`.
fn first_sentence(text: &str) -> String {
    let b = text.as_bytes();
    let end = (1..b.len())
        .find(|&i| b[i] == b' ' && matches!(b[i - 1], b'.' | b':'))
        .unwrap_or(b.len());
    let head = &text[..end];
    match head.strip_suffix(':') {
        Some(h) => format!("{h}."),
        None => head.to_string(),
    }
}

/// Something wrong at our end over these transmissions, in words.
pub fn our_fault(txs: &[Tx], p: i64, swr_stop: f64, notices: &[Notice]) -> Option<String> {
    let (first, last) = (txs.first()?, txs.last()?);
    let mut metered = txs.iter().filter_map(|t| t.fwd).peekable();
    if metered.peek().is_some() && metered.all(|f| f < 1.0) {
        return Some("Your radio put out 0 W.".into());
    }
    let swr = txs.iter().fold(f64::NEG_INFINITY, |m, t| {
        super::js_max(m, t.swr.unwrap_or(0.0))
    });
    if swr >= swr_stop {
        return Some(format!("Your SWR was {}.", to_fixed(swr, 1)));
    }
    let (from, to) = (first.start, last.end + 2000);
    if let Some(n) = notices
        .iter()
        .find(|n| n.bad && n.at.is_some_and(|a| a >= from && a <= to))
    {
        return Some(first_sentence(&n.text));
    }
    if txs
        .iter()
        .all(|t| ((t.end - t.start) as f64) < 0.4 * p as f64)
    {
        return Some("Your transmission was cut short.".into());
    }
    None
}
