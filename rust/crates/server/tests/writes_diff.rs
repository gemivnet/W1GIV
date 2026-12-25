//! The differential test of the log's write model: the same long, seeded sequence of operations (imports, contacts
//! with near-duplicates, LoTW records, edits, deletes, busted marks, restores, undone imports, entries from the form,
//! state changes) goes through the TypeScript `Log` (`tests/support/diff-runner.ts`, one `tsx` process) and through
//! `w1giv_server::log` on two copies of one invented database. After every step every table is compared, row by row
//! (a hash per table; on a difference the first differing row is printed).
//!
//!   cargo test -p w1giv-server --test writes_diff                 4000 operations, seed 1
//!   W1GIV_DIFF_OPS=20000 W1GIV_DIFF_SEED=7 cargo test -p w1giv-server --test writes_diff
//!
//! Needs `tsx` (the repository's node_modules); `W1GIV_SKIP_CONTRACT=1` skips it on purpose (nothing is proven then).

use rusqlite::types::ValueRef;
use rusqlite::{Connection, params_from_iter, types::Value as Sql};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use w1giv_core::adif::{AdifRecord, write_adif};
use w1giv_core::config::{Station, parse_stations};
use w1giv_core::log::{iso_from_ms, iso_from_ms_z};
use w1giv_core::records::{Row as RecRow, qrz_adif, qrz_fields, sha1_hex};
use w1giv_server::entry::check_entry;
use w1giv_server::importer::{UndoError, import_adif, undo_import};
use w1giv_server::log::{AddOpts, Log, LogError, QrzPatch, QsoEdit, qrz_from_of};

/// The time zone of the ordinary run; `run_diff` takes any other value as written in `TZ` ("UNSET": none is set).
const TZ: &str = "America/Denver";
const BASE_MS: i64 = 1_721_044_800_000; // 2024-07-15T12:00:00Z

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

// ── the TypeScript side ───────────────────────────────────────────────────────────────────────────────────────────

struct Ts {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    tables: Vec<String>,
    b: PathBuf,
}

impl Drop for Ts {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

impl Ts {
    fn start(work: &Path, tz: &str) -> Ts {
        use std::os::unix::process::CommandExt;
        let root = repo_root();
        let tsx = root.join("node_modules/.bin/tsx");
        assert!(
            tsx.exists(),
            "tsx not found at {}: run `yarn install`, or set W1GIV_SKIP_CONTRACT=1",
            tsx.display()
        );
        let mut child = Command::new(tsx)
            .arg(root.join("rust/crates/server/tests/support/diff-runner.ts"))
            .arg(work)
            .current_dir(&root)
            .env("W1GIV_DIFF_TZ", tz)
            .env_remove("TZ")
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start tsx");
        let stdin = child.stdin.take().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("the runner printed {line:?}: {e}"));
        let tables = v["tables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap().to_string())
            .collect();
        Ts {
            child,
            stdin,
            out,
            tables,
            b: v["b"].as_str().unwrap().into(),
        }
    }

