//! The Digital page's advice, TypeScript against Rust, on two copies of one invented log (`support/digital-seed.ts`):
//! the same questions (the live WSJT-X link given as plain values), the same moment for each, and every answer must be
//! the same text, then every table. A second part asks both servers over HTTP for the routes that only read or write
//! the log. Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use w1giv_core::jsutil::to_json;
use w1giv_server::digital::view::View;
use w1giv_server::digital::{self, advice, strip::Taken};
use w1giv_server::state::AppState;
use w1giv_server::{Options, serve};

#[path = "support/ts.rs"]
mod ts;
use ts::harness::*;
use ts::*;

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

/// A folder of this test's own, removed when it goes.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let p = std::env::temp_dir().join(format!("w1giv-digital-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Folder(p)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_file() {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

fn tsx(script: &str, args: &[&str], env: &BTreeMap<String, String>) -> Vec<u8> {
    let out = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join(script))
        .args(args)
        .current_dir(root())
        .env_clear()
        .envs(env)
        .output()
        .expect("start tsx");
    assert!(
        out.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn seed(dir: &Path, messages: usize) {
    tsx(
        "digital-seed.ts",
        &[dir.to_str().unwrap(), &messages.to_string()],
        &base_env(dir),
    );
}

fn app_of(dir: &Path) -> std::sync::Arc<AppState> {
    AppState::new(&Options {
        env: base_env(dir).into_iter().collect::<HashMap<_, _>>(),
        ts_url: "http://127.0.0.1:9".into(),
        app_root: root(),
    })
}

/// One question to this side, as `support/digital-ts.ts` asks it.
fn ask_rust(app: &AppState, o: &Value, ts_quiet: &Value) -> Value {
    let now = o["now"].as_i64().unwrap();
    let view = View {
        instance: serde_json::from_value(o["instance"].clone()).unwrap(),
        held: o["held"].as_bool().unwrap_or(false),
        boost_active: o["boost"].as_bool().unwrap_or(false),
        rig: serde_json::from_value(o["rig"].clone()).unwrap(),
        quiet: ts_quiet.clone(),
        latest: None,
    };
    let inst = view.instance.as_ref();
    let mut adif: Vec<String> = vec![];
    digital::with_log(app, now, |cx| {
        Ok(match o["op"].as_str().unwrap() {
            "advice" => {
                let only = advice::only_of(o["need"].as_str().unwrap_or(""));
                json!({ "quiet": view.quiet, "answer": advice::advice(cx, &view, &only)? })
            }
            "review" => {
                let days = advice::days_of(o["days"].as_str());
                json!({ "answer": advice::review(cx, inst, days)? })
            }
            "log" => {
                let out = strip::log_by_hand(cx, inst, o["call"].as_str().unwrap(), |a| {
                    adif.push(a.to_string());
                    Some(Taken {
                        id: Some(4242),
                        error: None,
                    })
                })?;
                match out {
                    Ok(id) => json!({ "answer": { "id": id }, "adif": adif }),
                    Err(e) => json!({ "refused": e.status, "error": e.message, "adif": adif }),
                }
            }
            _ => {
                let done = advice::log_finished(cx, inst, |a| {
                    adif.push(a.to_string());
                    Some(Taken {
                        id: Some(4242),
                        error: None,
                    })
                });
                if let Some(e) = done.failed {
                    return Err(e);
                }
                let done = done.done;
                json!({
                    "answer": done.iter().map(|d| &d.call).collect::<Vec<_>>(),
                    "notes": done.iter().map(|d| &d.note).collect::<Vec<_>>(),
                    "adif": adif,
                })
            }
        })
    })
    .unwrap_or_else(|e| panic!("{e}: {o}"))
}
use digital::strip;

fn around(a: &str, b: &str) -> String {
    let at = a
        .bytes()
        .zip(b.bytes())
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let cut = |s: &str| {
        String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(200)..s.len().min(at + 200)])
            .into_owned()
    };
    format!("differs at byte {at}\n  ts   {}\n  rust {}", cut(a), cut(b))
}

