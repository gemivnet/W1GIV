//! GET /api/lookup/:call (`src/features/lookup.ts`): who holds a call, merged from QRZ XML, the local FCC license build,
//! callook.info and the country file, each field labelled with its source.
//!
//! callook is asked here when its answer in `lookup_cache` (30 days, "not found" 3 days) is missing or old. QRZ is asked here
//! only when this server owns the unit `lookup` (see `providers.rs`); otherwise a request that needs QRZ goes to the
//! TypeScript server before anything is asked, as does anything the build or the cache holds that this port does not
//! read the same way, and (without the unit) a callook body only V8 can word.

use crate::db::has_table;
use crate::providers;
use crate::respond::Reply;
use crate::routes::Req;
use crate::state::AppState;
use regex::Regex;
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use w1giv_core::jsutil::{self, Num};

type Obj = Map<String, Value>;

const DAY_MS: i64 = 86_400_000;
const TTL_FOUND: i64 = 30 * DAY_MS;
const TTL_MISSING: i64 = 3 * DAY_MS;
const PRIORITY: [&str; 4] = ["qrz", "fcc", "callook", "cty"];

/// DXCC entities whose amateur licenses the FCC issues: USA, Alaska, Hawaii, Puerto Rico and the other territories.
const FCC_DXCC: [i64; 18] = [
    291, 6, 110, 202, 285, 9, 103, 166, 105, 43, 182, 515, 20, 123, 138, 174, 197, 297,
];

fn class_name(c: &str) -> Option<&'static str> {
    Some(match c {
        "T" => "Technician",
        "G" => "General",
        "E" => "Amateur Extra",
        "A" => "Advanced",
        "N" => "Novice",
        "P" => "Technician Plus",
        _ => return None,
    })
}

fn status_name(c: &str) -> Option<&'static str> {
    Some(match c {
        "A" => "Active",
        "C" => "Cancelled",
        "E" => "Expired",
        "T" => "Terminated",
        _ => return None,
    })
}

fn num_json(x: f64) -> Value {
    serde_json::to_value(Num(x)).unwrap_or(Value::Null)
}

/// FNV-1a 32-bit, the shard hash of the license build.
pub fn fnv(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for u in s.encode_utf16() {
        h ^= u as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

/// "PAUL F MACDONALD" to "Paul F Macdonald"; mixed case as typed is kept.
pub fn title_case(s: &str) -> String {
    static START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s\-'.(/])([a-z])").unwrap());
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)(Ii|Iii|Iv|Arrl|Arc|Hq|Ares|Races|Usa)(?-u:\b)").unwrap()
    });
    static DOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+\.$").unwrap());
    if s != s.to_uppercase() {
        return jsutil::trim(s).to_string();
    }
    let a = START
        .replace_all(&s.to_lowercase(), |c: &regex::Captures| {
            format!("{}{}", &c[1], c[2].to_uppercase())
        })
        .into_owned();
    let b = WORDS
        .replace_all(&a, |c: &regex::Captures| c[1].to_uppercase())
        .into_owned();
    jsutil::trim(&DOT.replace(&b, "")).to_string()
}

/// The licensed call inside a portable one: the part that looks like a full call (prefix, digit, letters).
pub fn home_call(call: &str) -> String {
    static SKIP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(P|M|MM|AM|QRP|QRPP|A|B|LH|AE|AG|KT|J|\d)$").unwrap());
    let parts: Vec<&str> = call
        .split('/')
        .filter(|p| !p.is_empty() && !SKIP.is_match(p))
        .collect();
    match parts.len() {
        0 => call.to_string(),
        1 => parts[0].to_string(),
        _ => {
            // VP2E/W1AW: the longer part; on a tie the one with more letters after its digit (W1AW over VP2E)
            let tail = |p: &str| {
                let n = p.trim_end_matches(|c: char| c.is_ascii_uppercase()).len();
                if n > 0 && p.as_bytes()[n - 1].is_ascii_digit() {
                    p.len() - n
                } else {
                    0
                }
            };
            let mut v = parts;
            v.sort_by(|a, b| b.len().cmp(&a.len()).then(tail(b).cmp(&tail(a))));
            v[0].to_string()
        }
    }
}

// ── what a provider says ────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Hit {
    fields: Obj,
    notes: Obj,
    raw: Option<Obj>,
}

fn hit_from_json(v: &Value) -> Option<Hit> {
    Some(Hit {
        fields: v.get("fields")?.as_object()?.clone(),
        notes: v
            .get("notes")
            .and_then(|n| n.as_object())
            .cloned()
            .unwrap_or_default(),
        raw: v.get("raw").and_then(|n| n.as_object()).cloned(),
    })
}

fn rs<'a>(o: &'a Obj, k: &str) -> Option<&'a str> {
    o.get(k).and_then(|v| v.as_str())
}

// QRZ's record, as the cache keeps it

fn qrz_flag(s: Option<&str>) -> Option<bool> {
    match jsutil::trim(s.unwrap_or("")).to_uppercase().as_str() {
        "1" | "Y" => Some(true),
        "0" | "N" => Some(false),
        _ => None,
    }
}

