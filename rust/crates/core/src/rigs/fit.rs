//! What a radio's memory channels can hold, whether a library entry fits one, its short name, and home
//! (`src/features/rigs/fit.ts`).

use super::chirp::{chirp_tone_note, no_transmit};
use super::{Refusal, bad, collapse_space, cut, entries, fixed, is_space, ns, truthy_f};
use crate::config::{Station, StationKind};
use crate::geo::{LatLon, grid_to_lat_lon, path_to};
use crate::jsutil::{self, len16, slice16};
use crate::log::js_string;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::LazyLock;

/// A radio's base profile; an empty or `None` field means "not known".
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub name_len: Option<f64>,
    pub tx: String,
    pub mem_modes: Vec<String>,
    pub ctcss: Option<bool>,
    pub dcs: Option<bool>,
    pub tones: Vec<f64>,
    pub split: Option<bool>,
    pub max_offset_mhz: Option<f64>,
    pub steps: Vec<f64>,
    pub scan_lists: Option<f64>,
    pub powers: String,
    pub programming: String,
    pub banks: String,
    pub bank_size: Option<f64>,
    pub bank_word: String,
    pub number_from: f64,
    pub bank_in_label: bool,
    /// Channel settings, in JavaScript's key order.
    pub settings: Vec<(String, Vec<String>)>,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            name_len: None,
            tx: String::new(),
            mem_modes: vec![],
            ctcss: None,
            dcs: None,
            tones: vec![],
            split: None,
            max_offset_mhz: None,
            steps: vec![],
            scan_lists: None,
            powers: String::new(),
            programming: String::new(),
            banks: String::new(),
            bank_size: None,
            bank_word: String::new(),
            number_from: 1.0,
            bank_in_label: true,
            settings: vec![],
        }
    }
}

impl Profile {
    /// As it is served (the key order of `readProfile`).
    pub fn json(&self) -> Value {
        let settings: Map<String, Value> = self
            .settings
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        json!({
            "nameLen": self.name_len, "tx": self.tx, "memModes": self.mem_modes, "ctcss": self.ctcss,
            "dcs": self.dcs, "tones": self.tones, "split": self.split, "maxOffsetMhz": self.max_offset_mhz,
            "steps": self.steps, "scanLists": self.scan_lists, "powers": self.powers,
            "programming": self.programming, "banks": self.banks, "bankSize": self.bank_size,
            "bankWord": self.bank_word, "numberFrom": self.number_from, "bankInLabel": self.bank_in_label,
            "settings": settings,
        })
    }

    /// `p.banks ? p.banks.split(',') : []`
    fn bank_list(&self) -> Vec<&str> {
        if self.banks.is_empty() {
            vec![]
        } else {
            self.banks.split(',').collect()
        }
    }

    /// `bankSize`, when it is truthy.
    fn size(&self) -> Option<f64> {
        self.bank_size.filter(|n| truthy_f(*n))
    }
}

static RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^([0-9]+(?:\.[0-9]+)?)[[\s\x{feff}]--\x{85}]*(?:-|[tT][oO]|–)[[\s\x{feff}]--\x{85}]*([0-9]+(?:\.[0-9]+)?)$",
    )
    .unwrap()
});
static MHZ_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[[\s\x{feff}]--\x{85}]*[mM][hH][zZ]$").unwrap());

/// Ranges in MHz as typed ("144-148, 420-450") into Hz; the text of the first part that is not one.
pub fn ranges(t: &str) -> Result<Vec<(f64, f64)>, String> {
    let mut out = vec![];
    for part in t
        .split([',', ';'])
        .map(jsutil::trim)
        .filter(|p| !p.is_empty())
    {
        let stripped = MHZ_SUFFIX.replace(part, "");
        let (lo, hi) = match RANGE.captures(&stripped) {
            Some(c) => (jsutil::number(&c[1]), jsutil::number(&c[2])),
            None => (f64::NAN, f64::NAN),
        };
        if !(lo >= 0.0 && hi > lo && hi <= 100_000.0) {
            return Err(part.to_string());
        }
        out.push((jsutil::round(lo * 1e6), jsutil::round(hi * 1e6)));
    }
    Ok(out)
}

pub fn covers(rs: &[(f64, f64)], hz: f64) -> bool {
    rs.is_empty() || rs.iter().any(|(lo, hi)| hz >= *lo && hz <= *hi)
}

