//! Award progress from the log: DXCC, WAS, WAZ, VUCC and rigs, and the contacts behind each square. A port of the
//! award half of `src/extras.ts` (`awardScope`, `awardContacts`, `awards`, `awardBehind`, `awardMissing`, `stateOf`,
//! `cachedPlaces`). Pure: the caller reads the rows and the lookup cache and passes them in.

use crate::adif::AdifRecord;
use crate::config::Station;
use crate::dxcc::{Cty, title_case, us_cq_zone};
use crate::geo::{grid_to_lat_lon, path_to};
use crate::jsutil::{self, Num, locale_compare, number, number_to_string};
use crate::stations::live_station;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// VUCC bands and the grids each award needs.
pub fn vucc_goal(band: &str) -> Option<u32> {
    Some(match band {
        "6M" | "2M" => 100,
        "1.25M" | "70CM" => 50,
        "33CM" | "23CM" => 25,
        "13CM" => 10,
        "9CM" | "6CM" | "3CM" => 5,
        _ => return None,
    })
}

pub const US_STATES: [&str; 50] = [
    "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA", "KS",
    "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM", "NY",
    "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA", "WV",
    "WI", "WY",
];
pub const US_ENTITIES: [&str; 3] = ["291", "6", "110"];
/// ARRL WAS: every contact from one location, or locations no more than 50 miles apart.
pub const WAS_RADIUS_KM: f64 = 80.47;
/// ARRL VUCC: every contact from locations no more than 200 km apart.
pub const VUCC_RADIUS_KM: f64 = 200.0;

/// Whose confirmations count: LoTW, QRZ, or either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Lotw,
    Qrz,
    Both,
}

/// `viaOf`.
pub fn via_of(v: Option<&str>) -> Via {
    match v {
        Some("qrz") => Via::Qrz,
        Some("both") => Via::Both,
        _ => Via::Lotw,
    }
}

/// Which stations an award counts from, and the rule that picked them.
#[derive(Debug, Clone)]
pub struct AwardScope {
    pub stations: Vec<String>,
    pub rule: String,
}

/// The four scopes of a station.
#[derive(Debug, Clone)]
pub struct Scopes {
    pub dxcc: AwardScope,
    pub was: AwardScope,
    pub waz: AwardScope,
    pub vucc: AwardScope,
    /// Order the TypeScript object lists them in (the trivial scopes list was before waz).
    pub was_first: bool,
}

fn km(a: &Station, b: &Station) -> f64 {
    match (grid_to_lat_lon(&a.grid), grid_to_lat_lon(&b.grid)) {
        (Some(p), Some(q)) => path_to(p, q).km,
        _ => f64::INFINITY,
    }
}

/// The profiles each award may count from, for `station` (the live station when none is given); `today` is the local day.
pub fn award_scope(
    stations: &[Station],
    station: Option<&str>,
    today: &str,
) -> (Option<String>, Scopes) {
    let home = match station {
        Some(id) => stations.iter().find(|s| s.id == id),
        None => live_station(stations, today),
    };
    let Some(home) = home else {
        let rule = if station.is_some() {
            "This station only"
        } else {
            "Every contact"
        };
        let s = AwardScope {
            stations: station.map(|x| vec![x.to_string()]).unwrap_or_default(),
            rule: rule.into(),
        };
        return (
            station.map(String::from),
            Scopes {
                dxcc: s.clone(),
                was: s.clone(),
                waz: s.clone(),
                vucc: s,
                was_first: true,
            },
        );
    };
    // An archived profile counts for itself when picked, never toward another station's awards
    let pool: Vec<&Station> = stations
        .iter()
        .filter(|s| s.id == home.id || !s.archive)
        .collect();
    let entity: Vec<String> = pool
        .iter()
        .filter(|s| s.id == home.id || s.dxcc.0 == home.dxcc.0)
        .map(|s| s.id.clone())
        .collect();
    if home.archive {
        let s = AwardScope {
            stations: vec![home.id.clone()],
            rule: "This archived station only".into(),
        };
        return (
            Some(home.id.clone()),
            Scopes {
                dxcc: s.clone(),
                was: s.clone(),
                waz: s.clone(),
                vucc: s,
                was_first: true,
            },
        );
    }
    let near = |r: f64| {
        pool.iter()
            .filter(|s| s.id == home.id || km(home, s) <= r)
            .map(|s| s.id.clone())
            .collect::<Vec<_>>()
    };
    let rule = "Every profile in the same DXCC entity, archived ones left out".to_string();
    (
        Some(home.id.clone()),
        Scopes {
            dxcc: AwardScope {
                stations: entity.clone(),
                rule: rule.clone(),
            },
            waz: AwardScope {
                stations: entity,
                rule,
            },
            was: AwardScope {
                stations: near(WAS_RADIUS_KM),
                rule: "Profiles within 50 miles of this station".into(),
            },
            vucc: AwardScope {
                stations: near(VUCC_RADIUS_KM),
                rule: "Profiles within 124 miles of this station".into(),
            },
            was_first: false,
        },
    )
}

