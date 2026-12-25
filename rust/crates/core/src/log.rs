//! The pure part of the log's write model (`src/db.ts`): what a contact is made of when it is stored, which fields a
//! later copy fills in, what the station adds, whether a QSO may go to LoTW, and the JavaScript behaviours the stored
//! text depends on (key order, `Date` parsing, `String(v)`). The database side is `w1giv-server`'s `log` module.

use crate::adif::{AdifRecord, adif_timestamp};
use crate::config::{Station, StationKind};
use crate::jsutil::{self, locale_compare};
use crate::qso::{adif_mode, core, upload_problem};
use crate::stations::station_defaults;
use serde_json::Value;

// ── JavaScript behaviours ─────────────────────────────────────────────────────────────────────────────────────────

/// `new Date(ms).toISOString()`: `2025-06-14T18:30:00.000Z` (years outside 0000..9999 in the expanded form).
pub fn iso_from_ms(ms: i64) -> String {
    use chrono::{Datelike, TimeZone, Timelike, Utc};
    let Some(d) = Utc.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    let y = d.year();
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else {
        format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.abs())
    };
    format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        d.month(),
        d.day(),
        d.hour(),
        d.minute(),
        d.second(),
        ms.rem_euclid(1000)
    )
}

/// `.toISOString().replace('.000Z', 'Z')`.
pub fn iso_from_ms_z(ms: i64) -> String {
    iso_from_ms(ms).replacen(".000Z", "Z", 1)
}

/// `String(v)` of a JSON value, as JavaScript shows it.
pub fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        // every JSON number is a double in JavaScript: 2^53 + 1 shows as 9007199254740992
        Value::Number(n) => jsutil::number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// JavaScript truthiness of a JSON value.
pub fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// An array index key (`"0"`, `"17"`): JavaScript lists these first, in number order, whatever the insertion order.
pub fn is_index_key(k: &str) -> bool {
    !k.is_empty()
        && k.bytes().all(|b| b.is_ascii_digit())
        && (k == "0" || !k.starts_with('0'))
        && k.parse::<u64>().is_ok_and(|n| n <= 4_294_967_294)
}

/// The keys of an object in the order JavaScript lists them: index keys by number, then the rest as inserted.
pub fn js_key_order<V>(m: Vec<(String, V)>) -> Vec<(String, V)> {
    let (mut idx, rest): (Vec<_>, Vec<_>) = m.into_iter().partition(|(k, _)| is_index_key(k));
    idx.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
    idx.into_iter().chain(rest).collect()
}

/// `sortKeys` of `src/db.ts`: keys by `localeCompare`, then JavaScript's own object order (index keys first).
pub fn sort_keys(r: &AdifRecord) -> AdifRecord {
    let mut v: Vec<(String, String)> = r.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    v.sort_by(|a, b| locale_compare(&a.0, &b.0));
    js_key_order(v).into_iter().collect()
}

/// A JSON object of text, as `JSON.stringify` writes it.
pub fn record_json(r: &AdifRecord) -> String {
    crate::jsutil::to_json(r).unwrap_or_else(|_| "{}".into())
}

/// What `new Date(text)` makes of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsDate {
    /// A moment, in milliseconds since the epoch.
    Ms(i64),
    /// Certainly not a date (an empty text).
    Invalid,
    /// Not the ISO form JavaScript reads strictly: its looser reader may take it, and this one does not copy that.
    Unsupported,
}

