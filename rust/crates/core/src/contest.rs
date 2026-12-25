//! Contest logging, the pure part: the rules of `src/features/contest/defs.ts` and the scoring, the typed exchange, the
//! ADIF record and the Cabrillo file of `src/features/contest.ts`. Behaviour is the TypeScript's, edge cases included.

use crate::dxcc::Resolved;
use crate::geo::{grid_to_lat_lon, path_to};
use crate::jsutil::{self, Num, slice16};
use crate::log::{js_string, js_truthy};
use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// An exchange (or the category) as typed: field name to value, in the order stored.
pub type Fields = IndexMap<String, String>;
/// The DXCC resolver.
pub type Resolve<'a> = dyn Fn(&str) -> Option<Resolved> + 'a;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Fam {
    CW,
    PH,
    DG,
}

impl Fam {
    pub fn as_str(self) -> &'static str {
        match self {
            Fam::CW => "CW",
            Fam::PH => "PH",
            Fam::DG => "DG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Rst,
    Serial,
    Text,
    Section,
    State,
    Loc,
    Cqzone,
    Ituzone,
    Grid,
    Class,
    Name,
    Power,
    County,
    Check,
    Prec,
    Member,
}

#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blank: Option<&'static str>,
}

#[derive(Debug)]
pub struct ContestDef {
    pub id: &'static str,
    pub name: &'static str,
    pub cabrillo: &'static str,
    /// The calendar title pattern, and what may not follow the match (a lookahead of the TypeScript's pattern).
    matches: Option<Regex>,
    not_after: Option<Regex>,
    pub bands: Vec<&'static str>,
    pub fams: &'static [Fam],
    pub sent: Vec<Field>,
    pub rcvd: Vec<Field>,
    pub dupe: &'static str,
    pub no_modes: &'static [&'static str],
    pub digital: Option<&'static [&'static str]>,
    pub mult_list: Option<&'static [&'static str]>,
    pub mult_name: Option<&'static str>,
    pub note: Option<&'static str>,
}

/// What the rules need to know about a station.
#[derive(Debug, Clone, Default)]
pub struct Station {
    pub call: String,
    pub dxcc: Option<f64>,
    pub cont: Option<String>,
    pub cqz: Option<f64>,
    pub ituz: Option<f64>,
    pub grid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Q {
    pub call: String,
    pub band: String,
    pub fam: Fam,
    pub rcvd: Fields,
    pub them: Station,
    pub ts: Option<String>,
    pub freq: Option<f64>,
}

const HF: [&str; 6] = ["160M", "80M", "40M", "20M", "15M", "10M"];
const HF_ALL: [&str; 8] = ["160M", "80M", "40M", "20M", "15M", "10M", "6M", "2M"];
const VHF: [&str; 10] = [
    "6M", "2M", "1.25M", "70CM", "33CM", "23CM", "13CM", "9CM", "6CM", "3CM",
];

pub const US_STATES: [&str; 50] = [
    "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA", "KS",
    "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM", "NY",
    "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA", "WV",
    "WI", "WY",
];

/// ARRL and RAC sections (85).
pub const SECTIONS: [&str; 85] = [
    "AK", "AL", "AR", "AZ", "CO", "CT", "DE", "EB", "EMA", "ENY", "EPA", "EWA", "GA", "IA", "ID",
    "IL", "IN", "KS", "KY", "LA", "LAX", "MDC", "ME", "MI", "MN", "MO", "MS", "MT", "NC", "ND",
    "NE", "NFL", "NH", "NLI", "NM", "NNJ", "NNY", "NTX", "NV", "OH", "OK", "OR", "ORG", "PAC",
    "PR", "RI", "SB", "SC", "SCV", "SD", "SDG", "SF", "SFL", "SJV", "SNJ", "STX", "SV", "TN", "UT",
    "VA", "VI", "VT", "WCF", "WI", "WMA", "WNY", "WPA", "WTX", "WV", "WWA", "WY", "AB", "BC", "GH",
    "MB", "NB", "NL", "NS", "ONE", "ONN", "ONS", "PE", "QC", "SK", "TER",
];

const RTTY_VE: [&str; 14] = [
    "NB", "NS", "QC", "ON", "MB", "SK", "AB", "BC", "NT", "NL", "LB", "NU", "YT", "PE",
];

const XE_STATES: [&str; 32] = [
    "AGS", "BAC", "BCS", "CAM", "CHI", "CHH", "CMX", "COA", "COL", "DGO", "EMX", "GTO", "GRO",
    "HGO", "JAL", "MIC", "MOR", "NAY", "NLE", "OAX", "PUE", "QRO", "QUI", "SLP", "SIN", "SON",
    "TAB", "TAM", "TLX", "VER", "YUC", "ZAC",
];

const US_AREA_DXCC: [f64; 19] = [
    291.0, 1.0, 6.0, 110.0, 202.0, 285.0, 43.0, 103.0, 9.0, 20.0, 123.0, 134.0, 138.0, 166.0,
    174.0, 182.0, 197.0, 297.0, 515.0,
];

fn f(key: &'static str, label: &'static str, kind: Kind) -> Field {
    Field {
        key,
        label,
        kind,
        optional: false,
        blank: None,
    }
}

fn dx(mut x: Field) -> Field {
    x.optional = true;
    x.blank = Some("DX");
    x
}

/// A case-insensitive pattern as JavaScript's `/.../i` without the `u` flag reads it.
fn re(p: &str) -> Regex {
    Regex::new(&format!("(?i-u){p}")).unwrap()
}

struct D {
    id: &'static str,
    name: &'static str,
    cabrillo: &'static str,
    matches: &'static str,
    bands: Vec<&'static str>,
    fams: &'static [Fam],
    sent: Vec<Field>,
    rcvd: Vec<Field>,
    dupe: &'static str,
}

fn def(d: D) -> ContestDef {
    ContestDef {
        id: d.id,
        name: d.name,
        cabrillo: d.cabrillo,
        matches: (!d.matches.is_empty()).then(|| re(d.matches)),
        not_after: None,
        bands: d.bands,
        fams: d.fams,
        sent: d.sent,
        rcvd: d.rcvd,
        dupe: d.dupe,
        no_modes: &[],
        digital: None,
        mult_list: None,
        mult_name: None,
        note: None,
    }
}

const ALL3: &[Fam] = &[Fam::CW, Fam::PH, Fam::DG];
const CWPH: &[Fam] = &[Fam::CW, Fam::PH];
const CW: &[Fam] = &[Fam::CW];
const DG: &[Fam] = &[Fam::DG];
const RTTY: &[&str] = &["RTTY"];

/// The contest definitions, in the order `CONTESTS` lists them.
pub static CONTESTS: LazyLock<Vec<ContestDef>> = LazyLock::new(|| {
    use Kind::*;
    let rst = || f("rst", "RST", Rst);
    let fd: Vec<&'static str> = HF.iter().chain(VHF.iter()).copied().collect();
    let all: Vec<&'static str> = HF
        .iter()
        .chain(["60M", "30M", "17M", "12M"].iter())
        .chain(VHF.iter())
        .copied()
        .collect();
    let class_section = || vec![f("class", "Class", Class), f("section", "Section", Section)];
    let ss = || {
        vec![
            f("nr", "Nr", Serial),
            f("prec", "Prec", Prec),
            f("check", "Check", Check),
            f("section", "Section", Section),
        ]
    };
    let five = || vec!["80M", "40M", "20M", "15M", "10M"];
    let zone = || f("zone", "CQ zone", Cqzone);
    let rtty_loc = || dx(f("loc", "State / prov (W/VE)", Loc));
    let grid = || vec![f("grid", "Grid", Grid)];
    let nr = || vec![rst(), f("nr", "Nr", Serial)];
    vec![
        ContestDef {
            note: Some(
                "Power multiplier and bonus points are added on the sponsor's summary sheet.",
            ),
            ..def(D {
                id: "ARRL-FD",
                name: "ARRL Field Day",
                cabrillo: "ARRL-FD",
                matches: r"^ARRL Field Day",
                bands: fd.clone(),
                fams: ALL3,
                sent: class_section(),
                rcvd: class_section(),
                dupe: "band-mode",
            })
        },
        ContestDef {
            no_modes: &["FT8", "FT4"],
            note: Some(
                "Objectives and power multiplier go on the summary sheet. No WSJT modes (FT8, FT4).",
            ),
            ..def(D {
                id: "WFD",
                name: "Winter Field Day",
                cabrillo: "WFD",
                matches: r"Winter Field Day",
                bands: fd,
                fams: ALL3,
                sent: class_section(),
                rcvd: class_section(),
                dupe: "band-mode",
            })
        },
        ContestDef {
            mult_list: Some(&SECTIONS),
            mult_name: Some("Sections"),
            ..def(D {
                id: "ARRL-SS",
                name: "ARRL Sweepstakes",
                cabrillo: "ARRL-SS-CW",
                matches: r"^ARRL (November )?Sweepstakes",
                bands: HF.to_vec(),
                fams: CWPH,
                sent: ss(),
                rcvd: ss(),
                dupe: "once",
            })
        },
        ContestDef {
            mult_name: Some("States, provinces, Mexican states, DXCC per mode"),
            note: Some(
                "Operate at most 36 of the 48 hours; breaks of 30 minutes or more count as off. The log is due 7 days after the contest.",
            ),
            ..def(D {
                id: "ARRL-10",
                name: "ARRL 10-Meter",
                cabrillo: "ARRL-10",
                matches: r"^ARRL 10-Meter",
                bands: vec!["10M"],
                fams: CWPH,
                sent: vec![rst(), f("loc", "State", Loc)],
                rcvd: vec![rst(), f("loc", "State / serial", Loc)],
                dupe: "mode",
            })
        },
        ContestDef {
            mult_name: Some("DXCC per band"),
            note: Some("W/VE stations work DX only (KH6 and KL7 are DX)."),
            ..def(D {
                id: "ARRL-DX",
                name: "ARRL International DX (W/VE side)",
                cabrillo: "ARRL-DX-CW",
                matches: r"^ARRL Inter(national|\.)? DX\b",
                bands: HF.to_vec(),
                fams: CWPH,
                sent: vec![rst(), f("loc", "State", State)],
                rcvd: vec![rst(), f("power", "Power", Power)],
                dupe: "band",
            })
        },
        ContestDef {
            not_after: Some(re(r"^ WPX")),
            digital: Some(RTTY),
            mult_name: Some("Zones, countries, W/VE areas per band"),
            ..def(D {
                id: "CQ-WW-RTTY",
                name: "CQ WW RTTY DX",
                cabrillo: "CQ-WW-RTTY",
                matches: r"^CQ (WW|World[- ]?Wide) (DX Contest, )?RTTY",
                bands: five(),
                fams: DG,
                sent: vec![rst(), zone(), rtty_loc()],
                rcvd: vec![rst(), zone(), rtty_loc()],
                dupe: "band",
            })
        },
        ContestDef {
            // (?!.*(VHF|RTTY|WPX)): `.` stops at a line end
            not_after: Some(re(r"^(?u:[^\n\r\x{2028}\x{2029}])*(VHF|RTTY|WPX)")),
            mult_name: Some("Zones and countries per band"),
            ..def(D {
                id: "CQ-WW",
                name: "CQ World Wide DX",
                cabrillo: "CQ-WW-CW",
                matches: r"^CQ (WW|World[- ]?Wide)\b",
                bands: HF.to_vec(),
                fams: CWPH,
                sent: vec![rst(), zone()],
                rcvd: vec![rst(), zone()],
                dupe: "band",
            })
        },
        ContestDef {
            mult_name: Some("Prefixes"),
            digital: Some(RTTY),
            ..def(D {
                id: "CQ-WPX",
                name: "CQ WPX",
                cabrillo: "CQ-WPX-CW",
                matches: r"^CQ (WW )?(RTTY )?WPX",
                bands: HF.to_vec(),
                fams: ALL3,
                sent: nr(),
                rcvd: nr(),
                dupe: "band",
            })
        },
        ContestDef {
            digital: Some(RTTY),
            mult_name: Some("States, provinces, NA countries per band"),
            ..def(D {
                id: "NAQP",
                name: "North American QSO Party",
                cabrillo: "NAQP-CW",
                matches: r"^(North American QSO Party|NAQP)",
                bands: HF.to_vec(),
                fams: ALL3,
                sent: vec![f("name", "Name", Name), f("loc", "State", Loc)],
                rcvd: vec![f("name", "Name", Name), f("loc", "State / prov / DX", Loc)],
                dupe: "band",
            })
        },
        ContestDef {
            mult_name: Some("Grids per band"),
            ..def(D {
                id: "ARRL-VHF",
                name: "ARRL VHF (January, June, September)",
                cabrillo: "ARRL-VHF-JUN",
                matches: r"^ARRL (January|June|September) VHF",
                bands: VHF.to_vec(),
                fams: ALL3,
                sent: grid(),
                rcvd: grid(),
                dupe: "band",
            })
        },
        ContestDef {
            mult_name: Some("Grids per band"),
            ..def(D {
                id: "CQ-VHF",
                name: "CQ World Wide VHF",
                cabrillo: "CQ-VHF",
                matches: r"^CQ (WW|World[- ]?Wide) VHF",
                bands: vec!["6M", "2M"],
                fams: ALL3,
                sent: grid(),
                rcvd: grid(),
                dupe: "band",
            })
        },
        ContestDef {
            mult_name: Some("Counties"),
            note: Some(
                "Set the Cabrillo contest name to the sponsor's (a state abbreviation plus QSO-PARTY, like OH-QSO-PARTY; the main log then writes CNTY as \"OH,County\").",
            ),
            ..def(D {
                id: "QSO-PARTY",
                name: "State QSO party (outside the state)",
                cabrillo: "QSO-PARTY",
                matches: r"QSO Party",
                bands: HF_ALL
                    .iter()
                    .chain(["30M", "17M", "12M"].iter())
                    .copied()
                    .collect(),
                fams: ALL3,
                sent: vec![rst(), f("loc", "State", Loc)],
                rcvd: vec![rst(), f("county", "County", County)],
                dupe: "band-mode",
            })
        },
        ContestDef {
            mult_name: Some("ITU zones and HQ stations per band"),
            ..def(D {
                id: "IARU-HF",
                name: "IARU HF Championship",
                cabrillo: "IARU-HF",
                matches: r"^IARU HF",
                bands: HF.to_vec(),
                fams: CWPH,
                sent: vec![rst(), f("zone", "ITU zone", Ituzone)],
                rcvd: vec![rst(), f("zone", "ITU zone / HQ", Ituzone)],
                dupe: "band-mode",
            })
        },
        ContestDef {
            mult_name: Some("Calls"),
            ..def(D {
                id: "CWT",
                name: "CWops Test (CWT)",
                cabrillo: "CWOPS-CWT",
                matches: r"^CWops Test",
                bands: HF.to_vec(),
                fams: CW,
                sent: vec![f("name", "Name", Name), f("member", "Nr / state", Member)],
                rcvd: vec![f("name", "Name", Name), f("member", "Nr / state", Member)],
                dupe: "band",
            })
        },
        ContestDef {
            mult_name: Some("Sections and DXCC"),
            ..def(D {
                id: "ARRL-160",
                name: "ARRL 160-Meter (W/VE side)",
                cabrillo: "ARRL-160",
                matches: r"^ARRL 160-Meter",
                bands: vec!["160M"],
                fams: CW,
                sent: vec![rst(), f("section", "Section", Section)],
                rcvd: vec![rst(), dx(f("section", "Section (W/VE)", Section))],
                dupe: "once",
            })
        },
        ContestDef {
            digital: Some(RTTY),
            mult_name: Some("States, provinces, DXCC"),
            ..def(D {
                id: "ARRL-RTTY",
                name: "ARRL RTTY Roundup",
                cabrillo: "ARRL-RTTY",
                matches: r"^ARRL RTTY Roundup",
                bands: five(),
                fams: DG,
                sent: vec![rst(), f("loc", "State", Loc)],
                rcvd: vec![rst(), f("loc", "State / serial", Loc)],
                dupe: "band",
            })
        },
        ContestDef {
            no_modes: RTTY,
            note: Some("Points come from the distance between the 4-character squares."),
            ..def(D {
                id: "ARRL-DIGI",
                name: "ARRL International Digital",
                cabrillo: "ARRL-DIGI",
                matches: r"^ARRL Inter(national|\.)? Digital",
                bands: HF.iter().chain(["6M"].iter()).copied().collect(),
                fams: DG,
                sent: grid(),
                rcvd: grid(),
                dupe: "band",
            })
        },
        ContestDef {
            mult_name: Some("States, provinces, countries"),
            note: Some(
                "The WAE countries that are not DXCC entities (Sicily, Shetland and so on) are not counted apart here; the sponsor does.",
            ),
            ..def(D {
                id: "CQ-160",
                name: "CQ 160-Meter",
                cabrillo: "CQ-160-CW",
                matches: r"^CQ 160-?Meter",
                bands: vec!["160M"],
                fams: CWPH,
                sent: vec![rst(), f("loc", "State", Loc)],
                rcvd: vec![rst(), f("loc", "State / CQ zone", Loc)],
                dupe: "once",
            })
        },
        ContestDef {
            note: Some(
                "Points come from the distance between the squares. The sponsor adds the low power and QRP bonuses (yours and theirs), which this score leaves out.",
            ),
            ..def(D {
                id: "STEW-PERRY",
                name: "Stew Perry Topband",
                cabrillo: "STEW-PERRY",
                matches: r"^Stew Perry",
                bands: vec!["160M"],
                fams: CW,
                sent: grid(),
                rcvd: grid(),
                dupe: "once",
            })
        },
        ContestDef {
            note: Some(
                "These rules are generic: one point a contact, no multipliers, and no check of the exchange, so the score shown is not this contest's score. Dupes are by band and mode. The log and the Cabrillo file hold what you type; set the Cabrillo contest name to the sponsor's.",
            ),
            ..def(D {
                id: "GENERIC",
                name: "Any other contest",
                cabrillo: "GENERIC",
                matches: "",
                bands: all,
                fams: ALL3,
                sent: vec![rst(), f("exch", "Exchange", Text)],
                rcvd: vec![rst(), f("exch", "Exchange", Text)],
                dupe: "band-mode",
            })
        },
    ]
});

pub fn contest_def(id: &str) -> Option<&'static ContestDef> {
    CONTESTS.iter().find(|c| c.id == id)
}