impl Scopes {
    pub fn to_json(&self) -> Value {
        let one = |s: &AwardScope| json!({ "stations": s.stations, "rule": s.rule });
        let mut m = Map::new();
        if self.was_first {
            m.insert("dxcc".into(), one(&self.dxcc));
            m.insert("was".into(), one(&self.was));
            m.insert("waz".into(), one(&self.waz));
        } else {
            m.insert("dxcc".into(), one(&self.dxcc));
            m.insert("waz".into(), one(&self.waz));
            m.insert("was".into(), one(&self.was));
        }
        m.insert("vucc".into(), one(&self.vucc));
        Value::Object(m)
    }
}

/// A state as ARRL counts it: DC counts for Maryland (WAS rule 3). None for anything that is not a US state.
pub fn us_state(s: Option<&str>) -> Option<String> {
    let x = jsutil::trim(s.unwrap_or("")).to_uppercase();
    if x == "DC" {
        Some("MD".into())
    } else if US_STATES.contains(&x.as_str()) {
        Some(x)
    } else {
        None
    }
}

/// US state and 4-character grid of a call from the lookup cache.
#[derive(Debug, Clone, Default)]
pub struct Place {
    pub state: Option<String>,
    pub grid: Option<String>,
}

fn grid_ok(g: &str) -> bool {
    let b = g.as_bytes();
    b.len() >= 4
        && b[..2]
            .iter()
            .all(|c| matches!(c.to_ascii_uppercase(), b'A'..=b'R'))
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
}

/// `cachedPlaces`: from the `lookup_cache` rows (call, data JSON) with `found = 1`.
pub fn build_places(rows: &[(String, String)]) -> HashMap<String, Place> {
    let mut map: HashMap<String, Place> = HashMap::new();
    for (call, data) in rows {
        // a name cut in the middle of an emoji does not cost the state and grid beside it
        let Ok(v) = crate::jsutil::from_js::<Value>(data) else {
            continue;
        };
        let f = v.get("fields");
        let call = call.to_uppercase();
        let mut p = map.get(&call).cloned().unwrap_or_default();
        let dxcc = f.and_then(|f| f.get("dxcc"));
        let us = match dxcc {
            None => true,
            Some(d) => {
                let n = match d {
                    Value::String(s) => number(s),
                    Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
                    Value::Null => 0.0,
                    Value::Bool(b) => f64::from(u8::from(*b)),
                    _ => f64::NAN,
                };
                US_ENTITIES.contains(&number_to_string(n).as_str())
            }
        };
        let st = if us {
            us_state(f.and_then(|f| f.get("state")).and_then(|s| s.as_str()))
        } else {
            None
        };
        if let Some(st) = st {
            p.state = Some(st);
        }
        if let Some(g) = f
            .and_then(|f| f.get("grid"))
            .and_then(|g| g.as_str())
            .filter(|g| grid_ok(g))
            && p.grid.is_none()
        {
            p.grid = Some(g.chars().take(4).collect::<String>().to_uppercase());
        }
        map.insert(call, p);
    }
    map
}

/// The US states a POTA location names ("US-OH", "US-NC,US-TN"), each once; DC is Maryland.
pub fn park_states(location: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for x in location
        .unwrap_or("")
        .to_uppercase()
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|x| !x.is_empty())
    {
        if let Some(code) = x
            .strip_prefix("US-")
            .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase()))
            && let Some(st) = us_state(Some(code))
            && !out.contains(&st)
        {
            out.push(st);
        }
    }
    out
}

