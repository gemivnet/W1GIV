//! Live spots, the parts with no sockets and no log: `src/features/spots.ts` and `spots/needs.ts`, bug for bug.
//! JavaScript's rules where they differ from Rust's: `\b` and `/i` are ASCII, `\s` is JavaScript's whitespace,
//! lengths are UTF-16 units, sorting is `localeCompare`.

use crate::awards::{AwardContact, Hint, Place, US_ENTITIES, state_of, us_state, vucc_goal};
use crate::dxcc::{Cty, Resolved, us_cq_zone};
use crate::geo::{LatLon, path_to};
use crate::jsutil::{self, Num, locale_compare};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

/// "regex prefixes|entity|lat|lon": the same table as the TypeScript's, line for line.
const PREFIXES: &str = r"
[AKNW]H6 [AKNW]H7|Hawaii|20.8|-156.3
[AKNW]L7|Alaska|61.2|-149.9
[KNW]P4|Puerto Rico|18.2|-66.5
[KNW]P2|US Virgin Islands|18.3|-64.9
[AKNW]H2|Guam|13.4|144.8
[KNW][0-9] [KNW][A-Z][0-9] A[A-L][0-9]|United States|39|-98
V[AE][0-9] VO[12] VY[0-2]|Canada|50|-90
XE XF 4[A-C] 6[D-J]|Mexico|23|-102
T[IE]|Costa Rica|10|-84
YN H[67]|Nicaragua|12.9|-85.2
H[QR]|Honduras|15|-86.5
T[GD]|Guatemala|15.5|-90.3
YS HU|El Salvador|13.8|-88.9
H[OP] 3[EF] H[389]|Panama|8.5|-80
C[MO] T4|Cuba|21.5|-79
HI|Dominican Republic|19|-70.5
HH|Haiti|19|-72.4
6Y|Jamaica|18.1|-77.3
C6|Bahamas|24.5|-77.5
VP9|Bermuda|32.3|-64.8
J3|Grenada|12.1|-61.7
J6|Saint Lucia|13.9|-61
J7|Dominica|15.4|-61.4
J8|Saint Vincent|13.2|-61.2
8P|Barbados|13.2|-59.5
9[YZ]|Trinidad and Tobago|10.5|-61.3
PJ2|Curacao|12.2|-69
PJ4|Bonaire|12.2|-68.3
PJ7|Sint Maarten|18|-63.1
P4|Aruba|12.5|-70
FM|Martinique|14.6|-61
FG|Guadeloupe|16.2|-61.6
FS|Saint Martin|18.1|-63.1
V2|Antigua and Barbuda|17.1|-61.8
V4|Saint Kitts and Nevis|17.3|-62.7
VP2E|Anguilla|18.2|-63.1
VP2M|Montserrat|16.7|-62.2
VP2V|British Virgin Islands|18.4|-64.6
ZF|Cayman Islands|19.3|-81.3
V3|Belize|17.2|-88.7
H[JK] 5[JK]|Colombia|4.5|-74
Y[V-Y] 4M|Venezuela|7|-66
H[CD]|Ecuador|-1.5|-78
H[CD]8|Galapagos Islands|-0.7|-90.3
O[A-C] 4T|Peru|-10|-76
CP|Bolivia|-17|-65
C[A-E] X[QR] 3G|Chile|-33|-71
L[O-W] A[YZ] L[2-9]|Argentina|-34|-64
C[VX]|Uruguay|-33|-56
ZP|Paraguay|-23|-58
P[P-Y] Z[V-Z]|Brazil|-15|-48
8R|Guyana|6.8|-58.2
PZ|Suriname|5.8|-55.2
FY|French Guiana|4.9|-52.3
VP8|Falkland Islands|-51.7|-59
G M 2E|England|52|-1.5
G[MS] M[MS] 2[MS]|Scotland|56.5|-4
GW MW 2W|Wales|52.3|-3.6
GI MI 2I|Northern Ireland|54.6|-6.7
GD MD 2D|Isle of Man|54.2|-4.5
GJ MJ 2J|Jersey|49.2|-2.1
GU MU 2U|Guernsey|49.5|-2.6
E[IJ]|Ireland|53|-8
F|France|46.5|2.5
D[A-R]|Germany|51|10
O[N-T]|Belgium|50.8|4.5
P[A-I]|Netherlands|52.2|5.5
LX|Luxembourg|49.8|6.1
HB[1-9]|Switzerland|46.8|8.2
HB0|Liechtenstein|47.1|9.5
OE|Austria|47.5|14
I|Italy|42.5|12.5
I[SM]0|Sardinia|40|9
E[A-H]|Spain|40|-4
E[A-H]6|Balearic Islands|39.6|2.9
E[A-H]8|Canary Islands|28.3|-15.6
E[A-H]9|Ceuta and Melilla|35.9|-5.3
C[QST]|Portugal|39.5|-8
C[QST]3|Madeira|32.7|-16.9
CU|Azores|38.5|-28
S[A-M] [78]S|Sweden|62|15
L[A-N]|Norway|61|9
O[F-I]|Finland|62.5|26
OH0|Aland Islands|60.2|20
O[U-Z] 5[PQ]|Denmark|56|10
OY|Faroe Islands|62|-6.8
OX|Greenland|64|-51
TF|Iceland|65|-18
S[N-R] 3Z HF|Poland|52|19.5
O[KL]|Czech Republic|49.8|15.5
OM|Slovakia|48.7|19.5
H[AG]|Hungary|47|19.5
Y[O-R]|Romania|46|25
LZ|Bulgaria|42.7|25.5
S[V-Z] J4|Greece|39|22
S[V-Z]9 J49|Crete|35.2|24.9
Y[TU]|Serbia|44|20.9
9A|Croatia|45.2|15.5
S5|Slovenia|46|15
E7|Bosnia and Herzegovina|44|17.8
Z3|North Macedonia|41.6|21.7
ZA|Albania|41|20
4O|Montenegro|42.7|19.3
U[A-I] R|European Russia|55.7|37.6
U[A-I][089] R[089] R[A-Z][089]|Asiatic Russia|55|83
U[A-I]2 R[A-Z]2|Kaliningrad|54.7|20.5
U[R-Z] E[M-O]|Ukraine|49|32
E[U-W]|Belarus|53.7|28
ES|Estonia|58.6|25
YL|Latvia|56.9|24.6
LY|Lithuania|55.2|23.9
ER|Moldova|47|28.4
4L|Georgia|42.3|43.4
EK|Armenia|40.2|44.5
4[JK]|Azerbaijan|40.4|47.6
T[A-C] YM|Turkey|39|35
5B C4 H2 P3|Cyprus|35|33
9H|Malta|35.9|14.4
T7|San Marino|43.9|12.4
3A|Monaco|43.7|7.4
C3|Andorra|42.5|1.5
HV|Vatican|41.9|12.5
ZB2|Gibraltar|36.1|-5.4
J[A-S] 7[J-N] 8[J-N]|Japan|36|138
HL D[ST] 6[K-N]|South Korea|36.5|127.8
B[A-L] B[R-T] B[YZ]|China|35|105
B[M-Q] B[U-X]|Taiwan|23.7|121
VR2|Hong Kong|22.3|114.2
XX9|Macao|22.2|113.5
D[U-Z] 4[D-I]|Philippines|12|122
HS E2|Thailand|15|101
9M[24]|West Malaysia|3|102
9M[68]|East Malaysia|3|113
9V|Singapore|1.35|103.8
Y[B-H]|Indonesia|-2|118
XV 3W|Vietnam|16|106
VU A[T-W] 8[T-Y]|India|21|78
A[P-S] 6[P-S]|Pakistan|30|70
4[XZ]|Israel|31.5|35
A4|Oman|21|57
A6|United Arab Emirates|24|54
A7|Qatar|25.3|51.2
A9|Bahrain|26|50.5
HZ 7Z 8Z|Saudi Arabia|24|45
9K|Kuwait|29.3|47.9
E[PQ]|Iran|32|53
U[N-Q]|Kazakhstan|48|68
EX|Kyrgyzstan|41.5|74.5
EY|Tajikistan|38.8|71
EZ|Turkmenistan|39|59.5
UK|Uzbekistan|41.3|64.5
JT|Mongolia|47|104
4S|Sri Lanka|7.9|80.7
S2|Bangladesh|23.7|90.4
9N|Nepal|28|84
OD|Lebanon|33.9|35.8
JY|Jordan|31|36
YK|Syria|35|38
YI|Iraq|33|44
V[KH] AX|Australia|-25|134
Z[LM]|New Zealand|-41|174
FK|New Caledonia|-21.3|165.5
FO|French Polynesia|-17.6|-149.4
P2|Papua New Guinea|-6|147
YJ|Vanuatu|-16|167
3D2|Fiji|-17.8|178
5W|Samoa|-13.8|-172
A3|Tonga|-21.2|-175.2
E5|Cook Islands|-21.2|-159.8
T2|Tuvalu|-8.5|179.2
T3|Kiribati|1.4|173
V7|Marshall Islands|7.1|171.2
H4|Solomon Islands|-9.4|160
Z[R-U]|South Africa|-29|24
5H|Tanzania|-6.4|34.9
5Z|Kenya|0|37.9
5N|Nigeria|9|8.7
9J|Zambia|-13.1|27.8
Z2|Zimbabwe|-19|29.2
A2|Botswana|-22.3|24.7
V5|Namibia|-22.6|17.1
7Q|Malawi|-13.3|34.3
C9|Mozambique|-18.7|35.5
5R|Madagascar|-18.8|46.9
3B8|Mauritius|-20.3|57.6
FR|Reunion|-21.1|55.5
SU|Egypt|26.8|30.8
CN 5[C-G]|Morocco|32|-6
7X|Algeria|28|2.6
3V|Tunisia|34|9
5A|Libya|27|17
ST|Sudan|15.6|32.5
ET|Ethiopia|9|38.7
6W|Senegal|14.7|-17.4
9G|Ghana|7.9|-1
TU|Ivory Coast|7.5|-5.5
TZ|Mali|17.6|-4
5U|Niger|17.6|8.1
TJ|Cameroon|5.7|12.4
TR|Gabon|-0.8|11.6
TN|Republic of the Congo|-0.2|15.8
9Q|DR Congo|-4|21.8
D2|Angola|-11.2|17.9
5X|Uganda|1.4|32.3
9X|Rwanda|-1.9|29.9
J2|Djibouti|11.8|42.6
6O|Somalia|5.2|46.2
D4|Cape Verde|16|-24
S7|Seychelles|-4.7|55.5
ZD8|Ascension Island|-7.9|-14.4
ZD7|Saint Helena|-15.9|-5.7
3X|Guinea|9.9|-9.7
EL|Liberia|6.4|-9.4
9L|Sierra Leone|8.5|-11.8
C5|Gambia|13.4|-15.3
J5|Guinea-Bissau|11.8|-15.2
TY|Benin|9.3|2.3
5V|Togo|8.6|0.8
XT|Burkina Faso|12.2|-1.6
TT|Chad|15.5|18.7
TL|Central African Republic|6.6|20.9
3C|Equatorial Guinea|1.6|10.3
S9|Sao Tome and Principe|0.2|6.6
D6|Comoros|-11.9|43.9
TK|Corsica|42|9
FP|Saint Pierre and Miquelon|46.8|-56.2
FJ|Saint Barthelemy|17.9|-62.8
FH|Mayotte|-12.8|45.2
[AKNW]H8|American Samoa|-14.3|-170.7
[AKNW]H0|Mariana Islands|15.2|145.7
VP5|Turks and Caicos|21.7|-71.8
A5|Bhutan|27.5|90.4
XU|Cambodia|12.6|104.9
XW|Laos|18|102.6
XZ|Myanmar|19.7|96.1
8Q|Maldives|3.2|73.2
YA|Afghanistan|34.5|69.2
9U|Burundi|-3.4|29.9
7P|Lesotho|-29.6|28.2
3DA|Eswatini|-26.5|31.5
";

