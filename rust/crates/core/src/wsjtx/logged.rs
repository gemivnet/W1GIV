//! A QSO WSJT-X logged, before the log takes it (`logAdif`, `wants73`, `unheard`, `stampMobile`, `stampGrid`,
//! `txPowerUsed`, the held list and `whoOf` of `src/features/wsjtx.ts`).

use super::cq::CALLED_MS;
use super::text::{bare, is_final, split_ws};
use super::types::{Instance, Logged};
use crate::adif::AdifRecord;
use crate::jsutil;
use indexmap::IndexMap;
use serde::Serialize;

/// How many of the logged contacts the page is shown.
pub const MAX_LOGGED: usize = 20;
/// A held contact logged by hand takes the waiting rows of this long ago with it.
pub const BY_HAND_MS: f64 = 30.0 * 60_000.0;

fn get<'a>(rec: &'a AdifRecord, k: &str) -> Option<&'a str> {
    rec.get(k).map(String::as_str)
}

/// A 73 sent again makes WSJT-X log the same contact a second time: the id it already has.
pub fn logged_again(inst: &Instance, call: &str, band: &str, mode: &str, now: f64) -> Option<i64> {
    let up = str::to_uppercase;
    inst.logged
        .iter()
        .find(|l| {
            l.id.is_some_and(|i| i != 0)
                && up(&l.call) == up(call)
                && up(&l.band) == up(band)
                && up(&l.mode) == up(mode)
                && now - l.at < CALLED_MS
        })
        .and_then(|l| l.id)
}

/// Add to the page's list of logged contacts, newest first (cut to [`MAX_LOGGED`] by [`trim_logged`]).
pub fn add_logged(inst: &mut Instance, l: Logged) {
    inst.logged.insert(0, l);
}

pub fn trim_logged(inst: &mut Instance) {
    inst.logged.truncate(MAX_LOGGED);
}

/// After our RR73 a contact is logged only once they have sent 73 back.
pub fn wants73(inst: &Instance, call: &str, band: &str) -> bool {
    let c = bare(call);
    let to = |m: &str| bare(split_ws(jsutil::trim(m))[0]) == c;
    let mine = match &inst.status {
        Some(s) if to(&s.tx_message) => s.tx_message.clone(),
        _ => inst
            .sent
            .iter()
            .rev()
            .find(|x| to(&x.message))
            .map(|x| x.message.clone())
            .unwrap_or_default(),
    };
    // /\s(RR73|RRR)$/i
    let t = jsutil::trim(&mine);
    let ends = |word: &str| {
        let b = t.as_bytes();
        b.len() > word.len()
            && b[b.len() - word.len()..].eq_ignore_ascii_case(word.as_bytes())
            && t[..t.len() - word.len()]
                .chars()
                .next_back()
                .is_some_and(crate::spots::is_js_space)
    };
    if !ends("RR73") && !ends("RRR") {
        return false;
    }
    !signed_off(inst, call, band)
}

/// Their latest message to us on this band was a final one (RR73, RRR or 73). Also for the hub when it writes a contact
/// the log could not take: one kept for their 73 (`await73`) goes in without the hold when the 73 came meanwhile.
pub fn signed_off(inst: &Instance, call: &str, band: &str) -> bool {
    let (c, band) = (bare(call), band.to_uppercase());
    inst.addressed
        .values()
        .find(|x| bare(&x.call) == c && x.band == band)
        .is_some_and(|t| {
            let up = jsutil::trim(&t.message).to_uppercase();
            split_ws(&up).last().is_some_and(|x| is_final(x))
        })
}