/// Where a station is, as far as a US state goes.
#[derive(Debug, Clone, PartialEq)]
pub struct WhereIs {
    pub state: Option<String>,
    pub from: Option<&'static str>,
    pub dxcc: Option<f64>,
}

impl WhereIs {
    pub fn to_json(&self) -> Value {
        json!({ "state": self.state, "from": self.from, "dxcc": self.dxcc.map(Num) })
    }
}

/// What a caller knows about a station beside its call.
#[derive(Debug, Clone, Default)]
pub struct Hint<'a> {
    pub dxcc: Option<&'a str>,
    pub location: Option<&'a str>,
    pub grid: Option<&'a str>,
}

/// `stateOf`: the one answer Awards, Spots, Digital and the callsign panel share.
pub fn state_of(
    cty: Option<&Cty>,
    places: &HashMap<String, Place>,
    call: &str,
    hint: &Hint,
) -> WhereIs {
    let c = jsutil::trim(call).to_uppercase();
    let hinted = hint.dxcc.map(number).filter(|n| *n != 0.0 && !n.is_nan());
    let dxcc = hinted
        .or_else(|| cty.and_then(|t| t.resolve(&c)).map(|r| r.dxcc))
        .filter(|n| *n != 0.0);
    let Some(dxcc) = dxcc.filter(|d| US_ENTITIES.contains(&number_to_string(*d).as_str())) else {
        return WhereIs {
            state: None,
            from: None,
            dxcc,
        };
    };
    let entity_of = |st: &str| -> f64 {
        if st == "AK" {
            6.0
        } else if st == "HI" {
            110.0
        } else {
            291.0
        }
    };
    let park = park_states(hint.location);
    if !park.is_empty() {
        let ents: HashSet<u64> = park.iter().map(|s| entity_of(s).to_bits()).collect();
        return WhereIs {
            state: (park.len() == 1).then(|| park[0].clone()),
            from: (park.len() == 1).then_some("park"),
            dxcc: Some(if ents.len() == 1 {
                f64::from_bits(*ents.iter().next().unwrap())
            } else {
                dxcc
            }),
        };
    }
    if dxcc != 291.0 {
        return WhereIs {
            state: Some(if dxcc == 6.0 { "AK" } else { "HI" }.into()),
            from: Some("entity"),
            dxcc: Some(dxcc),
        };
    }
    let none = WhereIs {
        state: None,
        from: None,
        dxcc: Some(dxcc),
    };
    let home = strip_suffix_re(&c);
    if hint.location.is_some_and(|l| !jsutil::trim(l).is_empty()) || home.contains('/') {
        return none;
    }
    let Some(p) = places.get(home).filter(|p| p.state.is_some()) else {
        return none;
    };
    let a = hint
        .grid
        .filter(|g| !g.is_empty())
        .and_then(|g| grid_to_lat_lon(&g.chars().take(4).collect::<String>()));
    let b = p.grid.as_deref().and_then(grid_to_lat_lon);
    if let (Some(a), Some(b)) = (a, b)
        && path_to(a, b).km > 300.0
    {
        return none;
    }
    WhereIs {
        state: p.state.clone(),
        from: Some("lookup"),
        dxcc: Some(dxcc),
    }
}

/// `c.replace(/\/(QRPP?|AE|AG|KT)$/, '')`
fn strip_suffix_re(c: &str) -> &str {
    for s in ["/QRPP", "/QRP", "/AE", "/AG", "/KT"] {
        if let Some(h) = c.strip_suffix(s) {
            return h;
        }
    }
    c
}

/// One contact as the awards see it.
#[derive(Debug, Clone)]
pub struct AwardContact {
    pub id: i64,
    pub station: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub mode_group: String,
    pub ts: String,
    pub qsl: bool,
    pub lotw: bool,
    pub qrz: bool,
    pub own: bool,
    pub use_dxcc: bool,
    pub use_was: bool,
    pub use_waz: bool,
    pub use_vucc: bool,
    pub dxcc: Option<String>,
    pub from_call: bool,
    pub country: Option<String>,
    pub cty_name: Option<String>,
    pub state: Option<String>,
    pub derived: bool,
    pub zone: Option<u32>,
    pub zone_qsl: bool,
    pub ituz: Option<u32>,
    pub subdiv: Option<String>,
    pub grid: Option<String>,
    pub rig: Option<String>,
}

