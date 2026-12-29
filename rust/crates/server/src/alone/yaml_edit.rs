//! Changing profiles in `stations.yaml` by hand's rules: only the lines of what changes are rewritten, so comments and
//! the layout stay. The values are written as the `yaml` library of the TypeScript server writes them. Whatever comes
//! out is read again and compared with what was meant; a file this cannot change that way is refused, never written.

use regex::Regex;
use std::sync::LazyLock;
use yaml_serde::{Mapping, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum Scalar {
    Text(String),
    Number(i64),
    Bool(bool),
}

impl Scalar {
    pub fn value(&self) -> Value {
        match self {
            Scalar::Text(s) => Value::String(s.clone()),
            Scalar::Number(n) => Value::Number((*n).into()),
            Scalar::Bool(b) => Value::Bool(*b),
        }
    }
}

/// A key and its new value; None takes the key out.
pub type Field = (&'static str, Option<Scalar>);

#[derive(Debug, Clone)]
pub enum Edit {
    /// A new profile: its keys in order.
    Add(Vec<Field>),
    Change(usize, Vec<Field>),
    Remove(usize),
}

pub const BY_HAND: &str = "stations.yaml is laid out in a way this server cannot change without risk; nothing was saved: edit the file by hand";

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a fixed pattern")
}

/// A string as `yaml` writes it: plain where it reads back as the same text, else quoted.
pub fn text(s: &str, quote: Option<char>) -> String {
    static NOT_PLAIN: LazyLock<Regex> = LazyLock::new(|| {
        re(r#"^[\n\t ,\[\]{}#&*!|>'"%@`]|^[?-]$|^[?-][ \t]|[\n:][ \t]|[ \t]\n|[\n\t ]#|[\n\t :]$"#)
    });
    static TYPED: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"^(~|[Nn]ull|NULL|[Tt]rue|TRUE|[Ff]alse|FALSE|0o[0-7]+|[-+]?[0-9]+|0x[0-9a-fA-F]+|[-+]?\.(inf|Inf|INF)|\.nan|\.NaN|\.NAN|[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?)$",
        )
    });
    let control = s.chars().any(|c| c.is_control() && c != '\t');
    let double = || serde_json::Value::String(s.into()).to_string();
    let single = || format!("'{}'", s.replace('\'', "''"));
    let plain = !s.is_empty() && !control && !NOT_PLAIN.is_match(s) && !TYPED.is_match(s);
    match quote {
        Some('"') => double(),
        Some('\'') if !control => single(),
        _ if plain => s.to_string(),
        _ if s.contains('"') && !s.contains('\'') && !control => single(),
        _ => double(),
    }
}

fn written(v: &Scalar, quote: Option<char>) -> String {
    match v {
        Scalar::Text(s) => text(s, quote),
        Scalar::Number(n) => n.to_string(),
        Scalar::Bool(b) => b.to_string(),
    }
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn filler(line: &str) -> bool {
    let t = line.trim_start();
    t.is_empty() || t.starts_with('#')
}

/// The length of the value at the start of `s`, and its quote.
fn value_end(s: &str) -> (usize, Option<char>) {
    let b = s.as_bytes();
    match b.first() {
        Some(b'"') => {
            let mut i = 1;
            while i < b.len() {
                match b[i] {
                    b'\\' => i += 2,
                    b'"' => return (i + 1, Some('"')),
                    _ => i += 1,
                }
            }
            (s.len(), Some('"'))
        }
        Some(b'\'') => {
            let mut i = 1;
            while i < b.len() {
                if b[i] == b'\'' {
                    if b.get(i + 1) != Some(&b'\'') {
                        return (i + 1, Some('\''));
                    }
                    i += 1;
                }
                i += 1;
            }
            (s.len(), Some('\''))
        }
        Some(b'#') => (0, None),
        _ => {
            let cut = s.find(" #").or_else(|| s.find("\t#")).unwrap_or(s.len());
            (s[..cut].trim_end().len(), None)
        }
    }
}

/// `key:` at column `at` of a line: the key, and where its value starts.
fn key_at(line: &str, at: usize) -> Option<(&str, usize)> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z0-9_]+):([ \t]+|$)"));
    let rest = line.get(at..)?;
    let m = KEY.captures(rest)?;
    Some((m.get(1)?.as_str(), at + m.get(0)?.end()))
}

/// The lines of one profile: `start` is its `- ` line, `end` is past its last line that says something.
struct Item {
    start: usize,
    end: usize,
    /// The column of its keys.
    col: usize,
}

struct File {
    lines: Vec<String>,
    /// The `stations:` line.
    head: usize,
    items: Vec<Item>,
}