impl ContestDef {
    pub fn title_matches(&self, title: &str) -> bool {
        let Some(m) = self.matches.as_ref().and_then(|r| r.find(title)) else {
            return false;
        };
        self.not_after
            .as_ref()
            .is_none_or(|n| !n.is_match(&title[m.end()..]))
    }

    fn has_mults(&self) -> bool {
        !matches!(
            self.id,
            "ARRL-FD" | "WFD" | "ARRL-DIGI" | "STEW-PERRY" | "GENERIC"
        )
    }
}

/// The definition for a calendar title.
pub fn def_for_title(title: &str) -> Option<&'static ContestDef> {
    CONTESTS.iter().find(|c| c.title_matches(title))
}

/// `(s ?? '').trim().toUpperCase()`.
pub fn up(s: &str) -> String {
    jsutil::trim(s).to_uppercase()
}

/// `oneLine`: control characters and line separators would break or add lines in a Cabrillo file.
pub fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// `up` of contest.ts: what is typed, on one line, trimmed, upper case.
pub fn up_line(s: &str) -> String {
    up(&one_line(s))
}

fn upf(x: &Fields, k: &str) -> String {
    up(x.get(k).map_or("", String::as_str))
}

fn grid4(g: &str) -> String {
    slice16(&up(g), 0, 4)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

fn section(x: &str) -> String {
    let v = up(x);
    match v.as_str() {
        "NT" => "TER".into(),
        "PQ" => "QC".into(),
        "GTA" => "GH".into(),
        _ => v,
    }
}

fn is_section(x: &str) -> bool {
    SECTIONS.contains(&x)
}

fn is_mm(call: &str) -> bool {
    up(call).ends_with("/MM")
}

fn ve_area(l: &str) -> &str {
    match l {
        "NWT" => "NT",
        "NF" | "VO1" | "NFL" => "NL",
        "VO2" | "LAB" => "LB",
        "PEI" => "PE",
        _ => l,
    }
}

fn us_loc(l: &str) -> bool {
    l == "DC" || US_STATES.contains(&l)
}

fn is(d: Option<f64>, v: f64) -> bool {
    d == Some(v)
}

/// The DXCC number when JavaScript reads it as true.
fn truthy(d: Option<f64>) -> Option<f64> {
    d.filter(|x| *x != 0.0 && !x.is_nan())
}

fn w_ve(d: Option<f64>) -> bool {
    is(d, 291.0) || is(d, 1.0)
}

fn wve_loc(them: &Station, l: &str) -> Option<String> {
    if is(them.dxcc, 1.0) {
        let a = ve_area(l);
        return RTTY_VE.contains(&a).then(|| a.to_string());
    }
    ((is(them.dxcc, 291.0) || is(them.dxcc, 6.0) || is(them.dxcc, 110.0)) && us_loc(l))
        .then(|| l.to_string())
}

fn wve_wrong(q: &Q, l: &str) -> Vec<String> {
    if !l.is_empty() && w_ve(q.them.dxcc) && wve_loc(&q.them, l).is_none() {
        let what = if is(q.them.dxcc, 1.0) {
            "Canadian province"
        } else {
            "US state"
        };
        return vec![format!("{l} is not a {what}")];
    }
    vec![]
}

static ITU_REGION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:ITU|REGION|R)?([123])$").unwrap());

