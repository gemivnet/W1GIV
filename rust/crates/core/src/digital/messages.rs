//! What an FT8-style message says (`read` in `digital/messages.ts`).

use super::{grid4, words};
use crate::jsutil::len16;

/// What a message says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Cq,
    Call,
    Grid,
    Report,
    Rreport,
    Roger,
    SeventyThree,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    pub from: Option<String>,
    pub to: Option<String>,
    pub what: What,
    /// The report in it, "-12".
    pub report: Option<String>,
}

fn bare(x: &str) -> String {
    x.chars()
        .filter(|c| !matches!(c, '<' | '>' | ';'))
        .collect::<String>()
        .to_uppercase()
}

pub fn is_call(x: &str) -> bool {
    len16(x) >= 3
        && x.bytes().any(|c| c.is_ascii_digit())
        && x.bytes().any(|c| c.is_ascii_uppercase())
}

fn or_none(x: String) -> Option<String> {
    is_call(&x).then_some(x)
}

/// `/^[+-]\d{2}$/`.
fn report(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 3 && matches!(b[0], b'+' | b'-') && b[1].is_ascii_digit() && b[2].is_ascii_digit()
}

/// Read an FT8-style message. `me` matters only for a Fox message, which speaks to two stations at once.
pub fn read(message: &str, me: &str) -> Read {
    let up = message.to_uppercase();
    let w = words(&up);
    let none = |what| Read {
        from: None,
        to: None,
        what,
        report: None,
    };
    if w[0] == "CQ" || w[0] == "QRZ" {
        let call = w[1..].iter().map(|x| bare(x)).find(|x| {
            is_call(x) && !(x.len() == 3 && x.bytes().all(|c| c.is_ascii_digit())) && !grid4(x)
        });
        return Read {
            from: call,
            ..none(What::Cq)
        };
    }
    if w.len() >= 4 && w[1].ends_with(';') {
        let from = or_none(bare(w[3]));
        if !me.is_empty() && bare(w[0]) == me.to_uppercase() {
            return Read {
                from,
                to: or_none(bare(w[0])),
                what: What::Roger,
                report: None,
            };
        }
        let last = w[w.len() - 1];
        let rep = report(last).then(|| last.to_string());
        return Read {
            from,
            to: or_none(bare(w[2])),
            what: if rep.is_some() {
                What::Report
            } else {
                What::Other
            },
            report: rep,
        };
    }
    if w.len() < 2 {
        return none(What::Other);
    }
    let (to, from, last) = (or_none(bare(w[0])), or_none(bare(w[1])), w[w.len() - 1]);
    let r = |what, report: Option<String>| Read {
        from: from.clone(),
        to: to.clone(),
        what,
        report,
    };
    if w.len() == 2 {
        return r(What::Call, None);
    }
    if last == "RR73" || last == "RRR" {
        return r(What::Roger, None);
    }
    if last == "73" {
        return r(What::SeventyThree, None);
    }
    if last.strip_prefix('R').is_some_and(report) {
        return r(What::Rreport, Some(last[1..].to_string()));
    }
    if report(last) {
        return r(What::Report, Some(last.to_string()));
    }
    if grid4(last) {
        return r(
            if w[2] == "R" {
                What::Rreport
            } else {
                What::Grid
            },
            None,
        );
    }
    r(What::Other, None)
}
