//! Station assignment, profile warnings and station defaults: ported from test/core.test.ts and
//! test/stations-fixes.test.ts (the parts that need no database).

use w1giv_core::adif::{AdifRecord, record};
use w1giv_core::config::parse_stations;
use w1giv_core::stations::*;

fn fixture() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../test/fixtures/stations.yaml"
    ))
    .unwrap()
}

const BASE: &str = "callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    county: Lake
    upload: true
    tqsl_location: Home
  - id: old
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    state: MA
    archive: true
";
const MOBILE: &str = "  - id: car
    kind: mobile
    callsign: N0CALL/M
    grid: DM79
    dxcc: 291
    upload: true
    tqsl_location: Car
";

fn rec(over: &[(&str, &str)]) -> AdifRecord {
    let mut r = record([
        ("CALL", "K1ZZZ"),
        ("QSO_DATE", "20250301"),
        ("TIME_ON", "1500"),
        ("BAND", "20M"),
        ("MODE", "CW"),
        ("STATION_CALLSIGN", "N0CALL"),
    ]);
    for (k, v) in over {
        r.insert((*k).into(), (*v).into());
    }
    r
}

fn st(text: &str) -> Vec<w1giv_core::Station> {
    parse_stations(text).unwrap()
}

#[test]
fn station_assignment_grid_first_date_only_without_a_grid_unknown_grid_unassigned() {
    let stations = st(&fixture());
    let a = |r: AdifRecord| assign_station(&r, &stations, None);
    assert_eq!(
        a(record([
            ("MY_GRIDSQUARE", "DM79WA"),
            ("QSO_DATE", "20100101")
        ])),
        "home"
    );
    assert_eq!(
        a(record([
            ("MY_GRIDSQUARE", "FN42"),
            ("QSO_DATE", "20250101")
        ])),
        "oldqth"
    );
    assert_eq!(a(record([("QSO_DATE", "20190704")])), "oldqth");
    assert_eq!(a(record([("QSO_DATE", "20250704")])), "home");
    assert_eq!(
        a(record([
            ("MY_GRIDSQUARE", "DN70"),
            ("QSO_DATE", "20250704")
        ])),
        "unassigned"
    );
    assert_eq!(
        a(record([
            ("STATION_CALLSIGN", "K0OTHER"),
            ("QSO_DATE", "20250704")
        ])),
        "unassigned"
    );
}

#[test]
fn api_refuses_new_qsos_for_archive_or_unknown_stations() {
    let stations = st(&fixture());
    assert!(
        new_qso_problems(
            &stations,
            &[record([
                ("CALL", "K1A"),
                ("QSO_DATE", "20250101"),
                ("MY_GRIDSQUARE", "DM79wa")
            ])],
            None
        )
        .is_empty()
    );
    let p = new_qso_problems(
        &stations,
        &[record([("CALL", "K1A"), ("QSO_DATE", "20190101")])],
        None,
    );
    assert!(p[0].reason.contains("archive"));
    assert_eq!(p[0].call.as_deref(), Some("K1A"));
    let p = new_qso_problems(
        &stations,
        &[record([
            ("CALL", "K1A"),
            ("QSO_DATE", "20250101"),
            ("MY_GRIDSQUARE", "DN70"),
        ])],
        None,
    );
    assert!(p[0].reason.contains("no station"));
}

#[test]
fn l1_an_undated_mobile_profile_never_takes_the_no_grid_date_fallback() {
    let s = st(&format!("{BASE}{MOBILE}"));
    assert_eq!(
        assign_station(
            &rec(&[("QSO_DATE", "20200101"), ("STATION_CALLSIGN", "")]),
            &s,
            None
        ),
        "old"
    );
    assert_eq!(
        assign_station(
            &rec(&[("QSO_DATE", "20250101"), ("STATION_CALLSIGN", "")]),
            &s,
            None
        ),
        "home"
    );
}

