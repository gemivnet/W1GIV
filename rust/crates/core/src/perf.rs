//! Station performance (`src/features/perf.ts`): antenna variants, and every figure as "us minus a neighbor" with its
//! 95% range. The statistics give the same doubles as V8: sums run in the order the TypeScript's `Map`s and `Set`s keep
//! (first insertion), sorts are stable, and `log10`, `**` and the path maths are V8's (`crate::v8math`, `crate::geo`).
//! The rows are read by a [`Source`] (the server's SQL); everything else is here.

use crate::config::Station;
use crate::geo::{self, grid_to_lat_lon, path_to};
use crate::jsutil::{self, Num};
use crate::log::iso_from_ms;
use crate::stations::{day_zone, live_station, local_day_ms};
use crate::v8math;
use chrono::{DateTime, Months, NaiveDate, TimeDelta, Timelike, Utc};
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

// ── Variants ─────────────────────────────────────────────────────────────────────────────────────────────────

/// A row of `perf_variants`.
#[derive(Debug, Clone, Default)]
pub struct VariantRow {
    pub id: i64,
    pub station: String,
    pub antenna_id: Option<f64>,
    pub name: String,
    pub details: String,
    pub bands: String,
    pub effective: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Variant {
    pub id: i64,
    pub station: String,
    pub antenna_id: Option<Num>,
    pub name: String,
    pub details: String,
    pub bands: Vec<String>,
    pub effective: String,
    pub notes: String,
    pub until: Option<String>,
    pub current: bool,
}

/// `/^\d+(M|CM)$/`.
pub fn is_band(x: &str) -> bool {
    x.strip_suffix("CM")
        .or_else(|| x.strip_suffix('M'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

fn covers(bands: &[String], band: &str) -> bool {
    bands.is_empty() || bands.contains(&band.to_uppercase())
}

fn overlaps(a: &[String], b: &[String]) -> bool {
    a.is_empty() || b.is_empty() || a.iter().any(|x| b.contains(x))
}

/// `listVariants` on rows read `ORDER BY effective, id`: newest first.
pub fn list_variants(rows: Vec<VariantRow>, now_iso: &str) -> Vec<Variant> {
    let mut vs: Vec<Variant> = rows
        .into_iter()
        .map(|r| Variant {
            id: r.id,
            station: r.station,
            antenna_id: r.antenna_id.map(Num),
            name: r.name,
            details: r.details,
            bands: r
                .bands
                .split(',')
                .filter(|x| is_band(x))
                .map(String::from)
                .collect(),
            effective: r.effective,
            notes: r.notes,
            until: None,
            current: false,
        })
        .collect();
    let until: Vec<Option<String>> = vs
        .iter()
        .map(|v| {
            vs.iter()
                .find(|w| {
                    w.station == v.station
                        && w.effective > v.effective
                        && overlaps(&v.bands, &w.bands)
                })
                .map(|w| w.effective.clone())
        })
        .collect();
    for (v, u) in vs.iter_mut().zip(until) {
        v.current = v.effective.as_str() <= now_iso
            && u.as_deref().is_none_or(|u| u.is_empty() || u > now_iso);
        v.until = u;
    }
    vs.reverse();
    vs
}

/// `Date.parse` of a stored variant date. The server forwards the whole question when one is not this form.
fn ms_of(iso: &str) -> f64 {
    DateTime::parse_from_rfc3339(iso).map_or(f64::NAN, |d| d.timestamp_millis() as f64)
}

#[derive(Debug, Clone)]
pub struct Span {
    pub from: f64,
    pub to: f64,
    pub station: Option<String>,
}

fn variant_span(vs: &[Variant], v: &Variant, band: &str, now: f64) -> Option<(f64, f64)> {
    if !covers(&v.bands, band) {
        return None;
    }
    let mut next: Vec<&Variant> = vs
        .iter()
        .filter(|w| {
            w.id != v.id
                && w.station == v.station
                && w.effective > v.effective
                && covers(&w.bands, band)
        })
        .collect();
    next.sort_by(|a, b| a.effective.cmp(&b.effective));
    Some((
        ms_of(&v.effective),
        next.first().map_or(now, |n| ms_of(&n.effective)),
    ))
}

fn variant_before<'a>(vs: &'a [Variant], v: &Variant, band: &str) -> Option<&'a Variant> {
    let mut before: Vec<&Variant> = vs
        .iter()
        .filter(|w| {
            w.id != v.id
                && w.station == v.station
                && w.effective < v.effective
                && covers(&w.bands, band)
        })
        .collect();
    before.sort_by(|a, b| b.effective.cmp(&a.effective));
    before.first().copied()
}

// ── Periods ──────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct Period {
    pub from: Num,
    pub to: Num,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bands: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The question's own fault: a 400 with this text.
    Bad(String),
    /// Not answered here (a form of date V8 may read that this does not, or a day outside 1900 to 9000).
    Forward,
}

fn d_form(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// `parsePeriod`. `date` is `Date.parse` for the forms the caller reads exactly, None for anything else.
pub fn parse_period(
    s: &str,
    vs: &[Variant],
    now: f64,
    tz: Option<&str>,
    date: &dyn Fn(&str) -> Option<i64>,
) -> Result<Period, Refused> {
    if let Some(id) = s.strip_prefix("v:") {
        let n = jsutil::number(id);
        let Some(v) = vs.iter().find(|x| x.id as f64 == n) else {
            return Err(Refused::Bad(format!("no variant {id}")));
        };
        return Ok(Period {
            from: Num(ms_of(&v.effective)),
            to: Num(v
                .until
                .as_deref()
                .filter(|u| !u.is_empty())
                .map_or(now, ms_of)),
            label: v.name.clone(),
            variant: Some(v.id),
            station: (!v.station.is_empty()).then(|| v.station.clone()),
            bands: (!v.bands.is_empty()).then(|| v.bands.clone()),
        });
    }
    let plain = |from: f64, to: f64, label: String| Period {
        from: Num(from),
        to: Num(to),
        label,
        variant: None,
        station: None,
        bands: None,
    };
    if let Some(d) = s.strip_prefix("d:")
        && d_form(d)
        && real_day(d)
    {
        let next = shift_day(d, 1).ok_or(Refused::Forward)?;
        let from = day_start(d, tz).ok_or(Refused::Forward)?;
        let to = day_start(&next, tz).ok_or(Refused::Forward)?;
        return Ok(plain(from as f64, to as f64, d.to_string()));
    }
    if let Some(r) = s.strip_prefix("r:") {
        let mut it = r.split(',');
        let f = it.next().and_then(date).ok_or(Refused::Forward)?;
        let t = it.next().and_then(date).ok_or(Refused::Forward)?;
        if t > f {
            let cut = |ms: i64| iso_from_ms(ms).chars().take(16).collect::<String>();
            return Ok(plain(
                f as f64,
                t as f64,
                format!("{} to {}", cut(f), cut(t)),
            ));
        }
    }
    Err(Refused::Bad(
        "a period is v:<variant id>, d:<YYYY-MM-DD> or r:<from>,<to>".into(),
    ))
}

// ── Station days ─────────────────────────────────────────────────────────────────────────────────────────────

/// `Date.UTC(y, m - 1, d + n)` of a `YYYY-MM-DD`, as a date: months and days past the end run on into the next.
fn date_utc(day: &str, n: i64) -> Option<NaiveDate> {
    let mut it = day.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    // Date.UTC reads a year under 100 as 1900 and up; no station day is that old
    if !(1900..=9000).contains(&y) {
        return None;
    }
    let jan = NaiveDate::from_ymd_opt(y as i32, 1, 1)?;
    let month = if m >= 1 {
        jan.checked_add_months(Months::new((m - 1) as u32))?
    } else {
        jan.checked_sub_months(Months::new((1 - m) as u32))?
    };
    month.checked_add_signed(TimeDelta::try_days(d - 1 + n)?)
}

pub fn shift_day(day: &str, n: i64) -> Option<String> {
    Some(date_utc(day, n)?.format("%Y-%m-%d").to_string())
}

fn local_hour(ms: i64, tz: Option<&str>) -> u32 {
    DateTime::<Utc>::from_timestamp_millis(ms).map_or(0, |t| t.with_timezone(&day_zone(tz)).hour())
}

/// Local midnight of a calendar day: its first quarter hour. None for a day outside 1900 to 9000.
fn midnight(day: &str, tz: Option<&str>) -> Option<i64> {
    let start = date_utc(day, 0)?
        .and_hms_opt(0, 0, 0)?
        .and_utc()
        .timestamp_millis();
    let local = |t: i64| local_day_ms(t, tz).unwrap_or_default();
    // no zone is 15 hours ahead of UTC, so this is still the day before
    let mut t = start - 15 * 3_600_000;
    while local(t).as_str() < day {
        t += 3_600_000;
    }
    t -= 3_600_000;
    while local(t).as_str() < day {
        t += 900_000;
    }
    Some(t)
}

/// Whether `shiftDay(d, 0) === d`: a date the calendar has. `Date.UTC` reads a year under 100 as 1900 and up.
fn real_day(d: &str) -> bool {
    d[..4].parse::<u32>().is_ok_and(|y| y >= 100)
        && chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
}

/// The start of a station day: local noon of that date.
pub fn day_start(day: &str, tz: Option<&str>) -> Option<i64> {
    let mut t = midnight(day, tz)?;
    for _ in 0..16 {
        if local_hour(t, tz) >= 12 {
            break;
        }
        t += 3_600_000;
    }
    Some(t)
}

/// The station day a moment belongs to (before local noon it is still the day before).
pub fn station_day(ms: i64, tz: Option<&str>) -> Option<String> {
    let d = local_day_ms(ms, tz)?;
    if local_hour(ms, tz) < 12 {
        shift_day(&d, -1)
    } else {
        Some(d)
    }
}

// ── Numbers ──────────────────────────────────────────────────────────────────────────────────────────────────

fn sorted(xs: &[f64]) -> Vec<f64> {
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    s
}

fn median(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let s = sorted(xs);
    let m = s.len() >> 1;
    Some(if s.len() % 2 == 1 {
        s[m]
    } else {
        (s[m - 1] + s[m]) / 2.0
    })
}

fn r1(x: Option<f64>) -> Option<f64> {
    x.map(|x| jsutil::round(x * 10.0) / 10.0)
}

fn num(x: Option<f64>) -> Option<Num> {
    x.map(Num)
}

/// `Math.max(a, b)`.
fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || (a == b && a.is_sign_positive()) {
        a
    } else {
        b
    }
}

const SECTORS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
fn sector(b: f64) -> &'static str {
    SECTORS[(jsutil::round((((b % 360.0) + 360.0) % 360.0) / 45.0) % 8.0) as usize]
}
const DIST: [(f64, f64, &str); 4] = [
    (0.0, 1000.0, "< 620 miles"),
    (1000.0, 3000.0, "620 to 1,900"),
    (3000.0, 6000.0, "1,900 to 3,700"),
    (6000.0, 99999.0, "3,700 miles +"),
];
pub const NEAR_KM: f64 = 1000.0;
pub const MIN_NEIGHBORS: usize = 6;
pub const MIN_HOURS: usize = 3;
pub const MIN_PAIRS: usize = 20;
pub const DEAD_DB: f64 = 1.0;

