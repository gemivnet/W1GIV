//! DXCC resolver: callsign to DXCC entity, CQ and ITU zones and continent, from AD1C's country file (cty.csv from
//! country-files.com). A port of `src/features/dxcc.ts`: same parsing, same matching rules, same answers.
//!
//! cty.csv rows: primary prefix (a leading `*` marks a WAE-only entity), name, ADIF DXCC number, continent, CQ zone,
//! ITU zone, latitude, longitude (west positive), UTC offset (west positive), then the aliases separated by spaces and
//! ended by `;`. An alias is a prefix, or `=CALL` for one exact call, optionally followed by `(CQ zone)` `[ITU zone]`
//! `<lat/lon>` `{continent}` `~UTC offset~` overrides.

use crate::jsutil::{self, Num};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// The built-in copy (prefixes only), used until a cty.csv has been downloaded.
pub const CTY_FALLBACK: &str = include_str!("cty_fallback.csv");

/// One row of the country file.
#[derive(Debug, Clone)]
pub struct CtyEntity {
    pub prefix: String,
    pub name: String,
    pub dxcc: f64,
    pub cont: String,
    pub cqz: f64,
    pub ituz: f64,
    pub lat: f64,
    pub lon: f64,
    pub tz: f64,
    /// A WAE-only entity (Sicily, Shetland): counts as its parent DXCC entity.
    pub wae: bool,
}

#[derive(Debug, Clone, Default)]
struct Alias {
    e: usize,
    cqz: Option<f64>,
    ituz: Option<f64>,
    cont: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    tz: Option<f64>,
}

/// What a callsign resolved to.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub call: String,
    pub dxcc: f64,
    /// DXCC entity name (for a WAE-only area, its parent entity).
    pub entity: String,
    /// WAE area name when the call is in one.
    pub area: Option<String>,
    pub prefix: String,
    pub cqz: f64,
    pub ituz: f64,
    pub cont: String,
    pub lat: f64,
    pub lon: f64,
    pub tz: f64,
    /// The cty alias that decided: `=K1ABC/P` for an exact call, `VP2E` for a prefix.
    pub matched: String,
}

impl Resolved {
    /// The JSON the API gives (key order as the TypeScript object).
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        let num = |x: f64| serde_json::to_value(Num(x)).unwrap_or(Value::Null);
        m.insert("call".into(), self.call.clone().into());
        m.insert("dxcc".into(), num(self.dxcc));
        m.insert("entity".into(), self.entity.clone().into());
        if let Some(a) = &self.area {
            m.insert("area".into(), a.clone().into());
        }
        m.insert("prefix".into(), self.prefix.clone().into());
        m.insert("cqz".into(), num(self.cqz));
        m.insert("ituz".into(), num(self.ituz));
        m.insert("cont".into(), self.cont.clone().into());
        m.insert("lat".into(), num(self.lat));
        m.insert("lon".into(), num(self.lon));
        m.insert("tz".into(), num(self.tz));
        m.insert("matched".into(), self.matched.clone().into());
        Value::Object(m)
    }
}

const DROP_SUFFIX: [&str; 14] = [
    "P", "M", "QRP", "QRPP", "A", "B", "LH", "AE", "AG", "KT", "J", "R", "RV", "T",
];
const NO_ENTITY: [&str; 2] = ["MM", "AM"];