fn boolean(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s == "true" => Some(true),
        Value::String(s) if s == "false" => Some(false),
        Value::Number(n) if n.as_f64() == Some(1.0) => Some(true),
        Value::Number(n) if n.as_f64() == Some(0.0) => Some(false),
        _ => None,
    }
}

fn number_in(v: &Value, what: &str, min: f64, max: f64) -> Result<Option<f64>, Refusal> {
    if v.is_null() || v.as_str() == Some("") {
        return Ok(None);
    }
    let x = super::js_number(v);
    if !x.is_finite() || x < min || x > max {
        return bad(format!(
            "{what} must be a number from {} to {}",
            ns(min),
            ns(max)
        ));
    }
    Ok(Some(x))
}

fn words(v: &Value, max: usize) -> String {
    super::text(Some(v), max)
}

/// `split(/[,;\s]+/)`
fn split_list(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c == ',' || c == ';' || is_space(c))
}

/// The items of a list given as an array or as text (`Array.isArray(v) ? v : String(v ?? '').split(...)`).
fn list_of(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => vec![json!("")],
        other => split_list(&js_string(other)).map(|s| json!(s)).collect(),
    }
}

fn unique(it: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    it.filter(|x| seen.insert(x.clone())).collect()
}

/// "A-E", "A,B,C" or "1-9" into the bank names in order.
pub fn bank_names(t: &str) -> Result<Vec<String>, Refusal> {
    let t = jsutil::trim(t);
    if t.is_empty() {
        return Ok(vec![]);
    }
    static R: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([A-Za-z0-9])[[\s\x{feff}]--\x{85}]*-[[\s\x{feff}]--\x{85}]*([A-Za-z0-9])$")
            .unwrap()
    });
    if let Some(c) = R.captures(t) {
        let a = c[1].to_ascii_uppercase().as_bytes()[0];
        let b = c[2].to_ascii_uppercase().as_bytes()[0];
        if b < a || b - a > 40 {
            return bad(format!("banks: \"{t}\" is not a range like A-E"));
        }
        return Ok((a..=b).map(|x| (x as char).to_string()).collect());
    }
    let out: Vec<String> = split_list(t)
        .map(jsutil::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect();
    if out.len() > 100 || out.iter().any(|x| len16(x) > 6) {
        return bad("banks: up to 100 names of at most 6 characters");
    }
    Ok(out)
}

fn settings_def(v: &Value) -> Result<Vec<(String, Vec<String>)>, Refusal> {
    if v.is_null() || v.as_str() == Some("") {
        return Ok(vec![]);
    }
    let Value::Object(m) = v else {
        return bad("settings must be an object: { \"power\": [\"High\", \"Low\"], ... }");
    };
    let mut out: Vec<(String, Vec<String>)> = vec![];
    for (k, vals) in entries(m).into_iter().take(40) {
        let key = cut(jsutil::trim(k), 40);
        if key.is_empty() {
            continue;
        }
        let list: Vec<String> = match vals {
            Value::Array(a) => a
                .iter()
                .map(|x| cut(jsutil::trim(&js_string(x)), 60))
                .filter(|x| !x.is_empty())
                .take(60)
                .collect(),
            _ => vec![],
        };
        match out.iter_mut().find(|(n, _)| *n == key) {
            Some(e) => e.1 = list,
            None => out.push((key, list)),
        }
    }
    Ok(crate::log::js_key_order(out))
}