/// `new Date(text)` for the ISO forms (`2025-06-14`, `2025-06-14T12:30`, with seconds, milliseconds, `Z` or an offset;
/// a date-time with no zone is in the server's time zone, a date alone is UTC).
pub fn parse_js_date(text: &str, tz: Option<&str>) -> JsDate {
    use chrono::{LocalResult, NaiveDate, TimeZone};
    let t = text;
    if jsutil::trim(t).is_empty() {
        return JsDate::Invalid;
    }
    let b = t.as_bytes();
    let dig = |i: usize, n: usize| -> Option<u32> {
        let s = b.get(i..i + n)?;
        if s.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(s).ok()?.parse().ok()
        } else {
            None
        }
    };
    let unsupported = JsDate::Unsupported;
    let (Some(y), true, Some(mo), true, Some(d)) = (
        dig(0, 4),
        b.get(4) == Some(&b'-'),
        dig(5, 2),
        b.get(7) == Some(&b'-'),
        dig(8, 2),
    ) else {
        return unsupported;
    };
    let Some(date) = NaiveDate::from_ymd_opt(y as i32, mo, d) else {
        return unsupported;
    };
    if b.len() == 10 {
        return JsDate::Ms(
            date.and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis(),
        );
    }
    if b.get(10) != Some(&b'T') {
        return unsupported;
    }
    let (Some(h), true, Some(mi)) = (dig(11, 2), b.get(13) == Some(&b':'), dig(14, 2)) else {
        return unsupported;
    };
    let mut i = 16;
    let (mut s, mut ms) = (0u32, 0u32);
    if b.get(i) == Some(&b':') {
        let Some(x) = dig(i + 1, 2) else {
            return unsupported;
        };
        s = x;
        i += 3;
        if b.get(i) == Some(&b'.') {
            let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if !(1..=3).contains(&n) {
                return unsupported;
            }
            let frac = dig(i + 1, n).unwrap_or(0);
            ms = frac * 10u32.pow(3 - n as u32);
            i += 1 + n;
        }
    }
    if h > 23 || mi > 59 || s > 59 {
        return unsupported;
    }
    let naive = date.and_hms_milli_opt(h, mi, s, ms).unwrap();
    let rest = &t[i..];
    // a local time far ahead depends on rules the zone data does not hold: JavaScript's answer is not copied
    if y >= 2100 && !rest.starts_with(['Z', '+', '-']) {
        return unsupported;
    }
    let offset_ms = match rest {
        "Z" => Some(0i64),
        "" => None,
        _ => {
            let rb = rest.as_bytes();
            if rb.len() == 6
                && (rb[0] == b'+' || rb[0] == b'-')
                && rb[3] == b':'
                && rb[1..3].iter().all(u8::is_ascii_digit)
                && rb[4..6].iter().all(u8::is_ascii_digit)
            {
                let (oh, om): (i64, i64) = (
                    rest[1..3].parse().unwrap_or(99),
                    rest[4..6].parse().unwrap_or(99),
                );
                if oh > 23 || om > 59 {
                    return unsupported;
                }
                let v = (oh * 60 + om) * 60_000;
                Some(if rb[0] == b'-' { -v } else { v })
            } else {
                return unsupported;
            }
        }
    };
    match offset_ms {
        Some(o) => JsDate::Ms(naive.and_utc().timestamp_millis() - o),
        None => {
            // local time of the server's zone; a moment that does not exist or happens twice is left to JavaScript
            let zone = crate::stations::date_zone(tz);
            match zone.from_local_datetime(&naive) {
                LocalResult::Single(x) => JsDate::Ms(x.timestamp_millis()),
                _ => unsupported,
            }
        }
    }
}

// ── What the log checks on the way in ─────────────────────────────────────────────────────────────────────────────

/// `/^[A-R]{2}\d{2}([A-X]{2}(\d{2})?)?$/i`: a 4, 6 or 8 character locator.
pub fn grid_ok(g: &str) -> bool {
    let b = g.as_bytes();
    let up = |i: usize, hi: u8| {
        b.get(i)
            .is_some_and(|c| (b'A'..=hi).contains(&c.to_ascii_uppercase()))
    };
    let d = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    if !(b.len() == 4 || b.len() == 6 || b.len() == 8)
        || !(up(0, b'R') && up(1, b'R') && d(2) && d(3))
    {
        return false;
    }
    if b.len() >= 6 && !(up(4, b'X') && up(5, b'X')) {
        return false;
    }
    b.len() != 8 || (d(6) && d(7))
}

