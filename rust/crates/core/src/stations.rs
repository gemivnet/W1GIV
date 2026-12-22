//! Which station location a QSO belongs to.
//!
//! The grid the QSO was logged from decides first (`MY_GRIDSQUARE`, compared on the 4-character square, an exact
//! 6-character match winning). Only a QSO with no grid at all falls back to the date ranges. A QSO that names a
//! grid no station has, or matches nothing, stays unassigned, and unassigned QSOs are never uploaded.
//!
//! Profile dates (from/to) are local days in the server's time zone (`TZ`): a Field Day QSO at 18:30 MDT on Sunday is
//! 00:30 UTC Monday, and still belongs to the outing that ends on Sunday.
//!
//! The callsign is `STATION_CALLSIGN` only (`OPERATOR` is the person at the key, a guest op, never the station). A
//! profile of that exact call is tried first; failing that, one whose call is the same after dropping a portable
//! suffix (W1GIV/M, W1GIV/P for a record stamped W1GIV, as WSJT-X always does), and the other way round.

use crate::adif::{AdifRecord, adif_timestamp, timestamp_ms};
use crate::config::{Station, StationKind};
use crate::jsutil;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use serde::Serialize;

/// The station id of a QSO that matches no profile.
pub const UNASSIGNED: &str = "unassigned";

const PORTABLE: [&str; 4] = ["M", "P", "AM", "QRP"];

/// The call without portable suffixes: W1GIV/M -> W1GIV. A prefix (VE3/W1GIV) or a /MM (no DXCC entity) stays.
pub fn base_call(call: &str) -> String {
    let up = jsutil::trim(call).to_uppercase();
    let mut parts: Vec<&str> = up.split('/').collect();
    while parts.len() > 1 && PORTABLE.contains(parts.last().unwrap()) {
        parts.pop();
    }
    parts.join("/")
}

/// The zone `Intl.DateTimeFormat('en-CA', { timeZone: TZ })` uses, which is what the TypeScript `localDay` formats
/// with. Names match without regard to case (`america/denver`). A name it refuses (a leading colon, a POSIX string,
/// anything unknown) falls back to the process's default zone, which [`date_zone`] gives. `tz` is the `TZ` value
/// the TypeScript sees (the server fills in the machine's own zone when none is set); None is UTC.
pub fn day_zone(tz: Option<&str>) -> Tz {
    let Some(name) = tz.filter(|t| !t.is_empty()) else {
        return chrono_tz::UTC;
    };
    chrono_tz::TZ_VARIANTS
        .iter()
        .copied()
        .find(|z| z.name().eq_ignore_ascii_case(name))
        .unwrap_or_else(|| date_zone(tz))
}

/// Whether a `TZ` value is one this crate reads exactly as Node does (each form checked against Node 24): empty, an
/// IANA name written exactly (one leading colon allowed), or an IANA name in another letter case (no colon). POSIX
/// strings (`UTC+5`, `mst7mdt`), offsets (`+05:00`) and anything unknown are not: Node's answer for them depends on
/// the C library and is not copied.
pub fn tz_supported(tz: &str) -> bool {
    if tz.is_empty() {
        return true;
    }
    let exact = |n: &str| chrono_tz::TZ_VARIANTS.iter().any(|z| z.name() == n);
    match tz.strip_prefix(':') {
        Some(n) => exact(n),
        // another letter case is no file name to the C library; with a digit and no slash it reads as a POSIX string
        // (`mst7mdt` is the machine's zone in Node, `EST5EDT` the real one), which is not copied
        None => {
            exact(tz)
                || (!(tz.contains(|c: char| c.is_ascii_digit()) && !tz.contains('/'))
                    && chrono_tz::TZ_VARIANTS
                        .iter()
                        .any(|z| z.name().eq_ignore_ascii_case(tz)))
        }
    }
}

