//! Which `TZ` values the server starts with. Every accepted form is compared with Node on this host (the default
//! zone's offset, which `new Date` uses, and the day `Intl` shows, which the station dates use); every refused form
//! is one whose Node answer depends on the C library.

use w1giv_core::stations::{date_zone, local_day_ms, tz_supported};
use w1giv_server::state::check_tz;

const ACCEPTED: [&str; 14] = [
    "",
    "America/Denver",
    ":America/Denver",
    "america/denver",
    "UTC",
    "utc",
    "Etc/UTC",
    "EST5EDT",
    "MST7MDT",
    "US/Mountain",
    "Etc/GMT+5",
    "Asia/Kolkata",
    "asia/calcutta",
    "EUROPE/LONDON",
];
const REFUSED: [&str; 11] = [
    "mst7mdt",
    "+05:00",
    "UTC+5",
    "GMT+5",
    "garbage",
    "America/Denver ",
    ":america/denver",
    "::America/Denver",
    "Europe/\u{212A}iev",
    "z",
    "EST5",
];

#[test]
fn accepted_and_refused_forms() {
    for f in ACCEPTED {
        assert!(tz_supported(f), "{f:?}");
        assert!(check_tz(Some(f)).is_ok());
    }
    assert!(check_tz(None).is_ok());
    for f in REFUSED {
        assert!(!tz_supported(f), "{f:?}");
        let e = check_tz(Some(f)).unwrap_err();
        assert!(
            e.contains(&format!("{f:?}")) && e.contains("America/Denver"),
            "{e}"
        );
    }
}

#[test]
fn accepted_forms_read_as_node_reads_them() {
    let instants = [
        1_721_014_200_000i64,
        1_705_000_000_000,
        1_721_073_600_000 + 4 * 3_600_000,
    ];
    let script = r#"
      const at = JSON.parse(process.argv[1]);
      const out = {};
      for (const f of JSON.parse(process.argv[2])) {
        if (f === '') delete process.env.TZ; else process.env.TZ = f;
        const day = (t) => { let o; try { o = new Intl.DateTimeFormat('en-CA', { timeZone: f || undefined, year: 'numeric', month: '2-digit', day: '2-digit' }); } catch { o = new Intl.DateTimeFormat('en-CA', { year: 'numeric', month: '2-digit', day: '2-digit' }); } const p = Object.fromEntries(o.formatToParts(new Date(t)).map((x) => [x.type, x.value])); return `${p.year}-${p.month}-${p.day}`; };
        out[f] = at.map((t) => [-new Date(t).getTimezoneOffset(), day(t)]);
      }
      console.log(JSON.stringify(out));"#;
    let forms: Vec<&str> = ACCEPTED.iter().copied().filter(|f| !f.is_empty()).collect();
    let r = std::process::Command::new("node")
        .args([
            "-e",
            script,
            &serde_json::to_string(&instants).unwrap(),
            &serde_json::to_string(&forms).unwrap(),
        ])
        .output()
        .expect("node");
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let want: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    for f in forms {
        for (i, t) in instants.iter().enumerate() {
            use chrono::{Offset, TimeZone};
            let off = date_zone(Some(f))
                .timestamp_millis_opt(*t)
                .unwrap()
                .offset()
                .fix()
                .local_minus_utc()
                / 60;
            let day = local_day_ms(*t, Some(f)).unwrap();
            assert_eq!(want[f][i], serde_json::json!([off, day]), "{f:?} at {t}");
        }
    }
}