/// QRZ's qslmgr is free text: a manager's call ("K9ABC", "QSL VIA EA5XX"), or a request in words. Only a callsign is a manager.
fn parse_qslmgr(text: Option<&str>, own: Option<&str>) -> (Option<String>, Option<String>) {
    static NONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(none|no|n/?a|-+|\.)$").unwrap());
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)((?:[A-Z0-9]{1,3}/)?(?:[A-Z]{1,2}[0-9]{1,2}|[0-9][A-Z][0-9]?)[A-Z]{1,4}(?:/[A-Z0-9]{1,3})?)(?-u:\b)").unwrap()
    });
    static VIA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?-u:\b)VIA\s+([A-Z0-9/]+)").unwrap());
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)(QSL|VIA|MGR|MANAGER|PSE|PLS|PLEASE)(?-u:\b)").unwrap()
    });
    static PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s.,:;-]+").unwrap());
    let v = jsutil::trim(text.unwrap_or(""));
    if v.is_empty() || NONE.is_match(v) {
        return (None, None);
    }
    let up = v.to_uppercase();
    let own = own.unwrap_or("").to_uppercase();
    let calls: Vec<String> = CALL
        .captures_iter(&up)
        .map(|m| m[1].to_string())
        .filter(|c| c.bytes().any(|b| b.is_ascii_digit()) && *c != own)
        .collect();
    let after_via = VIA.captures(&up).map(|m| m[1].to_string());
    let pick = calls
        .iter()
        .find(|c| Some(*c) == after_via.as_ref())
        .or_else(|| calls.first())
        .cloned();
    let rest = match &pick {
        Some(p) => {
            let a = up.replacen(p.as_str(), "", 1);
            let b = WORDS.replace_all(&a, "");
            PUNCT.replace_all(&b, "").into_owned()
        }
        None => up.clone(),
    };
    match pick {
        Some(p) if rest.encode_utf16().count() <= 6 => (Some(p), None),
        Some(p) => (Some(p), Some(v.to_string())),
        None => (None, Some(v.to_string())),
    }
}

/// A QRZ Callsign record to fields.
fn qrz_fields(c: &Obj) -> Hit {
    let g = |k: &str| rs(c, k).filter(|v| !v.is_empty());
    let num = |s: Option<&str>| {
        s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .map(|s| num_json(jsutil::number(s)))
    };
    let flt = |s: Option<&str>| {
        s.filter(|s| !jsutil::trim(s).is_empty())
            .map(jsutil::number)
            .filter(|n| n.is_finite())
            .map(num_json)
    };
    let url = |s: Option<&str>| {
        s.map(jsutil::trim)
            .filter(|t| {
                let l = t.to_lowercase();
                l.starts_with("http://") || l.starts_with("https://")
            })
            .map(String::from)
    };
    let trimmed = |k: &str| {
        g(k).map(jsutil::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
    };
    let aliases: Vec<String> = rs(c, "aliases")
        .unwrap_or("")
        .split(|ch: char| ch == ',' || ch.is_whitespace())
        .map(|a| jsutil::trim(a).to_uppercase())
        .filter(|a| !a.is_empty())
        .collect();
    let name = match g("name_fmt") {
        Some(n) => n.to_string(),
        None => [g("nickname").or(g("fname")), g("name")]
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>()
            .join(" "),
    };
    let (mgr, note) = parse_qslmgr(rs(c, "qslmgr"), rs(c, "call"));
    let mut f = Obj::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            f.insert(k.into(), v);
        }
    };
    let s = |v: Option<&str>| v.map(|x| Value::String(x.to_string()));
    let date = |k: &str| g(k).filter(|v| *v != "0000-00-00");
    put(
        "name",
        (!name.is_empty()).then(|| Value::String(title_case(&name))),
    );
    put("street", s(g("addr1")));
    put("qslVia", mgr.map(Value::String));
    put("qslNote", note.map(Value::String));
    put("city", s(g("addr2")));
    put("state", s(g("state")));
    put("zip", s(g("zip")));
    put("county", s(g("county")));
    put("country", s(g("country").or(g("land"))));
    put("grid", s(g("grid")));
    put("lat", flt(rs(c, "lat")));
    put("lon", flt(rs(c, "lon")));
    put(
        "licenseClass",
        g("class").map(|k| Value::String(class_name(k).unwrap_or(k).to_string())),
    );
    put("granted", s(date("efdate")));
    put("expires", s(date("expdate")));
    put("previousCall", s(g("p_call")));
    put("dxcc", num(rs(c, "dxcc")));
    put("cqz", num(rs(c, "cqzone")));
    put("ituz", num(rs(c, "ituzone")));
    put("qslLotw", qrz_flag(rs(c, "lotw")).map(Value::Bool));
    put("qslEqsl", qrz_flag(rs(c, "eqsl")).map(Value::Bool));
    put("qslPaper", qrz_flag(rs(c, "mqsl")).map(Value::Bool));
    put("attn", trimmed("attn").map(Value::String));
    put("email", trimmed("email").map(Value::String));
    put("web", url(rs(c, "url")).map(Value::String));
    put("photo", url(rs(c, "image")).map(Value::String));
    put("aliases", (!aliases.is_empty()).then(|| json!(aliases)));
    put("iota", trimmed("iota").map(Value::String));
    put("timeZone", trimmed("TimeZone").map(Value::String));
    put("utcOffset", flt(rs(c, "GMTOffset")));
    let mut notes = Obj::new();
    if let (Some(_), Some(geo)) = (f.get("grid"), g("geoloc"))
        && geo != "user"
    {
        notes.insert("grid".into(), format!("QRZ location from {geo}").into());
    }
    Hit {
        fields: f,
        notes,
        raw: Some(c.clone()),
    }
}

// ── the local FCC license build ─────────────────────────────────────────────────────────────────────────────────

/// A license build on disk: `manifest.json` names the build; `<build>/<index>/<fnv(key) % n>.json.gz` holds one JSON object
/// per shard. A shard is up to 6 MB of text and many times that as values, so only the entry asked for is made into
/// values; the entries are kept (64 at most, the oldest used goes first) until the manifest changes.
#[derive(Default)]
pub struct Licenses {
    dir: PathBuf,
    stamp: Option<std::time::SystemTime>,
    build: String,
    ids_n: u64,
    places_n: u64,
    kept: Vec<(PathBuf, String, Arc<Value>)>,
}

