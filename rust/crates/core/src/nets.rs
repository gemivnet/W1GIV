//! Nets and skeds: the pure part of `src/features/nets/parse.ts` that the reads need: dates and time zones, times,
//! recurrence rules (reading a schedule like "1st Thurs (Oct to Feb) @ 7:00PM", expanding it into occurrences) and the
//! link and frequency text of the directory. The sheets' CSV parsing stays with the TypeScript server, which fills the
//! tables; everything here is for reading them back.

use crate::jsutil;
use chrono::{Datelike, TimeZone, Timelike};
use chrono_tz::Tz;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::LazyLock;

fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `clean`: runs of white space become one space, then trimmed.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev = false;
    for c in s.chars() {
        if is_js_space(c) {
            if !prev {
                out.push(' ');
            }
            prev = true;
        } else {
            out.push(c);
            prev = false;
        }
    }
    jsutil::trim(&out).to_string()
}

// ── dates ───────────────────────────────────────────────────────────────────────────────────────────────────────

fn pad(n: i64) -> String {
    format!("{n:02}")
}

pub fn ymd(y: i64, m: i64, d: i64) -> String {
    format!("{y}-{}-{}", pad(m), pad(d))
}

/// Days since 1970-01-01 of a civil date (the month may be outside 1..12: it carries, as `Date.UTC` does).
fn days_from_civil(y: i64, m0: i64, d: i64) -> i64 {
    let y = y + m0.div_euclid(12);
    let m = m0.rem_euclid(12) + 1;
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn field(s: &str, a: usize, b: usize) -> i64 {
    s.get(a..b)
        .map(jsutil::number)
        .filter(|n| n.is_finite())
        .map(|n| n as i64)
        .unwrap_or(0)
}

/// `utcOf`: `Date.UTC(year, month - 1, day)` of "YYYY-MM-DD" in milliseconds (years 0 to 99 mean 1900 to 1999).
pub fn utc_of(date: &str) -> i64 {
    let y = field(date, 0, 4);
    let y = if (0..=99).contains(&y) { y + 1900 } else { y };
    days_from_civil(y, field(date, 5, 7) - 1, field(date, 8, 10)) * 86_400_000
}

pub fn add_days(date: &str, n: i64) -> String {
    let ms = utc_of(date) + n * 86_400_000;
    let (y, m, d) = civil_from_days(ms.div_euclid(86_400_000));
    ymd(y, m, d)
}

/// 0 = Sunday.
pub fn weekday(date: &str) -> i64 {
    (utc_of(date).div_euclid(86_400_000) + 4).rem_euclid(7)
}

pub fn days_in_month(y: i64, m: i64) -> i64 {
    days_from_civil(y, m, 1) - days_from_civil(y, m - 1, 1)
}

/// `isDate`: four digits, a dash, two, a dash, two.
pub fn is_date(s: &str) -> bool {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?-u:\d{4}-\d{2}-\d{2})$").unwrap());
    RE.is_match(s)
}

pub fn day_diff(a: &str, b: &str) -> i64 {
    // Math.round of a whole number of days
    (utc_of(b) - utc_of(a)).div_euclid(86_400_000)
}

// ── time zones ──────────────────────────────────────────────────────────────────────────────────────────────────

/// A zone by name, as `Intl` takes it (case does not matter); None when it is not one this table knows.
pub fn zone(name: &str) -> Option<Tz> {
    chrono_tz::TZ_VARIANTS
        .iter()
        .find(|z| z.name().eq_ignore_ascii_case(name))
        .copied()
}

struct Parts {
    y: i64,
    m: i64,
    d: i64,
    h: i64,
    mi: i64,
    s: i64,
}

fn parts(ms: i64, tz: Tz) -> Option<Parts> {
    let t = tz.timestamp_millis_opt(ms).single()?;
    Some(Parts {
        y: t.year() as i64,
        m: t.month() as i64,
        d: t.day() as i64,
        h: t.hour() as i64,
        mi: t.minute() as i64,
        s: t.second() as i64,
    })
}

/// The calendar date ("YYYY-MM-DD") of an instant in a zone.
pub fn local_date(ms: i64, tz: Tz) -> String {
    parts(ms, tz)
        .map(|p| ymd(p.y, p.m, p.d))
        .unwrap_or_default()
}