/// The ARRL 10-Meter multiplier of a QSO: (key, problem).
fn ten_mult(q: &Q) -> (Option<String>, Option<String>) {
    let l = upf(&q.rcvd, "loc");
    let d = q.them.dxcc;
    if is_mm(&q.call) {
        let bare: String = l
            .chars()
            .filter(|c| !jsutil::trim(&c.to_string()).is_empty())
            .collect();
        return match ITU_REGION.captures(&bare) {
            Some(m) => (Some(format!("ITU{}", &m[1])), None),
            None => (
                None,
                (!l.is_empty()).then(|| {
                    format!("a maritime mobile station sends its ITU region (1, 2 or 3), not {l}")
                }),
            ),
        };
    }
    if is(d, 6.0) || is(d, 110.0) {
        let st = if is(d, 6.0) { "AK" } else { "HI" };
        let key = if us_loc(&l) { l.clone() } else { st.into() };
        let problem = (!l.is_empty() && l != st)
            .then(|| format!("this call is in {st}, but the exchange is {l}"));
        return (Some(key), problem);
    }
    if w_ve(d) {
        return (wve_loc(&q.them, &l), wve_wrong(q, &l).into_iter().next());
    }
    if is(d, 50.0) {
        let x = if l == "DF" { "CMX" } else { &l };
        return if XE_STATES.contains(&x) {
            (Some(x.to_string()), None)
        } else {
            (
                None,
                (!l.is_empty()).then(|| {
                    format!("{l} is not a Mexican state on the ARRL list (JAL, CMX, NLE ...)")
                }),
            )
        };
    }
    match truthy(d) {
        Some(d) => (
            Some(format!("DX{}", Num(d))),
            (!l.is_empty() && !digits(&l))
                .then(|| format!("a DX station sends a serial number, not {l}")),
        ),
        None => (
            None,
            Some("the country of this call is not known, so it adds no multiplier".into()),
        ),
    }
}

fn grid_km(a: &str, b: &str) -> Option<f64> {
    let (x, y) = (grid_to_lat_lon(&grid4(a))?, grid_to_lat_lon(&grid4(b))?);
    Some(path_to(x, y).km)
}

static CALL_LIKE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z0-9]{1,3}[0-9][A-Z]+$").unwrap());
static TO_LAST_DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*[0-9])").unwrap());
static END_DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+$").unwrap());

/// CQ WPX prefix.
pub fn wpx_prefix(call: &str) -> String {
    let u = up(call);
    let rest: Vec<&str> = u
        .split('/')
        .filter(|p| !p.is_empty() && !matches!(*p, "P" | "M" | "MM" | "AM" | "QRP" | "A"))
        .collect();
    let homes: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|p| CALL_LIKE.is_match(p))
        .collect();
    let mut base = if homes.is_empty() { &rest } else { &homes }
        .iter()
        .fold("", |a, b| {
            if jsutil::len16(b) > jsutil::len16(a) {
                b
            } else {
                a
            }
        });
    if homes.len() > 1 && rest.len() == 2 && homes[0].len() == homes[1].len() {
        base = rest[1];
    }
    let one_digit = |p: &str| p.len() == 1 && p.as_bytes()[0].is_ascii_digit();
    let pre = rest
        .iter()
        .copied()
        .find(|p| *p != base && jsutil::len16(p) <= 4 && !one_digit(p))
        .filter(|p| !p.is_empty());
    let area = rest.iter().copied().find(|p| one_digit(p));
    if let Some(p) = pre {
        base = p;
    }
    let mut px = match TO_LAST_DIGIT.captures(base) {
        Some(m) if digits(&m[1]) => format!("{base}0"),
        Some(m) => m[1].to_string(),
        None => format!("{}0", slice16(base, 0, 2)),
    };
    if let (Some(a), None) = (area, pre) {
        px = END_DIGITS.replace(&px, a).into_owned();
    }
    px
}

/// `Number.isInteger(Number(z))` and within 1..=max.
fn zone_of(z: f64, max: f64) -> bool {
    z.is_finite() && z == z.trunc() && z >= 1.0 && z <= max
}

fn zone_text(z: &str, max: f64) -> bool {
    zone_of(jsutil::number(z), max)
}

fn same_cont(q: &Q, me: &Station) -> bool {
    q.them.cont.as_ref().is_some_and(|c| !c.is_empty()) && q.them.cont == me.cont
}

fn same_country(q: &Q, me: &Station) -> bool {
    q.them.dxcc.is_some() && q.them.dxcc == me.dxcc
}

impl ContestDef {
    /// More of the exchange in the dupe key.
    pub fn dupe_extra(&self, sent: &Fields, rcvd: &Fields) -> Option<Vec<String>> {
        match self.id {
            "ARRL-VHF" | "CQ-VHF" => Some(vec![
                grid4(sent.get("grid").map_or("", String::as_str)),
                grid4(rcvd.get("grid").map_or("", String::as_str)),
            ]),
            "QSO-PARTY" => Some(vec![upf(rcvd, "county")]),
            _ => None,
        }
    }