/// The value of `key` in the JSON object `text` (null when it has none), the rest read over but not kept. None: not JSON.
fn pick(text: &str, key: &str) -> Option<Value> {
    struct Pick<'a>(&'a str);
    impl<'de> serde::de::Visitor<'de> for Pick<'_> {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Value, A::Error> {
            let mut found = Value::Null;
            while let Some(k) = m.next_key::<std::borrow::Cow<'de, str>>()? {
                if k == self.0 {
                    found = m.next_value()?;
                } else {
                    m.next_value::<serde::de::IgnoredAny>()?;
                }
            }
            Ok(found)
        }
    }
    let mut de = serde_json::Deserializer::from_str(text);
    match serde::Deserializer::deserialize_map(&mut de, Pick(key))
        .and_then(|v| de.end().map(|()| v))
    {
        Ok(v) => Some(v),
        // JSON, but no object: it holds no key
        Err(_) => serde_json::from_str::<Value>(text)
            .ok()
            .map(|_| Value::Null),
    }
}

/// What the build says, or why it cannot be read here.
#[allow(clippy::large_enum_variant)]
enum Found {
    Hit(Option<Hit>),
    /// There is no manifest: no license data is installed here.
    Absent,
    /// "no license build in <dir>": a manifest that is there and cannot be used. The same words as the TypeScript
    /// server's for both.
    Missing,
    /// Anything else that went wrong: the TypeScript server words it.
    Unreadable,
}