/// A row of `qsos` as the awards read it.
#[derive(Debug, Clone)]
pub struct AwardRow {
    pub id: i64,
    pub station: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub mode_group: String,
    pub ts: String,
    pub lotw_qsl: i64,
    pub qrz_qsl: bool,
    pub fields: AdifRecord,
    pub defaults: AdifRecord,
    /// The confirming LoTW record's fields, for a confirmed QSO.
    pub qslf: Option<AdifRecord>,
}

fn eligible(
    call: &str,
    band: &str,
    band_rx: Option<&str>,
    prop: Option<&str>,
    sat: Option<&str>,
    ts: &str,
) -> (bool, bool, bool, bool) {
    let prop = jsutil::trim(prop.unwrap_or("")).to_uppercase();
    let relayed = ["RPT", "ECH", "IRL", "INTERNET"].contains(&prop.as_str());
    let direct = !(prop == "SAT" || sat.is_some_and(|s| !s.is_empty()) || relayed);
    let up = call.to_uppercase();
    let land = !(up.ends_with("/MM") || up.ends_with("/AM"));
    let cross = band_rx.is_some_and(|b| {
        !jsutil::trim(b).is_empty() && jsutil::trim(b).to_uppercase() != band.to_uppercase()
    });
    let arrl = direct && land && band.to_uppercase() != "60M";
    (
        arrl,
        arrl,
        direct && land && !cross,
        direct && !cross && !up.ends_with("/AM") && ts >= "1983",
    )
}

fn pick(q: &AdifRecord, f: &AdifRecord, k: &str) -> Option<String> {
    if let Some(v) = q
        .get(k)
        .map(|x| jsutil::trim(x).to_string())
        .filter(|x| !x.is_empty())
    {
        return Some(v);
    }
    f.get(k).filter(|v| !v.is_empty()).cloned()
}

/// What `awardContacts` gives.
#[derive(Debug, Clone)]
pub struct AwardContacts {
    pub home: Option<String>,
    pub scope: Scopes,
    pub contacts: Vec<AwardContact>,
    pub busted: i64,
}