fn split(source: &str) -> Option<File> {
    static HEAD: LazyLock<Regex> =
        LazyLock::new(|| re(r"^stations:[ \t]*(\[[ \t]*\])?[ \t]*(#.*)?$"));
    let mut lines: Vec<String> = source.lines().map(str::to_string).collect();
    let head = match lines.iter().position(|l| l.starts_with("stations:")) {
        Some(i) => {
            if !HEAD.is_match(&lines[i]) {
                return None;
            }
            i
        }
        None => {
            lines.push("stations:".into());
            lines.len() - 1
        }
    };
    let mut items: Vec<Item> = vec![];
    let mut dash = None;
    for (i, line) in lines.iter().enumerate().skip(head + 1) {
        if filler(line) {
            continue;
        }
        let at = indent(line);
        let is_dash = line[at..] == *"-" || line[at..].starts_with("- ");
        if is_dash && dash.is_none_or(|d| d == at) {
            dash = Some(at);
            let after = &line[at + 1..];
            let col = at + 1 + indent(after);
            items.push(Item {
                start: i,
                end: i + 1,
                col,
            });
        } else if dash.is_some_and(|d| at > d) {
            items.last_mut()?.end = i + 1;
        } else if at == 0 {
            break;
        } else {
            return None;
        }
    }
    Some(File { lines, head, items })
}

impl File {
    /// The lines of `key` inside an item: its own and those its value runs on to.
    fn find(&self, item: &Item, key: &str) -> Option<(usize, usize, usize)> {
        let at = |i: usize| key_at(&self.lines[i], item.col).filter(|(k, _)| *k == key);
        let first = (item.start..item.end).find(|&i| {
            (i == item.start || indent(&self.lines[i]) == item.col) && at(i).is_some()
        })?;
        let (_, value) = at(first)?;
        let mut end = first + 1;
        while end < item.end && !filler(&self.lines[end]) && indent(&self.lines[end]) > item.col {
            end += 1;
        }
        Some((first, end, value))
    }
}

/// One key of one item; `item.end` follows.
fn set(f: &mut File, n: usize, key: &str, v: Option<&Scalar>, old: Option<&Value>) -> Option<()> {
    if v.is_some_and(|v| Some(&v.value()) == old) {
        return Some(());
    }
    let item = &f.items[n];
    let (start, col, len) = (item.start, item.col, item.end);
    let found = f.find(item, key);
    let new_len = match (found, v) {
        (Some((first, end, at)), Some(v)) => {
            let rest = f.lines[first][at..].to_string();
            let (cut, quote) = value_end(&rest);
            let mut tail = rest[cut..].to_string();
            if tail.starts_with('#') {
                tail.insert(0, ' ');
            }
            let mut head = f.lines[first][..at].to_string();
            if !head.ends_with([' ', '\t']) {
                head.push(' ');
            }
            f.lines[first] = format!("{head}{}{tail}", written(v, quote));
            f.lines.drain(first + 1..end);
            len - (end - first - 1)
        }
        (Some((first, end, _)), None) => {
            if first == start {
                // the dash moves to the key that is now first
                let next = (end..len).find(|&i| !filler(&f.lines[i]))?;
                if indent(&f.lines[next]) != col {
                    return None;
                }
                let dash = f.lines[start][..col].to_string();
                f.lines[next].replace_range(..col, &dash);
                f.lines.drain(start..next);
                len - (next - start)
            } else {
                f.lines.drain(first..end);
                len - (end - first)
            }
        }
        (None, Some(v)) => {
            f.lines.insert(
                len,
                format!("{}{key}: {}", " ".repeat(col), written(v, None)),
            );
            len + 1
        }
        (None, None) => return Some(()),
    };
    let shift = new_len as isize - len as isize;
    f.items[n].end = new_len;
    for later in &mut f.items[n + 1..] {
        later.start = later.start.checked_add_signed(shift)?;
        later.end = later.end.checked_add_signed(shift)?;
    }
    Some(())
}

/// The document as data, with `stations` a list.
fn data(source: &str) -> Option<Mapping> {
    if source.trim().is_empty() {
        return Some(Mapping::new());
    }
    match yaml_serde::from_str::<Value>(source).ok()? {
        Value::Mapping(m) => Some(m),
        Value::Null => Some(Mapping::new()),
        _ => None,
    }
}

fn list(doc: &Mapping) -> Vec<Value> {
    match doc.get("stations") {
        Some(Value::Sequence(s)) => s.clone(),
        _ => vec![],
    }
}