impl Licenses {
    fn manifest(&mut self, dir: &Path) -> bool {
        let file = dir.join("manifest.json");
        let Ok(m) = std::fs::metadata(&file).and_then(|m| m.modified()) else {
            self.stamp = None;
            return false;
        };
        if self.dir != dir || self.stamp != Some(m) {
            let parsed = std::fs::read_to_string(&file)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| {
                    let n = |k: &str| {
                        v["shards"][k]["n"]
                            .as_f64()
                            .filter(|n| *n >= 1.0)
                            .map(|n| n as u64)
                    };
                    let b = v["build"].as_str().filter(|b| !b.is_empty())?.to_string();
                    Some((b, n("ids")?, n("places")?))
                });
            let Some((build, ids_n, places_n)) = parsed else {
                self.stamp = None;
                return false;
            };
            self.dir = dir.to_path_buf();
            self.stamp = Some(m);
            self.build = build;
            self.ids_n = ids_n;
            self.places_n = places_n;
            self.kept.clear();
        }
        true
    }

    /// What the shard of `index` that `key` belongs to holds for it, null when nothing. None: it cannot be read.
    fn entry(&mut self, index: &str, key: &str) -> Option<Arc<Value>> {
        let n = if index == "ids" {
            self.ids_n
        } else {
            self.places_n
        };
        let file = self
            .dir
            .join(&self.build)
            .join(index)
            .join(format!("{}.json.gz", fnv(key) as u64 % n));
        if let Some(i) = self
            .kept
            .iter()
            .position(|(f, k, _)| *f == file && k == key)
        {
            let e = self.kept.remove(i);
            self.kept.push(e);
            return Some(self.kept.last()?.2.clone());
        }
        let raw = std::fs::read(&file).ok()?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(&raw[..])
            .read_to_string(&mut text)
            .ok()?;
        let v = Arc::new(pick(&text, key)?);
        self.kept.push((file, key.to_string(), v.clone()));
        if self.kept.len() > 64 {
            self.kept.remove(0);
        }
        Some(v)
    }

    fn lookup(&mut self, dir: &Path, call: &str) -> Found {
        if !self.manifest(dir) {
            return match std::fs::metadata(dir.join("manifest.json")) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Absent,
                _ => Found::Missing,
            };
        }
        match self.find(call) {
            Some(h) => Found::Hit(h),
            None => Found::Unreadable,
        }
    }

    fn find(&mut self, call: &str) -> Option<Option<Hit>> {
        let ids = self.entry("ids", call)?;
        let rows = match &*ids {
            Value::Null => vec![],
            v => v.as_array()?.clone(),
        };
        // (the place, the person in it, the record)
        let mut found: Vec<(Value, Value, Value)> = vec![];
        for r in &rows {
            let r = r.as_array()?;
            let (t, key, slug, src) = (r.first(), r.get(1), r.get(2), r.get(3));
            let Some(Value::String(key)) = key else {
                continue;
            };
            if t.and_then(|v| v.as_str()) != Some("call")
                || src.and_then(|v| v.as_str()) != Some("am")
            {
                continue;
            }
            let place = self.entry("places", key)?;
            if !place.is_object() {
                continue;
            }
            let Some(people) = place.get("people").and_then(|p| p.as_array()) else {
                continue;
            };
            let Some(person) = people.iter().find(|p| p.get("p") == slug) else {
                continue;
            };
            let recs = match person.get("r") {
                None | Some(Value::Null) => continue,
                Some(v) => v.as_array()?,
            };
            for rec in recs {
                if rec.get("s").and_then(|v| v.as_str()) == Some("am")
                    && rec
                        .get("d")
                        .and_then(|d| d.get("call"))
                        .and_then(|v| v.as_str())
                        == Some(call)
                {
                    found.push(((*place).clone(), person.clone(), rec.clone()));
                }
            }
        }
        if found.is_empty() {
            return Some(None);
        }
        // The current record first, then an active one, then the latest grant.
        let score = |rec: &Value| {
            (if rec.get("cur").is_some_and(truthy) {
                4
            } else {
                0
            }) + (if rec["d"]["st"].as_str() == Some("A") {
                2
            } else {
                0
            }) + (if rec.get("latest").is_some_and(truthy) {
                1
            } else {
                0
            })
        };
        let grant = |rec: &Value| match &rec["d"]["g"] {
            Value::Null => String::new(),
            other => js_text(other),
        };
        found.sort_by(|a, b| {
            score(&b.2)
                .cmp(&score(&a.2))
                .then(jsutil::locale_compare(&grant(&b.2), &grant(&a.2)))
        });
        let (place, person, rec) = &found[0];
        let n = person.get("n").cloned().unwrap_or(json!({}));
        let sv = |v: &Value, k: &str| match v.get(k) {
            Some(x) if truthy(x) => js_text(x),
            _ => String::new(),
        };
        let name = if truthy_opt(n.get("d")) {
            sv(&n, "d")
        } else if n.get("k").and_then(|v| v.as_str()) == Some("o") {
            sv(&n, "org")
        } else {
            ["first", "middle", "last", "sfx"]
                .iter()
                .map(|k| sv(&n, k))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let d = rec.get("d").cloned().unwrap_or(json!({}));
        let a = place.get("a").cloned().unwrap_or(json!({}));
        let withheld = rec.get("withheld").is_some_and(truthy);
        let mut f = Obj::new();
        let mut put = |k: &str, v: Option<String>| {
            if let Some(v) = v {
                f.insert(k.into(), Value::String(v));
            }
        };
        let some = |v: String| (!v.is_empty()).then_some(v);
        put("name", some(name).map(|n| title_case(&n)));
        put(
            "street",
            if withheld {
                None
            } else {
                some(sv(&a, "st")).map(|s| title_case(&s))
            },
        );
        put(
            "city",
            if withheld {
                None
            } else {
                some(sv(&a, "c")).map(|s| title_case(&s))
            },
        );
        put("state", some(sv(&a, "s")));
        put("zip", if withheld { None } else { some(sv(&a, "z")) });
        put(
            "licenseClass",
            some(sv(&d, "cls")).map(|c| class_name(&c).map(String::from).unwrap_or(c)),
        );
        put(
            "licenseStatus",
            some(sv(&d, "st")).map(|c| status_name(&c).map(String::from).unwrap_or(c)),
        );
        put("granted", some(sv(&d, "g")));
        put("expires", some(sv(&d, "e")));
        put("previousCall", some(sv(&d, "pc")));
        Some(Some(Hit {
            fields: f,
            ..Hit::default()
        }))
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn truthy_opt(v: Option<&Value>) -> bool {
    v.is_some_and(truthy)
}

/// `String(v)` of a JSON value.
pub fn js_text(v: &Value) -> String {
    w1giv_core::log::js_string(v)
}

// ── merging ─────────────────────────────────────────────────────────────────────────────────────────────────────

fn source(src: &str, status: &str, cached_at: Option<&str>, detail: Option<String>) -> Value {
    let mut m = Obj::new();
    m.insert("source".into(), src.into());
    m.insert("status".into(), status.into());
    if let Some(c) = cached_at {
        m.insert("cachedAt".into(), c.into());
    }
    if let Some(d) = detail {
        m.insert("detail".into(), d.into());
    }
    Value::Object(m)
}

/// The envelope address from the first provider (by priority) that has a street, never a mix of two.
fn mailing_address(hits: &HashMap<&'static str, Hit>) -> Option<Value> {
    static US: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(united states|usa)$").unwrap());
    for src in PRIORITY {
        let Some(f) = hits.get(src).map(|h| &h.fields) else {
            continue;
        };
        if !f.get("street").is_some_and(truthy) {
            continue;
        }
        let country = f
            .get("country")
            .or_else(|| hits.get("cty").and_then(|h| h.fields.get("country")))
            .map(js_text);
        let st = |k: &str| f.get(k).filter(|v| truthy(v)).map(js_text);
        let line3 = [st("state"), st("zip")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        let city = [st("city"), (!line3.is_empty()).then_some(line3)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        let country_line = country
            .filter(|c| !c.is_empty() && !US.is_match(c))
            .unwrap_or_default();
        let lines: Vec<String> = [
            st("attn"),
            st("name"),
            st("street"),
            Some(city),
            Some(country_line),
        ]
        .into_iter()
        .flatten()
        .filter(|l| !jsutil::trim(l).is_empty())
        .collect();
        return Some(json!({ "lines": lines, "from": src }));
    }
    None
}

/// Fold provider answers into one result: for each field the first provider in PRIORITY that has it.
fn merge(call: &str, hits: &HashMap<&'static str, Hit>, sources: Vec<Value>, home: &str) -> Value {
    let mut out = Obj::new();
    let mut from = Obj::new();
    let mut notes = Obj::new();
    let mut fields = Obj::new();
    let mut found = false;
    for src in PRIORITY {
        let Some(h) = hits.get(src) else { continue };
        if src != "cty" {
            found = true;
        }
        for (k, v) in &h.fields {
            if matches!(v, Value::String(s) if s.is_empty()) || from.contains_key(k) {
                continue;
            }
            fields.insert(k.clone(), v.clone());
            from.insert(k.clone(), src.into());
            if let Some(n) = h.notes.get(k).filter(|n| truthy(n)) {
                notes.insert(k.clone(), n.clone());
            }
        }
    }
    // Coordinates belong with the grid they came with.
    if from.get("lat").is_some_and(truthy)
        && from.get("grid").is_some_and(truthy)
        && from.get("lat") != from.get("grid")
    {
        fields.shift_remove("lat");
        fields.shift_remove("lon");
        from.shift_remove("lat");
        from.shift_remove("lon");
    }
    let mut q = Obj::new();
    for (k, f) in [
        ("lotw", "qslLotw"),
        ("eqsl", "qslEqsl"),
        ("paper", "qslPaper"),
        ("manager", "qslVia"),
        ("note", "qslNote"),
        ("attn", "attn"),
    ] {
        if let Some(v) = fields.get(f) {
            q.insert(k.into(), v.clone());
        }
    }
    out.insert("call".into(), call.into());
    if !home.is_empty() && home != call {
        out.insert("homeCall".into(), home.into());
    }
    out.insert("found".into(), found.into());
    out.insert("from".into(), Value::Object(from));
    out.insert("notes".into(), Value::Object(notes));
    out.insert("sources".into(), Value::Array(sources));
    out.insert(
        "qrzUrl".into(),
        format!(
            "https://www.qrz.com/db/{}",
            encode_component(if home.is_empty() { call } else { home })
        )
        .into(),
    );
    out.insert("qsl".into(), Value::Object(q));
    for (k, v) in fields {
        out.insert(k, v);
    }
    if let Some(a) = mailing_address(hits) {
        out.insert("address".into(), a);
    }
    Value::Object(out)
}

/// `encodeURIComponent`.
fn encode_component(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o += &format!("%{b:02X}");
        }
    }
    o
}

// ── the request ─────────────────────────────────────────────────────────────────────────────────────────────────

static LICENSES: LazyLock<Mutex<Licenses>> = LazyLock::new(|| Mutex::new(Licenses::default()));

/// The license class the FCC build in `dir` gives `call`. None: no data is installed there, or the call is not in it
/// (or has no class). Err: the data is there and cannot be read, which is not the same as not having it.
pub(crate) fn fcc_license_class(dir: &str, call: &str) -> Result<Option<String>, ()> {
    let mut l = LICENSES.lock().unwrap_or_else(|e| e.into_inner());
    match l.lookup(Path::new(dir), &call.to_uppercase()) {
        Found::Hit(Some(h)) => Ok(h
            .fields
            .get("licenseClass")
            .and_then(Value::as_str)
            .map(String::from)),
        Found::Hit(None) | Found::Absent => Ok(None),
        Found::Missing | Found::Unreadable => Err(()),
    }
}

/// What the local FCC build in `dir` says of `call` (the fields a lookup would take from it), with no network.
pub(crate) fn fcc_fields(dir: &str, call: &str) -> Option<Map<String, Value>> {
    let mut l = LICENSES.lock().unwrap_or_else(|e| e.into_inner());
    match l.lookup(Path::new(dir), &call.to_uppercase()) {
        Found::Hit(Some(h)) => Some(h.fields),
        _ => None,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What the cache settles for a call and provider, or what has to be asked.
enum Plan {
    /// Settled: the hit and its status.
    Known(Option<Hit>, Value),
    /// The provider is asked; the row that serves if it cannot be reached: when it was made, and its hit.
    Ask(Option<(String, Hit)>),
}

/// The row of `lookup_cache` as `cached()` reads it; None when it cannot be read here (the TypeScript server says why).
fn plan(
    c: &rusqlite::Connection,
    call: &str,
    src: &'static str,
    refresh: bool,
    revive: fn(&Hit) -> Option<Hit>,
) -> Option<Plan> {
    let row: Option<(String, i64, Option<String>)> = c
        .query_row(
            "SELECT at, found, data FROM lookup_cache WHERE call = ? AND source = ?",
            [call, src],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .ok()?;
    let Some((at, found, data)) = row else {
        return Some(Plan::Ask(None));
    };
    let parsed = if found != 0 {
        Some(
            serde_json::from_str::<Value>(data.as_deref()?)
                .ok()
                .and_then(|v| hit_from_json(&v))?,
        )
    } else {
        None
    };
    let ttl = if found != 0 { TTL_FOUND } else { TTL_MISSING };
    if !refresh && now_ms() - w1giv_core::adif::iso_ms(&at)? < ttl {
        let hit = parsed.as_ref().and_then(revive);
        if found == 0 || hit.is_some() {
            let status = if found != 0 { "found" } else { "not found" };
            return Some(Plan::Known(hit, source(src, status, Some(&at), None)));
        }
    }
    // a stale answer beats none when the provider is down
    let old = parsed.map(|h| (at, revive(&h).unwrap_or(h)));
    Some(Plan::Ask(old))
}

fn revive_qrz(h: &Hit) -> Option<Hit> {
    h.raw.as_ref().map(qrz_fields)
}

fn revive_same(h: &Hit) -> Option<Hit> {
    Some(h.clone())
}

/// callook.info JSON to fields (`parseCallook`): None for INVALID. `Err(Some)` is the TypeScript server's error,
/// `Err(None)` a shape this port does not read the way it does.
fn parse_callook(j: &Value) -> Result<Option<Hit>, Option<String>> {
    static LINE2: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([^\n\r\x{2028}\x{2029}]*?),[\s\x{feff}]*([A-Z]{2})[\s\x{feff}]+([0-9]{5})")
            .unwrap()
    });
    static DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([0-9]{2})/([0-9]{2})/([0-9]{4})$").unwrap());
    match j.get("status") {
        Some(Value::String(s)) if s == "INVALID" => return Ok(None),
        Some(Value::String(s)) if s == "VALID" => {}
        None | Some(Value::Null) => return Err(Some("callook status missing".into())),
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => {
            return Err(Some(format!("callook status {}", js_text(v))));
        }
        Some(_) => return Err(None),
    }
    // a member as text: absent and null are None, anything else that is not text is the TypeScript server's to read
    let text = |part: &str, k: &str| -> Result<Option<String>, Option<String>> {
        let o = if part.is_empty() {
            Some(j)
        } else {
            j.get(part)
        };
        match o.and_then(|o| o.get(k)) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok((!s.is_empty()).then(|| s.clone())),
            Some(_) => Err(None),
        }
    };
    let line2 = text("address", "line2")?.unwrap_or_default();
    let m = LINE2.captures(&line2);
    let date = |s: Option<String>| {
        s.and_then(|s| {
            DATE.captures(&s)
                .map(|x| format!("{}-{}-{}", &x[3], &x[1], &x[2]))
        })
    };
    let class = text("current", "operClass")?.map(|c| title_case(&c));
    let coord = |k: &str| -> Result<Option<Value>, Option<String>> {
        Ok(text("location", k)?
            .map(|s| jsutil::number(&s))
            .filter(|n| n.is_finite())
            .map(num_json))
    };
    let mut f = Obj::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            f.insert(k.into(), v);
        }
    };
    let s = |v: Option<String>| v.map(Value::String);
    put("name", s(text("", "name")?.map(|n| title_case(&n))));
    put(
        "street",
        s(text("address", "line1")?.map(|n| title_case(&n))),
    );
    put("city", s(m.as_ref().map(|m| title_case(&m[1]))));
    put("state", s(m.as_ref().map(|m| m[2].to_string())));
    put("zip", s(m.as_ref().map(|m| m[3].to_string())));
    let grid = text("location", "gridsquare")?;
    let has_grid = grid.is_some();
    put("grid", s(grid));
    put("lat", coord("latitude")?);
    put("lon", coord("longitude")?);
    put(
        "licenseClass",
        s(class.filter(|c| !c.is_empty()).map(|c| {
            if c == "Extra" {
                "Amateur Extra".into()
            } else {
                c
            }
        })),
    );
    put("licenseStatus", Some("Active".into()));
    put("granted", s(date(text("otherInfo", "grantDate")?)));
    put("expires", s(date(text("otherInfo", "expiryDate")?)));
    put("previousCall", s(text("previous", "callsign")?));
    let mut notes = Obj::new();
    if has_grid {
        notes.insert("grid".into(), "from geocoded address".into());
    }
    Ok(Some(Hit {
        fields: f,
        notes,
        raw: None,
    }))
}

