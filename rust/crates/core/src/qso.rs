//! Normalising a QSO and deciding whether two records are the same contact.
//!
//! Two records match the way LoTW matches a QSL: same station worked, same band, same mode group, and start times
//! within 30 minutes of each other.

use crate::adif::{AdifRecord, adif_timestamp, timestamp_ms};
use crate::jsutil;
use serde::Serialize;

/// The LoTW mode groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ModeGroup {
    Cw,
    Phone,
    Data,
    Image,
}

impl ModeGroup {
    pub fn as_str(self) -> &'static str {
        match self {
            ModeGroup::Cw => "CW",
            ModeGroup::Phone => "PHONE",
            ModeGroup::Data => "DATA",
            ModeGroup::Image => "IMAGE",
        }
    }
}

const PHONE: [&str; 12] = [
    "SSB",
    "USB",
    "LSB",
    "AM",
    "FM",
    "DIGITALVOICE",
    "DV",
    "C4FM",
    "DMR",
    "DSTAR",
    "FREEDV",
    "PHONE",
];
const IMAGE: [&str; 4] = ["SSTV", "ATV", "FAX", "IMAGE"];

/// The mode group of a mode and submode.
pub fn mode_group(mode: Option<&str>, submode: Option<&str>) -> ModeGroup {
    let m = jsutil::trim(mode.unwrap_or("")).to_uppercase();
    let s = jsutil::trim(submode.unwrap_or("")).to_uppercase();
    if m == "CW" {
        ModeGroup::Cw
    } else if PHONE.contains(&m.as_str()) || PHONE.contains(&s.as_str()) {
        ModeGroup::Phone
    } else if IMAGE.contains(&m.as_str()) {
        ModeGroup::Image
    } else {
        ModeGroup::Data
    }
}

/// Two contacts with the same call, band and mode group this far apart (ms) are the same one.
pub const MATCH_WINDOW_MS: i64 = 30 * 60 * 1000;

/// A QSO reduced to what matching needs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QsoCore {
    pub call: String,
    pub band: String,
    pub mode: String,
    pub submode: String,
    /// `APP_LOTW_MODEGROUP` as LoTW wrote it (any text), else the group worked out from mode and submode.
    #[serde(rename = "modeGroup")]
    pub mode_group: String,
    pub ts: String,
    #[serde(rename = "qsoDate")]
    pub qso_date: String,
    #[serde(rename = "timeOn")]
    pub time_on: String,
}

fn get<'a>(rec: &'a AdifRecord, k: &str) -> Option<&'a str> {
    rec.get(k).map(String::as_str)
}

/// The QSO's matching fields, or None when it has no call, no usable time or no band.
pub fn core(rec: &AdifRecord) -> Option<QsoCore> {
    let call = jsutil::trim(get(rec, "CALL").unwrap_or("")).to_uppercase();
    let ts = adif_timestamp(get(rec, "QSO_DATE"), get(rec, "TIME_ON"));
    // BAND wins when present, even if empty (`??`, not `||`)
    let band = match get(rec, "BAND") {
        Some(b) => b.to_string(),
        None => band_from_freq(get(rec, "FREQ")).unwrap_or("").to_string(),
    };
    let band = jsutil::trim(&band).to_uppercase();
    let ts = ts?;
    if call.is_empty() || band.is_empty() {
        return None;
    }
    let mode = jsutil::trim(get(rec, "MODE").unwrap_or("")).to_uppercase();
    let submode = jsutil::trim(get(rec, "SUBMODE").unwrap_or("")).to_uppercase();
    let mut time_on = jsutil::trim(get(rec, "TIME_ON").unwrap_or("")).to_string();
    while time_on.chars().count() < 6 {
        time_on.push('0');
    }
    // these are columns of the log: half a character is stored as U+FFFD there
    let clean = |s: String| match jsutil::unhalf(&s) {
        std::borrow::Cow::Borrowed(_) => s,
        std::borrow::Cow::Owned(o) => o,
    };
    let (call, band, mode, submode) = (clean(call), clean(band), clean(mode), clean(submode));
    let time_on = clean(time_on);
    Some(QsoCore {
        mode_group: get(rec, "APP_LOTW_MODEGROUP")
            .map(|g| clean(g.to_string()))
            .unwrap_or_else(|| mode_group(Some(&mode), Some(&submode)).as_str().to_string()),
        call,
        band,
        mode,
        submode,
        ts,
        qso_date: clean(jsutil::trim(get(rec, "QSO_DATE").unwrap_or("")).to_string()),
        time_on,
    })
}

/// LoTW's rule for the same contact: same call, band and mode group, within 30 minutes.
pub fn same_contact(a: &QsoCore, b: &QsoCore) -> bool {
    match (timestamp_ms(&a.ts), timestamp_ms(&b.ts)) {
        (Some(x), Some(y)) => {
            a.call == b.call
                && a.band == b.band
                && a.mode_group == b.mode_group
                && (x - y).abs() <= MATCH_WINDOW_MS
        }
        _ => false,
    }
}

