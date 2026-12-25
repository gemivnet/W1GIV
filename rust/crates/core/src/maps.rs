//! The Map page's placing of contacts: which grid, DXCC entity, CQ zone, ITU zone, US state or Canadian province a
//! contact or a heard station belongs to, over the outlines `scripts/build-maps.ts` writes. A port of the placing in
//! `src/features/maps.ts`.

use crate::awards::{AwardContact, Place, US_ENTITIES, us_state};
use crate::dxcc::{Cty, us_cq_zone};
use crate::geo::grid_to_lat_lon;
use crate::jsutil;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

/// What a map is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Grid,
    Dxcc,
    Cq,
    Itu,
    State,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "grid" => Kind::Grid,
            "dxcc" => Kind::Dxcc,
            "cq" => Kind::Cq,
            "itu" => Kind::Itu,
            "state" => Kind::State,
            _ => return None,
        })
    }
}

/// `homeCall` of `src/features/lookup.ts`: the licensed call inside a portable one.
pub fn home_call(call: &str) -> String {
    static DROP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(P|M|MM|AM|QRP|QRPP|A|B|LH|AE|AG|KT|J|\d)$").unwrap());
    static TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d([A-Z]*)$").unwrap());
    let parts: Vec<&str> = call
        .split('/')
        .filter(|p| !p.is_empty() && !DROP.is_match(p))
        .collect();
    match parts.len() {
        0 => call.to_string(),
        1 => parts[0].to_string(),
        _ => {
            let tail = |p: &str| TAIL.captures(p).map_or(0, |m| m[1].len());
            let mut sorted = parts.clone();
            sorted.sort_by(|a, b| b.len().cmp(&a.len()).then(tail(b).cmp(&tail(a))));
            sorted[0].to_string()
        }
    }
}

/// A Canadian call's province from its prefix, or None.
pub fn ve_province(call: &str) -> Option<&'static str> {
    static LEAD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(VE|VA|VO|VY|CF|CG|CJ|CK|VB|VC|VG|VX|XL|XM)\d$").unwrap());
    static PFX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(VE|VA|VO|VY|CF|CG|CJ|CK|VB|VC|VG|VX|XL|XM)(\d)").unwrap());
    let c = jsutil::trim(call).to_uppercase();
    let lead = c
        .split('/')
        .find(|p| LEAD.is_match(p))
        .map(String::from)
        .unwrap_or_else(|| home_call(&c));
    let m = PFX.captures(&lead)?;
    let (p, d) = (&m[1], &m[2]);
    if p == "VO" {
        return if d == "1" || d == "2" {
            Some("NL")
        } else {
            None
        };
    }
    if p == "VY" {
        return match d {
            "0" => Some("NU"),
            "1" => Some("YT"),
            "2" => Some("PE"),
            _ => None,
        };
    }
    match d {
        "1" => Some("NS"),
        "2" => Some("QC"),
        "3" => Some("ON"),
        "4" => Some("MB"),
        "5" => Some("SK"),
        "6" => Some("AB"),
        "7" => Some("BC"),
        "8" => Some("NT"),
        "9" => Some("NB"),
        _ => None,
    }
}

pub const PROVINCES: [(&str, &str); 13] = [
    ("AB", "Alberta"),
    ("BC", "British Columbia"),
    ("MB", "Manitoba"),
    ("NB", "New Brunswick"),
    ("NL", "Newfoundland and Labrador"),
    ("NS", "Nova Scotia"),
    ("NT", "Northwest Territories"),
    ("NU", "Nunavut"),
    ("ON", "Ontario"),
    ("PE", "Prince Edward Island"),
    ("QC", "Quebec"),
    ("SK", "Saskatchewan"),
    ("YT", "Yukon"),
];
pub const STATES: [(&str, &str); 50] = [
    ("AL", "Alabama"),
    ("AK", "Alaska"),
    ("AZ", "Arizona"),
    ("AR", "Arkansas"),
    ("CA", "California"),
    ("CO", "Colorado"),
    ("CT", "Connecticut"),
    ("DE", "Delaware"),
    ("FL", "Florida"),
    ("GA", "Georgia"),
    ("HI", "Hawaii"),
    ("ID", "Idaho"),
    ("IL", "Illinois"),
    ("IN", "Indiana"),
    ("IA", "Iowa"),
    ("KS", "Kansas"),
    ("KY", "Kentucky"),
    ("LA", "Louisiana"),
    ("ME", "Maine"),
    ("MD", "Maryland"),
    ("MA", "Massachusetts"),
    ("MI", "Michigan"),
    ("MN", "Minnesota"),
    ("MS", "Mississippi"),
    ("MO", "Missouri"),
    ("MT", "Montana"),
    ("NE", "Nebraska"),
    ("NV", "Nevada"),
    ("NH", "New Hampshire"),
    ("NJ", "New Jersey"),
    ("NM", "New Mexico"),
    ("NY", "New York"),
    ("NC", "North Carolina"),
    ("ND", "North Dakota"),
    ("OH", "Ohio"),
    ("OK", "Oklahoma"),
    ("OR", "Oregon"),
    ("PA", "Pennsylvania"),
    ("RI", "Rhode Island"),
    ("SC", "South Carolina"),
    ("SD", "South Dakota"),
    ("TN", "Tennessee"),
    ("TX", "Texas"),
    ("UT", "Utah"),
    ("VT", "Vermont"),
    ("VA", "Virginia"),
    ("WA", "Washington"),
    ("WV", "West Virginia"),
    ("WI", "Wisconsin"),
    ("WY", "Wyoming"),
];