/// A hit as `JSON.stringify` writes it: fields, the provider's record (QRZ), notes when there are any.
fn hit_json(h: &Hit) -> Value {
    let mut m = Obj::new();
    m.insert("fields".into(), Value::Object(h.fields.clone()));
    if let Some(r) = &h.raw {
        m.insert("raw".into(), Value::Object(r.clone()));
    }
    if !h.notes.is_empty() {
        m.insert("notes".into(), Value::Object(h.notes.clone()));
    }
    Value::Object(m)
}

/// What a provider said when asked: its hit, or the error in the TypeScript server's words.
type Answer = Result<Option<Hit>, String>;

async fn ask_qrz(app: &AppState, call: &str) -> Answer {
    let Some((user, pass)) = providers::qrz_account(app) else {
        return Err("QRZ_USERNAME and QRZ_PASSWORD not set".into());
    };
    let client = providers::qrz_client(app, user, pass);
    Ok(client.lookup(app, call).await?.map(|c| qrz_fields(&c)))
}

/// `Err(())`: only the TypeScript server can word what went wrong.
async fn ask_callook(app: &AppState, call: &str) -> Result<Answer, ()> {
    Ok(
        match providers::callook(app, &encode_component(call)).await {
            Ok(j) => match parse_callook(&j) {
                Ok(h) => Ok(h),
                Err(words) => Err(words.ok_or(())?),
            },
            Err(words) => Err(words.ok_or(())?),
        },
    )
}