/// Every contact with what it counts as, for one station (the live one when none is given).
pub fn award_contacts(
    rows: &[AwardRow],
    stations: &[Station],
    station: Option<&str>,
    via: Via,
    cty: Option<&Cty>,
    places: &HashMap<String, Place>,
    today: &str,
) -> AwardContacts {
    let (home, scope) = award_scope(stations, station, today);
    let set = |s: &AwardScope| s.stations.iter().cloned().collect::<HashSet<String>>();
    let (in_dxcc, in_was, in_waz, in_vucc) = (
        set(&scope.dxcc),
        set(&scope.was),
        set(&scope.waz),
        set(&scope.vucc),
    );
    let everything = home.is_none();
    let empty = AdifRecord::new();
    let mut contacts = vec![];
    let mut busted = 0;
    for row in rows {
        let own = everything || Some(&row.station) == home.as_ref();
        let f = &row.fields;
        if f.get("APP_W1GIV_BUSTED").map(String::as_str) == Some("Y") {
            if own {
                busted += 1;
            }
            continue;
        }
        let near = (
            everything || in_dxcc.contains(&row.station),
            everything || in_was.contains(&row.station),
            everything || in_waz.contains(&row.station),
            everything || in_vucc.contains(&row.station),
        );
        if !own && !near.0 && !near.1 && !near.2 && !near.3 {
            continue;
        }
        let q = row.qslf.as_ref().unwrap_or(&empty);
        let lotw = row.lotw_qsl == 1;
        let qrz = row.qrz_qsl;
        let qsl = match via {
            Via::Qrz => qrz,
            Via::Both => lotw || qrz,
            Via::Lotw => lotw,
        };
        let ok = eligible(
            &row.call,
            &row.band,
            f.get("BAND_RX").map(String::as_str),
            pick(q, f, "PROP_MODE").as_deref(),
            pick(q, f, "SAT_NAME").as_deref(),
            &row.ts,
        );
        let (use_dxcc, use_was, use_waz, use_vucc) = (
            near.0 && ok.0,
            near.1 && ok.1,
            near.2 && ok.2,
            near.3 && ok.3,
        );
        let adif = pick(q, f, "DXCC").map(|d| number_to_string(number(&d)));
        let adif_d = adif.filter(|a| a != "0" && a != "NaN");
        let cqz = pick(q, f, "CQZ");
        let res = if cty.is_some() && (adif_d.is_none() || cqz.is_none()) {
            cty.and_then(|c| c.resolve(&row.call))
        } else {
            None
        };
        let d: Option<String> = adif_d
            .clone()
            .or_else(|| res.as_ref().map(|r| number_to_string(r.dxcc)));
        let us = d.as_ref().is_none_or(|d| US_ENTITIES.contains(&d.as_str()));
        let entity_state = match d.as_deref() {
            Some("6") => Some("AK"),
            Some("110") => Some("HI"),
            _ => None,
        };
        let mut state = if us {
            us_state(pick(q, f, "STATE").as_deref())
        } else {
            None
        };
        let mut derived = false;
        if let Some(es) = entity_state.filter(|_| adif_d.is_some() || state.is_none()) {
            state = Some(es.to_string());
            derived = adif_d.is_none();
        } else if state.is_none() && d.as_deref() == Some("291") {
            let hint = Hint {
                dxcc: d.as_deref(),
                location: None,
                grid: f.get("GRIDSQUARE").map(String::as_str),
            };
            state = state_of(cty, places, &row.call, &hint).state;
            derived = state.is_some();
        }
        let in_range = |z: f64| (1.0..=40.0).contains(&z);
        let mut zone = if let (Some(es), Some(_)) = (entity_state, &adif_d) {
            us_cq_zone(es).map(f64::from).unwrap_or(f64::NAN)
        } else if let Some(z) = &cqz {
            number(z)
        } else {
            f64::NAN
        };
        let mut zone_qsl = qsl;
        if !in_range(zone)
            && d.as_deref() == Some("291")
            && let Some(st) = &state
        {
            zone = us_cq_zone(st).map(f64::from).unwrap_or(f64::NAN);
            zone_qsl = qsl && !derived;
        }
        if !in_range(zone)
            && let Some(r) = &res
            && d.as_deref() == Some(number_to_string(r.dxcc).as_str())
            && d.as_deref() != Some("291")
        {
            zone = r.cqz;
        }
        let lg = f.get("GRIDSQUARE").map(|g| jsutil::trim(g).to_string());
        let qg = q.get("GRIDSQUARE").map(|g| jsutil::trim(g).to_string());
        let head = |g: &str| g.chars().take(4).collect::<String>().to_uppercase();
        let grid = match (&qg, &lg) {
            (Some(qg), lg)
                if !qg.is_empty()
                    && lg
                        .as_ref()
                        .is_none_or(|l| l.is_empty() || head(qg) != head(l)) =>
            {
                Some(qg.clone())
            }
            _ => lg.clone(),
        };
        let ituz = number(&pick(q, f, "ITUZ").unwrap_or_default());
        let rig = f
            .get("MY_RIG")
            .or_else(|| row.defaults.get("MY_RIG"))
            .map(|r| jsutil::trim(r).to_string())
            .filter(|r| !r.is_empty());
        contacts.push(AwardContact {
            id: row.id,
            station: row.station.clone(),
            call: row.call.clone(),
            band: row.band.clone(),
            mode: row.mode.clone(),
            mode_group: row.mode_group.clone(),
            ts: row.ts.clone(),
            qsl,
            lotw,
            qrz,
            own,
            use_dxcc,
            use_was,
            use_waz,
            use_vucc,
            from_call: adif_d.is_none(),
            country: pick(q, f, "COUNTRY"),
            cty_name: res
                .as_ref()
                .filter(|r| d.as_deref() == Some(number_to_string(r.dxcc).as_str()))
                .map(|r| r.entity.clone()),
            dxcc: d,
            state,
            derived,
            zone: in_range(zone).then_some(zone as u32),
            zone_qsl,
            ituz: (1.0..=90.0).contains(&ituz).then_some(ituz as u32),
            subdiv: pick(q, f, "STATE")
                .map(|s| jsutil::trim(&s).to_uppercase())
                .filter(|s| !s.is_empty()),
            grid: grid.filter(|g| grid_ok(g)).map(|g| head(&g)),
            rig,
        });
    }
    AwardContacts {
        home,
        scope,
        contacts,
        busted,
    }
}