/// Two modes agree when either is unknown.
pub fn mode_ok(a: Option<&str>, b: Option<&str>) -> bool {
    match (a.filter(|x| !x.is_empty()), b.filter(|x| !x.is_empty())) {
        (Some(a), Some(b)) => a.to_uppercase() == b.to_uppercase(),
        _ => true,
    }
}

/// Power into the feed line during a transmission, and whether a meter measured it.
pub fn feed_power(watts: Option<f64>, fwd: Option<f64>, swr: Option<f64>) -> Option<(f64, bool)> {
    if let Some(fwd) = fwd.filter(|f| *f > 0.0) {
        let g = swr
            .filter(|s| *s > 1.0)
            .map_or(0.0, |s| (s - 1.0) / (s + 1.0));
        return Some((fwd * (1.0 - g * g), true));
    }
    watts.filter(|w| *w > 0.0).map(|w| (w, false))
}

/// SNR as if 100 W reached the feed line.
pub fn adj100(snr: f64, w: f64) -> f64 {
    snr - 10.0 * v8math::log10(w / 100.0)
}

pub fn pct(db: Option<f64>) -> Option<f64> {
    db.map(|db| jsutil::round(100.0 * v8math::pow10(db / 10.0)))
}

// ── Where ────────────────────────────────────────────────────────────────────────────────────────────────────

/// The live station at a moment (`stationAt`) and the path from it to a grid (`geoFor`).
pub struct Where<'a> {
    stations: &'a [Station],
    tz: Option<&'a str>,
    at: HashMap<i64, Option<usize>>,
    paths: HashMap<(usize, String), Option<geo::Path>>,
}

impl<'a> Where<'a> {
    pub fn new(stations: &'a [Station], tz: Option<&'a str>) -> Self {
        Where {
            stations,
            tz,
            at: HashMap::new(),
            paths: HashMap::new(),
        }
    }

