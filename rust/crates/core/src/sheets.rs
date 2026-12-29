//! The net directory and hamfest sheets (published CSV) read into rows: `parseCsv`, `parseDirectory` and
//! `parseHamfests` of `src/features/nets/parse.ts`.

use crate::nets::{Rule, clean, days_in_month, month_num, parse_rule, parse_time, ymd};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::sync::LazyLock;

pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row: Vec<String> = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if it.peek() == Some(&'"') {
                field.push('"');
                it.next();
            } else {
                quoted = false;
            }
        } else if c == '"' {
            quoted = true;
        } else if c == ',' {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && it.peek() == Some(&'\n') {
                it.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// A rule as `JSON.stringify` writes it for the `rule` column.
pub fn rule_json(rule: &Rule) -> Value {
    let set = |days: &[i64], nth: &Option<Vec<i64>>| {
        let mut m = Map::new();
        m.insert("days".into(), json!(days));
        if let Some(n) = nth {
            m.insert("nth".into(), json!(n));
        }
        Value::Object(m)
    };
    let mut m = Map::new();
    m.insert("kind".into(), rule.kind().into());
    let time = match rule {
        Rule::Weekly {
            days,
            nth,
            sets,
            except,
            months,
            time,
        } => {
            m.insert("days".into(), json!(days));
            if let Some(sets) = sets {
                let v: Vec<Value> = sets.iter().map(|s| set(&s.days, &s.nth)).collect();
                m.insert("sets".into(), v.into());
            } else if let Some(nth) = nth {
                m.insert("nth".into(), json!(nth));
            }
            if let Some(except) = except {
                let v: Vec<Value> = except.iter().map(|s| set(&s.days, &s.nth)).collect();
                m.insert("except".into(), v.into());
            }
            if let Some(months) = months {
                m.insert("months".into(), json!(months));
            }
            time
        }
        Rule::Yearly { month, day, time } => {
            m.insert("month".into(), json!(month));
            m.insert("day".into(), json!(day));
            time
        }
        Rule::Once { date, time } => {
            m.insert("date".into(), json!(date));
            time
        }
        Rule::Unscheduled => &None,
        Rule::Unparsed { raw } => {
            m.insert("raw".into(), json!(raw));
            &None
        }
    };
    if let Some(t) = time.as_ref().filter(|t| !t.is_empty()) {
        m.insert("time".into(), json!(t));
    }
    Value::Object(m)
}

fn columns(header: &[String], want: &[(&'static str, &str)]) -> HashMap<&'static str, usize> {
    let h: Vec<String> = header.iter().map(|c| clean(c).to_lowercase()).collect();
    want.iter()
        .filter_map(|(k, re)| {
            let re = Regex::new(re).expect("a fixed pattern");
            Some((*k, h.iter().position(|c| re.is_match(c))?))
        })
        .collect()
}

fn key_of(parts: &[&str]) -> String {
    let text: Vec<String> = parts.iter().map(|p| clean(p).to_lowercase()).collect();
    let digest = Sha1::digest(text.join("|").as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

fn unique(seen: &mut HashMap<String, usize>, key: String) -> String {
    let n = seen.entry(key.clone()).or_insert(0);
    let out = if *n > 0 { format!("{key}-{n}") } else { key };
    *n += 1;
    out
}

/// A row of `nets_directory`; `freqs` and `rule` are the JSON texts.
#[derive(Debug, Clone, PartialEq)]
pub struct DirNet {
    pub key: String,
    pub row: usize,
    pub day: String,
    pub time: String,
    pub name: String,
    pub sponsor: String,
    pub location: String,
    pub kind: String,
    pub audio: String,
    pub freqs: Vec<Value>,
    pub info: String,
    pub last_checked: String,
    pub rule: Value,
    pub flagged: bool,
}

#[derive(Debug)]
pub struct Directory {
    pub nets: Vec<DirNet>,
    pub updated: Option<String>,
}

pub fn parse_directory(text: &str) -> Result<Directory, &'static str> {
    let rows = parse_csv(text);
    let first = |r: &[String]| r.first().map(|c| clean(c).to_lowercase());
    let hi = rows
        .iter()
        .position(|r| {
            first(r).as_deref() == Some("day")
                && r.iter()
                    .any(|c| clean(c).to_lowercase().starts_with("name"))
        })
        .ok_or("no Day / Name header row: not a net directory sheet")?;
    static UPDATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^updated as of (.+)$").unwrap());
    let mut updated = None;
    for c in rows[..hi].iter().flatten() {
        if let Some(m) = UPDATED.captures(&clean(c)) {
            updated = Some(m[1].to_string());
        }
    }
    let col = columns(
        &rows[hi],
        &[
            ("day", "^day$"),
            ("time", "^time"),
            ("name", "^name"),
            ("sponsor", "^sponsor"),
            ("location", "^location"),
            ("type", "^type"),
            ("audio", "audio"),
            ("freq", "^freq"),
            ("offset", "^offset"),
            ("pl", "^(pl|tone|ctcss)"),
            ("link", "internet|^link"),
            ("info", "site|info"),
            ("checked", "checked"),
        ],
    );
    let mut nets: Vec<DirNet> = vec![];
    let mut seen = HashMap::new();
    for (i, r) in rows.iter().enumerate().skip(hi + 1) {
        let get = |k: &str| {
            col.get(k)
                .and_then(|&c| r.get(c))
                .map(|v| clean(v))
                .unwrap_or_default()
        };
        let (day, time, name, freq) = (get("day"), get("time"), get("name"), get("freq"));
        let raw_name = col
            .get("name")
            .and_then(|&c| r.get(c))
            .map_or("", String::as_str);
        // Notes, legends and history: long multi-line text with no frequency.
        if freq.is_empty() && (raw_name.contains('\n') || raw_name.encode_utf16().count() > 120) {
            continue;
        }
        let f = |label: &str| json!({ "freq": freq, "offset": get("offset"), "pl": get("pl"), "link": get("link"), "location": get("location"), "label": label });
        if day.is_empty() && time.is_empty() {
            if freq.is_empty() {
                continue;
            }
            if let Some(prev) = nets.last_mut() {
                prev.freqs.push(f(&name));
            }
            continue;
        }
        if name.is_empty() && freq.is_empty() {
            continue;
        }
        let rule = parse_rule(&day);
        let key = unique(&mut seen, key_of(&[&day, &time, &name, &freq]));
        let flagged = rule.kind() == "unparsed"
            || (!time.is_empty() && parse_time(Some(&time)).is_none_or(|t| t.is_empty()));
        nets.push(DirNet {
            key,
            row: i + 1,
            freqs: if freq.is_empty() { vec![] } else { vec![f("")] },
            name: if name.is_empty() {
                "Unnamed net".into()
            } else {
                name
            },
            sponsor: get("sponsor"),
            location: get("location"),
            kind: get("type"),
            audio: get("audio"),
            info: get("info"),
            last_checked: get("checked"),
            rule: rule_json(&rule),
            flagged,
            day,
            time,
        });
    }
    Ok(Directory { nets, updated })
}

pub fn parse_hamfest_date(text: &str) -> Option<(String, String)> {
    static DAYS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^((?:sun|mon|tue|wed|thu|fri|sat)[a-z]*\s*[-/&]?\s*)+,?\s*").unwrap()
    });
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([a-z]+)\s+([0-9]{1,2})(?:\s*(?:-|&|to|and)\s*(?:([a-z]+)\s+)?([0-9]{1,2}))?\s*,?\s*([0-9]{4})$").unwrap()
    });
    let s = clean(&clean(text).to_lowercase().replace('.', " "));
    let s = DAYS.replace(&s, "");
    let m = DATE.captures(&s)?;
    let n = |i: usize| m.get(i).and_then(|x| x.as_str().parse::<i64>().ok());
    let (y, m1, d1) = (n(5)?, month_num(&m[1]), n(2)?);
    let m2 = m.get(3).map_or(m1, |x| month_num(x.as_str()));
    let d2 = n(4).unwrap_or(d1);
    if m1 == 0
        || m2 == 0
        || d1 < 1
        || d1 > days_in_month(y, m1)
        || d2 < 1
        || d2 > days_in_month(y, m2)
    {
        return None;
    }
    let start = ymd(y, m1, d1);
    let end = ymd(if m2 < m1 { y + 1 } else { y }, m2, d2);
    let end = if end < start { start.clone() } else { end };
    Some((start, end))
}

/// "CANCELED", "No Venue for 2025", "decided to dissolve": cancelled, unless the comment names another year.
pub fn hamfest_cancelled(comment: &str, year: Option<i64>) -> bool {
    static NO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)cancel|no venue|dissolv|not (?:being )?held|will not be held").unwrap()
    });
    static YEAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)(20[0-9][0-9])(?-u:\b)|'([0-9][0-9])(?-u:\b)").unwrap()
    });
    if !NO.is_match(comment) {
        return false;
    }
    let Some(year) = year else { return true };
    let years: Vec<i64> = YEAR
        .captures_iter(comment)
        .filter_map(|x| match x.get(1) {
            Some(y) => y.as_str().parse().ok(),
            None => x.get(2)?.as_str().parse::<i64>().ok().map(|y| 2000 + y),
        })
        .collect();
    years.is_empty() || years.contains(&year)
}