/// `readProfile(b, base)`.
pub fn read_profile(b: &Value, base: &Profile) -> Result<Profile, Refusal> {
    if b.is_null() {
        return Ok(base.clone());
    }
    let Value::Object(o) = b else {
        return bad("profile must be an object");
    };
    let g = |k: &str| o.get(k);
    let tx = g("tx").map_or_else(|| base.tx.clone(), |v| words(v, 300));
    let opt_num = |k: &str, min: f64, max: f64, base: Option<f64>| match g(k) {
        Some(v) => number_in(v, k, min, max),
        None => Ok(base),
    };
    let name_len = opt_num("nameLen", 0.0, 64.0, base.name_len)?;
    let tx: Vec<String> = ranges(&tx)
        .map_err(|p| {
            Refusal::Bad(format!(
                "transmit ranges: \"{p}\" is not a range in MHz like 144-148"
            ))
        })?
        .into_iter()
        .map(|(lo, hi)| format!("{}-{}", ns(lo / 1e6), ns(hi / 1e6)))
        .collect();
    let mem_modes = match g("memModes") {
        Some(v) => {
            let mut m = unique(
                list_of(v)
                    .iter()
                    .map(|x| jsutil::trim(&js_string(x)).to_uppercase())
                    .filter(|x| !x.is_empty()),
            );
            m.truncate(30);
            m
        }
        None => base.mem_modes.clone(),
    };
    let ctcss = g("ctcss").map_or(base.ctcss, boolean);
    let dcs = g("dcs").map_or(base.dcs, boolean);
    let kept = |x: &Value| !(x.is_null() || x.as_str() == Some(""));
    let tones = match g("tones") {
        Some(v) => {
            let mut t: Vec<f64> = vec![];
            for x in list_of(v).iter().filter(|x| kept(x)) {
                let n = number_in(x, "tones", 33.0, 300.0)?.unwrap_or(0.0);
                if !t.contains(&n) {
                    t.push(n);
                }
            }
            t.sort_by(f64::total_cmp);
            t.truncate(60);
            t
        }
        None => base.tones.clone(),
    };
    let split = g("split").map_or(base.split, boolean);
    let max_offset_mhz = opt_num("maxOffsetMhz", 0.0, 10_000.0, base.max_offset_mhz)?;
    let steps = match g("steps") {
        Some(v) => {
            let mut s = vec![];
            for x in list_of(v).iter().filter(|x| kept(x)) {
                s.push(number_in(x, "steps", 0.001, 10_000.0)?.unwrap_or(0.0));
            }
            s.truncate(40);
            s
        }
        None => base.steps.clone(),
    };
    let scan_lists = opt_num("scanLists", 0.0, 1000.0, base.scan_lists)?;
    let powers = g("powers").map_or_else(|| base.powers.clone(), |v| words(v, 200));
    let programming = g("programming").map_or_else(|| base.programming.clone(), |v| words(v, 200));
    let banks = match g("banks") {
        Some(v) => bank_names(&words(v, 200))?.join(","),
        None => base.banks.clone(),
    };
    let bank_size = opt_num("bankSize", 1.0, 10_000.0, base.bank_size)?;
    let bank_word = g("bankWord").map_or_else(|| base.bank_word.clone(), |v| words(v, 40));
    let number_from = g("numberFrom").map_or(base.number_from, |v| {
        if super::js_number(v) == 0.0 { 0.0 } else { 1.0 }
    });
    let bank_in_label = g("bankInLabel").map_or(base.bank_in_label, |v| boolean(v) != Some(false));
    let settings = match g("settings") {
        Some(v) => settings_def(v)?,
        None => base.settings.clone(),
    };
    let mut p = Profile {
        name_len,
        tx: tx.join(", "),
        mem_modes,
        ctcss,
        dcs,
        tones,
        split,
        max_offset_mhz,
        steps,
        scan_lists,
        powers,
        programming,
        banks,
        bank_size: bank_size.map(f64::trunc),
        bank_word,
        number_from,
        bank_in_label,
        settings,
    };
    if !p.banks.is_empty() && p.size().is_none() {
        return bad("banks need bankSize: how many channels each bank holds");
    }
    p.name_len = p.name_len.map(f64::trunc);
    p.scan_lists = p.scan_lists.map(f64::trunc);
    Ok(p)
}

/// `parseStoredProfile`. Text this does not read is never an empty profile, which limits nothing: JavaScript may read
/// what Rust does not (a lone surrogate from a cut emoji), so the TypeScript server decides.
pub fn stored_profile(t: &str) -> Result<Profile, Refusal> {
    if t.is_empty() {
        return Ok(Profile::default());
    }
    serde_json::from_str::<Value>(t)
        .ok()
        .and_then(|v| read_profile(&v, &Profile::default()).ok())
        .ok_or(Refusal::Forward)
}