/// `source` with the edit made. Err: why nothing may be written.
pub fn apply(source: &str, edit: &Edit) -> Result<String, &'static str> {
    let mut want = data(source).ok_or(BY_HAND)?;
    let mut items = list(&want);
    let mut f = split(source).ok_or(BY_HAND)?;
    if f.items.len() != items.len() {
        return Err(BY_HAND);
    }
    match edit {
        Edit::Change(n, fields) => {
            for (key, v) in fields {
                let map = items
                    .get_mut(*n)
                    .and_then(Value::as_mapping_mut)
                    .ok_or(BY_HAND)?;
                let old = map.get(*key).cloned();
                set(&mut f, *n, key, v.as_ref(), old.as_ref()).ok_or(BY_HAND)?;
                match v {
                    Some(v) => {
                        map.insert(Value::String((*key).into()), v.value());
                    }
                    None => {
                        map.remove(*key);
                    }
                }
            }
        }
        Edit::Add(fields) => {
            let dash = f.items.last().map_or(2, |i| indent(&f.lines[i.start]));
            let col = f.items.last().map_or(4, |i| i.col);
            let at = f.items.last().map_or(f.head + 1, |i| i.end);
            if f.items.is_empty() {
                // `stations: []` becomes a block
                let line = &mut f.lines[f.head];
                let comment = line.find('#').map(|i| line[i..].to_string());
                *line = match comment {
                    Some(c) => format!("stations: {c}"),
                    None => "stations:".into(),
                };
            }
            let mut map = Mapping::new();
            let mut new = vec![];
            for (key, v) in fields {
                let Some(v) = v else { continue };
                let lead = if new.is_empty() {
                    format!("{}-{}", " ".repeat(dash), " ".repeat(col - dash - 1))
                } else {
                    " ".repeat(col)
                };
                new.push(format!("{lead}{key}: {}", written(v, None)));
                map.insert(Value::String((*key).into()), v.value());
            }
            f.lines.splice(at..at, new);
            items.push(Value::Mapping(map));
        }
        Edit::Remove(n) => {
            let item = f.items.get(*n).ok_or(BY_HAND)?;
            // the comment lines just above it go with it, except above the first
            let from = if *n == 0 {
                item.start
            } else {
                f.items[n - 1].end
            };
            let to = item.end;
            f.lines.drain(from..to);
            items.remove(*n);
            if items.is_empty() {
                let line = &mut f.lines[f.head];
                let comment = line.find('#').map(|i| line[i..].to_string());
                *line = match comment {
                    Some(c) => format!("stations: [] {c}"),
                    None => "stations: []".into(),
                };
            }
        }
    }
    let mut out = f.lines.join("\n");
    out.push('\n');
    want.insert(Value::String("stations".into()), Value::Sequence(items));
    let mut got = data(&out).ok_or(BY_HAND)?;
    if got.get("stations").is_none_or(Value::is_null) {
        got.insert(Value::String("stations".into()), Value::Sequence(vec![]));
    }
    if got != want {
        return Err(BY_HAND);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# invented\ncallsign: N0CALL\nstations:\n  # the house\n  - id: home\n    name: \"New home\" # quoted\n    grid: DM79wa # square\n\n  # the old one\n  - id: oldqth\n    grid: FN42aa\n    archive: true\nother: 1\n";

    fn t(s: &str) -> Option<Scalar> {
        Some(Scalar::Text(s.into()))
    }

    #[test]
    fn only_the_changed_lines_move() {
        let out = apply(
            FILE,
            &Edit::Change(
                0,
                vec![
                    ("name", t("Home: 2")),
                    ("grid", t("DM79ab")),
                    ("rig", t("yes: no")),
                ],
            ),
        )
        .unwrap();
        assert_eq!(
            out,
            FILE.replace("\"New home\"", "\"Home: 2\"")
                .replace("DM79wa #", "DM79ab #")
                .replace("# square\n", "# square\n    rig: \"yes: no\"\n")
        );
    }

    #[test]
    fn a_profile_goes_and_comes() {
        let out = apply(FILE, &Edit::Remove(1)).unwrap();
        assert_eq!(
            out,
            FILE.replace(
                "\n\n  # the old one\n  - id: oldqth\n    grid: FN42aa\n    archive: true",
                ""
            )
        );
        let none = apply(&out, &Edit::Remove(0)).unwrap();
        assert!(none.contains("stations: []\n"), "{none}");
        let back = apply(
            &none,
            &Edit::Add(vec![("id", t("a")), ("grid", t("DM79")), ("to", None)]),
        )
        .unwrap();
        assert!(
            back.contains("stations:\n  # the house\n  - id: a\n    grid: DM79\n")
                || back.contains("stations:\n  - id: a\n    grid: DM79\n"),
            "{back}"
        );
    }

    #[test]
    fn a_layout_it_cannot_change_is_refused() {
        for bad in [
            "stations: [{id: a, grid: DM79}]\n",
            "stations:\n  - {id: a, grid: DM79}\n",
        ] {
            let e = apply(bad, &Edit::Change(0, vec![("grid", t("DM78"))]));
            assert!(e.is_err(), "{bad}: {e:?}");
        }
    }

    #[test]
    fn strings_that_would_read_as_something_else_are_quoted() {
        for (s, want) in [
            ("123", "\"123\""),
            ("true", "\"true\""),
            ("a: b", "\"a: b\""),
            ("say \"hi\"", "say \"hi\""),
            ("\"q\"", "'\"q\"'"),
            ("- x", "\"- x\""),
            ("x #1", "\"x #1\""),
            ("2024-01-01", "2024-01-01"),
            ("", "\"\""),
        ] {
            assert_eq!(text(s, None), want, "{s}");
        }
    }
}