/// The zone of the process's default time zone (what `new Date(...)` local times and `getTimezoneOffset` use) when
/// the `TZ` environment variable holds `tz`: the tz database name exactly as written (one leading colon is dropped).
/// Anything else (another letter case, a POSIX string, a typo) ends in UTC, checked against Node 24 on Linux.
pub fn date_zone(tz: Option<&str>) -> Tz {
    let name = tz.unwrap_or("");
    let name = name.strip_prefix(':').unwrap_or(name);
    chrono_tz::TZ_VARIANTS
        .iter()
        .copied()
        .find(|z| z.name() == name)
        .unwrap_or(chrono_tz::UTC)
}

/// The local day (YYYY-MM-DD) of a moment (milliseconds since the epoch) in a time zone (the `TZ` environment variable,
/// read as [`day_zone`] reads it).
pub fn local_day_ms(ms: i64, tz: Option<&str>) -> Option<String> {
    let t = DateTime::<Utc>::from_timestamp_millis(ms)?;
    Some(
        t.with_timezone(&day_zone(tz))
            .format("%Y-%m-%d")
            .to_string(),
    )
}

/// [`local_day_ms`] of an ISO timestamp.
pub fn local_day(iso: &str, tz: Option<&str>) -> Option<String> {
    local_day_ms(timestamp_ms(iso)?, tz)
}

/// The local day a QSO was made on: `QSO_DATE` and `TIME_ON` are UTC. Without a time the UTC date is all there is.
pub fn qso_day(rec: &AdifRecord, tz: Option<&str>) -> Option<String> {
    let d = jsutil::trim(rec.get("QSO_DATE")?);
    if d.len() != 8 || !d.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let time = rec
        .get("TIME_ON")
        .map(|t| jsutil::trim(t))
        .filter(|t| !t.is_empty());
    let ts = time.and_then(|t| adif_timestamp(Some(d), Some(t)));
    Some(match ts {
        Some(ts) => local_day(&ts, tz)?,
        None => format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8]),
    })
}

fn chars(s: &str, n: usize) -> String {
    jsutil::slice16(s, 0, n)
}

fn covers(s: &Station, day: Option<&str>) -> bool {
    match day {
        None => false,
        Some(d) => {
            s.from.as_deref().is_none_or(|f| d >= f) && s.to.as_deref().is_none_or(|t| d <= t)
        }
    }
}

/// The id of the station a QSO belongs to, or [`UNASSIGNED`].
pub fn assign_station(rec: &AdifRecord, stations: &[Station], tz: Option<&str>) -> String {
    let call = jsutil::trim(
        rec.get("STATION_CALLSIGN")
            .map(String::as_str)
            .unwrap_or(""),
    )
    .to_uppercase();
    let day = qso_day(rec, tz);
    if call.is_empty() {
        return assign_among(rec, &stations.iter().collect::<Vec<_>>(), day.as_deref());
    }
    let exact: Vec<&Station> = stations
        .iter()
        .filter(|s| s.callsign.to_uppercase() == call)
        .collect();
    let hit = if exact.is_empty() {
        UNASSIGNED.to_string()
    } else {
        assign_among(rec, &exact, day.as_deref())
    };
    if hit != UNASSIGNED {
        return hit;
    }
    let base = base_call(&call);
    let kin: Vec<&Station> = stations
        .iter()
        .filter(|s| s.callsign.to_uppercase() != call && base_call(&s.callsign) == base)
        .collect();
    if kin.is_empty() {
        UNASSIGNED.to_string()
    } else {
        assign_among(rec, &kin, day.as_deref())
    }
}