/// How the radio shows a channel.
pub fn channel_label(p: &Profile, ch: f64) -> String {
    let from = p.number_from;
    let names = p.bank_list();
    let size = p.size();
    let pad = |s: String, w: usize| format!("{}{s}", "0".repeat(w.saturating_sub(s.len())));
    let Some(size) = size.filter(|_| !names.is_empty() && p.bank_in_label) else {
        return pad(ns(ch - 1.0 + from), 3);
    };
    let b = ((ch - 1.0) / size).floor();
    let i = ((ch - 1.0) % size) + from;
    let w = ns(size - 1.0 + from).len();
    if b >= 0.0 && b < names.len() as f64 {
        format!("{}{}", names[b as usize], pad(ns(i), w))
    } else {
        ns(ch)
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

/// "A23" (or the plain number the radio shows) back into the channel number.
pub fn channel_from_label(p: &Profile, label: &str) -> Option<f64> {
    let from = p.number_from;
    let t = jsutil::trim(label).to_uppercase();
    if digits(&t) {
        let n = jsutil::number(&t) + 1.0 - from;
        return (n >= 1.0).then_some(n);
    }
    let size = p.size().filter(|_| p.bank_in_label)?;
    for (b, name) in p.bank_list().iter().enumerate() {
        if let Some(rest) = t.strip_prefix(&name.to_uppercase())
            && digits(rest)
        {
            let i = jsutil::number(rest) + 1.0 - from;
            return (i >= 1.0 && i <= size).then_some(b as f64 * size + i);
        }
    }
    None
}

/// Which of the radio's own banks a channel is in, or None on a radio without banks.
pub fn bank_index(p: &Profile, ch: f64) -> Option<f64> {
    let size = p.size().filter(|_| !p.banks.is_empty())?;
    Some(((ch - 1.0) / size).floor())
}

/// `readChannelSettings(v, p)`.
pub fn channel_settings(v: &Value, p: &Profile) -> Result<Vec<(String, String)>, Refusal> {
    if v.is_null() || v.as_str() == Some("") {
        return Ok(vec![]);
    }
    let Value::Object(m) = v else {
        return bad("channel settings must be an object");
    };
    let mut out: Vec<(String, String)> = vec![];
    let known: Vec<&str> = p.settings.iter().map(|(k, _)| k.as_str()).collect();
    for (k, raw) in entries(m).into_iter().take(40) {
        let val = match raw {
            Value::Null => String::new(),
            v => cut(jsutil::trim(&js_string(v)), 60),
        };
        if val.is_empty() {
            continue;
        }
        if !known.is_empty() && !known.contains(&k.as_str()) {
            return bad(format!(
                "this radio has no channel setting \"{k}\" (it has {})",
                known.join(", ")
            ));
        }
        if let Some((_, allowed)) = p.settings.iter().find(|(n, _)| n == k)
            && !allowed.is_empty()
            && !allowed.contains(&val)
        {
            return bad(format!("{k} must be one of {}", allowed.join(", ")));
        }
        let key = cut(k, 40);
        // cut in the middle of a character: JavaScript stores the half pair, escaped, which this cannot hold
        let half = |out: &str, from: &str| out.contains('\u{FFFD}') && !from.contains('\u{FFFD}');
        if half(&val, &js_string(raw)) || half(&key, k) {
            return Err(Refusal::Forward);
        }
        match out.iter_mut().find(|(n, _)| *n == key) {
            Some(e) => e.1 = val,
            None => out.push((key, val)),
        }
    }
    Ok(crate::log::js_key_order(out))
}

fn level_key(s: &str) -> String {
    s.to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .collect()
}

/// The levels a profile's power text names with their watts.
pub fn power_levels(powers: &str) -> Vec<(String, f64)> {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([^\n\r\x{2028}\x{2029}]*?)[[\s\x{feff}]--\x{85}]*<?[[\s\x{feff}]--\x{85}]*([0-9]+(?:\.[0-9]+)?)[[\s\x{feff}]--\x{85}]*([mM][wW]|[wW])$")
            .unwrap()
    });
    let mut out: Vec<(String, f64)> = vec![];
    for part in powers.split(',') {
        let Some(m) = R.captures(jsutil::trim(part)) else {
            continue;
        };
        if m[1].is_empty() {
            continue;
        }
        let n = jsutil::number(&m[2]);
        let w = if m[3].len() == 2 { n / 1000.0 } else { n };
        let k = level_key(&m[1]);
        match out.iter_mut().find(|(n, _)| *n == k) {
            Some(e) => e.1 = w,
            None => out.push((k, w)),
        }
    }
    out
}

/// "5W", "0.125 W", "20mW", "5" into watts.
fn watts_of(t: &str) -> Option<f64> {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([0-9]+(?:\.[0-9]+)?)[[\s\x{feff}]--\x{85}]*([mM][wW]|[wW])?$").unwrap()
    });
    let c = R.captures(jsutil::trim(t))?;
    let n = jsutil::number(&c[1]);
    Some(if c.get(2).is_some_and(|u| u.len() == 2) {
        n / 1000.0
    } else {
        n
    })
}