/// The wall-clock time ("HH:MM") of an instant in a zone.
pub fn local_time(ms: i64, tz: Tz) -> String {
    parts(ms, tz)
        .map(|p| format!("{}:{}", pad(p.h), pad(p.mi)))
        .unwrap_or_default()
}

fn offset_ms(ms: i64, tz: Tz) -> i64 {
    match parts(ms, tz) {
        Some(p) => {
            days_from_civil(p.y, p.m - 1, p.d) * 86_400_000
                + p.h * 3_600_000
                + p.mi * 60_000
                + p.s * 1000
                - ms.div_euclid(1000) * 1000
        }
        None => 0,
    }
}

/// A wall-clock date and time in a zone to an instant (DST aware; a time skipped by DST moves forward).
pub fn zoned_instant(date: &str, hhmm: &str, tz: Tz) -> i64 {
    let guess = utc_of(date) + (field(hhmm, 0, 2) * 60 + field(hhmm, 3, 5)) * 60_000;
    let off = offset_ms(guess, tz);
    let mut t = guess - off;
    let off2 = offset_ms(t, tz);
    // use the second offset only if it is consistent; otherwise the wall time falls in a DST gap and t stands
    if off2 != off && offset_ms(guess - off2, tz) == off2 {
        t = guess - off2;
    }
    t
}

// ── times ───────────────────────────────────────────────────────────────────────────────────────────────────────

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// "Sept", "June", "Dec." to 1..12, else 0.
pub fn month_num(s: &str) -> i64 {
    let lower = s.to_lowercase();
    let t = lower.strip_suffix('.').unwrap_or(&lower);
    if t.chars().count() < 3 {
        return 0;
    }
    let first3: String = t.chars().take(3).collect();
    let Some(i) = MONTHS.iter().position(|m| m.starts_with(&first3)) else {
        return 0;
    };
    if MONTHS[i].starts_with(t) || t == "sept" {
        i as i64 + 1
    } else {
        0
    }
}

/// "8:00PM", "7:00 AM", "3PM", "12:00AM", "20:00" to "HH:MM"; None when it is not a time.
pub fn parse_time(s: Option<&str>) -> Option<String> {
    static AMPM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?-u:(\d{1,2})(?::(\d{2}))?\s*([ap])\.?\s*m?\.?)$").unwrap()
    });
    static H24: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?-u:(\d{1,2}):(\d{2}))$").unwrap());
    let t = clean(s.unwrap_or("")).to_lowercase();
    if let Some(m) = AMPM.captures(&t) {
        let mut h: i64 = m[1].parse().ok()?;
        let mi: i64 = m.get(2).map(|x| x.as_str().parse().unwrap()).unwrap_or(0);
        if !(1..=12).contains(&h) || mi > 59 {
            return None;
        }
        if &m[3] == "a" && h == 12 {
            h = 0;
        }
        if &m[3] == "p" && h != 12 {
            h += 12;
        }
        return Some(format!("{}:{}", pad(h), pad(mi)));
    }
    if let Some(m) = H24.captures(&t) {
        let h: i64 = m[1].parse().ok()?;
        let mi: i64 = m[2].parse().ok()?;
        if h < 24 && mi < 60 {
            return Some(format!("{}:{}", pad(h), &m[2]));
        }
    }
    None
}

/// The first clock time anywhere in a string ("Fri 3PM Sat 7AM-3PM" gives 15:00).
pub fn first_time(s: &str) -> Option<String> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?-u:(\d{1,2})(?::(\d{2}))?\s*([ap])\.?m)").unwrap());
    let m = RE.captures(s)?;
    parse_time(Some(&format!(
        "{}:{}{}m",
        &m[1],
        m.get(2).map(|x| x.as_str()).unwrap_or("00"),
        &m[3]
    )))
}

// ── recurrence ──────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DaySet {
    pub days: Vec<i64>,
    pub nth: Option<Vec<i64>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rule {
    Weekly {
        days: Vec<i64>,
        nth: Option<Vec<i64>>,
        sets: Option<Vec<DaySet>>,
        except: Option<Vec<DaySet>>,
        months: Option<Vec<i64>>,
        time: Option<String>,
    },
    Yearly {
        month: i64,
        day: i64,
        time: Option<String>,
    },
    Once {
        date: String,
        time: Option<String>,
    },
    Unscheduled,
    Unparsed {
        raw: String,
    },
}

