//! Amateur satellites, the pure part of `src/features/sats.ts`: element sets and SatNOGS transmitters, where a satellite
//! is in the observer's sky (SGP4 as satellite.js computes it, `sats/sgp4.rs`), passes, and Doppler. Times are
//! milliseconds since 1970; a fraction of one is dropped where the TypeScript makes a `Date` of it.

mod fdlibm;
mod sgp4;

pub use fdlibm::{cos as js_cos, sin as js_sin};
pub use sgp4::{SatRec, State, Vec3, gstime_ms, jday_ms, twoline2satrec};

use crate::geo::LatLon;
use crate::jsutil::{self, Num};
use crate::log::{iso_from_ms, js_string};
use fdlibm::{cos, sin};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// Speed of light, km/s.
const C: f64 = 299_792.458;
const PI: f64 = std::f64::consts::PI;

// ── Elements ────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tle {
    pub norad: i64,
    pub name: String,
    pub line1: String,
    pub line2: String,
}

/// How far from now the epoch of usable elements lies, at the most.
const EPOCH_REACH_MS: f64 = 400.0 * DAY;

/// Whether two element lines are what they claim: 69 columns each, their checksums, fields that are numbers, and an
/// epoch near `now_ms`. Anything else is kept away from the propagator.
pub fn elements_ok(line1: &str, line2: &str, now_ms: i64) -> bool {
    // the last column is the digits of the others, a minus counting one, modulo 10
    let summed = |l: &str| {
        l.len() == 69
            && l.is_ascii()
            && l.bytes().take(68).fold(0u32, |a, c| match c {
                b'0'..=b'9' => a + u32::from(c - b'0'),
                b'-' => a + 1,
                _ => a,
            }) % 10
                == u32::from(l.as_bytes()[68].wrapping_sub(b'0'))
    };
    if !summed(line1) || !summed(line2) {
        return false;
    }
    let rec = twoline2satrec(line1, line2);
    let epoch = (rec.jdsatepoch - 2_440_587.5) * DAY;
    rec.finite() && (epoch - now_ms as f64).abs() <= EPOCH_REACH_MS
}

/// Three-line TLE text (name, line 1, line 2) to records. Lines that do not form a valid set are skipped, and so are
/// elements that [`elements_ok`] refuses.
pub fn parse_tle(text: &str, now_ms: i64) -> Vec<Tle> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(jsutil::trim_end)
        .filter(|l| !jsutil::trim(l).is_empty())
        .collect();
    let mut out = vec![];
    let mut i = 0;
    while i + 2 < lines.len() {
        let (name, l1, l2) = (lines[i], lines[i + 1], lines[i + 2]);
        if l1.starts_with("1 ")
            && l2.starts_with("2 ")
            && !(name.starts_with("1 ") || name.starts_with("2 "))
        {
            let norad = jsutil::number(&jsutil::slice16(l1, 2, 7));
            if norad == norad.trunc() && norad > 0.0 && norad < 9e15 && elements_ok(l1, l2, now_ms)
            {
                out.push(Tle {
                    norad: norad as i64,
                    name: jsutil::trim(name).to_string(),
                    line1: l1.to_string(),
                    line2: l2.to_string(),
                });
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

static BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*?)\s*\(([^)]*)\)\s*$").unwrap());
static ROCKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*&\s*.*(?-u:\b)R/B$").unwrap());
static OSCAR_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z]{1,4}-?[0-9]+[A-Z]?$").unwrap());

/// The name operators use: the OSCAR number in brackets when there is one, else the name before the brackets.
pub fn short_name(name: &str) -> String {
    let n = jsutil::trim(name);
    let Some(m) = BRACKETS.captures(n) else {
        return ROCKET.replace(n, "").into_owned();
    };
    if OSCAR_NAME.is_match(&m[2]) {
        return m[2].to_string();
    }
    let before = jsutil::trim(&m[1]);
    if before.is_empty() {
        n.to_string()
    } else {
        before.to_string()
    }
}