/// `Date.parse` of `YYYY-MM-DDTHH:MM:SSZ` made from the slices of an ADIF date and time ("00" for missing seconds); NaN
/// when JavaScript cannot read it. V8 also reads some strings that are not in that form; of those only the empty date
/// and time are kept (a date of letters with no time is another, which no ADIF writer sends).
pub fn adif_utc(date: &str, time: &str) -> f64 {
    let s = |x: &str, a: usize, b: usize| jsutil::slice16(x, a, b);
    let sec = s(time, 4, 6);
    let sec = if sec.is_empty() { "00".into() } else { sec };
    // nothing but the separators and the "00" seconds: V8's lenient reader makes that 2000-01-01
    if date.is_empty() && time.is_empty() {
        return 946_684_800_000.0;
    }
    iso_parts(
        [&s(date, 0, 4), &s(date, 4, 6), &s(date, 6, 8)],
        [&s(time, 0, 2), &s(time, 2, 4), &sec],
    )
}

/// The strict ISO form V8 reads: any day up to 31 (the 30th of February rolls over), 24:00:00 for midnight.
fn iso_parts(date: [&str; 3], time: [&str; 3]) -> f64 {
    let n = |x: &str, len: usize| -> Option<i64> {
        (x.len() == len && x.bytes().all(|b| b.is_ascii_digit()))
            .then(|| x.parse().ok())
            .flatten()
    };
    let parsed = (|| {
        let (y, mo, d) = (n(date[0], 4)?, n(date[1], 2)?, n(date[2], 2)?);
        let (h, mi, se) = (n(time[0], 2)?, n(time[1], 2)?, n(time[2], 2)?);
        if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || mi > 59 || se > 59 {
            return None;
        }
        if h > 24 || (h == 24 && (mi != 0 || se != 0)) {
            return None;
        }
        Some((days_from_civil(y, mo) + d - 1) * 86_400_000 + (h * 3600 + mi * 60 + se) * 1000)
    })();
    parsed.map_or(f64::NAN, |v| v as f64)
}

/// Days from 1970-01-01 to the first of a month.
fn days_from_civil(y: i64, m: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn hhmm(ms: f64) -> String {
    jsutil::slice16(&super::types::iso(ms), 11, 16)
}

/// Why a QSO WSJT-X logged cannot be confirmed (held for review), or None: the station was never decoded calling us, or
/// the server was not receiving its decodes.
pub fn unheard(inst: &Instance, rec: &AdifRecord) -> Option<String> {
    let call = bare(get(rec, "CALL").unwrap_or(""));
    if call.is_empty() {
        return None;
    }
    let on = match (get(rec, "QSO_DATE"), get(rec, "TIME_ON")) {
        (Some(d), Some(t)) if !d.is_empty() && !t.is_empty() => adif_utc(d, t),
        _ => f64::NAN,
    };
    if !on.is_finite() {
        return Some(format!(
            "WSJT-X sent no QSO time for {call}, so the server cannot check that the station called you. Log it anyway or discard."
        ));
    }
    let band = get(rec, "BAND").unwrap_or("").to_uppercase();
    let heard = inst
        .addressed
        .values()
        .any(|c| c.call == call && (band.is_empty() || c.band == band) && c.at >= on - CALLED_MS);
    if heard {
        return None;
    }
    if inst
        .watch_since
        .is_none_or(|w| w == 0.0 || w > on - 60_000.0)
    {
        return Some(format!(
            "The server was not receiving WSJT-X's decodes before this QSO began ({} UTC), so it cannot confirm {call} called you. Log it anyway or discard.",
            hhmm(on)
        ));
    }
    let on_band = if band.is_empty() {
        String::new()
    } else {
        format!(" on {}", band.to_lowercase())
    };
    Some(format!(
        "Never decoded {call} calling you{on_band}: WSJT-X may have logged a leftover DX call. Log it anyway or discard."
    ))
}

/// Watts for TX_PWR: whole watts from 10 W up, one decimal below.
pub fn watts_text(w: f64) -> String {
    let v = if w >= 10.0 {
        jsutil::round(w)
    } else {
        jsutil::round(w * 10.0) / 10.0
    };
    jsutil::number_to_string(v)
}

/// The starts of our transmissions that count for an ADIF record's TX_PWR, and its band in capitals.
pub fn tx_window(rec: &AdifRecord) -> Option<(f64, f64, String)> {
    let d = get(rec, "QSO_DATE").filter(|x| !x.is_empty())?;
    let on = get(rec, "TIME_ON").filter(|x| !x.is_empty())?;
    let band = get(rec, "BAND").unwrap_or("").to_uppercase();
    if band.is_empty() {
        return None;
    }
    let t = |date: &str, time: &str| adif_utc(date, time);
    // TIME_ON can fall after our first report to them
    let from = t(d, on) - 180_000.0;
    let to = t(
        get(rec, "QSO_DATE_OFF").unwrap_or(d),
        get(rec, "TIME_OFF").unwrap_or(on),
    ) + 30_000.0;
    (from.is_finite() && to.is_finite()).then_some((from, to, band))
}

/// One metered transmission.
#[derive(Debug, Clone, PartialEq)]
pub struct TxPower {
    pub fwd: f64,
    pub msg: String,
    pub start: f64,
}

/// The median forward power of the transmissions sent to this station; of all of them from 30 s before when none was.
pub fn tx_power(rows: &[TxPower], call: &str, from: f64) -> Option<f64> {
    let call = call.to_uppercase();
    let to_them = |r: &&TxPower| {
        let up = r.msg.to_uppercase().replace(['<', '>'], "");
        !call.is_empty() && split_ws(&up)[0] == call
    };
    let mut chosen: Vec<f64> = rows.iter().filter(to_them).map(|r| r.fwd).collect();
    if chosen.is_empty() {
        chosen = rows
            .iter()
            .filter(|r| r.start >= from + 150_000.0)
            .map(|r| r.fwd)
            .collect();
    }
    chosen.retain(|x| x.is_finite());
    chosen.sort_by(f64::total_cmp);
    let m = chosen.len() / 2;
    match chosen.len() {
        0 => None,
        n if n % 2 == 1 => Some(chosen[m]),
        _ => Some((chosen[m - 1] + chosen[m]) / 2.0),
    }
}

/// Without a meter reading: the power the radio is set to, when that reading is live (online, under two minutes old).
pub fn set_power_live(online: bool, watts: Option<f64>, at: f64, now: f64) -> Option<f64> {
    watts.filter(|_| online && now - at < 120_000.0)
}

/// Where a mobile station is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Position {
    pub grid: String,
    pub state: Option<String>,
    pub county: Option<String>,
}

