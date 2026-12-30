//! The eCFR XML of 47 CFR Part 97 read into subparts, sections and paragraphs: `parsePart97` of
//! `src/features/part97.ts`.

use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

struct El {
    tag: String,
    attrs: Vec<(String, String)>,
    kids: Vec<Node>,
}

enum Node {
    El(El),
    Text(String),
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a fixed pattern")
}

fn unent(s: &str) -> String {
    static ENT: LazyLock<Regex> = LazyLock::new(|| re(r"&(#x[0-9a-fA-F]+|#[0-9]+|[A-Za-z0-9_]+);"));
    ENT.replace_all(s, |m: &regex::Captures| {
        let e = &m[1];
        if let Some(n) = e.strip_prefix('#') {
            let code = match n.strip_prefix('x') {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => n.parse().ok(),
            };
            return code
                .filter(|&c| c > 0 && c < 0x11_0000)
                .and_then(char::from_u32)
                .map_or_else(|| m[0].to_string(), String::from);
        }
        match e {
            "amp" => "&".into(),
            "lt" => "<".into(),
            "gt" => ">".into(),
            "quot" => "\"".into(),
            "apos" => "'".into(),
            "nbsp" => " ".into(),
            _ => m[0].to_string(),
        }
    })
    .into_owned()
}

/// Deeper than any part of the CFR goes; the walks over the tree (and dropping it) recurse.
const MAX_DEPTH: usize = 64;

fn parse_xml(xml: &str) -> Result<El, &'static str> {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r#"(?s)<!--.*?-->|<\?.*?\?>|<(/?)([A-Za-z][A-Za-z0-9_:.-]*)((?:\s+[A-Za-z0-9_:.-]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(/?)>|([^<]+)"#,
        )
    });
    static ATTR: LazyLock<Regex> =
        LazyLock::new(|| re(r#"([A-Za-z0-9_:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#));
    let root = El {
        tag: "#root".into(),
        attrs: vec![],
        kids: vec![],
    };
    let mut stack = vec![root];
    fn close(stack: &mut Vec<El>, to: usize) {
        while stack.len() > to {
            let Some(el) = stack.pop() else { break };
            if let Some(top) = stack.last_mut() {
                top.kids.push(Node::El(el));
            }
        }
    }
    for m in TOKEN.captures_iter(xml) {
        if let Some(text) = m.get(5) {
            if let Some(top) = stack.last_mut() {
                top.kids.push(Node::Text(unent(text.as_str())));
            }
            continue;
        }
        let Some(tag) = m.get(2).map(|t| t.as_str()) else {
            continue;
        };
        if m.get(1).is_some_and(|c| !c.as_str().is_empty()) {
            // a stray close tag is passed over
            if let Some(at) = stack
                .iter()
                .rposition(|e| e.tag == tag)
                .filter(|&at| at > 0)
            {
                close(&mut stack, at);
            }
            continue;
        }
        let attrs = ATTR
            .captures_iter(m.get(3).map_or("", |a| a.as_str()))
            .map(|a| {
                let v = a.get(2).or_else(|| a.get(3)).map_or("", |v| v.as_str());
                (a[1].to_string(), unent(v))
            })
            .collect();
        stack.push(El {
            tag: tag.into(),
            attrs,
            kids: vec![],
        });
        if stack.len() > MAX_DEPTH + 1 {
            // closed up first: what is dropped here must not be deep either
            close(&mut stack, 1);
            return Err("the eCFR XML of Part 97 is nested too deep");
        }
        if m.get(4).is_some_and(|c| !c.as_str().is_empty()) {
            let to = stack.len() - 1;
            close(&mut stack, to);
        }
    }
    close(&mut stack, 1);
    Ok(stack.pop().expect("the root stays"))
}

impl El {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs
            .iter()
            .rev()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.as_str())
    }
    fn els(&self) -> impl Iterator<Item = &El> {
        self.kids.iter().filter_map(|k| match k {
            Node::El(e) => Some(e),
            Node::Text(_) => None,
        })
    }
    fn find(&self, tag: &str) -> Option<&El> {
        self.els()
            .find_map(|k| if k.tag == tag { Some(k) } else { k.find(tag) })
    }
}

const ITALIC_ON: char = '\u{e000}';
const ITALIC_OFF: char = '\u{e001}';

/// Text of an element, italics wrapped in private-use marks (the page turns them into <em>).
fn inline(n: &Node, marks: bool) -> String {
    match n {
        Node::Text(t) => t.clone(),
        Node::El(e) => inline_el(e, marks),
    }
}

fn inline_el(e: &El, marks: bool) -> String {
    if e.tag == "br" {
        return " ".into();
    }
    let inner: String = e.kids.iter().map(|k| inline(k, marks)).collect();
    if marks && (e.tag == "I" || e.tag == "E") && !crate::nets::clean(&inner).is_empty() {
        format!("{ITALIC_ON}{inner}{ITALIC_OFF}")
    } else {
        inner
    }
}