/// `/^[A-Z0-9]{1,3}$/i`.
pub fn state_ok(s: &str) -> bool {
    (1..=3).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// `/^[A-Z0-9-]{2,12}$/`.
pub fn mode_ok(m: &str) -> bool {
    (2..=12).contains(&m.len())
        && m.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-')
}

/// Power as typed (`"100"`, `"100 W"`): watts for TX_PWR, `""` for none. Err with the words `src/db.ts` throws.
pub fn watts(text: &str) -> Result<String, String> {
    let mut t = jsutil::trim(text).to_string();
    // .replace(/\s*w(atts?)?$/i, '')
    let lower = t.to_lowercase();
    for tail in ["watts", "watt", "w"] {
        if lower.ends_with(tail) {
            t.truncate(t.len() - tail.len());
            t = jsutil::trim_end(&t).to_string();
            break;
        }
    }
    let t = t.replacen(',', ".", 1);
    if t.is_empty() {
        return Ok(String::new());
    }
    let numeric = {
        let (int, frac) = match t.split_once('.') {
            Some((i, f)) => (i, Some(f)),
            None => (t.as_str(), None),
        };
        !int.is_empty()
            && int.bytes().all(|c| c.is_ascii_digit())
            && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()))
    };
    let n = if numeric {
        jsutil::number(&t)
    } else {
        f64::NAN
    };
    if !numeric || n.is_nan() || n <= 0.0 || n > 2000.0 {
        return Err("power: watts, for example 100".into());
    }
    Ok(jsutil::number_to_string(n))
}

// ── Matching ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// Mode as two loggers may write it: USB, LSB and SSB are one.
pub fn mode_key(mode: &str, submode: &str) -> String {
    let m = mode.to_uppercase();
    if m == "SSB" || m == "USB" || m == "LSB" {
        "SSB".into()
    } else {
        format!("{m}/{}", submode.to_uppercase())
    }
}

/// FT4 as LoTW writes it (the mode) and as ADIF does (a submode of MFSK) are one: the key of either.
pub fn adif_mode_key(mode: &str, submode: &str) -> String {
    let m = adif_mode(mode, Some(submode));
    mode_key(&m.mode, m.submode.as_deref().unwrap_or(""))
}

// ── Fields ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Fields a LoTW confirmation (QSL_RCVD=Y) decides: what the other station certified.
const LOTW_WINS: [&str; 8] = [
    "DXCC", "COUNTRY", "STATE", "CQZ", "ITUZ", "CNTY", "QSL_RCVD", "QSLRDATE",
];

fn first_four_upper(s: &str) -> String {
    let u: Vec<u16> = s.encode_utf16().take(4).collect();
    String::from_utf16_lossy(&u).to_uppercase()
}

/// Put a LoTW confirmation's certified fields over a merged record (the grid only when it names another square).
pub fn apply_lotw_qsl(merged: &mut AdifRecord, qsl: &AdifRecord) {
    for k in LOTW_WINS {
        if let Some(v) = qsl
            .get(k)
            .map(|v| jsutil::trim(v))
            .filter(|v| !v.is_empty())
        {
            merged.insert(k.to_string(), v.to_string());
        }
    }
    if let Some(g) = qsl
        .get("GRIDSQUARE")
        .map(|v| jsutil::trim(v))
        .filter(|v| !v.is_empty())
        && merged
            .get("GRIDSQUARE")
            .is_none_or(|m| m.is_empty() || first_four_upper(m) != first_four_upper(g))
    {
        merged.insert("GRIDSQUARE".into(), g.to_string());
    }
}

/// Fields stamped from the profile when the QSO was logged; they never follow a later profile change.
const STAMPED: [&str; 2] = ["MY_RIG", "MY_ANTENNA"];

fn falsy(rec: &AdifRecord, k: &str) -> bool {
    rec.get(k).is_none_or(String::is_empty)
}

/// `keepStamped`: the station's fresh defaults, except that the rig and antenna stamped when the QSO was logged stay.
pub fn keep_stamped(old: &AdifRecord, fresh: AdifRecord, rec: &AdifRecord) -> AdifRecord {
    let stamped = !old.is_empty();
    let mut out = fresh;
    for k in STAMPED {
        if !falsy(rec, k) {
            out.shift_remove(k);
        } else if !falsy(old, k) {
            out.insert(k.to_string(), old[k].clone());
        } else if stamped {
            out.shift_remove(k);
        }
    }
    out
}

