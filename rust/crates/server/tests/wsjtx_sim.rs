//! The rules of `w1giv_core::wsjtx` that the TypeScript keeps inside its Hub class, against that class: made-up
//! sessions (status, decodes, clicks, ticks, Halt, the radio) go to both, and what goes on the wire and what becomes
//! of the instance must be the same after every event. `W1GIV_FUZZ_N` sets how many sessions (default 120), `W1GIV_FUZZ_SEED` the first seed. Needs
//! `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use serde_json::{Value, json};

#[path = "support/harness.rs"]
mod harness;
use harness::{root, support};
#[path = "support/wsjtx_ts.rs"]
mod ts;
use ts::same;
#[path = "support/wsjtx_gen.rs"]
mod generate;
use generate::{restarting, scripted, session};
#[path = "support/wsjtx_world.rs"]
mod world;

/// Lines of JSON inside the wire log are compared as JSON.
fn parsed_out(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(out) = v.get_mut("out").and_then(Value::as_array_mut) {
        for x in out {
            if let Some(s) = x.as_str()
                && let Some(at) = s.find('{')
                && let Ok(j) = serde_json::from_str::<Value>(&s[at..])
            {
                *x = json!([&s[..at], j]);
            }
        }
    }
    v
}

#[test]
fn sessions_match_the_typescript_hub() {
    if ts::skip() {
        return;
    }
    let n = ts::count(120);
    // the first session's seed: other seeds side by side make a big run short
    let first: u64 = std::env::var("W1GIV_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let mut events = 0;
    let mut covered = std::collections::BTreeMap::<String, usize>::new();
    // in batches, so a big run does not hold every session at once
    for from in (0..n).step_by(500) {
        // random events, then contacts on the slot clock, now and then a restart
        let all: Vec<_> = (from..n.min(from + 500))
            .map(|i| {
                let seed = i as u64 + first;
                match i % 5 {
                    0 | 2 => session(seed, 220),
                    1 | 3 => scripted(seed, 25),
                    _ => restarting(seed),
                }
            })
            .collect();
        let cases: Vec<Value> = all.iter().map(|(c, _)| c.clone()).collect();
        ts::run(&root(), &support(), &cases, |i, answer| {
            let (case, bytes) = &all[i];
            assert!(answer.is_array(), "session {}: {answer}", from + i + 1);
            let mut w = world::World::new(case);
            for (k, e) in case["events"].as_array().unwrap().iter().enumerate() {
                let mine = w.event(e, bytes[k].as_deref());
                let of_instances = mine
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| k.starts_with("i:"));
                for (_, i) in of_instances {
                    for note in i["notices"].as_array().into_iter().flatten() {
                        if note[2].as_f64() == e["at"].as_f64()
                            && let Some(text) = note[0].as_str()
                        {
                            let shape: String = text
                                .split_whitespace()
                                .filter(|x| !x.chars().any(|c| c.is_ascii_digit() || c == '"'))
                                .collect::<Vec<_>>()
                                .join(" ");
                            *covered.entry(shape).or_default() += 1;
                        }
                    }
                }
                for key in ["enableTx", "txDf", "tickHold", "restartWsjtx"] {
                    if !mine["poll"][key].is_null() {
                        *covered.entry(format!("poll: {key}")).or_default() += 1;
                    }
                }
                if !mine["poll"]["volume"].is_null() {
                    *covered.entry("poll: new drive level".into()).or_default() += 1;
                }
                events += 1;
                let (a, b) = (parsed_out(&mine), parsed_out(&answer[k]));
                assert!(
                    same(&a, &b),
                    "session {} event {k} {e}\nrust: {mine}\nts:   {}",
                    from + i + 1,
                    answer[k]
                );
            }
        });
    }
    eprintln!(
        "{n} sessions, {events} events the same; {} kinds of notice",
        covered.len()
    );
    if std::env::var("W1GIV_FUZZ_SHOW").is_ok() {
        for (k, v) in covered {
            eprintln!("{v:8} {k}");
        }
    }
}
