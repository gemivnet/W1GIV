//! Solar and propagation data from N0NBH (hamqsl.com/solarxml.php): parsing the feed and judging whether it is stale.
//! Ports `parseSolarXml` and `staleness` of `src/features/solar.ts`; fetching and the in-memory state are the server's.

use crate::jsutil::{self, Num};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};
use std::sync::LazyLock;

/// N0NBH updates every hour or so; its own timestamp this old means the feed itself has stopped (we still fetch it).
pub const STALE_MS: i64 = 6 * 3_600_000;

/// One band of the feed. `day` and `night` are written in the order the feed gave them (like the JavaScript object).
#[derive(Debug, Clone, PartialEq)]
pub struct SolarBand {
    pub band: String,
    pub times: Vec<(String, String)>,
}

impl Serialize for SolarBand {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("band".into(), Value::String(self.band.clone()));
        for (k, v) in &self.times {
            m.insert(k.clone(), Value::String(v.clone()));
        }
        m.serialize(s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SolarVhf {
    pub name: String,
    pub location: String,
    pub value: String,
}

/// The parsed feed, fields in the order the TypeScript server writes them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Solar {
    /// N0NBH's own timestamp as ISO, when it parses (the feed writes "08 Dec 2026 1222 GMT").
    pub updated: Option<String>,
    pub updated_text: String,
    pub sfi: Option<Num>,
    pub a: Option<Num>,
    pub k: Option<Num>,
    pub xray: String,
    pub sunspots: Option<Num>,
    pub solar_wind: Option<Num>,
    pub bz: Option<Num>,
    pub proton_flux: Option<Num>,
    pub electron_flux: Option<Num>,
    pub aurora: Option<Num>,
    pub geomag_field: String,
    pub signal_noise: String,
    pub muf: String,
    pub bands: Vec<SolarBand>,
    pub vhf: Vec<SolarVhf>,
    pub source: String,
}

fn tag(xml: &str, name: &str) -> String {
    // the first <name> and the nearest </name> after it: plain search, a pattern built per tag took most of the time
    let open = format!("<{name}>");
    xml.find(&open)
        .map(|i| &xml[i + open.len()..])
        .and_then(|rest| rest.find(&format!("</{name}>")).map(|j| &rest[..j]))
        .map(|v| jsutil::trim(v).to_string())
        .unwrap_or_default()
}

fn num(s: &str) -> Option<Num> {
    if s.is_empty() {
        return None;
    }
    let n = jsutil::number(s);
    n.is_finite().then_some(Num(n))
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Days from 1970-01-01 to the first of a month (month may be any integer: JavaScript's `Date.UTC` carries over).
fn days_to_month(year: i64, month0: i64) -> i64 {
    let y = year + month0.div_euclid(12);
    let m = month0.rem_euclid(12) + 1;
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn n0nbh_time(s: &str) -> Option<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?-u:(\d{1,2}) (\w{3}) (\d{4}) (\d{2})(\d{2}) GMT)$").unwrap()
    });
    let m = RE.captures(s)?;
    let mon = MONTHS.iter().position(|x| *x == m[2].to_lowercase())? as i64;
    let mut year: i64 = m[3].parse().ok()?;
    if year <= 99 {
        // Date.UTC reads years 0 to 99 as 1900 to 1999
        year += 1900;
    }
    let (d, h, mi): (i64, i64, i64) = (m[1].parse().ok()?, m[4].parse().ok()?, m[5].parse().ok()?);
    let ms = (days_to_month(year, mon) + d - 1) * 86_400_000 + h * 3_600_000 + mi * 60_000;
    Some(crate::log::iso_from_ms(ms))
}

/// Parse N0NBH's solarxml. An error when the text is not that feed.
pub fn parse_solar_xml(xml: &str) -> Result<Solar, String> {
    static BAND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<band name="([^"]+)" time="(day|night)">([^<]*)</band>"#).unwrap()
    });
    static VHF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<phenomenon name="([^"]+)" location="([^"]+)">([^<]*)</phenomenon>"#).unwrap()
    });
    if !xml.contains("<solardata>") {
        return Err("not an N0NBH solar feed".into());
    }
    let mut bands: Vec<SolarBand> = vec![];
    for m in BAND.captures_iter(xml) {
        let i = match bands.iter().position(|b| b.band == m[1]) {
            Some(i) => i,
            None => {
                bands.push(SolarBand {
                    band: m[1].to_string(),
                    times: vec![],
                });
                bands.len() - 1
            }
        };
        let v = jsutil::trim(&m[3]).to_string();
        match bands[i].times.iter_mut().find(|(k, _)| *k == m[2]) {
            Some(t) => t.1 = v,
            None => bands[i].times.push((m[2].to_string(), v)),
        }
    }
    let vhf = VHF
        .captures_iter(xml)
        .map(|m| SolarVhf {
            name: m[1].to_string(),
            location: m[2].to_string(),
            value: jsutil::trim(&m[3]).to_string(),
        })
        .collect();
    let updated_text = tag(xml, "updated");
    Ok(Solar {
        updated: n0nbh_time(&updated_text),
        updated_text,
        sfi: num(&tag(xml, "solarflux")),
        a: num(&tag(xml, "aindex")),
        k: num(&tag(xml, "kindex")),
        xray: tag(xml, "xray"),
        sunspots: num(&tag(xml, "sunspots")),
        solar_wind: num(&tag(xml, "solarwind")),
        bz: num(&tag(xml, "magneticfield")),
        proton_flux: num(&tag(xml, "protonflux")),
        // sic: N0NBH's tag name
        electron_flux: num(&tag(xml, "electonflux")),
        aurora: num(&tag(xml, "aurora")),
        geomag_field: tag(xml, "geomagfield"),
        signal_noise: tag(xml, "signalnoise"),
        muf: tag(xml, "muf"),
        bands,
        vhf,
        source: "N0NBH, hamqsl.com".into(),
    })
}

