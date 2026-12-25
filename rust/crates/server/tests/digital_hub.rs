//! The database half of what the WSJT-X hub writes, TypeScript against Rust on two copies of one invented log: saved
//! messages, decodes and transmissions; a logged QSO checked, stamped and logged or held; held QSOs tried again; and
//! the QSOs the log could not take. Also what happens while another program holds the log. Needs `tsx`;
//! `W1GIV_SKIP_CONTRACT=1` skips the comparison on purpose.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use w1giv_core::adif::AdifRecord;
use w1giv_core::jsutil::to_json;
use w1giv_server::Options;
use w1giv_server::digital::view::{Caller, Instance};
use w1giv_server::digital::{self, pending, record, unlogged};
use w1giv_server::state::AppState;

#[path = "support/ts.rs"]
mod ts;
use ts::harness::*;
use ts::*;

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let p = std::env::temp_dir().join(format!("w1giv-hub-{name}-{}", std::process::id()));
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

const STATIONS: &str = "callsign: N0CALL
stations:
  - id: truck
    name: Truck
    grid: DM79
    kind: mobile
    from: 2024-01-01
    dxcc: 291
    state: CO
    county: Sample
    upload: true
    tqsl_location: Truck
";

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn app_of(dir: &Path) -> std::sync::Arc<AppState> {
    AppState::new(&Options {
        env: base_env(dir).into_iter().collect::<HashMap<_, _>>(),
        ts_url: "http://127.0.0.1:9".into(),
        app_root: root(),
    })
}

/// An empty log with every table, made by the TypeScript server.
fn empty_log(dir: &Path) {
    std::fs::write(dir.join("stations.yaml"), STATIONS).unwrap();
    let ok = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("setup-serve.ts"))
        .arg(dir)
        .arg("seed")
        .current_dir(root())
        .env_clear()
        .envs(base_env(dir))
        .output()
        .expect("start tsx");
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

fn ymd_hms(ms: i64) -> (String, String) {
    let s = w1giv_core::log::iso_from_ms(ms);
    (s[..10].replace('-', ""), s[11..19].replace(':', ""))
}

struct Rand(u64);
impl Rand {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % n
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len() as u64) as usize]
    }
}

