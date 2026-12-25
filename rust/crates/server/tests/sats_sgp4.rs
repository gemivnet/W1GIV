//! The Rust SGP4 against satellite.js, and the Rust pass finder against `src/features/sats.ts`: 264 invented element
//! sets of every orbit class, 120 times each, compared bit for bit; passes compared as the JSON the server answers.
//! Needs `tsx` and `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use serde_json::Value;
use std::collections::BTreeMap;
use std::process::Command;
use w1giv_core::geo::grid_to_lat_lon;
use w1giv_core::sats::{PassOpts, Tle, find_passes, twoline2satrec};

#[path = "support/harness.rs"]
mod harness;
use harness::{root, support};

fn from_bits(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}

#[test]
fn sgp4_and_passes_match_satellite_js() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the SGP4 comparison did NOT run");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let out = work.path().join("ref.json");
    let status = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("sats-ref.mjs"))
        .arg(&out)
        .current_dir(root())
        .status()
        .expect("start tsx");
    assert!(status.success());
    let sets: Vec<Value> = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert!(sets.len() >= 200);
    let obs = grid_to_lat_lon("DM79wa").unwrap();

    let (mut states, mut failed, mut differing) = (0, 0, 0);
    let (mut max_pos, mut max_vel) = (0.0f64, 0.0f64);
    let mut wrong: BTreeMap<String, u32> = BTreeMap::new();
    let (mut pass_sets, mut passes, mut pass_diffs) = (0, 0, 0);
    for set in &sets {
        let cls = set["cls"].as_str().unwrap();
        let (l1, l2) = (
            set["line1"].as_str().unwrap(),
            set["line2"].as_str().unwrap(),
        );
        let mut rec = twoline2satrec(l1, l2);
        assert_eq!(
            u64::from(rec.error),
            set["initError"].as_u64().unwrap(),
            "{cls}: the error at initialisation\n{l1}\n{l2}"
        );
        if rec.no.to_bits() != from_bits(&set["no"]).to_bits() {
            *wrong.entry(format!("{cls}: mean motion")).or_default() += 1;
        }
        for s in set["states"].as_array().unwrap() {
            let ms = s[0].as_i64().unwrap();
            states += 1;
            let got = rec.propagate(ms);
            match (&s[1], got) {
                (Value::Array(want), Some(g)) => {
                    let g = [
                        g.position.x,
                        g.position.y,
                        g.position.z,
                        g.velocity.x,
                        g.velocity.y,
                        g.velocity.z,
                    ];
                    let mut same = true;
                    for (i, (w, g)) in want.iter().map(from_bits).zip(g).enumerate() {
                        if w.to_bits() != g.to_bits() && !(w.is_nan() && g.is_nan()) {
                            same = false;
                            let d = (w - g).abs();
                            if i < 3 {
                                max_pos = max_pos.max(d);
                            } else {
                                max_vel = max_vel.max(d);
                            }
                        }
                    }
                    if !same {
                        differing += 1;
                        *wrong.entry(cls.to_string()).or_default() += 1;
                    }
                }
                (Value::Number(e), None) => {
                    failed += 1;
                    assert_eq!(u64::from(rec.error), e.as_u64().unwrap(), "{cls} at {ms}");
                }
                (w, g) => panic!("{cls} at {ms}: satellite.js {w}, Rust {g:?}\n{l1}\n{l2}"),
            }
        }
        if let Some(want) = set["passes"].as_array() {
            pass_sets += 1;
            let tle = Tle {
                norad: set["norad"].as_i64().unwrap(),
                name: format!("T{}", set["norad"]),
                line1: l1.into(),
                line2: l2.into(),
            };
            let from = set["from"].as_i64().unwrap() as f64;
            let got = find_passes(
                &tle,
                obs,
                from,
                from + 48.0 * 3_600_000.0,
                &PassOpts {
                    min_el: 0.0,
                    kind: "FM",
                    mode: "FM".into(),
                    active: true,
                },
            );
            passes += want.len();
            let got = serde_json::to_string(&got).unwrap();
            let want = serde_json::to_string(want).unwrap();
            if got != want {
                pass_diffs += 1;
                let at = got
                    .bytes()
                    .zip(want.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(got.len().min(want.len()));
                eprintln!(
                    "{cls} passes differ: TypeScript …{}\n  Rust …{}",
                    &want[at.saturating_sub(80)..(at + 40).min(want.len())],
                    &got[at.saturating_sub(80)..(at + 40).min(got.len())]
                );
            }
        }
    }
    eprintln!(
        "{} element sets, {states} states ({failed} that neither can propagate): {differing} differ; largest difference \
         {max_pos:e} km, {max_vel:e} km/s. Passes: {passes} from {pass_sets} sets, {pass_diffs} sets differ",
        sets.len()
    );
    assert!(wrong.is_empty(), "not bit for bit: {wrong:?}");
    assert_eq!(pass_diffs, 0);
    assert!(passes > 200);
}
