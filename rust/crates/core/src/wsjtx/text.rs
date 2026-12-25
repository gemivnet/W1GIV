//! The text rules of FT8 and FT4 messages, as `src/features/wsjtx.ts` reads them: JavaScript's `trim`,
//! `toUpperCase`, `split(/\s+/)`, ASCII `\d` and string order.

use crate::jsutil;
use crate::spots::is_js_space;
use regex::Regex;
use std::sync::LazyLock;

/// `s.split(/\s+/)`: one "" for an empty string, and a "" first or last where there is white space at an end.
pub fn split_ws(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    for (i, c) in s.char_indices() {
        if is_js_space(c) {
            if !in_space {
                out.push(&s[start..i]);
                in_space = true;
            }
        } else if in_space {
            start = i;
            in_space = false;
        }
    }
    out.push(if in_space { "" } else { &s[start..] });
    out
}

/// `m.trim().toUpperCase().split(/\s+/)`: never empty.
pub fn words(m: &str) -> Vec<String> {
    let up = jsutil::trim(m).to_uppercase();
    split_ws(&up).into_iter().map(str::to_string).collect()
}

/// The last word of [`words`].
pub fn last_word(m: &str) -> String {
    words(m).pop().unwrap_or_default()
}

/// `m.trim().split(/\s+/)[0]`, as it stands (no upper case).
pub fn first_word(m: &str) -> &str {
    split_ws(jsutil::trim(m)).first().copied().unwrap_or("")
}

/// A call without the hash brackets WSJT-X puts round a non-standard one: `<PJ4/K1ABC>` is `PJ4/K1ABC`.
pub fn bare(x: &str) -> String {
    x.chars()
        .filter(|c| !matches!(c, '<' | '>'))
        .collect::<String>()
        .to_uppercase()
}

/// `bare` of the first word of a message.
pub fn to_of(m: &str) -> String {
    bare(first_word(m))
}

fn two_digits(b: &[u8]) -> bool {
    b.len() == 2 && b.iter().all(u8::is_ascii_digit)
}

/// `/^[A-R]{2}\d{2}$/` (RR73 matches it).
pub fn is_grid(w: &str) -> bool {
    let b = w.as_bytes();
    b.len() == 4 && b[..2].iter().all(|c| (b'A'..=b'R').contains(c)) && two_digits(&b[2..])
}

/// A grid that is not the word RR73.
pub fn is_real_grid(w: &str) -> bool {
    w != "RR73" && is_grid(w)
}

/// `/^[+-]\d{2}$/`.
pub fn is_report(w: &str) -> bool {
    let b = w.as_bytes();
    b.len() == 3 && matches!(b[0], b'+' | b'-') && two_digits(&b[1..])
}

/// `/^R[+-]\d{2}$/`.
pub fn is_r_report(w: &str) -> bool {
    w.strip_prefix('R').is_some_and(is_report)
}

/// `/^R?[+-]\d{2}$/`.
pub fn is_any_report(w: &str) -> bool {
    is_report(w) || is_r_report(w)
}

/// `/^(RR73|RRR|73)$/`.
pub fn is_final(w: &str) -> bool {
    matches!(w, "RR73" | "RRR" | "73")
}

/// Their call to us with a grid (RR73 looks like one).
pub fn opens_with_grid(m: &str) -> bool {
    is_real_grid(&last_word(m))
}

/// What a decoded message says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedMessage {
    pub cq: bool,
    /// The sender, without hash brackets.
    pub call: Option<String>,
    pub grid: Option<String>,
    pub to_me: bool,
}

static DIRECTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^([0-9]{3}|[A-Z]{1,4})$").expect("regex"));

/// Caller and grid from a free-form FT8/FT4 message: "CQ DX K1ABC FN42", "N0CALL K1ABC -12", "K1ABC N0CALL RR73".
pub fn parse_message(msg: &str, me: &str) -> ParsedMessage {
    let w = words(msg);
    let at = |i: usize| w.get(i).map(String::as_str);
    let cq = at(0) == Some("CQ");
    let mine = me.to_uppercase();
    let is_mine = |x: Option<&str>| bare(x.unwrap_or("")) == mine;
    let mut to_me = !me.is_empty() && is_mine(at(0));
    let mut call: Option<String> = None;
    let mut grid: Option<String> = None;
    if cq {
        // drop the directed-CQ word: "DX", "POTA", "NA", a single letter, or a 3-digit number
        let rest: Vec<&String> = w.iter().skip(1).filter(|x| !DIRECTED.is_match(x)).collect();
        call = rest.first().map(|s| (*s).clone());
        grid = rest
            .get(1)
            .filter(|g| is_real_grid(g))
            .map(|g| (*g).clone());
    } else if w.len() >= 4 && w[1].ends_with(';') {
        // Fox/Hound multi-stream: "K1ABC RR73; W9XYZ <KH1/KH7Z> -12": the fox is w[3], it calls w[0] and w[2]
        call = Some(w[3].clone());
        to_me = !me.is_empty() && (is_mine(at(0)) || is_mine(at(2)));
    } else if w.len() >= 2 {
        call = Some(w[1].clone());
        // "K1ABC W9XYZ R FN42"
        let g = if at(2) == Some("R") { at(3) } else { at(2) };
        grid = g.filter(|g| is_real_grid(g)).map(str::to_string);
    }
    // hashed calls come as <K1ABC>; anything without a digit ("<...>", a word) is not a call
    let call = call
        .filter(|c| !c.is_empty())
        .map(|c| c.replace(['<', '>'], ""));
    let call = call.filter(|c| {
        c.chars().any(|x| x.is_ascii_digit())
            && c.chars().any(|x| x.is_ascii_uppercase())
            && jsutil::len16(c) >= 3
    });
    ParsedMessage {
        cq,
        call,
        grid,
        to_me,
    }
}