/// ADIF `MODE` and optional `SUBMODE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdifMode {
    #[serde(rename = "MODE")]
    pub mode: String,
    #[serde(rename = "SUBMODE", skip_serializing_if = "Option::is_none")]
    pub submode: Option<String>,
}

/// Names people and radios use that ADIF files under another mode.
fn submode_of(m: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match m {
        "USB" => ("SSB", Some("USB")),
        "LSB" => ("SSB", Some("LSB")),
        "PHONE" => ("SSB", None),
        "FT4" => ("MFSK", Some("FT4")),
        "JS8" => ("MFSK", Some("JS8")),
        "Q65" => ("MFSK", Some("Q65")),
        "FST4" => ("MFSK", Some("FST4")),
        "PSK31" => ("PSK", Some("PSK31")),
        "PSK63" => ("PSK", Some("PSK63")),
        "C4FM" => ("DIGITALVOICE", Some("C4FM")),
        "DMR" => ("DIGITALVOICE", Some("DMR")),
        "DSTAR" | "D-STAR" => ("DIGITALVOICE", Some("DSTAR")),
        "FREEDV" => ("DIGITALVOICE", Some("FREEDV")),
        _ => return None,
    })
}

/// ADIF MODE and SUBMODE for a mode as typed or picked: FT4 is MFSK / FT4, USB is SSB / USB, FT8 stands alone.
pub fn adif_mode(mode: &str, submode: Option<&str>) -> AdifMode {
    let m = jsutil::trim(mode).to_uppercase();
    let s = jsutil::trim(submode.unwrap_or("")).to_uppercase();
    if !s.is_empty() {
        return AdifMode {
            mode: m,
            submode: Some(s),
        };
    }
    match submode_of(&m) {
        Some((mode, sub)) => AdifMode {
            mode: mode.to_string(),
            submode: sub.map(str::to_string),
        },
        None => AdifMode {
            mode: m,
            submode: None,
        },
    }
}

/// The ADIF 3.1 band table, `(low MHz, high MHz, band)` (8 m, 5 m and 4 m are not US amateur bands, but QSOs made
/// abroad still need their band).
pub const BANDS: [(f64, f64, &str); 28] = [
    (0.1357, 0.1378, "2190M"),
    (0.472, 0.479, "630M"),
    (1.8, 2.0, "160M"),
    (3.5, 4.0, "80M"),
    (5.06, 5.45, "60M"),
    (7.0, 7.3, "40M"),
    (10.1, 10.15, "30M"),
    (14.0, 14.35, "20M"),
    (18.068, 18.168, "17M"),
    (21.0, 21.45, "15M"),
    (24.89, 24.99, "12M"),
    (28.0, 29.7, "10M"),
    (40.0, 45.0, "8M"),
    (50.0, 54.0, "6M"),
    (54.000001, 69.9, "5M"),
    (70.0, 71.0, "4M"),
    (144.0, 148.0, "2M"),
    (222.0, 225.0, "1.25M"),
    (420.0, 450.0, "70CM"),
    (902.0, 928.0, "33CM"),
    (1240.0, 1300.0, "23CM"),
    (2300.0, 2450.0, "13CM"),
    (3300.0, 3500.0, "9CM"),
    (5650.0, 5925.0, "6CM"),
    (10000.0, 10500.0, "3CM"),
    (24000.0, 24250.0, "1.25CM"),
    (47000.0, 47200.0, "6MM"),
    (75500.0, 81000.0, "4MM"),
];

/// Band edges in MHz, e.g. `band_edges("40M") == Some((7.0, 7.3))`.
pub fn band_edges(band: &str) -> Option<(f64, f64)> {
    let b = band.to_uppercase();
    BANDS.iter().find(|x| x.2 == b).map(|x| (x.0, x.1))
}

/// The ADIF band of a frequency in MHz given as text, or None.
pub fn band_from_freq(freq: Option<&str>) -> Option<&'static str> {
    let text = freq.filter(|s| !s.is_empty())?;
    let f = jsutil::number(text);
    if !f.is_finite() {
        return None;
    }
    band_of_mhz(f)
}

/// The ADIF band of a frequency in MHz.
pub fn band_of_mhz(f: f64) -> Option<&'static str> {
    BANDS
        .iter()
        .find(|(lo, hi, _)| f >= *lo && f <= *hi)
        .map(|b| b.2)
}

/// A QSO may be dated this far ahead of the server's clock (another clock running fast), no more.
pub const FUTURE_MS: i64 = 10 * 60_000;