    /// An optional field this station should have sent after all, as its label.
    pub fn need(&self, q: &Q) -> Option<&'static str> {
        match self.id {
            "CQ-WW-RTTY" => {
                (w_ve(q.them.dxcc) && upf(&q.rcvd, "loc").is_empty()).then_some("State / prov")
            }
            "ARRL-160" => (US_AREA_DXCC.contains(&q.them.dxcc.unwrap_or(0.0))
                && upf(&q.rcvd, "section").is_empty())
            .then_some("Section"),
            _ => None,
        }
    }

    /// What is wrong with the exchange under these rules, beyond its shape.
    fn check(&self, q: &Q) -> Vec<String> {
        match self.id {
            "ARRL-10" => [
                ten_mult(q).1,
                (q.fam == Fam::CW && q.freq.unwrap_or(0.0) >= 28_300.0)
                    .then(|| "CW counts only below 28.3 MHz (rule 6.2)".to_string()),
            ]
            .into_iter()
            .flatten()
            .filter(|x| !x.is_empty())
            .collect(),
            "CQ-WW-RTTY" | "NAQP" | "ARRL-RTTY" => wve_wrong(q, &upf(&q.rcvd, "loc")),
            "CQ-160" => {
                let l = upf(&q.rcvd, "loc");
                let d = q.them.dxcc;
                if w_ve(d) || is_mm(&q.call) {
                    wve_wrong(q, &l)
                } else if !l.is_empty() && !zone_text(&l, 40.0) && !is(d, 6.0) && !is(d, 110.0) {
                    vec![format!("a DX station sends its CQ zone (1 to 40), not {l}")]
                } else {
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    /// The points a QSO is worth (`now_ms` stands in for a QSO with no time).
    pub fn points(&self, q: &Q, me: &Station, now_ms: i64) -> i64 {
        let by_fam = |cw, ph, dg| match q.fam {
            Fam::CW => cw,
            Fam::PH => ph,
            Fam::DG => dg,
        };
        let us_area = || US_AREA_DXCC.contains(&q.them.dxcc.unwrap_or(0.0));
        match self.id {
            "ARRL-FD" | "WFD" | "QSO-PARTY" => by_fam(2, 1, 2),
            "ARRL-SS" => 2,
            "ARRL-10" => by_fam(4, 2, 4),
            "ARRL-DX" => {
                if w_ve(q.them.dxcc) {
                    0
                } else {
                    3
                }
            }
            "CQ-WW-RTTY" => {
                if same_country(q, me) {
                    1
                } else if same_cont(q, me) {
                    2
                } else {
                    3
                }
            }
            "CQ-WW" => {
                if same_country(q, me) {
                    0
                } else if !same_cont(q, me) {
                    3
                } else if me.cont.as_deref() == Some("NA") {
                    2
                } else {
                    1
                }
            }
            "CQ-WPX" => {
                let low = if ["160M", "80M", "40M"].contains(&q.band.as_str()) {
                    2
                } else {
                    1
                };
                if q.fam == Fam::DG {
                    if q.band == "160M" {
                        0
                    } else {
                        low * if same_country(q, me) {
                            1
                        } else if same_cont(q, me) {
                            2
                        } else {
                            3
                        }
                    }
                } else if !same_cont(q, me) {
                    3 * low
                } else if !same_country(q, me) {
                    low * if me.cont.as_deref() == Some("NA") {
                        2
                    } else {
                        1
                    }
                } else {
                    1
                }
            }
            "NAQP" => {
                if q.fam == Fam::DG && q.band == "160M" {
                    0
                } else {
                    1
                }
            }
            "ARRL-VHF" => {
                let at = match &q.ts {
                    Some(t) => crate::adif::iso_ms(t),
                    None => Some(now_ms),
                };
                let jan = at.is_some_and(|t| slice16(&crate::log::iso_from_ms(t), 5, 7) == "01");
                match q.band.as_str() {
                    "6M" | "2M" => 1,
                    "1.25M" | "70CM" => 2,
                    "33CM" | "23CM" => {
                        if jan {
                            4
                        } else {
                            3
                        }
                    }
                    _ => {
                        if jan {
                            8
                        } else {
                            4
                        }
                    }
                }
            }
            "CQ-VHF" => {
                if q.band == "2M" {
                    2
                } else {
                    1
                }
            }
            "IARU-HF" => {
                let raw = upf(&q.rcvd, "zone");
                if !raw.is_empty() && !digits(&raw) {
                    return 1;
                }
                let z = if raw.is_empty() {
                    q.them.ituz.unwrap_or(f64::NAN)
                } else {
                    jsutil::number(&raw)
                };
                if z != 0.0 && me.ituz == Some(z) {
                    1
                } else if same_cont(q, me) {
                    3
                } else {
                    5
                }
            }
            "CWT" | "ARRL-RTTY" | "GENERIC" => 1,
            "ARRL-160" => {
                if us_area() {
                    2
                } else {
                    5
                }
            }
            "ARRL-DIGI" => {
                match grid_km(
                    me.grid.as_deref().unwrap_or(""),
                    q.rcvd.get("grid").map_or("", String::as_str),
                ) {
                    None => 0,
                    Some(km) => 1 + ((km / 500.0).ceil() as i64).max(1),
                }
            }
            "CQ-160" => {
                if is_mm(&q.call) {
                    5
                } else if same_country(q, me) {
                    2
                } else if same_cont(q, me) {
                    5
                } else {
                    10
                }
            }
            "STEW-PERRY" => {
                match grid_km(
                    me.grid.as_deref().unwrap_or(""),
                    q.rcvd.get("grid").map_or("", String::as_str),
                ) {
                    None => 0,
                    Some(km) => 1 + (km / 500.0).floor() as i64,
                }
            }
            _ => 0,
        }
    }

    /// The multiplier keys a QSO counts for.
    pub fn mults(&self, q: &Q) -> Vec<String> {
        if !self.has_mults() {
            return vec![];
        }
        let band = &q.band;
        let raw = |k: &str| q.rcvd.get(k).map_or("", String::as_str);
        let d = q.them.dxcc;
        let zones_countries = || {
            let mut out = vec![];
            let z = if raw("zone").is_empty() {
                q.them.cqz.unwrap_or(f64::NAN)
            } else {
                jsutil::number(raw("zone"))
            };
            if zone_of(z, 40.0) {
                out.push(format!("{band}:Z{}", Num(z)));
            }
            if let Some(d) = d {
                out.push(format!("{band}:C{}", Num(d)));
            }
            out
        };
        match self.id {
            "ARRL-SS" => {
                let s = section(raw("section"));
                if is_section(&s) { vec![s] } else { vec![] }
            }
            "ARRL-10" => match ten_mult(q).0.filter(|k| !k.is_empty()) {
                Some(k) => vec![format!("{}:{k}", q.fam.as_str())],
                None => vec![],
            },
            "ARRL-DX" => match d {
                Some(d) if d != 291.0 && d != 1.0 => vec![format!("{band}:{}", Num(d))],
                _ => vec![],
            },
            "CQ-WW-RTTY" => {
                let l = up(raw("loc"));
                let l = if is(d, 1.0) { ve_area(&l) } else { &l };
                let states = is(d, 291.0) && l != "AK" && l != "HI" && us_loc(l);
                let mut out = zones_countries();
                if states || (is(d, 1.0) && RTTY_VE.contains(&l)) {
                    out.push(format!("{band}:S{l}"));
                }
                out
            }
            "CQ-WW" => zones_countries(),
            "CQ-WPX" => vec![format!("P:{}", wpx_prefix(&q.call))],
            "NAQP" => {
                if q.fam == Fam::DG && band == "160M" {
                    return vec![];
                }
                if !(q.them.cont.as_deref() == Some("NA") || is(d, 110.0)) {
                    return vec![];
                }
                let l = up(raw("loc"));
                let home = [291.0, 1.0, 6.0, 110.0].contains(&d.unwrap_or(0.0));
                if home && let Some(x) = wve_loc(&q.them, &l) {
                    return vec![format!("{band}:{}", if x == "LB" { "NL" } else { &x })];
                }
                if is(d, 6.0) {
                    return vec![format!("{band}:AK")];
                }
                if is(d, 110.0) {
                    return vec![format!("{band}:HI")];
                }
                match d {
                    Some(d) if ![291.0, 1.0, 6.0, 110.0].contains(&d) => {
                        vec![format!("{band}:DX{}", Num(d))]
                    }
                    _ => vec![],
                }
            }
            "ARRL-VHF" | "CQ-VHF" => {
                let g = slice16(&up(raw("grid")), 0, 4);
                let b = g.as_bytes();
                let ok = b.len() == 4
                    && (b'A'..=b'R').contains(&b[0])
                    && (b'A'..=b'R').contains(&b[1])
                    && b[2].is_ascii_digit()
                    && b[3].is_ascii_digit();
                if ok {
                    vec![format!("{band}:{g}")]
                } else {
                    vec![]
                }
            }
            "QSO-PARTY" => {
                if raw("county").is_empty() {
                    vec![]
                } else {
                    vec![up(raw("county"))]
                }
            }
            "IARU-HF" => {
                let mut z = up(raw("zone"));
                if z.is_empty() {
                    z = truthy(q.them.ituz).map_or(String::new(), |v| Num(v).to_string());
                }
                if z.is_empty() {
                    vec![]
                } else if digits(&z) {
                    if zone_text(&z, 90.0) {
                        vec![format!("{band}:{}", Num(jsutil::number(&z)))]
                    } else {
                        vec![]
                    }
                } else {
                    vec![format!("{band}:{z}")]
                }
            }
            "CWT" => vec![format!("C:{}", up(&q.call))],
            "ARRL-160" => {
                let x = section(raw("section"));
                if is_mm(&q.call) {
                    vec![]
                } else if US_AREA_DXCC.contains(&d.unwrap_or(0.0)) {
                    if is_section(&x) {
                        vec![format!("S:{x}")]
                    } else {
                        vec![]
                    }
                } else {
                    truthy(d)
                        .map(|d| format!("C:DX{}", Num(d)))
                        .into_iter()
                        .collect()
                }
            }
            "ARRL-RTTY" => {
                if !w_ve(d) {
                    return truthy(d)
                        .map(|d| format!("C:DX{}", Num(d)))
                        .into_iter()
                        .collect();
                }
                match wve_loc(&q.them, &up(raw("loc"))) {
                    Some(x) if x == "AK" => vec!["C:DX6".into()],
                    Some(x) if x == "HI" => vec!["C:DX110".into()],
                    Some(x) => vec![format!("S:{x}")],
                    None => vec![],
                }
            }
            "CQ-160" => {
                if is_mm(&q.call) {
                    return vec![];
                }
                if !w_ve(d) {
                    return truthy(d)
                        .map(|d| format!("C:DX{}", Num(d)))
                        .into_iter()
                        .collect();
                }
                match wve_loc(&q.them, &up(raw("loc"))) {
                    Some(x) if x != "AK" && x != "HI" => vec![format!("S:{x}")],
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }
}

// ── names and modes ───────────────────────────────────────────────────────────────────────────────────────────────

/// Year and month (0 = January) of an ISO time.
fn month0(ms: i64) -> u32 {
    slice16(&crate::log::iso_from_ms(ms), 5, 7)
        .parse::<u32>()
        .unwrap_or(1)
        - 1
}

/// The Cabrillo CONTEST name; `fam` None is Mixed, `month` is that of the session.
fn cabrillo_of(d: &ContestDef, fam: Option<Fam>, month: u32) -> String {
    if d.id == "ARRL-VHF" {
        let m = if month <= 2 {
            "JAN"
        } else if month <= 7 {
            "JUN"
        } else {
            "SEP"
        };
        return format!("ARRL-VHF-{m}");
    }
    let m = match fam {
        Some(Fam::PH) => "SSB",
        Some(Fam::DG) => "RTTY",
        _ => "CW",
    };
    let ssb = if fam == Some(Fam::PH) { "SSB" } else { "CW" };
    match d.id {
        "ARRL-SS" => format!("ARRL-SS-{ssb}"),
        "CQ-160" => format!("CQ-160-{ssb}"),
        "ARRL-DX" => format!("ARRL-DX-{ssb}"),
        "CQ-WW" | "CQ-WPX" => format!(
            "{}-{m}",
            d.cabrillo.strip_suffix("-CW").unwrap_or(d.cabrillo)
        ),
        "NAQP" => format!("NAQP-{m}"),
        _ => d.cabrillo.into(),
    }
}

pub fn cabrillo_name(
    d: &ContestDef,
    fam: Option<Fam>,
    custom: Option<&str>,
    when_ms: i64,
) -> String {
    match custom.filter(|c| !c.is_empty()) {
        Some(c) => c.into(),
        None => cabrillo_of(d, fam, month0(when_ms)),
    }
}

/// Every CONTEST name [`cabrillo_name`] can give a definition.
pub fn auto_names(d: &ContestDef) -> HashSet<String> {
    let mut out = HashSet::from([d.cabrillo.to_string()]);
    for fam in [Some(Fam::CW), Some(Fam::PH), Some(Fam::DG), None] {
        for m in [0, 5, 8] {
            out.insert(cabrillo_of(d, fam, m));
        }
    }
    out
}

/// A Cabrillo CONTEST value.
pub fn cabrillo_name_ok(n: &str) -> bool {
    (1..=32).contains(&n.len())
        && n.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-')
}

static T_CW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\b)CW(?-u:\b)").unwrap());
static T_PH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)(SSB|PHONE)(?-u:\b)").unwrap());
static T_DG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)(RTTY|DIGITAL|DIGI|FT8|FT4)(?-u:\b)").unwrap());

/// The mode a calendar title names, or None when it names none or several.
pub fn fam_for_title(title: &str) -> Option<Fam> {
    let t = title.to_uppercase();
    let hits: Vec<Fam> = [(Fam::CW, &T_CW), (Fam::PH, &T_PH), (Fam::DG, &T_DG)]
        .into_iter()
        .filter(|(_, r)| r.is_match(&t))
        .map(|x| x.0)
        .collect();
    (hits.len() == 1).then(|| hits[0])
}

/// The definition and mode that fit a calendar title.
pub fn match_title(title: &str) -> (&'static str, Option<Fam>) {
    let d = if title.is_empty() {
        None
    } else {
        def_for_title(title)
    };
    let mode = fam_for_title(title).or_else(|| d.filter(|d| d.fams.len() == 1).map(|d| d.fams[0]));
    (d.map_or("GENERIC", |d| d.id), mode)
}

fn modes(f: Fam) -> &'static [&'static str] {
    match f {
        Fam::CW => &["CW"],
        Fam::PH => &["USB", "LSB", "SSB", "FM", "AM"],
        Fam::DG => &["RTTY", "FT8", "FT4", "PSK31", "JS8", "MFSK"],
    }
}

/// The modes that count in a contest.
pub fn modes_of(d: &ContestDef) -> Vec<&'static str> {
    d.fams
        .iter()
        .flat_map(|x| modes(*x))
        .copied()
        .filter(|m| {
            !d.no_modes.contains(m)
                && (!modes(Fam::DG).contains(m) || d.digital.is_none_or(|g| g.contains(m)))
        })
        .collect()
}

/// Why a mode does not count, or None when it does.
pub fn mode_problem(d: &ContestDef, mode: &str, fam: Fam) -> Option<String> {
    let fam_name = |x: &Fam| match x {
        Fam::CW => "CW",
        Fam::PH => "phone",
        Fam::DG => "digital",
    };
    if !d.fams.contains(&fam) {
        let only: Vec<&str> = d.fams.iter().map(fam_name).collect();
        return Some(format!(
            "{mode} does not count in {}: {} only",
            d.name,
            only.join(" and ")
        ));
    }
    if d.no_modes.contains(&mode) {
        return Some(format!("{mode} does not count in {}", d.name));
    }
    if let Some(g) = d.digital
        && fam == Fam::DG
        && !g.contains(&mode)
    {
        return Some(format!(
            "{mode} does not count in {}: {} only",
            d.name,
            g.join(" and ")
        ));
    }
    None
}

fn grid_shape(v: &str) -> bool {
    static R: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-R]{2}[0-9]{2}([A-X]{2})?$").unwrap());
    R.is_match(v)
}

/// What looks wrong in a received exchange.
pub fn exchange_problems(d: &ContestDef, q: &Q) -> Vec<String> {
    static HQ: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9]+$").unwrap());
    static WFD_CLASS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{1,2}[HIOM]$").unwrap());
    static FD_CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{1,3}[A-F]$").unwrap());
    let mut out = vec![];
    for fl in &d.rcvd {
        let v = upf(&q.rcvd, fl.key);
        if v.is_empty() {
            continue;
        }
        let mut bad = |ok: bool, what: &str| {
            if !ok {
                out.push(format!("{v} is not {what}"));
            }
        };
        match fl.kind {
            Kind::Serial => bad(digits(&v), "a serial number"),
            Kind::Section => bad(
                is_section(&section(&v)) || (d.id.ends_with("FD") && (v == "DX" || v == "MX")),
                "an ARRL or RAC section",
            ),
            Kind::Cqzone => bad(zone_text(&v, 40.0), "a CQ zone (1 to 40)"),
            Kind::Ituzone => bad(
                if digits(&v) {
                    zone_text(&v, 90.0)
                } else {
                    HQ.is_match(&v)
                },
                "an ITU zone (1 to 90) or a headquarters station",
            ),
            Kind::Grid => bad(grid_shape(&v), "a grid square"),
            Kind::Prec => bad(
                v.len() == 1 && "QABUMS".contains(v.as_str()),
                "a precedence (Q, A, B, U, M or S)",
            ),
            Kind::Check => bad(
                v.len() == 2 && digits(&v),
                "a check (two digits, the year first licensed)",
            ),
            Kind::Class => {
                let wfd = d.id == "WFD";
                bad(
                    if wfd { &WFD_CLASS } else { &FD_CLASS }.is_match(&v),
                    &format!("a class ({})", if wfd { "1H, 2O" } else { "1D, 3A" }),
                )
            }
            _ => {}
        }
    }
    out.extend(d.check(q));
    out
}

