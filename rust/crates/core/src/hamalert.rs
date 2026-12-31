//! HamAlert (hamalert.org): the operator's own alerts, read from its telnet feed (`hamalert.org:7300`). The server
//! there greets with `HamAlert Telnet/Cluster emulation server`, asks `login:` and `password:`, and after `set/json`
//! answers `Operation successful` and sends each alert as one line of JSON (seen 2026-12-30; the fields as HamAlert's
//! URL destinations send them: `fullCallsign`, `callsign`, `frequency` in MHz, `mode`, `spotter`, `time` HH:MM UTC,
//! `source`, `comment`, `summitRef`, `summitName`, `wwffRef`, `wwffName`, `triggerComment`).
//!
//! Everything in a line comes from strangers (a spotter writes the comment), so each field is checked and cut, and a
//! line that does not read as an alert is dropped.

use crate::spots::{
    EntityOf, MAX_CALL, Source, Spot, band_of_khz, guess_mode, is_js_space, line_time,
};
use serde_json::Value;

/// A longer line is not read as an alert.
pub const MAX_LINE: usize = 8192;
/// What a text field is cut to (characters).
const MAX_TEXT: usize = 200;

/// The host and port HamAlert's telnet feed answers on.
pub const ADDRESS: &str = "hamalert.org:7300";

/// What the server is waiting for, read from the end of what it sent so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    Login,
    Password,
}

/// `login:` or `password:` at the end of the text received so far, spaces and case aside.
pub fn prompt(tail: &str) -> Option<Prompt> {
    let t = tail.trim_end_matches(is_js_space).to_ascii_lowercase();
    if t.ends_with("password:") {
        Some(Prompt::Password)
    } else if t.ends_with("login:") || t.ends_with("callsign:") {
        Some(Prompt::Login)
    } else {
        None
    }
}

/// A line that says the login was refused.
pub fn refused(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    [
        "login failed",
        "check username",
        "invalid",
        "incorrect",
        "denied",
        "wrong password",
    ]
    .iter()
    .any(|w| l.contains(w))
}

/// The answer to `set/json`.
pub fn accepted(line: &str) -> bool {
    line.trim_matches(is_js_space)
        .eq_ignore_ascii_case("operation successful")
}

/// Telnet bytes to text lines: telnet commands taken out, UTF-8 read (bad bytes replaced), control characters dropped, a
/// line or an unfinished tail longer than [`MAX_LINE`] bytes thrown away.
#[derive(Debug, Default)]
pub struct Reader {
    partial: Vec<u8>,
    /// The partial line was cut: everything up to the next newline is dropped.
    skipping: bool,
}

impl Reader {
    /// The complete lines in this chunk, and the unfinished text after the last newline (where a prompt shows).
    pub fn feed(&mut self, bytes: &[u8]) -> (Vec<String>, String) {
        let mut lines = vec![];
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == 0xff {
                // IAC: a doubled 0xff is a data byte; WILL/WONT/DO/DONT take an option byte; SB runs to IAC SE
                match bytes.get(i + 1) {
                    Some(0xff) => {
                        self.push(0xff);
                        i += 2;
                    }
                    Some(0xfb..=0xfe) => i += 3,
                    Some(0xfa) => {
                        let mut j = i + 2;
                        while j + 1 < bytes.len() && !(bytes[j] == 0xff && bytes[j + 1] == 0xf0) {
                            j += 1;
                        }
                        i = j + 2;
                    }
                    _ => i += 2,
                }
                continue;
            }
            if b == b'\n' {
                if !self.skipping {
                    lines.push(clean(&self.partial));
                }
                self.partial.clear();
                self.skipping = false;
            } else {
                self.push(b);
            }
            i += 1;
        }
        (lines, clean(&self.partial))
    }

    fn push(&mut self, b: u8) {
        if self.skipping {
            return;
        }
        if self.partial.len() >= MAX_LINE {
            self.partial.clear();
            self.skipping = true;
            return;
        }
        self.partial.push(b);
    }
}

fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// A field as text: a string, or a number written as one; cut, spaces at the ends taken off.
fn text(v: &Value, key: &str) -> Option<String> {
    let s = match v.get(key)? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let s: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT)
        .collect();
    let s = s.trim_matches(is_js_space).to_string();
    (!s.is_empty()).then_some(s)
}

/// A callsign as the rest of W1GIV keeps them: letters, digits and `/`, upper case, 3 to 20 long, with a digit.
fn call_of(raw: &str) -> Option<String> {
    let c = raw.trim_matches(is_js_space).to_uppercase();
    let ok = (3..=MAX_CALL).contains(&c.len())
        && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
        && c.bytes().any(|b| b.is_ascii_digit())
        && c.bytes().any(|b| b.is_ascii_alphabetic())
        && !c.starts_with('/')
        && !c.ends_with('/');
    ok.then_some(c)
}