#[test]
fn l1_a_fixed_profile_wins_over_an_undated_outing_in_its_square_portable_needs_from() {
    // An undated outing written by hand (older files): the home square still belongs to home.
    let mut s = st(BASE);
    let mut park = s[0].clone();
    park.id = "park".into();
    park.kind = w1giv_core::StationKind::Portable;
    park.grid = "DM79aa".into();
    park.from = None;
    park.tqsl_location = None;
    s.push(park);
    assert_eq!(
        assign_station(&rec(&[("MY_GRIDSQUARE", "DM79")]), &s, None),
        "home"
    );
    assert_eq!(
        assign_station(&rec(&[("MY_GRIDSQUARE", "DM79zz")]), &s, None),
        "home"
    );
    assert_eq!(
        assign_station(&rec(&[("MY_GRIDSQUARE", "DM79aa")]), &s, None),
        "park",
        "its exact grid is still its own"
    );
    // a dated outing in the square wins on its dates
    let fd = st(&format!(
        "{BASE}  - id: fd\n    kind: portable\n    grid: DM79aa\n    from: 2025-06-28\n    to: 2025-06-29\n"
    ));
    assert_eq!(
        assign_station(
            &rec(&[("MY_GRIDSQUARE", "DM79"), ("QSO_DATE", "20250628")]),
            &fd,
            None
        ),
        "fd"
    );
    let e = parse_stations(&format!(
        "{BASE}  - id: park\n    kind: portable\n    grid: DM79aa\n"
    ))
    .unwrap_err();
    assert!(e.0.contains("portable and needs from"));
}

#[test]
fn l2b_a_base_call_record_lands_on_a_m_or_p_profile_an_exact_call_still_first() {
    let s = st(&format!(
        "{BASE}{MOBILE}  - id: fdp\n    kind: portable\n    callsign: N0CALL/P\n    grid: EM10aa\n    from: 2025-06-28\n    to: 2025-06-29\n"
    ));
    assert_eq!(base_call("n0call/m"), "N0CALL");
    assert_eq!(base_call("VE3/N0CALL"), "VE3/N0CALL");
    assert_eq!(base_call("N0CALL/MM"), "N0CALL/MM");
    assert_eq!(
        assign_station(&rec(&[("MY_GRIDSQUARE", "EM48")]), &s, None),
        "car",
        "WSJT-X stamps N0CALL while mobile"
    );
    assert_eq!(
        assign_station(
            &rec(&[("MY_GRIDSQUARE", "EM10aa"), ("QSO_DATE", "20250628")]),
            &s,
            None
        ),
        "fdp"
    );
    assert_eq!(
        assign_station(&rec(&[("MY_GRIDSQUARE", "DM79wa")]), &s, None),
        "home",
        "the exact call wins where it fits"
    );
    assert_eq!(
        assign_station(
            &rec(&[("MY_GRIDSQUARE", "EM48"), ("STATION_CALLSIGN", "N0CALL/M")]),
            &s,
            None
        ),
        "car"
    );
}

#[test]
fn l7_profile_dates_are_local_days_in_tz_for_assignment_and_the_live_station() {
    let tz = Some("America/Denver");
    let s = st(&format!(
        "{BASE}  - id: fd\n    kind: portable\n    grid: DM79aa\n    from: 2026-06-27\n    to: 2026-06-28\n"
    ));
    // Sunday 18:30 MDT is Monday 00:30 UTC: still Field Day
    assert_eq!(
        assign_station(
            &rec(&[
                ("MY_GRIDSQUARE", "DM79"),
                ("QSO_DATE", "20260629"),
                ("TIME_ON", "0030")
            ]),
            &s,
            tz
        ),
        "fd"
    );
    assert_eq!(
        assign_station(
            &rec(&[
                ("MY_GRIDSQUARE", "DM79"),
                ("QSO_DATE", "20260629"),
                ("TIME_ON", "0600")
            ]),
            &s,
            tz
        ),
        "home"
    );
    // Friday 18:00 MDT is Saturday 00:00 UTC: not Field Day yet
    assert_eq!(
        assign_station(
            &rec(&[
                ("MY_GRIDSQUARE", "DM79"),
                ("QSO_DATE", "20260627"),
                ("TIME_ON", "0000")
            ]),
            &s,
            tz
        ),
        "home"
    );
    assert_eq!(local_day("2026-06-29T00:30:00Z", tz).unwrap(), "2026-06-28");
    let day = |iso: &str| local_day(iso, tz).unwrap();
    assert_eq!(
        live_station(&s, &day("2026-06-29T00:30:00Z")).unwrap().id,
        "fd"
    );
    assert_eq!(
        live_station(&s, &day("2026-06-29T06:00:00Z")).unwrap().id,
        "home"
    );
    // no zone, or one that does not exist: UTC
    assert_eq!(
        local_day("2026-06-29T00:30:00Z", None).unwrap(),
        "2026-06-29"
    );
    assert_eq!(
        local_day("2026-06-29T00:30:00Z", Some("Mars/Base")).unwrap(),
        "2026-06-29"
    );
    // no time: the UTC date is all there is
    assert_eq!(
        qso_day(&record([("QSO_DATE", "20260629")]), tz).unwrap(),
        "2026-06-29"
    );
    assert_eq!(qso_day(&record([("QSO_DATE", "2026062")]), tz), None);
}