/// ARRL sections for states that are one section each.
pub fn section_of_state(state: &str) -> Option<String> {
    let s = up(state);
    (is_section(&s) && US_STATES.contains(&s.as_str())).then_some(s)
}

/// A rough CQ and ITU zone from the call area.
pub fn zone_hint(call: &str, dxcc: Option<f64>) -> Option<(u32, u32)> {
    let u = up(call);
    let c = u
        .split('/')
        .find(|p| {
            p.bytes().any(|c| c.is_ascii_digit()) && p.bytes().any(|c| c.is_ascii_uppercase())
        })
        .unwrap_or(&u);
    let digit = c.chars().find(char::is_ascii_digit);
    if is(dxcc, 291.0)
        && let Some(d) = digit
    {
        return Some(match d {
            '1'..='4' => (5, 8),
            '5' | '0' => (4, 7),
            '6' | '7' => (3, 6),
            _ => (4, 8),
        });
    }
    if is(dxcc, 1.0) {
        return Some(match slice16(c, 0, 3).as_str() {
            "VE1" | "VA1" | "VE9" | "VY2" | "VO1" => (5, 9),
            "VO2" => (2, 9),
            "VE2" | "VA2" => (2, 4),
            "VE3" | "VA3" => (4, 4),
            "VE4" | "VA4" | "VE5" | "VA5" => (4, 3),
            "VE6" | "VA6" => (4, 2),
            "VE7" | "VA7" => (3, 2),
            "VE8" => (1, 4),
            "VY1" => (1, 2),
            "VY0" => (2, 4),
            _ => return None,
        });
    }
    None
}

// ── the session and its QSOs ──────────────────────────────────────────────────────────────────────────────────────

/// A session, keys in the order the TypeScript object lists them.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: i64,
    pub def: String,
    pub title: String,
    pub cabrillo: String,
    pub station: String,
    pub callsign: String,
    pub sent: Fields,
    pub category: Fields,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// A row of `contest_qsos` as scoring reads it.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: i64,
    pub ts: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub freq: Option<f64>,
    pub sent: Fields,
    pub rcvd: Fields,
    pub qso_id: Option<i64>,
    pub kept: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContestQso {
    pub id: i64,
    pub n: usize,
    pub ts: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub fam: Fam,
    pub freq: Option<f64>,
    pub sent: Fields,
    pub rcvd: Fields,
    pub points: i64,
    pub mults: Vec<String>,
    pub new_mults: Vec<String>,
    pub dupe: bool,
    pub qso_id: Option<i64>,
    pub out: Option<String>,
    pub problems: Vec<String>,
}

pub fn fam_of(mode: &str) -> Fam {
    let m = mode.to_uppercase();
    match m.as_str() {
        "CW" => Fam::CW,
        "SSB" | "USB" | "LSB" | "AM" | "FM" | "PH" | "PHONE" => Fam::PH,
        _ => Fam::DG,
    }
}

/// USA and Canada span several CQ and ITU zones.
fn no_cty_zone(dxcc: f64) -> bool {
    dxcc == 291.0 || dxcc == 1.0
}

/// The zones typed, as (CQ, ITU).
pub type Zones = (Option<String>, Option<String>);

pub fn zone_keys(d: &ContestDef, x: &Fields) -> Zones {
    let of = |k: Kind| {
        d.rcvd
            .iter()
            .chain(&d.sent)
            .find(|f| f.kind == k)
            .and_then(|f| x.get(f.key))
            .cloned()
    };
    // the field is found by its kind alone, but only asked when some field of that kind is filled in
    let filled = |k: Kind| {
        d.rcvd
            .iter()
            .chain(&d.sent)
            .any(|f| f.kind == k && x.get(f.key).is_some_and(|v| !v.is_empty()))
    };
    (
        filled(Kind::Cqzone).then(|| of(Kind::Cqzone)).flatten(),
        filled(Kind::Ituzone).then(|| of(Kind::Ituzone)).flatten(),
    )
}

/// A station as the rules see it.
pub fn station_of(resolve: &Resolve, call: &str, zones: &Zones) -> Station {
    let r = resolve(call);
    let n = |x: &Option<String>| x.as_deref().filter(|v| digits(v)).map(jsutil::number);
    let own = r.as_ref().filter(|r| !no_cty_zone(r.dxcc));
    Station {
        call: call.into(),
        dxcc: r.as_ref().map(|r| r.dxcc),
        cont: r.as_ref().map(|r| r.cont.clone()),
        cqz: n(&zones.0).or_else(|| own.map(|r| r.cqz)),
        ituz: n(&zones.1).or_else(|| own.map(|r| r.ituz)),
        grid: None,
    }
}

fn me_of(resolve: &Resolve, d: &ContestDef, s: &Session) -> Station {
    Station {
        grid: s.sent.get("grid").cloned(),
        ..station_of(resolve, &s.callsign, &zone_keys(d, &s.sent))
    }
}

fn base_key(d: &ContestDef, call: &str, band: &str, fam: Fam) -> String {
    let c = call.to_uppercase();
    match d.dupe {
        "once" => c,
        "band" => format!("{c}|{band}"),
        "mode" => format!("{c}|{}", fam.as_str()),
        _ => format!("{c}|{band}|{}", fam.as_str()),
    }
}

/// Before the exchange is known: a dupe if the known parts of the extra key agree.
fn dupe_of(
    d: &ContestDef,
    call: &str,
    band: &str,
    fam: Fam,
    sent: &Fields,
    worked: &ContestQso,
) -> bool {
    if base_key(d, call, band, fam) != base_key(d, &worked.call, &worked.band, worked.fam) {
        return false;
    }
    let none = Fields::new();
    let (Some(a), Some(b)) = (
        d.dupe_extra(sent, &none),
        d.dupe_extra(&worked.sent, &worked.rcvd),
    ) else {
        return true;
    };
    a.iter()
        .enumerate()
        .all(|(i, x)| x.is_empty() || b.get(i).is_none_or(|y| y.is_empty() || x == y))
}

pub const GONE: &str = "deleted or marked busted in the logbook";

/// `YYYY-MM-DD HH:MM UTC`.
pub fn stamp(iso: &str) -> String {
    format!("{} {} UTC", slice16(iso, 0, 10), slice16(iso, 11, 16))
}

/// Why a time is outside the contest, or None.
fn outside(s: &Session, ts: &str) -> Option<String> {
    let lt = |a: &str, b: &str| a.encode_utf16().lt(b.encode_utf16());
    if let Some(f) = s.from.as_deref().filter(|f| !f.is_empty() && lt(ts, f)) {
        return Some(format!("the contest starts at {}", stamp(f)));
    }
    s.to.as_deref()
        .filter(|t| !t.is_empty() && !lt(ts, t))
        .map(|t| format!("the contest ended at {}", stamp(t)))
}