/// The OSCAR names operators use where the CelesTrak name does not carry one.
pub fn sat_name(t: &Tle) -> String {
    match t.norad {
        43678 => "PO-101".into(),
        43017 => "AO-91".into(),
        43700 => "QO-100".into(),
        36122 => "XW-1".into(),
        _ => short_name(&t.name),
    }
}

/// Voice satellites people actually work, curated by hand; `SATS_ACTIVE` replaces the list.
pub const ACTIVE_DEFAULT: [i64; 8] = [25544, 27607, 44909, 24278, 7530, 43678, 43017, 61781];

pub fn active_set(env: Option<&str>) -> HashSet<i64> {
    match env.map(jsutil::trim).filter(|e| !e.is_empty()) {
        None => ACTIVE_DEFAULT.into_iter().collect(),
        Some(e) => e
            .split(|c: char| c == ',' || jsutil::trim(c.encode_utf8(&mut [0; 4])).is_empty())
            .map(jsutil::number)
            .filter(|n| *n == n.trunc() && *n > 0.0 && *n < 9e15)
            .map(|n| n as i64)
            .collect(),
    }
}

// ── Transmitters ────────────────────────────────────────────────────────────────────────────────────────────────

/// A SatNOGS DB transmitter row, the fields this module uses. Frequencies in Hz. The order of the fields is the order
/// of the stored JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transmitter {
    pub uuid: String,
    pub norad: Num,
    pub description: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub service: String,
    pub mode: Option<String>,
    pub uplink_mode: Option<String>,
    pub uplink_low: Option<Num>,
    pub uplink_high: Option<Num>,
    pub downlink_low: Option<Num>,
    pub downlink_high: Option<Num>,
    pub invert: bool,
}

fn positive(v: Option<&Value>) -> Option<Num> {
    v.and_then(Value::as_f64).filter(|n| *n > 0.0).map(Num)
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// `String(x.name ?? '')`.
fn string_or_empty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

fn transmitter(x: &Map<String, Value>, norad: f64) -> Transmitter {
    Transmitter {
        uuid: x
            .get("uuid")
            .map(js_string)
            .unwrap_or_else(|| "undefined".into()),
        norad: Num(norad),
        description: string_or_empty(x.get("description")),
        typ: string_or_empty(x.get("type")),
        service: string_or_empty(x.get("service")),
        mode: text(x.get("mode")),
        uplink_mode: text(x.get("uplink_mode")),
        uplink_low: positive(x.get("uplink_low")),
        uplink_high: positive(x.get("uplink_high")),
        downlink_low: positive(x.get("downlink_low")),
        downlink_high: positive(x.get("downlink_high")),
        invert: x.get("invert") == Some(&Value::Bool(true)),
    }
}

/// SatNOGS JSON to the transmitters that are alive and active.
pub fn parse_transmitters(json: &Value) -> Vec<Transmitter> {
    let Some(list) = json.as_array() else {
        return vec![];
    };
    list.iter()
        .filter_map(|x| {
            let x = x.as_object()?;
            if x.get("alive") != Some(&Value::Bool(true))
                || x.get("status").and_then(Value::as_str) != Some("active")
            {
                return None;
            }
            let norad = x.get("norad_cat_id")?.as_f64()?;
            Some(transmitter(x, norad))
        })
        .collect()
}

/// A row of `sats_tx` back into a transmitter (the JSON this feature stored).
pub fn stored_transmitter(data: &str) -> Option<Transmitter> {
    let v: Value = serde_json::from_str(data).ok()?;
    let x = v.as_object()?;
    let s = |k: &str| x.get(k).and_then(Value::as_str).map(String::from);
    let n = |k: &str| x.get(k).and_then(Value::as_f64).map(Num);
    Some(Transmitter {
        uuid: s("uuid")?,
        norad: n("norad")?,
        description: s("description")?,
        typ: s("type")?,
        service: s("service")?,
        mode: s("mode"),
        uplink_mode: s("uplinkMode"),
        uplink_low: n("uplinkLow"),
        uplink_high: n("uplinkHigh"),
        downlink_low: n("downlinkLow"),
        downlink_high: n("downlinkHigh"),
        invert: x.get("invert") == Some(&Value::Bool(true)),
    })
}

fn set(v: Option<Num>) -> Option<f64> {
    v.map(|n| n.0).filter(|n| *n != 0.0)
}

fn is_fm(m: Option<&str>) -> bool {
    matches!(m, Some("FM" | "FMN"))
}

fn is_linear(t: &Transmitter) -> bool {
    t.typ == "Transponder"
        || matches!((set(t.uplink_low), set(t.uplink_high)), (Some(l), Some(h)) if h > l)
}

fn up_mode(t: &Transmitter) -> Option<&str> {
    t.uplink_mode.as_deref().or(t.mode.as_deref())
}

static VOICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)voice|repeater|transponder").unwrap());