fn blank(rec: &AdifRecord, k: &str) -> bool {
    rec.get(k).is_none_or(String::is_empty)
}

/// For a mobile live profile: its last reported position fills MY_STATE and MY_CNTY, and MY_GRIDSQUARE when WSJT-X sent
/// none or the same 4-character square. The hub calls it only when the live station is mobile.
pub fn stamp_mobile(rec: &mut AdifRecord, here: &Position) {
    let square = |g: &str| jsutil::slice16(g, 0, 4).to_uppercase();
    let mine = get(rec, "MY_GRIDSQUARE").unwrap_or("").to_string();
    if !mine.is_empty() && square(&mine) != square(&here.grid) {
        return; // WSJT-X says somewhere else: trust it
    }
    if mine.is_empty() || jsutil::len16(&mine) < jsutil::len16(&here.grid) {
        rec.insert("MY_GRIDSQUARE".into(), here.grid.clone());
    }
    let state = here.state.as_deref().filter(|s| !s.is_empty());
    if blank(rec, "MY_STATE")
        && let Some(s) = state
    {
        rec.insert("MY_STATE".into(), s.into());
    }
    if blank(rec, "MY_CNTY")
        && let Some(c) = here.county.as_deref().filter(|c| !c.is_empty())
    {
        let v = state.map_or_else(|| c.to_string(), |s| format!("{s},{c}"));
        rec.insert("MY_CNTY".into(), v);
    }
}

/// A contact logged without the station's grid gets the one it sent on the air: ask for the grid this call sent in the
/// 3 hours before the returned time. None: nothing to do.
pub fn grid_stamp_at(rec: &AdifRecord) -> Option<f64> {
    if !jsutil::trim(get(rec, "GRIDSQUARE").unwrap_or("")).is_empty()
        || blank(rec, "CALL")
        || blank(rec, "BAND")
        || blank(rec, "QSO_DATE")
    {
        return None;
    }
    let t = get(rec, "TIME_OFF")
        .or_else(|| get(rec, "TIME_ON"))
        .unwrap_or("");
    let d = get(rec, "QSO_DATE_OFF").or_else(|| get(rec, "QSO_DATE"))?;
    let at = adif_utc(d, t);
    at.is_finite().then_some(at)
}