/// Region ids on the State map: `US-OH`, `CA-ON`, with their names, in the order the TypeScript object lists them.
pub fn state_names() -> Vec<(String, String)> {
    STATES
        .iter()
        .map(|(k, v)| (format!("US-{k}"), v.to_string()))
        .chain(
            PROVINCES
                .iter()
                .map(|(k, v)| (format!("CA-{k}"), v.to_string())),
        )
        .collect()
}

struct Boxed {
    id: String,
    rings: Vec<Vec<f64>>,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

/// One outline file: regions with their rings in hundredths of a degree.
pub struct Shape {
    boxes: Vec<Boxed>,
}

/// Whether a key is an array index: JavaScript lists those first, ascending, in an object's own keys.
fn array_index(k: &str) -> Option<u32> {
    let ok = !k.is_empty()
        && k.len() <= 10
        && k.bytes().all(|b| b.is_ascii_digit())
        && (k == "0" || !k.starts_with('0'));
    ok.then(|| {
        k.parse::<u64>()
            .ok()
            .filter(|n| *n < u32::MAX as u64)
            .map(|n| n as u32)
    })
    .flatten()
}

impl Shape {
    /// Parse a `{labels, regions}` file as `shape()` of the TypeScript reads it (including JavaScript's key order).
    pub fn from_json(text: &str) -> Result<Shape, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let regions = v
            .get("regions")
            .and_then(|r| r.as_object())
            .ok_or("no regions")?;
        let mut entries: Vec<(&String, &Value)> = regions.iter().collect();
        let mut idx: Vec<(u32, &String, &Value)> = entries
            .iter()
            .filter_map(|(k, v)| array_index(k).map(|n| (n, *k, *v)))
            .collect();
        idx.sort_by_key(|e| e.0);
        entries.retain(|(k, _)| array_index(k).is_none());
        let ordered: Vec<(&String, &Value)> = idx
            .into_iter()
            .map(|(_, k, v)| (k, v))
            .chain(entries)
            .collect();
        let mut boxes = vec![];
        for (id, rings) in ordered {
            let rings: Vec<Vec<f64>> = rings
                .as_array()
                .ok_or("bad rings")?
                .iter()
                .map(|r| {
                    r.as_array()
                        .map(|a| a.iter().map(|n| n.as_f64().unwrap_or(f64::NAN)).collect())
                        .unwrap_or_default()
                })
                .collect();
            let (mut x0, mut y0, mut x1, mut y1) = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for r in &rings {
                for p in r.chunks(2) {
                    if p.len() == 2 {
                        x0 = x0.min(p[0]);
                        x1 = x1.max(p[0]);
                        y0 = y0.min(p[1]);
                        y1 = y1.max(p[1]);
                    }
                }
            }
            boxes.push(Boxed {
                id: id.clone(),
                rings,
                x0,
                y0,
                x1,
                y1,
            });
        }
        Ok(Shape { boxes })
    }

    /// The region a point lies in, or None. Zones run past 180 degrees, so the point is tried a turn either side too.
    pub fn region_at(&self, lat: f64, lon: f64) -> Option<&str> {
        let y = jsutil::round(lat * 100.0);
        for turn in [0.0, 36000.0, -36000.0] {
            let x = jsutil::round(lon * 100.0) + turn;
            for b in &self.boxes {
                if x >= b.x0 && x <= b.x1 && y >= b.y0 && y <= b.y1 && inside(&b.rings, x, y) {
                    return Some(&b.id);
                }
            }
        }
        None
    }
}

