//! The parts of a QRZ XML reply the client needs (`parseQrz` in `src/features/lookup.ts`): session key, error, message
//! and the Callsign record.

use crate::jsutil;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// One reply.
#[derive(Debug, Default, PartialEq)]
pub struct QrzReply {
    pub key: Option<String>,
    pub error: Option<String>,
    pub message: Option<String>,
    /// The Callsign record's tags, in the order first seen.
    pub callsign: Option<Map<String, Value>>,
}

/// CDATA opened up, the five entities and `&#39;` decoded (in this order, once each), ends trimmed.
fn decode(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("<![CDATA[") {
        let after = &rest[i + 9..];
        let Some(j) = after.find("]]>") else { break };
        out.push_str(&rest[..i]);
        out.push_str(&after[..j]);
        rest = &after[j + 3..];
    }
    out.push_str(rest);
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    jsutil::trim(&out).to_string()
}

/// What stands between the first `<tag>` and the first `</tag>` after it.
fn block<'a>(tag: &str, s: &'a str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let after = &s[s.find(&open)? + open.len()..];
    Some(&after[..after.find(&format!("</{tag}>"))?])
}

/// `matchAll(/<(\w+)>([\s\S]*?)<\/\1>/g)` over the record.
fn tags(s: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let b = s.as_bytes();
    let word = |from: usize| {
        let mut e = from;
        while e < b.len() && (b[e].is_ascii_alphanumeric() || b[e] == b'_') {
            e += 1;
        }
        e
    };
    // where each name closes, found once: searching the rest for every open tag grows with the square of the answer
    let mut closes: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, _) in s.match_indices("</") {
        let e = word(at + 2);
        if e > at + 2 && b.get(e) == Some(&b'>') {
            closes.entry(&s[at + 2..e]).or_default().push(at);
        }
    }
    let mut i = 0;
    while let Some(p) = s[i..].find('<') {
        let at = i + p;
        let e = word(at + 1);
        if e > at + 1 && e < b.len() && b[e] == b'>' {
            let name = &s[at + 1..e];
            let found = closes
                .get(name)
                .and_then(|c| c.get(c.partition_point(|&p| p <= e)));
            if let Some(&end) = found {
                out.insert(name.into(), decode(&s[e + 1..end]).into());
                i = end + name.len() + 3;
                continue;
            }
        }
        i = at + 1;
    }
    out
}

pub fn parse_qrz(xml: &str) -> QrzReply {
    let session = block("Session", xml).unwrap_or("");
    let get = |tag| block(tag, session).filter(|v| !v.is_empty()).map(decode);
    QrzReply {
        key: get("Key"),
        error: get("Error"),
        message: get("Message"),
        callsign: block("Callsign", xml).filter(|c| !c.is_empty()).map(tags),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn session_and_record() {
        let r = parse_qrz(
            "<?xml version=\"1.0\"?><QRZDatabase><Callsign><call>K1ABC</call><fname><![CDATA[Pat &amp; Sam]]></fname><addr1> 1 &lt;Main&gt; &amp;amp; </addr1><empty></empty><a><b>x</b></a><open>y<call>K1ABD</call></Callsign><Session><Key>k-1</Key><Message>hi</Message></Session></QRZDatabase>",
        );
        assert_eq!(r.key.as_deref(), Some("k-1"));
        assert_eq!(r.error, None);
        assert_eq!(r.message.as_deref(), Some("hi"));
        // the same values the TypeScript regexes give: CDATA opened before the entities, a later tag overwrites in place
        assert_eq!(
            Value::Object(r.callsign.unwrap()),
            json!({ "call": "K1ABD", "fname": "Pat & Sam", "addr1": "1 <Main> &amp;", "empty": "", "a": "<b>x</b>" })
        );
    }

    #[test]
    fn errors_and_nothing() {
        let r = parse_qrz("<Session><Error>Not found: N0CALL</Error></Session>");
        assert_eq!(r.error.as_deref(), Some("Not found: N0CALL"));
        assert_eq!(r.callsign, None);
        assert_eq!(parse_qrz("<html>"), QrzReply::default());
        assert_eq!(parse_qrz("<Callsign></Callsign>").callsign, None);
    }

    /// Tags that never close once made each scan the rest of the answer: two megabytes took hours.
    #[test]
    fn unclosed_tags_do_not_take_for_ever() {
        let open: String = (0..200_000).map(|i| format!("<a{i}>")).collect();
        let xml = format!("<Callsign><call>K1ABC</call>{open}</Callsign>");
        let t = std::time::Instant::now();
        assert_eq!(parse_qrz(&xml).callsign.unwrap()["call"], "K1ABC");
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    }
}