    fn call(&mut self, op: &Value) -> Value {
        // Node's readline also breaks a line at U+2028 and U+2029: send them as JSON escapes
        let text = serde_json::to_string(op)
            .unwrap()
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        writeln!(self.stdin, "{text}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        let n = self.out.read_line(&mut line).unwrap();
        assert!(
            n > 0,
            "the TypeScript runner stopped (see its error above) on {op}"
        );
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("the runner printed {line:?}: {e}"))
    }
}

// ── the Rust side ─────────────────────────────────────────────────────────────────────────────────────────────────

fn rec_of(v: &Value) -> AdifRecord {
    v.as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn edit_of(v: &Value) -> QsoEdit {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    QsoEdit {
        call: s("call"),
        band: s("band"),
        mode: s("mode"),
        submode: s("submode"),
        freq: s("freq"),
        time: s("time"),
        rst_sent: s("rstSent"),
        rst_rcvd: s("rstRcvd"),
        grid: s("grid"),
        name: s("name"),
        qth: s("qth"),
        comment: s("comment"),
        notes: s("notes"),
        state: s("state"),
        power: s("power"),
        rig: s("rig"),
        antenna: s("antenna"),
        lose_confirmation: v.get("loseConfirmation") == Some(&Value::Bool(true)),
    }
}

fn fail(e: &LogError) -> Value {
    let kind = match e {
        LogError::LosesConfirmation(_) => "loses",
        LogError::Conflict(_) => "conflict",
        LogError::Unsupported => "unsupported",
        LogError::Other(_) => "other",
    };
    json!({ "err": e.message(), "kind": kind })
}

fn sql_arg(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Number(n) => n
            .as_i64()
            .map(Sql::Integer)
            .unwrap_or_else(|| Sql::Real(n.as_f64().unwrap())),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

fn apply(c: &Connection, stations: &[Station], tz: Option<&str>, op: &Value) -> Value {
    let now = op["now"].as_i64().unwrap();
    let log = Log::new(c, stations, tz, now, qrz_from_of(Some("2024-06-01")));
    let id = op["id"].as_i64().unwrap_or(0);
    let expect = |log: &Log| -> Result<(), LogError> {
        match op.get("expect").filter(|e| e.is_object()) {
            Some(e) => log.expect(id, e.get("call"), e.get("updated")),
            None => Ok(()),
        }
    };
    let r: Result<Value, LogError> = (|| match op["t"].as_str().unwrap() {
        "import" => import_adif(
            &log,
            op["adif"].as_str().unwrap().as_bytes(),
            op["source"].as_str().unwrap(),
        ),
        "add" => Ok(log
            .add_qso(
                &rec_of(&op["rec"]),
                op["source"].as_str().unwrap(),
                AddOpts {
                    lotw_status: op["lotwStatus"].as_str(),
                    no_merge: op["noMerge"] == Value::Bool(true),
                },
            )?
            .map(|a| {
                let mut m = Map::new();
                m.insert("id".into(), json!(a.id));
                m.insert("created".into(), json!(a.created));
                if let Some(f) = a.filled {
                    m.insert("filled".into(), json!(f));
                }
                m.insert("station".into(), json!(a.station));
                Value::Object(m)
            })
            .unwrap_or(Value::Null)),
        "lotw" => Ok(log
            .apply_lotw_record(&rec_of(&op["rec"]))?
            .map(|(created, new_qsl)| json!({ "created": created, "newQsl": new_qsl }))
            .unwrap_or(Value::Null)),
        "edit" => {
            expect(&log)?;
            let (nid, busted) = log.edit_qso(id, &edit_of(&op["edit"]))?;
            Ok(match busted {
                Some(b) => json!({ "id": nid, "busted": b }),
                None => json!({ "id": nid }),
            })
        }
        "delete" => {
            expect(&log)?;
            let (deleted, busted, undo) = log.delete_qso(id)?;
            Ok(match undo {
                Some(u) => json!({ "deleted": deleted, "busted": busted, "undo": u }),
                None => json!({ "deleted": deleted, "busted": busted }),
            })
        }
        "unbust" => log.unbust(id).map(|_| json!({ "ok": true })),
        "restore" => log
            .restore_qso(op["event"].as_i64().unwrap())
            .map(|id| json!({ "id": id })),
        "undo" => undo_import(&log, id).map_err(|e| match e {
            UndoError::Busy(m) => LogError::Conflict(format!("busy:{m}")),
            UndoError::Other(m) => LogError::Other(m),
        }),
        "refresh" => Ok(json!({ "changed": log.qrz_refresh(None)? })),
        "reassign" => {
            let (changed, held) = log.reassign()?;
            Ok(json!({ "changed": changed, "last": { "changed": changed, "held": held } }))
        }
        "lotwwins" => Ok(json!({ "n": log.lotw_wins()? })),
        "setqrz" => {
            let p = &op["patch"];
            let some = |k: &str| p.get(k).and_then(Value::as_str).map(String::from);
            // a key present as null is "empty it"; absent is "leave it"
            let nullable = |k: &str| p.get(k).map(|v| v.as_str().map(String::from));
            log.set_qrz(
                id,
                &QrzPatch {
                    status: some("status").unwrap(),
                    logid: nullable("logid"),
                    uploaded_at: some("uploadedAt"),
                    confirmed_at: nullable("confirmedAt"),
                    error: nullable("error"),
                    hash: some("hash"),
                },
            )?;
            Ok(json!({ "ok": true }))
        }
        "attempted" => {
            let ids: Vec<i64> = op["ids"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_i64)
                .collect();
            log.mark_attempted(&ids)?;
            Ok(json!({ "ok": true }))
        }
        "requeue" => Ok(json!({ "n": log.requeue_stuck(op["hours"].as_i64().unwrap())? })),
        "sql" => {
            for s in op["stmts"].as_array().unwrap() {
                let args: Vec<Sql> = s[1].as_array().unwrap().iter().map(sql_arg).collect();
                c.execute(s[0].as_str().unwrap(), params_from_iter(args.iter()))?;
            }
            Ok(json!({ "ok": true }))
        }
        "qrzsent" => {
            let Some(r) = log.qso(id)? else {
                return Ok(json!({ "ok": false }));
            };
            let Some(st) = log.station(&r.station) else {
                return Ok(json!({ "ok": false }));
            };
            let rec = qrz_fields(
                &RecRow {
                    fields: &r.fields,
                    defaults: &r.defaults,
                    band: &r.band,
                    mode: &r.mode,
                    call: &r.call,
                },
                &log.qrz_call(st),
            )
            .unwrap();
            let hash = sha1_hex(&qrz_adif(&rec));
            c.execute(
                "UPDATE qsos SET qrz_status = 'uploaded', qrz_logid = ?, qrz_hash = ?, qrz_uploaded_at = '2024-07-15T00:00:00.000Z' WHERE id = ?",
                rusqlite::params![op["logid"].as_str().unwrap(), hash, id],
            )?;
            Ok(json!({ "ok": true, "hash": hash }))
        }
        "entry" => {
            let e = &op["e"];
            let r = check_entry(&log, e)?;
            let mut m = Map::new();
            m.insert("problems".into(), json!(r.problems));
            m.insert("warnings".into(), json!(r.warnings));
            m.insert("rec".into(), serde_json::to_value(&r.rec).unwrap());
            m.insert(
                "station".into(),
                r.station.map(|s| json!(s.id)).unwrap_or(Value::Null),
            );
            m.insert(
                "choices".into(),
                json!(r.choices.iter().map(|s| &s.id).collect::<Vec<_>>()),
            );
            m.insert(
                "duplicates".into(),
                json!(r.duplicates.iter().map(|d| d.id).collect::<Vec<_>>()),
            );
            let when_now = w1giv_server::entry::t(e, "when").to_lowercase() == "now";
            if op["save"] == Value::Bool(true)
                && r.problems.is_empty()
                && let Some(st) = r.station
                && e.get("station")
                    .is_none_or(|s| s == &Value::Null || s == &json!(st.id) || s == &json!(""))
                && (r.duplicates.is_empty() || e.get("duplicateOk") == Some(&Value::Bool(true)))
            {
                let a = log.add_qso(
                    &r.rec,
                    if when_now { "operate" } else { "manual" },
                    AddOpts {
                        lotw_status: None,
                        no_merge: true,
                    },
                )?;
                m.insert(
                    "saved".into(),
                    a.map(|a| json!({ "id": a.id, "station": a.station }))
                        .unwrap_or(Value::Null),
                );
            }
            Ok(Value::Object(m))
        }
        t => panic!("unknown op {t}"),
    })();
    r.unwrap_or_else(|e| fail(&e))
}

fn canon(table: &str, col: &str, v: ValueRef<'_>) -> String {
    if table == "qrz_deletes" && col == "at" {
        return "M".into();
    }
    match v {
        ValueRef::Null | ValueRef::Blob(_) => "N".into(),
        ValueRef::Integer(i) => format!("i{i}"),
        // JavaScript has one number type: a whole REAL reads back as an integer
        ValueRef::Real(f) if f == f.trunc() && f.abs() < 9e15 => format!("i{}", f as i64),
        ValueRef::Real(f) => format!("r{}", w1giv_core::jsutil::number_to_string(f)),
        ValueRef::Text(t) => format!("s{}:{}", t.len(), String::from_utf8_lossy(t)),
    }
}

fn rows_of(c: &Connection, t: &str) -> Vec<String> {
    let pk: Vec<String> = c
        .prepare(&format!("PRAGMA table_info(\"{t}\")"))
        .unwrap()
        .query_map([], |r| {
            Ok((r.get::<_, i64>("pk")?, r.get::<_, String>("name")?))
        })
        .unwrap()
        .filter_map(Result::ok)
        .filter(|(p, _)| *p > 0)
        .map(|(_, n)| format!("\"{n}\""))
        .collect();
    let without: bool = c
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE name = ? AND sql LIKE '%WITHOUT ROWID%'",
            [t],
            |_| Ok(()),
        )
        .is_ok();
    let order = if without && !pk.is_empty() {
        pk.join(", ")
    } else {
        "rowid".into()
    };
    let mut st = c
        .prepare(&format!("SELECT * FROM \"{t}\" ORDER BY {order}"))
        .unwrap();
    let names: Vec<String> = st.column_names().map(String::from).collect();
    let mut rows = st.query([]).unwrap();
    let mut out = vec![];
    while let Some(r) = rows.next().unwrap() {
        out.push(
            names
                .iter()
                .enumerate()
                .map(|(i, n)| canon(t, n, r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|"),
        );
    }
    out
}

fn summary(c: &Connection, tables: &[String]) -> BTreeMap<String, (i64, String)> {
    tables
        .iter()
        .map(|t| {
            let r = rows_of(c, t);
            (t.clone(), (r.len() as i64, sha1_hex(&r.join("\n"))))
        })
        .collect()
}

// ── the operations ────────────────────────────────────────────────────────────────────────────────────────────────

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n.max(1)
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
    fn pick<'a, T>(&mut self, a: &'a [T]) -> &'a T {
        &a[self.below(a.len())]
    }
}

const CALLS: [&str; 14] = [
    "K1ABC",
    "K1ABD",
    "W9XYZ",
    "N2NEW",
    "VE3NNN",
    "DL1AAA",
    "JA1BBB",
    "G4CCC",
    "K1ABC/P",
    "W7QQQ/M",
    "N0CALL",
    "N0CALL/P",
    "K1CLB",
    "VP2E/K1ABC",
];
const BANDS: [(&str, &str); 10] = [
    ("20M", "14.074"),
    ("40M", "7.074"),
    ("80M", "3.573"),
    ("15M", "21.074"),
    ("17M", "18.100"),
    ("2M", "146.520"),
    ("70CM", "446.000"),
    ("60M", "5.357"),
    ("10M", "28.074"),
    ("30M", "10.136"),
];
const MODES: [(&str, &str); 14] = [
    ("FT8", ""),
    ("FT8", ""),
    ("FT4", ""),
    ("MFSK", "FT4"),
    ("SSB", ""),
    ("SSB", "USB"),
    ("USB", ""),
    ("LSB", ""),
    ("CW", ""),
    ("RTTY", ""),
    ("FM", ""),
    ("PSK", "PSK31"),
    ("DIGITALVOICE", "DMR"),
    ("SSTV", ""),
];
const MY_GRIDS: [&str; 10] = [
    "DM79wa", "DM79", "DM79ab", "FN42aa", "FN42", "CN87aa", "DN70pr", "EM12aa", "DM79ma", "DM78xx",
];
const MY_CALLS: [&str; 6] = ["N0CALL", "N0CALL", "N0CALL/P", "N0CALL/M", "K1CLB", "W9ZZZ"];
const DAYS: [&str; 12] = [
    "2023-12-31",
    "2024-01-01",
    "2024-02-01",
    "2024-02-28",
    "2024-02-29",
    "2024-03-01",
    "2024-06-20",
    "2024-06-23",
    "2024-06-24",
    "2024-07-01",
    "2024-07-10",
    "2024-07-11",
];

/// Text of the kinds that cut a character in two or count it differently in UTF-16 and UTF-8.
fn odd(r: &mut Rng, v: &str) -> String {
    match r.below(12) {
        0 => format!("{v}é"),
        1 => format!("é{v}"),
        2 => "1é".into(),
        3 => "7½".into(),
        4 => "€14".into(),
        5 => format!("{v}😀"),
        6 => {
            let first = v.chars().next().map(String::from).unwrap_or_default();
            format!("{first}\u{85}{}", &v[first.len()..])
        }
        7 => format!("\u{a0}{v}\u{feff}"),
        8 => format!("{v}ß İ ǅ"),
        9 => format!("😀{v}"),
        10 => v.to_uppercase() + "\u{2028}",
        _ => format!("{v}\u{85}"),
    }
}

/// Non-ASCII text in some of the fields of a map (any field: a frequency, a call, a name, a power, a time).
fn sprinkle(r: &mut Rng, m: &mut Map<String, Value>, p: f64) {
    let keys: Vec<String> = m.keys().cloned().collect();
    for k in keys {
        if r.chance(p)
            && let Some(Value::String(v)) = m.get(&k).cloned()
        {
            let o = odd(r, &v);
            m.insert(k, json!(o));
        }
    }
}

/// JSON numbers where the form sends text, of every size and shape JSON allows.
fn numbers(r: &mut Rng, m: &mut Map<String, Value>, p: f64) {
    const TEXTS: [&str; 18] = [
        "14.074",
        "5",
        "59",
        "0",
        "-0",
        "0.1",
        "1e21",
        "1e-7",
        "1.5e300",
        "5e-324",
        "1.7976931348623157e308",
        "9007199254740993",
        "123456789012345680000",
        "18446744073709551615",
        "-9223372036854775808",
        "2000.5",
        "100",
        "2.2250738585072014e-308",
    ];
    for k in [
        "freq", "power", "rstSent", "name", "comment", "call", "band", "mode", "grid", "state",
        "qth", "rig", "antenna", "myGrid", "when",
    ] {
        if m.contains_key(k) && r.chance(p) {
            let t = *r.pick(&TEXTS);
            m.insert(k.into(), serde_json::from_str(t).unwrap());
        }
    }
}

fn chrono_ms(day: &str) -> i64 {
    w1giv_core::adif::iso_ms(&format!("{day}T00:00:00Z")).unwrap()
}

fn adif_when(ms: i64, short: bool) -> (String, String) {
    let iso = iso_from_ms(ms);
    let time = iso[11..19].replace(':', "");
    (
        iso[..10].replace('-', ""),
        if short { time[..4].to_string() } else { time },
    )
}

fn random_ms(r: &mut Rng) -> i64 {
    let day_ms = if r.chance(0.4) {
        chrono_ms(r.pick(&DAYS))
    } else {
        chrono_ms("2023-11-20") + (r.below(250) as i64) * 86_400_000
    };
    // around the local midnight (06:00 or 07:00 UTC) now and then
    let sec = if r.chance(0.2) {
        6 * 3600 + 3000 + r.below(900) as i64
    } else if r.chance(0.2) {
        23 * 3600 + 3000 + r.below(600) as i64
    } else {
        r.below(86_400) as i64
    };
    day_ms + sec * 1000
}

fn fresh(r: &mut Rng) -> Map<String, Value> {
    let mut m = Map::new();
    let mut put = |k: &str, v: &str| {
        m.insert(k.to_string(), json!(v));
    };
    let (band, freq) = *r.pick(&BANDS);
    let (mode, sub) = *r.pick(&MODES);
    let ms = random_ms(r);
    let (d, t) = adif_when(ms, r.chance(0.1));
    put("CALL", r.pick(&CALLS));
    put("QSO_DATE", &d);
    put("TIME_ON", &t);
    let has_band = !r.chance(0.15);
    if has_band {
        put("BAND", band);
    }
    if r.chance(0.8) || !has_band {
        put("FREQ", freq);
    }
    put("MODE", mode);
    if !sub.is_empty() {
        put("SUBMODE", sub);
    }
    if r.chance(0.5) {
        put("RST_SENT", "59");
        put("RST_RCVD", "57");
    }
    if r.chance(0.4) {
        put("NAME", if r.chance(0.2) { "Zoë Ünal" } else { "Pat" });
    }
    if r.chance(0.3) {
        put("GRIDSQUARE", r.pick(&["DM78", "DN70pr", "JO62", "PM95"]));
    }
    if r.chance(0.3) {
        put("STATE", r.pick(&["CO", "TX", "ON", "CA"]));
    }
    if r.chance(0.2) {
        put("DXCC", r.pick(&["291", "1", "230", "339"]));
    }
    if r.chance(0.7) {
        put("MY_GRIDSQUARE", r.pick(&MY_GRIDS));
    }
    if r.chance(0.7) {
        put("STATION_CALLSIGN", r.pick(&MY_CALLS));
    }
    if r.chance(0.1) {
        put("MY_RIG", "Some Rig");
    }
    if r.chance(0.1) {
        put("MY_ANTENNA", "Beam");
    }
    if r.chance(0.05) {
        put("APP_LOTW_MODEGROUP", r.pick(&["DATA", "PHONE", "CW"]));
    }
    if r.chance(0.04) {
        put("APP_W1GIV_BUSTED", "Y");
    }
    if r.chance(0.03) {
        put("TX_PWR", "5");
    }
    // digit-only field names are array indexes in JavaScript: they come first, by number, whatever they are sorted as
    if r.chance(0.06) {
        for k in ["9", "10", "007", "4294967295", "4294967294", "0", "1e3"] {
            if r.chance(0.4) {
                put(k, "x");
            }
        }
    }
    if r.chance(0.12) {
        sprinkle(r, &mut m, 0.25);
    }
    m
}

fn ids(c: &Connection) -> Vec<i64> {
    c.prepare("SELECT id FROM qsos ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(Result::ok)
        .collect()
}

fn row(c: &Connection, id: i64) -> Option<(Map<String, Value>, String, String, String)> {
    c.query_row(
        "SELECT fields, ts, call, updated_at FROM qsos WHERE id = ?",
        [id],
        |r| {
            let f: String = r.get(0)?;
            let m: Map<String, Value> = serde_json::from_str(&f).unwrap_or_default();
            Ok((m, r.get(1)?, r.get(2)?, r.get(3)?))
        },
    )
    .ok()
}

fn pick_id(r: &mut Rng, c: &Connection) -> i64 {
    let all = ids(c);
    if all.is_empty() || r.chance(0.03) {
        return 1_000_000 + r.below(5) as i64;
    }
    // recent ones more often
    if r.chance(0.5) && all.len() > 20 {
        all[all.len() - 1 - r.below(20)]
    } else {
        *r.pick(&all)
    }
}

/// A contact like an existing one, off by a little (or by a lot).
fn near(r: &mut Rng, c: &Connection) -> Option<Map<String, Value>> {
    let all = ids(c);
    if all.is_empty() {
        return None;
    }
    let id = *r.pick(&all);
    let (mut f, ts, _, _) = row(c, id)?;
    let shifts = [
        0i64, 1, -1, 59, -59, 61, -61, 119, 121, -119, -121, 1799, -1799, 1800, 1801, -1801, 3600,
        86_400,
    ];
    let ms = w1giv_core::adif::iso_ms(&ts)? + r.pick(&shifts) * 1000;
    let (d, t) = adif_when(ms, false);
    f.insert("QSO_DATE".into(), json!(d));
    f.insert("TIME_ON".into(), json!(t));
    let to_mode = |f: &mut Map<String, Value>, m: &str, s: &str| {
        f.insert("MODE".into(), json!(m));
        if s.is_empty() {
            f.remove("SUBMODE");
        } else {
            f.insert("SUBMODE".into(), json!(s));
        }
    };
    match r.below(10) {
        0 => to_mode(&mut f, "USB", ""),
        1 => to_mode(&mut f, "SSB", "USB"),
        2 => to_mode(&mut f, "FT4", ""),
        3 => to_mode(&mut f, "MFSK", "FT4"),
        4 => {
            let (m, s) = *r.pick(&MODES);
            to_mode(&mut f, m, s)
        }
        _ => {}
    }
    if r.chance(0.15) {
        f.remove("BAND");
    }
    if r.chance(0.1) {
        let (b, fr) = *r.pick(&BANDS);
        f.insert("BAND".into(), json!(b));
        f.insert("FREQ".into(), json!(fr));
    }
    if r.chance(0.15) {
        f.remove("MY_GRIDSQUARE");
    }
    if r.chance(0.1) {
        f.insert("MY_GRIDSQUARE".into(), json!(*r.pick(&MY_GRIDS)));
    }
    if r.chance(0.1) {
        f.insert("STATION_CALLSIGN".into(), json!(*r.pick(&MY_CALLS)));
    }
    if r.chance(0.3) {
        f.insert("NAME".into(), json!(*r.pick(&["Sam", "Pat", ""])));
    }
    if r.chance(0.2) {
        f.insert("STATE".into(), json!(*r.pick(&["CO", "WY", "NM"])));
    }
    if r.chance(0.15) {
        f.insert("QTH".into(), json!("Test Town"));
    }
    if r.chance(0.1) {
        f.remove("APP_W1GIV_BUSTED");
        f.remove("APP_W1GIV_CORRECTED_BY");
    }
    if r.chance(0.05) {
        sprinkle(r, &mut f, 0.2);
    }
    Some(f)
}

fn to_strings(m: &Map<String, Value>) -> Value {
    Value::Object(
        m.iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    json!(
                        v.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| v.to_string())
                    ),
                )
            })
            .collect(),
    )
}