/// The input of both sides.
fn input(t: i64) -> Value {
    let mut r = Rand(5);
    let calls = [
        "K1ABC",
        "K9ZZ",
        "W1AW/4",
        "<PJ4/K1ABC>",
        "VE3AAA",
        "N0CALL",
        "JA1ZZZ",
    ];
    let bands = ["20m", "40m", "15M", ""];
    let grids = ["EM29", "FN42", "DN70", "RR73", "73", ""];
    let mut messages = vec![];
    for i in 0..600 {
        let call = r.pick(&calls[..6]);
        let message = format!(
            " {} {} {} ",
            r.pick(&["CQ", "n0call", "CQ DX"]),
            call.to_lowercase(),
            r.pick(&grids)
        );
        messages.push(json!({
            "at": t - 3_000_000 + i * 5000 + 1, "band": r.pick(&bands[..3]), "dial": 14_074_000.4, "df": 1500.5,
            "mode": "FT8", "snr": -(r.below(20) as i64) as f64 - 0.5, "message": if i % 97 == 0 { "   ".into() } else { message },
            "call": if i % 11 == 0 { Value::Null } else { json!(call) },
        }));
    }
    let rx: Vec<Value> = (0..400)
        .map(|i| {
            json!({
                "at": t - 400_000 + i * 700, "band": r.pick(&bands), "freq": 14_074_000.5 + i as f64, "mode": "FT8",
                "call": if i % 41 == 0 { "" } else { r.pick(&calls) }, "grid": if i % 3 == 0 { Value::Null } else { json!("EM29") },
                "snr": -7.5, "dt": 0.25,
            })
        })
        .collect();
    let rx_rows = rx
        .iter()
        .filter(|x| x["band"] != "" && x["call"] != "")
        .count();
    let tx: Vec<Value> = (0..300)
        .map(|i| {
            let start = t - 3_000_000 + i * 10_000;
            json!({
                "start": start, "end": if i % 53 == 0 { start } else { start + 12_640 }, "band": r.pick(&bands), "freq": 14_075_200.5,
                "mode": "FT8", "msg": format!("{} N0CALL -12", r.pick(&calls)), "watts": 50, "fwd": if i % 7 == 0 { Value::Null } else { json!(r.below(60) as f64 + 0.37) },
                "swr": 1.3, "swrPeak": 1.5, "alc": Value::Null,
            })
        })
        .collect();
    let tune: Vec<Value> = (0..5)
        .map(|i| json!({ "at": t - i * 1000, "band": "20m", "mode": "FT8", "watts": 25.5, "points": "[{\"df\":1000,\"swr\":1.25}]" }))
        .collect();
    let mut cases = vec![];
    for i in 0..220 {
        let call = r.pick(&calls);
        let at = t - 3_000_000 + r.below(2_900_000) as i64;
        let (date, time) = ymd_hms(at);
        let band = r.pick(&bands[..3]);
        let mut rec = serde_json::Map::new();
        for (k, v) in [
            ("CALL", if i % 37 == 0 { "" } else { call }),
            ("QSO_DATE", if i % 31 == 0 { "" } else { &date }),
            ("TIME_ON", if i % 29 == 0 { &time[..4] } else { &time }),
            ("BAND", band),
            ("MODE", "FT8"),
            ("FREQ", "14.075"),
            (
                "STATION_CALLSIGN",
                if i % 17 == 0 { "K1ABC" } else { "N0CALL" },
            ),
        ] {
            if !v.is_empty() {
                rec.insert(k.into(), json!(v));
            }
        }
        match i % 5 {
            1 => _ = rec.insert("MY_GRIDSQUARE".into(), json!("DM79")),
            2 => _ = rec.insert("MY_GRIDSQUARE".into(), json!("dm79ab12")),
            3 => _ = rec.insert("MY_GRIDSQUARE".into(), json!("EM29")),
            _ => {}
        }
        if i % 9 == 0 {
            rec.insert("GRIDSQUARE".into(), json!("  "));
        }
        if i % 13 == 0 {
            rec.insert("TIME_OFF".into(), json!(ymd_hms(at + 60_000).1));
        }
        let addressed = if i % 3 == 0 {
            json!([{ "call": call.replace(['<', '>'], ""), "band": if i % 6 == 0 { "20M".to_string() } else { band.to_uppercase() }, "at": at - (i % 4) * 400_000, "message": "x" }])
        } else {
            json!([])
        };
        cases.push(json!({
            "rec": rec, "instance": "WSJT-X", "addressed": addressed,
            "watchSince": if i % 7 == 0 { Value::Null } else { json!(at - (i % 3) * 100_000) },
            "hold": if i % 8 == 0 { json!("an invented reason") } else if i % 8 == 1 { json!("") } else { Value::Null },
            "why": r.pick(&["unheard", "await73"]),
        }));
    }
    let unlogged: Vec<Value> = (0..6)
        .map(|i| {
            let (date, time) = ymd_hms(t - 100_000 + i * 1000);
            let mut v = json!({
                "rec": { "CALL": calls[i as usize], "QSO_DATE": date, "TIME_ON": time, "BAND": "20m", "MODE": "FT8", "NAME": "Zoë \u{1F600}", "COMMENT": "" },
                "instance": "WSJT-X", "hold": if i % 2 == 0 { json!("why it is held") } else { Value::Null },
            });
            if i % 4 == 0 {
                v["kind"] = json!("await73");
            }
            v
        })
        .collect();
    json!({
        "messages": messages, "rx": rx, "rxRows": rx_rows, "tx": tx, "tune": tune, "cases": cases,
        "force": [1, 2, 9999, 3], "unlogged": unlogged,
    })
}