fn us_area(d: u8) -> Option<(f64, f64)> {
    Some(match d {
        b'0' => (41.0, -98.0),
        b'1' => (43.0, -71.5),
        b'2' => (41.5, -74.5),
        b'3' => (40.5, -77.0),
        b'4' => (34.0, -83.0),
        b'5' => (33.0, -97.0),
        b'6' => (37.0, -120.0),
        b'7' => (42.0, -114.0),
        b'8' => (40.5, -82.5),
        b'9' => (41.5, -88.0),
        _ => return None,
    })
}

fn ve_area(d: u8) -> Option<(f64, f64)> {
    Some(match d {
        b'1' => (45.0, -63.0),
        b'2' => (47.0, -72.0),
        b'3' => (45.0, -79.0),
        b'4' => (50.0, -98.0),
        b'5' => (52.0, -106.0),
        b'6' => (53.0, -114.0),
        b'7' => (50.0, -123.0),
        b'8' => (62.0, -114.0),
        b'9' => (46.5, -66.0),
        b'0' => (64.0, -90.0),
        _ => return None,
    })
}

struct Prefix {
    re: Regex,
    entity: &'static str,
    lat: f64,
    lon: f64,
}

static TABLE: LazyLock<Vec<Prefix>> = LazyLock::new(|| {
    PREFIXES
        .trim()
        .split('\n')
        .flat_map(|line| {
            let mut it = line.split('|');
            let (pre, entity) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            let n = |x: Option<&str>| jsutil::number(x.unwrap_or(""));
            let (lat, lon) = (n(it.next()), n(it.next()));
            pre.split(' ').map(move |p| Prefix {
                re: Regex::new(&format!("^(?:{p})")).expect("a prefix"),
                entity,
                lat,
                lon,
            })
        })
        .collect()
});