fn squash(s: &str) -> String {
    crate::nets::clean(s)
}

fn plain(s: &str) -> String {
    s.replace([ITALIC_ON, ITALIC_OFF], "")
}

// ── paragraph levels: (a) -> (1) -> (i) -> (A) -> (1) ───────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Lower,
    Digit,
    Roman,
    Upper,
    CapRoman,
}

fn roman_value(s: &str) -> i64 {
    if s.is_empty() || !s.bytes().all(|c| matches!(c, b'i' | b'v' | b'x')) {
        return 0;
    }
    let v = |c: u8| match c {
        b'i' => 1,
        b'v' => 5,
        _ => 10,
    };
    let b = s.as_bytes();
    (0..b.len())
        .map(|i| {
            let x = v(b[i]);
            if b.get(i + 1).is_some_and(|&n| v(n) > x) {
                -x
            } else {
                x
            }
        })
        .sum()
}

/// The readings a label like "i" can have: (kind, order value, ambiguous).
fn readings(label: &str) -> Vec<(Kind, i64, bool)> {
    let all = |f: fn(&u8) -> bool| !label.is_empty() && label.bytes().all(|c| f(&c));
    if all(u8::is_ascii_digit) {
        return vec![(Kind::Digit, label.parse().unwrap_or(i64::MAX), false)];
    }
    let mut out = vec![];
    if all(u8::is_ascii_lowercase) || all(u8::is_ascii_uppercase) {
        let lower = all(u8::is_ascii_lowercase);
        let small = label.to_ascii_lowercase();
        let rv = roman_value(&small);
        let ambiguous = rv > 0 && label.len() == 1;
        // aa after z
        let first = i64::from(small.as_bytes()[0]) - 96;
        let value = if label.len() == 1 { first } else { 26 + first };
        if label.len() == 1 || rv == 0 {
            out.push((
                if lower { Kind::Lower } else { Kind::Upper },
                value,
                ambiguous,
            ));
        }
        if rv > 0 {
            out.push((
                if lower { Kind::Roman } else { Kind::CapRoman },
                rv,
                ambiguous,
            ));
        }
    }
    out
}

/// Gives each paragraph an indentation level from its (a)/(1)/(i)/(A) label.
#[derive(Default)]
struct Leveler {
    stack: Vec<(Kind, i64)>,
    last: usize,
}

impl Leveler {
    fn level(&mut self, text: &str) -> usize {
        static LABEL: LazyLock<Regex> = LazyLock::new(|| re(r"^\(([A-Za-z0-9_]+)\)"));
        let rs = LABEL
            .captures(crate::jsutil::trim(text))
            .map(|m| readings(&m[1]))
            .unwrap_or_default();
        if rs.is_empty() {
            return if self.stack.is_empty() { 0 } else { self.last };
        }
        // a level already open: the deepest one the label follows
        for i in (0..self.stack.len()).rev() {
            for &(kind, value, ambiguous) in &rs {
                let (k, v) = self.stack[i];
                if k != kind {
                    continue;
                }
                if if ambiguous { value == v + 1 } else { value > v } {
                    self.stack.truncate(i + 1);
                    self.stack[i].1 = value;
                    self.last = i;
                    return i;
                }
            }
        }
        // a new level: the first reading that is a plausible first item; a kind already open restarts there
        let (kind, value, _) = rs.iter().copied().find(|r| r.1 == 1).unwrap_or(rs[0]);
        let level = self
            .stack
            .iter()
            .position(|s| s.0 == kind)
            .unwrap_or(self.stack.len());
        self.stack.truncate(level);
        self.stack.push((kind, value));
        self.last = level;
        level
    }
}