/// `POST /api/internal/qrz-lookup?call=`: what the TypeScript server's `lookupCall` gets from QRZ while this server
/// holds the session: `{ "hit": {...} | null }` or `{ "error": "..." }`.
pub async fn internal_qrz(app: &AppState, call: &str) -> Value {
    match ask_qrz(app, call).await {
        Ok(h) => json!({ "hit": h.as_ref().map(hit_json) }),
        Err(e) => json!({ "error": e }),
    }
}

/// Everything about a lookup that is settled before any provider is asked.
struct Prepared {
    call: String,
    home: String,
    resolved: Option<w1giv_core::dxcc::Resolved>,
    fcc: Option<Hit>,
    fcc_status: Value,
    qrz: Plan,
    callook: Plan,
}

fn prepare(app: &AppState, input: &str, refresh: bool) -> Option<Prepared> {
    let call = jsutil::trim(&input.to_uppercase()).to_string();
    let home = home_call(&call);
    let c = app.db.ready()?;
    if !has_table(&c, "lookup_cache") {
        return None;
    }
    let cty = app.cty(&c);
    let demo = app
        .settings
        .var("W1GIV_FAKE_NOW")
        .is_some_and(|v| !v.is_empty());
    let dir = if demo {
        String::new()
    } else {
        jsutil::trim(app.settings.var("W1GIV_LICENSES_DIR").unwrap_or("")).to_string()
    };
    let use_callook =
        !demo && jsutil::trim(app.settings.var("W1GIV_CALLOOK").unwrap_or("")) != "off";
    let resolved = cty.resolve(&call);
    let home_entity = if home == call {
        resolved.clone()
    } else {
        cty.resolve(&home)
    };
    let us_call = match &home_entity {
        Some(h) => FCC_DXCC.contains(&(h.dxcc as i64)),
        None => matches!(home.chars().next(), Some('A' | 'K' | 'N' | 'W')),
    };

    let skipped =
        |src, why: &str| Plan::Known(None, source(src, "skipped", None, Some(why.into())));
    let qrz = if !demo && providers::qrz_account(app).is_some() {
        plan(&c, &home, "qrz", refresh, revive_qrz)?
    } else {
        skipped("qrz", "QRZ_USERNAME and QRZ_PASSWORD not set")
    };
    // the local license build
    let mut fcc = None;
    let fcc_status = if dir.is_empty() {
        source(
            "fcc",
            "skipped",
            None,
            Some("W1GIV_LICENSES_DIR not set".into()),
        )
    } else if !us_call {
        source(
            "fcc",
            "skipped",
            None,
            Some("not an FCC-issued call".into()),
        )
    } else {
        match LICENSES.lock().unwrap().lookup(Path::new(&dir), &home) {
            Found::Hit(h) => {
                let status = if h.is_some() { "found" } else { "not found" };
                fcc = h;
                source("fcc", status, None, None)
            }
            Found::Absent | Found::Missing => source(
                "fcc",
                "error",
                None,
                Some(format!("no license build in {dir}")),
            ),
            Found::Unreadable => return None,
        }
    };
    let callook = if fcc.is_some() {
        skipped("callook", "local license data had the call")
    } else if !us_call {
        skipped("callook", "not an FCC-issued call")
    } else if !use_callook {
        skipped("callook", "W1GIV_CALLOOK=off")
    } else {
        plan(&c, &home, "callook", refresh, revive_same)?
    };
    Some(Prepared {
        call,
        home,
        resolved,
        fcc,
        fcc_status,
        qrz,
        callook,
    })
}

