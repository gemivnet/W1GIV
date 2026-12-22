//! What a QSO looks like on its way to QRZ, Club Log, HamQTH and World Radio League, and the hashes that say whether it
//! changed since: a port of `src/qrzlog/record.ts`, `src/clublog/record.ts`, `src/hamqth/record.ts` and
//! `src/wrl/record.ts`. The hash of a record decides whether an uploaded QSO is current, so these must give the same
//! bytes as the TypeScript (field order is JavaScript's `localeCompare`, see `jsutil::locale_compare`).

use crate::adif::AdifRecord;
use crate::jsutil::{self, Num, locale_compare};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use std::borrow::Cow;
use std::sync::LazyLock;

/// Fields never sent: services' own QSL state. Prefixes end with an underscore.
const DROP: [&str; 9] = [
    "APP_",
    "LOTW_",
    "EQSL_",
    "CLUBLOG_",
    "QRZCOM_",
    "HRDLOG_",
    "HAMLOGEU_",
    "HAMQTH_",
    "DCL_",
];
const DROP_EXACT: [&str; 7] = [
    "QSL_RCVD",
    "QSL_SENT",
    "QSLRDATE",
    "QSLSDATE",
    "QSL_RCVD_VIA",
    "QSL_SENT_VIA",
    "STATION_CALLSIGN",
];

/// The columns of a `qsos` row a record is made from.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    pub fields: &'a str,
    pub defaults: &'a str,
    pub band: &'a str,
    pub mode: &'a str,
    pub call: &'a str,
}

/// A paper card's dates (the QSL table).
#[derive(Debug, Clone, Default)]
pub struct Card {
    pub sent_at: Option<String>,
    pub rcvd_at: Option<String>,
}

/// `String(v)` of a JSON value; None for the ones the TypeScript skips (null, empty text).
fn text_of(v: &Value) -> Option<String> {
    let s = match v {
        Value::Null => return None,
        other => crate::log::js_string(other),
    };
    (!s.is_empty()).then_some(s)
}

/// A stored record JavaScript could not read either: `JSON.parse` throws, and so does the caller.
#[derive(Debug)]
pub struct Unreadable;

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the log holds a QSO whose fields are not valid JSON")
    }
}

impl std::error::Error for Unreadable {}

fn parse_obj(t: &str) -> Result<Map<String, Value>, Unreadable> {
    match crate::jsutil::js_value(t) {
        Some(Value::Object(m)) => Ok(m),
        Some(_) => Ok(Map::new()),
        None => Err(Unreadable),
    }
}

fn sorted(out: AdifRecord) -> AdifRecord {
    let mut v: Vec<(String, String)> = out.into_iter().collect();
    v.sort_by(|a, b| locale_compare(&a.0, &b.0));
    // Object.fromEntries: a key that is an array index (a digit-only ADIF field name) comes first, by number
    crate::log::js_key_order(v).into_iter().collect()
}

/// The ADIF fields of one QSO for QRZ (keys sorted, so the same QSO always gives the same record).
pub fn qrz_fields(row: &Row, station_call: &str) -> Result<AdifRecord, Unreadable> {
    let mut full: IndexMap<String, Value> = IndexMap::new();
    for t in [
        if row.defaults.is_empty() {
            "{}"
        } else {
            row.defaults
        },
        row.fields,
    ] {
        for (k, v) in parse_obj(t)? {
            full.insert(k, v);
        }
    }
    let mut out = AdifRecord::new();
    for (k, v) in &full {
        let key = k.to_uppercase();
        let Some(s) = text_of(v) else { continue };
        if DROP_EXACT.contains(&key.as_str()) || DROP.iter().any(|p| key.starts_with(p)) {
            continue;
        }
        out.insert(key, s);
    }
    // A record read from FREQ alone still has its band in the row
    if !out.get("BAND").is_some_and(|b| !b.is_empty()) && !row.band.is_empty() {
        out.insert("BAND".into(), row.band.into());
    }
    if !out.get("MODE").is_some_and(|b| !b.is_empty()) && !row.mode.is_empty() {
        out.insert("MODE".into(), row.mode.into());
    }
    if !out.get("CALL").is_some_and(|b| !b.is_empty()) {
        out.insert("CALL".into(), row.call.into());
    }
    out.insert("STATION_CALLSIGN".into(), station_call.to_uppercase());
    Ok(sorted(out))
}