/// Why the data is old, or None: N0NBH's own timestamp is over `STALE_MS` old (or unreadable).
pub fn staleness(updated: Option<&str>, updated_text: &str, now_ms: i64) -> Option<String> {
    let Some(u) = updated else {
        return Some(format!(
            "N0NBH gives no readable update time (\"{updated_text}\")"
        ));
    };
    let t = crate::adif::iso_ms(u)?;
    let h = (now_ms - t).div_euclid(3_600_000);
    (now_ms - t > STALE_MS)
        .then(|| format!("N0NBH has not updated its data for {h} hours (last {updated_text})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<?xml version="1.0"?><solar><solardata>
<source url="x">N0NBH</source><updated> 08 Dec 2026 1222 GMT </updated><solarflux>142</solarflux><aindex>5</aindex>
<kindex>2</kindex><xray>B4.5</xray><sunspots>88</sunspots><solarwind>412.5</solarwind><magneticfield>-1.2</magneticfield>
<protonflux>0.5</protonflux><electonflux>1200</electonflux><aurora>3</aurora><geomagfield>QUIET</geomagfield>
<signalnoise>S0-S1</signalnoise><muf>21.4</muf>
<calculatedconditions>
<band name="80m-40m" time="night">Good</band><band name="80m-40m" time="day">Fair</band>
<band name="20m" time="day"> Good </band>
</calculatedconditions><calculatedvhfconditions>
<phenomenon name="vhf-aurora" location="northern_hemi">Band Closed</phenomenon>
</calculatedvhfconditions></solardata></solar>"#;

    #[test]
    fn parses_like_the_typescript() {
        let s = parse_solar_xml(FEED).unwrap();
        assert_eq!(s.updated.as_deref(), Some("2026-12-08T12:22:00.000Z"));
        assert_eq!(s.updated_text, "08 Dec 2026 1222 GMT");
        assert_eq!(s.sfi, Some(Num(142.0)));
        assert_eq!(s.bz, Some(Num(-1.2)));
        assert_eq!(s.electron_flux, Some(Num(1200.0)));
        let j = jsutil::to_json(&s).unwrap();
        // night was written first, so night comes first
        assert!(
            j.contains(r#"{"band":"80m-40m","night":"Good","day":"Fair"}"#),
            "{j}"
        );
        assert!(j.contains(
            r#""vhf":[{"name":"vhf-aurora","location":"northern_hemi","value":"Band Closed"}]"#
        ));
        assert!(j.starts_with(r#"{"updated":"2026-12-08T12:22:00.000Z","updatedText":"08 Dec 2026 1222 GMT","sfi":142,"a":5,"k":2,"xray":"B4.5""#));
    }

    #[test]
    fn not_the_feed_and_odd_values() {
        assert_eq!(
            parse_solar_xml("<html/>").unwrap_err(),
            "not an N0NBH solar feed"
        );
        let s = parse_solar_xml("<solardata><solarflux>x</solarflux><aindex></aindex><updated>soon</updated></solardata>").unwrap();
        assert_eq!((s.sfi, s.a, s.updated), (None, None, None));
        // the day 45, hour 25 and minute 75 carry over, as Date.UTC does (checked against node)
        let s = parse_solar_xml("<solardata><updated>45 Jan 2026 2575 GMT</updated></solardata>")
            .unwrap();
        assert_eq!(s.updated.as_deref(), Some("2026-02-15T02:15:00.000Z"));
        let s = parse_solar_xml("<solardata><updated>01 Jun 0050 0000 GMT</updated></solardata>")
            .unwrap();
        assert_eq!(s.updated.as_deref(), Some("1950-06-01T00:00:00.000Z"));
    }

    #[test]
    fn staleness_like_the_typescript() {
        let now = crate::adif::iso_ms("2025-03-03T20:00:00Z").unwrap();
        assert_eq!(
            staleness(
                Some("2025-03-03T17:00:00.000Z"),
                "03 Mar 2025 1700 GMT",
                now
            ),
            None
        );
        assert_eq!(
            staleness(
                Some("2025-03-03T12:00:00.000Z"),
                "03 Mar 2025 1200 GMT",
                now
            )
            .unwrap(),
            "N0NBH has not updated its data for 8 hours (last 03 Mar 2025 1200 GMT)"
        );
        assert!(
            staleness(None, "soon", now)
                .unwrap()
                .contains("no readable update time (\"soon\")")
        );
    }
}