/// A channel's power level as CHIRP's Power column takes it.
pub fn level_watts(level: Option<&str>, powers: &str) -> Option<String> {
    let level = level.filter(|l| !l.is_empty())?;
    let watts = watts_of(level).or_else(|| {
        let k = level_key(level);
        power_levels(powers)
            .into_iter()
            .find(|(n, _)| *n == k)
            .map(|x| x.1)
    })?;
    if watts.is_nan() || watts <= 0.0 {
        return None;
    }
    Some(format!("{}W", ns(jsutil::number(&fixed(watts, 3)))))
}

/// Watts from a CHIRP CSV to the nearest level the radio's power setting lists.
pub fn watts_level(power: Option<&str>, p: &Profile) -> Option<String> {
    let power = power.filter(|x| !x.is_empty())?;
    let allowed: &[String] = p
        .settings
        .iter()
        .find(|(k, _)| k == "power")
        .map(|(_, v)| v.as_slice())
        .unwrap_or(&[]);
    if allowed.iter().any(|a| a == power) {
        return Some(power.to_string());
    }
    let watts = watts_of(power)?;
    let levels = power_levels(&p.powers);
    let mut best = None;
    let mut gap = f64::INFINITY;
    for name in allowed {
        let k = level_key(name);
        let Some((_, lw)) = levels.iter().find(|(n, _)| *n == k) else {
            continue;
        };
        let d = (lw / watts).ln().abs();
        if d < gap {
            gap = d;
            best = Some(name.clone());
        }
    }
    best
}

/// A name cut to `len` UTF-16 units, keeping what tells channels apart; unique among `taken` (upper case).
pub fn short_name(name: &str, len: f64, taken: &HashSet<String>) -> String {
    let clean = jsutil::trim(&collapse_space(name)).to_string();
    if len <= 0.0 {
        return String::new();
    }
    let len = len.min(1e6) as usize;
    let s = fit_name(&clean, len);
    if !taken.contains(&s.to_uppercase()) {
        return s;
    }
    for i in 2..100 {
        let suffix = i.to_string();
        // slice(0, len - suffix.length): never negative here
        let t = slice16(&s, 0, len.saturating_sub(suffix.len())) + &suffix;
        if !taken.contains(&t.to_uppercase()) {
            return t;
        }
    }
    s
}

fn is_frequency_word(w: &str) -> bool {
    w.split_once('.')
        .is_some_and(|(a, b)| digits(a) && digits(b))
}

fn without_vowels(w: &str) -> String {
    let mut out = String::new();
    let mut prev_word = false;
    for c in w.chars() {
        if !(prev_word && matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')) {
            out.push(c);
        }
        prev_word = c.is_ascii_alphanumeric() || c == '_';
    }
    out
}