/// Keep a provider's answer, as the insert of `cached()`.
fn keep(app: &AppState, call: &str, src: &str, at: &str, hit: Option<&Hit>) -> Result<(), String> {
    let c = app
        .db
        .open_write()
        .ok_or("the log could not be opened for writing")?;
    let data = match hit {
        Some(h) => Some(jsutil::to_json(&hit_json(h)).map_err(|e| e.to_string())?),
        None => None,
    };
    c.execute(
        "INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(call, source) DO UPDATE SET at = excluded.at, found = excluded.found, data = excluded.data",
        rusqlite::params![call, src, at, i64::from(hit.is_some()), data],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The second half of `cached()`: the answer is kept and worded; a failure falls back on the old row.
fn settle(
    app: &AppState,
    call: &str,
    src: &'static str,
    at: &str,
    old: Option<(String, Hit)>,
    answer: Answer,
) -> (Option<Hit>, Value) {
    let answer = answer.and_then(|hit| {
        keep(app, call, src, at, hit.as_ref())?;
        Ok(hit)
    });
    match answer {
        Ok(hit) => {
            let status = if hit.is_some() { "found" } else { "not found" };
            (hit, source(src, status, None, None))
        }
        Err(e) => match old {
            Some((cached_at, hit)) => (
                Some(hit),
                source(
                    src,
                    "found",
                    Some(&cached_at),
                    Some(format!("refresh failed: {e}")),
                ),
            ),
            None => (None, source(src, "error", None, Some(e))),
        },
    }
}

/// The last step: the cty record, and the providers' answers folded into one.
fn finish(p: Prepared, qrz: (Option<Hit>, Value), callook: (Option<Hit>, Value)) -> Value {
    let Prepared {
        call,
        home,
        resolved,
        fcc,
        fcc_status,
        ..
    } = p;
    let mut hits: HashMap<&'static str, Hit> = HashMap::new();
    if let Some(h) = fcc {
        hits.insert("fcc", h);
    }
    if let Some(h) = callook.0 {
        hits.insert("callook", h);
    }
    if let Some(h) = qrz.0 {
        hits.insert("qrz", h);
    }
    let mut status = vec![qrz.1, fcc_status, callook.1];
    // the country file
    match &resolved {
        Some(r) => {
            let state = if home == call {
                [hits.get("fcc"), hits.get("callook")]
                    .into_iter()
                    .flatten()
                    .find_map(|h| h.fields.get("state").filter(|v| !v.is_null()))
                    .map(js_text)
            } else {
                None
            };
            let z = if r.dxcc == 291.0 {
                state
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(w1giv_core::dxcc::us_cq_zone)
            } else {
                None
            };
            let mut f = Obj::new();
            f.insert("country".into(), r.entity.clone().into());
            f.insert("dxcc".into(), num_json(r.dxcc));
            f.insert("entity".into(), r.entity.clone().into());
            f.insert(
                "cqz".into(),
                z.map(|z| json!(z)).unwrap_or_else(|| num_json(r.cqz)),
            );
            f.insert("ituz".into(), num_json(r.ituz));
            f.insert("continent".into(), r.cont.clone().into());
            let mut notes = Obj::new();
            if z.is_some() {
                notes.insert(
                    "cqz".into(),
                    format!("from the state ({})", state.unwrap_or_default()).into(),
                );
            }
            hits.insert(
                "cty",
                Hit {
                    fields: f,
                    notes,
                    raw: None,
                },
            );
            status.push(source(
                "cty",
                "found",
                None,
                Some(format!("{} ({})", r.entity, r.matched)),
            ));
        }
        None => status.push(source(
            "cty",
            "not found",
            None,
            Some(
                if call.ends_with("/MM") || call.ends_with("/AM") {
                    "maritime or aeronautical mobile"
                } else {
                    "no DXCC prefix matches"
                }
                .into(),
            ),
        )),
    }
    merge(&call, &hits, status, &home)
}

/// `lookupCached`: what QRZ said last, from the cache, without asking anybody; and whether it is due again. None when
/// there is nothing, or in a demo, which shows no real record.
pub(crate) fn lookup_cached(
    app: &AppState,
    c: &rusqlite::Connection,
    input: &str,
) -> Option<(Value, bool)> {
    if app
        .settings
        .var("W1GIV_FAKE_NOW")
        .is_some_and(|v| !v.is_empty())
    {
        return None;
    }
    let call = jsutil::trim(&input.to_uppercase()).to_string();
    let home = home_call(&call);
    let (at, data): (String, Option<String>) = c
        .query_row(
            "SELECT at, data FROM lookup_cache WHERE call = ? AND source = 'qrz' AND found = 1",
            [&home],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()??;
    let h = hit_from_json(&serde_json::from_str::<Value>(data.as_deref()?).ok()?)?;
    let hit = h.raw.as_ref().map(qrz_fields).unwrap_or(h);
    let stale = w1giv_core::adif::iso_ms(&at).is_some_and(|t| now_ms() - t > TTL_FOUND);
    let p = Prepared {
        resolved: app.cty(c).resolve(&call),
        fcc: None,
        fcc_status: Value::Null,
        qrz: Plan::Ask(None),
        callook: Plan::Ask(None),
        call,
        home,
    };
    let status = source("qrz", "found", Some(&at), None);
    Some((finish(p, (Some(hit), status), (None, Value::Null)), stale))
}

/// `lookupCall`: None when the TypeScript server has to answer (nothing has then been asked or written).
///
/// Runs to its end even when whoever asked goes away, as the TypeScript handler does: an answer a provider gave is
/// kept, so it is not asked for again.
pub async fn lookup_value(app: &Arc<AppState>, input: &str, refresh: bool) -> Option<Value> {
    let (app, input) = (app.clone(), input.to_string());
    tokio::spawn(async move { look_up(&app, &input, refresh).await })
        .await
        .ok()?
}

async fn look_up(app: &Arc<AppState>, input: &str, refresh: bool) -> Option<Value> {
    let at = w1giv_core::log::iso_from_ms(now_ms());
    let owned = crate::owns::owns(app, "lookup");
    let a = app.clone();
    let input = input.to_string();
    let p = tokio::task::spawn_blocking(move || prepare(&a, &input, refresh))
        .await
        .ok()??;
    // QRZ's session is the TypeScript server's unless this one owns it: decided before anyone is asked
    if matches!(p.qrz, Plan::Ask(_)) && !owned {
        return None;
    }
    let qrz = async {
        match p.qrz {
            Plan::Ask(_) => Some(ask_qrz(app, &p.home).await),
            Plan::Known(..) => None,
        }
    };
    let callook = async {
        match p.callook {
            Plan::Ask(_) => Some(ask_callook(app, &p.home).await),
            Plan::Known(..) => None,
        }
    };
    let (qrz, callook) = tokio::join!(qrz, callook);
    let callook = match callook {
        Some(Ok(a)) => Some(a),
        // with the unit, the TypeScript server would have to ask QRZ through this one again: answer here
        Some(Err(())) if owned => Some(Err("callook sent something that is not JSON".into())),
        Some(Err(())) => return None,
        None => None,
    };
    let _held = if qrz.is_some() || callook.is_some() {
        Some(super::write::WRITE_LOCK.lock().await)
    } else {
        None
    };
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let mut p = p;
        let take = |plan: &mut Plan| std::mem::replace(plan, Plan::Ask(None));
        let (q, c) = (take(&mut p.qrz), take(&mut p.callook));
        let both =
            [("qrz", q, qrz), ("callook", c, callook)].map(|(src, plan, answer)| match plan {
                Plan::Known(hit, status) => (hit, status),
                Plan::Ask(old) => {
                    let answer = answer.unwrap_or_else(|| Err("not asked".into()));
                    settle(&a, &p.home, src, &at, old, answer)
                }
            });
        let [q, c] = both;
        finish(p, q, c)
    })
    .await
    .ok()
}

/// What the route takes for a callsign (upper case): nothing else is put to a provider.
pub(crate) fn is_callsign(call: &str) -> bool {
    static OK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9/]{3,20}$").unwrap());
    OK.is_match(call) && call.bytes().any(|b| b.is_ascii_digit())
}