/// `defaultsFor`: what the station fills in where the record has nothing. `antenna(station antenna, band)` is
/// `antennaForBand` (None: no antenna fits).
pub fn defaults_for(
    rec: &AdifRecord,
    st: Option<&Station>,
    antenna: &mut dyn FnMut(&str, &str) -> Option<String>,
) -> AdifRecord {
    let mut out = AdifRecord::new();
    if let Some(st) = st {
        for (k, v) in station_defaults(st) {
            if falsy(rec, &k) {
                out.insert(k, v);
            }
        }
    }
    if let Some(a) = out.get("MY_ANTENNA").filter(|a| !a.is_empty()).cloned() {
        match antenna(&a, rec.get("BAND").map(String::as_str).unwrap_or("")) {
            None => {
                out.shift_remove("MY_ANTENNA");
            }
            Some(a) => {
                out.insert("MY_ANTENNA".into(), a);
            }
        }
    }
    out
}

/// Nothing in the record itself keeps it off LoTW.
pub fn may_upload(rec: &AdifRecord, st: Option<&Station>, now_ms: i64) -> bool {
    if rec.get("APP_W1GIV_BUSTED").map(String::as_str) == Some("Y") {
        return false;
    }
    let mut full = AdifRecord::new();
    if let Some(st) = st {
        full.insert("STATION_CALLSIGN".into(), st.callsign.clone());
    }
    for (k, v) in rec {
        full.insert(k.clone(), v.clone());
    }
    upload_problem(&full, now_ms).is_none()
}

/// `statusFor`: the LoTW status a QSO starts with.
pub fn status_for(wanted: &str, st: Option<&Station>, rec: &AdifRecord, now_ms: i64) -> String {
    if wanted != "new" {
        return wanted.to_string();
    }
    match st {
        Some(s) if s.upload && !s.archive && may_upload(rec, Some(s), now_ms) => "new".into(),
        _ => "not_for_upload".into(),
    }
}

/// The key LoTW's copy of a contact is kept under (`lotwKey` of `src/lotw/report.ts`).
pub fn lotw_key(r: &AdifRecord) -> String {
    let g = |k: &str| r.get(k).map(String::as_str);
    let pad = |s: &str| {
        let mut t = s.to_string();
        while t.encode_utf16().count() < 6 {
            t.push('0');
        }
        t
    };
    [
        g("APP_LOTW_OWNCALL")
            .or(g("STATION_CALLSIGN"))
            .unwrap_or("")
            .to_uppercase(),
        g("CALL").unwrap_or("").to_uppercase(),
        g("BAND").unwrap_or("").to_uppercase(),
        g("APP_LOTW_MODEGROUP")
            .or(g("MODE"))
            .unwrap_or("")
            .to_uppercase(),
        g("QSO_DATE").unwrap_or("").to_string(),
        pad(g("TIME_ON").unwrap_or("")),
    ]
    .join("|")
}

/// Whether the profile is a mobile one (its QSOs carry their own grid).
pub fn is_mobile(s: &Station) -> bool {
    s.kind == StationKind::Mobile
}

/// The ADIF timestamp of a record, as `core()` reads it (for callers that only need the time).
pub fn ts_of(rec: &AdifRecord) -> Option<String> {
    adif_timestamp(
        rec.get("QSO_DATE").map(String::as_str),
        rec.get("TIME_ON").map(String::as_str),
    )
}