fn adif_of(recs: &[Map<String, Value>]) -> String {
    let list: Vec<AdifRecord> = recs.iter().map(|m| rec_of(&to_strings(m))).collect();
    write_adif(&list, "w1giv")
}

fn lotw_rec(r: &mut Rng, c: &Connection) -> Value {
    let mut f = if r.chance(0.8) {
        near(r, c).unwrap_or_else(|| fresh(r))
    } else {
        fresh(r)
    };
    // LoTW's own copy: seconds rounded away, the group of the mode, its own certified entity and places
    if r.chance(0.5)
        && let Some(t) = f.get("TIME_ON").and_then(Value::as_str)
    {
        f.insert("TIME_ON".into(), json!(format!("{}00", &t[..4])));
    }
    f.insert("APP_LOTW_OWNCALL".into(), json!(r.pick(&MY_CALLS)));
    if let Some(g) = f.get("MY_GRIDSQUARE").and_then(Value::as_str) {
        f.insert("MY_GRIDSQUARE".into(), json!(g.to_uppercase()));
    }
    let mode = f.get("MODE").and_then(Value::as_str).unwrap_or("");
    f.insert(
        "APP_LOTW_MODEGROUP".into(),
        json!(match mode {
            "SSB" | "USB" | "LSB" | "FM" => "PHONE",
            "CW" => "CW",
            _ => "DATA",
        }),
    );
    if r.chance(0.5) {
        f.insert("QSL_RCVD".into(), json!("Y"));
        f.insert("QSLRDATE".into(), json!("20240701"));
        if r.chance(0.6) {
            f.insert("DXCC".into(), json!(*r.pick(&["291", "1", "223"])));
            f.insert("STATE".into(), json!(*r.pick(&["CO", "KS", "ON"])));
            f.insert("CQZ".into(), json!("4"));
            f.insert(
                "GRIDSQUARE".into(),
                json!(*r.pick(&["DM79xx", "EM28", "JO62"])),
            );
        }
    } else {
        f.insert("QSL_RCVD".into(), json!("N"));
    }
    to_strings(&f)
}

