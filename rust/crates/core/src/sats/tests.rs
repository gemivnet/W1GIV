//! The cases of `test/sats.test.ts` that need no log, with the same public element sets.

use super::*;
use crate::geo::grid_to_lat_lon;

const TLE: &str = "ISS (ZARYA)\r
1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993\r
2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736\r
SAUDISAT 1C (SO-50)
1 27607U 02058C   26341.97679363  .00001109  00000+0  14808-3 0  9997
2 27607  64.5526 311.1533 0065983 230.2116 129.3170 14.83390102290235
ES'HAIL 2
1 43700U 18090A   26340.96903829  .00000160  00000+0  00000+0 0  9998
2 43700   0.0165  45.4473 0002139 260.4289 144.5548  1.00275961 29419
garbage line
";

/// 2026-12-08T12:00:00Z.
const T0: f64 = 1_796_731_200_000.0;

#[test]
fn elements_names_and_passes() {
    let list = parse_tle(TLE, T0 as i64);
    assert_eq!(
        list.iter().map(|t| t.norad).collect::<Vec<_>>(),
        [25544, 27607, 43700]
    );
    assert_eq!(list[0].name, "ISS (ZARYA)");
    for (a, b) in [
        ("ISS (ZARYA)", "ISS"),
        ("SAUDISAT 1C (SO-50)", "SO-50"),
        ("GREENCUBE (IO-117)", "IO-117"),
        ("RS-44 & BREEZE-KM R/B", "RS-44"),
        ("TEVEL2-4", "TEVEL2-4"),
    ] {
        assert_eq!(short_name(a), b);
    }
    let obs = grid_to_lat_lon("DM79wa").unwrap();
    let passes = find_passes(&list[0], obs, T0, T0 + DAY, &PassOpts::default());
    assert!((3..=8).contains(&passes.len()), "{}", passes.len());
    for p in &passes {
        let (a, los) = (p.aos_ms(), p.los_ms());
        assert!(a < los && (60.0..720.0).contains(&p.duration_s.0));
        let track = p.track.as_ref().unwrap();
        assert_eq!(track[0].t, p.aos);
        assert_eq!(track.last().unwrap().t, p.los);
    }
    // a pass in progress keeps its real AOS
    let mid = crate::adif::iso_ms(&passes[0].tca).unwrap() as f64;
    let again = find_passes(&list[0], obs, mid, mid + 3_600_000.0, &PassOpts::default());
    assert_eq!(again[0].aos, passes[0].aos);
    // geostationary: never rises or sets
    assert!(find_passes(&list[2], obs, T0, T0 + DAY, &PassOpts::default()).is_empty());
}

#[test]
fn doppler_from_range_rate() {
    assert_eq!(
        jsutil::round(doppler(436_795_000.0, -7.0, false) - 436_795_000.0),
        10_199.0
    );
    assert_eq!(
        jsutil::round(doppler(145_850_000.0, -7.0, true) - 145_850_000.0),
        -3_405.0
    );
}

/// The messages of Node 24's `JSON.parse`, taken from it.
#[test]
fn json_errors_in_v8s_words() {
    for (text, want) in [
        ("", "Unexpected end of JSON input"),
        (
            "<html>maintenance page long long</html>",
            "Unexpected token '<', \"<html>main\"... is not valid JSON",
        ),
        (
            "Service Unavailable",
            "Unexpected token 'S', \"Service Unavailable\" is not valid JSON",
        ),
        (
            "[{\"a\":\"b",
            "Unterminated string in JSON at position 8 (line 1 column 9)",
        ),
        (
            "{\"a\":1,}",
            "Expected double-quoted property name in JSON at position 7 (line 1 column 8)",
        ),
        ("[1,]", "Unexpected token ']', \"[1,]\" is not valid JSON"),
        (
            "[{\"uuid\":\"a\",\"alive\":tru",
            "Unexpected end of JSON input",
        ),
    ] {
        assert_eq!(json_parse_error(text).as_deref(), Some(want), "{text}");
    }
    assert_eq!(json_parse_error(" [1, {\"a\": null}] "), None);
}

/// A time centuries from the epoch once stepped the deep space integrator for ever, with the satellites' lock held.
#[test]
fn a_far_off_time_ends() {
    let l = parse_tle_lines(TLE);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut rec = twoline2satrec(&l[0], &l[1]);
        assert!(rec.sgp4(1e99).is_none());
        assert!(rec.sgp4(f64::INFINITY).is_none());
        assert!(rec.sgp4(10.0).is_some());
        let _ = tx.send(());
    });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("sgp4 ends");
}

/// The geostationary satellite's two element lines: a deep space orbit.
fn parse_tle_lines(t: &str) -> [String; 2] {
    let mut l = t.lines().skip_while(|l| !l.starts_with("ES'HAIL")).skip(1);
    [l.next().unwrap().into(), l.next().unwrap().into()]
}

#[test]
fn elements_that_are_not_what_they_claim_are_left_out() {
    let [l1, l2] = parse_tle_lines(TLE);
    let now = T0 as i64;
    assert!(elements_ok(&l1, &l2, now));
    // the checksum of a changed line, made right again
    let summed = |l: String| {
        let n: u32 = l.bytes().take(68).fold(0, |a, c| match c {
            b'0'..=b'9' => a + u32::from(c - b'0'),
            b'-' => a + 1,
            _ => a,
        });
        format!("{}{}", &l[..68], n % 10)
    };
    let epoch = |e: &str| summed(format!("{}{e:<14}{}", &l1[..18], &l1[32..]));
    // an epoch of 9e99 days never ended; one out of reach; no number
    for bad in ["269e99", "24340.96903829", "26xxx.96903829"] {
        assert!(!elements_ok(&epoch(bad), &l2, now), "{bad}");
    }
    assert!(!elements_ok(&l1[..68], &l2, now));
    assert!(!elements_ok(&format!("{}0", &l1[..68]), &l2, now));
    let l2x = summed(format!("{}inf     {}", &l2[..8], &l2[16..]));
    assert!(!elements_ok(&l1, &l2x, now));
    assert!(!elements_ok(&l1, &l2, now + 500 * 86_400_000));
    assert!(parse_tle(&format!("X\n{}\n{l2}\n", epoch("269e99")), now).is_empty());
}