    fn index(&mut self, ms: f64) -> Option<usize> {
        let k = (ms / 900_000.0).floor() as i64;
        let (stations, tz) = (self.stations, self.tz);
        *self.at.entry(k).or_insert_with(|| {
            let day = local_day_ms(k.saturating_mul(900_000), tz).unwrap_or_default();
            let st = live_station(stations, &day)?;
            stations.iter().position(|s| std::ptr::eq(s, st))
        })
    }

    /// Whether the station live at a moment is the one asked for (any, when none is).
    pub fn in_station(&mut self, want: Option<&str>, ms: f64) -> bool {
        match want.filter(|w| !w.is_empty()) {
            None => true,
            Some(w) => self.index(ms).is_some_and(|i| self.stations[i].id == w),
        }
    }

    pub fn path(&mut self, ms: f64, grid: &str) -> Option<geo::Path> {
        let i = self.index(ms)?;
        if grid.is_empty() {
            return None;
        }
        let stations = self.stations;
        *self.paths.entry((i, grid.to_string())).or_insert_with(|| {
            let me = grid_to_lat_lon(&stations[i].grid)?;
            Some(path_to(me, grid_to_lat_lon(grid)?))
        })
    }
}

// ── Comparisons ──────────────────────────────────────────────────────────────────────────────────────────────

/// One comparison: our SNR minus one neighbor's, for one far station, in one 10-minute slot.
#[derive(Debug, Clone)]
pub struct Cell {
    pub v: f64,
    pub nbr: Arc<str>,
    pub far: Arc<str>,
    pub hour: i64,
    pub band: Arc<str>,
    pub geo: Option<geo::Path>,
}

/// A neighbor, a far station and the 10 minutes.
type Slot = (Arc<str>, Arc<str>, i64);

/// `cellsOf`, fed one raw difference at a time: the median within each neighbor, far station and 10 minutes.
#[derive(Default)]
pub struct Cells {
    by: IndexMap<Slot, (Vec<f64>, Cell)>,
    band: Arc<str>,
    names: HashSet<Arc<str>>,
}

impl Cells {
    pub fn new(band: &str) -> Self {
        Cells {
            band: band.into(),
            ..Default::default()
        }
    }

    fn name(&mut self, s: &str) -> Arc<str> {
        if let Some(n) = self.names.get(s) {
            return n.clone();
        }
        let n: Arc<str> = s.into();
        self.names.insert(n.clone());
        n
    }

    pub fn push(&mut self, v: f64, nbr: &str, far: &str, at_ms: f64, geo: Option<geo::Path>) {
        let (nbr, far) = (self.name(nbr), self.name(far));
        let slot = (at_ms / 600_000.0).floor() as i64;
        let band = self.band.clone();
        self.by
            .entry((nbr.clone(), far.clone(), slot))
            .or_insert_with(|| {
                (
                    Vec::with_capacity(1),
                    Cell {
                        v: 0.0,
                        nbr,
                        far,
                        hour: (at_ms / 3_600_000.0).floor() as i64,
                        band,
                        geo,
                    },
                )
            })
            .0
            .push(v);
    }

    pub fn finish(self) -> Vec<Cell> {
        self.by
            .into_values()
            .map(|(vs, mut c)| {
                c.v = median(&vs).unwrap_or(f64::NAN);
                c
            })
            .collect()
    }
}

/// Rows by a name and the 10 minutes they fall in (`bySlot`); `at` is in seconds.
pub struct BySlot<T> {
    by: HashMap<String, HashMap<i64, Vec<(f64, T)>>>,
}

impl<T> Default for BySlot<T> {
    fn default() -> Self {
        BySlot { by: HashMap::new() }
    }
}

impl<T> BySlot<T> {
    pub fn push(&mut self, name: &str, at: f64, row: T) {
        let k = (at / 600.0).floor() as i64;
        if !self.by.contains_key(name) {
            self.by.insert(name.to_string(), HashMap::new());
        }
        if let Some(m) = self.by.get_mut(name) {
            m.entry(k).or_default().push((at, row));
        }
    }
    pub fn knows(&self, name: &str) -> bool {
        self.by.contains_key(name)
    }
    /// The rows of `who` within `s` seconds of `at`.
    pub fn near(&self, who: &str, at: f64, s: f64) -> impl Iterator<Item = &(f64, T)> {
        let m = self.by.get(who);
        let (lo, hi) = (
            ((at - s) / 600.0).floor() as i64,
            ((at + s) / 600.0).floor() as i64,
        );
        m.into_iter().flat_map(move |m| {
            (lo..=hi)
                .filter_map(move |k| m.get(&k))
                .flatten()
                .filter(move |(t, _)| (t - at).abs() <= s)
        })
    }
}

const T95: [f64; 30] = [
    12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.16,
    2.145, 2.131, 2.12, 2.11, 2.101, 2.093, 2.086, 2.08, 2.074, 2.069, 2.064, 2.06, 2.056, 2.052,
    2.048, 2.045, 2.042,
];
fn t95(df: i64) -> f64 {
    if df < 1 {
        f64::INFINITY
    } else if df <= 30 {
        T95[df as usize - 1]
    } else {
        1.96 + 2.5 / df as f64
    }
}
fn mean(xs: &[f64]) -> f64 {
    xs.iter().fold(0.0, |a, x| a + x) / xs.len() as f64
}
/// Squared standard error of the mean.
fn se2(xs: &[f64]) -> f64 {
    if xs.len() < 2 {
        return f64::INFINITY;
    }
    let m = mean(xs);
    // `(x - m) ** 2` is x*x to the last bit
    xs.iter().fold(0.0, |a, x| a + (x - m) * (x - m)) / (xs.len() - 1) as f64 / xs.len() as f64
}
/// The median of each group's values, groups in the order first seen.
fn medians<'a, K: std::hash::Hash + Eq>(
    cells: impl Iterator<Item = &'a Cell>,
    key: impl Fn(&'a Cell) -> K,
) -> IndexMap<K, f64> {
    let mut by: IndexMap<K, Vec<f64>> = IndexMap::new();
    for c in cells {
        by.entry(key(c)).or_default().push(c.v);
    }
    by.into_iter()
        .map(|(k, vs)| (k, median(&vs).unwrap_or(f64::NAN)))
        .collect()
}
fn range95(per_neighbor: &[f64], hours: &[&[f64]]) -> (f64, f64, f64) {
    let mid = mean(per_neighbor);
    let least = hours
        .iter()
        .map(|h| h.len())
        .chain([per_neighbor.len()])
        .min()
        .unwrap_or(0);
    let w = t95(least as i64 - 1)
        * (se2(per_neighbor) + hours.iter().fold(0.0, |a, h| a + se2(h))).sqrt();
    (mid, mid - w, mid + w)
}
fn hourly<'a>(cells: impl Iterator<Item = &'a Cell>) -> Vec<f64> {
    medians(cells, |c| c.hour).into_values().collect()
}