/// Contacts the operator discarded from the held list: never logged by the server on its own.
#[derive(Debug, Clone, Default)]
pub struct Discarded(IndexMap<String, f64>);

impl Discarded {
    fn key(call: &str, band: &str) -> String {
        format!("{}|{}", bare(call).to_uppercase(), band.to_uppercase())
    }
    pub fn add(&mut self, call: &str, band: &str, at: f64) {
        self.0.insert(Self::key(call, band), at);
        self.0.retain(|_, t| at - *t <= 3_600_000.0);
    }
    pub fn was(&self, call: &str, band: &str, since: f64) -> bool {
        self.0
            .get(&Self::key(call, band))
            .copied()
            .unwrap_or(f64::NEG_INFINITY)
            >= since
    }
}

/// Who a call is, for lists: first name and place; either may be empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Who {
    pub name: String,
    pub place: String,
    /// US state (two letters), for WAS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The square of their callbook address, for the distance of one that never sent its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid: Option<String>,
    /// Where the callbook puts them, and what to call them when they are on the air from somewhere else.
    #[serde(skip)]
    pub at: Option<(f64, f64)>,
    #[serde(skip)]
    pub away: String,
}

/// How far from its callbook address a station can be and still be "at" it: a 4 character square is 100 by 200 km.
const AWAY_KM: f64 = 300.0;

/// Written by scripts/build-squares.ts: the states and provinces of each grid square.
const SQUARES: &str = include_str!("../squares.txt");

/// "NC", "GA or AL", "ON, Canada": the states or provinces a square lies in, None for a square of neither.
fn states_of(grid: &str, entity: &str) -> Option<String> {
    let land = match entity {
        "United States" | "Alaska" | "Hawaii" => "US-",
        "Canada" => "CA-",
        _ => return None,
    };
    let at = crate::geo::grid_to_lat_lon(&jsutil::slice16(jsutil::trim(grid), 0, 4))?;
    let corner = format!("{},{}", at.lat.floor(), (at.lon / 2.0).floor() * 2.0);
    let line = SQUARES
        .lines()
        .find(|l| l.split(' ').next() == Some(corner.as_str()))?;
    let all: Vec<&str> = line
        .split(' ')
        .skip(1)
        .filter_map(|s| s.strip_prefix(land))
        .collect();
    let said = all.join(" or ");
    (!all.is_empty()).then(|| {
        if land == "CA-" {
            format!("{said}, Canada")
        } else {
            said
        }
    })
}

impl Who {
    /// The address's city and state are dropped when the square they sent is nowhere near it: the state or states of the
    /// square then ("United States" says nothing, 2027-01-01).
    pub fn heard_in(mut self, grid: Option<&str>) -> Who {
        let heard = grid.and_then(crate::geo::grid_to_lat_lon);
        if let (Some(a), Some((lat, lon))) = (heard, self.at)
            && crate::geo::path_to(a, crate::geo::LatLon { lat, lon }).km > AWAY_KM
        {
            self.place = grid
                .and_then(|g| states_of(g, &self.away))
                .unwrap_or_else(|| self.away.clone());
            self.state = None;
            self.grid = None;
        }
        self
    }
}

/// What [`who_of`] reads of a lookup.
#[derive(Debug, Clone, Default)]
pub struct LookupName<'a> {
    pub name: Option<&'a str>,
    pub city: Option<&'a str>,
    pub state: Option<&'a str>,
    pub entity: Option<&'a str>,
    pub dxcc: Option<f64>,
    pub country: Option<&'a str>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// "DAYTON" or "dayton" is "Dayton"; mixed case is left alone.