/// What `/\s/` takes in JavaScript.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `splitCall`: (the station, the part that says where).
pub fn split_call(raw: &str) -> (String, String) {
    let mut up = raw.to_uppercase();
    // /-\S*$/: the first '-' with no whitespace after it
    let from = up
        .char_indices()
        .rev()
        .find(|(_, c)| is_js_space(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    if let Some(i) = up[from..].find('-') {
        up.truncate(from + i);
    }
    let parts: Vec<&str> = up.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return (String::new(), String::new());
    }
    let callish = |p: &str| {
        p.bytes().any(|c| c.is_ascii_uppercase())
            && p.bytes().any(|c| c.is_ascii_digit())
            && units(p) >= 3
    };
    let mut base: Option<&str> = None;
    for p in parts.iter().copied().filter(|p| callish(p)) {
        if base.is_none_or(|b| units(p) > units(b)) {
            base = Some(p);
        }
    }
    let base = base.unwrap_or(parts[0]);
    let suffix = |p: &str| {
        matches!(
            p,
            "P" | "M" | "MM" | "AM" | "QRP" | "QRPP" | "A" | "R" | "B" | "LH"
        ) || (p.len() == 1 && p.as_bytes()[0].is_ascii_digit())
    };
    let at = parts
        .iter()
        .copied()
        .find(|p| *p != base && units(p) <= 4 && !suffix(p))
        .unwrap_or(base);
    (base.to_string(), at.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub entity: &'static str,
    pub lat: f64,
    pub lon: f64,
}

static REGIONS: LazyLock<Mutex<HashMap<String, Option<Region>>>> = LazyLock::new(Default::default);

/// `callRegion`: entity and a rough position from the prefix.
pub fn call_region(call: &str) -> Option<Region> {
    let (_, at) = split_call(call);
    if at.is_empty() {
        return None;
    }
    let mut cache = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.get(&at) {
        return *hit;
    }
    let mut best: Option<&Prefix> = None;
    let mut len = 0;
    for t in TABLE.iter() {
        if let Some(m) = t.re.find(&at)
            && m.len() > len
        {
            best = Some(t);
            len = m.len();
        }
    }
    let out = best.map(|b| {
        let digit = at.bytes().find(u8::is_ascii_digit);
        let area = digit.and_then(|d| match b.entity {
            "United States" => us_area(d),
            "Canada" => ve_area(d),
            _ => None,
        });
        Region {
            entity: b.entity,
            lat: area.map_or(b.lat, |a| a.0),
            lon: area.map_or(b.lon, |a| a.1),
        }
    });
    if cache.len() > 20_000 {
        cache.clear();
    }
    // (a stranger chooses the text: a very long one is not kept)
    if at.len() <= 64 {
        cache.insert(at, out);
    }
    out
}

/// `entityOf`'s answer: the DXCC resolver's, or the prefix table's (no number).
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub entity: String,
    pub dxcc: Option<f64>,
}

pub type EntityOf<'a> = dyn Fn(&str) -> Option<Entity> + 'a;

pub fn entity_by_prefix(call: &str) -> Option<Entity> {
    call_region(call).map(|r| Entity {
        entity: r.entity.into(),
        dxcc: None,
    })
}

/// `commentGrid`: the last /(?<![A-Z0-9])([A-R]{2}\d{2})(?:[A-X]{2})?(?![0-9])/g that is not RR73.
pub fn comment_grid(comment: &str) -> Option<String> {
    let up = comment.to_uppercase();
    let b = up.as_bytes();
    let at = |i: usize, f: &dyn Fn(u8) -> bool| b.get(i).copied().is_some_and(f);
    let letter = |c: u8| (b'A'..=b'R').contains(&c);
    let digit = |c: u8| c.is_ascii_digit();
    let sub = |c: u8| (b'A'..=b'X').contains(&c);
    let mut last = None;
    let mut i = 0;
    while i < b.len() {
        let free = i == 0 || !(b[i - 1].is_ascii_uppercase() || b[i - 1].is_ascii_digit());
        if free && at(i, &letter) && at(i + 1, &letter) && at(i + 2, &digit) && at(i + 3, &digit) {
            let end = if at(i + 4, &sub) && at(i + 5, &sub) && !at(i + 6, &digit) {
                Some(i + 6)
            } else if !at(i + 4, &digit) {
                Some(i + 4)
            } else {
                None
            };
            if let Some(end) = end {
                let g = &up[i..i + 4];
                if g != "RR73" {
                    last = Some(g.to_string());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    last
}

pub fn is_vhf(band: &str) -> bool {
    matches!(
        band,
        "6M" | "4M" | "2M" | "1.25M" | "70CM" | "33CM" | "23CM"
    )
}

fn ft8(band: &str) -> Option<f64> {
    Some(match band {
        "160M" => 1840.0,
        "80M" => 3573.0,
        "60M" => 5357.0,
        "40M" => 7074.0,
        "30M" => 10136.0,
        "20M" => 14074.0,
        "17M" => 18100.0,
        "15M" => 21074.0,
        "12M" => 24915.0,
        "10M" => 28074.0,
        "6M" => 50313.0,
        "2M" => 144174.0,
        _ => return None,
    })
}

fn ft4(band: &str) -> Option<f64> {
    Some(match band {
        "80M" => 3575.0,
        "40M" => 7047.5,
        "30M" => 10140.0,
        "20M" => 14080.0,
        "17M" => 18104.0,
        "15M" => 21140.0,
        "12M" => 24919.0,
        "10M" => 28180.0,
        "6M" => 50318.0,
        _ => return None,
    })
}

pub const BAND_ORDER: [&str; 19] = [
    "2190M", "630M", "160M", "80M", "60M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M",
    "4M", "2M", "1.25M", "70CM", "33CM", "23CM",
];

fn segment(band: &str) -> Option<(f64, f64)> {
    Some(match band {
        "160M" => (1840.0, 1843.0),
        "80M" => (3600.0, 3600.0),
        "40M" => (7040.0, 7060.0),
        "30M" => (10150.0, 99999.0),
        "20M" => (14070.0, 14150.0),
        "17M" => (18095.0, 18110.0),
        "15M" => (21070.0, 21200.0),
        "12M" => (24915.0, 24930.0),
        "10M" => (28070.0, 28300.0),
        "6M" => (50100.0, 50100.0),
        _ => return None,
    })
}

static MODE_WORDS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        ("WSPR", "WSPR"),
        ("FT8", "FT8"),
        ("FT4", "FT4"),
        ("CW", "CW"),
        ("(?:SSB|USB|LSB)", "SSB"),
        ("RTTY", "RTTY"),
        ("PSK(?:31|63)?", "PSK"),
        ("JT65", "JT65"),
        ("JS8", "JS8"),
        ("Q65", "Q65"),
        ("MSK144", "MSK144"),
        ("SSTV", "SSTV"),
    ]
    .iter()
    .map(|(w, m)| (format!(r"(?-u:\b){w}(?-u:\b)"), *m))
    .chain([
        (r"^FM(?-u:\b)|(?-u:\b)FM$".to_string(), "FM"),
        (r"^AM(?-u:\b)|(?-u:\b)AM$".to_string(), "AM"),
    ])
    .map(|(w, m)| (Regex::new(&w).expect("a mode word"), m))
    .collect()
});

static BEACON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\b)(?:NCDXF|BEACON|WSPR)(?-u:\b)").expect("the beacon words")
});

/// A beacon or a WSPR report: nobody to work.
pub fn is_beacon(call: &str, comment: &str, mode: &str) -> bool {
    call.to_ascii_uppercase().ends_with("/B")
        || mode == "WSPR"
        || BEACON.is_match(&comment.to_ascii_uppercase())
}