/// Canadian call areas whose zones are not the country's own 5 and 9.
const VE_ZONES: [(&str, f64, f64); 7] = [
    ("2", 5.0, 4.0),
    ("3", 4.0, 4.0),
    ("4", 4.0, 3.0),
    ("5", 4.0, 3.0),
    ("6", 4.0, 2.0),
    ("7", 3.0, 2.0),
    ("8", 1.0, 3.0),
];
const VE_PREFIXES: [&str; 12] = [
    "CF", "CG", "CJ", "CK", "VA", "VB", "VC", "VE", "VG", "VX", "XL", "XM",
];

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(=?)([A-Z0-9/]+)(.*)$").unwrap());
static OVERRIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\((\d+)\)|\[(\d+)\]|<([-\d.]+)/([-\d.]+)>|\{(\w+)\}|~([-\d.]+)~").unwrap()
});
static CALL_OK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9/]+$").unwrap());
static AREA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?)(\d)([A-Z]+)$").unwrap());
static ENDS_DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9]*\d$").unwrap());
static KG4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^KG4([A-Z]|[A-Z]{3})$").unwrap());
static VK_SPECIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^VK(9L|0M)$").unwrap());

/// A parsed country file.
#[derive(Debug, Clone)]
pub struct Cty {
    pub entities: Vec<CtyEntity>,
    exact: HashMap<String, Alias>,
    prefixes: HashMap<String, Alias>,
    names: HashMap<u64, String>,
}

fn key(dxcc: f64) -> u64 {
    dxcc.to_bits()
}