/// One ADIF record ending in `<eor>`, lengths in bytes.
pub fn qrz_adif(fields: &AdifRecord) -> String {
    let parts: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("<{k}:{}>{v}", v.len()))
        .collect();
    format!("{} <eor>", parts.join(" "))
}

/// SHA-1 of a text, in hex.
pub fn sha1_hex(s: &str) -> String {
    Sha1::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn ymd(d: Option<&str>) -> String {
    let v: String = d.unwrap_or("").replace('-', "").chars().take(8).collect();
    if v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()) {
        v
    } else {
        String::new()
    }
}

/// What Club Log gets: the QRZ fields, lower-case bands, LoTW's own match and paper cards.
pub fn clublog_fields(
    row: &Row,
    lotw_qsl: i64,
    lotw_qsl_date: Option<&str>,
    station_call: &str,
    card: Option<&Card>,
) -> Result<AdifRecord, Unreadable> {
    let mut out = qrz_fields(row, station_call)?;
    for k in ["BAND", "BAND_RX"] {
        if let Some(v) = out
            .get(k)
            .filter(|v| !v.is_empty())
            .map(|v| v.to_lowercase())
        {
            out.insert(k.into(), v);
        }
    }
    if lotw_qsl == 1 {
        out.insert("LOTW_QSL_RCVD".into(), "Y".into());
        let d = ymd(lotw_qsl_date);
        if !d.is_empty() {
            out.insert("LOTW_QSLRDATE".into(), d);
        }
    }
    if let Some(c) = card {
        if c.rcvd_at.as_deref().is_some_and(|s| !s.is_empty()) {
            out.insert("QSL_RCVD".into(), "Y".into());
            let d = ymd(c.rcvd_at.as_deref());
            if !d.is_empty() {
                out.insert("QSLRDATE".into(), d);
            }
        }
        if c.sent_at.as_deref().is_some_and(|s| !s.is_empty()) {
            out.insert("QSL_SENT".into(), "Y".into());
            let d = ymd(c.sent_at.as_deref());
            if !d.is_empty() {
                out.insert("QSLSDATE".into(), d);
            }
        }
    }
    Ok(sorted(out))
}

/// What HamQTH says it stores, and nothing else.
const STORED: &[&str] = &[
    "CALL",
    "QSO_DATE",
    "TIME_ON",
    "TIME_OFF",
    "BAND",
    "FREQ",
    "MODE",
    "SUBMODE",
    "RST_SENT",
    "RST_RCVD",
    "NAME",
    "QTH",
    "QSL_SENT",
    "QSL_RCVD",
    "QSLSDATE",
    "QSLRDATE",
    "IOTA",
    "TX_PWR",
    "GRIDSQUARE",
    "MY_GRIDSQUARE",
    "CQZ",
    "ITUZ",
    "CONT",
    "DXCC",
    "STATE",
    "CNTY",
    "LOTW_QSL_RCVD",
    "LOTW_QSLRDATE",
];

pub fn hamqth_fields(
    row: &Row,
    lotw_qsl: i64,
    lotw_qsl_date: Option<&str>,
    station_call: &str,
    card: Option<&Card>,
) -> Result<AdifRecord, Unreadable> {
    let mut out = AdifRecord::new();
    for (k, v) in clublog_fields(row, lotw_qsl, lotw_qsl_date, station_call, card)? {
        if STORED.contains(&k.as_str()) && !v.is_empty() {
            out.insert(k, v);
        }
    }
    for (k, f) in [
        ("CALL", str::to_uppercase as fn(&str) -> String),
        ("BAND", str::to_uppercase),
        ("MODE", str::to_uppercase),
    ] {
        if let Some(v) = out.get(k).filter(|v| !v.is_empty()).map(|v| f(v)) {
            out.insert(k.into(), v);
        }
    }
    // to the minute, as HamQTH keeps it
    if let Some(t) = out
        .get("TIME_ON")
        .filter(|v| !v.is_empty())
        .map(|t| t.chars().take(4).collect::<String>())
    {
        out.insert("TIME_ON".into(), t);
    }
    Ok(out)
}