fn title_word(s: &str) -> String {
    if s != s.to_uppercase() && s != s.to_lowercase() {
        return s.to_string();
    }
    let mut start = true;
    s.to_lowercase()
        .chars()
        .map(|c| {
            let up = start && c.is_ascii_lowercase();
            start = c == '-' || crate::spots::is_js_space(c);
            if up { c.to_ascii_uppercase() } else { c }
        })
        .collect()
}

/// The 4 character square of a place.
fn square(lat: f64, lon: f64) -> Option<String> {
    if !(-90.0..90.0).contains(&lat) || !(-180.0..180.0).contains(&lon) {
        return None;
    }
    let (x, y) = (((lon + 180.0) / 2.0) as u8, (lat + 90.0) as u8);
    let s = [b'A' + x / 10, b'A' + y / 10, b'0' + x % 10, b'0' + y % 10];
    Some(s.iter().map(|&b| b as char).collect())
}

/// The name and place of a lookup, or None when it has neither.
pub fn who_of(l: &LookupName) -> Option<Who> {
    fn some(x: Option<&str>) -> Option<&str> {
        x.filter(|s| !s.is_empty())
    }
    let first = some(l.name).map_or_else(String::new, |n| title_word(split_ws(n)[0]));
    // a US address on a call from elsewhere (a mail forwarder) is where their mail goes, not where they are
    let mail_drop = l.country == Some("United States")
        && l.dxcc.is_some_and(|d| {
            ![291.0, 6.0, 110.0, 202.0, 285.0, 103.0, 105.0, 166.0, 9.0].contains(&d)
        });
    let (city, state) = if mail_drop {
        (None, None)
    } else {
        (some(l.city), some(l.state))
    };
    let place = match (city, state) {
        (Some(c), Some(s)) => format!("{}, {s}", title_word(c)),
        (Some(c), None) => {
            let tail = some(l.entity).map_or_else(String::new, |e| format!(", {e}"));
            format!("{}{tail}", title_word(c))
        }
        (None, Some(s)) => {
            let tail = some(l.entity)
                .filter(|e| *e != "United States")
                .map_or_else(String::new, |e| format!(", {e}"));
            format!("{s}{tail}")
        }
        (None, None) => l.entity.unwrap_or("").to_string(),
    };
    let us = l.dxcc.is_some_and(|d| d == 291.0 || d == 6.0 || d == 110.0);
    let two = state.filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase()));
    let at = if mail_drop { None } else { l.lat.zip(l.lon) };
    (!first.is_empty() || !place.is_empty()).then(|| Who {
        name: first,
        place,
        state: two.filter(|_| us).map(str::to_string),
        grid: at.and_then(|(lat, lon)| square(lat, lon)),
        at,
        away: l.entity.unwrap_or("").to_string(),
    })
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn a_mail_drop_or_a_far_square_gives_no_city() {
        let mail = who_of(&LookupName {
            city: Some("MIAMI"),
            state: Some("FL"),
            entity: Some("Venezuela"),
            dxcc: Some(148.0),
            country: Some("United States"),
            ..Default::default()
        })
        .unwrap();
        assert_eq!((mail.place.as_str(), mail.state), ("Venezuela", None));
        let home = who_of(&LookupName {
            city: Some("Denver"),
            state: Some("CO"),
            entity: Some("United States"),
            dxcc: Some(291.0),
            country: Some("United States"),
            lat: Some(39.7),
            lon: Some(-105.0),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(home.clone().heard_in(Some("DM79")).place, "Denver, CO");
        assert_eq!(home.clone().heard_in(None).place, "Denver, CO");
        assert_eq!(home.grid.as_deref(), Some("DM79"));
        assert_eq!(mail.grid, None);
        let away = home.clone().heard_in(Some("CN87"));
        assert_eq!((away.place.as_str(), away.state), ("WA", None));
        assert_eq!(away.grid, None);
        assert_eq!(home.clone().heard_in(Some("JO22")).place, "United States");
        assert_eq!(states_of("FN03", "Canada").as_deref(), Some("ON, Canada"));
        assert_eq!(states_of("DM79", "Canada"), None);
    }
}