/// Every QSO of a session (in time order) scored.
pub fn scored(
    resolve: &Resolve,
    d: &ContestDef,
    s: &Session,
    rows: &[Row],
    now_ms: i64,
) -> Vec<ContestQso> {
    let me = me_of(resolve, d, s);
    let mut seen = HashSet::new();
    let mut have: HashSet<String> = HashSet::new();
    let mut them: HashMap<(&str, Zones), Station> = HashMap::new();
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let fam = fam_of(&r.mode);
            let z = zone_keys(d, &r.rcvd);
            let station = them
                .entry((r.call.as_str(), z.clone()))
                .or_insert_with(|| station_of(resolve, &r.call, &z))
                .clone();
            let q = Q {
                call: r.call.clone(),
                band: r.band.clone(),
                fam,
                rcvd: r.rcvd.clone(),
                them: station,
                ts: Some(r.ts.clone()),
                freq: r.freq,
            };
            let out = if !r.kept {
                Some(GONE.to_string())
            } else {
                outside(s, &r.ts)
                    .or_else(|| {
                        let ours = d.bands.contains(&r.band.as_str());
                        (!ours).then(|| format!("{} is not a band of this contest", r.band))
                    })
                    .or_else(|| mode_problem(d, &r.mode, fam))
            };
            let mut k = base_key(d, &q.call, &q.band, fam);
            if let Some(extra) = d.dupe_extra(&r.sent, &q.rcvd) {
                k = format!("{k}|{}", extra.join("|"));
            }
            let dupe = out.is_none() && seen.contains(&k);
            if out.is_none() {
                seen.insert(k);
            }
            let counts = !dupe && out.is_none();
            let mults = if counts { d.mults(&q) } else { vec![] };
            let new_mults: Vec<String> = mults
                .iter()
                .filter(|m| !have.contains(*m))
                .cloned()
                .collect();
            have.extend(mults.iter().cloned());
            let points = if counts {
                let at = Station {
                    grid: r.sent.get("grid").cloned().or_else(|| me.grid.clone()),
                    ..me.clone()
                };
                d.points(&q, &at, now_ms)
            } else {
                0
            };
            let problems = if out.as_deref() == Some(GONE) {
                vec![]
            } else {
                exchange_problems(d, &q)
            };
            ContestQso {
                id: r.id,
                n: i + 1,
                ts: r.ts.clone(),
                call: r.call.clone(),
                band: r.band.clone(),
                mode: r.mode.clone(),
                fam,
                freq: r.freq,
                sent: r.sent.clone(),
                rcvd: q.rcvd,
                points,
                mults,
                new_mults,
                dupe,
                qso_id: r.qso_id,
                problems,
                out,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct Hour {
    pub hour: String,
    pub qsos: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub qsos: usize,
    pub dupes: usize,
    pub points: i64,
    pub mults: usize,
    pub score: i64,
    pub rate10: usize,
    pub rate60: usize,
    pub hourly: Vec<Hour>,
}

/// The score and the rates. A QSO time that does not read counts in neither rate (NaN in JavaScript).
pub fn stats(d: &ContestDef, list: &[ContestQso], now_ms: i64) -> Stats {
    let points: i64 = list.iter().map(|q| q.points).sum();
    let mults = list
        .iter()
        .flat_map(|q| &q.mults)
        .collect::<HashSet<_>>()
        .len();
    let at: Vec<Option<i64>> = list.iter().map(|q| crate::adif::iso_ms(&q.ts)).collect();
    let since = |min: i64| {
        list.iter()
            .zip(&at)
            .filter(|(q, t)| {
                t.is_some_and(|t| now_ms - t <= min * 60_000) && !q.dupe && q.out.is_none()
            })
            .count()
    };
    let hour = now_ms.div_euclid(3_600_000);
    let hourly = (0..12)
        .map(|i| {
            let h = hour - 11 + i;
            Hour {
                hour: slice16(&crate::log::iso_from_ms(h * 3_600_000), 11, 13),
                qsos: list
                    .iter()
                    .zip(&at)
                    .filter(|(q, t)| {
                        t.is_some_and(|t| t.div_euclid(3_600_000) == h) && q.out.is_none()
                    })
                    .count(),
            }
        })
        .collect();
    Stats {
        qsos: list.iter().filter(|q| !q.dupe && q.out.is_none()).count(),
        dupes: list.iter().filter(|q| q.dupe).count(),
        points,
        mults,
        score: if d.has_mults() {
            points * mults as i64
        } else {
            points
        },
        rate10: since(10) * 6,
        rate60: since(60),
        hourly,
    }
}

/// A multiplier key as a short label: "20M:Z5" -> "Z5".
pub fn mult_label(m: &str) -> String {
    m.split_once(':').map_or(m, |x| x.1).to_string()
}

/// The highest serial among the exchanges sent.
pub fn highest_serial<'a>(sent: impl Iterator<Item = &'a Fields>, d: Option<&ContestDef>) -> f64 {
    let mut max = 0f64;
    for q in sent {
        for (k, v) in q {
            let serial = match d {
                Some(d) => d.sent.iter().any(|f| f.key == k && f.kind == Kind::Serial),
                None => k == "nr",
            };
            if serial && digits(v) {
                max = max.max(jsutil::number(v));
            }
        }
    }
    max
}

/// The next serial to send, over the exchanges sent so far and the highest the session ever gave out.
pub fn next_serial<'a>(
    sent: impl ExactSizeIterator<Item = &'a Fields>,
    used: f64,
    d: Option<&ContestDef>,
) -> f64 {
    let n = sent.len();
    highest_serial(sent, d).max(used).max(n as f64) + 1.0
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefJson {
    pub id: &'static str,
    pub name: &'static str,
    pub cabrillo: &'static str,
    pub bands: Vec<&'static str>,
    pub fams: &'static [Fam],
    pub sent: Vec<Field>,
    pub rcvd: Vec<Field>,
    pub dupe: &'static str,
    pub mult_name: Option<&'static str>,
    pub has_mult_list: bool,
    pub note: Option<&'static str>,
    pub modes: Vec<&'static str>,
    pub generic: bool,
}

pub fn def_json(d: &ContestDef) -> DefJson {
    DefJson {
        id: d.id,
        name: d.name,
        cabrillo: d.cabrillo,
        bands: d.bands.clone(),
        fams: d.fams,
        sent: d.sent.clone(),
        rcvd: d.rcvd.clone(),
        dupe: d.dupe,
        mult_name: d.mult_name,
        has_mult_list: d.mult_list.is_some(),
        note: d.note,
        modes: modes_of(d),
        generic: d.id == "GENERIC",
    }
}

#[derive(Debug, Serialize)]
pub struct Worked {
    pub band: String,
    pub mode: String,
    pub ts: String,
    pub dupe: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub call: String,
    pub dupe: Option<ContestQso>,
    pub worked: Vec<Worked>,
    pub new_mults: Vec<String>,
    pub entity: Option<String>,
    pub cont: Option<String>,
    pub prefill: Fields,
    pub hints: Fields,
    pub points: i64,
    pub problems: Vec<String>,
}

/// What [`check`] is asked.
pub struct Asked<'a> {
    pub call: &'a str,
    /// Upper case already.
    pub band: &'a str,
    pub mode: &'a str,
    pub typed: &'a Map<String, Value>,
    pub freq: Option<f64>,
}

/// Before logging: a dupe, new multipliers, what this call sent last time (`history`).
pub fn check(
    resolve: &Resolve,
    d: &ContestDef,
    s: &Session,
    list: &[ContestQso],
    history: Option<&Fields>,
    a: &Asked,
    now_ms: i64,
) -> Check {
    let c = up_line(a.call);
    let fam = fam_of(a.mode);
    let dupe = list
        .iter()
        .find(|q| !q.dupe && q.out.is_none() && dupe_of(d, &c, a.band, fam, &s.sent, q))
        .cloned();
    let me = me_of(resolve, d, s);
    let r = resolve(&c);
    let mut prefill = Fields::new();
    for fl in &d.rcvd {
        if matches!(fl.kind, Kind::Rst | Kind::Serial) {
            continue;
        }
        let zoned = r.as_ref().filter(|r| !no_cty_zone(r.dxcc));
        if let Some(h) = history
            .and_then(|h| h.get(fl.key))
            .filter(|h| !h.is_empty())
        {
            prefill.insert(fl.key.into(), h.clone());
        } else if let (Kind::Cqzone, Some(r)) = (fl.kind, zoned) {
            prefill.insert(fl.key.into(), Num(r.cqz).to_string());
        } else if let (Kind::Ituzone, Some(r)) = (fl.kind, zoned) {
            prefill.insert(fl.key.into(), Num(r.ituz).to_string());
        }
    }
    let mut hints = Fields::new();
    if let Some((cqz, ituz)) = r.as_ref().and_then(|r| zone_hint(&c, Some(r.dxcc))) {
        for fl in &d.rcvd {
            if !prefill.contains_key(fl.key) && matches!(fl.kind, Kind::Cqzone | Kind::Ituzone) {
                let v = if fl.kind == Kind::Cqzone { cqz } else { ituz };
                hints.insert(fl.key.into(), v.to_string());
            }
        }
    }
    let have: HashSet<&String> = list.iter().flat_map(|q| &q.mults).collect();
    let copied = clean_fields(d.rcvd.iter(), Some(a.typed));
    let mut rcvd = prefill.clone();
    rcvd.extend(copied.clone());
    let mut q = Q {
        call: c.clone(),
        band: a.band.into(),
        fam,
        rcvd,
        them: station_of(resolve, &c, &zone_keys(d, &copied)),
        ts: None,
        freq: a.freq,
    };
    let wrong = mode_problem(d, &up_line(a.mode), fam);
    let counts = dupe.is_none() && wrong.is_none();
    let would: Vec<String> = if counts {
        d.mults(&q)
            .iter()
            .filter(|m| !have.contains(m))
            .map(|m| mult_label(m))
            .collect()
    } else {
        vec![]
    };
    let points = if counts { d.points(&q, &me, now_ms) } else { 0 };
    q.rcvd = copied;
    let mut problems: Vec<String> = wrong.into_iter().collect();
    problems.extend(exchange_problems(d, &q));
    Check {
        worked: list
            .iter()
            .filter(|w| w.call == c)
            .map(|w| Worked {
                band: w.band.clone(),
                mode: w.mode.clone(),
                ts: w.ts.clone(),
                dupe: w.dupe,
            })
            .collect(),
        call: c,
        dupe,
        new_mults: would,
        entity: r.as_ref().map(|r| r.entity.clone()),
        cont: r.map(|r| r.cont),
        prefill,
        hints,
        points,
        problems,
    }
}

// ── what a request types ──────────────────────────────────────────────────────────────────────────────────────────

/// `String(v ?? '')`.
pub fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

/// `String(s ?? '').trim().toUpperCase()` of a JSON value.
pub fn upv(v: Option<&Value>) -> String {
    up_line(&text(v))
}

/// The fields of an exchange as typed, upper case, 20 characters at most.
pub fn clean_fields<'a>(
    fields: impl Iterator<Item = &'a Field>,
    o: Option<&Map<String, Value>>,
) -> Fields {
    let mut out = Fields::new();
    for fl in fields {
        let v = slice16(&upv(o.and_then(|o| o.get(fl.key))), 0, 20);
        if !v.is_empty() {
            out.insert(fl.key.into(), v);
        }
    }
    out
}

/// The sent exchange a session holds: the serial and the report are per QSO.
pub fn session_sent(d: &ContestDef, v: Option<&Value>) -> Fields {
    clean_fields(
        d.sent
            .iter()
            .filter(|x| !matches!(x.kind, Kind::Serial | Kind::Rst)),
        v.and_then(Value::as_object),
    )
}

const CATEGORY_KEYS: [&str; 14] = [
    "operator",
    "band",
    "mode",
    "power",
    "assisted",
    "station",
    "transmitter",
    "overlay",
    "location",
    "club",
    "operators",
    "name",
    "email",
    "address",
];

pub fn category(v: Option<&Value>) -> Fields {
    let o = v.and_then(Value::as_object);
    let mut out = Fields::new();
    for k in CATEGORY_KEYS {
        let typed = one_line(&text(o.and_then(|o| o.get(k))));
        let x = slice16(jsutil::trim(&typed), 0, 80);
        if !x.is_empty() {
            out.insert(k.into(), x);
        }
    }
    out
}

/// The mode family a category names, None for Mixed.
pub fn fam_of_category(mode: &str) -> Option<Fam> {
    match up_line(mode).as_str() {
        "CW" => Some(Fam::CW),
        "PH" => Some(Fam::PH),
        "DG" => Some(Fam::DG),
        _ => None,
    }
}

/// The QSOs' mode when they all share one, else the category's.
pub fn session_fam(s: &Session, fams: &[Fam]) -> Option<Fam> {
    let set: HashSet<Fam> = fams.iter().copied().collect();
    if set.len() == 1 {
        return fams.first().copied();
    }
    fam_of_category(s.category.get("mode").map_or("", String::as_str))
}

/// The automatic CONTEST name for a session as it stands (a typed one is kept). `modes` are its QSOs' modes. None when
/// the session's start does not read.
pub fn contest_name(
    s: &Session,
    d: &ContestDef,
    modes: &[String],
    extra: Option<Fam>,
) -> Option<String> {
    if !auto_names(d).contains(&s.cabrillo) {
        return Some(s.cabrillo.clone());
    }
    let mut fams: Vec<Fam> = modes.iter().map(|m| fam_of(m)).collect();
    fams.extend(extra);
    Some(cabrillo_name(
        d,
        session_fam(s, &fams),
        None,
        crate::adif::iso_ms(&s.started_at)?,
    ))
}

/// Why a request is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Bad(String),
    /// Refused once: sent again with `force` it is logged as it is.
    Ask(String),
    /// Only the TypeScript server can answer this exactly (a time only JavaScript's looser reader takes).
    Unsupported,
}

static SIMPLE_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})(?:([ T])([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.[0-9]{1,3})?)?(Z|[+-]([0-9]{2}):([0-9]{2}))?)?$").unwrap()
});