/// `isQrt`: /(?<!\b(?:NOT|NO|BEFORE|UNTIL|TILL) )\bQRT\b(?!\s*(?:\?|SOON|IN\b|AT\b|BY\b|SHORTLY))/i
pub fn is_qrt(comment: &str) -> bool {
    // (/i without the u flag folds ASCII letters only; this keeps every position)
    let up = comment.to_ascii_uppercase();
    let b = up.as_bytes();
    let word = |i: usize| {
        b.get(i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
    };
    up.match_indices("QRT").any(|(i, _)| {
        if (i > 0 && word(i - 1)) || word(i + 3) {
            return false;
        }
        let before = &up[..i];
        let told_not = ["NOT ", "NO ", "BEFORE ", "UNTIL ", "TILL "]
            .iter()
            .any(|w| {
                before.ends_with(w) && {
                    let start = before.len() - w.len();
                    start == 0 || !word(start - 1)
                }
            });
        if told_not {
            return false;
        }
        let rest = up[i + 3..].trim_start_matches(is_js_space);
        let whole = |w: &str| {
            rest.strip_prefix(w).is_some_and(|r| {
                !r.bytes()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
        };
        !(rest.starts_with('?')
            || rest.starts_with("SOON")
            || rest.starts_with("SHORTLY")
            || whole("IN")
            || whole("AT")
            || whole("BY"))
    })
}

/// `bandFromFreq(String(khz / 1000))`.
pub(crate) fn band_of_khz(khz: f64) -> Option<&'static str> {
    crate::qso::band_from_freq(Some(&jsutil::number_to_string(khz / 1000.0)))
}

/// `guessMode`: from the comment, else from where it sits in the band; '' when unsure.
pub fn guess_mode(khz: f64, comment: &str) -> String {
    let up = comment.to_uppercase();
    let c = jsutil::trim(&up);
    if let Some((_, m)) = MODE_WORDS.iter().find(|(re, _)| re.is_match(c)) {
        return (*m).into();
    }
    let Some(band) = band_of_khz(khz) else {
        return String::new();
    };
    let within = |f: Option<f64>| f.is_some_and(|f| khz >= f && khz <= f + 3.0);
    if within(ft8(band)) {
        return "FT8".into();
    }
    if within(ft4(band)) {
        return "FT4".into();
    }
    if band == "6M" {
        if (50260.0..=50280.0).contains(&khz) {
            return "MSK144".into();
        }
        if (50323.0..=50326.0).contains(&khz) {
            return "FT8".into();
        }
        if khz >= 52000.0 {
            return "FM".into();
        }
        if khz > 50300.0 {
            return String::new();
        }
    }
    match segment(band) {
        Some((cw, _)) if khz < cw => "CW".into(),
        Some((_, phone)) if khz >= phone && !(band == "10M" && khz >= 29000.0) => "SSB".into(),
        _ => String::new(),
    }
}

// ── one spot ──────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Cluster,
    Rbn,
    Pota,
    /// An alert from the operator's own HamAlert triggers (`crate::hamalert`).
    Hamalert,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Cluster => "cluster",
            Source::Rbn => "rbn",
            Source::Pota => "pota",
            Source::Hamalert => "hamalert",
        }
    }
    /// `MAX_AGE`, in milliseconds.
    pub fn max_age(self) -> i64 {
        match self {
            Source::Rbn => 15 * 60_000,
            Source::Cluster | Source::Pota | Source::Hamalert => 60 * 60_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Spot {
    pub source: Source,
    pub call: String,
    /// kHz.
    pub freq: f64,
    pub band: String,
    pub mode: String,
    pub spotter: String,
    /// `toISOString()` of the (latest) spot.
    pub time: String,
    pub comment: String,
    pub entity: Option<String>,
    /// POTA's `reference`, `name` and `locationDesc`; None is JavaScript's `undefined`.
    pub park: Option<String>,
    pub park_name: Option<String>,
    pub location: Option<String>,
    pub count: f64,
    pub snr: Option<f64>,
    pub wpm: Option<f64>,
    /// The order of the two keys in the object: a merge gives a spot without `snr` one after `wpm`.
    pub snr_after_wpm: bool,
}

/// A JavaScript object being built: the keys in order; None is a key that is `undefined` (left out of the JSON, and
/// keeping its place when it is assigned later).
#[derive(Debug, Clone, Default)]
pub struct Obj(Vec<(&'static str, Option<Value>)>);

impl Obj {
    pub fn set(&mut self, k: &'static str, v: Option<Value>) {
        match self.0.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 = v,
            None => self.0.push((k, v)),
        }
    }
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.0.iter().find(|x| x.0 == k).and_then(|x| x.1.as_ref())
    }
    pub fn value(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .filter_map(|(k, v)| v.clone().map(|v| ((*k).to_string(), v)))
                .collect::<Map<_, _>>(),
        )
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn number_value(n: f64) -> Value {
    serde_json::to_value(Num(n)).unwrap_or(Value::Null)
}

impl Spot {
    pub fn has_park(&self) -> bool {
        self.park.as_deref().is_some_and(|p| !p.is_empty())
    }

    pub fn obj(&self) -> Obj {
        let mut o = Obj::default();
        o.set("source", Some(json!(self.source)));
        o.set("call", Some(json!(self.call)));
        o.set("freq", Some(number_value(self.freq)));
        o.set("band", Some(json!(self.band)));
        o.set("mode", Some(json!(self.mode)));
        o.set("spotter", Some(json!(self.spotter)));
        o.set("time", Some(json!(self.time)));
        o.set("comment", Some(json!(self.comment)));
        o.set("entity", self.entity.as_ref().map(|e| json!(e)));
        if matches!(self.source, Source::Pota | Source::Hamalert) {
            o.set("park", self.park.as_ref().map(|v| json!(v)));
            o.set("parkName", self.park_name.as_ref().map(|v| json!(v)));
            o.set("location", self.location.as_ref().map(|v| json!(v)));
        }
        o.set("count", Some(number_value(self.count)));
        let (snr, wpm) = (self.snr.map(number_value), self.wpm.map(number_value));
        if self.snr_after_wpm {
            o.set("wpm", wpm);
            o.set("snr", snr);
        } else {
            o.set("snr", snr);
            o.set("wpm", wpm);
        }
        o
    }

    /// A spot back from [`Spot::obj`]'s JSON.
    pub fn from_value(v: &Value) -> Option<Spot> {
        let m = v.as_object()?;
        let s = |k: &str| m.get(k).and_then(Value::as_str).map(String::from);
        let n = |k: &str| m.get(k).and_then(Value::as_f64);
        let keys: Vec<&String> = m.keys().collect();
        let pos = |k: &str| keys.iter().position(|x| *x == k);
        Some(Spot {
            source: serde_json::from_value(m.get("source")?.clone()).ok()?,
            call: s("call")?,
            freq: n("freq")?,
            band: s("band")?,
            mode: s("mode")?,
            spotter: s("spotter")?,
            time: s("time")?,
            comment: s("comment")?,
            entity: s("entity"),
            park: s("park"),
            park_name: s("parkName"),
            location: s("location"),
            count: n("count").unwrap_or(0.0),
            snr: n("snr"),
            wpm: n("wpm"),
            snr_after_wpm: matches!((pos("wpm"), pos("snr")), (Some(w), Some(r)) if w < r),
        })
    }
}

// ── parsing ───────────────────────────────────────────────────────────────────────────────────────────────────────

const S: &str = r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";

/// Strangers write these. Head and tail are matched apart, and a line over this long (UTF-16 units) is not read.
const MAX_LINE: usize = 1000;
/// No call is longer, prefix and suffix included (UTF-16 units). Working out a call's country takes time that grows with
/// its square.
pub(crate) const MAX_CALL: usize = 20;
/// A string of POTA's is cut to this (UTF-16 units).
const MAX_TEXT: usize = 500;
static DX_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^[Dd][Xx] [Dd][Ee] ([A-Za-z0-9/#-]+?):?{S}+([0-9]+(?:\.[0-9]+)?){S}+([A-Za-z0-9/]+){S}+"
    ))
    .expect("the DX line's head")
});
static DX_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"([0-9]{{4}})[Zz](?:{S}+[A-Ra-r]{{2}}[0-9]{{2}})?$"
    ))
    .expect("the DX line's tail")
});
/// Somebody's spot or announcement (`(?:To )?\S+ de X`): neither the cluster's answer to us nor part of `reply`.
static SOMEBODYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^(?:[Tt][Oo] )?[^{}+ [Dd][Ee] [A-Za-z0-9]",
        &S[1..]
    ))
    .expect("somebody else's line")
});

pub fn is_somebodys(line: &str) -> bool {
    SOMEBODYS.is_match(line)
}
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("{S}+")).expect("spaces"));
static SNR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(-?[0-9]+) dB").expect("snr"));
static WPM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([0-9]+) WPM").expect("wpm"));

/// `lineTime`: HHMM UTC on the day that puts it closest to now.
pub(crate) fn line_time(hhmm: &str, now_ms: i64) -> String {
    let n = |r: std::ops::Range<usize>| hhmm[r].parse::<i64>().unwrap_or(0);
    let day = now_ms.div_euclid(86_400_000) * 86_400_000;
    let mut t = day + n(0..2) * 3_600_000 + n(2..4) * 60_000;
    if t - now_ms > 30 * 60_000 {
        t -= 86_400_000;
    }
    crate::log::iso_from_ms(t)
}

/// `parseDxLine`: one "DX de" line (cluster or RBN); None for anything else.
pub fn parse_dx_line(
    line: &str,
    source: Source,
    now_ms: i64,
    entity_of: &EntityOf,
) -> Option<Spot> {
    if !line.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("dx ")) || units(line) > MAX_LINE {
        return None;
    }
    let m = DX_HEAD.captures(line)?;
    let g = |i: usize| m.get(i).map_or("", |x| x.as_str());
    let rest = line[m.get(0)?.end()..].trim_end_matches(is_js_space);
    let tail = DX_TAIL.captures(rest)?;
    // (both are ASCII; a time that does not exist is no spot)
    let at = &tail[1];
    let over = |r: std::ops::Range<usize>, max: u32| at[r].parse::<u32>().is_ok_and(|v| v > max);
    if g(1).len() > MAX_CALL || g(3).len() > MAX_CALL || over(0..2, 23) || over(2..4, 59) {
        return None;
    }
    let freq = jsutil::number(g(2));
    let band = band_of_khz(freq)?;
    let spaced = SPACES.replace_all(&rest[..tail.get(0)?.start()], " ");
    let comment = jsutil::trim(&spaced).to_string();
    let (snr, wpm) = if source == Source::Rbn {
        let n = |re: &Regex| re.captures(&comment).map(|c| jsutil::number(&c[1]));
        (n(&SNR), n(&WPM))
    } else {
        (None, None)
    };
    Some(Spot {
        source,
        call: g(3).to_uppercase(),
        freq,
        band: band.into(),
        mode: guess_mode(freq, &comment),
        spotter: g(1).to_uppercase(),
        time: line_time(&tail[1], now_ms),
        entity: entity_of(g(3)).map(|e| e.entity),
        comment,
        park: None,
        park_name: None,
        location: None,
        count: 1.0,
        snr,
        wpm,
        snr_after_wpm: false,
    })
}

static ISO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.([0-9]+))?)?(?:Z|([+-])([0-9]{2}):([0-9]{2}))$")
        .expect("an ISO time")
});