/// How HamQTH names a QSO, as the text kept in `hamqth_qsos.key`.
pub fn hamqth_key(f: &AdifRecord) -> String {
    let g = |k: &str| f.get(k).cloned().unwrap_or_default();
    let m = [g("SUBMODE"), g("MODE")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default()
        .to_uppercase();
    let mode = if m == "USB" || m == "LSB" {
        "SSB".to_string()
    } else {
        m
    };
    [g("CALL"), g("QSO_DATE"), g("TIME_ON"), g("BAND"), mode].join("|")
}

/// What HamQTH's copy of a row hashes to, as TypeScript hashes it.
pub fn hamqth_hash_of(
    row: &Row,
    lotw_qsl: i64,
    lotw_qsl_date: Option<&str>,
    station_call: &str,
    card: Option<&Card>,
) -> Result<String, Unreadable> {
    let (fields, defaults, halved) = marked(row);
    let row = Row {
        fields: &fields,
        defaults: &defaults,
        ..*row
    };
    let f = hamqth_fields(&row, lotw_qsl, lotw_qsl_date, station_call, card)?;
    let json = hamqth_json(&f);
    Ok(sha1_hex(&if halved { unmark(&json) } else { json }))
}

/// `JSON.stringify(Object.entries(f).sort(...))` hashed.
pub fn hamqth_hash(f: &AdifRecord) -> String {
    sha1_hex(&hamqth_json(f))
}

fn hamqth_json(f: &AdifRecord) -> String {
    let mut e: Vec<(&String, &String)> = f.iter().collect();
    e.sort_by(|a, b| locale_compare(a.0, b.0));
    let v = Value::Array(
        e.into_iter()
            .map(|(k, v)| Value::Array(vec![Value::String(k.clone()), Value::String(v.clone())]))
            .collect(),
    );
    jsutil::to_json(&v).unwrap_or_default()
}

static GRID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[A-R]{2}(\d\d([A-X]{2}(\d\d)?)?)?").unwrap());

fn grid(g: Option<&String>) -> Option<String> {
    GRID.find(g.map(String::as_str).unwrap_or(""))
        .map(|m| m.as_str().to_string())
}

// Where TypeScript records JSON.stringify text, half a surrogate pair is in it as `\udxxx`, not as the U+FFFD it is
// sent as. To make the same text, each half is carried through as one private-use character (one UTF-16 unit, as the
// half is) and written back as its escape. Only a record that holds or gets a half goes this way.
const MARK: u32 = 0xe000;

fn mark(half: u16) -> char {
    char::from_u32(MARK + u32::from(half - 0xd800)).unwrap_or('\u{fffd}')
}

fn unmark(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match u32::from(c).checked_sub(MARK) {
            Some(k) if k < 0x800 => out.push_str(&format!("\\u{:04x}", 0xd800 + k)),
            _ => out.push(c),
        }
    }
    out
}

/// The row's two JSON texts with their halves marked, and whether there was one.
fn marked<'a>(row: &Row<'a>) -> (Cow<'a, str>, Cow<'a, str>, bool) {
    let fields = jsutil::replace_halves(row.fields, mark);
    let defaults = jsutil::replace_halves(row.defaults, mark);
    let any = matches!(fields, Cow::Owned(_)) || matches!(defaults, Cow::Owned(_));
    (fields, defaults, any)
}

/// `v?.trim().slice(0, n) || undefined` (n counts UTF-16 units). A cut through a character leaves its first half, which
/// is given as `half` has it and noted in `halved`.
fn cut(v: Option<&String>, n: usize, halved: &mut bool, half: fn(u16) -> char) -> Option<String> {
    let t = jsutil::trim(v?);
    let u: Vec<u16> = t.encode_utf16().take(n).collect();
    let s: String = char::decode_utf16(u)
        .map(|c| {
            c.unwrap_or_else(|e| {
                *halved = true;
                half(e.unpaired_surrogate())
            })
        })
        .collect();
    (!s.is_empty()).then_some(s)
}

/// The World Radio League contact as JSON (keys in the TypeScript object's order, empty ones left out).
pub fn wrl_contact(row: &Row, station_call: &str) -> Result<Value, Unreadable> {
    contact(row, station_call, &mut false, |_| '\u{fffd}')
}

/// The same contact as it is recorded once sent: the text TypeScript's `JSON.stringify` makes of it.
pub fn wrl_sent(row: &Row, station_call: &str) -> Result<String, Unreadable> {
    let (fields, defaults, mut halved) = marked(row);
    let row = Row {
        fields: &fields,
        defaults: &defaults,
        ..*row
    };
    let c = contact(&row, station_call, &mut halved, mark)?;
    let json = jsutil::to_json(&c).unwrap_or_default();
    Ok(if halved { unmark(&json) } else { json })
}