/// A row of `nets_hamfests`.
#[derive(Debug, Clone, PartialEq)]
pub struct Hamfest {
    pub key: String,
    pub row: usize,
    pub state: String,
    pub date_text: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub time: String,
    pub name: String,
    pub location: String,
    pub address: String,
    pub price: String,
    pub website: String,
    pub comment: String,
    pub cancelled: bool,
}

pub fn parse_hamfests(text: &str) -> Result<Vec<Hamfest>, &'static str> {
    let rows = parse_csv(text);
    let has = |r: &[String], w: &str| r.iter().any(|c| clean(c).eq_ignore_ascii_case(w));
    let hi = rows
        .iter()
        .position(|r| has(r, "date") && has(r, "name"))
        .ok_or("no Date / Name header row: not a hamfest sheet")?;
    let col = columns(
        &rows[hi],
        &[
            ("state", "^state"),
            ("date", "^date"),
            ("time", "^time"),
            ("name", "^name"),
            ("location", "^location"),
            ("address", "^address"),
            ("price", "^price"),
            ("website", "web|url|site"),
            ("comment", "comment|note"),
        ],
    );
    let mut out = vec![];
    let mut seen = HashMap::new();
    for (i, r) in rows.iter().enumerate().skip(hi + 1) {
        let get = |k: &str| {
            col.get(k)
                .and_then(|&c| r.get(c))
                .map(|v| clean(v))
                .unwrap_or_default()
        };
        let (name, date_text) = (get("name"), get("date"));
        if name.is_empty() || date_text.is_empty() {
            continue;
        }
        let d = parse_hamfest_date(&date_text);
        // footer notes sit in the same columns
        if d.is_none() && get("state").is_empty() {
            continue;
        }
        let comment = get("comment");
        let year = d.as_ref().and_then(|d| d.0.get(..4)?.parse().ok());
        out.push(Hamfest {
            key: unique(&mut seen, key_of(&[&date_text, &name])),
            row: i + 1,
            state: get("state"),
            start: d.as_ref().map(|d| d.0.clone()),
            end: d.map(|d| d.1),
            time: get("time"),
            location: get("location"),
            address: get("address"),
            price: get("price"),
            website: get("website"),
            cancelled: hamfest_cancelled(&comment, year),
            comment,
            date_text,
            name,
        });
    }
    Ok(out)
}