/// Entities worked and confirmed on one band.
type BandSets = (IndexMap<String, ()>, IndexMap<String, ()>);

/// Progress for the Awards page (`awards`), as the JSON the API gives.
pub fn awards(ac: &AwardContacts, cty: Option<&Cty>) -> Value {
    struct Ent {
        country: String,
        from_adif: bool,
        confirmed: bool,
        bands: IndexMap<String, bool>,
        from_call: bool,
    }
    let mut ent: IndexMap<String, Ent> = IndexMap::new();
    let mut by_band: IndexMap<String, BandSets> = IndexMap::new();
    let mut states: IndexMap<String, (bool, bool)> = IndexMap::new();
    let mut combos: IndexMap<String, IndexMap<String, bool>> = IndexMap::new();
    let mut zones: IndexMap<u32, bool> = IndexMap::new();
    let mut vucc: IndexMap<String, IndexMap<String, bool>> = IndexMap::new();
    let mut rigs: IndexMap<Option<String>, i64> = IndexMap::new();
    let mut own: Vec<&AwardContact> = vec![];
    let (mut resolved_n, mut unknown_n) = (0, 0);
    for c in &ac.contacts {
        if c.own {
            own.push(c);
            *rigs.entry(c.rig.clone()).or_insert(0) += 1;
        }
        if c.use_dxcc && c.dxcc.is_some() && c.from_call {
            resolved_n += 1;
        }
        if c.own && c.dxcc.is_none() {
            unknown_n += 1;
        }
        if let (Some(d), true) = (&c.dxcc, c.use_dxcc) {
            let e = ent.entry(d.clone()).or_insert(Ent {
                country: String::new(),
                from_adif: false,
                confirmed: false,
                bands: IndexMap::new(),
                from_call: true,
            });
            if let Some(country) = c
                .country
                .as_ref()
                .filter(|x| !x.is_empty())
                .filter(|_| !e.from_adif)
            {
                e.country = country.clone();
                e.from_adif = true;
            } else if e.country.is_empty()
                && let Some(n) = &c.cty_name
            {
                e.country = n.clone();
            }
            e.confirmed |= c.qsl;
            if !c.from_call {
                e.from_call = false;
            }
            let was = e.bands.get(&c.band).copied().unwrap_or(false);
            e.bands.insert(c.band.clone(), was || c.qsl);
            let b = by_band.entry(c.band.clone()).or_default();
            b.0.insert(d.clone(), ());
            if c.qsl {
                b.1.insert(d.clone(), ());
            }
        }
        let st_qsl = c.qsl && !c.derived;
        let band = c.band.to_uppercase();
        if let (true, Some(state)) = (c.use_was, &c.state) {
            let cur = states.get(state).copied();
            states.insert(
                state.clone(),
                (
                    cur.is_some_and(|x| x.0) || st_qsl,
                    cur.map_or(c.derived, |x| x.1 && c.derived),
                ),
            );
            let mut keys = vec![format!("{band}|{}", c.mode_group)];
            if c.mode.to_uppercase() == "FT8" {
                keys.push(format!("{band}|FT8"));
            }
            for k in keys {
                let m = combos.entry(k).or_default();
                let was = m.get(state).copied().unwrap_or(false);
                m.insert(state.clone(), was || st_qsl);
            }
        }
        if let (true, Some(z)) = (c.use_waz, c.zone) {
            let was = zones.get(&z).copied().unwrap_or(false);
            zones.insert(z, was || c.zone_qsl);
        }
        if let (true, Some(_), Some(g)) = (c.use_vucc, vucc_goal(&band), &c.grid) {
            let m = vucc.entry(band.clone()).or_default();
            let was = m.get(g).copied().unwrap_or(false);
            m.insert(g.clone(), was || c.qsl);
        }
    }
    // An entity known only by its DXCC number takes its name from cty.
    let cty_name: HashMap<String, String> = cty
        .map(|c| {
            c.entity_names()
                .into_iter()
                .map(|(d, n)| (number_to_string(d), n))
                .collect()
        })
        .unwrap_or_default();
    let mut entities: Vec<(String, Value)> = ent
        .iter()
        .map(|(dxcc, e)| {
            let country = title_case(if !e.country.is_empty() { &e.country } else { cty_name.get(&number_to_string(number(dxcc))).map(String::as_str).unwrap_or("") });
            let v = json!({
                "dxcc": dxcc, "country": country, "confirmed": e.confirmed,
                "bands": e.bands.keys().collect::<Vec<_>>(),
                "confirmedBands": e.bands.iter().filter(|(_, c)| **c).map(|(b, _)| b).collect::<Vec<_>>(),
                "fromCall": e.from_call,
            });
            (country, v)
        })
        .collect();
    entities.sort_by(|a, b| locale_compare(&a.0, &b.0));
    let entities: Vec<Value> = entities.into_iter().map(|e| e.1).collect();
    let n_conf = entities
        .iter()
        .filter(|e| e["confirmed"] == json!(true))
        .count();
    let mut by_band_json = Map::new();
    for (b, s) in &by_band {
        by_band_json.insert(
            b.clone(),
            json!({ "worked": s.0.len(), "confirmed": s.1.len() }),
        );
    }
    let mut st: Vec<(&String, &(bool, bool))> = states.iter().collect();
    st.sort_by(|a, b| locale_compare(a.0, b.0));
    let states_json: Vec<Value> = st
        .iter()
        .map(|(s, (c, d))| {
            let mut m = Map::new();
            m.insert("state".into(), json!(s));
            m.insert("confirmed".into(), json!(c));
            if *d && !*c {
                m.insert("derived".into(), json!(true));
            }
            Value::Object(m)
        })
        .collect();
    let mut combos_json = Map::new();
    for (k, m) in &combos {
        combos_json.insert(
            k.clone(),
            Value::Array(
                m.iter()
                    .map(|(s, c)| json!({ "state": s, "confirmed": c }))
                    .collect(),
            ),
        );
    }
    let mut zv: Vec<(&u32, &bool)> = zones.iter().collect();
    zv.sort_by_key(|z| *z.0);
    let mut vucc_json = Map::new();
    for (band, m) in &vucc {
        let mut g: Vec<(&String, &bool)> = m.iter().collect();
        g.sort_by(|a, b| locale_compare(a.0, b.0));
        vucc_json.insert(
            band.clone(),
            json!({
                "worked": m.len(), "confirmed": m.values().filter(|c| **c).count(), "goal": vucc_goal(band),
                "grids": g.iter().map(|(g, c)| json!({ "grid": g, "confirmed": c })).collect::<Vec<_>>(),
            }),
        );
    }
    let mut rig_list: Vec<(&Option<String>, &i64)> = rigs.iter().collect();
    rig_list.sort_by(|a, b| {
        b.1.cmp(a.1).then_with(|| {
            locale_compare(a.0.as_deref().unwrap_or("~"), b.0.as_deref().unwrap_or("~"))
        })
    });
    let bands: HashSet<&str> = own.iter().map(|c| c.band.as_str()).collect();
    let modes: HashSet<&str> = own.iter().map(|c| c.mode_group.as_str()).collect();
    json!({
        "station": ac.home,
        "scope": ac.scope.to_json(),
        "dxcc": {
            "worked": entities.len(), "confirmed": n_conf, "byBand": Value::Object(by_band_json),
            "entities": entities, "resolved": resolved_n, "unknown": unknown_n,
        },
        "was": {
            "worked": states.len(), "confirmed": states.values().filter(|s| s.0).count(),
            "states": states_json, "combos": Value::Object(combos_json),
        },
        "waz": {
            "worked": zones.len(), "confirmed": zones.values().filter(|c| **c).count(),
            "zones": zv.iter().map(|(z, c)| json!({ "zone": z, "confirmed": c })).collect::<Vec<_>>(),
        },
        "vucc": Value::Object(vucc_json),
        "rigs": rig_list.iter().map(|(r, n)| json!({ "rig": r, "qsos": n })).collect::<Vec<_>>(),
        "totals": { "qsos": own.len(), "confirmed": own.iter().filter(|c| c.qsl).count(), "bands": bands.len(), "modes": modes.len() },
        "busted": ac.busted,
    })
}