fn assign_among(rec: &AdifRecord, of_call: &[&Station], day: Option<&str>) -> String {
    // Several profiles share a grid (a portable outing in the home square): among those whose dates cover the QSO,
    // a dated outing first, then a fixed station, and an undated portable or mobile one only when nothing else is
    // left (so adding one never takes history away from the home station).
    let one = |list: &[&Station]| -> Option<String> {
        if list.len() <= 1 {
            return list.first().map(|s| s.id.clone());
        }
        let dated: Vec<&Station> = list.iter().copied().filter(|s| covers(s, day)).collect();
        if dated.len() == 1 {
            return Some(dated[0].id.clone());
        }
        let pick = |xs: &[&Station]| {
            if xs.len() == 1 {
                Some(xs[0].id.clone())
            } else {
                None
            }
        };
        let outing: Vec<&Station> = dated
            .iter()
            .copied()
            .filter(|s| s.kind != StationKind::Fixed && (s.from.is_some() || s.to.is_some()))
            .collect();
        if !outing.is_empty() {
            return pick(&outing);
        }
        let fixed: Vec<&Station> = dated
            .iter()
            .copied()
            .filter(|s| s.kind == StationKind::Fixed)
            .collect();
        if !fixed.is_empty() {
            return pick(&fixed);
        }
        pick(&dated)
    };
    let placed: Vec<&Station> = of_call
        .iter()
        .copied()
        .filter(|s| s.kind != StationKind::Mobile)
        .collect();
    let grid =
        jsutil::trim(rec.get("MY_GRIDSQUARE").map(String::as_str).unwrap_or("")).to_uppercase();
    let glen = grid.encode_utf16().count();
    if glen >= 4 {
        let exact: Vec<&Station> = if glen >= 6 {
            placed
                .iter()
                .copied()
                .filter(|s| s.grid.to_uppercase() == chars(&grid, 6))
                .collect()
        } else {
            vec![]
        };
        let square: Vec<&Station> = placed
            .iter()
            .copied()
            .filter(|s| chars(&s.grid, 4).to_uppercase() == chars(&grid, 4))
            .collect();
        let hit = if exact.is_empty() { None } else { one(&exact) }.or_else(|| one(&square));
        if let Some(h) = hit {
            return h;
        }
        // A grid no placed profile has: a mobile profile of this call whose dates cover the QSO
        let mob: Vec<&Station> = of_call
            .iter()
            .copied()
            .filter(|s| s.kind == StationKind::Mobile && (covers(s, day) || day.is_none()))
            .collect();
        return if mob.len() == 1 {
            mob[0].id.clone()
        } else {
            UNASSIGNED.to_string()
        };
    }
    if day.is_none() {
        return UNASSIGNED.to_string();
    }
    // No grid: the dates decide, among placed profiles only (a mobile QSO without its grid cannot be placed).
    let on: Vec<&Station> = placed.iter().copied().filter(|s| covers(s, day)).collect();
    one(&on).unwrap_or_else(|| UNASSIGNED.to_string())
}

/// The station new QSOs go to on a local day `today`: not an archive, dates cover today; a dated outing wins.
pub fn live_station<'a>(stations: &'a [Station], today: &str) -> Option<&'a Station> {
    let on: Vec<&Station> = stations
        .iter()
        .filter(|s| {
            !s.archive
                && s.from.as_deref().is_none_or(|f| f <= today)
                && s.to.as_deref().is_none_or(|t| t >= today)
        })
        .collect();
    on.iter()
        .find(|s| s.kind != StationKind::Fixed && (s.from.is_some() || s.to.is_some()))
        .copied()
        .or_else(|| on.first().copied())
        .or_else(|| stations.iter().find(|s| !s.archive))
}

/// Fields a QSO inherits from its station when the logger left them out.
pub fn station_defaults(s: &Station) -> AdifRecord {
    // A mobile QSO's grid and county are where it was made, so the profile does not stamp its own
    let mobile = s.kind == StationKind::Mobile;
    let mut out = AdifRecord::new();
    out.insert("STATION_CALLSIGN".into(), s.callsign.clone());
    out.insert("MY_DXCC".into(), s.dxcc.to_string());
    if !mobile {
        out.insert("MY_GRIDSQUARE".into(), s.grid.clone());
    }
    let state = s.state.as_deref().filter(|x| !x.is_empty());
    if let (Some(st), false) = (state, mobile) {
        out.insert("MY_STATE".into(), st.to_string());
    }
    if let (Some(c), false) = (s.county.as_deref().filter(|x| !x.is_empty()), mobile) {
        out.insert(
            "MY_CNTY".into(),
            match state {
                Some(st) => format!("{st},{c}"),
                None => c.to_string(),
            },
        );
    }
    // A mobile crosses zone lines; its zones come from the position at upload, not the profile
    if let (Some(z), false) = (s.cq_zone.filter(|z| z.0 != 0.0 && !z.0.is_nan()), mobile) {
        out.insert("MY_CQ_ZONE".into(), z.to_string());
    }
    if let (Some(z), false) = (s.itu_zone.filter(|z| z.0 != 0.0 && !z.0.is_nan()), mobile) {
        out.insert("MY_ITU_ZONE".into(), z.to_string());
    }
    if let Some(r) = s.rig.as_deref().filter(|x| !x.is_empty()) {
        out.insert("MY_RIG".into(), r.to_string());
    }
    if let Some(a) = s.antenna.as_deref().filter(|x| !x.is_empty()) {
        out.insert("MY_ANTENNA".into(), a.to_string());
    }
    out
}