#[test]
fn l16_operator_is_never_the_station_callsign() {
    let s = st(BASE);
    let mut r = rec(&[("MY_GRIDSQUARE", "DM79wa")]);
    r.shift_remove("STATION_CALLSIGN");
    r.insert("OPERATOR".into(), "K9GST".into());
    assert_eq!(assign_station(&r, &s, None), "home");
}

#[test]
fn l17_yes_no_booleans_uppercase_state_one_tqsl_location_per_profile() {
    let a = &st(
        "callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: yes\n    state: ma\n",
    )[0];
    assert!(a.upload);
    assert_eq!(a.state.as_deref(), Some("MA"));
    assert!(
        !st("callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: \"no\"\n")[0]
            .upload
    );
    assert!(st("callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: \"True\"\n    archive: yes\n")[0].archive);
    assert!(
        parse_stations(
            "callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: sure\n"
        )
        .unwrap_err()
        .0
        .contains("yes/no or true/false")
    );
    let e = parse_stations("callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    tqsl_location: X\n  - id: b\n    grid: FN43\n    tqsl_location: X\n").unwrap_err();
    assert!(
        e.0.contains("stations[1].tqsl_location \"X\" is already used by a"),
        "{}",
        e.0
    );
}

#[test]
fn a_mobile_profile_does_not_stamp_its_typed_zones_on_qsos() {
    let mk = |kind: &str| {
        st(&format!(
            "callsign: N0CALL\nstations:\n  - id: m\n    kind: {kind}\n    grid: DM79\n    from: 2025-01-01\n    dxcc: 291\n    cq_zone: 4\n    itu_zone: 8\n    state: CO\n    county: Denver\n    rig: R\n    antenna: A\n"
        ))
    };
    let m = station_defaults(&mk("mobile")[0]);
    assert!(
        !m.contains_key("MY_ITU_ZONE")
            && !m.contains_key("MY_CQ_ZONE")
            && !m.contains_key("MY_GRIDSQUARE")
            && !m.contains_key("MY_CNTY")
    );
    assert_eq!(m["MY_RIG"], "R");
    let h = station_defaults(&mk("fixed")[0]);
    assert_eq!(h["MY_ITU_ZONE"], "8");
    assert_eq!(h["MY_CQ_ZONE"], "4");
    assert_eq!(h["MY_CNTY"], "CO,Denver");
    assert_eq!(h["MY_GRIDSQUARE"], "DM79");
    assert_eq!(h["MY_DXCC"], "291");
    assert_eq!(h["STATION_CALLSIGN"], "N0CALL");
}

#[test]
fn profile_warnings_name_fixed_pairs_outings_and_mobiles() {
    let s = st(
        "callsign: N0CALL\nstations:\n  - id: a\n    grid: DM79wa\n  - id: b\n    grid: DM79xa\n  - id: c\n    grid: FN42aa\n    callsign: K1ABC\n",
    );
    let w = profile_warnings(&s);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].ids, ["a".to_string(), "b".to_string()]);
    assert!(
        w[0].text.contains("are fixed stations on the same days")
            && w[0].text.contains("4 character square"),
        "{}",
        w[0].text
    );
    assert!(profile_warnings(&st(BASE)).is_empty());
}

/// `localeCompare` against the order Node's ICU gave for these words (made by sorting them in Node).
#[test]
fn locale_compare_matches_node_icu() {
    let v: serde_json::Value = serde_json::from_str(include_str!("locale_pairs.json")).unwrap();
    let words: Vec<String> = v["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    let want: Vec<String> = v["sorted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    let mut got = words;
    got.sort_by(|a, b| w1giv_core::jsutil::locale_compare(a, b));
    assert_eq!(got, want);
}