/// The transmitter an operator would work; None when the satellite has nothing with a downlink.
pub fn primary_transmitter(list: &[Transmitter]) -> Option<&Transmitter> {
    let score = |t: &Transmitter| {
        (if set(t.uplink_low).is_some() { 100 } else { 0 })
            + (if t.service == "Amateur" { 40 } else { 0 })
            + if is_linear(t) {
                20
            } else if is_fm(up_mode(t)) {
                25
            } else {
                0
            }
            + if VOICE.is_match(&t.description) {
                10
            } else {
                0
            }
    };
    let mut l: Vec<&Transmitter> = list
        .iter()
        .filter(|t| set(t.downlink_low).is_some())
        .collect();
    l.sort_by_key(|t| std::cmp::Reverse(score(t)));
    l.first().copied()
}

pub fn kind_of(t: Option<&Transmitter>) -> &'static str {
    match t {
        Some(t) if set(t.uplink_low).is_some() => {
            if is_linear(t) {
                "Linear"
            } else if is_fm(up_mode(t)) {
                "FM"
            } else {
                "Other"
            }
        }
        _ => "Other",
    }
}

// ── Geometry ────────────────────────────────────────────────────────────────────────────────────────────────────

/// Where the satellite is in the observer's sky, and how fast the range changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub az: f64,
    pub el: f64,
    pub range_km: f64,
    /// km/s, positive = moving away.
    pub range_rate: f64,
}

const EARTH_ROTATION: f64 = 7.292115e-5;