fn contact(
    row: &Row,
    station_call: &str,
    halved: &mut bool,
    half: fn(u16) -> char,
) -> Result<Value, Unreadable> {
    let f = qrz_fields(row, station_call)?;
    let d = f.get("QSO_DATE").cloned().unwrap_or_default();
    let mut t = f.get("TIME_ON").cloned().unwrap_or_default();
    while t.chars().count() < 6 {
        t.push('0');
    }
    let sl = |s: &str, a: usize, b: usize| -> String { s.chars().skip(a).take(b - a).collect() };
    let mhz = f.get("FREQ").map(|x| jsutil::number(x)).unwrap_or(f64::NAN);
    let mut m = Map::new();
    m.insert(
        "call".into(),
        f.get("CALL")
            .cloned()
            .unwrap_or_default()
            .to_uppercase()
            .into(),
    );
    m.insert(
        "timestamp".into(),
        format!(
            "{}-{}-{}T{}:{}:{}Z",
            sl(&d, 0, 4),
            sl(&d, 4, 6),
            sl(&d, 6, 8),
            sl(&t, 0, 2),
            sl(&t, 2, 4),
            sl(&t, 4, 6)
        )
        .into(),
    );
    if mhz > 0.0 {
        m.insert(
            "freq".into(),
            serde_json::to_value(Num(mhz)).unwrap_or(Value::Null),
        );
    }
    m.insert(
        "band".into(),
        f.get("BAND")
            .cloned()
            .unwrap_or_default()
            .to_lowercase()
            .into(),
    );
    let mode = [f.get("SUBMODE"), f.get("MODE")]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
        .to_uppercase();
    m.insert("mode".into(), mode.into());
    m.insert("stationCallsign".into(), station_call.to_uppercase().into());
    let opt = |m: &mut Map<String, Value>, k: &str, v: Option<String>| {
        if let Some(v) = v {
            m.insert(k.into(), v.into());
        }
    };
    opt(&mut m, "rstSent", cut(f.get("RST_SENT"), 10, halved, half));
    opt(&mut m, "rstRcvd", cut(f.get("RST_RCVD"), 10, halved, half));
    opt(&mut m, "txPwr", cut(f.get("TX_PWR"), 20, halved, half));
    opt(&mut m, "myGridsquare", grid(f.get("MY_GRIDSQUARE")));
    opt(&mut m, "name", cut(f.get("NAME"), 255, halved, half));
    opt(&mut m, "gridsquare", grid(f.get("GRIDSQUARE")));
    opt(&mut m, "qth", cut(f.get("QTH"), 100, halved, half));
    opt(&mut m, "state", cut(f.get("STATE"), 50, halved, half));
    opt(
        &mut m,
        "operator",
        cut(
            f.get("OPERATOR").map(|o| o.to_uppercase()).as_ref(),
            100,
            halved,
            half,
        ),
    );
    Ok(Value::Object(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Object.fromEntries(sorted)`: a field named by digits comes first, by number, whatever `localeCompare` says.
    #[test]
    fn digit_only_field_names_come_first_in_number_order() {
        let row = Row {
            fields: r#"{"9":"b","10":"a","BAND":"20M","CALL":"K1ABC","MODE":"FT8","QSO_DATE":"20240715","TIME_ON":"120000","007":"z"}"#,
            defaults: "{}",
            band: "20M",
            mode: "FT8",
            call: "K1ABC",
        };
        let f = qrz_fields(&row, "N0CALL").unwrap();
        let keys: Vec<&str> = f.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "9",
                "10",
                "007",
                "BAND",
                "CALL",
                "MODE",
                "QSO_DATE",
                "STATION_CALLSIGN",
                "TIME_ON"
            ]
        );
    }

    #[test]
    fn values_are_shown_as_javascript_shows_them() {
        let row = Row {
            fields: r#"{"A":12345678901234567890,"B":[1,[2,null],"x"],"C":{"d":1},"D":1e21,"E":true}"#,
            defaults: "{}",
            band: "20M",
            mode: "FT8",
            call: "K1ABC",
        };
        let f = qrz_fields(&row, "N0CALL").unwrap();
        assert_eq!(f["A"], "12345678901234567000");
        assert_eq!(f["B"], "1,2,,x");
        assert_eq!(f["C"], "[object Object]");
        assert_eq!(f["D"], "1e+21");
        assert_eq!(f["E"], "true");
    }
}