/// `Date.parse` of an ISO time with a zone, the only form api.pota.app sends. V8 reads many more; those are refused
/// here (a poll error).
pub fn js_iso_date(s: &str) -> Option<i64> {
    // a date with the Z the parser appends ("2026-03-01Z") is that day's midnight
    if s.len() == 11 && s.ends_with('Z') {
        return js_iso_date(&format!("{}T00:00Z", &s[..s.floor_char_boundary(10)]));
    }
    let m = ISO.captures(s)?;
    let n = |i: usize| {
        m.get(i)
            .map_or(0, |x| x.as_str().parse::<i64>().unwrap_or(0))
    };
    let (y, mo, d, h, mi, sec) = (n(1), n(2), n(3), n(4), n(5), n(6));
    let ms = m.get(7).map_or(0, |f| {
        let mut t = f.as_str().chars().take(3).collect::<String>();
        while t.len() < 3 {
            t.push('0');
        }
        t.parse().unwrap_or(0)
    });
    let (zh, zm) = (n(9), n(10));
    if !(1..=12).contains(&mo)
        || !(1..=31).contains(&d)
        || h > 24
        || (h == 24 && (mi != 0 || sec != 0 || ms != 0))
        || mi > 59
        || sec > 59
        || zh > 23
        || zm > 59
    {
        return None;
    }
    let first = chrono::NaiveDate::from_ymd_opt(y as i32, mo as u32, 1)?
        .and_hms_opt(0, 0, 0)?
        .and_utc()
        .timestamp_millis();
    let zone = (zh * 60 + zm)
        * 60_000
        * if m.get(8).is_some_and(|x| x.as_str() == "-") {
            -1
        } else {
            1
        };
    Some(first + (d - 1) * 86_400_000 + h * 3_600_000 + mi * 60_000 + sec * 1000 + ms - zone)
}

/// `parsePotaSpots`: a malformed entry costs that entry, never the answer.
pub fn parse_pota(v: &Value, entity_of: &EntityOf) -> Vec<Spot> {
    let Some(list) = v.as_array() else {
        return vec![];
    };
    let mut out = vec![];
    // (a busy day has a few hundred activators on the air at once)
    for p in list.iter().take(2000) {
        let k = |name: &str| p.as_object().and_then(|m| m.get(name));
        // (a value that is no string counts as absent)
        let s = |name: &str| {
            let v = k(name).and_then(Value::as_str).unwrap_or("");
            if units(v) > MAX_TEXT {
                std::borrow::Cow::Owned(jsutil::slice16(v, 0, MAX_TEXT))
            } else {
                std::borrow::Cow::Borrowed(v)
            }
        };
        let some = |name: &str| {
            Some(s(name))
                .filter(|v| !v.is_empty())
                .map(|v| v.into_owned())
        };
        let freq = k("frequency").map_or(f64::NAN, crate::rigs::js_number);
        let (call, at) = (s("activator"), s("spotTime"));
        let Some(band) = band_of_khz(freq) else {
            continue;
        };
        if call.is_empty() || units(&call) > MAX_CALL || at.is_empty() {
            continue;
        }
        let t = if at.ends_with('Z') {
            at.to_string()
        } else {
            format!("{at}Z")
        };
        let Some(time) = js_iso_date(&t) else {
            continue;
        };
        let comment = s("comments").into_owned();
        let mode = match &*s("mode") {
            "" => guess_mode(freq, &comment).to_uppercase(),
            m => m.to_uppercase(),
        };
        let count = k("count")
            .filter(|v| !v.is_null())
            .map_or(1.0, crate::rigs::js_number);
        out.push(Spot {
            source: Source::Pota,
            call: call.to_uppercase(),
            freq,
            band: band.into(),
            mode,
            spotter: jsutil::slice16(&s("spotter"), 0, MAX_CALL).to_uppercase(),
            time: crate::log::iso_from_ms(time),
            comment,
            entity: entity_of(&call).map(|e| e.entity),
            park: some("reference"),
            park_name: some("name"),
            location: some("locationDesc"),
            count: if count.is_nan() || count == 0.0 {
                1.0
            } else {
                count
            },
            snr: None,
            wpm: None,
            snr_after_wpm: false,
        });
    }
    out
}

// ── the buffer ────────────────────────────────────────────────────────────────────────────────────────────────────

/// `SpotBuffer`: source|call|band, a repeat moved to the newest end, at most `max`.
#[derive(Debug, Clone)]
pub struct Buffer {
    /// In the order a JavaScript Map keeps them: oldest first.
    spots: Vec<Spot>,
    max: usize,
}

impl Buffer {
    pub fn new(max: usize) -> Buffer {
        Buffer { spots: vec![], max }
    }

    pub fn add(&mut self, mut s: Spot) {
        if is_qrt(&s.comment) {
            self.spots
                .retain(|o| !(o.call == s.call && o.band == s.band && o.time <= s.time));
            return;
        }
        let old = self
            .spots
            .iter()
            .position(|o| o.source == s.source && o.call == s.call && o.band == s.band);
        if let Some(i) = old {
            let old = self.spots.remove(i);
            let count = old.count + 1.0;
            match s.source {
                Source::Rbn => {
                    let best = old.snr.unwrap_or(-99.0).max(s.snr.unwrap_or(-99.0));
                    s.snr_after_wpm = s.snr.is_none() && s.wpm.is_some();
                    s.count = count;
                    s.snr = Some(best);
                }
                Source::Cluster | Source::Hamalert => s.count = count,
                Source::Pota => {}
            }
            if old.time > s.time {
                s.time = old.time;
            }
        }
        self.spots.push(s);
        while self.spots.len() > self.max {
            self.spots.remove(0);
        }
    }

    pub fn replace(&mut self, source: Source, mut list: Vec<Spot>) {
        self.spots.retain(|s| s.source != source);
        list.sort_by(|a, b| locale_compare(&a.time, &b.time));
        for s in list {
            self.add(s);
        }
    }

    pub fn prune(&mut self, now_ms: i64) {
        self.spots.retain(|s| {
            !crate::adif::iso_ms(&s.time).is_some_and(|t| now_ms - t > s.source.max_age())
        });
    }

    /// Newest first.
    pub fn list(&self) -> Vec<Spot> {
        let mut l = self.spots.clone();
        l.sort_by(|a, b| locale_compare(&b.time, &a.time));
        l
    }

    /// In the map's own order, oldest first.
    pub fn kept(&self) -> &[Spot] {
        &self.spots
    }

    pub fn len(&self) -> usize {
        self.spots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spots.is_empty()
    }
}

// ── the telnet line reader ────────────────────────────────────────────────────────────────────────────────────────

/// What one chunk from the node gives.
#[derive(Debug, Default, PartialEq)]
pub struct Chunk {
    /// The text ends in a login prompt.
    pub prompt: bool,
    /// The complete lines, control bytes taken out.
    pub lines: Vec<String>,
}

/// The `data` handler of `telnetFeed`: latin-1, telnet negotiation taken out of each chunk, lines split off, an
/// unfinished line of more than 4096 characters thrown away.
#[derive(Debug, Default)]
pub struct LineReader {
    partial: String,
}

impl LineReader {
    pub fn feed(&mut self, bytes: &[u8]) -> Chunk {
        let mut text = std::mem::take(&mut self.partial);
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == 0xff && i + 1 < bytes.len() {
                i += if (0xfb..=0xfe).contains(&bytes[i + 1]) && i + 2 < bytes.len() {
                    3
                } else {
                    2
                };
                continue;
            }
            text.push(char::from(bytes[i]));
            i += 1;
        }
        // the last 200 characters only (all of them are latin-1: one unit each)
        let from = text.char_indices().rev().nth(199).map_or(0, |(i, _)| i);
        let end = text[from..].trim_end_matches(is_js_space);
        let end = end
            .strip_suffix(':')
            .map_or(end, |e| e.trim_end_matches(is_js_space))
            .as_bytes();
        let ends =
            |w: &[u8]| end.len() >= w.len() && end[end.len() - w.len()..].eq_ignore_ascii_case(w);
        let prompt = ends(b"call") || ends(b"login");
        let mut parts: Vec<&str> = text.split('\n').collect();
        let rest = parts.pop().unwrap_or("");
        let lines = parts
            .iter()
            .map(|l| {
                l.strip_suffix('\r')
                    .unwrap_or(l)
                    .chars()
                    .filter(|c| !matches!(c, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'))
                    .collect()
            })
            .collect();
        if rest.chars().count() <= 4096 {
            self.partial = rest.to_string();
        }
        Chunk { prompt, lines }
    }
}

static REFUSED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"SORRY|NOT ALLOWED|DENIED|INVALID|ERROR|SELF[^\n\r\u{2028}\u{2029}]?SPOT|CANNOT")
        .expect("refusals")
});