/// V8's `Math.hypot` of three numbers.
fn hypot3(x: f64, y: f64, z: f64) -> f64 {
    let a = [x.abs(), y.abs(), z.abs()];
    if a.iter().any(|v| v.is_infinite()) {
        return f64::INFINITY;
    }
    if a.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    let max = a.iter().copied().fold(0.0, f64::max);
    if max == 0.0 {
        return 0.0;
    }
    let (mut sum, mut compensation) = (0.0f64, 0.0f64);
    for v in a {
        let n = v / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}

/// Where the satellite is at `ms`. None if SGP4 fails (decayed).
pub fn look(rec: &mut SatRec, obs: LatLon, ms: i64) -> Option<Look> {
    let pv = rec.propagate(ms)?;
    if !pv.position.x.is_finite() {
        return None;
    }
    let gmst = gstime_ms(ms);
    let longitude = obs.lon * (PI / 180.0);
    let latitude = obs.lat * (PI / 180.0);
    let height = 0.0;
    let (sg, cg) = (sin(gmst), cos(gmst));
    let ecf = |v: Vec3| Vec3 {
        x: v.x * cg + v.y * sg,
        y: v.x * -sg + v.y * cg,
        z: v.z,
    };
    let pos = ecf(pv.position);
    // True Earth-fixed velocity; the observer is at rest in that frame.
    let rotated = ecf(pv.velocity);
    let vel = Vec3 {
        x: rotated.x + EARTH_ROTATION * pos.y,
        y: rotated.y - EARTH_ROTATION * pos.x,
        z: rotated.z,
    };
    // geodeticToEcf
    let (a, b) = (6378.137, 6356.7523142);
    let f = (a - b) / a;
    let e2 = 2.0 * f - f * f;
    let (slat, clat) = (sin(latitude), cos(latitude));
    let (slon, clon) = (sin(longitude), cos(longitude));
    let normal = a / (1.0 - e2 * (slat * slat)).sqrt();
    let o = Vec3 {
        x: (normal + height) * clat * clon,
        y: (normal + height) * clat * slon,
        z: (normal * (1.0 - e2) + height) * slat,
    };
    let (dx, dy, dz) = (pos.x - o.x, pos.y - o.y, pos.z - o.z);
    // ecfToLookAngles
    let top_s = slat * clon * dx + slat * slon * dy - clat * dz;
    let top_e = -slon * dx + clon * dy;
    let top_z = clat * clon * dx + clat * slon * dy + slat * dz;
    let range = (top_s * top_s + top_e * top_e + top_z * top_z).sqrt();
    let el = libm::asin(top_z / range);
    let az = libm::atan2(-top_e, top_s) + PI;
    let r = hypot3(dx, dy, dz);
    Some(Look {
        az: (az * (180.0 / PI) + 360.0) % 360.0,
        el: el * (180.0 / PI),
        range_km: r,
        range_rate: (dx * vel.x + dy * vel.y + dz * vel.z) / r,
    })
}

/// Frequency heard on the ground for a downlink, or (`up`) the one to transmit so the satellite hears the nominal one.
pub fn doppler(nominal_hz: f64, range_rate: f64, up: bool) -> f64 {
    let k = range_rate / C;
    if up {
        nominal_hz / (1.0 - k)
    } else {
        nominal_hz * (1.0 - k)
    }
}

// ── Passes ──────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackPoint {
    pub t: String,
    pub az: Num,
    pub el: Num,
    pub rr: Num,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pass {
    pub id: String,
    pub norad: i64,
    pub sat: String,
    pub name: String,
    pub kind: &'static str,
    pub mode: String,
    pub active: bool,
    pub aos: String,
    pub los: String,
    pub tca: String,
    pub max_el: Num,
    pub aos_az: Num,
    pub los_az: Num,
    pub max_az: Num,
    pub duration_s: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<Vec<TrackPoint>>,
}

impl Pass {
    /// A pass without its path points.
    pub fn bare(&self) -> Pass {
        Pass {
            id: self.id.clone(),
            sat: self.sat.clone(),
            name: self.name.clone(),
            mode: self.mode.clone(),
            aos: self.aos.clone(),
            los: self.los.clone(),
            tca: self.tca.clone(),
            track: None,
            ..*self
        }
    }

    pub fn aos_ms(&self) -> i64 {
        crate::adif::iso_ms(&self.aos).unwrap_or(0)
    }

    pub fn los_ms(&self) -> i64 {
        crate::adif::iso_ms(&self.los).unwrap_or(0)
    }
}

fn r1(n: f64) -> f64 {
    jsutil::round(n * 10.0) / 10.0
}

/// `new Date(ms).toISOString()` without the milliseconds.
pub fn iso(ms: f64) -> String {
    let mut s = iso_from_ms(ms.trunc() as i64);
    if s.len() > 5 {
        s.truncate(s.len() - 5);
        s.push('Z');
    }
    s
}

/// What the passes of a satellite say about it besides its elements.
#[derive(Debug, Clone, Default)]
pub struct PassOpts {
    pub min_el: f64,
    pub kind: &'static str,
    pub mode: String,
    pub active: bool,
}

const DAY: f64 = 86_400_000.0;

/// Passes of one satellite whose LOS falls after `from` and whose AOS is before `to` (ms). A pass already in progress
/// at `from` is included with its real AOS. Satellites that never set have none.
pub fn find_passes(tle: &Tle, obs: LatLon, from: f64, to: f64, opts: &PassOpts) -> Vec<Pass> {
    let mut rec = twoline2satrec(&tle.line1, &tle.line2);
    if rec.error != 0 {
        return vec![];
    }
    // 30 s catches every pass of a minute or more; slow deep-space orbits need far fewer samples.
    let period_min = (2.0 * PI) / rec.no;
    let step: f64 = if period_min > 225.0 {
        120_000.0
    } else {
        30_000.0
    };
    let el = |rec: &mut SatRec, t: f64| {
        look(rec, obs, t.trunc() as i64)
            .map(|l| l.el)
            .unwrap_or(f64::NAN)
    };
    // The second at which elevation crosses 0 between a and b.
    let cross = |rec: &mut SatRec, mut a: f64, mut b: f64| {
        let below = el(rec, a) <= 0.0;
        while b - a > 1000.0 {
            let m = (a + b) / 2.0;
            if (el(rec, m) <= 0.0) == below {
                a = m;
            } else {
                b = m;
            }
        }
        jsutil::round(b / 1000.0) * 1000.0
    };
    let mut t = from;
    let mut prev = el(&mut rec, t);
    if prev.is_nan() {
        return vec![];
    }
    // Already up: walk back to the real AOS (give up after a day: it never sets).
    while prev > 0.0 {
        if from - t > DAY {
            return vec![];
        }
        t -= step;
        prev = el(&mut rec, t);
        if prev.is_nan() {
            return vec![];
        }
    }
    let mut passes = vec![];
    let mut aos: Option<f64> = None;
    loop {
        if aos.is_none() && t > to {
            break;
        }
        if aos.is_some_and(|a| t - a > DAY) {
            break;
        }
        let cur = el(&mut rec, t + step);
        if cur.is_nan() {
            break;
        }
        if prev <= 0.0 && cur > 0.0 {
            aos = Some(cross(&mut rec, t, t + step));
        } else if prev > 0.0
            && cur <= 0.0
            && let Some(a) = aos
        {
            let los = cross(&mut rec, t, t + step);
            if los > from
                && a <= to
                && let Some(p) = describe(&mut rec, tle, obs, a, los, opts)
                && p.max_el.0 >= opts.min_el
            {
                passes.push(p);
            }
            aos = None;
        }
        prev = cur;
        t += step;
    }
    passes
}

fn describe(
    rec: &mut SatRec,
    tle: &Tle,
    obs: LatLon,
    aos: f64,
    los: f64,
    opts: &PassOpts,
) -> Option<Pass> {
    let dur = los - aos;
    // Track samples every 15 s (spread out on long passes), both ends included.
    let dt = f64::max(15_000.0, (dur / 150.0 / 5000.0).ceil() * 5000.0);
    let mut track = vec![];
    let (mut best_t, mut best_el, mut best_az) = (aos, -90.0, 0.0);
    let mut first_az = f64::NAN;
    let mut last_az;
    let mut t = aos;
    loop {
        let l = look(rec, obs, t.trunc() as i64)?;
        let az = r1(l.az);
        track.push(TrackPoint {
            t: iso(t),
            az: Num(az),
            el: Num(r1(f64::max(0.0, l.el))),
            rr: Num(jsutil::round(l.range_rate * 10000.0) / 10000.0),
        });
        if first_az.is_nan() {
            first_az = az;
        }
        last_az = az;
        if l.el > best_el {
            (best_t, best_el, best_az) = (t, l.el, l.az);
        }
        if t >= los {
            break;
        }
        t = f64::min(los, t + dt);
    }
    // Refine the peak to about a second around the best sample.
    let (mut a, mut b) = (f64::max(aos, best_t - dt), f64::min(los, best_t + dt));
    while b - a > 1000.0 {
        let m1 = a + (b - a) / 3.0;
        let m2 = b - (b - a) / 3.0;
        let e1 = look(rec, obs, m1.trunc() as i64).map_or(-90.0, |l| l.el);
        let e2 = look(rec, obs, m2.trunc() as i64).map_or(-90.0, |l| l.el);
        if e1 < e2 {
            a = m1;
        } else {
            b = m2;
        }
    }
    let tca = jsutil::round((a + b) / 2000.0) * 1000.0;
    if let Some(peak) = look(rec, obs, tca as i64)
        && peak.el > best_el
    {
        (best_t, best_el, best_az) = (tca, peak.el, peak.az);
    }
    Some(Pass {
        id: format!("{}-{}", tle.norad, iso(aos)),
        norad: tle.norad,
        sat: sat_name(tle),
        name: tle.name.clone(),
        kind: opts.kind,
        mode: opts.mode.clone(),
        active: opts.active,
        aos: iso(aos),
        los: iso(los),
        tca: iso(best_t),
        max_el: Num(r1(best_el)),
        aos_az: Num(jsutil::round(first_az) % 360.0),
        los_az: Num(jsutil::round(last_az) % 360.0),
        max_az: Num(jsutil::round(best_az) % 360.0),
        duration_s: Num(jsutil::round(dur / 1000.0)),
        track: Some(track),
    })
}

/// Every pass of every satellite between `from` and `to`, sorted by AOS (`allPasses` before its slicing).
pub fn passes_between(
    tles: &[Tle],
    txs: &HashMap<i64, Vec<Transmitter>>,
    active: &HashSet<i64>,
    obs: LatLon,
    from: f64,
    to: f64,
) -> Vec<Pass> {
    let mut out: Vec<Pass> = tles
        .iter()
        .flat_map(|t| {
            let list = txs.get(&t.norad).map_or(&[][..], Vec::as_slice);
            let (kind, mode) = kind_and_mode(list);
            find_passes(
                t,
                obs,
                from,
                to,
                &PassOpts {
                    min_el: 0.0,
                    kind,
                    mode,
                    active: active.contains(&t.norad),
                },
            )
        })
        .collect();
    out.sort_by(|a, b| a.aos.cmp(&b.aos));
    out
}

// ── API shapes ──────────────────────────────────────────────────────────────────────────────────────────────────

/// The kind of a satellite and the mode words shown for it.
pub fn kind_and_mode(txs: &[Transmitter]) -> (&'static str, String) {
    let p = primary_transmitter(txs);
    let kind = kind_of(p);
    let mode = match p {
        None => String::new(),
        Some(p) => match kind {
            "Linear" if p.invert => "Linear, inverting".into(),
            "Linear" => "Linear".into(),
            "FM" => "FM".into(),
            _ => p.mode.clone().unwrap_or_default(),
        },
    };
    (kind, mode)
}

/// One side of a link: the centre (the passband middle for a linear transponder) and its mode.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkInfo {
    pub hz: f64,
    pub range: Option<(f64, f64)>,
    pub mode: Option<String>,
}