fn iso_ts(ms: i64, edge: i64) -> String {
    let t = iso_from_ms_z(ms + edge * 1000);
    match edge.rem_euclid(3) {
        0 => t,
        1 => t[..16].to_string(),
        _ => t.replace('Z', ".000Z"),
    }
}

fn edit_op(r: &mut Rng, c: &Connection, now: i64) -> Value {
    let id = pick_id(r, c);
    let cur = row(c, id);
    let mut e = Map::new();
    let mut put = |k: &str, v: Value| {
        e.insert(k.to_string(), v);
    };
    let pool = r.below(5) + 1;
    for _ in 0..pool {
        match r.below(16) {
            0 => put(
                "call",
                json!(*r.pick(&[
                    "K1ABC", "w9xyz ", "N2NEW/P", "XX", "a b", "K1ABD", "DL2ZZZ", "VE3 NNN"
                ])),
            ),
            1 => put(
                "band",
                json!(*r.pick(&["20m", "40M", "15M", "2M", "99M", "", "17m"])),
            ),
            2 => {
                let (m, s) = *r.pick(&MODES);
                put("mode", json!(m));
                if r.chance(0.3) {
                    put("submode", json!(s));
                }
            }
            3 => put("submode", json!(*r.pick(&["", "USB", "FT4", "lsb"]))),
            4 => put(
                "freq",
                json!(*r.pick(&[
                    "14.074", "7.1", "", "abc", "0", "99999", "146.52", "21.2", "-3"
                ])),
            ),
            5 => {
                if let Some((_, ts, _, _)) = &cur {
                    let base = w1giv_core::adif::iso_ms(ts).unwrap_or(now);
                    let d = *r.pick(&[
                        0i64,
                        1,
                        -1,
                        90,
                        -90,
                        600,
                        1740,
                        -1740,
                        1860,
                        3 * 3600,
                        -5 * 86_400,
                        60 * 86_400,
                        86_400 * 200,
                    ]);
                    put("time", json!(iso_ts(base, d)));
                } else {
                    put("time", json!(iso_ts(now, -3600)));
                }
                if r.chance(0.2) {
                    put("time", json!(iso_ts(now, *r.pick(&[300, 900, 7200]))));
                }
                if r.chance(0.1) {
                    put(
                        "time",
                        json!(*r.pick(&[
                            "",
                            "2024-05-01T12:00",
                            "2024-05-01",
                            "2024-06-21T10:00:00+02:00",
                            "2024-06-21T10:00:00.5Z"
                        ])),
                    );
                }
            }
            6 => put("rstSent", json!(*r.pick(&["59", " 57 ", ""]))),
            7 => put("rstRcvd", json!(*r.pick(&["599", ""]))),
            8 => put(
                "grid",
                json!(*r.pick(&["DM79", "dm79wa", "ZZ99", "", "DM79wa12", "DM7"])),
            ),
            9 => put("name", json!(*r.pick(&["Sam", "", " Lee "]))),
            10 => put("state", json!(*r.pick(&["co", "TX", "", "TOOLONG", "A1"]))),
            11 => put(
                "power",
                json!(*r.pick(&["100", "5 W", "abc", "0", "2500", "", "1,5"])),
            ),
            12 => put("rig", json!(*r.pick(&["Other Rig", ""]))),
            13 => put("antenna", json!(*r.pick(&["Beam", "", "Dipole"]))),
            14 => put("notes", json!(*r.pick(&["a note", ""]))),
            _ => put("qth", json!(*r.pick(&["Place", ""]))),
        }
    }
    if r.chance(0.3) {
        put("loseConfirmation", json!(true));
    }
    if r.chance(0.12) {
        sprinkle(r, &mut e, 0.3);
    }
    let mut op = json!({ "t": "edit", "id": id, "edit": Value::Object(e) });
    if r.chance(0.2)
        && let Some((_, _, call, updated)) = cur
    {
        op["expect"] = json!({ "call": if r.chance(0.8) { call } else { "ZZ9ZZ".into() }, "updated": if r.chance(0.8) { updated } else { "2000-01-01T00:00:00.000Z".into() } });
    }
    op
}

