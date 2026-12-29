//! Station profiles from `stations.yaml` and the `QRZ_LOGBOOKS` setting. Reading the file and the environment is the
//! server's job; everything here takes text.

use crate::jsutil::{self, Num};
use chrono::NaiveDate;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use yaml_serde::Value;

/// fixed: a home station. portable: an outing at one place (Field Day, a park), usually dated. mobile: the grid
/// changes from QSO to QSO (driving, flying); each QSO carries its own `MY_GRIDSQUARE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StationKind {
    Fixed,
    Portable,
    Mobile,
}

/// One station profile.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Station {
    /// Short stable id, used in the database and the API.
    pub id: String,
    pub kind: StationKind,
    pub name: String,
    pub callsign: String,
    /// 4 or 6 character Maidenhead locator. QSOs whose `MY_GRIDSQUARE` matches it belong here.
    pub grid: String,
    /// First and last day (YYYY-MM-DD, inclusive) this location was in use. Used when a QSO carries no grid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// A JavaScript number: NaN when the file had text there.
    pub dxcc: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub county: Option<String>,
    #[serde(rename = "cqZone", skip_serializing_if = "Option::is_none")]
    pub cq_zone: Option<Num>,
    #[serde(rename = "ituZone", skip_serializing_if = "Option::is_none")]
    pub itu_zone: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antenna: Option<String>,
    /// Upload this station's QSOs to LoTW. Off for archive locations.
    pub upload: bool,
    /// History only: imports and LoTW downloads may fill it, but nothing new can be logged to it.
    pub archive: bool,
    /// Name of the TQSL station location used to sign this station's QSOs.
    #[serde(rename = "tqslLocation", skip_serializing_if = "Option::is_none")]
    pub tqsl_location: Option<String>,
}

/// A problem in `stations.yaml`, worded for the operator.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(pub String);

/// `QRZ_LOGBOOKS`: a comma list of `stationId=APIKEY`, one QRZ logbook per station profile. A key may hold dashes; only
/// the first `=` splits. A profile without an entry is not linked. Malformed entries are dropped (the key is never
/// echoed in an error).
pub fn parse_qrz_logbooks(text: Option<&str>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for part in text.unwrap_or("").split(',') {
        let Some(i) = part.find('=') else { continue };
        if i == 0 {
            continue;
        }
        let id = jsutil::trim(&part[..i]);
        let key = jsutil::trim(&part[i + 1..]);
        if !id.is_empty() && !key.is_empty() {
            out.insert(id.to_string(), key.to_string());
        }
    }
    out
}

/// The same, ordered by station id (for a stable listing).
pub fn qrz_logbooks_sorted(m: &HashMap<String, String>) -> BTreeMap<&str, &str> {
    m.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// YYYY-MM-DD and a day that exists (no 2026-02-30).
pub fn real_day(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<u32>().unwrap();
    NaiveDate::from_ymd_opt(n(0..4) as i32, n(5..7), n(8..10)).is_some()
}

/// `String(v)` for a YAML value.
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if !n.is_i64() && !n.is_u64() => jsutil::number_to_string(f),
            _ => n.to_string(),
        },
        Value::String(s) => s.clone(),
        Value::Sequence(xs) => xs
            .iter()
            .map(|x| {
                if matches!(x, Value::Null) {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Mapping(_) => "[object Object]".into(),
        Value::Tagged(t) => js_string(&t.value),
    }
}

/// `Number(v)` for a YAML value.
fn js_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => jsutil::number(s),
        Value::Tagged(t) => js_number(&t.value),
        _ => f64::NAN,
    }
}

/// A profile's key, `None` when the key is missing (undefined in the file).
struct Entry<'a> {
    map: &'a yaml_serde::Mapping,
    i: usize,
}