impl LinkInfo {
    fn json(&self) -> Value {
        match self.range {
            Some((lo, hi)) => {
                json!({ "hz": Num(self.hz), "lowHz": Num(lo), "highHz": Num(hi), "mode": self.mode })
            }
            None => json!({ "hz": Num(self.hz), "mode": self.mode }),
        }
    }
}

fn link(lo: Option<Num>, hi: Option<Num>, mode: Option<&str>) -> Option<LinkInfo> {
    let lo = set(lo)?;
    let mode = mode.map(String::from);
    Some(match set(hi) {
        Some(hi) if hi > lo => LinkInfo {
            hz: (lo + hi) / 2.0,
            range: Some((lo, hi)),
            mode,
        },
        _ => LinkInfo {
            hz: lo,
            range: None,
            mode,
        },
    })
}

pub fn uplink(t: &Transmitter) -> Option<LinkInfo> {
    link(t.uplink_low, t.uplink_high, up_mode(t))
}

pub fn downlink(t: &Transmitter) -> Option<LinkInfo> {
    link(t.downlink_low, t.downlink_high, t.mode.as_deref())
}

static CTCSS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)CTCSS").unwrap());

/// Uplink tones SatNOGS leaves out of the description, which is where the Doppler tracker reads them: PO-101.
fn describe_tx(t: &Transmitter) -> String {
    if t.norad.0 == 43678.0
        && set(t.uplink_low).is_some()
        && is_fm(up_mode(t))
        && !CTCSS.is_match(&t.description)
    {
        format!("{} CTCSS 141.3 Hz", t.description)
    } else {
        t.description.clone()
    }
}