/// `HH:MM`, `HHMM` or `HHMMZ` as HHMM, a time that exists only.
fn hhmm(raw: &str) -> Option<String> {
    let d: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() != 4 || raw.len() > 6 {
        return None;
    }
    let (h, m) = (d[..2].parse::<u32>().ok()?, d[2..].parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(d)
}

/// One line of the feed as a spot, or None when it is not an alert W1GIV can use.
pub fn parse_alert(line: &str, now_ms: i64, entity_of: &EntityOf) -> Option<Spot> {
    if line.len() > MAX_LINE || !line.trim_start().starts_with('{') {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if !v.is_object() {
        return None;
    }
    let call = text(&v, "fullCallsign")
        .and_then(|c| call_of(&c))
        .or_else(|| text(&v, "callsign").and_then(|c| call_of(&c)))?;
    let mhz: f64 = text(&v, "frequency")?.parse().ok()?;
    let khz = mhz * 1000.0;
    if !khz.is_finite() || khz <= 0.0 {
        return None;
    }
    // rounded to the hertz, as a cluster writes it
    let khz = (khz * 1000.0).round() / 1000.0;
    let band = band_of_khz(khz)?;
    let comment = text(&v, "comment").unwrap_or_default();
    let mode = text(&v, "mode")
        .map(|m| m.to_uppercase())
        .filter(|m| m.len() <= 12 && m.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .unwrap_or_else(|| guess_mode(khz, &comment));
    let spotter = text(&v, "spotter")
        .map(|s| s.to_uppercase())
        .filter(|s| s.len() <= 32 && s.bytes().all(|b| b.is_ascii_graphic()))
        .unwrap_or_default();
    let time = text(&v, "time").and_then(|t| hhmm(&t)).map_or_else(
        || crate::log::iso_from_ms(now_ms),
        |t| line_time(&t, now_ms),
    );
    let (park, park_name) = match (text(&v, "summitRef"), text(&v, "wwffRef")) {
        (Some(r), _) => (Some(r), text(&v, "summitName")),
        (None, Some(r)) => (Some(r), text(&v, "wwffName")),
        _ => (None, None),
    };
    // the operator's own words for the trigger first: they say why this one matters
    let comment = match text(&v, "triggerComment") {
        Some(t) if comment.is_empty() => t,
        Some(t) => format!("{t}: {comment}").chars().take(MAX_TEXT).collect(),
        None => comment,
    };
    Some(Spot {
        source: Source::Hamalert,
        entity: entity_of(&call).map(|e| e.entity),
        call,
        freq: khz,
        band: band.into(),
        mode,
        spotter,
        time,
        comment,
        park,
        park_name,
        location: None,
        count: 1.0,
        snr: None,
        wpm: None,
        snr_after_wpm: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_632_000_000; // 2026-12-30T12:00:00Z
    fn none(_: &str) -> Option<crate::spots::Entity> {
        None
    }
    fn parse(line: &str) -> Option<Spot> {
        parse_alert(line, NOW, &none)
    }

    #[test]
    fn a_pota_alert() {
        let s = parse(r#"{"fullCallsign":"K1ABC/P","callsign":"K1ABC","frequency":"14.074","band":"20m","mode":"ft8","time":"11:58","spotter":"N0CALL","source":"pota","wwffRef":"US-0001","wwffName":"Invented Park","triggerComment":"Parks","comment":"CQ POTA"}"#).unwrap();
        assert_eq!(s.source, Source::Hamalert);
        assert_eq!(s.call, "K1ABC/P");
        assert_eq!(s.freq, 14074.0);
        assert_eq!(s.band, "20M");
        assert_eq!(s.mode, "FT8");
        assert_eq!(s.spotter, "N0CALL");
        assert_eq!(s.time, "2026-12-30T11:58:00.000Z");
        assert_eq!(s.park.as_deref(), Some("US-0001"));
        assert_eq!(s.park_name.as_deref(), Some("Invented Park"));
        assert_eq!(s.comment, "Parks: CQ POTA");
        let o = s.obj().value();
        assert_eq!(o["source"], "hamalert");
        assert_eq!(o["park"], "US-0001");
    }

    #[test]
    fn a_sota_alert_and_a_missing_mode() {
        let s = parse(r#"{"callsign":"N0CALL","frequency":7.032,"spotter":"K1ABC","summitRef":"W0C/FR-001","summitName":"Invented Peak","comment":"cw 599"}"#).unwrap();
        assert_eq!(s.freq, 7032.0);
        assert_eq!(s.band, "40M");
        assert_eq!(s.mode, "CW");
        assert_eq!(s.park.as_deref(), Some("W0C/FR-001"));
        // no time: when it came
        assert_eq!(s.time, "2026-12-30T12:00:00.000Z");
    }

    #[test]
    fn what_is_not_an_alert() {
        for l in [
            "",
            "Operation successful",
            "HamAlert Telnet/Cluster emulation server",
            "{}",
            "[1,2]",
            "{not json",
            r#"{"callsign":"K1ABC"}"#,
            r#"{"callsign":"K1ABC","frequency":"abc"}"#,
            r#"{"callsign":"K1ABC","frequency":"-14.074"}"#,
            r#"{"callsign":"K1ABC","frequency":"1e400"}"#,
            r#"{"callsign":"K1ABC","frequency":"NaN"}"#,
            r#"{"callsign":"K1ABC","frequency":"0.001"}"#,
            r#"{"callsign":"K1ABC","frequency":"99999"}"#,
            r#"{"callsign":"<script>","frequency":"14.074"}"#,
            r#"{"callsign":"K1 ABC","frequency":"14.074"}"#,
            r#"{"callsign":"ABCDEFGHIJKLMNOPQRSTU1","frequency":"14.074"}"#,
            r#"{"callsign":"12345","frequency":"14.074"}"#,
            r#"{"callsign":"/K1ABC","frequency":"14.074"}"#,
            r#"{"callsign":["K1ABC"],"frequency":"14.074"}"#,
            r#"{"callsign":null,"frequency":"14.074"}"#,
        ] {
            assert!(parse(l).is_none(), "{l}");
        }
        let long = format!(
            r#"{{"callsign":"K1ABC","frequency":"14.074","comment":"{}"}}"#,
            "x".repeat(MAX_LINE)
        );
        assert!(parse(&long).is_none());
    }

    #[test]
    fn hostile_fields_are_cut_or_dropped() {
        let s = parse(&format!(
            r#"{{"callsign":"k1abc","frequency":"14.0745678","mode":"<b>FT8</b>","spotter":"bad spotter\u0007","time":"99:99","comment":"{}\u001b[31m","triggerComment":"\u0000"}}"#,
            "é".repeat(500)
        ))
        .unwrap();
        assert_eq!(s.call, "K1ABC");
        assert_eq!(s.freq, 14074.568);
        // a mode that is not a word: guessed from the band plan
        assert_eq!(s.mode, "FT8");
        assert_eq!(s.spotter, "");
        assert_eq!(s.time, "2026-12-30T12:00:00.000Z");
        assert!(s.comment.chars().count() <= MAX_TEXT);
        assert!(!s.comment.chars().any(char::is_control));
    }

    #[test]
    fn prompts_and_answers() {
        assert_eq!(
            prompt("HamAlert Telnet/Cluster emulation server\r\nlogin: "),
            Some(Prompt::Login)
        );
        assert_eq!(prompt("Password:"), Some(Prompt::Password));
        assert_eq!(prompt("Hello N0CALL"), None);
        assert!(accepted("Operation successful\r"));
        assert!(!accepted("Operation successful, not"));
        assert!(refused("Login failed, check username and password"));
    }

    #[test]
    fn the_reader() {
        let mut r = Reader::default();
        let (l, tail) = r.feed(b"\xff\xfb\x01HamAlert Telnet/Cluster emulation server\r\nlogin: ");
        assert_eq!(l, vec!["HamAlert Telnet/Cluster emulation server"]);
        assert_eq!(tail, "login: ");
        // UTF-8 split across two chunks, and a bad byte
        let (l, _) = r.feed("{\"n\":\"Zürich".as_bytes().split_at(10).0);
        assert!(l.is_empty());
        let mut r = Reader::default();
        let mut bytes = "{\"n\":\"Zürich".as_bytes().to_vec();
        bytes.extend_from_slice(b"\xff\xff\x80\"}\n");
        let (l, _) = r.feed(&bytes);
        assert_eq!(l, vec!["{\"n\":\"Zürich\u{fffd}\u{fffd}\"}"]);
        // an endless line is dropped, the next one read
        let mut r = Reader::default();
        let big = vec![b'a'; MAX_LINE * 3];
        let (l, tail) = r.feed(&big);
        assert!(l.is_empty() && tail.is_empty());
        let (l, _) = r.feed(b"rest of it\nnext\n");
        assert_eq!(l, vec!["next"]);
        // a subnegotiation is taken out whole
        let mut r = Reader::default();
        let (l, _) = r.feed(b"a\xff\xfa\x18\x01xyz\xff\xf0b\n");
        assert_eq!(l, vec!["ab"]);
    }
}