/// Inside an odd number of a region's rings (its holes are rings too).
fn inside(rings: &[Vec<f64>], x: f64, y: f64) -> bool {
    let mut n = false;
    for r in rings {
        if r.len() < 2 {
            continue;
        }
        let mut j = r.len() - 2;
        let mut i = 0;
        while i < r.len() {
            let (xi, yi, xj, yj) = (r[i], r[i + 1], r[j], r[j + 1]);
            if (yi > y) != (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi {
                n = !n;
            }
            j = i;
            i += 2;
        }
    }
    n
}

/// The outlines the zone and state maps need.
pub struct Shapes {
    pub cq: Shape,
    pub itu: Shape,
    pub states: Shape,
}

impl Shapes {
    /// The zone or state a grid square's centre is in.
    pub fn grid_region(&self, kind: Kind, grid: &str) -> Option<String> {
        let g: String = grid.chars().take(6).collect::<String>().to_uppercase();
        let p = grid_to_lat_lon(&g)?;
        let s = match kind {
            Kind::Cq => &self.cq,
            Kind::Itu => &self.itu,
            _ => &self.states,
        };
        s.region_at(p.lat, p.lon).map(String::from)
    }
}

/// A contact's region on a map and whether it is confirmed there.
pub fn place_contact(
    kind: Kind,
    c: &AwardContact,
    cty: Option<&Cty>,
    shapes: &Shapes,
) -> Option<(String, bool)> {
    let worked = |id: Option<String>| id.filter(|i| !i.is_empty()).map(|i| (i, false));
    match kind {
        Kind::Grid => c.grid.clone().map(|g| (g, c.qsl)),
        Kind::Dxcc => c.dxcc.clone().filter(|_| c.use_dxcc).map(|d| (d, c.qsl)),
        Kind::Cq => {
            if !c.use_waz {
                return None;
            }
            if let Some(z) = c.zone {
                return Some((z.to_string(), c.zone_qsl));
            }
            worked(
                c.grid
                    .as_ref()
                    .and_then(|g| shapes.grid_region(Kind::Cq, g)),
            )
        }
        Kind::Itu => {
            if !c.use_waz {
                return None;
            }
            if let Some(z) = c.ituz {
                return Some((z.to_string(), c.qsl));
            }
            if let (Some(r), Some(d)) = (cty.and_then(|t| t.resolve(&c.call)), &c.dxcc)
                && jsutil::number_to_string(r.dxcc) == *d
                && d != "291"
            {
                return worked(Some(jsutil::number_to_string(r.ituz)));
            }
            worked(
                c.grid
                    .as_ref()
                    .and_then(|g| shapes.grid_region(Kind::Itu, g)),
            )
        }
        Kind::State => {
            if !c.use_was {
                return None;
            }
            if let Some(s) = &c.state {
                return Some((format!("US-{s}"), c.qsl && !c.derived));
            }
            if c.dxcc.as_deref() != Some("1") {
                return None;
            }
            if let Some(sd) = c
                .subdiv
                .as_ref()
                .filter(|s| PROVINCES.iter().any(|(k, _)| k == s))
            {
                return Some((format!("CA-{sd}"), c.qsl));
            }
            if let Some(p) = ve_province(&c.call) {
                return worked(Some(format!("CA-{p}")));
            }
            let g = c
                .grid
                .as_ref()
                .and_then(|g| shapes.grid_region(Kind::State, g));
            worked(g.filter(|g| g.starts_with("CA-")))
        }
    }
}
/// `placeHeard`: a heard station's region on a map, from its grid when it has one, else its callsign.
/// `places` is the lookup cache by home call (`cachedPlaces`).
pub fn place_heard(
    kind: Kind,
    call: &str,
    grid: &str,
    cty: Option<&Cty>,
    places: &HashMap<String, Place>,
    shapes: &Shapes,
) -> Option<String> {
    let b = grid.as_bytes();
    let shaped = b.len() >= 4
        && b[..2]
            .iter()
            .all(|c| (b'A'..=b'R').contains(&c.to_ascii_uppercase()))
        && b[2..4].iter().all(u8::is_ascii_digit);
    let g = if shaped {
        grid.to_uppercase()
    } else {
        String::new()
    };
    if kind == Kind::Grid {
        return (!g.is_empty()).then(|| g.chars().take(4).collect());
    }
    let r = cty.and_then(|c| c.resolve(call));
    let number = jsutil::number_to_string;
    if kind == Kind::Dxcc {
        return r.map(|r| number(r.dxcc));
    }
    let state_of_call = || {
        let home = home_call(&call.to_uppercase());
        us_state(places.get(&home).and_then(|p| p.state.as_deref()))
    };
    let of_grid = |k: Kind| {
        if g.is_empty() {
            None
        } else {
            shapes.grid_region(k, &g)
        }
    };
    if kind == Kind::Cq || kind == Kind::Itu {
        if let Some(r) = &r {
            if r.dxcc != 291.0 {
                return Some(number(if kind == Kind::Cq { r.cqz } else { r.ituz }));
            }
            if kind == Kind::Cq
                && let Some(z) = state_of_call()
                    .and_then(|s| us_cq_zone(&s))
                    .filter(|z| *z != 0)
            {
                return Some(z.to_string());
            }
        }
        return of_grid(kind);
    }
    let r = r?;
    if US_ENTITIES.contains(&number(r.dxcc).as_str()) {
        if r.dxcc == 6.0 {
            return Some("US-AK".into());
        }
        if r.dxcc == 110.0 {
            return Some("US-HI".into());
        }
        if let Some(st) = state_of_call() {
            return Some(format!("US-{st}"));
        }
        return of_grid(Kind::State)
            .filter(|id| id.starts_with("US-") && id != "US-AK" && id != "US-HI");
    }
    if r.dxcc == 1.0 {
        if let Some(p) = ve_province(call) {
            return Some(format!("CA-{p}"));
        }
        return of_grid(Kind::State).filter(|id| id.starts_with("CA-"));
    }
    None
}