/// The kinds of square an award has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwardKind {
    Dxcc,
    State,
    Zone,
    Grid,
}

/// The contacts behind one entity, state, zone or grid on a band, newest first, by the award's own rules.
pub fn award_behind(ac: &AwardContacts, kind: AwardKind, key: &str, band: Option<&str>) -> Value {
    let k = match kind {
        AwardKind::State => us_state(Some(key)).unwrap_or_else(|| jsutil::trim(key).to_uppercase()),
        _ => jsutil::trim(key).to_uppercase(),
    };
    let b = band.map(|b| b.to_uppercase());
    let mut list: Vec<&AwardContact> = ac
        .contacts
        .iter()
        .filter(|c| {
            (b.is_none() || b.as_deref() == Some(c.band.to_uppercase().as_str()))
                && match kind {
                    AwardKind::Dxcc => c.use_dxcc && c.dxcc.as_deref() == Some(k.as_str()),
                    AwardKind::State => c.use_was && c.state.as_deref() == Some(k.as_str()),
                    AwardKind::Zone => {
                        c.use_waz && c.zone.map(|z| z.to_string()).as_deref() == Some(k.as_str())
                    }
                    AwardKind::Grid => {
                        c.use_vucc
                            && c.grid.as_deref() == Some(k.as_str())
                            && vucc_goal(&c.band.to_uppercase()).is_some()
                    }
                }
        })
        .collect();
    list.sort_by(|a, b| locale_compare(&b.ts, &a.ts));
    let rows: Vec<Value> = list
        .iter()
        .map(|c| {
            let confirmed = match kind {
                AwardKind::State => c.qsl && !c.derived,
                AwardKind::Zone => c.zone_qsl,
                _ => c.qsl,
            };
            json!({
                "id": c.id, "call": c.call, "band": c.band, "mode": c.mode, "time": c.ts, "station": c.station,
                "lotw": c.lotw, "qrz": c.qrz, "confirmed": confirmed, "derived": kind == AwardKind::State && c.derived,
            })
        })
        .collect();
    json!({
        "station": ac.home, "worked": !rows.is_empty(), "confirmed": rows.iter().any(|r| r["confirmed"] == json!(true)),
        "total": rows.len(), "contacts": rows.iter().take(40).collect::<Vec<_>>(),
    })
}

