//! PSK Reporter (`src/features/psk.ts`): reading its XML and its live feed's spots, which receiver to ask, the answer
//! of `/api/psk`, and the small MQTT subscriber's packets (`src/features/digital/mqtt.ts`).

use crate::geo::{LatLon, grid_to_lat_lon, path_to};
use crate::jsutil::{self, Num};
use crate::log::iso_from_ms;
use crate::qso::band_from_freq;
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

// JavaScript's `\s`, and its `\w` (ASCII only)
static REPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<receptionReport[\s\x{feff}--\x{85}]([^>]*?)/?>").unwrap());
static ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([0-9A-Za-z_]+)="([^"]*)""#).unwrap());

/// The attributes of every `<receptionReport .../>`; a name given twice keeps its last value.
pub fn reports(xml: &str) -> impl Iterator<Item = HashMap<&str, &str>> {
    REPORT.captures_iter(xml).map(|m| {
        let inner = m.get(1).map_or("", |x| x.as_str());
        ATTR.captures_iter(inner)
            .map(|kv| {
                (
                    kv.get(1).map_or("", |x| x.as_str()),
                    kv.get(2).map_or("", |x| x.as_str()),
                )
            })
            .collect()
    })
}

/// `Number(a.x)` of an attribute that may be missing.
fn number_of(x: Option<&&str>) -> f64 {
    x.map_or(f64::NAN, |x| jsutil::number(x))
}
/// A finite number, or None for one missing or empty.
fn given(x: Option<&&str>) -> Option<f64> {
    x.filter(|x| !x.is_empty())
        .map(|x| jsutil::number(x))
        .filter(|x| x.is_finite())
}

#[derive(Debug, Clone, PartialEq)]
pub struct PskReport {
    pub rx_call: String,
    pub rx_grid: String,
    pub freq: f64,
    pub mode: String,
    pub snr: Option<f64>,
    pub at: f64,
    pub dxcc: String,
}

/// `parsePskXml`.
pub fn parse_psk_xml(xml: &str) -> Vec<PskReport> {
    reports(xml)
        .filter_map(|a| {
            let at = number_of(a.get("flowStartSeconds"));
            let freq = number_of(a.get("frequency"));
            let call = a.get("receiverCallsign").filter(|c| !c.is_empty())?;
            if !at.is_finite() {
                return None;
            }
            Some(PskReport {
                rx_call: call.to_uppercase(),
                rx_grid: a.get("receiverLocator").unwrap_or(&"").to_string(),
                freq: if freq.is_finite() { freq } else { 0.0 },
                mode: a.get("mode").unwrap_or(&"").to_string(),
                snr: given(a.get("sNR")),
                at,
                dxcc: a.get("receiverDXCC").unwrap_or(&"").to_string(),
            })
        })
        .collect()
}

/// One report of a neighbor query, as it is read before the grid and call tests.
#[derive(Debug, Clone)]
pub struct RefReport {
    pub at: Option<f64>,
    pub sender: String,
    pub sender_grid: Option<String>,
    pub rx: String,
    pub rx_grid: Option<String>,
    pub snr: Option<f64>,
    pub mode: Option<String>,
    pub freq: Option<f64>,
}

pub fn parse_ref_xml(xml: &str) -> Vec<RefReport> {
    reports(xml)
        .map(|a| RefReport {
            at: given(a.get("flowStartSeconds")),
            sender: a.get("senderCallsign").unwrap_or(&"").to_uppercase(),
            sender_grid: a.get("senderLocator").map(|x| x.to_string()),
            rx: a.get("receiverCallsign").unwrap_or(&"").to_uppercase(),
            rx_grid: a.get("receiverLocator").map(|x| x.to_string()),
            snr: given(a.get("sNR")),
            mode: Some(a.get("mode").unwrap_or(&"").to_uppercase()).filter(|m| !m.is_empty()),
            freq: given(a.get("frequency")),
        })
        .collect()
}