/// A new QSO that cannot be accepted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QsoProblem {
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    pub reason: String,
}

/// New contacts must land on a live station: never an archive, never unassigned.
pub fn new_qso_problems(
    stations: &[Station],
    records: &[AdifRecord],
    tz: Option<&str>,
) -> Vec<QsoProblem> {
    let mut out = Vec::new();
    for (index, r) in records.iter().enumerate() {
        let id = assign_station(r, stations, tz);
        let st = stations.iter().find(|s| s.id == id);
        let call = r.get("CALL").cloned();
        match st {
            Some(s) if id != UNASSIGNED => {
                if s.archive {
                    out.push(QsoProblem {
                        index,
                        call,
                        reason: format!(
                            "station {} is an archive; nothing new can be logged to it",
                            s.id
                        ),
                    });
                }
            }
            _ => out.push(QsoProblem {
                index,
                call,
                reason: "matches no station profile (check MY_GRIDSQUARE / STATION_CALLSIGN)"
                    .into(),
            }),
        }
    }
    out
}

/// Two profiles that would fight over the same QSOs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileWarning {
    pub ids: [String; 2],
    pub text: String,
}

/// Profiles that would fight over the same QSOs: two of the same call whose dates overlap, where the rules above
/// cannot pick one (two fixed stations, two dated outings, two mobiles), so the QSOs they share stay unassigned.
/// Archives count too (their history is re-sorted on every start). Plain sentences, one per pair.
pub fn profile_warnings(stations: &[Station]) -> Vec<ProfileWarning> {
    let mut out = Vec::new();
    let overlap = |a: &Station, b: &Station| {
        (a.from.is_none() || b.to.is_none() || a.from <= b.to)
            && (b.from.is_none() || a.to.is_none() || b.from <= a.to)
    };
    let span = |s: &Station| {
        if s.from.is_some() || s.to.is_some() {
            format!(
                "{} to {}",
                s.from.as_deref().unwrap_or("the start"),
                s.to.as_deref().unwrap_or("open")
            )
        } else {
            "all dates".to_string()
        }
    };
    let outing =
        |s: &Station| s.kind == StationKind::Portable && (s.from.is_some() || s.to.is_some());
    for i in 0..stations.len() {
        for j in i + 1..stations.len() {
            let (a, b) = (&stations[i], &stations[j]);
            if base_call(&a.callsign) != base_call(&b.callsign) || !overlap(a, b) {
                continue;
            }
            let both = format!("{} ({}) and {} ({})", a.name, span(a), b.name, span(b));
            let same_square = chars(&a.grid, 4).to_uppercase() == chars(&b.grid, 4).to_uppercase();
            let same_grid = a.grid.to_uppercase() == b.grid.to_uppercase();
            let ids = [a.id.clone(), b.id.clone()];
            if a.kind == StationKind::Mobile && b.kind == StationKind::Mobile {
                out.push(ProfileWarning { ids, text: format!("{both} are both mobile on the same days. A QSO from a grid no other profile has cannot be placed. Give them days that do not overlap.") });
            } else if a.kind == StationKind::Fixed && b.kind == StationKind::Fixed {
                let text = if same_grid {
                    format!(
                        "{both} are fixed stations at the same grid on the same days. Their QSOs stay unassigned. Give each one its own dates."
                    )
                } else {
                    format!(
                        "{both} are fixed stations on the same days. QSOs with no grid on those days stay unassigned{}. Set the last day of the old one and the first day of the new one.",
                        if same_square {
                            ", and so do QSOs that give only the 4 character square"
                        } else {
                            ""
                        }
                    )
                };
                out.push(ProfileWarning { ids, text });
            } else if outing(a) && outing(b) && same_square {
                out.push(ProfileWarning { ids, text: format!("{both} are outings in the same square on the same days. QSOs there stay unassigned unless their 6 character grid tells them apart. Give them days that do not overlap.") });
            }
        }
    }
    out
}

