//! How long the Digital page's advice takes on a log with a million decodes, TypeScript and Rust on two copies, and how
//! long another program is kept from writing meanwhile. Run it with a release build:
//! `cargo test --release -p w1giv-server --test digital_speed -- --ignored --nocapture`. Needs `tsx`.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use w1giv_server::Options;
use w1giv_server::digital::view::View;
use w1giv_server::digital::{self, advice, messages};
use w1giv_server::state::AppState;

#[path = "support/ts.rs"]
mod ts;
use ts::harness::*;
use ts::*;

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tsx(script: &str, args: &[&str], env: &BTreeMap<String, String>) {
    let out = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join(script))
        .args(args)
        .current_dir(root())
        .env_clear()
        .envs(env)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("start tsx");
    assert!(out.success(), "{script}");
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

fn ask(app: &AppState, o: &Value, quiet: &Value) {
    let now = o["now"].as_i64().unwrap();
    let view = View {
        instance: serde_json::from_value(o["instance"].clone()).unwrap(),
        rig: serde_json::from_value(o["rig"].clone()).unwrap(),
        quiet: quiet.clone(),
        ..View::default()
    };
    digital::with_log(app, now, |cx| {
        match o["op"].as_str().unwrap() {
            "advice" => {
                advice::advice(
                    cx,
                    &view,
                    &advice::only_of(o["need"].as_str().unwrap_or("")),
                )?;
            }
            "review" => {
                advice::review(
                    cx,
                    view.instance.as_ref(),
                    advice::days_of(o["days"].as_str()),
                )?;
            }
            _ => {
                messages::search(cx, o["q"].as_str().unwrap(), 100, messages::CAP_MS)?;
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
#[ignore = "a million decodes: minutes"]
fn no_slower_than_typescript_on_a_million_decodes() {
    let work = Folder(std::env::temp_dir().join(format!("w1giv-speed-{}", std::process::id())));
    let (seeded, ts_dir, rs_dir) = (work.0.join("seed"), work.0.join("ts"), work.0.join("rust"));
    std::fs::create_dir_all(&seeded).unwrap();
    let decodes = std::env::var("W1GIV_SPEED_DECODES").unwrap_or_else(|_| "1000000".into());
    tsx(
        "digital-seed.ts",
        &[seeded.to_str().unwrap(), &decodes],
        &base_env(&seeded),
    );
    // the questions timed: the page's own, the slow ones, and some again while the answers are still kept
    let all: Value =
        serde_json::from_slice(&std::fs::read(seeded.join("ops.json")).unwrap()).unwrap();
    let full = all["ops"][0].clone();
    let now = all["now"].as_i64().unwrap();
    let at = |ms: i64, mut o: Value| {
        o["now"] = json!(now + ms);
        o
    };
    let mut ops = vec![at(0, full.clone())];
    for i in 1..30 {
        ops.push(at(i * 2000, full.clone()));
    }
    for days in ["1", "7", "30"] {
        ops.push(json!({ "op": "review", "now": now + 70_000, "instance": full["instance"], "days": days }));
    }
    for q in ["", "K1ABC", "CQ DX", "EM29", "ZZ9ZZZ"] {
        ops.push(json!({ "op": "search", "now": now + 80_000, "instance": null, "q": q }));
    }
    for d in [&ts_dir, &rs_dir] {
        std::fs::create_dir_all(d).unwrap();
        for f in ["w1giv.sqlite", "stations.yaml"] {
            std::fs::copy(seeded.join(f), d.join(f)).unwrap();
        }
        std::fs::write(
            d.join("ops.json"),
            serde_json::to_string(&json!({ "ops": ops })).unwrap(),
        )
        .unwrap();
    }
    let mut env = base_env(&ts_dir);
    env.insert("W1GIV_TIMES".into(), "1".into());
    tsx("digital-ts.ts", &[ts_dir.to_str().unwrap()], &env);
    let theirs: Vec<f64> =
        serde_json::from_slice(&std::fs::read(ts_dir.join("times.json")).unwrap()).unwrap();

    // timed with nothing else at work, then once more on another copy with another program that wants to write all
    // the time (which slows both)
    let locked_dir = work.0.join("locked");
    copy(&rs_dir, &locked_dir);
    let prepare = |dir: &Path| {
        rusqlite::Connection::open(dir.join("w1giv.sqlite"))
            .unwrap()
            .execute_batch("DELETE FROM rigs_rigs; INSERT INTO rigs_rigs (name, active, created_at, updated_at) VALUES ('Sample', 1, '2026-01-01', '2026-01-01')")
            .unwrap();
        AppState::new(&Options {
            env: base_env(dir).into_iter().collect::<HashMap<_, _>>(),
            ts_url: "http://127.0.0.1:9".into(),
            app_root: root(),
        })
    };
    let timed = |app: &AppState, o: &Value| {
        let started = Instant::now();
        ask(app, o, &json!([]));
        started.elapsed().as_secs_f64() * 1000.0
    };
    let app = prepare(&rs_dir);
    let ours: Vec<f64> = ops.iter().map(|o| timed(&app, o)).collect();

    let app = prepare(&locked_dir);
    let db = locked_dir.join("w1giv.sqlite");
    let watching = |run: &mut dyn FnMut()| {
        let done = Arc::new(AtomicBool::new(false));
        let other = watch(&db, done.clone());
        run();
        done.store(true, Ordering::SeqCst);
        other.join().unwrap()
    };
    // the first question learns from every call ever made, a write for each
    let learning = watching(&mut || {
        timed(&app, &ops[0]);
    });
    let longest = watching(&mut || {
        for o in &ops[1..] {
            timed(&app, o);
        }
    });

    let mut slower = vec![];
    let mut group = |name: &str, range: std::ops::Range<usize>| {
        let sum = |v: &[f64]| v[range.clone()].iter().sum::<f64>() / range.len() as f64;
        let (t, r) = (sum(&theirs), sum(&ours));
        println!("{name:<28} TypeScript {t:>9.1} ms   Rust {r:>9.1} ms");
        if r > t * 1.1 + 5.0 {
            slower.push(name.to_string());
        }
    };
    group("first advice (all cold)", 0..1);
    group("advice, every 2 s", 1..30);
    group("review 1 day", 30..31);
    group("review 7 days", 31..32);
    group("review 30 days", 32..33);
    group("messages, newest", 33..34);
    group("messages, a call", 34..35);
    group("messages, text", 35..36);
    group("messages, a grid", 36..37);
    group("messages, nothing found", 37..38);
    println!(
        "another program found the log busy for {learning:?} at most while learning, {longest:?} after"
    );
    assert!(slower.is_empty(), "slower than TypeScript: {slower:?}");
    assert!(learning < Duration::from_millis(500), "{learning:?}");
    assert!(longest < Duration::from_millis(100), "{longest:?}");
}

fn watch(db: &Path, done: Arc<AtomicBool>) -> std::thread::JoinHandle<Duration> {
    let c = rusqlite::Connection::open(db).unwrap();
    c.busy_timeout(Duration::ZERO).unwrap();
    std::thread::spawn(move || {
        let mut longest = Duration::ZERO;
        let mut since: Option<Instant> = None;
        while !done.load(Ordering::SeqCst) {
            match c.execute_batch("BEGIN IMMEDIATE; ROLLBACK") {
                Ok(()) => since = None,
                Err(_) => {
                    let t = since.get_or_insert_with(Instant::now);
                    longest = longest.max(t.elapsed());
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        longest
    })
}