/// A callsign as it may be logged: W1AW, W1AW/M, VP2E/W1AW.
pub fn is_call(c: &str) -> bool {
    let ok_chars = (3..=20).contains(&c.len())
        && c.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/');
    ok_chars
        && c.bytes().any(|b| b.is_ascii_digit())
        && c.bytes().any(|b| b.is_ascii_uppercase())
        && !(c.starts_with('/') || c.contains("//") || c.ends_with('/'))
}

/// Why a QSO must not go to LoTW, which keeps what it is sent for good: what the log form refuses, for the QSOs that
/// came in some other way (an import, the API). None when it is fine. The record includes the station's defaults.
/// `now_ms` is the clock, in milliseconds since the epoch.
pub fn upload_problem(rec: &AdifRecord, now_ms: i64) -> Option<String> {
    let Some(c) = core(rec) else {
        return Some("Its call, band, date or time is missing.".into());
    };
    if !is_call(&c.call) {
        return Some(format!("{} is not a callsign.", c.call));
    }
    if let Some(own) = rec.get("STATION_CALLSIGN").filter(|s| !s.is_empty())
        && crate::stations::base_call(own) == crate::stations::base_call(&c.call)
    {
        return Some(format!("{} is your own call.", c.call));
    }
    if band_edges(&c.band).is_none() {
        return Some(format!("{} is not an amateur band.", c.band));
    }
    // some loggers write 0 for a frequency they do not know
    let freq = jsutil::trim(rec.get("FREQ").map(String::as_str).unwrap_or(""));
    if !freq.is_empty()
        && jsutil::number(freq) != 0.0
        && let Some(b) = band_from_freq(Some(freq))
        && b != c.band
    {
        return Some(format!("{freq} MHz is not on {}.", c.band.to_lowercase()));
    }
    let mode_ok = (2..=12).contains(&c.mode.len())
        && c.mode
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-');
    if !mode_ok {
        return Some("It has no mode.".into());
    }
    if timestamp_ms(&c.ts).is_some_and(|t| t > now_ms + FUTURE_MS) {
        return Some("Its date is in the future.".into());
    }
    if c.ts.as_str() < "1945" {
        return Some("Its date is before 1945.".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adif::record;

    #[test]
    fn bands_and_mode_groups() {
        assert_eq!(band_from_freq(Some("7.074")), Some("40M"));
        assert_eq!(band_from_freq(Some("146.52")), Some("2M"));
        assert_eq!(mode_group(Some("MFSK"), Some("FT4")), ModeGroup::Data);
        assert_eq!(mode_group(Some("SSB"), None), ModeGroup::Phone);
        assert_eq!(mode_group(Some("CW"), None), ModeGroup::Cw);
    }

    /// "1é", "7½" and "€14" once cut a character in two (a panic in the middle of an import).
    #[test]
    fn text_that_is_not_ascii_is_no_frequency() {
        for f in ["1é", "7½", "€14", "14.074é", "é"] {
            assert_eq!(band_from_freq(Some(f)), None, "{f}");
            let mut r = record([
                ("CALL", "K1ABC"),
                ("QSO_DATE", "20240715"),
                ("TIME_ON", "120000"),
                ("BAND", "20M"),
                ("MODE", "FT8"),
                ("STATION_CALLSIGN", "N0CALL"),
            ]);
            r.insert("FREQ".into(), f.into());
            let _ = upload_problem(&r, 1_721_044_800_000);
        }
    }

    #[test]
    fn bands_beyond_23cm_and_8_5_4_m() {
        let got: Vec<_> = [
            "40.68", "60.1", "70.2", "2304.1", "3400.1", "5760.1", "10368.1", "24192.1",
        ]
        .iter()
        .map(|f| band_from_freq(Some(f)))
        .collect();
        assert_eq!(
            got,
            ["8M", "5M", "4M", "13CM", "9CM", "6CM", "3CM", "1.25CM"].map(Some)
        );
        assert_eq!(band_from_freq(Some("54")), Some("6M"));
        assert_eq!(band_from_freq(Some("")), None);
        assert_eq!(band_from_freq(None), None);
        assert_eq!(band_from_freq(Some("abc")), None);
        assert_eq!(band_from_freq(Some("100")), None);
        assert_eq!(band_edges("40m"), Some((7.0, 7.3)));
        assert_eq!(band_edges("nope"), None);
    }

    #[test]
    fn core_and_same_contact() {
        let a = core(&record([
            ("CALL", " k1abc "),
            ("QSO_DATE", "20250101"),
            ("TIME_ON", "1200"),
            ("FREQ", "14.074"),
            ("MODE", "ft8"),
        ]))
        .unwrap();
        assert_eq!(
            (
                a.call.as_str(),
                a.band.as_str(),
                a.mode_group.as_str(),
                a.time_on.as_str(),
                a.ts.as_str()
            ),
            ("K1ABC", "20M", "DATA", "120000", "2025-01-01T12:00:00Z")
        );
        let b = core(&record([
            ("CALL", "K1ABC"),
            ("QSO_DATE", "20250101"),
            ("TIME_ON", "123000"),
            ("BAND", "20m"),
            ("MODE", "FT4"),
        ]))
        .unwrap();
        assert!(same_contact(&a, &b), "30 minutes exactly still matches");
        let c = core(&record([
            ("CALL", "K1ABC"),
            ("QSO_DATE", "20250101"),
            ("TIME_ON", "123001"),
            ("BAND", "20m"),
        ]))
        .unwrap();
        assert!(!same_contact(&a, &c));
        let d = core(&record([
            ("CALL", "K1ABC"),
            ("QSO_DATE", "20250101"),
            ("TIME_ON", "1205"),
            ("BAND", "20m"),
            ("MODE", "SSB"),
        ]))
        .unwrap();
        assert!(!same_contact(&a, &d), "another mode group");
        assert!(
            core(&record([
                ("CALL", "K1ABC"),
                ("QSO_DATE", "20250101"),
                ("BAND", "")
            ]))
            .is_none(),
            "an empty BAND is no band"
        );
        assert!(core(&record([("QSO_DATE", "20250101"), ("BAND", "20M")])).is_none());
        // LoTW's own mode group is taken as it comes
        let e = core(&record([
            ("CALL", "K1ABC"),
            ("QSO_DATE", "20250101"),
            ("BAND", "20M"),
            ("MODE", "SSB"),
            ("APP_LOTW_MODEGROUP", "DATA"),
        ]))
        .unwrap();
        assert_eq!(e.mode_group, "DATA");
    }

    #[test]
    fn upload_problems() {
        let now = timestamp_ms("2025-06-01T00:00:00Z").unwrap();
        let ok = record([
            ("CALL", "K1ABC"),
            ("QSO_DATE", "20250101"),
            ("TIME_ON", "1200"),
            ("BAND", "20M"),
            ("MODE", "FT8"),
            ("STATION_CALLSIGN", "N0CALL"),
        ]);
        assert_eq!(upload_problem(&ok, now), None);
        let with = |k: &str, v: &str| {
            let mut r = ok.clone();
            r.insert(k.into(), v.into());
            r
        };
        assert_eq!(upload_problem(&with("CALL", "K1ABC/M"), now), None);
        assert_eq!(
            upload_problem(&with("CALL", "N0CALL/P"), now).unwrap(),
            "N0CALL/P is your own call."
        );
        assert_eq!(
            upload_problem(&with("CALL", "ABC"), now).unwrap(),
            "ABC is not a callsign."
        );
        assert_eq!(
            upload_problem(&with("BAND", "11M"), now).unwrap(),
            "11M is not an amateur band."
        );
        assert_eq!(
            upload_problem(&with("FREQ", "7.074"), now).unwrap(),
            "7.074 MHz is not on 20m."
        );
        assert_eq!(upload_problem(&with("FREQ", "0"), now), None);
        assert_eq!(
            upload_problem(&with("MODE", ""), now).unwrap(),
            "It has no mode."
        );
        assert_eq!(
            upload_problem(&with("QSO_DATE", "20250602"), now).unwrap(),
            "Its date is in the future."
        );
        assert_eq!(
            upload_problem(&with("QSO_DATE", "19440101"), now).unwrap(),
            "Its date is before 1945."
        );
        assert_eq!(
            upload_problem(&record([("CALL", "K1ABC")]), now).unwrap(),
            "Its call, band, date or time is missing."
        );
        assert!(
            is_call("VP2E/W1AW")
                && !is_call("/W1AW")
                && !is_call("W1//AW")
                && !is_call("W1AW/")
                && !is_call("ABCDEF")
                && !is_call("12345")
        );
    }

    #[test]
    fn adif_modes() {
        assert_eq!(
            adif_mode("usb", None),
            AdifMode {
                mode: "SSB".into(),
                submode: Some("USB".into())
            }
        );
        assert_eq!(
            adif_mode("phone", None),
            AdifMode {
                mode: "SSB".into(),
                submode: None
            }
        );
        assert_eq!(
            adif_mode("FT8", None),
            AdifMode {
                mode: "FT8".into(),
                submode: None
            }
        );
        assert_eq!(
            adif_mode("FT4", Some(" ")),
            AdifMode {
                mode: "MFSK".into(),
                submode: Some("FT4".into())
            }
        );
        assert_eq!(
            adif_mode("MFSK", Some("js8")),
            AdifMode {
                mode: "MFSK".into(),
                submode: Some("JS8".into())
            }
        );
        assert_eq!(
            serde_json::to_string(&adif_mode("phone", None)).unwrap(),
            r#"{"MODE":"SSB"}"#
        );
    }
}