/// A line that says the cluster did not take our spot.
pub fn is_refusal(line: &str) -> bool {
    REFUSED.is_match(&line.to_ascii_uppercase())
}

/// `selfSpotLine`.
pub fn self_spot_line(freq_hz: f64, call: &str, mode: &str, grid: &str) -> String {
    let khz = jsutil::to_fixed(jsutil::round(freq_hz / 100.0) / 10.0, 1);
    let b = grid.as_bytes();
    let ok = b.len() >= 4
        && b[..2]
            .iter()
            .all(|c| matches!(c.to_ascii_uppercase(), b'A'..=b'R'))
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit();
    let g = if ok {
        format!("{}{}", grid[..2].to_uppercase(), &grid[2..4])
    } else {
        String::new()
    };
    let words: Vec<String> = [mode.to_uppercase(), "CQ".into(), g]
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect();
    jsutil::slice16(
        &format!("DX {khz} {} {}", call.to_uppercase(), words.join(" ")),
        0,
        80,
    )
}

// ── needed ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// What a station on the air would add to an award.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Need {
    pub award: &'static str,
    pub key: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band: Option<String>,
    pub status: &'static str,
}

fn rank(n: &Need) -> u32 {
    let base = match n.award {
        "DXCC" => 0,
        "WAS" => 1,
        "WAZ" => 2,
        _ => 3,
    };
    (if n.award == "DXCC" && n.band.is_some() {
        20
    } else {
        0
    }) + (if n.status == "new" { 0 } else { 10 })
        + base
}

pub struct Facts<'a> {
    pub dxcc: Option<f64>,
    pub entity: Option<&'a str>,
    pub state: Option<&'a str>,
    pub zone: Option<f64>,
    pub grid: Option<&'a str>,
    pub band: &'a str,
}

struct Have {
    confirmed: bool,
    bands: HashSet<String>,
    conf: HashSet<String>,
}

/// `AwardNeeds`, read from the answer `awards()` gives.
#[derive(Default)]
pub struct AwardNeeds {
    ent: HashMap<String, Have>,
    states: HashMap<String, bool>,
    zones: HashMap<u64, bool>,
    grids: HashMap<String, bool>,
}

impl AwardNeeds {
    pub fn new(a: &Value) -> AwardNeeds {
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        let yes = |v: &Value| v.as_bool().unwrap_or(false);
        let up = |v: &Value| list(v).iter().map(|x| text(x).to_uppercase()).collect();
        let mut n = AwardNeeds::default();
        for e in list(&a["dxcc"]["entities"]) {
            n.ent.insert(
                text(&e["dxcc"]),
                Have {
                    confirmed: yes(&e["confirmed"]),
                    bands: up(&e["bands"]),
                    conf: up(&e["confirmedBands"]),
                },
            );
        }
        for s in list(&a["was"]["states"]) {
            n.states.insert(text(&s["state"]), yes(&s["confirmed"]));
        }
        for z in list(&a["waz"]["zones"]) {
            n.zones.insert(
                z["zone"].as_f64().unwrap_or(f64::NAN).to_bits(),
                yes(&z["confirmed"]),
            );
        }
        if let Some(v) = a["vucc"].as_object() {
            for (band, v) in v {
                for g in list(&v["grids"]) {
                    n.grids
                        .insert(format!("{band}|{}", text(&g["grid"])), yes(&g["confirmed"]));
                }
            }
        }
        n
    }

    /// The awards a contact with this station would move, strongest first.
    pub fn of(&self, x: &Facts) -> Vec<Need> {
        let mut out = vec![];
        let add = |out: &mut Vec<Need>,
                   award,
                   key: &str,
                   name: &str,
                   band: Option<&str>,
                   had: Option<bool>| {
            if had != Some(true) {
                out.push(Need {
                    award,
                    key: key.into(),
                    name: name.into(),
                    band: band.map(String::from),
                    status: if had.is_none() { "new" } else { "unconfirmed" },
                });
            }
        };
        let band = x.band.to_uppercase();
        let arrl = band != "60M";
        let dxcc = x.dxcc.filter(|d| *d != 0.0 && !d.is_nan());
        if let Some(d) = dxcc
            && arrl
        {
            let key = jsutil::number_to_string(d);
            let name = x.entity.map_or_else(|| format!("DXCC {key}"), String::from);
            let e = self.ent.get(&key);
            add(&mut out, "DXCC", &key, &name, None, e.map(|e| e.confirmed));
            if let Some(e) = e
                && !band.is_empty()
            {
                if !e.bands.contains(&band) {
                    add(&mut out, "DXCC", &key, &name, Some(&band), None);
                } else if e.confirmed && !e.conf.contains(&band) {
                    add(&mut out, "DXCC", &key, &name, Some(&band), Some(false));
                }
            }
        }
        if let Some(state) = us_state(x.state)
            && arrl
            && dxcc.is_none_or(|d| US_ENTITIES.contains(&jsutil::number_to_string(d).as_str()))
        {
            add(
                &mut out,
                "WAS",
                &state,
                &state,
                None,
                self.states.get(&state).copied(),
            );
        }
        if let Some(z) = x.zone.filter(|z| *z != 0.0 && !z.is_nan()) {
            let key = jsutil::number_to_string(z);
            let had = self.zones.get(&z.to_bits()).copied();
            add(&mut out, "WAZ", &key, &format!("zone {key}"), None, had);
        }
        if let Some(g) = x.grid.filter(|g| !g.is_empty())
            && vucc_goal(&band).is_some()
        {
            let had = self.grids.get(&format!("{band}|{g}")).copied();
            add(&mut out, "VUCC", g, g, Some(&band), had);
        }
        out.sort_by_key(rank);
        out
    }
}

/// What the answers are marked with: `Worked`, built from the contacts that count for the live station.
#[derive(Default)]
pub struct Worked {
    calls: HashSet<String>,
    entities: HashSet<String>,
    grids: HashSet<String>,
    entity_band: HashSet<String>,
    call_band: HashSet<String>,
    call_band_mode: HashSet<String>,
    /// CALL|BAND (the call as logged, suffix and all) to the mode group and grid of each contact.
    qth: HashMap<String, Vec<(String, Option<String>)>>,
}

/// What `needed` and `awards` ask of the log besides.
pub struct Look<'a> {
    pub cty: &'a Cty,
    pub places: &'a HashMap<String, Place>,
    pub needs: &'a AwardNeeds,
}

fn entity_of(cty: &Cty, call: &str) -> Option<Resolved> {
    cty.resolve(call)
}

impl Worked {
    pub fn new(contacts: &[AwardContact], cty: &Cty) -> Worked {
        let mut w = Worked::default();
        for c in contacts {
            let band = c.band.to_uppercase();
            let base = split_call(&c.call).0;
            w.qth
                .entry(format!("{}|{band}", c.call.to_uppercase()))
                .or_default()
                .push((c.mode_group.clone(), c.grid.clone()));
            w.call_band.insert(format!("{base}|{band}"));
            w.call_band_mode
                .insert(format!("{base}|{band}|{}", c.mode_group));
            w.calls.insert(base);
            // what the sponsors do not count leaves the entity and the grid still needed
            if c.use_dxcc {
                let number = c
                    .dxcc
                    .as_deref()
                    .filter(|d| !d.is_empty())
                    .map(|d| format!("#{d}"));
                let name = entity_of(cty, &c.call)
                    .map(|e| e.entity)
                    .filter(|e| !e.is_empty());
                for k in [number, name].into_iter().flatten() {
                    w.entity_band.insert(format!("{k}|{band}"));
                    w.entities.insert(k);
                }
            }
            if c.use_vucc
                && is_vhf(&band)
                && let Some(g) = c.grid.as_deref().filter(|g| !g.is_empty())
            {
                w.grids.insert(format!("{band}|{g}"));
            }
        }
        w
    }