fn links(t: &Transmitter) -> Value {
    let mut m = Map::new();
    m.insert("description".into(), describe_tx(t).into());
    m.insert("invert".into(), t.invert.into());
    if let Some(u) = uplink(t) {
        m.insert("uplink".into(), u.json());
    }
    if let Some(d) = downlink(t) {
        m.insert("downlink".into(), d.json());
    }
    Value::Object(m)
}

/// The epoch of line 1 as text. None where the TypeScript's `toISOString` would throw.
fn epoch_of(line1: &str) -> Option<String> {
    let yy = jsutil::number(&jsutil::slice16(line1, 18, 20));
    let day = jsutil::number(&jsutil::slice16(line1, 20, 32));
    let year = (if yy < 57.0 { 2000.0 + yy } else { 1900.0 + yy }).trunc();
    let jan1 = chrono::NaiveDate::from_ymd_opt(
        i32::try_from(year as i64)
            .ok()
            .filter(|_| year.is_finite())?,
        1,
        1,
    )?
    .and_hms_opt(0, 0, 0)?
    .and_utc()
    .timestamp_millis();
    let ms = jan1 as f64 + (day - 1.0) * DAY;
    (ms.is_finite() && ms.abs() < 2e14).then(|| iso(ms))
}

/// `satInfo`: what the Satellites page shows about one satellite. None where the TypeScript would fail (an element set
/// whose epoch is no date).
pub fn sat_info(t: &Tle, txs: &[Transmitter], active: &HashSet<i64>) -> Option<Value> {
    let p = primary_transmitter(txs);
    let (kind, mode) = kind_and_mode(txs);
    let pair = |t: &Transmitter| {
        (
            t.uplink_low.map(|n| n.0.to_bits()),
            t.downlink_low.map(|n| n.0.to_bits()),
        )
    };
    // one per pair of passbands: SatNOGS lists the same transponder once for SSB and once for CW
    let mut seen: HashSet<_> = p.map(pair).into_iter().collect();
    let also: Vec<Value> = if kind == "Other" {
        vec![]
    } else {
        txs.iter()
            .filter(|x| {
                set(x.downlink_low).is_some() && kind_of(Some(x)) != "Other" && seen.insert(pair(x))
            })
            .map(links)
            .collect()
    };
    let mut m = Map::new();
    m.insert("norad".into(), t.norad.into());
    m.insert("sat".into(), sat_name(t).into());
    m.insert("name".into(), t.name.clone().into());
    m.insert("epoch".into(), epoch_of(&t.line1)?.into());
    m.insert("kind".into(), kind.into());
    m.insert("mode".into(), mode.into());
    m.insert("transmitters".into(), txs.len().into());
    m.insert("active".into(), active.contains(&t.norad).into());
    if let Some(p) = p {
        m.insert("primary".into(), links(p));
    }
    if !also.is_empty() {
        m.insert("also".into(), Value::Array(also));
    }
    Some(Value::Object(m))
}

mod json_error;
pub use json_error::json_parse_error;

#[cfg(test)]
mod tests;