pub fn word_for(m: f64, lo: f64, hi: f64) -> &'static str {
    if lo > 0.0 && m >= DEAD_DB {
        "ahead"
    } else if hi < 0.0 && m <= -DEAD_DB {
        "behind"
    } else if lo >= -DEAD_DB && hi <= DEAD_DB {
        "even"
    } else {
        "unclear"
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Judged {
    pub db: Option<Num>,
    pub lo: Option<Num>,
    pub hi: Option<Num>,
    pub pct: Option<Num>,
    pub pct_lo: Option<Num>,
    pub pct_hi: Option<Num>,
    pub word: Option<&'static str>,
    pub ok: bool,
    pub pairs: usize,
    pub neighbors: Vec<String>,
    pub hours: usize,
    pub receivers: usize,
    pub needed: Option<usize>,
}

/// Standing against the neighbors from a set of cells.
pub fn judge<'a>(cells: impl Iterator<Item = &'a Cell> + Clone) -> Judged {
    let per = medians(cells.clone(), |c| &*c.nbr);
    let mut neighbors: Vec<String> = per.keys().map(|k| k.to_string()).collect();
    neighbors.sort();
    let hours = cells.clone().map(|c| c.hour).collect::<HashSet<_>>().len();
    let receivers = cells.clone().map(|c| &*c.far).collect::<HashSet<_>>().len();
    let pairs = cells.clone().count();
    let ok = neighbors.len() >= MIN_NEIGHBORS && hours >= MIN_HOURS && pairs >= MIN_PAIRS;
    let r = ok.then(|| {
        let vals: Vec<f64> = per.values().copied().collect();
        range95(&vals, &[&hourly(cells.clone())])
    });
    let db = r1(r.map(|r| r.0));
    let (lo, hi) = (r1(r.map(|r| r.1)), r1(r.map(|r| r.2)));
    Judged {
        db: num(db),
        lo: num(lo),
        hi: num(hi),
        pct: num(pct(db)),
        pct_lo: num(pct(lo)),
        pct_hi: num(pct(hi)),
        word: r.map(|r| word_for(r.0, r.1, r.2)),
        ok,
        pairs,
        neighbors,
        hours,
        receivers,
        needed: (!ok).then(|| MIN_PAIRS.saturating_sub(pairs)),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub change: Option<Num>,
    pub lo: Option<Num>,
    pub hi: Option<Num>,
    pub word: Option<&'static str>,
    pub neighbors: Vec<String>,
    pub bands: Vec<String>,
}

/// B minus A, paired neighbor by neighbor and band by band.
pub fn paired_change<'a>(
    a: impl Iterator<Item = &'a Cell> + Clone,
    b: impl Iterator<Item = &'a Cell> + Clone,
) -> Change {
    let key = |c: &'a Cell| (&*c.band, &*c.nbr);
    let (ma, mb) = (medians(a.clone(), key), medians(b.clone(), key));
    let mut per: IndexMap<&str, Vec<f64>> = IndexMap::new();
    let mut band_set: IndexSet<&str> = IndexSet::new();
    for (k, va) in &ma {
        let Some(vb) = mb.get(k) else { continue };
        band_set.insert(k.0);
        per.entry(k.1).or_default().push(vb - va);
    }
    let mut neighbors: Vec<String> = per.keys().map(|k| k.to_string()).collect();
    neighbors.sort();
    let bands: Vec<String> = band_set.iter().map(|b| b.to_string()).collect();
    let none = |change: Option<f64>, neighbors, bands| Change {
        change: num(change),
        lo: None,
        hi: None,
        word: None,
        neighbors,
        bands,
    };
    if per.is_empty() {
        return none(None, neighbors, bands);
    }
    let both = |c: &&'a Cell| ma.contains_key(&key(c)) && mb.contains_key(&key(c));
    let (ca, cb) = (a.filter(both), b.filter(both));
    let (ha, hb) = (hourly(ca.clone()), hourly(cb.clone()));
    let vals: Vec<f64> = per.values().map(|v| mean(v)).collect();
    let change = mean(&vals);
    if per.len() < MIN_NEIGHBORS
        || ha.len().min(hb.len()) < MIN_HOURS
        || ca.count().min(cb.count()) < MIN_PAIRS
    {
        return none(r1(Some(change)), neighbors, bands);
    }
    let r = range95(&vals, &[&ha, &hb]);
    Change {
        change: num(r1(Some(change))),
        lo: num(r1(Some(r.1))),
        hi: num(r1(Some(r.2))),
        word: Some(word_for(change, r.1, r.2)),
        neighbors,
        bands,
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Power {
    pub measured: usize,
    pub set_only: usize,
    pub none: usize,
}

/// Every comparison against the neighbors on one band in one span.
#[derive(Default)]
pub struct BandData {
    pub psk: Vec<Cell>,
    pub wspr: Vec<Cell>,
    pub rx: Vec<Cell>,
    pub power: Power,
}

#[derive(Debug, Clone, Default)]
pub struct Tx {
    pub start: f64,
    pub end: f64,
    pub watts: Option<f64>,
    pub fwd: Option<f64>,
    pub swr: Option<f64>,
    pub swr_peak: Option<f64>,
    pub alc: Option<f64>,
}

/// The transmissions on a band in a span (`txOf`): rows read from `from - 60 s`, by start.
pub struct TxLog {
    rows: Vec<Tx>,
    from: f64,
}

impl TxLog {
    pub fn new(mut rows: Vec<Tx>, s: &Span, w: &mut Where) -> Self {
        rows.retain(|t| w.in_station(s.station.as_deref(), t.start));
        TxLog { rows, from: s.from }
    }
    /// The feed-line power at a moment (reports are stamped with our slot).
    pub fn power_at(&self, ms: f64) -> Option<(f64, bool)> {
        let (mut lo, mut hi) = (0i64, self.rows.len() as i64 - 1);
        while lo <= hi {
            let m = (lo + hi) >> 1;
            let t = &self.rows[m as usize];
            if t.end + 20_000.0 < ms {
                lo = m + 1;
            } else if t.start - 20_000.0 > ms {
                hi = m - 1;
            } else {
                return feed_power(t.watts, t.fwd, t.swr);
            }
        }
        None
    }
    /// The transmissions of the span itself.
    pub fn tx(&self) -> impl Iterator<Item = &Tx> + Clone {
        let from = self.from;
        self.rows.iter().filter(move |t| t.start >= from)
    }
}

// ── Raw figures ──────────────────────────────────────────────────────────────────────────────────────────────

/// One report or decode, for the raw figures.
pub struct Hit<'a> {
    pub call: &'a str,
    pub at: f64,
    pub snr: Option<f64>,
    pub adj: Option<f64>,
    pub grid: &'a str,
}

/// `summarize`, fed one report at a time.
#[derive(Default)]
pub struct Summary {
    calls: IndexMap<String, (f64, String)>,
    per10: HashMap<i64, HashSet<usize>>,
    snrs: Vec<f64>,
    adjs: Vec<f64>,
    reports: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Farthest {
    pub call: String,
    pub km: Num,
}
#[derive(Debug, Clone, Serialize)]
pub struct DistCount {
    pub label: &'static str,
    pub stations: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Heard {
    pub reports: usize,
    pub stations: usize,
    /// Dropped from every answer (`dropCalls`).
    #[serde(skip)]
    pub calls: Vec<String>,
    #[serde(rename = "perActive10min")]
    pub per_active_10min: Option<Num>,
    #[serde(rename = "medianSnr")]
    pub median_snr: Option<Num>,
    #[serde(rename = "medianSnr100W")]
    pub median_snr_100w: Option<Num>,
    #[serde(rename = "medianKm")]
    pub median_km: Option<Num>,
    pub farthest: Option<Farthest>,
    pub distance: Vec<DistCount>,
}

impl Summary {
    pub fn add(&mut self, h: &Hit) {
        self.reports += 1;
        let id = match self.calls.get_full_mut(h.call) {
            Some((i, _, c)) => {
                if c.1.is_empty() && !h.grid.is_empty() {
                    c.1 = h.grid.to_string();
                }
                i
            }
            None => {
                self.calls
                    .insert_full(h.call.to_string(), (h.at, h.grid.to_string()))
                    .0
            }
        };
        self.per10
            .entry((h.at / 600_000.0).floor() as i64)
            .or_default()
            .insert(id);
        if let Some(s) = h.snr {
            self.snrs.push(s);
        }
        if let Some(a) = h.adj {
            self.adjs.push(a);
        }
    }

    pub fn finish(self, buckets: usize, w: &mut Where) -> Heard {
        let mut distance: Vec<DistCount> = DIST
            .iter()
            .map(|d| DistCount {
                label: d.2,
                stations: 0,
            })
            .collect();
        let mut farthest: Option<(&String, f64)> = None;
        let mut kms = vec![];
        for (c, (at, grid)) in &self.calls {
            let Some(p) = w.path(*at, grid) else { continue };
            kms.push(p.km);
            if let Some(i) = DIST.iter().position(|d| p.km >= d.0 && p.km < d.1) {
                distance[i].stations += 1;
            }
            // the kept figure is the rounded one, as the TypeScript compares against it
            if farthest.is_none_or(|f| p.km > f.1) {
                farthest = Some((c, jsutil::round(p.km)));
            }
        }
        let farthest = farthest.map(|(c, km)| Farthest {
            call: c.clone(),
            km: Num(km),
        });
        let in_10: usize = self.per10.values().map(HashSet::len).sum();
        Heard {
            reports: self.reports,
            stations: self.calls.len(),
            per_active_10min: num(
                (buckets > 0).then(|| jsutil::round(in_10 as f64 / buckets as f64 * 10.0) / 10.0)
            ),
            median_snr: num(r1(median(&self.snrs))),
            median_snr_100w: num(r1(median(&self.adjs))),
            median_km: num(median(&kms).map(jsutil::round)),
            farthest,
            distance,
            calls: self.calls.into_keys().collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TxFigures {
    pub minutes: Num,
    pub transmissions: usize,
    pub watts: Option<Num>,
    pub fwd: Option<Num>,
    pub measured: usize,
    pub set_only: usize,
    pub no_power: usize,
    pub swr: Option<Num>,
    pub swr_peak: Option<Num>,
    pub alc: Option<Num>,
}

pub fn tx_figures<'a>(tx: impl Iterator<Item = &'a Tx> + Clone) -> TxFigures {
    let of = |f: fn(&Tx) -> Option<f64>| tx.clone().filter_map(f).collect::<Vec<f64>>();
    let swrs = of(|t| t.swr);
    let pw: Vec<Option<(f64, bool)>> = tx
        .clone()
        .map(|t| feed_power(t.watts, t.fwd, t.swr))
        .collect();
    TxFigures {
        minutes: Num(jsutil::round(
            tx.clone().fold(0.0, |n, t| n + (t.end - t.start)) / 60_000.0,
        )),
        transmissions: pw.len(),
        watts: num(r1(median(&of(|t| t.watts)))),
        fwd: num(r1(median(&of(|t| t.fwd)))),
        measured: pw.iter().filter(|p| p.is_some_and(|p| p.1)).count(),
        set_only: pw.iter().filter(|p| p.is_some_and(|p| !p.1)).count(),
        no_power: pw.iter().filter(|p| p.is_none()).count(),
        swr: num(median(&swrs).map(|m| jsutil::round(m * 100.0) / 100.0)),
        swr_peak: num(tx.clone().any(|t| t.swr_peak.is_some()).then(|| {
            tx.clone()
                .fold(0.0, |m, t| max(m, t.swr_peak.unwrap_or(0.0)))
        })),
        alc: num(r1(median(&of(|t| t.alc)))),
    }
}

/// Raw figures for one band in one span.
#[derive(Debug, Clone)]
pub struct Context {
    pub tx: TxFigures,
    pub psk: Heard,
    pub rbn: Heard,
    pub wspr: Heard,
    pub rx: Heard,
    pub tune: Vec<serde_json::Value>,
    pub qsos: i64,
    pub active_minutes: u32,
    pub hours: [u32; 24],
}

/// Minutes active in each UTC hour, from the 10-minute buckets with a transmission or a decode.
pub fn active_hours(buckets: impl Iterator<Item = i64>) -> [u32; 24] {
    let mut hours = [0u32; 24];
    let mut seen = HashSet::new();
    for b in buckets {
        if seen.insert(b) {
            hours[(b.saturating_mul(600).div_euclid(3600).rem_euclid(24)) as usize] += 10;
        }
    }
    hours
}

#[derive(Debug, Clone, Serialize)]
pub struct Solar {
    pub hours: usize,
    pub sfi: Option<Num>,
    pub a: Option<Num>,
    #[serde(rename = "kMax")]
    pub k_max: Option<Num>,
}

/// `solarIn` from the hourly rows (sfi, a, k).
pub fn solar(rows: &[[Option<f64>; 3]]) -> Solar {
    let col = |i: usize| rows.iter().filter_map(|r| r[i]).collect::<Vec<f64>>();
    let k = col(2);
    Solar {
        hours: rows.len(),
        sfi: num(r1(median(&col(0)))),
        a: num(r1(median(&col(1)))),
        k_max: num(k.iter().copied().reduce(max)),
    }
}

// ── The answers ──────────────────────────────────────────────────────────────────────────────────────────────

/// What the server reads for the answers.
pub trait Source {
    type Error;
    /// What will be asked for, all of it known before the first answer: a source may work it out on several threads.
    /// With `false` only the comparisons are needed, not the raw figures.
    fn ahead(&mut self, _: Vec<(Span, String, bool)>) -> Result<(), Self::Error> {
        Ok(())
    }
    fn band_data(&mut self, s: &Span, band: &str) -> Result<BandData, Self::Error>;
    fn context(&mut self, s: &Span, band: &str) -> Result<Context, Self::Error>;
    fn solar(&mut self, from: f64, to: f64) -> Result<Solar, Self::Error>;
    /// `bandsIn`: every band with activity between two moments.
    fn bands_in(&mut self, from: f64, to: f64) -> Result<Vec<String>, Self::Error>;
}

/// `parseFloat` of a band, for sorting by frequency: None where it would not be a number.
pub fn band_number(band: &str) -> Option<f64> {
    let digits: String = band.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn by_freq(list: &mut [String]) {
    list.sort_by(|x, y| {
        band_number(y)
            .partial_cmp(&band_number(x))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn span_of(vs: &[Variant], p: &Period, band: &str, now: f64) -> Option<Span> {
    if p.bands
        .as_ref()
        .is_some_and(|b| !b.is_empty() && !b.contains(&band.to_uppercase()))
    {
        return None;
    }
    let Some(id) = p.variant else {
        return Some(Span {
            from: p.from.0,
            to: p.to.0,
            station: p.station.clone(),
        });
    };
    let v = vs.iter().find(|x| x.id == id)?;
    let (from, to) = variant_span(vs, v, band, now)?;
    Some(Span {
        from,
        to,
        station: (!v.station.is_empty()).then(|| v.station.clone()),
    })
}

fn bands_of<S: Source>(
    src: &mut S,
    p: &Period,
    asked: &[String],
    now: f64,
) -> Result<Vec<String>, S::Error> {
    let mut list: Vec<String> = if asked.is_empty() {
        let to = if p.variant.is_some() { now } else { p.to.0 };
        let set: IndexSet<String> = src.bands_in(p.from.0, to)?.into_iter().collect();
        set.into_iter().collect()
    } else {
        asked.iter().map(|x| x.to_uppercase()).collect()
    };
    list.retain(|b| {
        p.bands
            .as_ref()
            .is_none_or(|x| x.is_empty() || x.contains(b))
    });
    by_freq(&mut list);
    Ok(list)
}

/// Transmit headline source: WSPR when it has enough, else PSK Reporter.
fn tx_source(psk: &Judged, wspr: &Judged) -> &'static str {
    if wspr.ok {
        "wspr"
    } else if psk.ok {
        "psk"
    } else if wspr.pairs > psk.pairs {
        "wspr"
    } else {
        "psk"
    }
}

#[derive(Serialize)]
struct Side {
    psk: Judged,
    wspr: Judged,
    rx: Judged,
    power: Power,
    tx: TxFigures,
    psk_: Heard,
    rbn: Heard,
    wspr_: Heard,
    rx_: Heard,
    qsos: i64,
    tune: Vec<serde_json::Value>,
    #[serde(rename = "activeMinutes")]
    active_minutes: u32,
}

fn side(d: &BandData, c: Context) -> Side {
    Side {
        psk: judge(d.psk.iter()),
        wspr: judge(d.wspr.iter()),
        rx: judge(d.rx.iter()),
        power: d.power,
        tx: c.tx,
        psk_: c.psk,
        rbn: c.rbn,
        wspr_: c.wspr,
        rx_: c.rx,
        qsos: c.qsos,
        tune: c.tune,
        active_minutes: c.active_minutes,
    }
}

#[derive(Serialize)]
struct Changes {
    psk: Change,
    wspr: Change,
    rx: Change,
}

#[derive(Serialize)]
pub struct CompareBand {
    band: String,
    a: Side,
    b: Side,
    change: Changes,
    #[serde(rename = "sameHours")]
    same_hours: Option<Num>,
}

#[derive(Serialize)]
pub struct PeriodSolar {
    #[serde(flatten)]
    period: Period,
    solar: Solar,
}

#[derive(Serialize)]
pub struct Compare {
    a: PeriodSolar,
    b: PeriodSolar,
    bands: Vec<CompareBand>,
}

pub fn compare<S: Source>(
    src: &mut S,
    vs: &[Variant],
    now: f64,
    a: Period,
    b: Period,
    asked: &[String],
) -> Result<Compare, S::Error> {
    let list = if asked.is_empty() {
        let mut set: IndexSet<String> = bands_of(src, &a, &[], now)?.into_iter().collect();
        set.extend(bands_of(src, &b, &[], now)?);
        let mut l: Vec<String> = set.into_iter().collect();
        by_freq(&mut l);
        l
    } else {
        let mut l: Vec<String> = asked.iter().map(|x| x.to_uppercase()).collect();
        by_freq(&mut l);
        l
    };
    let mut need = vec![];
    for band in &list {
        if let (Some(sa), Some(sb)) = (span_of(vs, &a, band, now), span_of(vs, &b, band, now)) {
            need.extend([(sa, band.clone(), true), (sb, band.clone(), true)]);
        }
    }
    src.ahead(need)?;
    let mut bands = vec![];
    for band in list {
        let (Some(sa), Some(sb)) = (span_of(vs, &a, &band, now), span_of(vs, &b, &band, now))
        else {
            continue;
        };
        let (da, db) = (src.band_data(&sa, &band)?, src.band_data(&sb, &band)?);
        let (ca, cb) = (src.context(&sa, &band)?, src.context(&sb, &band)?);
        let overlap: u32 = ca
            .hours
            .iter()
            .zip(cb.hours)
            .map(|(h, o)| (*h).min(o))
            .sum();
        let least = ca.active_minutes.min(cb.active_minutes);
        let same_hours =
            num((least > 0).then(|| jsutil::round(f64::from(overlap) / f64::from(least) * 100.0)));
        let change = Changes {
            psk: paired_change(da.psk.iter(), db.psk.iter()),
            wspr: paired_change(da.wspr.iter(), db.wspr.iter()),
            rx: paired_change(da.rx.iter(), db.rx.iter()),
        };
        bands.push(CompareBand {
            band,
            a: side(&da, ca),
            b: side(&db, cb),
            change,
            same_hours,
        });
    }
    let sa = src.solar(a.from.0, a.to.0)?;
    let sb = src.solar(b.from.0, b.to.0)?;
    Ok(Compare {
        a: PeriodSolar {
            period: a,
            solar: sa,
        },
        b: PeriodSolar {
            period: b,
            solar: sb,
        },
        bands,
    })
}

#[derive(Serialize)]
pub struct ScoreBand {
    band: String,
    source: &'static str,
    tx: Judged,
    psk: Judged,
    wspr: Judged,
    rx: Judged,
    #[serde(rename = "txMinutes")]
    tx_minutes: Num,
    watts: Option<Num>,
}

#[derive(Serialize)]
struct Distance {
    key: &'static str,
    label: &'static str,
    tx: Judged,
    rx: Judged,
}
#[derive(Serialize)]
struct Sector {
    sector: &'static str,
    tx: Judged,
    rx: Judged,
}
#[derive(Serialize)]
struct Unplaced {
    tx: usize,
    rx: usize,
}
#[derive(Serialize)]
struct Previous {
    label: String,
    variants: Vec<i64>,
    source: &'static str,
    tx: Change,
    other: Change,
    rx: Change,
    near: Change,
    far: Change,
}

#[derive(Serialize)]
pub struct Score {
    period: Period,
    source: &'static str,
    tx: Judged,
    psk: Judged,
    wspr: Judged,
    rx: Judged,
    power: Power,
    distance: Vec<Distance>,
    unplaced: Unplaced,
    sectors: Vec<Sector>,
    bands: Vec<ScoreBand>,
    previous: Option<Previous>,
}

fn near(c: &&Cell) -> bool {
    c.geo.is_some_and(|g| g.km < NEAR_KM)
}
fn far(c: &&Cell) -> bool {
    c.geo.is_some_and(|g| g.km >= NEAR_KM)
}

pub fn scorecard<S: Source>(
    src: &mut S,
    vs: &[Variant],
    now: f64,
    p: Period,
    asked: &[String],
) -> Result<Score, S::Error> {
    let mut per: Vec<(ScoreBand, BandData, bool)> = vec![];
    let list = bands_of(src, &p, asked, now)?;
    let current = p.variant.and_then(|id| vs.iter().find(|v| v.id == id));
    let mut need = vec![];
    for band in &list {
        let Some(s) = span_of(vs, &p, band, now) else {
            continue;
        };
        need.push((s, band.clone(), true));
        // the variant before is asked for further down
        if let Some(pv) = current.and_then(|cur| variant_before(vs, cur, band))
            && let Some((from, to)) = variant_span(vs, pv, band, now)
        {
            let station = (!pv.station.is_empty()).then(|| pv.station.clone());
            need.push((Span { from, to, station }, band.clone(), false));
        }
    }
    src.ahead(need)?;
    for band in list {
        let Some(s) = span_of(vs, &p, &band, now) else {
            continue;
        };
        let d = src.band_data(&s, &band)?;
        let c = src.context(&s, &band)?;
        let (psk, wspr) = (judge(d.psk.iter()), judge(d.wspr.iter()));
        let source = tx_source(&psk, &wspr);
        let row = ScoreBand {
            band,
            source,
            tx: if source == "wspr" {
                wspr.clone()
            } else {
                psk.clone()
            },
            psk,
            wspr,
            rx: judge(d.rx.iter()),
            tx_minutes: c.tx.minutes,
            watts: c.tx.fwd.or(c.tx.watts),
        };
        let shown =
            row.psk.pairs > 0 || row.wspr.pairs > 0 || row.rx.pairs > 0 || row.tx_minutes.0 > 0.0;
        per.push((row, d, shown));
    }
    let mut power = Power::default();
    for (_, d, _) in &per {
        power.measured += d.power.measured;
        power.set_only += d.power.set_only;
        power.none += d.power.none;
    }
    per.retain(|x| x.2);
    let all_psk = per.iter().flat_map(|x| x.1.psk.iter());
    let all_wspr = per.iter().flat_map(|x| x.1.wspr.iter());
    let all_rx = per.iter().flat_map(|x| x.1.rx.iter());
    let psk = judge(all_psk.clone());
    let wspr = judge(all_wspr.clone());
    let source = tx_source(&psk, &wspr);
    let tx_cells: Vec<&Cell> = if source == "wspr" {
        all_wspr.collect()
    } else {
        all_psk.collect()
    };
    let rx_cells: Vec<&Cell> = all_rx.clone().collect();
    let placed = |cells: &[&Cell]| {
        let c = || cells.iter().copied();
        let sectors: Vec<Judged> = SECTORS
            .iter()
            .map(|x| judge(c().filter(|c| c.geo.is_some_and(|g| sector(g.bearing) == *x))))
            .collect();
        (
            judge(c().filter(near)),
            judge(c().filter(far)),
            sectors,
            c().filter(|c| c.geo.is_none()).count(),
        )
    };
    let (tx_near, tx_far, tx_sectors, tx_unplaced) = placed(&tx_cells);
    let (rx_near, rx_far, rx_sectors, rx_unplaced) = placed(&rx_cells);
    // the variant before, per band, paired per neighbor
    let mut previous = None;
    if let Some(cur) = current {
        let (mut bp, mut bw, mut br) = (vec![], vec![], vec![]);
        let (mut ap, mut aw, mut ar) = (vec![], vec![], vec![]);
        let mut used: Vec<&Variant> = vec![];
        for (row, data, _) in &per {
            let Some(pv) = variant_before(vs, cur, &row.band) else {
                continue;
            };
            let Some((from, to)) = variant_span(vs, pv, &row.band, now) else {
                continue;
            };
            if !used.iter().any(|u| u.id == pv.id) {
                used.push(pv);
            }
            let station = (!pv.station.is_empty()).then(|| pv.station.clone());
            let d = src.band_data(&Span { from, to, station }, &row.band)?;
            bp.extend(d.psk);
            bw.extend(d.wspr);
            br.extend(d.rx);
            ap.extend(data.psk.iter());
            aw.extend(data.wspr.iter());
            ar.extend(data.rx.iter());
        }
        if !used.is_empty() {
            let cw = paired_change(bw.iter(), aw.iter().copied());
            let cp = paired_change(bp.iter(), ap.iter().copied());
            let from_wspr = cw.lo.is_some();
            let (before, after): (&Vec<Cell>, &Vec<&Cell>) =
                if from_wspr { (&bw, &aw) } else { (&bp, &ap) };
            let n = paired_change(
                before.iter().filter(near),
                after.iter().copied().filter(near),
            );
            let f = paired_change(before.iter().filter(far), after.iter().copied().filter(far));
            let (tx, other) = if from_wspr { (cw, cp) } else { (cp, cw) };
            previous = Some(Previous {
                label: used
                    .iter()
                    .map(|v| v.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / "),
                variants: used.iter().map(|v| v.id).collect(),
                source: if from_wspr { "wspr" } else { "psk" },
                tx,
                other,
                rx: paired_change(br.iter(), ar.iter().copied()),
                near: n,
                far: f,
            });
        }
    }
    let rx = judge(all_rx);
    let sectors = SECTORS
        .iter()
        .zip(tx_sectors.into_iter().zip(rx_sectors))
        .map(|(sector, (tx, rx))| Sector { sector, tx, rx })
        .collect();
    Ok(Score {
        period: p,
        source,
        tx: if source == "wspr" {
            wspr.clone()
        } else {
            psk.clone()
        },
        psk,
        wspr,
        rx,
        power,
        distance: vec![
            Distance {
                key: "near",
                label: "Near (to 620 mi)",
                tx: tx_near,
                rx: rx_near,
            },
            Distance {
                key: "far",
                label: "Far (over 620 mi)",
                tx: tx_far,
                rx: rx_far,
            },
        ],
        unplaced: Unplaced {
            tx: tx_unplaced,
            rx: rx_unplaced,
        },
        sectors,
        bands: per.into_iter().map(|x| x.0).collect(),
        previous,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Day {
    day: String,
    source: &'static str,
    tx: Judged,
    other: Judged,
    rx: Judged,
    tx_minutes: Num,
    watts: Option<Num>,
    swr: Option<Num>,
    qsos: i64,
    heard_by: usize,
    heard_per10: Option<Num>,
    #[serde(rename = "snr100W")]
    snr_100w: Option<Num>,
    farthest_km: Option<Num>,
    heard: usize,
    rx_snr: Option<Num>,
    sfi: Option<Num>,
    k_max: Option<Num>,
}

/// Station day by station day for one band. None when a day has no start (see [`day_start`]).
pub fn daily<S: Source>(
    src: &mut S,
    band: &str,
    days: i64,
    now: i64,
    tz: Option<&str>,
) -> Result<Option<Vec<Day>>, S::Error> {
    let mut out = vec![];
    let Some(today) = station_day(now, tz) else {
        return Ok(None);
    };
    let mut all = vec![];
    for i in (0..days).rev() {
        let Some(day) = shift_day(&today, -i) else {
            return Ok(None);
        };
        let next = shift_day(&day, 1);
        let (Some(from), Some(to)) = (day_start(&day, tz), next.and_then(|n| day_start(&n, tz)))
        else {
            return Ok(None);
        };
        all.push((
            day,
            Span {
                from: from as f64,
                to: to as f64,
                station: None,
            },
        ));
    }
    src.ahead(
        all.iter()
            .map(|(_, s)| (s.clone(), band.to_string(), true))
            .collect(),
    )?;
    for (day, s) in all {
        let c = src.context(&s, band)?;
        if c.tx.transmissions == 0
            && c.rx.reports == 0
            && c.psk.reports == 0
            && c.wspr.reports == 0
            && c.rbn.reports == 0
            && day != today
        {
            continue;
        }
        let d = src.band_data(&s, band)?;
        let (psk, wspr) = (judge(d.psk.iter()), judge(d.wspr.iter()));
        let source = tx_source(&psk, &wspr);
        let rx = judge(d.rx.iter());
        let sol = src.solar(s.from, s.to)?;
        let (tx, other) = if source == "wspr" {
            (wspr, psk)
        } else {
            (psk, wspr)
        };
        let heard_by: HashSet<&String> = c
            .psk
            .calls
            .iter()
            .chain(&c.wspr.calls)
            .chain(&c.rbn.calls)
            .collect();
        let km = |h: &Heard| h.farthest.as_ref().map_or(0.0, |f| f.km.0);
        let farthest = max(km(&c.psk), km(&c.wspr));
        out.push(Day {
            day,
            source,
            tx,
            other,
            rx,
            tx_minutes: c.tx.minutes,
            watts: c.tx.fwd.or(c.tx.watts),
            swr: c.tx.swr,
            qsos: c.qsos,
            heard_by: heard_by.len(),
            heard_per10: c.psk.per_active_10min,
            snr_100w: c.psk.median_snr_100w.or(c.wspr.median_snr_100w),
            farthest_km: (farthest != 0.0).then_some(Num(farthest)),
            heard: c.rx.stations,
            rx_snr: c.rx.median_snr,
            sfi: sol.sfi,
            k_max: sol.k_max,
        });
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_days_run_from_noon_to_noon() {
        let tz = Some("America/Denver");
        let a = day_start("2026-12-10", tz).unwrap();
        assert_eq!(iso_from_ms(a), "2026-12-10T19:00:00.000Z");
        assert_eq!(station_day(a - 1, tz).as_deref(), Some("2026-12-09"));
        assert_eq!(station_day(a, tz).as_deref(), Some("2026-12-10"));
        // zones where noon UTC is already the next day
        for (zone, noon) in [
            ("Pacific/Auckland", "2026-12-09T23:00:00.000Z"),
            ("Pacific/Kiritimati", "2026-12-09T22:00:00.000Z"),
        ] {
            let got = day_start("2026-12-10", Some(zone)).unwrap();
            assert_eq!(iso_from_ms(got), noon, "{zone}");
        }
        // a date no calendar has is no period
        for d in ["d:2026-02-30", "d:2026-13-01", "d:0000-01-01"] {
            let refused = parse_period(d, &[], 0.0, tz, &|_| None);
            assert!(matches!(refused, Err(Refused::Bad(_))), "{d}");
        }
        assert!(day_start("2026-12-10", Some("Asia/Kolkata")).is_some());
        assert_eq!(shift_day("2026-12-31", 1).as_deref(), Some("2027-01-01"));
    }

    #[test]
    fn words_and_bands() {
        assert_eq!(word_for(1.5, 0.2, 3.0), "ahead");
        assert_eq!(word_for(-1.0, -2.0, -0.1), "behind");
        assert_eq!(word_for(0.0, -1.0, 1.0), "even");
        assert_eq!(word_for(0.5, -2.0, 3.0), "unclear");
        assert!(is_band("20M") && is_band("70CM") && !is_band("M") && !is_band("20m"));
    }
}