pub async fn lookup_route(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let raw = req.path.strip_prefix("/api/lookup/")?;
    if raw.is_empty() {
        return None;
    }
    let call = crate::routes::decode_component(raw)
        .map_or_else(String::new, |c| jsutil::trim(&c.to_uppercase()).to_string());
    if !is_callsign(&call) {
        return Some(Reply::json(400, &json!({ "error": "bad callsign" })));
    }
    // ?refresh=1 asks the providers again
    let refresh = crate::db::query_get(&req.query, "refresh").as_deref() == Some("1");
    lookup_value(app, &call, refresh)
        .await
        .map(|v| Reply::json(200, &v))
}

#[cfg(test)]
mod license_shards {
    use super::pick;
    use serde_json::{Value, json};

    #[test]
    fn picks_what_the_whole_object_would_give() {
        for text in [
            r#"{"K1ABC":[1,{"a":null}],"N0CALL":{"x":"\u00e9","y":1.50}}"#,
            r#"{"a":1,"K1ABC":2,"K1ABC":3}"#,
            r#"{"K1\u0041BC":"escaped"}"#,
            "{}",
            "[1,2]",
            "null",
            r#"{"K1ABC":1} x"#,
            r#"{"K1ABC":1,"cut":"#,
            "",
        ] {
            for key in ["K1ABC", "N0CALL", "a"] {
                let whole = serde_json::from_str::<Value>(text)
                    .ok()
                    .map(|v| v.get(key).cloned().unwrap_or(Value::Null));
                assert_eq!(pick(text, key), whole, "{text} {key}");
            }
        }
        assert_eq!(pick(r#"{"K1ABC":[1]}"#, "K1ABC"), Some(json!([1])));
    }
}