/// `utcTime`: a time from the client (one without a zone is UTC), in milliseconds. Only the plain ISO forms of a real
/// date are read here; None is for everything JavaScript's own reader must decide.
pub fn utc_time(v: &str) -> Option<i64> {
    let t = jsutil::trim(v);
    let c = SIMPLE_DATE.captures(t)?;
    let n = |i: usize| {
        c.get(i)
            .map_or(0, |m| m.as_str().parse::<u32>().unwrap_or(99))
    };
    let year: i32 = c[1].parse().ok()?;
    chrono::NaiveDate::from_ymd_opt(year, n(2), n(3))?;
    if n(5) > 23 || n(6) > 59 || n(7) > 59 || n(9) > 23 || n(10) > 59 {
        return None;
    }
    let full = match (c.get(4), c.get(8)) {
        (None, _) => format!("{t}T00:00:00Z"),
        (Some(sep), zone) => {
            // a zone is only read after a T
            if zone.is_some() && sep.as_str() != "T" {
                return None;
            }
            let mut x = t.replacen(' ', "T", 1);
            if c.get(7).is_none() {
                x.insert_str(16, ":00");
            }
            if zone.is_none() {
                x.push('Z');
            }
            x
        }
    };
    chrono::DateTime::parse_from_rfc3339(&full)
        .ok()
        .map(|d| d.timestamp_millis())
}

const MODE_RE: [&str; 12] = [
    "CW", "SSB", "USB", "LSB", "AM", "FM", "RTTY", "FT8", "FT4", "PSK31", "JS8", "MFSK",
];
const CLOCK_SLACK_MS: i64 = 10 * 60_000;

#[derive(Debug, Clone)]
pub struct Input {
    pub call: String,
    pub band: String,
    pub mode: String,
    pub freq: Option<f64>,
    pub ts: String,
    pub sent: Fields,
    pub rcvd: Fields,
}

/// `qsoInput`: the body `b` of a QSO, checked.
#[allow(clippy::too_many_arguments)]
pub fn qso_input(
    d: &ContestDef,
    s: &Session,
    b: &Map<String, Value>,
    serial: f64,
    resolve: &Resolve,
    keep_mode: Option<&str>,
    now_ms: i64,
    far: &dyn Fn(&str) -> Option<String>,
) -> Result<Input, Refused> {
    let bad = |m: String| Err(Refused::Bad(m));
    let call: String = upv(b.get("call"))
        .chars()
        .filter(|c| !jsutil::trim(&c.to_string()).is_empty())
        .collect();
    if !(3..=20).contains(&call.len())
        || !call
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'/')
        || !call.bytes().any(|c| c.is_ascii_digit())
    {
        return bad("enter a callsign".into());
    }
    let freq = match b.get("freq") {
        None | Some(Value::Null) => None,
        Some(Value::String(x)) if x.is_empty() => None,
        Some(Value::Bool(x)) => Some(f64::from(u8::from(*x))),
        Some(v) => Some(jsutil::number(&js_string(v))),
    };
    if freq.is_some_and(|f| !(f > 100.0 && f < 300_000_000.0)) {
        return bad("freq is in kHz".into());
    }
    let band = match b.get("band").filter(|v| js_truthy(v)) {
        Some(v) => Some(upv(Some(v))),
        None => freq.and_then(|f| {
            crate::qso::band_from_freq(Some(&jsutil::number_to_string(f / 1000.0)))
                .map(String::from)
        }),
    };
    let Some(band) = band.filter(|x| !x.is_empty()) else {
        return bad("send a band or a frequency".into());
    };
    let mode = match b.get("mode").filter(|v| js_truthy(v)) {
        Some(v) => upv(Some(v)),
        None => "CW".into(),
    };
    if !MODE_RE.contains(&mode.as_str()) {
        return bad(if mode == "DIGI" {
            "DIGI is not an ADIF mode; log the mode used (RTTY, FT8, PSK31, JS8, ...)".into()
        } else {
            format!("mode {mode} is not one this log takes")
        });
    }
    let fam = fam_of(&mode);
    if let Some(wrong) = mode_problem(d, &mode, fam)
        && keep_mode != Some(mode.as_str())
    {
        return bad(format!("{wrong}. Log it outside the contest"));
    }
    if !d.bands.contains(&band.as_str()) {
        return bad(format!(
            "{band} is not a {} band ({})",
            d.name,
            d.bands.join(", ")
        ));
    }
    let at = match b.get("ts").filter(|v| js_truthy(v)) {
        Some(v) => utc_time(&js_string(v)).ok_or(Refused::Unsupported)?,
        None => now_ms,
    };
    let ts = crate::log::iso_from_ms(at);
    if at > now_ms + CLOCK_SLACK_MS {
        return bad(format!(
            "{} is in the future: check the date, the time and the PC clock",
            stamp(&ts)
        ));
    }
    let mut sent = s.sent.clone();
    let bs = b.get("sent").and_then(Value::as_object);
    let of = |k: &str| upv(bs.and_then(|o| o.get(k)));
    let report = if fam == Fam::PH { "59" } else { "599" };
    for fl in &d.sent {
        let v = of(fl.key);
        match fl.kind {
            Kind::Rst => {
                sent.insert(fl.key.into(), if v.is_empty() { report.into() } else { v });
            }
            Kind::Serial => {
                sent.insert(
                    fl.key.into(),
                    if v.is_empty() {
                        jsutil::number_to_string(serial)
                    } else {
                        v
                    },
                );
            }
            _ => {
                if !v.is_empty() {
                    sent.insert(fl.key.into(), slice16(&v, 0, 20));
                }
            }
        }
    }
    let mut rcvd = clean_fields(d.rcvd.iter(), b.get("rcvd").and_then(Value::as_object));
    for fl in &d.rcvd {
        if fl.kind == Kind::Rst && !rcvd.contains_key(fl.key) {
            rcvd.insert(fl.key.into(), report.into());
        }
    }
    let r = resolve(&call);
    for fl in &d.rcvd {
        let Some(r) = r.as_ref().filter(|r| !no_cty_zone(r.dxcc)) else {
            continue;
        };
        if rcvd.contains_key(fl.key) {
            continue;
        }
        match fl.kind {
            Kind::Cqzone => {
                rcvd.insert(fl.key.into(), Num(r.cqz).to_string());
            }
            Kind::Ituzone => {
                rcvd.insert(fl.key.into(), Num(r.ituz).to_string());
            }
            _ => {}
        }
    }
    let mut missing: Vec<&str> = d
        .rcvd
        .iter()
        .filter(|f| !f.optional && !rcvd.contains_key(f.key))
        .map(|f| f.label)
        .collect();
    let q = Q {
        call: call.clone(),
        band: band.clone(),
        fam,
        them: station_of(resolve, &call, &zone_keys(d, &rcvd)),
        rcvd,
        ts: None,
        freq,
    };
    missing.extend(d.need(&q));
    if b.get("force") != Some(&Value::Bool(true)) {
        if !missing.is_empty() {
            return Err(Refused::Ask(format!("missing {}", missing.join(", "))));
        }
        let ended = s
            .ended_at
            .as_deref()
            .filter(|e| !e.is_empty() && ts.as_str() > *e)
            .map(|_| "you ended this contest log".to_string());
        let typed = b.get("ts").is_some_and(js_truthy);
        let late = outside(s, &ts)
            .or_else(|| typed.then(|| far(&ts)).flatten())
            .or(ended);
        if let Some(late) = late {
            return Err(Refused::Ask(format!(
                "{late}, so this QSO would not belong to it"
            )));
        }
        let odd = exchange_problems(d, &q);
        if !odd.is_empty() {
            return Err(Refused::Ask(odd.join("; ")));
        }
    }
    Ok(Input {
        call,
        band,
        mode,
        freq,
        ts,
        sent,
        rcvd: q.rcvd,
    })
}

/// ADIF MODE and SUBMODE for a mode as typed.
pub fn adif_mode(mode: &str) -> Vec<(&'static str, String)> {
    let m = mode.to_uppercase();
    let (a, b) = match m.as_str() {
        "USB" | "LSB" => ("SSB", Some(m.clone())),
        "FT4" | "JS8" => ("MFSK", Some(m.clone())),
        "PSK31" => ("PSK", Some("PSK31".to_string())),
        _ => return vec![("MODE", m)],
    };
    let mut out = vec![("MODE", a.to_string())];
    out.extend(b.map(|b| ("SUBMODE", b)));
    out
}

/// The state of a state QSO party, from its Cabrillo name.
fn party_state(s: &Session) -> Option<String> {
    static R: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([A-Z]{2})[- ]?(QSO-?PARTY|QP)$").unwrap());
    let u = up(&s.cabrillo);
    let m = R.captures(&u)?;
    US_STATES.contains(&&m[1]).then(|| m[1].to_string())
}

/// Where the operator was for a QSO.
#[derive(Debug, Clone, Default)]
pub struct Here {
    pub grid: Option<String>,
    pub state: Option<String>,
    pub county: Option<String>,
}