fn rec_of(v: &Value) -> AdifRecord {
    serde_json::from_value(v.clone()).unwrap()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// This side, printing what `support/digital-hub-ts.ts` prints.
fn run_rust(dir: &Path, inp: &Value) -> Vec<String> {
    let app = app_of(dir);
    let f = |v: &Value| v.as_f64().unwrap();
    for m in inp["messages"].as_array().unwrap() {
        record::record_message(
            &app,
            record::Message {
                at: f(&m["at"]),
                band: text(&m["band"]),
                dial: f(&m["dial"]),
                df: f(&m["df"]),
                mode: text(&m["mode"]),
                snr: f(&m["snr"]),
                message: text(&m["message"]),
                call: m["call"].as_str().map(str::to_string),
            },
        );
    }
    for r in inp["rx"].as_array().unwrap() {
        record::record_rx(
            &app,
            record::Rx {
                at: f(&r["at"]),
                band: text(&r["band"]),
                freq: f(&r["freq"]),
                mode: text(&r["mode"]),
                call: text(&r["call"]),
                grid: r["grid"].as_str().map(str::to_string),
                snr: f(&r["snr"]),
                dt: f(&r["dt"]),
            },
        );
    }
    for t in inp["tx"].as_array().unwrap() {
        record::record_tx(
            &app,
            record::Tx {
                start: f(&t["start"]),
                end: f(&t["end"]),
                band: text(&t["band"]),
                freq: f(&t["freq"]),
                mode: text(&t["mode"]),
                msg: text(&t["msg"]),
                watts: t["watts"].as_f64(),
                fwd: t["fwd"].as_f64(),
                swr: t["swr"].as_f64(),
                swr_peak: t["swrPeak"].as_f64(),
                alc: t["alc"].as_f64(),
            },
        );
    }
    for t in inp["tune"].as_array().unwrap() {
        record::record_tune(
            &app,
            record::Tune {
                at: f(&t["at"]),
                band: text(&t["band"]),
                mode: text(&t["mode"]),
                watts: f(&t["watts"]),
                points: text(&t["points"]),
            },
        );
    }
    record::flush(&app);
    assert_eq!(record::waiting(&app), (0, 0));

    let mut lines = vec![];
    let mut out = |v: Value| lines.push(to_json(&v).unwrap());
    for c in inp["cases"].as_array().unwrap() {
        let mut rec = rec_of(&c["rec"]);
        let inst = Instance {
            addressed: serde_json::from_value::<Vec<Caller>>(c["addressed"].clone()).unwrap(),
            watch_since: c["watchSince"].as_i64(),
            ..Instance::default()
        };
        let why = pending::unheard(&inst, &rec);
        pending::stamp(&app, now(), &mut rec);
        let power =
            digital::with_log(&app, now(), |cx| Ok(pending::tx_power_used(cx, &rec))).unwrap();
        let held = pending::log_or_hold(
            &app,
            now(),
            &rec,
            c["instance"].as_str().unwrap(),
            c["hold"].as_str(),
            c["why"].as_str().unwrap(),
        );
        assert_eq!(held.kept, None, "the log is free");
        out(json!({
            "unheard": why, "rec": rec, "power": power.map(w1giv_core::jsutil::Num),
            "id": held.id, "error": held.error, "pending": held.pending,
        }));
    }
    for bad in ["x", "null", "[]", ""] {
        rusqlite::Connection::open(&app.db.path)
            .unwrap()
            .execute(
                "INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES ('2025-06-14T18:30:00Z', 'WSJT-X', 'K9BAD', ?, 'no profile', 'profile')",
                [bad],
            )
            .unwrap();
    }
    let list = || pending::pending_list(&app.db.ready().unwrap()).unwrap();
    out(list());
    let until = Instant::now() + Duration::from_secs(20);
    let retried = |id: Option<f64>, force| {
        let r = pending::retry_pending(&app, now(), id, force, until).unwrap();
        json!({ "logged": r.logged, "still": r.still })
    };
    out(retried(None, false));
    for id in inp["force"].as_array().unwrap() {
        out(retried(id.as_f64(), true));
    }
    out(list());

    let db = app.db.path.clone();
    for u in inp["unlogged"].as_array().unwrap() {
        let kept = unlogged::keep(
            &app,
            &db,
            unlogged::Unlogged {
                rec: rec_of(&u["rec"]),
                instance: text(&u["instance"]),
                hold: u["hold"].as_str().map(str::to_string),
                await73: u["kind"] == "await73",
            },
        );
        assert_eq!(kept, Some(dir.join("unlogged.adi")));
    }
    let file = || std::fs::read_to_string(dir.join("unlogged.adi")).ok();
    out(json!({ "count": unlogged::count(&app, &db), "file": file() }));
    for take in [0, 2, 1, 100] {
        let mut left = take;
        let mut seen = vec![];
        unlogged::drain(&app, &db, |u| {
            if left <= 0 {
                return false;
            }
            left -= 1;
            let mut v = json!({ "rec": u.rec, "instance": u.instance, "hold": u.hold });
            if u.await73 {
                v["kind"] = json!("await73");
            }
            seen.push(v);
            true
        });
        out(json!({ "seen": seen, "count": unlogged::count(&app, &db), "file": file() }));
    }
    lines
}

#[test]
fn what_the_hub_writes_matches_typescript() {
    if skipped() {
        return;
    }
    let work = Folder::new("diff");
    let (seeded, ts_dir, rs_dir) = (work.0.join("seed"), work.0.join("ts"), work.0.join("rust"));
    std::fs::create_dir_all(&seeded).unwrap();
    empty_log(&seeded);
    let t = now();
    rusqlite::Connection::open(seeded.join("w1giv.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO state (k, v) VALUES ('station.truck.position', ?)",
            [r#"{"grid":"DM79ab","state":"CO","county":"Sample"}"#],
        )
        .unwrap();
    let inp = input(t);
    for d in [&ts_dir, &rs_dir] {
        std::fs::create_dir_all(d).unwrap();
        for e in std::fs::read_dir(&seeded).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_file() {
                std::fs::copy(e.path(), d.join(e.file_name())).unwrap();
            }
        }
        std::fs::write(d.join("hub.json"), to_json(&inp).unwrap()).unwrap();
    }
    let env: BTreeMap<String, String> = base_env(&ts_dir);
    let out = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("digital-hub-ts.ts"))
        .arg(&ts_dir)
        .current_dir(root())
        .env_clear()
        .envs(&env)
        .output()
        .expect("start tsx");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let theirs: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let ours = run_rust(&rs_dir, &inp);
    assert_eq!(theirs.len(), ours.len(), "answers");
    for (n, (a, b)) in theirs.iter().zip(&ours).enumerate() {
        assert_eq!(mask(a), mask(b), "answer {n}");
    }
    let all = ours.join("\n");
    for needle in [
        "WSJT-X sent no QSO time",
        "was not receiving",
        "Never decoded",
        "\"unheard\":null",
        "an invented reason",
        "\"MY_STATE\":\"CO\"",
        "\"MY_CNTY\":\"CO,Sample\"",
        "\"GRIDSQUARE\":\"EM29\"",
        "\"power\":",
        "\"logged\":1",
    ] {
        assert!(all.contains(needle), "nothing showed {needle}");
    }
    assert!(
        ours.iter()
            .any(|l| l.contains("\"power\":") && !l.contains("\"power\":null")),
        "no power was worked out"
    );
    compare_dbs(
        &ts_dir.join("w1giv.sqlite"),
        &rs_dir.join("w1giv.sqlite"),
        &[],
    )
    .unwrap();
}