/// Current DXCC entities and US states the station has never worked.
pub fn award_missing(ac: &AwardContacts, cty: Option<&Cty>) -> Value {
    let a = awards(ac, cty);
    let had: HashSet<&str> = a["dxcc"]["entities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["dxcc"].as_str())
        .collect();
    let st: HashSet<&str> = a["was"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["state"].as_str())
        .collect();
    let mut out: IndexMap<u64, (String, Value)> = IndexMap::new();
    for e in cty.map(|c| c.entities.as_slice()).unwrap_or(&[]) {
        if e.wae
            || had.contains(number_to_string(e.dxcc).as_str())
            || out.contains_key(&e.dxcc.to_bits())
        {
            continue;
        }
        out.insert(
            e.dxcc.to_bits(),
            (e.name.clone(), json!({ "dxcc": number_to_string(e.dxcc), "country": e.name, "prefix": e.prefix, "cont": e.cont, "cqz": Num(e.cqz) })),
        );
    }
    let mut list: Vec<(String, Value)> = out.into_values().collect();
    list.sort_by(|x, y| locale_compare(&x.0, &y.0));
    let mut missing: Vec<&str> = US_STATES
        .iter()
        .copied()
        .filter(|x| !st.contains(x))
        .collect();
    missing.sort_unstable();
    json!({ "station": a["station"], "entities": list.into_iter().map(|e| e.1).collect::<Vec<_>>(), "states": missing })
}