impl Cty {
    pub fn new(text: &str) -> Cty {
        let mut c = Cty {
            entities: vec![],
            exact: HashMap::new(),
            prefixes: HashMap::new(),
            names: HashMap::new(),
        };
        for raw in text.split('\n') {
            let line = jsutil::trim(raw.strip_suffix('\r').unwrap_or(raw));
            if line.is_empty() {
                continue;
            }
            let p: Vec<&str> = line.split(',').collect();
            if p.len() < 10 {
                continue;
            }
            let wae = p[0].starts_with('*');
            let e = CtyEntity {
                prefix: p[0].strip_prefix('*').unwrap_or(p[0]).to_string(),
                name: jsutil::trim(p[1]).to_string(),
                dxcc: jsutil::number(p[2]),
                cont: p[3].to_string(),
                cqz: jsutil::number(p[4]),
                ituz: jsutil::number(p[5]),
                lat: jsutil::number(p[6]),
                lon: -jsutil::number(p[7]),
                tz: -jsutil::number(p[8]),
                wae,
            };
            if !e.dxcc.is_finite() || e.dxcc == 0.0 {
                continue;
            }
            let idx = c.entities.len();
            if !wae && !c.names.contains_key(&key(e.dxcc)) {
                c.names.insert(key(e.dxcc), e.name.clone());
            }
            c.entities.push(e);
            let aliases = p[9..].join(",");
            let aliases = aliases.trim_end_matches(|ch: char| ch.is_whitespace());
            let aliases = aliases.strip_suffix(';').unwrap_or(aliases);
            // `replace(/;\s*$/, '')`: a final ";" with any whitespace after it
            for tok in aliases.split_whitespace() {
                let Some(m) = TOKEN.captures(tok) else {
                    continue;
                };
                let mut a = Alias {
                    e: idx,
                    ..Default::default()
                };
                for o in OVERRIDE.captures_iter(&m[3]) {
                    if let Some(x) = o.get(1) {
                        a.cqz = Some(jsutil::number(x.as_str()));
                    } else if let Some(x) = o.get(2) {
                        a.ituz = Some(jsutil::number(x.as_str()));
                    } else if let Some(x) = o.get(3) {
                        a.lat = Some(jsutil::number(x.as_str()));
                        a.lon = Some(-jsutil::number(&o[4]));
                    } else if let Some(x) = o.get(5) {
                        a.cont = Some(x.as_str().to_string());
                    } else if let Some(x) = o.get(6) {
                        a.tz = Some(-jsutil::number(x.as_str()));
                    }
                }
                let table = if m[1].is_empty() {
                    &mut c.prefixes
                } else {
                    &mut c.exact
                };
                table.insert(m[2].to_string(), a);
            }
        }
        // The small cty.csv has no prefixes for Lord Howe and Macquarie, and gives nearly all of Canada one zone
        let specials: Vec<(usize, String)> = c
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| VK_SPECIAL.is_match(&e.prefix))
            .map(|(i, e)| (i, e.prefix.clone()))
            .collect();
        for (i, p) in specials {
            c.prefixes.entry(p).or_insert(Alias {
                e: i,
                ..Default::default()
            });
        }
        if let Some(ve) = c.entities.iter().position(|e| e.dxcc == 1.0) {
            for (digit, cqz, ituz) in VE_ZONES {
                for p in VE_PREFIXES {
                    c.prefixes.entry(format!("{p}{digit}")).or_insert(Alias {
                        e: ve,
                        cqz: Some(cqz),
                        ituz: Some(ituz),
                        ..Default::default()
                    });
                }
            }
        }
        // A WAE-only area whose number has no DXCC row of its own keeps its own name.
        for e in &c.entities {
            c.names.entry(key(e.dxcc)).or_insert_with(|| e.name.clone());
        }
        c
    }

    /// The built-in copy.
    pub fn fallback() -> Cty {
        Cty::new(CTY_FALLBACK)
    }

    pub fn size(&self) -> usize {
        self.entities.len()
    }

    /// The DXCC entity of a callsign, or None (maritime/aeronautical mobile, or nothing matches).
    pub fn resolve(&self, input: &str) -> Option<Resolved> {
        let call: String = input
            .to_uppercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if !CALL_OK.is_match(&call) || !call.chars().any(|c| c.is_ascii_uppercase()) {
            return None;
        }
        if let Some(ex) = self.exact.get(&call) {
            return Some(self.out(&call, ex, format!("={call}")));
        }
        let mut parts: Vec<&str> = call.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() > 1 && NO_ENTITY.contains(parts.last().unwrap()) {
            return None;
        }
        let mut area: Option<&str> = None;
        while parts.len() > 1 {
            let last = *parts.last().unwrap();
            if DROP_SUFFIX.contains(&last) {
                parts.pop();
            } else if last.len() == 1 && last.as_bytes()[0].is_ascii_digit() {
                area = Some(last);
                parts.pop();
            } else {
                break;
            }
        }
        if parts.len() == 1 {
            let base = parts[0];
            if let (Some(bex), None) = (self.exact.get(base), area) {
                return Some(self.out(&call, bex, format!("={base}")));
            }
            // W1AW/4: the call as if issued in call area 4.
            let rewritten = area.and_then(|ar| {
                AREA.captures(base)
                    .map(|m| format!("{}{}{}", &m[1], ar, &m[3]))
            });
            return self.by_prefix(&call, rewritten.as_deref().unwrap_or(base));
        }
        // VP2E/W1AW or W1AW/VP2E: the operating prefix is the part that is a listed prefix as a whole, or ends in a
        // digit (KH6, VE3); otherwise the shorter part, and on a tie the first one.
        let (a, b) = (parts[0], parts[1]);
        let is_pfx = |s: &str| self.prefixes.contains_key(s) || ENDS_DIGIT.is_match(s);
        let pfx = if is_pfx(a) != is_pfx(b) {
            if is_pfx(a) { a } else { b }
        } else if b.len() < a.len() {
            b
        } else {
            a
        };
        self.by_prefix(&call, pfx)
    }

    fn by_prefix(&self, call: &str, s: &str) -> Option<Resolved> {
        for i in (1..=s.len()).rev() {
            let Some(head) = s.get(..i) else { continue };
            if let Some(hit) = self.prefixes.get(head) {
                // KG4 + two letters is Guantanamo Bay; KG4 with a one- or three-letter suffix is an ordinary US call.
                if head == "KG4" && self.entities[hit.e].dxcc == 105.0 && KG4.is_match(s) {
                    continue;
                }
                return Some(self.out(call, hit, head.to_string()));
            }
        }
        None
    }

    fn out(&self, call: &str, a: &Alias, matched: String) -> Resolved {
        let e = &self.entities[a.e];
        Resolved {
            call: call.to_string(),
            dxcc: e.dxcc,
            entity: if e.wae {
                self.names.get(&key(e.dxcc)).cloned().unwrap_or_default()
            } else {
                e.name.clone()
            },
            area: e.wae.then(|| e.name.clone()),
            prefix: e.prefix.clone(),
            cqz: a.cqz.unwrap_or(e.cqz),
            ituz: a.ituz.unwrap_or(e.ituz),
            cont: a.cont.clone().unwrap_or_else(|| e.cont.clone()),
            lat: a.lat.unwrap_or(e.lat),
            lon: a.lon.unwrap_or(e.lon),
            tz: a.tz.unwrap_or(e.tz),
            matched,
        }
    }

    /// The first non-WAE name per DXCC number, in file order (what the awards use for entities it only has a number for).
    pub fn entity_names(&self) -> Vec<(f64, String)> {
        let mut seen = HashSet::new();
        self.entities
            .iter()
            .filter(|e| !e.wae && seen.insert(key(e.dxcc)))
            .map(|e| (e.dxcc, e.name.clone()))
            .collect()
    }
}