fn entry_op(r: &mut Rng, now: i64) -> Value {
    let mut e = Map::new();
    let (band, freq) = *r.pick(&BANDS);
    let (mode, _) = *r.pick(&MODES);
    e.insert("call".into(), json!(r.pick(&CALLS)));
    let when = if r.chance(0.4) {
        "now".to_string()
    } else {
        let ms = if r.chance(0.5) {
            now - r.below(3 * 86_400) as i64 * 1000
        } else {
            random_ms(r)
        };
        let t = iso_from_ms_z(ms);
        match r.below(4) {
            0 => t[..16].to_string(),
            1 => t.replace('Z', ""),
            _ => t,
        }
    };
    e.insert(
        "when".into(),
        json!(if r.chance(0.03) {
            "2024-02-30T10:00".to_string()
        } else {
            when
        }),
    );
    if r.chance(0.7) {
        e.insert("freq".into(), json!(freq));
    }
    if r.chance(0.6) {
        e.insert(
            "band".into(),
            json!(if r.chance(0.1) { "20M" } else { band }),
        );
    }
    e.insert(
        "mode".into(),
        json!(if r.chance(0.05) { "x" } else { mode }),
    );
    for (k, vals) in [
        ("grid", &["DM78", "DN70pr", "bad"][..]),
        ("state", &["CO", "TX", "colorado"][..]),
        ("power", &["100", "abc", "5 W"][..]),
        ("name", &["Pat", "Zoë"][..]),
        ("rstSent", &["59"][..]),
        ("rig", &["Rig A"][..]),
        ("antenna", &["Beam"][..]),
        (
            "profile",
            &[
                "home", "outing", "rover", "pee", "oldqth", "nope", "club", "feb",
            ][..],
        ),
        ("myGrid", &["DM78", "DM79ma", "bad"][..]),
        ("myState", &["CO", "wy"][..]),
    ] {
        if r.chance(if k == "profile" { 0.3 } else { 0.25 }) {
            e.insert(k.into(), json!(*r.pick(vals)));
        }
    }
    if r.chance(0.3) {
        e.insert("duplicateOk".into(), json!(true));
    }
    if r.chance(0.05) {
        e.insert("station".into(), json!(*r.pick(&["home", "rover"])));
    }
    if r.chance(0.15) {
        sprinkle(r, &mut e, 0.25);
    }
    if r.chance(0.15) {
        numbers(r, &mut e, 0.3);
    }
    json!({ "t": "entry", "e": Value::Object(e), "save": r.chance(0.9) })
}