/// `/^[A-R]{2}\d{2}/`, in either case when `any_case`.
fn grid4(g: &str, any_case: bool) -> bool {
    let b = g.as_bytes();
    b.len() >= 4
        && b[..2].iter().all(|c| {
            let c = if any_case { c.to_ascii_uppercase() } else { *c };
            (b'A'..=b'R').contains(&c)
        })
        && b[2..4].iter().all(u8::is_ascii_digit)
}

/// Whether a text is a 4-character grid and nothing more.
pub fn is_grid4(g: &str, any_case: bool) -> bool {
    g.len() == 4 && grid4(g, any_case)
}

/// How far back our own reports are asked for, in seconds.
pub fn own_window(last_ok_ms: Option<i64>, now: i64) -> i64 {
    match last_ok_ms.filter(|t| *t != 0) {
        None => 86400,
        Some(t) => (((now - t) as f64 / 1000.0).ceil() as i64 + 300).clamp(1800, 86400),
    }
}

/// The receiver to ask on the transmit side: a random one (`rnd` in 0..1) of those that heard us, not asked in the
/// last hour. Empty when there is none.
pub fn pick_via(
    calls: &[String],
    asked: &HashMap<String, i64>,
    band: &str,
    now: i64,
    rnd: f64,
) -> String {
    let free: Vec<&String> = calls
        .iter()
        .collect::<IndexSet<_>>()
        .into_iter()
        .filter(|c| now - asked.get(&format!("{band}|{c}")).copied().unwrap_or(0) > 3_600_000)
        .collect();
    free.get((rnd * free.len() as f64) as usize)
        .map_or_else(String::new, |c| c.to_string())
}

// ── The live feed ────────────────────────────────────────────────────────────────────────────────────────────

/// `/^[A-Z0-9/]{3,15}$/`: a call that can go into a query or a topic.
pub fn plain_call(call: &str) -> bool {
    (3..=15).contains(&call.len())
        && call
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'/')
}

/// What to subscribe to: everyone hearing our call, and senders in our grid square on FT8 and FT4.
pub fn live_topics(call: &str, grid: &str, neighbours: bool) -> Vec<String> {
    let g = jsutil::slice16(grid, 0, 4).to_uppercase();
    let mut out = vec![];
    if plain_call(&call.to_ascii_uppercase()) {
        out.push(format!(
            "pskr/filter/v2/+/+/{}/#",
            call.to_uppercase().replace('/', ".")
        ));
    }
    if !out.is_empty() && neighbours && is_grid4(&g, false) {
        for m in ["FT8", "FT4"] {
            out.push(format!("pskr/filter/v2/+/{m}/+/+/{g}/#"));
        }
    }
    out
}

/// `Number(x)` of a JSON value.
fn number_value(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => jsutil::number(s),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Null) => 0.0,
        _ => f64::NAN,
    }
}

/// A spot of the live feed that passed the checks of `storeSpot`.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub sender: String,
    pub sender_grid: String,
    pub rx: String,
    pub rx_grid: String,
    pub at: f64,
    pub freq: f64,
    pub band: &'static str,
    pub mode: String,
    pub snr: Option<f64>,
}

/// The first half of `storeSpot`: what the message says, or None when it is not a spot to keep.
pub fn parse_spot(payload: &str, now: i64) -> Option<Spot> {
    let s = jsutil::js_value(payload)?;
    let text = |k: &str| s.get(k).and_then(Value::as_str);
    let call = |k: &str| {
        text(k)
            .filter(|x| {
                (3..=20).contains(&x.len())
                    && x.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'/' || c == b'-')
            })
            .map(str::to_uppercase)
            .unwrap_or_default()
    };
    let loc = |k: &str| {
        text(k)
            .filter(|x| grid4(x, true))
            .map(|x| jsutil::slice16(x, 0, 10))
            .unwrap_or_default()
    };
    let (sender, rx) = (call("sc"), call("rc"));
    let at = number_value(s.get("t"));
    let freq = jsutil::round(number_value(s.get("f")));
    let snr = s
        .get("rp")
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .map(jsutil::round);
    let now = now as f64 / 1000.0;
    if sender.is_empty()
        || rx.is_empty()
        || freq.is_nan()
        || freq <= 0.0
        || !(at > now - 86400.0 && at < now + 120.0)
        || snr.is_some_and(|x| x.abs() > 60.0)
    {
        return None;
    }
    let band =
        band_from_freq(Some(&jsutil::number_to_string(freq / 1e6))).filter(|b| !b.is_empty())?;
    Some(Spot {
        sender,
        sender_grid: loc("sl"),
        rx,
        rx_grid: loc("rl"),
        at: at.floor(),
        freq,
        band,
        mode: jsutil::slice16(&text("md").unwrap_or("").to_uppercase(), 0, 12),
        snr,
    })
}