fn fit_name(name: &str, len: usize) -> String {
    let mut s = name.to_string();
    if len16(&s) <= len {
        return s;
    }
    let no_mhz: Vec<&str> = s.split(' ').filter(|w| !is_frequency_word(w)).collect();
    let no_mhz = no_mhz.join(" ");
    if !no_mhz.is_empty() && no_mhz != s {
        s = no_mhz;
    }
    if len16(&s) <= len {
        return s;
    }
    // a trailing channel number stays whole
    let parts = s.rsplit_once(' ').filter(|(head, tail)| {
        let d = tail.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &tail[d.min(tail.len())..];
        !head.is_empty()
            && !head.ends_with(is_space)
            && (1..=3).contains(&d)
            && (rest.is_empty() || (rest.len() == 1 && rest.as_bytes()[0].is_ascii_alphabetic()))
    });
    let tail = match parts {
        Some((_, t)) if (len16(t) as i64) < len as i64 - 1 => t.to_string(),
        _ => String::new(),
    };
    let head = match parts {
        Some((h, _)) if !tail.is_empty() => h.to_string(),
        _ => s.clone(),
    };
    let room = len - len16(&tail) - usize::from(!tail.is_empty());
    let mut h = head;
    if len16(&h) > room {
        h = h
            .split(' ')
            .enumerate()
            .map(|(i, w)| {
                if i == 0 {
                    w.to_string()
                } else {
                    without_vowels(w)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    let first = len16(h.split(' ').next().unwrap_or(""));
    if len16(&h) > room && first + 4 > room {
        h = h.replace(' ', "");
    }
    let h = jsutil::trim_end(&slice16(&h, 0, room)).to_string();
    if tail.is_empty() {
        h
    } else {
        format!("{h} {tail}")
    }
}

/// What of an entry matters for whether a radio holds it.
pub struct FitEntry<'a> {
    pub freq: f64,
    pub mode: &'a str,
    pub offset: f64,
    pub tone: Option<f64>,
    pub ctone: Option<f64>,
    pub notes: &'a str,
    pub tone_mode: &'a str,
    pub cross_mode: &'a str,
    pub duplex: &'a str,
}

/// What of a radio matters.
#[derive(Debug, Clone)]
pub struct FitRig {
    pub modes: Vec<String>,
    pub coverage: Vec<(f64, f64)>,
    pub profile: Profile,
    pub kind: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fit {
    pub refuse: Option<String>,
    pub rx_only: bool,
    pub no_tone: bool,
    pub warnings: Vec<String>,
}

fn mhz(hz: f64) -> String {
    let s = fixed(hz / 1e6, 4);
    let s = s.trim_end_matches('0');
    s.strip_suffix('.').unwrap_or(s).to_string()
}

fn alias(m: &str) -> &str {
    match m {
        "DSTAR" | "D-STAR" => "DV",
        "YSF" => "C4FM",
        other => other,
    }
}

pub fn fit_for(rig: &FitRig, m: &FitEntry) -> Fit {
    let mut warnings: Vec<String> = vec![];
    let p = &rig.profile;
    let no = |refuse: String, warnings: Vec<String>| Fit {
        refuse: Some(refuse),
        rx_only: false,
        no_tone: false,
        warnings,
    };
    if !covers(&rig.coverage, m.freq) {
        return no(format!("it does not receive {} MHz", mhz(m.freq)), warnings);
    }
    let upper = m.mode.to_uppercase();
    let mode = alias(&upper);
    if !p.mem_modes.is_empty() {
        if !p.mem_modes.iter().any(|x| x == mode) {
            if mode == "NFM" && p.mem_modes.iter().any(|x| x == "FM") {
                warnings.push("stored as FM (wide): narrow FM sounds quieter on it".into());
            } else {
                return no(format!("its memories do not store {mode}"), warnings);
            }
        }
    } else if !rig.modes.is_empty() {
        let need = match mode {
            "USB" | "LSB" => "SSB",
            "NFM" | "WFM" => "FM",
            "DSTAR" | "D-STAR" => "DV",
            "YSF" => "C4FM",
            other => other,
        };
        if !rig.modes.iter().any(|x| x.to_uppercase() == need) {
            return no(format!("it has no {need}"), warnings);
        }
    }
    let mut rx_only = false;
    let mut no_tone = false;
    let tm = m.tone_mode;
    let note_dcs = chirp_tone_note(m.notes).is_some_and(|n| n.starts_with("DTCS"));
    let dcs = tm == "DTCS" || (tm == "Cross" && m.cross_mode.contains("DTCS")) || note_dcs;
    let ctcss = (m.tone.is_some_and(truthy_f) && (tm == "Tone" || tm == "TSQL"))
        || (tm == "Cross" && m.cross_mode.contains("Tone"));
    let transmits = !no_transmit(m.freq, m.offset, m.notes, m.duplex);
    let ctone = if tm == "TSQL" || tm == "Cross" {
        m.ctone
    } else {
        None
    };
    let missing: Vec<f64> = [m.tone, ctone]
        .into_iter()
        .flatten()
        .filter(|t| truthy_f(*t) && !p.tones.is_empty() && !p.tones.contains(t))
        .collect();
    if ctcss && p.ctcss == Some(false) {
        no_tone = true;
        warnings.push(
            "stored without its CTCSS tone (its memories hold none): it hears everything there"
                .into(),
        );
    } else if ctcss && !missing.is_empty() {
        no_tone = true;
        warnings.push(format!(
            "stored without its tone: it has no {} Hz",
            fixed(missing[0], 1)
        ));
    }
    if dcs && p.dcs == Some(false) {
        no_tone = true;
        warnings.push(
            "stored without its DCS code (its memories hold none): it hears everything there"
                .into(),
        );
    }
    // the code may also come from an old entry's notes, with no tone mode set
    if no_tone && transmits {
        rx_only = true;
    }
    if transmits && m.duplex == "split" && p.split == Some(false) {
        rx_only = true;
        warnings
            .push("receive only on it: its memories hold no split (odd) transmit frequency".into());
    }
    if transmits
        && truthy_f(m.offset)
        && let Some(max) = p.max_offset_mhz
        && m.offset.abs() > max * 1e6
    {
        rx_only = true;
        warnings.push(format!(
            "receive only on it: its largest offset is {} MHz",
            ns(max)
        ));
    }
    if transmits {
        // ranges that cannot be read allow no transmitting (a stored profile is checked when it is read)
        let readable = ranges(&p.tx);
        let tx = readable.as_deref().unwrap_or_default();
        if rig.kind == "receiver" || readable.is_err() {
            rx_only = true;
        } else if !tx.is_empty() && !covers(tx, m.freq + m.offset) {
            rx_only = true;
            warnings.push(format!(
                "receive only on it: it does not transmit on {} MHz",
                mhz(m.freq + m.offset)
            ));
        }
    }
    if no_tone
        && rx_only
        && rig.kind != "receiver"
        && !warnings.iter().any(|w| w.starts_with("receive only"))
    {
        warnings.push("receive only on it: without the tone it cannot open that repeater".into());
    }
    if p.name_len == Some(0.0) {
        warnings.push("it stores no names".into());
    }
    Fit {
        refuse: None,
        rx_only,
        no_tone,
        warnings,
    }
}

/// "39.5, -105" into a point.
pub fn parse_lat_lon(v: &str) -> Option<LatLon> {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(-?[0-9]+(?:\.[0-9]+)?)[[\s\x{feff}]--\x{85}]*[[, \s\x{feff}]--\x{85}][[\s\x{feff}]--\x{85}]*(-?[0-9]+(?:\.[0-9]+)?)$")
            .unwrap()
    });
    let c = R.captures(jsutil::trim(v))?;
    // `[, ]` in the TypeScript is a comma or a space: a tab or newline alone does not separate
    let between = &jsutil::trim(v)[c.get(1)?.end()..c.get(2)?.start()];
    if !between.contains([',', ' ']) {
        return None;
    }
    let (lat, lon) = (jsutil::number(&c[1]), jsutil::number(&c[2]));
    (lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some(LatLon { lat, lon })
}

/// Where distances are measured from: the setting, else the current home station's grid.
pub fn home_point(setting: Option<&str>, stations: &[Station]) -> Option<LatLon> {
    if let Some(p) = setting.and_then(parse_lat_lon) {
        return Some(p);
    }
    let st = stations
        .iter()
        .find(|s| {
            s.kind == StationKind::Fixed && !s.archive && s.to.as_deref().is_none_or(str::is_empty)
        })
        .or_else(|| stations.iter().find(|s| !s.archive))
        .or_else(|| stations.first())?;
    grid_to_lat_lon(&st.grid)
}

/// Statute miles (one decimal) and bearing (whole degrees) from home.
pub fn from_home(home: Option<LatLon>, at: Option<LatLon>) -> Option<(f64, f64)> {
    let p = path_to(home?, at?);
    Some((
        jsutil::round((p.km / 1.609344) * 10.0) / 10.0,
        jsutil::round(p.bearing) % 360.0,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn banks() -> Profile {
        Profile {
            banks: "A,B,C,D,E".into(),
            bank_size: Some(99.0),
            ..Profile::default()
        }
    }

    #[test]
    fn labels_and_back() {
        let p = banks();
        assert_eq!(channel_label(&p, 122.0), "B23");
        assert_eq!(channel_from_label(&p, "b23"), Some(122.0));
        assert_eq!(channel_from_label(&p, "B100"), None);
        let r = Profile {
            number_from: 0.0,
            bank_in_label: false,
            ..banks()
        };
        assert_eq!(channel_label(&r, 1.0), "000");
        assert_eq!(channel_from_label(&r, "0"), Some(1.0));
        assert_eq!(channel_label(&Profile::default(), 7.0), "007");
    }

    #[test]
    fn short_names() {
        let none = HashSet::new();
        assert_eq!(short_name("Fire Main 12", 8.0, &none), "FireM 12");
        assert_eq!(
            short_name("N0CALL Springfield 447.125", 16.0, &none),
            "N0CALL Sprngfld"
        );
        let taken: HashSet<String> = ["ABCD".to_string()].into();
        assert_eq!(short_name("Abcd", 4.0, &taken), "Abc2");
    }
}