    /// Needed for an award: a new entity, a new band for that entity, or a new grid on VHF.
    pub fn needed(&self, s: &Marked, look: &Look) -> Option<&'static str> {
        if is_beacon(&s.spot.call, &s.spot.comment, &s.spot.mode) {
            return None;
        }
        let mut e = entity_of(look.cty, &s.spot.call).map(|r| (r.entity, r.dxcc));
        // a KL7 call in a Tennessee park is in the USA
        let location = s.location.as_deref().filter(|l| !l.is_empty());
        if let (Some(l), Some((_, d))) = (location, &e)
            && *d != 0.0
        {
            let at = state_of(
                Some(look.cty),
                look.places,
                &s.spot.call,
                &Hint {
                    dxcc: None,
                    location: Some(l),
                    grid: None,
                },
            )
            .dxcc;
            if let Some(at) = at.filter(|at| *at != *d) {
                e = Some((String::new(), at));
            }
        }
        let k = e.filter(|_| s.spot.band != "60M").and_then(|(name, d)| {
            if d != 0.0 {
                Some(format!("#{}", jsutil::number_to_string(d)))
            } else {
                Some(name).filter(|n| !n.is_empty())
            }
        });
        if k.as_ref().is_some_and(|k| !self.entities.contains(k)) {
            return Some("entity");
        }
        let g = is_vhf(&s.spot.band)
            .then(|| comment_grid(&s.spot.comment))
            .flatten();
        if g.is_some_and(|g| !self.grids.contains(&format!("{}|{g}", s.spot.band))) {
            return Some("grid");
        }
        k.filter(|k| !self.entity_band.contains(&format!("{k}|{}", s.spot.band)))
            .map(|_| "band")
    }

    /// What the spot would add to each award: (state, stateFrom, awards, entityKnown).
    pub fn awards(&self, s: &Marked, look: &Look) -> Awarded {
        let spot = &s.spot;
        if is_beacon(&spot.call, &spot.comment, &spot.mode) {
            return Awarded::Beacon;
        }
        let r = entity_of(look.cty, &spot.call);
        let grid = is_vhf(&spot.band)
            .then(|| comment_grid(&spot.comment))
            .flatten();
        let w = state_of(
            Some(look.cty),
            look.places,
            &spot.call,
            &Hint {
                dxcc: None,
                location: s.location.as_deref(),
                grid: grid.as_deref(),
            },
        );
        let us = w
            .dxcc
            .is_some_and(|d| US_ENTITIES.contains(&jsutil::number_to_string(d).as_str()));
        let entity = match (&r, w.dxcc) {
            (None, _) => None,
            (Some(r), Some(d)) if r.dxcc == d => Some(r.entity.clone()),
            (Some(_), d) => d.and_then(|d| {
                look.cty
                    .entity_names()
                    .into_iter()
                    .find(|e| e.0 == d)
                    .map(|e| e.1)
            }),
        };
        let zone = if us {
            w.state.as_deref().and_then(us_cq_zone).map(f64::from)
        } else {
            r.as_ref().map(|r| r.cqz)
        };
        let needs = look.needs.of(&Facts {
            dxcc: w.dxcc,
            entity: entity.as_deref(),
            state: w.state.as_deref(),
            zone,
            grid: grid.as_deref(),
            band: &spot.band,
        });
        Awarded::Known {
            state: w.state.clone(),
            from: w.from.filter(|f| *f != "entity"),
            needs,
            entity_known: r.is_some() && spot.band != "60M",
        }
    }

    /// Worked from where they are now: the same call, suffix and all, on this band, and its logged grid the one they
    /// send now. Either grid unknown counts as the same place. `group`: only contacts of this mode group.
    pub fn worked_from(
        &self,
        call: &str,
        band: &str,
        grid: Option<&str>,
        group: Option<&str>,
    ) -> bool {
        let g = grid
            .filter(|g| {
                let b = g.as_bytes();
                b.len() >= 4
                    && b[..2]
                        .iter()
                        .all(|c| (b'A'..=b'R').contains(&c.to_ascii_uppercase()))
                    && b[2..4].iter().all(u8::is_ascii_digit)
            })
            .map(|g| g[..4].to_uppercase());
        let key = format!(
            "{}|{}",
            call.to_uppercase().replace(['<', '>'], ""),
            band.to_uppercase()
        );
        self.qth.get(&key).is_some_and(|l| {
            l.iter().any(|(m, q)| {
                group.is_none_or(|x| x == m)
                    && g.as_ref()
                        .is_none_or(|g| q.as_ref().filter(|q| !q.is_empty()).is_none_or(|q| q == g))
            })
        })
    }

    /// `neededCall`, per call (a WSJT-X decode): a new entity or VHF grid, then a new call, call on a band, or call
    /// on a mode. `band` in capitals; `comment` is where the grid is read from.
    pub fn needed_call(
        &self,
        call: &str,
        band: &str,
        mode: &str,
        comment: &str,
        cty: &Cty,
    ) -> Option<&'static str> {
        let base = split_call(call).0;
        if band != "60M"
            && let Some(e) = entity_of(cty, call)
        {
            let k = if e.dxcc != 0.0 {
                format!("#{}", jsutil::number_to_string(e.dxcc))
            } else {
                e.entity
            };
            if !self.entities.contains(&k) {
                return Some("entity");
            }
        }
        if is_vhf(band)
            && comment_grid(comment).is_some_and(|g| !self.grids.contains(&format!("{band}|{g}")))
        {
            return Some("grid");
        }
        if !self.calls.contains(&base) {
            return Some("call");
        }
        if !self.call_band.contains(&format!("{base}|{band}")) {
            return Some("band");
        }
        let group = crate::qso::mode_group(Some(mode), None);
        (!mode.is_empty()
            && !self
                .call_band_mode
                .contains(&format!("{base}|{band}|{}", group.as_str())))
        .then_some("mode")
    }

    /// A call never worked (any band). Beacons and WSPR never count.
    pub fn new_call(&self, s: &Spot) -> bool {
        !is_beacon(&s.call, &s.comment, &s.mode) && !self.calls.contains(&split_call(&s.call).0)
    }
}

pub enum Awarded {
    Beacon,
    Known {
        state: Option<String>,
        from: Option<&'static str>,
        needs: Vec<Need>,
        entity_known: bool,
    },
}

/// A spot with what a merge may have given it from another source.
pub struct Marked {
    pub spot: Spot,
    /// The park's location as it is now.
    pub location: Option<String>,
}

/// One row of `/api/spots`.
pub struct Row {
    pub marked: Marked,
    obj: Obj,
    pub needed: Option<&'static str>,
    pub new_call: bool,
    sources: Vec<Source>,
    pub needs: Vec<Need>,
    pub state: Option<String>,
}

impl Row {
    fn put_needed(&mut self, n: Option<&'static str>) {
        self.needed = n;
        self.obj.set("needed", Some(json!(n)));
    }

    fn put_awards(&mut self, a: Awarded) {
        match a {
            Awarded::Beacon => {
                self.needs = vec![];
                self.obj.set("awards", Some(json!([])));
                self.obj.set("entityKnown", Some(json!(false)));
            }
            Awarded::Known {
                state,
                from,
                needs,
                entity_known,
            } => {
                self.obj.set("state", state.as_ref().map(|s| json!(s)));
                self.obj.set("stateFrom", from.map(|f| json!(f)));
                self.obj.set("awards", Some(json!(needs)));
                self.obj.set("entityKnown", Some(json!(entity_known)));
                self.state = state;
                self.needs = needs;
            }
        }
    }

    pub fn value(&self) -> Value {
        let mut o = self.obj.clone();
        o.set("sources", Some(json!(self.sources)));
        o.value()
    }

    pub fn spot(&self) -> &Spot {
        &self.marked.spot
    }
}

/// `URLSearchParams.get`.
fn get<'a>(q: &'a [(String, String)], k: &str) -> Option<&'a str> {
    q.iter().find(|x| x.0 == k).map(|x| x.1.as_str())
}