// ── What the pages show ──────────────────────────────────────────────────────────────────────────────────────

/// A row of `psk_reports`.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub rx_call: String,
    pub rx_grid: String,
    pub freq: Option<f64>,
    pub band: String,
    pub mode: String,
    pub snr: Option<f64>,
    pub at: f64,
    pub dxcc: String,
}

fn median(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = s.len() >> 1;
    Some(if s.len() % 2 == 1 {
        s[m]
    } else {
        jsutil::round((s[m - 1] + s[m]) / 2.0)
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Receiver {
    pub call: String,
    pub grid: String,
    pub lat: Option<Num>,
    pub lon: Option<Num>,
    pub km: Option<Num>,
    pub bearing: Option<Num>,
    pub band: String,
    pub mode: String,
    pub freq: Option<Num>,
    pub snr: Option<Num>,
    pub best: Option<Num>,
    pub reports: usize,
    pub at: String,
    pub country: String,
}

#[derive(Debug, Serialize)]
pub struct Band {
    pub band: String,
    pub receivers: usize,
    pub best: Option<Num>,
    pub median: Option<Num>,
    #[serde(rename = "farthestKm")]
    pub farthest_km: Option<Num>,
    pub farthest: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Bucket {
    pub at: String,
    pub receivers: usize,
    pub median: Option<Num>,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub receivers: usize,
    pub reports: usize,
    pub median: Option<Num>,
    pub best: Option<Num>,
    #[serde(rename = "farthestKm")]
    pub farthest_km: Option<Num>,
}

#[derive(Debug, Serialize)]
pub struct Lists {
    pub receivers: Vec<Receiver>,
    pub bands: Vec<Band>,
    pub trend: Vec<Bucket>,
    pub summary: Summary,
}

fn max_of(a: Option<f64>, b: f64) -> Option<f64> {
    Some(a.map_or(b, |a| if b > a { b } else { a }))
}

/// `Math.max(0, ...km) || null`.
fn farthest_km<'a>(rs: impl Iterator<Item = &'a Receiver>) -> Option<Num> {
    let m = rs.fold(0.0f64, |m, r| m.max(r.km.map_or(0.0, |k| k.0)));
    (m != 0.0).then_some(Num(m))
}

/// The receivers, bands, trend and summary of `pskView`, from the rows newest first. `since` and `now` in seconds
/// and milliseconds.
pub fn view(rows: &[Row], me: Option<LatLon>, since: f64, now: i64) -> Lists {
    // one row per receiver: its latest report, its best SNR and how many times it heard us
    let mut by: IndexMap<(&str, &str), (&Row, Option<f64>, usize)> = IndexMap::new();
    for r in rows {
        match by.get_mut(&(r.rx_call.as_str(), r.band.as_str())) {
            None => {
                by.insert((&r.rx_call, &r.band), (r, r.snr, 1));
            }
            Some(e) => {
                e.2 += 1;
                if let Some(s) = r.snr
                    && e.1.is_none_or(|b| s > b)
                {
                    e.1 = Some(s);
                }
            }
        }
    }
    let mut receivers: Vec<Receiver> = by
        .into_values()
        .map(|(r, best, n)| {
            let p = grid_to_lat_lon(&r.rx_grid);
            let path = match (p, me) {
                (Some(p), Some(me)) => Some(path_to(me, p)),
                _ => None,
            };
            Receiver {
                call: r.rx_call.clone(),
                grid: r.rx_grid.clone(),
                lat: p.map(|p| Num(p.lat)),
                lon: p.map(|p| Num(p.lon)),
                km: path.map(|p| Num(jsutil::round(p.km))),
                bearing: path.map(|p| Num(jsutil::round(p.bearing))),
                band: r.band.clone(),
                mode: r.mode.clone(),
                freq: r.freq.map(Num),
                snr: r.snr.map(Num),
                best: best.map(Num),
                reports: n,
                at: iso_from_ms((r.at * 1000.0) as i64),
                country: r.dxcc.clone(),
            }
        })
        .collect();
    let best_of = |r: &Receiver| r.best.map_or(-99.0, |b| b.0);
    receivers.sort_by(|a, b| {
        b.at.cmp(&a.at).then(
            best_of(b)
                .partial_cmp(&best_of(a))
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    let mut snrs_by_band: HashMap<&str, Vec<f64>> = HashMap::new();
    for r in rows {
        if let Some(s) = r.snr {
            snrs_by_band.entry(&r.band).or_default().push(s);
        }
    }
    let names: IndexSet<&str> = receivers
        .iter()
        .map(|r| r.band.as_str())
        .filter(|b| !b.is_empty())
        .collect();
    let mut bands: Vec<Band> = names
        .into_iter()
        .map(|band| {
            let rs: Vec<&Receiver> = receivers.iter().filter(|r| r.band == band).collect();
            let snrs = snrs_by_band.get(band).map_or(&[][..], Vec::as_slice);
            let far = rs.iter().fold(None::<&&Receiver>, |m, r| match r.km {
                Some(km) if m.is_none_or(|m| km.0 > m.km.map_or(0.0, |k| k.0)) => Some(r),
                _ => m,
            });
            Band {
                band: band.to_string(),
                receivers: rs.len(),
                best: snrs.iter().copied().fold(None, max_of).map(Num),
                median: median(snrs).map(Num),
                farthest_km: farthest_km(rs.iter().copied()),
                farthest: far.map(|r| r.call.clone()),
            }
        })
        .collect();
    bands.sort_by_key(|b| std::cmp::Reverse(b.receivers));
    // 5-minute buckets, oldest first
    let mut in_bucket: HashMap<i64, Vec<&Row>> = HashMap::new();
    for r in rows {
        in_bucket
            .entry((r.at / 300.0).floor() as i64)
            .or_default()
            .push(r);
    }
    let end = (now as f64 / 1000.0 / 300.0).floor() as i64;
    let trend = (((since / 300.0).floor() as i64).max(end - 71)..=end)
        .map(|k| {
            let in5 = in_bucket.get(&k).map_or(&[][..], Vec::as_slice);
            let snrs: Vec<f64> = in5.iter().filter_map(|r| r.snr).collect();
            Bucket {
                at: iso_from_ms(k * 300 * 1000),
                receivers: in5
                    .iter()
                    .map(|r| r.rx_call.as_str())
                    .collect::<IndexSet<_>>()
                    .len(),
                median: median(&snrs).map(Num),
            }
        })
        .collect();
    let all: Vec<f64> = rows.iter().filter_map(|r| r.snr).collect();
    let summary = Summary {
        receivers: receivers.len(),
        reports: rows.len(),
        median: median(&all).map(Num),
        best: receivers
            .iter()
            .filter_map(|r| r.best.map(|b| b.0))
            .fold(None, max_of)
            .map(Num),
        farthest_km: farthest_km(receivers.iter()),
    };
    Lists {
        receivers,
        bands,
        trend,
        summary,
    }
}

// ── MQTT 3.1.1, subscribing only ─────────────────────────────────────────────────────────────────────────────

pub mod mqtt {
    pub const MAX_PACKET: usize = 64 * 1024;
    pub const KEEPALIVE_S: u8 = 60;

    fn text(s: &str) -> Vec<u8> {
        let mut out = (s.len() as u16).to_be_bytes().to_vec();
        out.extend_from_slice(s.as_bytes());
        out
    }
    /// A control packet: first byte, the length in 7 bits a byte, the body.
    pub fn packet(first: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![first];
        let mut n = body.len();
        loop {
            let d = (n % 128) as u8;
            n /= 128;
            out.push(if n > 0 { d | 0x80 } else { d });
            if n == 0 {
                break;
            }
        }
        out.extend_from_slice(body);
        out
    }
    pub fn connect(client_id: &str) -> Vec<u8> {
        let mut b = text("MQTT");
        b.extend_from_slice(&[4, 2, 0, KEEPALIVE_S]);
        b.extend(text(client_id));
        packet(0x10, &b)
    }
    pub fn subscribe(topics: &[String]) -> Vec<u8> {
        let mut b = vec![0, 1];
        for t in topics {
            b.extend(text(t));
            b.push(0);
        }
        packet(0x82, &b)
    }
    pub const PINGREQ: [u8; 2] = [0xc0, 0];

    #[derive(Debug, PartialEq)]
    pub struct Packet {
        pub kind: u8,
        pub flags: u8,
        pub body: Vec<u8>,
    }

    /// Splits a byte stream into packets, however it was cut up on the way. Err on one that cannot be.
    #[derive(Default)]
    pub struct Parser {
        buf: Vec<u8>,
    }

    impl Parser {
        pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Packet>, String> {
            self.buf.extend_from_slice(chunk);
            let mut out = vec![];
            loop {
                if self.buf.len() < 2 {
                    return Ok(out);
                }
                let (mut len, mut i, mut shift, mut whole) = (0usize, 1usize, 1usize, false);
                while i < self.buf.len() && i <= 4 {
                    len += (self.buf[i] & 127) as usize * shift;
                    shift *= 128;
                    if self.buf[i] & 128 == 0 {
                        whole = true;
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if !whole {
                    if self.buf.len() > 4 {
                        return Err("bad packet length".into());
                    }
                    return Ok(out);
                }
                if len > MAX_PACKET {
                    return Err(format!("packet of {len} bytes"));
                }
                if self.buf.len() < i + len {
                    return Ok(out);
                }
                out.push(Packet {
                    kind: self.buf[0] >> 4,
                    flags: self.buf[0] & 15,
                    body: self.buf[i..i + len].to_vec(),
                });
                self.buf.drain(..i + len);
            }
        }
    }

    /// The payload of a PUBLISH.
    pub fn payload(flags: u8, body: &[u8]) -> Option<&[u8]> {
        if body.len() < 2 {
            return None;
        }
        let n = u16::from_be_bytes([body[0], body[1]]) as usize;
        let qos = (flags >> 1) & 3;
        body.get(2 + n + if qos != 0 { 2 } else { 0 }..)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_and_spots() {
        let r = parse_psk_xml(
            r#"<receptionReports><receptionReport receiverCallsign="k1abc" receiverLocator="FN42" frequency="14074000" sNR="-12" flowStartSeconds="1800000000" mode="FT8" /><receptionReport receiverCallsign="" flowStartSeconds="1"/></receptionReports>"#,
        );
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].rx_call.as_str(), r[0].snr), ("K1ABC", Some(-12.0)));
        let s = parse_spot(
            r#"{"sc":"n0call","rc":"K1ABC","f":14074000,"t":1000,"rp":-3.4,"rl":"FN42aa","md":"ft8"}"#,
            1_000_000,
        )
        .unwrap();
        assert_eq!(
            (s.band, s.mode.as_str(), s.snr, s.rx_grid.as_str()),
            ("20M", "FT8", Some(-3.0), "FN42aa")
        );
        assert!(parse_spot("[1]", 1_000_000).is_none());
        assert_eq!(live_topics("N0CALL/P", "DM79wa", true).len(), 3);
    }

    #[test]
    fn packets_survive_any_cut() {
        let p = mqtt::packet(0x30, &[7u8; 200]);
        let mut parser = mqtt::Parser::default();
        let mut got = vec![];
        for b in p.chunks(1) {
            got.extend(parser.push(b).unwrap());
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].body.len(), 200);
        assert!(parser.push(&[0x30, 0xff, 0xff, 0xff, 0xff]).is_err());
    }
}