#[test]
fn advice_review_and_logging_match_typescript() {
    if skipped() {
        return;
    }
    let work = Folder::new("diff");
    let (seeded, ts_dir, rs_dir) = (work.0.join("seed"), work.0.join("ts"), work.0.join("rust"));
    seed(&seeded, 40_000);
    copy(&seeded, &ts_dir);
    copy(&seeded, &rs_dir);
    let out = tsx(
        "digital-ts.ts",
        &[ts_dir.to_str().unwrap()],
        &base_env(&ts_dir),
    );
    let lines: Vec<String> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let ops: Value =
        serde_json::from_slice(&std::fs::read(rs_dir.join("ops.json")).unwrap()).unwrap();
    let ops = ops["ops"].as_array().unwrap();
    assert_eq!(lines.len(), ops.len(), "answers");

    // the rig the TypeScript script adds
    rusqlite::Connection::open(rs_dir.join("w1giv.sqlite"))
        .unwrap()
        .execute_batch("DELETE FROM rigs_rigs; INSERT INTO rigs_rigs (name, active, created_at, updated_at) VALUES ('Sample', 1, '2026-01-01', '2026-01-01')")
        .unwrap();
    let app = app_of(&rs_dir);
    let mut failures = vec![];
    for (n, (o, line)) in ops.iter().zip(&lines).enumerate() {
        let ts: Value = serde_json::from_str(line).unwrap();
        let ours = to_json(&ask_rust(&app, o, &ts["quiet"])).unwrap();
        if ours != *line {
            failures.push(format!(
                "question {n} ({}): {}",
                o["op"],
                around(line, &ours)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ\n{}",
        failures.len(),
        ops.len(),
        failures[..failures.len().min(6)].join("\n")
    );
    // when the old tries were marked: the TypeScript reads the real clock there
    for dir in [&ts_dir, &rs_dir] {
        let done = rusqlite::Connection::open(dir.join("w1giv.sqlite"))
            .unwrap()
            .execute("UPDATE state SET v = 'marked' WHERE k = 'tries.tails'", [])
            .unwrap();
        assert_eq!(done, 1);
    }
    compare_dbs(
        &ts_dir.join("w1giv.sqlite"),
        &rs_dir.join("w1giv.sqlite"),
        &[],
    )
    .unwrap();
    // the questions were worth asking
    let all = lines.join("\n");
    for needle in [
        "\"stage\":\"cq\"",
        "\"stage\":\"calling\"",
        "\"stage\":\"answered\"",
        "\"stage\":\"reports\"",
        "\"stage\":\"rogers\"",
        "\"stage\":\"done\"",
        "\"stage\":\"stalled\"",
        "\"outcome\":\"worked\"",
        "\"outcome\":\"no-answer\"",
        "\"tier\":\"must\"",
        "\"tier\":\"skip\"",
        "\"chance\":{",
        "\"power\":{",
        "\"best\":{",
        "\"rescue\":{",
        "\"refused\":409",
        "\"refused\":422",
        "\"answer\":{\"id\":4242}",
        "but WSJT-X did not log the contact",
    ] {
        assert!(all.contains(needle), "no question showed {needle}");
    }
    let c = rusqlite::Connection::open(rs_dir.join("w1giv.sqlite")).unwrap();
    let kinds = |sql: &str| -> Vec<String> {
        let mut st = c.prepare(sql).unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        kinds("SELECT DISTINCT cause FROM digital_tries ORDER BY cause"),
        ["busy", "faded", "not-copied", "unknown", "you"]
    );
    assert_eq!(
        kinds("SELECT DISTINCT outcome FROM digital_tries ORDER BY outcome"),
        ["lost", "no-answer", "worked"]
    );
    let learned: i64 = c
        .query_row("SELECT COUNT(*) FROM digital_chances", [], |r| r.get(0))
        .unwrap();
    assert!(learned > 300, "{learned} calls learned from");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_routes_match_typescript_over_http() {
    if skipped() {
        return;
    }
    let work = Folder::new("http");
    let seeded = work.0.join("seed");
    seed(&seeded, 30_000);
    // held QSOs of each kind, some the profiles take and some they do not
    {
        let c = rusqlite::Connection::open(seeded.join("w1giv.sqlite")).unwrap();
        let add = |call: &str, date: &str, mine: &str, kind: &str| {
            let adif = to_json(&json!({
                "CALL": call, "QSO_DATE": date, "TIME_ON": "170000", "BAND": "20m", "MODE": "FT8",
                "STATION_CALLSIGN": "N0CALL", "MY_GRIDSQUARE": mine, "GRIDSQUARE": "EM29",
            }))
            .unwrap();
            c.execute(
                "INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES ('2026-06-15T17:01:00.000Z', 'WSJT-X', ?, ?, 'invented reason', ?)",
                [call, &adif, kind],
            )
            .unwrap();
        };
        add("K1AAA", "20260615", "DM79wa", "profile");
        add("K1BBB", "20260615", "AA00", "profile");
        add("K1CCC", "20260615", "DM79wa", "unheard");
        add("K1DDD", "20260615", "DM79wa", "await73");
        add("K1EEE", "20210615", "DM79wa", "profile");
    }
    let (ts_dir, behind) = (work.0.join("ts"), work.0.join("rust"));
    copy(&seeded, &ts_dir);
    copy(&seeded, &behind);
    let ts = run_ts(&ts_dir, "serve", &base_env(&ts_dir));
    let other = run_ts(&behind, "serve", &base_env(&behind));
    let (addr, task) = serve(
        &Options {
            env: base_env(&behind).into_iter().collect(),
            ts_url: format!("http://127.0.0.1:{}", other.port),
            app_root: root(),
        },
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let _server = Server(task);
    let client = reqwest::Client::new();

    let mut failures = vec![];
    let mut calls: Vec<String> = {
        let c = rusqlite::Connection::open(seeded.join("w1giv.sqlite")).unwrap();
        let mut st = c
            .prepare("SELECT call FROM digital_messages WHERE call IS NOT NULL GROUP BY call ORDER BY COUNT(*) DESC, call LIMIT 25")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    calls.extend(
        [
            "",
            "n0call",
            "w1aw%2F4",
            "CQ",
            "CQ+DX",
            "RR73",
            "%25",
            "_",
            "%5C",
            "EM29",
            "+",
            "ZZ9ZZ",
            "73",
            "%C3%A9",
            "-1",
            "A+VERY+LONG+TEXT+THAT+GOES+ON+AND+ON+PAST+FORTY",
        ]
        .map(String::from),
    );
    let mut gets = vec!["/api/digital/messages".to_string()];
    for (i, q) in calls.iter().enumerate() {
        let limit = [
            "",
            "&limit=1",
            "&limit=3.9",
            "&limit=5000",
            "&limit=x",
            "&limit=-4",
            "&limit=50",
        ];
        gets.push(format!(
            "/api/digital/messages?q={q}{}",
            limit[i % limit.len()]
        ));
    }
    gets.push("/api/wsjtx/pending".into());
    for path in &gets {
        let a = ask(&client, ts.port, "GET", path, &[], None).await;
        let b = ask(&client, addr.port(), "GET", path, &[], None).await;
        if a.status != b.status || a.body != b.body {
            failures.push(format!(
                "GET {path}: {} {}\n{}",
                a.status,
                b.status,
                around(&a.body, &b.body)
            ));
        }
    }
    let posts = [
        ("/api/wsjtx/pending/log", "{}"),
        ("/api/wsjtx/pending/log", "{\"id\":0}"),
        ("/api/wsjtx/pending/log", "{\"id\":1.5}"),
        ("/api/wsjtx/pending/log", "{\"id\":\"x\"}"),
        ("/api/wsjtx/pending/log", "{\"id\":999}"),
        ("/api/wsjtx/pending/log", "{\"id\":2}"),
        ("/api/wsjtx/pending/log", "[1]"),
        ("/api/wsjtx/pending/log", "not json"),
        ("/api/wsjtx/pending/retry", "{\"id\":\"x\"}"),
        ("/api/wsjtx/pending/retry", "{\"id\":3}"),
        ("/api/wsjtx/pending/retry", "{}"),
        ("/api/wsjtx/pending/retry", "7"),
        ("/api/wsjtx/pending/log", "{\"id\":\"3\"}"),
        ("/api/wsjtx/pending/log", "{\"id\":[4]}"),
        ("/api/wsjtx/pending/log", "{\"id\":true}"),
    ];
    for (path, body) in posts {
        let a = ask(&client, ts.port, "POST", path, &CHANGE, Some(body)).await;
        let b = ask(&client, addr.port(), "POST", path, &CHANGE, Some(body)).await;
        if a.status != b.status || mask(&a.body) != mask(&b.body) {
            failures.push(format!(
                "POST {path} {body}: {} {} {} {}",
                a.status, a.body, b.status, b.body
            ));
        }
        let a = ask(&client, ts.port, "GET", "/api/wsjtx/pending", &[], None).await;
        let b = ask(&client, addr.port(), "GET", "/api/wsjtx/pending", &[], None).await;
        assert_eq!(mask(&a.body), mask(&b.body), "the list after {path} {body}");
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures[..failures.len().min(8)].join("\n")
    );
    compare_dbs(&ts.db, &other.db, &[]).unwrap();

    // with the TypeScript server behind gone, what Rust answers itself still does
    drop(other);
    for path in &gets {
        let a = ask(&client, ts.port, "GET", path, &[], None).await;
        let b = ask(&client, addr.port(), "GET", path, &[], None).await;
        assert_eq!(b.status, 200, "{path}");
        assert_eq!(mask(&a.body), mask(&b.body), "{path}");
    }
    let b = ask(
        &client,
        addr.port(),
        "GET",
        "/api/digital/advice",
        &[],
        None,
    )
    .await;
    assert_eq!(b.status, 502, "advice needs the live link: it is passed on");
}