fn exch(fields: &[Field], x: &Fields) -> String {
    fields
        .iter()
        .filter_map(|f| x.get(f.key))
        .filter(|v| !v.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The main-log record for a contest QSO. `grid` is the profile's; `mobile` profiles stamp where they are.
pub fn adif_for(
    d: &ContestDef,
    s: &Session,
    grid: &str,
    mobile: bool,
    here: &Here,
    q: &Input,
) -> Option<IndexMap<String, String>> {
    let iso = crate::log::iso_from_ms(crate::adif::iso_ms(&q.ts)?);
    let mut rec: IndexMap<String, String> = IndexMap::new();
    let mut set = |k: &str, v: String| {
        rec.insert(k.into(), v);
    };
    set("CALL", q.call.clone());
    set("QSO_DATE", slice16(&iso, 0, 10).replace('-', ""));
    set("TIME_ON", slice16(&iso, 11, 19).replace(':', ""));
    set("BAND", q.band.clone());
    for (k, v) in adif_mode(&q.mode) {
        set(k, v);
    }
    set("STATION_CALLSIGN", s.callsign.clone());
    set(
        "MY_GRIDSQUARE",
        here.grid.clone().unwrap_or_else(|| grid.into()),
    );
    set("CONTEST_ID", s.cabrillo.clone());
    let filled = |v: &Option<String>| v.clone().filter(|x| !x.is_empty());
    if mobile && let Some(st) = filled(&here.state) {
        set("MY_STATE", st);
    }
    if mobile && let Some(c) = filled(&here.county) {
        set(
            "MY_CNTY",
            match filled(&here.state) {
                Some(st) => format!("{st},{c}"),
                None => c,
            },
        );
    }
    if let Some(f) = q.freq.filter(|f| *f != 0.0) {
        set("FREQ", jsutil::to_fixed(f / 1000.0, 6));
    }
    for (rx, fields, x) in [(false, &d.sent, &q.sent), (true, &d.rcvd, &q.rcvd)] {
        for fl in fields {
            let Some(v) = x.get(fl.key).filter(|v| !v.is_empty()) else {
                continue;
            };
            let v = v.as_str();
            let mut set = |k: &str, v: String| {
                rec.insert(k.into(), v);
            };
            if fl.kind == Kind::Rst {
                set(if rx { "RST_RCVD" } else { "RST_SENT" }, v.into());
            }
            if fl.kind == Kind::Serial {
                set(if rx { "SRX" } else { "STX" }, v.into());
            }
            if !rx {
                continue;
            }
            let number = || Num(jsutil::number(v)).to_string();
            match fl.kind {
                Kind::Grid => set("GRIDSQUARE", v.into()),
                Kind::Cqzone if digits(v) => set("CQZ", number()),
                Kind::Ituzone if digits(v) => set("ITUZ", number()),
                Kind::Section => set("ARRL_SECT", v.into()),
                Kind::State | Kind::Loc if US_STATES.contains(&v) => set("STATE", v.into()),
                Kind::Name => set("NAME", v.into()),
                Kind::Class => set("CLASS", v.into()),
                Kind::Check => set("CHECK", v.into()),
                Kind::Prec => set("PRECEDENCE", v.into()),
                Kind::County => {
                    // ADIF CNTY for the USA is "ST,County"
                    let st0 = match v.split_once(',') {
                        Some((a, _)) => Some(jsutil::trim(a).to_string()),
                        None => party_state(s),
                    };
                    if let Some(st0) = st0.filter(|x| !x.is_empty()) {
                        let cnty = if v.contains(',') {
                            v.to_string()
                        } else {
                            format!("{st0},{v}")
                        };
                        set("CNTY", cnty);
                        rec.entry("STATE".into()).or_insert(st0);
                    }
                }
                _ => {}
            }
        }
    }
    rec.insert("STX_STRING".into(), exch(&d.sent, &q.sent));
    rec.insert("SRX_STRING".into(), exch(&d.rcvd, &q.rcvd));
    Some(rec)
}

// ── Cabrillo ──────────────────────────────────────────────────────────────────────────────────────────────────────

fn cab_mode(mode: &str) -> &'static str {
    let m = mode.to_uppercase();
    match fam_of(mode) {
        Fam::CW => "CW",
        Fam::PH => {
            if m == "FM" {
                "FM"
            } else {
                "PH"
            }
        }
        Fam::DG => {
            if m == "RTTY" {
                "RY"
            } else {
                "DG"
            }
        }
    }
}

fn cab_band(band: &str) -> Option<&'static str> {
    Some(match band {
        "6M" => "50",
        "4M" => "70",
        "2M" => "144",
        "1.25M" => "222",
        "70CM" => "432",
        "33CM" => "902",
        "23CM" => "1.2G",
        "13CM" => "2.3G",
        "9CM" => "3.4G",
        "6CM" => "5.7G",
        "3CM" => "10G",
        _ => return None,
    })
}

fn cab_hf(band: &str) -> Option<&'static str> {
    Some(match band {
        "160M" => "1800",
        "80M" => "3500",
        "60M" => "5330",
        "40M" => "7000",
        "30M" => "10100",
        "20M" => "14000",
        "17M" => "18068",
        "15M" => "21000",
        "12M" => "24890",
        "10M" => "28000",
        _ => return None,
    })
}

/// The station profile as the Cabrillo header needs it.
pub struct Profile<'a> {
    pub grid: &'a str,
    pub state: Option<&'a str>,
    pub dxcc: Option<f64>,
    /// "MOBILE", "PORTABLE" or "FIXED".
    pub kind: &'static str,
}

fn location(
    resolve: &Resolve,
    d: &ContestDef,
    s: &Session,
    st: Option<&Profile>,
) -> Option<String> {
    let dxcc = resolve(&s.callsign)
        .map(|r| r.dxcc)
        .or_else(|| st.and_then(|x| x.dxcc));
    if dxcc.is_some_and(|d| !no_cty_zone(d)) {
        return Some("DX".into());
    }
    let sent_of = |k: Kind| {
        d.sent
            .iter()
            .find(|x| x.kind == k)
            .and_then(|f| s.sent.get(f.key))
            .filter(|v| !v.is_empty())
            .cloned()
    };
    let state = st.and_then(|x| x.state).map(String::from);
    if d.id == "ARRL-DX" {
        return sent_of(Kind::State).or(state);
    }
    sent_of(Kind::Section)
        .or_else(|| section_of_state(state.as_deref().unwrap_or("")))
        .or_else(|| {
            section_of_state(
                &sent_of(Kind::Loc)
                    .or_else(|| sent_of(Kind::State))
                    .unwrap_or_default(),
            )
        })
}

fn pad_end(s: &str, n: usize) -> String {
    format!("{s}{}", " ".repeat(n.saturating_sub(jsutil::len16(s))))
}

/// Cabrillo 3.0 for the session. `name` is its CONTEST name. None when a QSO time does not read.
pub fn cabrillo(
    resolve: &Resolve,
    d: &ContestDef,
    s: &Session,
    list: &[ContestQso],
    name: &str,
    st: Option<&Profile>,
    now_ms: i64,
) -> Option<String> {
    let score = stats(d, list, now_ms).score;
    let c = &s.category;
    let get = |k: &str| c.get(k).map(String::as_str).filter(|v| !v.is_empty());
    let or = |k: &str, d: &str| get(k).unwrap_or(d).to_uppercase();
    let counted: Vec<&ContestQso> = list.iter().filter(|q| q.out.is_none()).collect();
    let fams: Vec<Fam> = counted.iter().map(|q| q.fam).collect();
    let cat_mode = match session_fam(s, &fams) {
        Some(Fam::CW) => "CW",
        Some(Fam::PH) => "SSB",
        Some(Fam::DG) => {
            if !counted.is_empty() && counted.iter().all(|q| q.mode.to_uppercase() == "RTTY") {
                "RTTY"
            } else {
                "DIGI"
            }
        }
        None => "MIXED",
    };
    let location = get("location")
        .map(String::from)
        .or_else(|| location(resolve, d, s, st))
        .unwrap_or_default()
        .to_uppercase();
    let mut lines = vec![
        "START-OF-LOG: 3.0".to_string(),
        format!("CONTEST: {name}"),
        format!("CALLSIGN: {}", s.callsign),
        format!("CATEGORY-OPERATOR: {}", or("operator", "SINGLE-OP")),
        format!("CATEGORY-BAND: {}", or("band", "ALL")),
        format!("CATEGORY-MODE: {cat_mode}"),
        format!("CATEGORY-POWER: {}", or("power", "LOW")),
        format!("CATEGORY-ASSISTED: {}", or("assisted", "NON-ASSISTED")),
        format!(
            "CATEGORY-STATION: {}",
            or("station", st.map_or("FIXED", |x| x.kind))
        ),
        format!("CATEGORY-TRANSMITTER: {}", or("transmitter", "ONE")),
    ];
    if let Some(v) = get("overlay") {
        lines.push(format!("CATEGORY-OVERLAY: {}", v.to_uppercase()));
    }
    if !location.is_empty() {
        lines.push(format!("LOCATION: {location}"));
    }
    if let Some(st) = st {
        lines.push(format!(
            "GRID-LOCATOR: {}",
            slice16(st.grid, 0, 6).to_uppercase()
        ));
    }
    lines.push(format!("CLAIMED-SCORE: {score}"));
    if let Some(v) = get("club") {
        lines.push(format!("CLUB: {v}"));
    }
    if let Some(v) = get("operators") {
        lines.push(format!("OPERATORS: {}", v.to_uppercase()));
    }
    for (k, head) in [("name", "NAME"), ("email", "EMAIL"), ("address", "ADDRESS")] {
        if let Some(v) = get(k) {
            lines.push(format!("{head}: {v}"));
        }
    }
    lines.push("CREATED-BY: w1giv".into());
    let ex = |fields: &[Field], x: &Fields| {
        fields
            .iter()
            .map(|f| {
                let v = x.get(f.key).map(String::as_str).filter(|v| !v.is_empty());
                pad_end(
                    v.or(f.blank).unwrap_or("-"),
                    if f.kind == Kind::Rst { 3 } else { 4 },
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    for q in list {
        let iso = crate::log::iso_from_ms(crate::adif::iso_ms(&q.ts)?);
        let fq = cab_band(&q.band).map(String::from).unwrap_or_else(|| {
            match q.freq.filter(|f| *f != 0.0) {
                Some(f) => jsutil::number_to_string(jsutil::round(f)),
                None => cab_hf(&q.band).unwrap_or("0").into(),
            }
        });
        if q.out.as_deref() == Some(GONE) {
            continue;
        }
        let line = format!(
            "{}: {}{fq} {} {} {} {} {} {} {}",
            if q.out.is_some() { "X-QSO" } else { "QSO" },
            " ".repeat(5usize.saturating_sub(fq.len())),
            cab_mode(&q.mode),
            slice16(&iso, 0, 10),
            slice16(&iso, 11, 16).replacen(':', "", 1),
            pad_end(&s.callsign, 13),
            ex(&d.sent, &q.sent),
            pad_end(&q.call, 13),
            ex(&d.rcvd, &q.rcvd),
        );
        lines.push(jsutil::trim_end(&line).to_string());
    }
    lines.push("END-OF-LOG:".into());
    Some(
        lines
            .iter()
            .map(|l| one_line(l))
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n",
    )
}

/// `bandMap`: the spots on one band, marked Dupe (worked), Mult (would add one) or New, by frequency. `list` is the
/// session scored; `spots` the current ones, newest first.
pub fn band_map(
    resolve: &Resolve,
    d: &ContestDef,
    s: &Session,
    list: &[ContestQso],
    band: &str,
    spots: &[crate::spots::Spot],
) -> Vec<serde_json::Value> {
    let have: HashSet<&str> = list
        .iter()
        .flat_map(|q| q.mults.iter().map(String::as_str))
        .collect();
    let worked: Vec<&ContestQso> = list.iter().filter(|q| !q.dupe && q.out.is_none()).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<(f64, serde_json::Value)> = vec![];
    for sp in spots {
        if sp.band != band || sp.call == s.callsign || seen.contains(sp.call.as_str()) {
            continue;
        }
        let fam = fam_of(if sp.mode.is_empty() { "CW" } else { &sp.mode });
        // FT8 in a CW and phone contest
        if !sp.mode.is_empty() && mode_problem(d, &sp.mode.to_uppercase(), fam).is_some() {
            continue;
        }
        let them = station_of(resolve, &sp.call, &(None, None));
        let dupe = worked
            .iter()
            .any(|w| dupe_of(d, &sp.call, band, fam, &s.sent, w));
        // what they will send is not known yet
        let mult = !dupe
            && d.mults(&Q {
                call: sp.call.clone(),
                band: band.to_string(),
                fam,
                rcvd: Fields::new(),
                them,
                ts: None,
                freq: None,
            })
            .iter()
            .any(|m| !have.contains(m.as_str()));
        seen.insert(&sp.call);
        let tag = if dupe {
            "Dupe"
        } else if mult {
            "Mult"
        } else {
            "New"
        };
        out.push((
            sp.freq,
            serde_json::json!({ "call": sp.call, "freq": crate::jsutil::Num(sp.freq), "mode": sp.mode, "tag": tag, "time": sp.time }),
        ));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|x| x.1).take(40).collect()
}
