//! The second model of the chance of an answer: it describes every earlier call, grows, and is scored against the first
//! one on the calls after that. And, by hand on a copy of a real log (`W1GIV_FOREST_LOG=<folder>`, `--ignored`), how
//! both models do when every call is predicted from earlier ones only.

use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use w1giv_core::digital::forest::{Past, grow};
use w1giv_server::Options;
use w1giv_server::digital::{self, forest};
use w1giv_server::state::AppState;

#[path = "support/ts.rs"]
mod ts;
use ts::harness::root;
use ts::*;

const T0: i64 = 1_780_000_005_000;

fn app_of(dir: &Path) -> Arc<AppState> {
    let mut env: HashMap<_, _> = base_env(dir).into_iter().collect();
    env.remove("W1GIV_CHANCE_FOREST");
    AppState::new(&Options {
        env,
        ts_url: "http://127.0.0.1:9".into(),
        app_root: root(),
    })
}

fn rows_of(c: &Connection) -> Vec<Past> {
    c.prepare("SELECT f.x, c.p, c.ans FROM digital_forest f JOIN digital_chances c ON c.id = f.id ORDER BY f.id")
        .unwrap()
        .query_map([], |r| {
            let x: Vec<f64> = serde_json::from_str(&r.get::<_, String>(0)?).unwrap();
            Ok(Past {
                x: x.try_into().unwrap(),
                old: r.get(1)?,
                answered: r.get::<_, i64>(2)? != 0,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn it_learns_from_every_earlier_call_and_is_scored_on_the_later_ones() {
    let dir: PathBuf = std::env::temp_dir().join(format!("w1giv-forest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let c = Connection::open(dir.join("w1giv.sqlite")).unwrap();
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../src/alone/schema.json")).unwrap();
    fn all<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            serde_json::Value::Array(a) => a.iter().for_each(|x| all(x, out)),
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    match x.as_str() {
                        Some(s) if k == "sql" => out.push(s),
                        _ => all(x, out),
                    }
                }
            }
            _ => {}
        }
    }
    let mut sql = vec![];
    all(&schema, &mut sql);
    for s in sql.iter().filter(|s| {
        s.contains("digital_messages (")
            || s.contains("psk_reports (")
            || s.contains("digital_chances (")
    }) {
        c.execute_batch(s).unwrap();
    }
    c.pragma_update(None, "user_version", w1giv_server::schema::SCHEMA_VERSION)
        .unwrap();
    let call = |i: i64, ans: bool, p: f64| {
        let t = T0 + i * 120_000;
        let who = format!("K{}AB{}", i % 10, (b'A' + (i % 26) as u8) as char);
        c.execute(
            "INSERT INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, '20M', 14074000, 900, 'FT8', ?, ?, ?, NULL)",
            params![t - 15_000, if ans { -2 } else { -19 }, format!("CQ {who} DM79"), who],
        )
        .unwrap();
        c.execute(
            "INSERT INTO digital_chances (id, until, call, band, x, p, ans) VALUES (?, ?, ?, '20M', '{}', ?, ?)",
            params![t, t + 13_000, who, p, i64::from(ans)],
        )
        .unwrap();
        (t, who)
    };
    for i in 0..400 {
        call(i, i % 3 == 0, 0.4);
    }
    let app = app_of(&dir);
    let now = T0 + 10_000 * 120_000;
    let run = |f: &dyn Fn(&digital::Ctx) -> digital::R<()>| {
        digital::with_log(&app, now, |cx| f(cx)).unwrap();
    };
    run(&|cx| {
        assert!(!forest::ready(cx), "nothing described yet");
        for _ in 0..10 {
            forest::tend(cx, "N0CALL")?;
        }
        assert!(forest::ready(cx));
        assert_eq!(forest::against(cx)?, None, "no call since");
        Ok(())
    });
    let past = rows_of(&c);
    assert_eq!(past.len(), 400);
    assert_eq!(past[0].x[0], -2.0, "how strong they were");
    assert_eq!(past[0].x[4], 1.0, "their last message was a CQ");
    // later calls: asked first, learned from after
    for i in 400..430 {
        let (t, who) = call(i, i % 3 == 0, 0.4);
        run(&|cx| forest::learned(cx, "N0CALL", t, &who, "20M", 0.4));
    }
    run(&|cx| {
        let said = forest::against(cx)?.expect("a score");
        assert!(said.contains("over 30 calls"), "{said}");
        let n: Vec<f64> = said
            .split_whitespace()
            .filter_map(|w| w.trim_end_matches(',').parse().ok())
            .collect();
        assert!(n[1] < n[2], "the strength decides it here: {said}");
        Ok(())
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore = "needs a copy of a real log"]
fn on_a_real_log() {
    let dir = PathBuf::from(std::env::var("W1GIV_FOREST_LOG").unwrap());
    let me = std::env::var("W1GIV_FOREST_CALL").unwrap();
    let app = app_of(&dir);
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
    let began = std::time::Instant::now();
    digital::with_log(&app, now, |cx| {
        while !forest::ready(cx) {
            forest::tend(cx, &me)?;
        }
        println!("described and grown in {:?}", began.elapsed());
        let s = std::time::Instant::now();
        let scene = forest::scene(cx, &me, "40M", now - 3_600_000)?;
        for _ in 0..100 {
            forest::chance(cx, &scene, "K1ABC", Some("DM79"), 0.4);
        }
        println!("a scene and 100 stations in {:?}", s.elapsed());
        Ok(())
    })
    .unwrap();
    let past = rows_of(&Connection::open(dir.join("w1giv.sqlite")).unwrap());
    let s = std::time::Instant::now();
    grow(&past);
    println!("grown from {} in {:?}", past.len(), s.elapsed());
    let mut out: Vec<(f64, f64, bool)> = vec![];
    for from in (400..past.len()).step_by(50) {
        let f = grow(&past[..from]).unwrap();
        out.extend(
            past[from..]
                .iter()
                .take(50)
                .map(|p| (f.chance(&p.x, p.old), p.old, p.answered)),
        );
    }
    let score = |which: fn(&(f64, f64, bool)) -> f64| {
        let n = out.len() as f64;
        let ll = out
            .iter()
            .map(|o| {
                let p = which(o).clamp(0.02, 0.98);
                -(if o.2 { p } else { 1.0 - p }).ln()
            })
            .sum::<f64>()
            / n;
        let brier = out
            .iter()
            .map(|o| (which(o) - f64::from(u8::from(o.2))).powi(2))
            .sum::<f64>()
            / n;
        let (yes, no): (Vec<_>, Vec<_>) = out.iter().partition(|o| o.2);
        let wins: f64 = yes
            .iter()
            .map(|y| {
                no.iter()
                    .map(|x| {
                        let (a, b) = (which(y), which(x));
                        if a > b {
                            1.0
                        } else if a == b {
                            0.5
                        } else {
                            0.0
                        }
                    })
                    .sum::<f64>()
            })
            .sum();
        (wins / (yes.len() * no.len()) as f64, ll, brier)
    };
    println!(
        "{} calls: new {:?}, old {:?} (rank, log loss, Brier)",
        out.len(),
        score(|o| o.0),
        score(|o| o.1)
    );
}