/// `core(rec)`'s band, call and time all present.
pub fn usable(rec: &AdifRecord) -> bool {
    core(rec).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adif::record;

    #[test]
    fn keys_sort_like_javascript() {
        let r = record([
            ("b", "1"),
            ("10", "x"),
            ("A_B", "2"),
            ("AB", "3"),
            ("2", "y"),
            ("A1", "4"),
        ]);
        let keys: Vec<_> = sort_keys(&r).keys().cloned().collect();
        assert_eq!(keys, ["2", "10", "A_B", "A1", "AB", "b"]);
    }

    #[test]
    fn power_text() {
        assert_eq!(watts("100"), Ok("100".into()));
        assert_eq!(watts(" 5 W "), Ok("5".into()));
        assert_eq!(watts("1,5 watts"), Ok("1.5".into()));
        assert_eq!(watts(""), Ok(String::new()));
        assert!(watts("0").is_err());
        assert!(watts("2001").is_err());
        assert!(watts("abc").is_err());
        assert_eq!(watts("0100.50"), Ok("100.5".into()));
    }

    #[test]
    fn dates_in_iso_form() {
        assert_eq!(
            parse_js_date("2025-06-14T12:30:00Z", None),
            JsDate::Ms(1_749_904_200_000)
        );
        assert_eq!(
            parse_js_date("2025-06-14", None),
            JsDate::Ms(1_749_859_200_000)
        );
        assert_eq!(
            parse_js_date("2025-06-14T12:30", Some("America/Denver")),
            JsDate::Ms(1_749_925_800_000)
        );
        assert_eq!(parse_js_date("", None), JsDate::Invalid);
        assert_eq!(parse_js_date("June 14", None), JsDate::Unsupported);
        assert_eq!(parse_js_date("2025-02-30", None), JsDate::Unsupported);
        assert_eq!(iso_from_ms(1_749_904_200_123), "2025-06-14T12:30:00.123Z");
    }

    /// Every case here was read from Node 24 on Linux: `Date` local times follow the default zone, `localDay` follows
    /// `Intl.DateTimeFormat({ timeZone })`.
    #[test]
    fn local_times_follow_the_zone_as_node_does() {
        let at = |tz: Option<&str>| parse_js_date("2024-07-15T03:30", tz);
        let denver = JsDate::Ms(1_721_035_800_000); // 09:30Z
        let utc = JsDate::Ms(1_721_014_200_000);
        assert_eq!(at(Some("America/Denver")), denver);
        assert_eq!(at(Some(":America/Denver")), denver);
        assert_eq!(at(Some("US/Mountain")), denver);
        // another letter case is no name to the process's own zone: UTC (the Intl formatter takes it, the Date does not)
        assert_eq!(at(Some("america/denver")), utc);
        assert_eq!(at(Some("garbage")), utc);
        assert_eq!(at(None), utc);
        assert_eq!(at(Some("EST5EDT")), JsDate::Ms(1_721_028_600_000));
    }

    #[test]
    fn a_local_time_far_ahead_is_left_to_javascript() {
        assert_eq!(
            parse_js_date("2100-01-01T00:00", Some("America/Denver")),
            JsDate::Unsupported
        );
        assert_eq!(
            parse_js_date("2100-01-01T00:00Z", None),
            JsDate::Ms(4_102_444_800_000)
        );
    }

    #[test]
    fn json_numbers_are_doubles() {
        let n = |t: &str| js_string(&serde_json::from_str::<Value>(t).unwrap());
        assert_eq!(n("9007199254740993"), "9007199254740992");
        assert_eq!(n("18446744073709551615"), "18446744073709552000");
        assert_eq!(n("-9223372036854775808"), "-9223372036854776000");
        assert_eq!(n("1e21"), "1e+21");
        assert_eq!(n("-0"), "0");
        assert_eq!(n("14.074"), "14.074");
        assert_eq!(n("0.1e-6"), "1e-7");
        // a float that only reads back right with exact parsing
        assert_eq!(n("2.2250738585072014e-308"), "2.2250738585072014e-308");
        assert_eq!(n("7.2057594037927933e16"), "72057594037927940");
    }

    #[test]
    fn watts_use_the_javascript_white_space() {
        // \s does not match U+0085 and does match U+00A0 and U+FEFF
        assert!(watts("5\u{85}w").is_err());
        assert_eq!(watts("5\u{a0}W").unwrap(), "5");
        assert_eq!(watts("5\u{feff}watts").unwrap(), "5");
    }

    #[test]
    fn grids() {
        for g in ["DM79", "dm79wa", "DM79wa12", "AA00"] {
            assert!(grid_ok(g), "{g}");
        }
        for g in ["DM7", "DM79w", "DM79ya", "SS00", "DM79wa1", "DM79waxx"] {
            assert!(!grid_ok(g), "{g}");
        }
    }
}