/// A call's DXCC entity number and continent.
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub dxcc: i64,
    pub cont: String,
}

const CONTINENTS: [&str; 7] = ["AF", "AN", "AS", "EU", "NA", "OC", "SA"];
/// Activators calling hunters, or plain courtesy words: anyone may answer.
const OPEN_CQ: [&str; 7] = ["POTA", "SOTA", "WWFF", "IOTA", "QRP", "BOTA", "LOTA"];
/// Contests: they expect a contest exchange WSJT-X's normal mode does not send.
const CONTEST_CQ: [&str; 15] = [
    "TEST", "WW", "RU", "FD", "SS", "NAQP", "WPX", "ARRL", "VHF", "UHF", "BU", "FTRU", "MGM",
    "EME", "DIG",
];

/// Whether a directed CQ is meant for us; None when it is, or a short reason when it is not.
pub fn cq_not_for_me(
    message: &str,
    me: &str,
    who: impl Fn(&str) -> Option<Entity>,
) -> Option<String> {
    let w = words(message);
    if w[0] != "CQ"
        || w.len() < 3
        || !(1..=4).contains(&w[1].len())
        || !w[1].bytes().all(|b| b.is_ascii_uppercase())
    {
        return None;
    }
    let tok = w[1].as_str();
    let caller = w[2].replace(['<', '>'], "");
    if OPEN_CQ.contains(&tok) {
        return None;
    }
    if CONTEST_CQ.contains(&tok) {
        return Some(format!("CQ {tok}: a contest"));
    }
    let mine = if me.is_empty() { None } else { who(me) };
    if CONTINENTS.contains(&tok) {
        return match mine {
            Some(m) if m.cont != tok => Some(format!("CQ {tok}: only {tok} stations")),
            _ => None,
        };
    }
    if tok == "DX" {
        let them = who(&caller);
        return match (mine, them) {
            (Some(a), Some(b)) if a.dxcc == b.dxcc => Some("CQ DX: same country as you".into()),
            _ => None,
        };
    }
    if me.to_uppercase().starts_with(tok) {
        return None;
    }
    if (tok == "US" || tok == "USA") && mine.is_some_and(|m| m.dxcc == 291) {
        return None;
    }
    Some(format!("CQ {tok}: calling {tok} only"))
}

/// A message that opens a QSO with us: two calls, or with a grid or a report; not an R-report, RR73, RRR or 73.
pub fn opens_qso(msg: &str) -> bool {
    let w = words(msg);
    if w[0] == "CQ" || w.get(1).is_some_and(|x| x.ends_with(';')) {
        return false;
    }
    if w.len() == 2 {
        return true;
    }
    w.len() == 3 && (is_real_grid(&w[2]) || is_report(&w[2]))
}

static GRID_CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[A-Z0-9]{0,2}[A-Z0-9][0-9][A-Z]{1,3}(/[RP])?$").expect("regex"));

/// A call FT8 and FT4 can send with a grid: up to 3 characters of prefix, a digit, up to 3 letters, maybe /R or /P.
pub fn can_send_grid(call: &str) -> bool {
    let c = call.to_uppercase();
    let base = c
        .strip_suffix("/R")
        .or_else(|| c.strip_suffix("/P"))
        .unwrap_or(&c);
    // the look-ahead: 3 to 6 letters and digits before the suffix
    (3..=6).contains(&base.len())
        && base
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && GRID_CALL.is_match(&c)
}

/// `/\s73(\s|$)/`.
pub fn has_73_word(m: &str) -> bool {
    let mut prev_space = false;
    for (i, c) in m.char_indices() {
        if prev_space
            && m[i..]
                .strip_prefix("73")
                .is_some_and(|rest| rest.chars().next().is_none_or(is_js_space))
        {
            return true;
        }
        prev_space = is_js_space(c);
    }
    false
}

/// `/\s(RR)?73$/`.
pub fn ends_73(m: &str) -> bool {
    let before = |s: &str| s.chars().next_back().is_some_and(is_js_space);
    m.strip_suffix("RR73").is_some_and(before) || m.strip_suffix("73").is_some_and(before)
}