#[cfg(test)]
mod zone_tests {
    use super::*;

    /// 2024-07-15T03:30Z is the 14th in Denver and the central zone, the 15th in UTC; each case was read from Node 24:
    /// `localDay` formats with `Intl.DateTimeFormat('en-CA', { timeZone: TZ })`, falling back to the default zone.
    #[test]
    fn local_days_follow_the_zone_as_intl_does() {
        let ms = 1_721_014_200_000;
        let day = |tz: Option<&str>| local_day_ms(ms, tz).unwrap();
        let central = format!("America/{}", "Chi".to_string() + "cago");
        for tz in [
            "America/Denver",
            "america/denver",
            ":America/Denver",
            "US/Mountain",
            central.as_str(),
            "EST5EDT",
            "Etc/GMT+5",
        ] {
            assert_eq!(day(Some(tz)), "2024-07-14", "{tz}");
        }
        for tz in [
            None,
            Some("UTC"),
            Some("utc"),
            Some("garbage"),
            Some("America/Denver "),
        ] {
            assert_eq!(day(tz), "2024-07-15", "{tz:?}");
        }
        // 2024-07-15T20:00Z is the 16th in Asia/Kolkata whatever the letter case
        assert_eq!(
            local_day_ms(1_721_073_600_000 + 4 * 3_600_000, Some("asia/calcutta")).unwrap(),
            "2024-07-16"
        );
        assert_eq!(
            local_day_ms(1_721_073_600_000 + 4 * 3_600_000, Some("Asia/Kolkata")).unwrap(),
            "2024-07-16"
        );
    }

    #[test]
    fn chars_cut_in_utf16_units() {
        assert_eq!(chars("DM😀79", 4), "DM😀");
        assert_eq!(chars("DM79wa", 4), "DM79");
    }
}

#[cfg(test)]
mod names_file {
    /// `src/tz-names.ts` lists the names `tz_supported` knows, for the Settings page of the TypeScript server (a
    /// stored TZ must never stop the next start). `W1GIV_WRITE_TZ_NAMES=1 cargo test -p w1giv-core names_file`
    /// writes it again after chrono-tz changes.
    #[test]
    fn the_typescript_list_of_zone_names_is_this_ones() {
        // grouped by the part before the first slash, so the file stays short
        let mut areas: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
        for z in chrono_tz::TZ_VARIANTS.iter() {
            let (area, rest) = z.name().split_once('/').unwrap_or(("", z.name()));
            areas.entry(area).or_default().push(rest);
        }
        let mut text = String::from(
            "// The time zone names the Rust server knows (chrono-tz), as it reads TZ: see `tzOk` in settings.ts.\n// Generated by `W1GIV_WRITE_TZ_NAMES=1 cargo test -p w1giv-core names_file`; do not edit.\nconst AREAS: Record<string, string> = {\n",
        );
        for (area, mut rest) in areas {
            rest.sort_unstable();
            text += &format!("  '{area}': '{}',\n", rest.join(" "));
        }
        text += "};\nexport const TZ_NAMES: string[] = Object.entries(AREAS).flatMap(([area, names]) => names.split(' ').map((n) => (area ? `${area}/${n}` : n)));\n";
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/tz-names.ts");
        if std::env::var("W1GIV_WRITE_TZ_NAMES").as_deref() == Ok("1") {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            text,
            "src/tz-names.ts is out of date: run W1GIV_WRITE_TZ_NAMES=1 cargo test -p w1giv-core names_file"
        );
    }
}