/// CQ zone of a US state (two-letter code), or None. cty.csv gives the whole USA one CQ zone (5); the real zone follows
/// the state.
pub fn us_cq_zone(state: &str) -> Option<u32> {
    const GROUPS: [(u32, &str); 5] = [
        (3, "WA OR CA NV ID UT AZ"),
        (
            4,
            "MT WY CO NM ND SD NE KS OK TX MN IA MO AR LA WI IL MI IN OH KY TN MS AL",
        ),
        (5, "ME NH VT MA RI CT NY NJ PA DE MD DC VA WV NC SC GA FL"),
        (1, "AK"),
        (31, "HI"),
    ];
    let s = jsutil::trim(state).to_uppercase();
    GROUPS
        .iter()
        .find(|(_, list)| list.split(' ').any(|x| x == s))
        .map(|(z, _)| *z)
}

/// "UNITED STATES OF AMERICA" to "United States of America"; mixed case (cty names) is kept.
pub fn title_case(s: &str) -> String {
    if s != s.to_uppercase() {
        return s.to_string();
    }
    // lower-case, then capitalise a letter after a word boundary, then put Of/And/The back (except at the start)
    let lower = s.to_lowercase();
    let mut out = String::new();
    let mut prev_word = false;
    for ch in lower.chars() {
        let is_word = ch.is_ascii_alphanumeric() || ch == '_';
        if is_word && !prev_word && ch.is_ascii_lowercase() {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
        prev_word = is_word;
    }
    static SMALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(Of|And|The)\b").unwrap());
    let mut res = String::new();
    let mut last = 0;
    for m in SMALL.find_iter(&out) {
        res.push_str(&out[last..m.start()]);
        if m.start() == 0 {
            res.push_str(m.as_str());
        } else {
            res.push_str(&m.as_str().to_lowercase());
        }
        last = m.end();
    }
    res.push_str(&out[last..]);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_like_the_typescript_resolver() {
        let c = Cty::fallback();
        assert!(c.size() > 300);
        let w = c.resolve("W1AW").unwrap();
        assert_eq!(
            (w.dxcc, w.entity.as_str(), w.matched.as_str()),
            (291.0, "United States", "W")
        );
        assert!(c.resolve("K1ABC/MM").is_none());
        assert!(c.resolve("123").is_none());
        assert!(c.resolve("").is_none());
        assert_eq!(c.resolve("VE3XYZ").unwrap().cqz, 4.0);
        assert_eq!(c.resolve("W1AW/4").unwrap().dxcc, 291.0);
        assert_eq!(us_cq_zone(" co "), Some(4));
        assert_eq!(us_cq_zone("XX"), None);
        assert_eq!(
            title_case("UNITED STATES OF AMERICA"),
            "United States of America"
        );
        assert_eq!(title_case("Fed. Rep. of Germany"), "Fed. Rep. of Germany");
    }
}