impl Rule {
    pub fn kind(&self) -> &'static str {
        match self {
            Rule::Weekly { .. } => "weekly",
            Rule::Yearly { .. } => "yearly",
            Rule::Once { .. } => "once",
            Rule::Unscheduled => "unscheduled",
            Rule::Unparsed { .. } => "unparsed",
        }
    }

    /// A time written inside the rule ("@ 7:00PM"), which wins over the separate time column (and is ignored when empty).
    pub fn time(&self) -> Option<&str> {
        match self {
            Rule::Weekly { time, .. } | Rule::Yearly { time, .. } | Rule::Once { time, .. } => {
                time.as_deref().filter(|t| !t.is_empty())
            }
            _ => None,
        }
    }

    /// A rule as `JSON.stringify` left it in the `rule` column.
    pub fn from_json(v: &Value) -> Option<Rule> {
        let ints = |x: Option<&Value>| -> Option<Vec<i64>> {
            x?.as_array()?
                .iter()
                .map(|n| n.as_f64().map(|f| f as i64))
                .collect()
        };
        let sets = |x: Option<&Value>| -> Option<Vec<DaySet>> {
            x?.as_array()?
                .iter()
                .map(|s| {
                    Some(DaySet {
                        days: ints(s.get("days"))?,
                        nth: ints(s.get("nth")),
                    })
                })
                .collect()
        };
        let time = v.get("time").and_then(|t| t.as_str()).map(String::from);
        Some(match v.get("kind")?.as_str()? {
            "weekly" => Rule::Weekly {
                days: ints(v.get("days"))?,
                nth: ints(v.get("nth")),
                sets: sets(v.get("sets")),
                except: sets(v.get("except")),
                months: ints(v.get("months")),
                time,
            },
            "yearly" => Rule::Yearly {
                month: v.get("month")?.as_f64()? as i64,
                day: v.get("day")?.as_f64()? as i64,
                time,
            },
            "once" => Rule::Once {
                date: v.get("date")?.as_str()?.to_string(),
                time,
            },
            "unscheduled" => Rule::Unscheduled,
            "unparsed" => Rule::Unparsed {
                raw: v.get("raw")?.as_str()?.to_string(),
            },
            _ => return None,
        })
    }
}

fn day_word(t: &str) -> Option<i64> {
    Some(match t {
        "sun" | "sunday" | "sundays" => 0,
        "mon" | "monday" | "mondays" => 1,
        "tue" | "tues" | "tuesday" | "tuesdays" => 2,
        "wed" | "weds" | "wednesday" | "wednesdays" => 3,
        "thu" | "thur" | "thurs" | "thursday" | "thursdays" => 4,
        "fri" | "friday" | "fridays" => 5,
        "sat" | "saturday" | "saturdays" => 6,
        _ => return None,
    })
}

fn ordinal(t: &str) -> Option<i64> {
    Some(match t {
        "1st" | "first" => 1,
        "2nd" | "second" => 2,
        "3rd" | "third" => 3,
        "4th" | "fourth" => 4,
        "5th" | "fifth" => 5,
        "last" => -1,
        _ => return None,
    })
}

const FILLER: [&str; 8] = ["and", "of", "the", "month", "every", "each", "on", "nights"];

fn is_filler(t: &str) -> bool {
    FILLER.contains(&t) || matches!(t, "night" | "evenings" | "evening")
}

fn is_day(t: &str) -> bool {
    day_word(t).is_some()
        || matches!(
            t,
            "daily" | "everyday" | "weekday" | "weekdays" | "weekend" | "weekends"
        )
}

#[derive(Default)]
struct Group {
    days: BTreeSet<i64>,
    nth: BTreeSet<i64>,
}