impl Entry<'_> {
    fn get(&self, k: &str) -> Option<&Value> {
        self.map.get(k)
    }
    /// `get(k) ?? default`: null counts as missing.
    fn nn(&self, k: &str) -> Option<&Value> {
        self.get(k).filter(|v| !matches!(v, Value::Null))
    }
    fn date(&self, k: &str) -> Result<Option<String>, ConfigError> {
        let Some(v) = self.get(k) else {
            return Ok(None);
        };
        if matches!(v, Value::Null) {
            return Ok(None);
        }
        let s = js_string(v);
        if s.is_empty() {
            return Ok(None);
        }
        if !real_day(&s) {
            return Err(ConfigError(format!(
                "stations[{}].{k} must be a real day, YYYY-MM-DD (not \"{s}\")",
                self.i
            )));
        }
        Ok(Some(s))
    }
    /// YAML 1.2 reads yes/no as strings; take them, and true/false written either way.
    fn bool(&self, k: &str) -> Result<bool, ConfigError> {
        let Some(v) = self.get(k) else {
            return Ok(false);
        };
        match v {
            Value::Null => return Ok(false),
            Value::Bool(b) => return Ok(*b),
            _ => {}
        }
        let raw = js_string(v);
        if raw.is_empty() {
            return Ok(false);
        }
        let t = jsutil::trim(&raw).to_lowercase();
        if ["true", "yes", "y", "on"].contains(&t.as_str()) {
            Ok(true)
        } else if ["false", "no", "n", "off"].contains(&t.as_str()) {
            Ok(false)
        } else {
            Err(ConfigError(format!(
                "stations[{}].{k} must be yes/no or true/false, not \"{raw}\"",
                self.i
            )))
        }
    }
    fn num(&self, k: &str) -> Option<Num> {
        self.get(k).map(|v| Num(js_number(v)))
    }
    fn opt(&self, k: &str) -> Option<String> {
        let v = self.get(k)?;
        if matches!(v, Value::Null) {
            return None;
        }
        let s = js_string(v);
        if s.is_empty() {
            None
        } else {
            Some(jsutil::trim(&s).to_string())
        }
    }
}

fn is_locator(g: &str) -> bool {
    let b = g.as_bytes();
    let f = |c: u8, hi: u8| c.to_ascii_uppercase() >= b'A' && c.to_ascii_uppercase() <= hi;
    matches!(b.len(), 4 | 6)
        && f(b[0], b'R')
        && f(b[1], b'R')
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && (b.len() == 4 || (f(b[4], b'X') && f(b[5], b'X')))
}

/// A `stations.yaml` text as the TypeScript server's YAML reads it: a byte order mark at the start is passed over,
/// and an unquoted number with a leading zero is that number (007 is 7), where the library here keeps a string.
fn document(text: &str) -> Result<Value, yaml_serde::Error> {
    static LEADING_ZERO: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(^|[\s:\[\{,])([-+]?)(0[0-9]+(?:\.[0-9]*)?)").expect("a fixed pattern")
    });
    let text = text.trim_start_matches('\u{feff}');
    let mut doc: Value = if text.trim().is_empty() {
        return Ok(Value::Null);
    } else {
        yaml_serde::from_str(text)?
    };
    // the same text with those written without their zeros: a value that turns into a number was not quoted
    let bare = LEADING_ZERO.replace_all(text, |c: &regex::Captures| {
        let n: f64 = c[3].parse().unwrap_or(0.0);
        format!("{}{}{n}", &c[1], &c[2])
    });
    if bare != text
        && let Ok(other) = yaml_serde::from_str::<Value>(&bare)
    {
        numbers_from(&mut doc, &other);
    }
    Ok(doc)
}

/// Where `doc` has a string of digits with a leading zero and `bare` a number at the same place, the number.
fn numbers_from(doc: &mut Value, bare: &Value) {
    match (doc, bare) {
        (Value::Sequence(a), Value::Sequence(b)) => {
            for (a, b) in a.iter_mut().zip(b) {
                numbers_from(a, b);
            }
        }
        (Value::Mapping(a), Value::Mapping(b)) => {
            for ((_, a), (_, b)) in a.iter_mut().zip(b) {
                numbers_from(a, b);
            }
        }
        (doc @ Value::String(_), bare @ Value::Number(_)) => *doc = bare.clone(),
        _ => {}
    }
}