/// `filtered`: the spots that pass, newest first, one row per station and band.
pub fn filtered(
    list: &[Spot],
    w: &Worked,
    look: &Look,
    q: &[(String, String)],
    use_band: bool,
) -> Vec<Row> {
    let set = |k: &str| -> Option<HashSet<String>> {
        get(q, k).filter(|v| !v.is_empty()).map(|v| {
            v.to_uppercase()
                .split(',')
                .map(|x| jsutil::trim(x).to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
    };
    let bands = if use_band { set("band") } else { None };
    let (modes, sources, award) = (set("mode"), set("source"), set("award"));
    let status = get(q, "status").filter(|s| ["new", "unconfirmed"].contains(s));
    let only_needed = get(q, "needed") == Some("true");
    let calls = get(q, "newcalls") == Some("true");
    let mut out: Vec<Row> = vec![];
    let mut seen: HashMap<String, usize> = HashMap::new();
    for s in list {
        if bands.as_ref().is_some_and(|b| !b.contains(&s.band))
            || modes.as_ref().is_some_and(|m| !m.contains(&s.mode))
            || sources
                .as_ref()
                .is_some_and(|x| !x.contains(&s.source.as_str().to_uppercase()))
        {
            continue;
        }
        let key = format!("{}|{}", split_call(&s.call).0, s.band);
        if let Some(&i) = seen.get(&key) {
            let kept = &mut out[i];
            if !kept.sources.contains(&s.source) {
                kept.sources.push(s.source);
            }
            if !truthy(kept.obj.get("park")) && s.has_park() {
                kept.obj.set("park", s.park.as_ref().map(|v| json!(v)));
                kept.obj
                    .set("parkName", s.park_name.as_ref().map(|v| json!(v)));
                kept.obj
                    .set("location", s.location.as_ref().map(|v| json!(v)));
                kept.marked.location = s.location.clone();
                // the park also says the state, and with it the entity
                let n = w.needed(&kept.marked, look);
                kept.put_needed(n);
                let a = w.awards(&kept.marked, look);
                kept.put_awards(a);
            }
            continue;
        }
        let marked = Marked {
            location: s.location.clone(),
            spot: s.clone(),
        };
        let (needed, new_call) = (w.needed(&marked, look), w.new_call(s));
        let mut row = Row {
            obj: s.obj(),
            needed,
            new_call,
            sources: vec![s.source],
            needs: vec![],
            state: None,
            marked,
        };
        row.put_needed(needed);
        row.obj.set("newCall", Some(json!(new_call)));
        // the place of "sources" in the object, ahead of the awards
        row.obj.set("sources", None);
        let a = w.awards(&row.marked, look);
        row.put_awards(a);
        seen.insert(key, out.len());
        out.push(row);
    }
    // filtered after the sources are folded together: a park spot can tell the state of a cluster one
    out.retain(|o| {
        let a = &o.needs;
        if only_needed
            && o.needed.is_none()
            && !(calls && o.new_call)
            && !a.iter().any(|n| n.status == "new")
        {
            return false;
        }
        if let Some(award) = &award
            && !a
                .iter()
                .any(|n| award.contains(n.award) && status.is_none_or(|s| n.status == s))
        {
            return false;
        }
        if let Some(s) = status
            && award.is_none()
            && !a.iter().any(|n| n.status == s)
        {
            return false;
        }
        true
    });
    out
}

pub fn query_spots(list: &[Spot], w: &Worked, look: &Look, q: &[(String, String)]) -> Vec<Value> {
    let asked = get(q, "limit").map_or(0.0, jsutil::number);
    let asked = if asked == 0.0 || asked.is_nan() {
        200.0
    } else {
        asked
    };
    let limit = asked.clamp(1.0, 500.0) as usize;
    filtered(list, w, look, q, true)
        .iter()
        .take(limit)
        .map(Row::value)
        .collect()
}

/// Rows per band for the same filters, without the band one.
pub fn band_counts(list: &[Spot], w: &Worked, look: &Look, q: &[(String, String)]) -> Value {
    let mut counts = Map::new();
    for r in filtered(list, w, look, q, false) {
        let n = counts
            .get(&r.spot().band)
            .and_then(Value::as_u64)
            .unwrap_or(0);
        counts.insert(r.spot().band.clone(), json!(n + 1));
    }
    Value::Object(counts)
}

/// `spotsFilling`: the spots that would fill one entity, state, CQ zone or grid; at most `limit`.
pub fn spots_filling(
    list: &[Spot],
    w: &Worked,
    look: &Look,
    kind: &str,
    key: &str,
    band: Option<&str>,
) -> Vec<Value> {
    let k = key.to_uppercase();
    let b = band.map(str::to_uppercase).filter(|b| !b.is_empty());
    filtered(list, w, look, &[], false)
        .iter()
        .filter(|r| {
            let s = r.spot();
            if b.as_ref().is_some_and(|b| s.band != *b)
                || (s.band == "60M" && kind != "zone")
                || is_beacon(&s.call, &s.comment, &s.mode)
            {
                return false;
            }
            if kind == "state" {
                return r.state.as_deref() == Some(k.as_str());
            }
            if kind == "grid" {
                return vucc_goal(&s.band).is_some()
                    && comment_grid(&s.comment).as_deref() == Some(&k);
            }
            let at = (kind == "dxcc")
                .then(|| {
                    state_of(
                        Some(look.cty),
                        look.places,
                        &s.call,
                        &Hint {
                            dxcc: None,
                            location: r.marked.location.as_deref(),
                            grid: None,
                        },
                    )
                    .dxcc
                })
                .flatten();
            let Some(res) = entity_of(look.cty, &s.call) else {
                return false;
            };
            if kind == "dxcc" {
                return jsutil::number_to_string(at.unwrap_or(res.dxcc)) == k;
            }
            let zone = if US_ENTITIES.contains(&jsutil::number_to_string(res.dxcc).as_str()) {
                r.state.as_deref().map_or(String::new(), |s| {
                    us_cq_zone(s).map_or("undefined".into(), |z| z.to_string())
                })
            } else {
                jsutil::number_to_string(res.cqz)
            };
            zone == k
        })
        .map(Row::value)
        .take(40)
        .collect()
}

// ── who hears us ──────────────────────────────────────────────────────────────────────────────────────────────────

/// `rbnFilter`: keep a skimmer within 2000 km ("near") or anything with our own call ("me").
pub fn rbn_filter(spot: &Spot, home: Option<LatLon>, my_base: &str) -> Option<&'static str> {
    if split_call(&spot.call).0 == my_base {
        return Some("me");
    }
    let sk = call_region(&spot.spotter)?;
    let at = LatLon {
        lat: sk.lat,
        lon: sk.lon,
    };
    (path_to(home?, at).km <= 2000.0).then_some("near")
}

/// The bands of `/api/spots/heard`, from the RBN spots of our own call of the last 30 minutes.
pub fn heard(spots: &[Spot], home: Option<LatLon>, now_ms: i64) -> Value {
    let cut = now_ms - 30 * 60_000;
    struct Band<'a> {
        band: &'a str,
        reporters: HashSet<&'a str>,
        far: Option<f64>,
        best: Option<f64>,
    }
    let mut by: Vec<Band> = vec![];
    for s in spots {
        if crate::adif::iso_ms(&s.time).is_some_and(|t| t < cut) {
            continue;
        }
        let i = by.iter().position(|b| b.band == s.band).unwrap_or_else(|| {
            by.push(Band {
                band: &s.band,
                reporters: HashSet::new(),
                far: None,
                best: None,
            });
            by.len() - 1
        });
        let b = &mut by[i];
        b.reporters.insert(&s.spotter);
        if let (Some(home), Some(sk)) = (home, call_region(&s.spotter)) {
            let at = LatLon {
                lat: sk.lat,
                lon: sk.lon,
            };
            let km = jsutil::round(path_to(home, at).km);
            b.far = Some(b.far.unwrap_or(0.0).max(km));
        }
        if let Some(snr) = s.snr {
            b.best = Some(b.best.unwrap_or(-99.0).max(snr));
        }
    }
    let order = |b: &str| {
        BAND_ORDER
            .iter()
            .position(|x| *x == b)
            .map_or(-1, |i| i as i64)
    };
    by.sort_by_key(|b| order(b.band));
    Value::Array(
        by.iter()
            .map(|b| {
                json!({ "band": b.band, "reporters": b.reporters.len(), "farthestKm": b.far.map(number_value), "bestSnr": b.best.map(number_value) })
            })
            .collect(),
    )
}