fn state_op(r: &mut Rng, c: &Connection, now: i64) -> Value {
    let id = pick_id(r, c);
    let at = iso_from_ms(now);
    let stmts: Value = match r.below(15) {
        0 | 1 => json!([[
            "UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = ?, lotw_attempted_at = ? WHERE id = ?",
            [at, at, id]
        ]]),
        2 => json!([[
            "UPDATE qsos SET lotw_attempted_at = ? WHERE id = ?",
            [at, id]
        ]]),
        3 => json!([[
            "UPDATE qsos SET lotw_status = 'in_lotw', lotw_qsl = 1, lotw_qsl_date = '2024-07-01' WHERE id = ?",
            [id]
        ]]),
        4 => json!([
            [
                "INSERT OR IGNORE INTO qsl_cards (qso_id, route, created_at) VALUES (?, 'bureau', ?)",
                [id, at]
            ],
            [
                "INSERT INTO qsl_scans (file, mime, uploaded_at, card_id) VALUES ('a.png', 'image/png', ?, (SELECT id FROM qsl_cards WHERE qso_id = ?))",
                [at, id]
            ]
        ]),
        5 => json!([
            [
                "INSERT OR IGNORE INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, created_at) VALUES (1, 'd', 't', 'c', 'home', 'N0CALL', '', '', '2024-07-01', '2024-07-01')",
                []
            ],
            [
                "INSERT INTO contest_qsos (session, ts, call, band, mode, freq, sent, rcvd, qso_id, created_main) SELECT 1, ts, call, band, mode, 14.0, '59', '59', id, ? FROM qsos WHERE id = ?",
                [r.below(2), id]
            ]
        ]),
        6 => json!([[
            "INSERT OR REPLACE INTO state (k, v) VALUES ('station.rover.position', ?)",
            [r.pick(&[
                r#"{"grid":"DM78","state":"CO","county":"Boulder"}"#,
                r#"{"grid":"DM79ma"}"#,
                "not json"
            ])]
        ]]),
        7 => json!([[
            "INSERT OR REPLACE INTO state (k, v) VALUES ('qrz.home.book', ?)",
            [r.pick(&[
                r#"{"callsign":"N0CALL/QRZ"}"#,
                r#"{"callsign":""}"#,
                r#"{"name":"x"}"#
            ])]
        ]]),
        8 => json!([[
            "UPDATE qsos SET qrz_status = 'error', qrz_hash = 'deadbeef', qrz_logid = 'L9', qrz_error = 'x' WHERE id = ?",
            [id]
        ]]),
        9 => json!([[
            "UPDATE qsos SET lotw_attempted_at = NULL, lotw_uploaded_at = NULL, lotw_status = 'new' WHERE id = ?",
            [id]
        ]]),
        // what a changed stations.yaml does to rows: another station, another status, stale defaults, an older upload
        10 => json!([[
            "UPDATE qsos SET station = ? WHERE id = ?",
            [
                r.pick(&[
                    "home",
                    "oldqth",
                    "outing",
                    "rover",
                    "pee",
                    "club",
                    "feb",
                    "unassigned"
                ]),
                id
            ]
        ]]),
        11 => json!([[
            "UPDATE qsos SET lotw_status = ? WHERE id = ?",
            [r.pick(&["new", "not_for_upload", "uploaded"]), id]
        ]]),
        12 => json!([[
            "UPDATE qsos SET defaults = ? WHERE id = ?",
            [
                r.pick(&["{}", r#"{"MY_RIG":"Old rig","MY_ANTENNA":"Old wire"}"#]),
                id
            ]
        ]]),
        13 => json!([[
            "UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = ? WHERE id = ?",
            [
                r.pick(&["2020-01-01T00:00:00.000Z", "2024-06-01T00:00:00.000Z"]),
                id
            ]
        ]]),
        _ => json!([[
            "UPDATE lotw_records SET qsl_rcvd = 'Y', fields = json_set(fields, '$.STATE', 'WY', '$.APP_LOTW_CQZ', '5') WHERE qso_id = ?",
            [id]
        ]]),
    };
    json!({ "t": "sql", "stmts": stmts })
}

fn gen_op(r: &mut Rng, c: &Connection, now: i64, n: usize) -> Value {
    let x = r.below(100);
    match x {
        0..=6 => {
            // an import: short (one transaction) or long (chunks)
            let count = if r.chance(0.2) {
                16 + r.below(40)
            } else {
                1 + r.below(12)
            };
            let mut recs = vec![];
            for _ in 0..count {
                let rec = if r.chance(0.35) {
                    near(r, c).unwrap_or_else(|| fresh(r))
                } else {
                    fresh(r)
                };
                recs.push(rec);
            }
            if r.chance(0.1) {
                let mut bad = fresh(r);
                bad.remove("CALL");
                recs.push(bad);
            }
            let source = if r.chance(0.8) {
                format!("import:file{n}.adi")
            } else {
                "api".to_string()
            };
            json!({ "t": "import", "adif": adif_of(&recs), "source": source })
        }
        7..=24 => {
            let rec = if r.chance(0.6) {
                near(r, c).unwrap_or_else(|| fresh(r))
            } else {
                fresh(r)
            };
            let source = *r.pick(&[
                "api", "wsjtx", "contest", "manual", "operate", "lotw", "wsjtx",
            ]);
            let mut op = json!({ "t": "add", "rec": to_strings(&rec), "source": source });
            if r.chance(0.1) {
                op["lotwStatus"] = json!("in_lotw");
            }
            if r.chance(0.12) {
                op["noMerge"] = json!(true);
            }
            op
        }
        25..=36 => json!({ "t": "lotw", "rec": lotw_rec(r, c) }),
        37..=56 => edit_op(r, c, now),
        57..=64 => {
            let id = pick_id(r, c);
            let mut op = json!({ "t": "delete", "id": id });
            if r.chance(0.15)
                && let Some((_, _, call, updated)) = row(c, id)
            {
                op["expect"] = json!({ "call": if r.chance(0.8) { call } else { "ZZ9ZZ".into() }, "updated": updated });
            }
            op
        }
        65..=67 => json!({ "t": "unbust", "id": pick_id(r, c) }),
        68..=72 => {
            let ev: Vec<i64> = c
                .prepare("SELECT id FROM events WHERE kind = 'delete'")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            json!({ "t": "restore", "event": if ev.is_empty() || r.chance(0.05) { 999 } else { *r.pick(&ev) } })
        }
        73..=75 => {
            let im: Vec<i64> = c
                .prepare("SELECT id FROM log_imports")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            json!({ "t": "undo", "id": if im.is_empty() || r.chance(0.05) { 999 } else { *r.pick(&im) } })
        }
        76..=87 => entry_op(r, now),
        88..=96 => state_op(r, c, now),
        97 => {
            let id = pick_id(r, c);
            json!({ "t": "qrzsent", "id": id, "logid": format!("L{id}") })
        }
        98..=99 => match r.below(6) {
            0 => json!({ "t": "reassign" }),
            1 => json!({ "t": "lotwwins" }),
            2 => {
                let id = pick_id(r, c);
                let st = *r.pick(&["new", "uploaded", "confirmed", "error", "skip"]);
                let mut patch = serde_json::Map::new();
                patch.insert("status".into(), json!(st));
                if r.chance(0.5) {
                    patch.insert(
                        "logid".into(),
                        if r.chance(0.3) {
                            Value::Null
                        } else {
                            json!(format!("L{id}x"))
                        },
                    );
                }
                if r.chance(0.4) {
                    patch.insert("uploadedAt".into(), json!("2024-08-01T00:00:00.000Z"));
                }
                if r.chance(0.4) {
                    patch.insert(
                        "confirmedAt".into(),
                        if r.chance(0.4) {
                            Value::Null
                        } else {
                            json!("2024-08-02T00:00:00.000Z")
                        },
                    );
                }
                if r.chance(0.3) {
                    patch.insert(
                        "error".into(),
                        if r.chance(0.5) {
                            Value::Null
                        } else {
                            json!("boom")
                        },
                    );
                }
                if r.chance(0.3) {
                    patch.insert("hash".into(), json!("abc123"));
                }
                json!({ "t": "setqrz", "id": id, "patch": Value::Object(patch) })
            }
            3 => {
                let n = 1 + r.below(4);
                let ids: Vec<i64> = (0..n).map(|_| pick_id(r, c)).collect();
                json!({ "t": "attempted", "ids": ids })
            }
            4 => json!({ "t": "refresh" }),
            _ => json!({ "t": "requeue", "hours": *r.pick(&[1, 72, 24 * 400, 24 * 3000]) }),
        },
        _ => unreachable!(),
    }
}

// ── the test ──────────────────────────────────────────────────────────────────────────────────────────────────────

fn sums_json(m: &BTreeMap<String, (i64, String)>) -> Value {
    Value::Object(
        m.iter()
            .map(|(k, (n, h))| (k.clone(), json!([n, h])))
            .collect(),
    )
}

fn skip() -> bool {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the write model was NOT compared with TypeScript");
        return true;
    }
    false
}

fn env_num<T: std::str::FromStr>(k: &str, default: T) -> T {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[test]
fn the_log_writes_exactly_as_typescript() {
    if skip() {
        return;
    }
    run_diff(
        env_num("W1GIV_DIFF_OPS", 4000),
        env_num("W1GIV_DIFF_SEED", 1),
        TZ,
    );
}

/// The same comparison with the server in time zones written the odd ways `TZ` can be: another letter case, a leading
/// colon, a link name, one that is no zone, none at all (the machine's own zone). Station dates and local times
/// depend on it. `W1GIV_DIFF_TZ` runs one value of your choice instead.
#[test]
fn the_log_writes_exactly_as_typescript_in_odd_time_zones() {
    if skip() {
        return;
    }
    let ops = env_num("W1GIV_DIFF_OPS", 4000).min(600);
    let seed: u64 = env_num("W1GIV_DIFF_SEED", 1);
    if let Ok(one) = std::env::var("W1GIV_DIFF_TZ") {
        run_diff(ops, seed, &one);
        return;
    }
    for (i, tz) in [
        "UNSET",
        "america/denver",
        ":America/Denver",
        "UTC",
        "utc",
        "US/Mountain",
        "EST5EDT",
        "Etc/GMT+5",
        "Asia/Kolkata",
        "Pacific/Auckland",
    ]
    .iter()
    .enumerate()
    {
        eprintln!("--- TZ {tz:?}");
        run_diff(ops, seed + i as u64, tz);
    }
}

fn run_diff(ops: usize, seed: u64, tz_spec: &str) {
    // what the server hands the log: the TZ value as written, else the machine's own zone
    let tz_value = w1giv_server::state::resolve_tz((tz_spec != "UNSET").then_some(tz_spec), None);
    let tz = tz_value.as_deref();
    let work = tempfile::tempdir().unwrap();
    let mut ts = Ts::start(work.path(), tz_spec);
    let c = Connection::open(&ts.b).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(30)).unwrap();
    c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    let stations = parse_stations(
        &std::fs::read_to_string(
            repo_root().join("rust/crates/server/tests/support/diff-stations.yaml"),
        )
        .unwrap(),
    )
    .unwrap();
    let tables = ts.tables.clone();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut now = BASE_MS;
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut outcomes: BTreeMap<String, usize> = BTreeMap::new();

    // the fixtures first: the logger export (an import) and LoTW's report (record by record, as a pull does)
    let mut script: Vec<Value> = vec![];
    let fx = |f: &str| std::fs::read_to_string(repo_root().join("test/fixtures").join(f)).unwrap();
    script.push(json!({ "t": "import", "adif": fx("logger.adi"), "source": "import:logger.adi" }));
    for rec in w1giv_core::adif::parse_adif_str(&fx("lotw-report.adi")).records {
        script.push(json!({ "t": "lotw", "rec": rec }));
    }
    script.push(
        json!({ "t": "import", "adif": fx("logger.adi"), "source": "import:logger-again.adi" }),
    );

    let total = script.len() + ops;
    for step in 0..total {
        now += 5_000 + rng.below(400_000) as i64;
        let mut op = if step < script.len() {
            script[step].clone()
        } else {
            gen_op(&mut rng, &c, now, step)
        };
        op["now"] = json!(now);
        let t = op["t"].as_str().unwrap().to_string();
        let theirs = ts.call(&op);
        let mut mine = apply(&c, &stations, tz, &op);
        // a time only JavaScript's looser reader could take is handed to the TypeScript server, which answers (and
        // changes the log) itself: when it refuses it too, nothing changed on either side and the answers agree
        if mine["kind"] == "unsupported" && theirs["res"].get("err").is_some() {
            mine = theirs["res"].clone();
        }
        let kind = match mine.get("err") {
            Some(_) => format!("{t}:{}", mine["kind"].as_str().unwrap_or("?")),
            None => format!("{t}:ok"),
        };
        *seen.entry(t).or_default() += 1;
        *outcomes.entry(kind).or_default() += 1;
        let my_sum = summary(&c, &tables);
        if theirs["res"] != mine || theirs["sum"] != sums_json(&my_sum) {
            let mut report = format!(
                "step {step} differs\nop: {op}\nTypeScript result: {}\nRust result:       {mine}\n",
                theirs["res"]
            );
            for t in &tables {
                let (n, h) = &my_sum[t];
                if theirs["sum"][t] != json!([n, h]) {
                    let their_rows = ts.call(&json!({ "t": "dump", "table": t, "now": now }));
                    let their_rows: Vec<String> = their_rows["res"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap().to_string())
                        .collect();
                    let my_rows = rows_of(&c, t);
                    report += &format!(
                        "table {t}: TypeScript {} rows, Rust {} rows\n",
                        their_rows.len(),
                        my_rows.len()
                    );
                    if let Some(i) = (0..their_rows.len().max(my_rows.len()))
                        .find(|i| their_rows.get(*i) != my_rows.get(*i))
                    {
                        report += &format!(
                            "first differing row (position {i}):\n  TypeScript: {}\n  Rust:       {}\n",
                            their_rows.get(i).map(String::as_str).unwrap_or("(none)"),
                            my_rows.get(i).map(String::as_str).unwrap_or("(none)")
                        );
                    }
                    break;
                }
            }
            panic!("{report}");
        }
    }
    let rows: i64 = summary(&c, &tables).values().map(|(n, _)| n).sum();
    eprintln!("{total} operations, every table equal after each one ({rows} rows at the end)");
    eprintln!("operations: {seen:?}");
    eprintln!("outcomes: {outcomes:?}");
}