/// The profiles of a `stations.yaml` text. Errors say which profile and what is wrong.
pub fn parse_stations(text: &str) -> Result<Vec<Station>, ConfigError> {
    let doc = document(text).map_err(|e| ConfigError(format!("stations.yaml: {e}")))?;
    let default_call = doc
        .get("callsign")
        .filter(|v| !matches!(v, Value::Null))
        .map(js_string);
    let list: Vec<&Value> = match doc.get("stations") {
        None | Some(Value::Null) => vec![],
        Some(Value::Sequence(xs)) => xs.iter().collect(),
        Some(_) => return Err(ConfigError("stations.yaml: stations must be a list".into())),
    };
    let mut seen = std::collections::HashSet::new();
    let mut locations: HashMap<String, String> = HashMap::new();
    let mut out = Vec::new();
    for (i, item) in list.into_iter().enumerate() {
        let Value::Mapping(map) = item else {
            return Err(ConfigError(format!("stations[{i}] must be a mapping")));
        };
        let e = Entry { map, i };
        let id = e.nn("id").map(js_string).unwrap_or_default();
        let id = jsutil::trim(&id).to_string();
        let grid = e.nn("grid").map(js_string).unwrap_or_default();
        let grid = jsutil::trim(&grid).to_string();
        let callsign = e
            .nn("callsign")
            .map(js_string)
            .or(default_call.clone())
            .unwrap_or_default();
        let callsign = jsutil::trim(&callsign).to_uppercase();
        if id.is_empty() || grid.is_empty() || callsign.is_empty() {
            return Err(ConfigError(format!(
                "stations[{i}] needs id, grid and callsign"
            )));
        }
        if !is_locator(&grid) {
            return Err(ConfigError(format!(
                "stations[{i}] grid \"{grid}\" is not a locator"
            )));
        }
        if !seen.insert(id.clone()) {
            return Err(ConfigError(format!("duplicate station id {id}")));
        }
        let kind_text = jsutil::trim(
            &e.nn("kind")
                .map(js_string)
                .unwrap_or_else(|| "fixed".into()),
        )
        .to_lowercase();
        let kind = match kind_text.as_str() {
            "fixed" => StationKind::Fixed,
            "portable" => StationKind::Portable,
            "mobile" => StationKind::Mobile,
            _ => {
                return Err(ConfigError(format!(
                    "stations[{i}].kind must be fixed, portable or mobile"
                )));
            }
        };
        let from = e.date("from")?;
        // An undated outing would claim every QSO in its square; a portable profile says when it started.
        if kind == StationKind::Portable && from.is_none() {
            return Err(ConfigError(format!(
                "stations[{i}] is portable and needs from (its first day, YYYY-MM-DD)"
            )));
        }
        if let Some(f) = &from
            && let Some(t) = e.date("to")?
            && t.as_str() < f.as_str()
        {
            return Err(ConfigError(format!(
                "stations[{i}] ends (to {t}) before it starts (from {f})"
            )));
        }
        let archive = e.bool("archive")?;
        let tqsl_location = e.opt("tqsl_location");
        if let Some(loc) = tqsl_location.as_deref().filter(|l| !l.is_empty()) {
            if let Some(other) = locations.get(loc) {
                return Err(ConfigError(format!(
                    "stations[{i}].tqsl_location \"{loc}\" is already used by {other}; each profile needs its own TQSL location name"
                )));
            }
            locations.insert(loc.to_string(), id.clone());
        }
        let g4 = grid.chars().take(4).collect::<String>().to_uppercase();
        let grid_rest = grid.chars().skip(4).collect::<String>().to_lowercase();
        let name = e.nn("name").map(js_string).unwrap_or_else(|| id.clone());
        let to = e.date("to")?;
        let dxcc = Num(e.nn("dxcc").map(js_number).unwrap_or(291.0));
        let state = e.opt("state").map(|s| s.to_uppercase());
        let county = e.opt("county");
        let (cq_zone, itu_zone) = (e.num("cq_zone"), e.num("itu_zone"));
        let (rig, antenna) = (e.opt("rig"), e.opt("antenna"));
        let upload = e.bool("upload")? && !archive;
        out.push(Station {
            id,
            kind,
            name,
            callsign,
            grid: g4 + &grid_rest,
            from,
            to,
            dxcc,
            state,
            county,
            cq_zone,
            itu_zone,
            rig,
            antenna,
            upload,
            archive,
            tqsl_location,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../test/fixtures/stations.yaml"
        ))
        .unwrap()
    }

    #[test]
    fn fixture_stations() {
        let s = parse_stations(&fixture()).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].id, "home");
        assert_eq!(s[0].callsign, "N0CALL");
        assert_eq!(s[0].grid, "DM79wa");
        assert_eq!(s[0].from.as_deref(), Some("2024-01-01"));
        assert!(s[0].upload && !s[0].archive);
        assert_eq!(s[0].tqsl_location.as_deref(), Some("Home DM79wa"));
        assert_eq!(s[0].cq_zone, Some(Num(4.0)));
        assert_eq!(s[1].grid, "FN42aa");
        assert!(s[1].archive && !s[1].upload);
        assert_eq!(s[1].to.as_deref(), Some("2023-12-31"));
        let j = serde_json::to_value(&s[0]).unwrap();
        assert_eq!(j["cqZone"], 4);
        assert_eq!(j["dxcc"], 291);
        assert_eq!(j["tqslLocation"], "Home DM79wa");
    }

    #[test]
    fn stations_yaml_validation() {
        let e = |t: &str| parse_stations(t).unwrap_err().0;
        assert!(
            e("stations:\n  - id: x\n    grid: ZZ99\n    callsign: N0CALL\n").contains("locator")
        );
        assert!(e("stations:\n  - id: x\n    grid: DM79\n").contains("callsign"));
        assert!(e("stations:\n  - id: x\n    grid: DM79\n    callsign: A\n  - id: x\n    grid: DM79\n    callsign: A\n").contains("duplicate station id x"));
        assert!(
            e("callsign: A\nstations:\n  - id: x\n    grid: DM79\n    kind: boat\n")
                .contains("fixed, portable or mobile")
        );
        assert!(
            e("callsign: A\nstations:\n  - id: x\n    grid: DM79\n    kind: portable\n")
                .contains("needs from")
        );
        assert!(
            e("callsign: A\nstations:\n  - id: x\n    grid: DM79\n    from: 2025-02-30\n")
                .contains("real day")
        );
        assert!(e("callsign: A\nstations:\n  - id: x\n    grid: DM79\n    from: 2025-02-01\n    to: 2025-01-01\n").contains("before it starts"));
        assert!(
            e("callsign: A\nstations:\n  - id: x\n    grid: DM79\n    upload: maybe\n")
                .contains("yes/no or true/false")
        );
        let dup = "callsign: A\nstations:\n  - id: x\n    grid: DM79\n    tqsl_location: L\n  - id: y\n    grid: DM79\n    tqsl_location: L\n";
        assert!(e(dup).contains("already used by x"));
    }

    #[test]
    fn defaults_and_oddities() {
        assert!(parse_stations("").unwrap().is_empty());
        assert!(parse_stations("stations:\n").unwrap().is_empty());
        let s = parse_stations("callsign: n0call\nstations:\n  - id: a\n    grid: dm79WA\n    upload: yes\n    state: co\n    cq_zone:\n    dxcc: abc\n    archive: no\n    name:\n").unwrap();
        let a = &s[0];
        assert_eq!(
            (
                a.callsign.as_str(),
                a.grid.as_str(),
                a.state.as_deref(),
                a.name.as_str()
            ),
            ("N0CALL", "DM79wa", Some("CO"), "a")
        );
        assert!(a.upload);
        assert_eq!(
            a.cq_zone,
            Some(Num(0.0)),
            "an empty value is Number(null) = 0"
        );
        assert!(a.dxcc.0.is_nan());
        assert_eq!(a.kind, StationKind::Fixed);
        // archive wins over upload
        let s = parse_stations("callsign: A\nstations:\n  - id: a\n    grid: DM79\n    upload: true\n    archive: true\n").unwrap();
        assert!(!s[0].upload);
        let s =
            parse_stations("callsign: A\nstations:\n  - id: a\n    grid: DM79\n    dxcc: 223\n")
                .unwrap();
        assert_eq!(s[0].dxcc, Num(223.0));
    }

    #[test]
    fn qrz_logbooks_and_days() {
        let m = parse_qrz_logbooks(Some("home=AB-CD, bad, =x, park = k=1 ,empty="));
        assert_eq!(m.len(), 2);
        assert_eq!(m["home"], "AB-CD");
        assert_eq!(m["park"], "k=1");
        assert!(parse_qrz_logbooks(None).is_empty());
        assert!(real_day("2024-02-29"));
        assert!(!real_day("2023-02-29"));
        assert!(!real_day("2024-2-29"));
        assert!(!real_day("2024-13-01"));
    }

    #[test]
    fn leading_zeros_and_a_byte_order_mark_are_read_as_typescript_reads_them() {
        let s = parse_stations("\u{feff}callsign: N0CALL\nstations:\n  - id: 007\n    name: 010\n    grid: DM79\n    county: '007'\n    rig: Model 007\n    antenna: \"a: 010\"\n    cq_zone: 04\n").unwrap();
        let a = &s[0];
        assert_eq!((a.id.as_str(), a.name.as_str()), ("7", "10"));
        assert_eq!(a.county.as_deref(), Some("007"));
        assert_eq!(a.rig.as_deref(), Some("Model 007"));
        assert_eq!(a.antenna.as_deref(), Some("a: 010"));
        assert_eq!(a.cq_zone, Some(Num(4.0)));
    }
}