// ── the document ────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq)]
pub struct Section {
    pub num: String,
    pub subpart: String,
    pub heading: String,
    /// As `JSON.stringify` writes them for the `blocks` column.
    pub blocks: Vec<Value>,
    pub citation: String,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub struct Part97 {
    /// (id, title), in order.
    pub subparts: Vec<(String, String)>,
    pub sections: Vec<Section>,
}

fn table_of(t: &El) -> Value {
    let cells = |tr: &El| -> Vec<String> {
        tr.els()
            .filter(|c| c.tag == "TH" || c.tag == "TD")
            .map(|c| squash(&inline_el(c, true)))
            .collect()
    };
    let rows_in = |parent: &El| -> Vec<Vec<String>> {
        parent.els().filter(|e| e.tag == "TR").map(cells).collect()
    };
    let head: Vec<Vec<String>> = t
        .els()
        .filter(|e| e.tag == "THEAD")
        .flat_map(rows_in)
        .collect();
    let mut rows: Vec<Vec<String>> = t
        .els()
        .filter(|e| e.tag == "TBODY")
        .flat_map(rows_in)
        .collect();
    rows.extend(rows_in(t));
    json!({ "k": "table", "head": head, "rows": rows })
}

fn walk(n: &El, level: &mut Leveler, blocks: &mut Vec<Value>, citation: &mut String) {
    for k in n.els() {
        match k.tag.as_str() {
            "HEAD" => {}
            "P" => {
                let text = squash(&inline_el(k, true));
                if !text.is_empty() {
                    let l = level.level(&plain(&text));
                    blocks.push(json!({ "k": "p", "level": l, "text": text }));
                }
            }
            "CITA" => *citation = squash(&inline_el(k, false)),
            "NOTE" | "EDNOTE" | "XREF" | "AUTH" | "SOURCE" => {
                let parts: Vec<String> = k
                    .kids
                    .iter()
                    .map(|c| match c {
                        Node::El(e) if e.tag == "HED" => {
                            format!("{} ", squash(&inline_el(e, false)))
                        }
                        c => inline(c, true),
                    })
                    .collect();
                let text = squash(&parts.join(" "));
                if !text.is_empty() {
                    blocks.push(json!({ "k": "note", "text": text }));
                }
            }
            "TABLE" => blocks.push(table_of(k)),
            _ => walk(k, level, blocks, citation),
        }
    }
}

fn section_text(heading: &str, blocks: &[Value]) -> String {
    let mut parts = vec![heading.to_string()];
    for b in blocks {
        if b["k"] == "table" {
            let rows: Vec<String> = ["head", "rows"]
                .iter()
                .filter_map(|k| b[*k].as_array())
                .flatten()
                .map(|r| {
                    let cells: Vec<&str> = r
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    cells.join(" ")
                })
                .collect();
            parts.push(rows.join(" "));
        } else {
            parts.push(b["text"].as_str().unwrap_or_default().to_string());
        }
    }
    plain(&parts.join(" "))
}

fn head_of(e: &El) -> String {
    e.find("HEAD")
        .map(|h| squash(&inline_el(h, false)))
        .unwrap_or_default()
}

/// Err when it is not that document.
pub fn parse(xml: &str) -> Result<Part97, &'static str> {
    static APPENDIX: LazyLock<Regex> = LazyLock::new(|| re(r"^.*?—\s*"));
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| re(r"^§+\s*[0-9.–-]+\s*"));
    static SUBPART: LazyLock<Regex> = LazyLock::new(|| re(r"^Subpart\s+\S+\s*—\s*"));
    let root = parse_xml(xml)?;
    let part = root
        .els()
        .find(|e| e.tag == "DIV5")
        .filter(|p| p.attr("N") == Some("97"))
        .ok_or("not the eCFR XML of Part 97")?;
    let mut subparts: Vec<(String, String)> = vec![];
    let mut sections: Vec<Section> = vec![];
    let mut add = |div: &El, subpart: &str| {
        let head = head_of(div);
        let strip = if div.attr("TYPE") == Some("APPENDIX") {
            &APPENDIX
        } else {
            &NUMBER
        };
        let heading = strip.replace(&head, "").into_owned();
        let (mut blocks, mut citation) = (vec![], String::new());
        walk(div, &mut Leveler::default(), &mut blocks, &mut citation);
        let text = section_text(&heading, &blocks);
        sections.push(Section {
            num: div.attr("N").unwrap_or_default().to_string(),
            subpart: subpart.to_string(),
            heading,
            blocks,
            citation,
            text,
        });
    };
    for k in part.els() {
        if k.tag == "DIV6" && k.attr("TYPE") == Some("SUBPART") {
            let id = k.attr("N").unwrap_or_default().to_string();
            let title = SUBPART.replace(&head_of(k), "").into_owned();
            subparts.push((id.clone(), title));
            for d in k.els() {
                if d.tag == "DIV8" && d.attr("TYPE") == Some("SECTION") {
                    add(d, &id);
                }
            }
        } else if k.tag == "DIV9" && k.attr("TYPE") == Some("APPENDIX") {
            if !subparts.iter().any(|s| s.0 == "Appendix") {
                subparts.push(("Appendix".into(), "Appendices".into()));
            }
            add(k, "Appendix");
        }
    }
    if sections.is_empty() {
        return Err("no sections found in the eCFR XML of Part 97");
    }
    Ok(Part97 { subparts, sections })
}

#[cfg(test)]
mod depth_tests {
    /// Deeply nested XML overflowed the stack, which ends the whole process.
    #[test]
    fn deep_nesting_is_refused() {
        let deep = |n: usize| {
            format!(
                "<DIV5 N=\"97\"><DIV9 N=\"A\" TYPE=\"APPENDIX\"><HEAD>A</HEAD>{}x{}</DIV9></DIV5>",
                "<DIV>".repeat(n),
                "</DIV>".repeat(n)
            )
        };
        assert!(super::parse(&deep(60)).is_ok());
        assert_eq!(
            super::parse(&deep(200_000)).err(),
            Some("the eCFR XML of Part 97 is nested too deep")
        );
        assert!(super::parse(&deep(63)).is_err());
    }
}