/// Read a schedule like "Weekdays", "1st 3rd 5th Saturday", "1st Thurs (Oct to Feb) @ 7:00PM", "Dec 26", "?".
pub fn parse_rule(text: &str) -> Rule {
    static AT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"@\s*((?-u:[0-9:]+)\s*[ap]\.?m\.?|(?-u:\d{1,2}:\d{2}))").unwrap()
    });
    static PAREN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\(\s*([a-z.]+)\s*(?:to|-|thru|through)\s*([a-z.]+)\s*\)").unwrap()
    });
    static MD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([a-z]+)\.?\s+(?-u:(\d{1,2}))(?:,?\s+(?-u:(\d{4})))?$").unwrap()
    });
    static ONLYQ: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\?+$").unwrap());
    let raw = clean(text);
    if raw.is_empty() || ONLYQ.is_match(&raw) {
        return Rule::Unscheduled;
    }
    if is_date(&raw) {
        return Rule::Once {
            date: raw,
            time: None,
        };
    }
    let mut s = raw.to_lowercase();
    let mut time: Option<String> = None;
    if let Some(m) = AT.captures(&s) {
        time = parse_time(Some(&m[1]));
        let r = m.get(0).unwrap().range();
        s.replace_range(r, " ");
    }
    let mut months: Option<Vec<i64>> = None;
    if let Some(m) = PAREN.captures(&s) {
        let (ma, mb) = (month_num(&m[1]), month_num(&m[2]));
        if ma != 0 && mb != 0 {
            let mut v = vec![];
            let mut x = ma;
            loop {
                v.push(x);
                if x == mb {
                    break;
                }
                x = (x % 12) + 1;
            }
            months = Some(v);
            let r = m.get(0).unwrap().range();
            s.replace_range(r, " ");
        }
    }
    let unparsed = || Rule::Unparsed { raw: raw.clone() };
    if s.contains(['(', ')', '@']) {
        return unparsed();
    }
    let with_time = |mut r: Rule| {
        if let Some(t) = &time
            && !t.is_empty()
        {
            match &mut r {
                Rule::Weekly { time, .. } | Rule::Yearly { time, .. } | Rule::Once { time, .. } => {
                    *time = Some(t.clone())
                }
                _ => {}
            }
        }
        r
    };
    if let Some(m) = MD.captures(jsutil::trim(&s))
        && month_num(&m[1]) != 0
    {
        let month = month_num(&m[1]);
        let day: i64 = m[2].parse().unwrap_or(0);
        if !(1..=31).contains(&day) {
            return unparsed();
        }
        return with_time(match m.get(3) {
            Some(y) => Rule::Once {
                date: ymd(y.as_str().parse().unwrap_or(0), month, day),
                time: None,
            },
            None => Rule::Yearly {
                month,
                day,
                time: None,
            },
        });
    }
    // tokens: , & / + are spaces, a dash stands apart
    let spaced: String = s
        .chars()
        .map(|c| {
            if matches!(c, ',' | '&' | '/' | '+') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut tokens: Vec<String> = vec![];
    for piece in spaced.split(|c: char| is_js_space(c)) {
        // `\s*-\s*` becomes ` - `
        let mut cur = String::new();
        for c in piece.chars() {
            if c == '-' {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                tokens.push("-".into());
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            tokens.push(cur);
        }
    }
    let at = tokens
        .iter()
        .position(|t| t == "except" || t == "but" || t == "not");
    let (first, second): (&[String], &[String]) = match at {
        Some(i) => (&tokens[..i], &tokens[i + 1..]),
        None => (&tokens[..], &[]),
    };
    let mut sets: Vec<Group> = vec![];
    let mut excepts: Vec<Group> = vec![];
    for (part, out) in [(first, &mut sets), (second, &mut excepts)] {
        // "Monday 1st" names the ordinals after the day, "1st Monday" before it: what comes last tells
        let after = part
            .iter()
            .rfind(|t| is_day(t) || ordinal(t).is_some())
            .is_some_and(|t| ordinal(t).is_some());
        let mut range = false;
        let mut last: Option<i64> = None;
        let mut prev: Option<bool> = None; // true = day, false = nth
        let mut put = |is_day_kind: bool, xs: &[i64], out: &mut Vec<Group>| {
            let want = after;
            if out.is_empty() || (prev.is_some_and(|p| p != is_day_kind) && is_day_kind == want) {
                out.push(Group::default());
            }
            let g = out.last_mut().unwrap();
            for x in xs {
                if is_day_kind {
                    g.days.insert(*x);
                } else {
                    g.nth.insert(*x);
                }
            }
            prev = Some(is_day_kind);
        };
        for t in part {
            let t = t.as_str();
            match t {
                "daily" | "everyday" => {
                    put(true, &[0, 1, 2, 3, 4, 5, 6], out);
                    continue;
                }
                "weekdays" | "weekday" => {
                    put(true, &[1, 2, 3, 4, 5], out);
                    continue;
                }
                "weekends" | "weekend" => {
                    put(true, &[0, 6], out);
                    continue;
                }
                "-" | "to" | "thru" | "through" => {
                    if last.is_some() {
                        range = true;
                    }
                    continue;
                }
                _ => {}
            }
            if let Some(o) = ordinal(t) {
                put(false, &[o], out);
                continue;
            }
            if let Some(d) = day_word(t) {
                let mut xs = vec![];
                let mut x = if range { last.unwrap_or(d) } else { d };
                loop {
                    xs.push(x);
                    if x == d {
                        break;
                    }
                    x = (x + 1) % 7;
                }
                put(true, &xs, out);
                range = false;
                last = Some(d);
                continue;
            }
            if is_filler(t) {
                continue;
            }
            return unparsed();
        }
    }
    let set = |g: &Group| DaySet {
        days: g.days.iter().copied().collect(),
        nth: (!g.nth.is_empty()).then(|| g.nth.iter().copied().collect()),
    };
    // "Tue except Wed": the days an exception without an ordinal names are taken out of the sets
    for x in &excepts {
        if x.nth.is_empty() {
            for y in &mut sets {
                for d in &x.days {
                    y.days.remove(d);
                }
            }
        }
    }
    let some: Vec<DaySet> = sets
        .iter()
        .filter(|x| !x.days.is_empty())
        .map(set)
        .collect();
    let except: Vec<DaySet> = excepts
        .iter()
        .filter(|x| !x.nth.is_empty())
        .map(set)
        .collect();
    if some.is_empty() || (at.is_some() && excepts.is_empty()) {
        return unparsed();
    }
    let (days, nth, setsv) = if some.len() > 1 {
        let all: BTreeSet<i64> = some.iter().flat_map(|x| x.days.iter().copied()).collect();
        (all.into_iter().collect(), None, Some(some))
    } else {
        (some[0].days.clone(), some[0].nth.clone(), None)
    };
    with_time(Rule::Weekly {
        days,
        nth,
        sets: setsv,
        except: (!except.is_empty()).then_some(except),
        months,
        time: None,
    })
}

/// Does the rule fall on this calendar date?
pub fn rule_on(rule: &Rule, date: &str) -> bool {
    let y = field(date, 0, 4);
    let m = field(date, 5, 7);
    let d = field(date, 8, 10);
    match rule {
        Rule::Once { date: x, .. } => x == date,
        Rule::Yearly { month, day, .. } => *month == m && *day == d,
        Rule::Weekly {
            days,
            nth,
            sets,
            except,
            months,
            ..
        } => {
            if months.as_ref().is_some_and(|ms| !ms.contains(&m)) {
                return false;
            }
            let n = (d as f64 / 7.0).ceil() as i64;
            let is_last = d + 7 > days_in_month(y, m);
            let nth_ok = |o: &Option<Vec<i64>>| match o {
                None => true,
                Some(v) => v.contains(&n) || (is_last && v.contains(&-1)),
            };
            let dow = weekday(date);
            let on = |sd: &[i64], o: &Option<Vec<i64>>| sd.contains(&dow) && nth_ok(o);
            let in_sets = match sets {
                Some(ss) => ss.iter().any(|s| on(&s.days, &s.nth)),
                None => on(days, nth),
            };
            in_sets
                && !except.as_ref().is_some_and(|ex| {
                    ex.iter().any(|s| {
                        if s.days.is_empty() {
                            nth_ok(&s.nth)
                        } else {
                            on(&s.days, &s.nth)
                        }
                    })
                })
        }
        _ => false,
    }
}

/// Can the rule ever fall on this weekday (0 = Sunday)? Used by the directory's day filter.
pub fn rule_weekday(rule: &Rule, dow: i64) -> bool {
    matches!(rule, Rule::Weekly { days, .. } if days.contains(&dow))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    pub date: String,
    /// The instant as milliseconds, when the rule or the series has a time.
    pub start: Option<i64>,
}

/// Concrete occurrences of a rule between two dates (inclusive), wall-clock times in `tz`.
pub fn expand(rule: &Rule, time: Option<&str>, from: &str, to: &str, tz: Tz) -> Vec<Occurrence> {
    if matches!(rule, Rule::Unscheduled | Rule::Unparsed { .. }) {
        return vec![];
    }
    let at = rule.time().or(time.filter(|t| !t.is_empty()));
    let n = day_diff(from, to).min(800);
    let mut out = vec![];
    let mut i = 0;
    while i <= n {
        let date = add_days(from, i);
        if rule_on(rule, &date) {
            out.push(Occurrence {
                start: at.map(|t| zoned_instant(&date, t, tz)),
                date,
            });
        }
        i += 1;
    }
    out
}

/// A website cell ("www.x.org", "W9XYZ", "https://...") as a link, or None when it is not a URL.
pub fn link_of(s: &str) -> Option<String> {
    static HTTP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)https?://\S+").unwrap());
    static WWW: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(www\.)?[a-z0-9-]+(\.[a-z0-9-]+)+(/\S*)?$").unwrap());
    if let Some(m) = HTTP.find(s) {
        return Some(m.as_str().to_string());
    }
    let t = jsutil::trim(s);
    WWW.is_match(t).then(|| format!("https://{t}"))
}

/// `"146.940" "-" "107.2"` as `146.940- · 107.2 Hz`; a mode in the PL column ("SSB", "CW") stays as is.
pub fn freq_text(freq: &str, offset: &str, pl: &str) -> String {
    static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?-u:\d+(\.\d+)?)$").unwrap());
    static SIMPLEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(smplx|simplex)$").unwrap());
    let mut head = jsutil::trim(freq).to_string();
    let off = jsutil::trim(offset);
    if off == "-" || off == "+" {
        head += off;
    } else if !off.is_empty() {
        head += &format!(" {off}");
    }
    let mut parts = vec![head];
    let pl = jsutil::trim(pl);
    if NUM.is_match(pl) {
        parts.push(format!("{pl} Hz"));
    } else if SIMPLEX.is_match(pl) {
        parts.push("simplex".into());
    } else if !pl.is_empty() {
        parts.push(pl.to_string());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz(n: &str) -> Tz {
        zone(n).unwrap()
    }

    #[test]
    fn times() {
        assert_eq!(parse_time(Some("8:00PM")).as_deref(), Some("20:00"));
        assert_eq!(parse_time(Some("12:00AM")).as_deref(), Some("00:00"));
        assert_eq!(parse_time(Some("3 p.m.")).as_deref(), Some("15:00"));
        assert_eq!(parse_time(Some("20:00")).as_deref(), Some("20:00"));
        assert_eq!(parse_time(Some("25:00")), None);
        assert_eq!(parse_time(Some("13PM")), None);
        assert_eq!(first_time("Fri 3PM Sat 7AM-3PM").as_deref(), Some("15:00"));
        assert_eq!(month_num("Sept"), 9);
        assert_eq!(month_num("Dec."), 12);
        assert_eq!(month_num("ma"), 0);
        assert_eq!(month_num("mayo"), 0);
    }

    #[test]
    fn dates_carry_like_date_utc() {
        assert_eq!(add_days("2026-12-31", 1), "2027-01-01");
        assert_eq!(add_days("2026-13-45", 0), "2027-02-14");
        assert_eq!(weekday("2026-12-21"), 1);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(day_diff("2026-12-01", "2026-12-21"), 20);
        assert!(is_date("2026-99-99"));
        assert!(!is_date("2026-9-9"));
    }

    #[test]
    fn zones_and_dst() {
        let d = tz("America/Denver");
        // 2026-03-08 is the spring change: 02:30 does not exist, 02:00 -> 03:00
        assert_eq!(
            crate::log::iso_from_ms(zoned_instant("2026-03-07", "19:00", d)),
            "2026-03-08T02:00:00.000Z"
        );
        assert_eq!(
            crate::log::iso_from_ms(zoned_instant("2026-03-09", "19:00", d)),
            "2026-03-10T01:00:00.000Z"
        );
        assert_eq!(
            crate::log::iso_from_ms(zoned_instant("2026-03-08", "02:30", d)),
            "2026-03-08T09:30:00.000Z"
        );
        assert_eq!(local_date(1_800_000_000_000, d), "2027-01-15");
        assert_eq!(local_time(1_800_000_000_000, d), "01:00");
        assert!(zone("america/denver").is_some());
        assert!(zone("Mars/Base").is_none());
    }

    #[test]
    fn rules_like_the_typescript() {
        assert_eq!(parse_rule("?"), Rule::Unscheduled);
        assert_eq!(parse_rule(""), Rule::Unscheduled);
        assert_eq!(
            parse_rule("2026-12-24"),
            Rule::Once {
                date: "2026-12-24".into(),
                time: None
            }
        );
        assert_eq!(
            parse_rule("Dec 26"),
            Rule::Yearly {
                month: 12,
                day: 26,
                time: None
            }
        );
        assert_eq!(
            parse_rule("Dec 26, 2026 @ 7:00PM"),
            Rule::Once {
                date: "2026-12-26".into(),
                time: Some("19:00".into())
            }
        );
        let Rule::Weekly {
            days,
            nth,
            months,
            time,
            ..
        } = parse_rule("1st Thurs (Oct to Feb) @ 7:00PM")
        else {
            panic!()
        };
        assert_eq!(
            (days, nth, months, time),
            (
                vec![4],
                Some(vec![1]),
                Some(vec![10, 11, 12, 1, 2]),
                Some("19:00".into())
            )
        );
        let Rule::Weekly { days, sets, .. } = parse_rule("1st Mon & 3rd Wed") else {
            panic!()
        };
        assert_eq!(days, vec![1, 3]);
        assert_eq!(
            sets.unwrap(),
            vec![
                DaySet {
                    days: vec![1],
                    nth: Some(vec![1])
                },
                DaySet {
                    days: vec![3],
                    nth: Some(vec![3])
                }
            ]
        );
        let Rule::Weekly { days, except, .. } = parse_rule("Weekdays except Wed") else {
            panic!()
        };
        assert_eq!((days, except), (vec![1, 2, 4, 5], None));
        let Rule::Weekly { days, except, .. } = parse_rule("Tue except 2nd") else {
            panic!()
        };
        assert_eq!(
            (days, except),
            (
                vec![2],
                Some(vec![DaySet {
                    days: vec![],
                    nth: Some(vec![2])
                }])
            )
        );
        let Rule::Weekly { days, .. } = parse_rule("Sat-Mon") else {
            panic!()
        };
        assert_eq!(days, vec![0, 1, 6]);
        assert!(matches!(
            parse_rule("Tuesday 1st and 3rd"),
            Rule::Weekly { .. }
        ));
        assert!(matches!(parse_rule("whenever"), Rule::Unparsed { .. }));
        assert!(matches!(parse_rule("Dec 40"), Rule::Unparsed { .. }));
        assert!(matches!(parse_rule("Tue (soon)"), Rule::Unparsed { .. }));
    }

    #[test]
    fn rules_fall_on_their_days() {
        let r = parse_rule("1st & last Sat");
        assert!(rule_on(&r, "2026-12-05"));
        assert!(rule_on(&r, "2026-12-26"));
        assert!(!rule_on(&r, "2026-12-12"));
        let r = parse_rule("Tue except 2nd");
        assert!(
            rule_on(&r, "2026-12-01") && !rule_on(&r, "2026-12-08") && rule_on(&r, "2026-12-15")
        );
        assert!(rule_weekday(&r, 2) && !rule_weekday(&r, 3));
        let occ = expand(
            &parse_rule("Mon"),
            Some("19:00"),
            "2026-12-20",
            "2026-12-28",
            tz("America/Denver"),
        );
        assert_eq!(
            occ.iter().map(|o| o.date.as_str()).collect::<Vec<_>>(),
            ["2026-12-21", "2026-12-28"]
        );
        assert_eq!(
            crate::log::iso_from_ms(occ[0].start.unwrap()),
            "2026-12-22T02:00:00.000Z"
        );
    }

    #[test]
    fn links_and_frequencies() {
        assert_eq!(
            link_of("see https://x.example/a b").as_deref(),
            Some("https://x.example/a")
        );
        assert_eq!(
            link_of("www.x.org/p").as_deref(),
            Some("https://www.x.org/p")
        );
        assert_eq!(link_of("W9XYZ"), None);
        assert_eq!(freq_text("146.940", "-", "107.2"), "146.940- · 107.2 Hz");
        assert_eq!(freq_text("7.272", "", "LSB"), "7.272 · LSB");
        assert_eq!(
            freq_text("146.52", "+0.6", "simplex"),
            "146.52 +0.6 · simplex"
        );
    }
}
