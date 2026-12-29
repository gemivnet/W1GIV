//! What an independent check of the server that runs alone found, each with what is done about it. Where it differs
//! from the TypeScript server on purpose, the test's name says so. Stand-ins only, on 127.0.0.1. Invented data only.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::*;
use serde_json::{Value, json};
use std::process::{Child, Command, Stdio};

fn count(d: &Data, sql: &str) -> i64 {
    d.db().query_row(sql, [], |r| r.get(0)).unwrap()
}

fn stations_of(d: &Data) -> Vec<(i64, String)> {
    let c = d.db();
    let mut st = c
        .prepare("SELECT id, station FROM qsos ORDER BY id")
        .unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// `w1giv-server <words>` on the data.
fn command(d: &Data, words: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
        .args(words)
        .env_clear()
        .envs(d.env())
        .current_dir(harness::root())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[tokio::test]
async fn unlike_typescript_no_profile_is_saved_while_the_file_is_gone_or_empty() {
    let a = Data::seeded().await;
    let b = a.copy();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let file = |d: &Data| d.dir.path().join("stations.yaml");
    let kept = std::fs::read(file(&b)).unwrap();
    let before = stations_of(&b);
    let new = json!({ "name": "Cabin", "grid": "DN70aa", "state": "CO", "callsign": "K1ABC" });
    for gone in [
        None,
        Some(""),
        Some("stations: []\n"),
        Some("callsign: N0CALL\n"),
    ] {
        match gone {
            None => std::fs::remove_file(file(&b)).unwrap(),
            Some(text) => std::fs::write(file(&b), text).unwrap(),
        }
        for (method, path) in [
            ("POST", "/api/stations"),
            ("PUT", "/api/stations/home"),
            ("DELETE", "/api/stations/home"),
        ] {
            let (status, text) = rs.ask(method, path, Some(new.clone())).await;
            assert_eq!(status, 422, "{gone:?} {method}: {text}\n{}", rs.log_text());
            assert!(text.contains("no station profiles in"), "{gone:?}: {text}");
        }
        assert_eq!(
            std::fs::read_to_string(file(&b)).ok(),
            gone.map(String::from),
            "the file was written"
        );
        assert_eq!(stations_of(&b), before);
        assert_eq!(count(&b, "SELECT COUNT(*) FROM qrz_deletes"), 0);
        std::fs::write(file(&b), &kept).unwrap();
    }
    // the difference: the TypeScript server writes the new profile alone
    std::fs::remove_file(file(&a)).unwrap();
    let (status, text) = ts.ask("POST", "/api/stations", Some(new)).await;
    assert_eq!(status, 200, "{text}");
    ts.stop();
    rs.stop();
}

#[tokio::test]
async fn unlike_typescript_a_reassign_does_not_take_most_contacts_off_their_station_unasked() {
    let d = Data::seeded().await;
    // every contact has a copy at QRZ, none went to LoTW (those stay where they are anyway)
    d.db()
        .execute(
            "UPDATE qsos SET qrz_logid = 'L' || id, lotw_status = 'new', lotw_uploaded_at = NULL, lotw_attempted_at = NULL",
            [],
        )
        .unwrap();
    let before = stations_of(&d);
    assert!(before.len() > 40);
    // the profiles mistyped: no contact matches the one that is left
    std::fs::write(
        d.dir.path().join("stations.yaml"),
        "callsign: N0CALL\nstations:\n  - id: cabin\n    grid: JJ00aa\n    from: 2099-01-01\n",
    )
    .unwrap();
    let held = |d: &Data| {
        assert_eq!(stations_of(d), before);
        assert_eq!(count(d, "SELECT COUNT(*) FROM qrz_deletes"), 0);
        assert_eq!(
            count(
                d,
                "SELECT COUNT(*) FROM events WHERE kind = 'reassign' AND summary LIKE '%would lose their station%'"
            ),
            1,
            "said once"
        );
    };
    // at a start, and at a second one
    for _ in 0..2 {
        let rs = d.start(Kind::Alone, &[]).await;
        held(&d);
        rs.stop();
    }
    // at a profile saved from the page
    let rs = d.start(Kind::Alone, &[]).await;
    let (status, text) = rs
        .ask(
            "PUT",
            "/api/stations/cabin",
            Some(json!({ "name": "Cabin", "grid": "JJ00ab" })),
        )
        .await;
    assert_eq!(status, 200, "{text}\n{}", rs.log_text());
    held(&d);
    rs.stop();
    // by the command, unasked
    let (code, said) = command(&d, &["reassign"]);
    assert_eq!(code, 0, "{said}");
    held(&d);
    // and asked for
    let (code, said) = command(&d, &["reassign", "--allow-unassign"]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(
        count(
            &d,
            "SELECT COUNT(*) FROM qsos WHERE station != 'unassigned'"
        ),
        0,
        "{said}"
    );
    assert!(count(&d, "SELECT COUNT(*) FROM qrz_deletes") > 40);
}

fn secrets(d: &Data) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(&d.read("settings.json").unwrap()).unwrap()["secrets"]
        .clone()
}

fn source_of(settings: &str, key: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(settings).unwrap();
    v["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == key)
        .unwrap()["source"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn a_secret_that_does_not_open_is_listed_as_unreadable_and_typed_again() {
    let a = Data::seeded().await;
    let rs = a.start(Kind::Alone, &[]).await;
    let (status, text) = rs
        .ask(
            "PUT",
            "/api/settings",
            Some(json!({ "CLUBLOG_TOKEN": "invented-token-0001", "WRL_API_KEY": "invented-wrl-0001" })), // gitleaks:allow (invented)
        )
        .await;
    assert_eq!(status, 200, "{text}");
    // one value damaged in the file, the other sound
    let file = a.dir.path().join("data/settings.json");
    let mut doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    doc["secrets"]["CLUBLOG_TOKEN"] = json!("aaaa.bbbb.cccc");
    std::fs::write(&file, doc.to_string()).unwrap();
    let (status, text) = rs.ask("GET", "/api/settings", None).await;
    assert_eq!(status, 200, "{text}\n{}", rs.log_text());
    assert_eq!(source_of(&text, "CLUBLOG_TOKEN"), "unreadable");
    assert_eq!(source_of(&text, "WRL_API_KEY"), "app");
    let (status, text) = rs.ask("GET", "/api/setup", None).await;
    assert_eq!(status, 200, "{text}");
    // the key replaced: nothing opens, everything is still shown, and typing it again works
    std::fs::write(a.dir.path().join("data/secret.key"), [7u8; 32]).unwrap();
    let (status, text) = rs.ask("GET", "/api/settings", None).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(source_of(&text, "WRL_API_KEY"), "unreadable");
    let (status, text) = rs
        .ask(
            "PUT",
            "/api/settings",
            Some(json!({ "CLUBLOG_TOKEN": "invented-token-0002" })), // gitleaks:allow (invented)
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let (_, text) = rs.ask("GET", "/api/settings", None).await;
    assert_eq!(source_of(&text, "CLUBLOG_TOKEN"), "app");
    assert_eq!(source_of(&text, "WRL_API_KEY"), "unreadable");
    assert!(
        secrets(&a)["WRL_API_KEY"].is_string(),
        "the old value is kept"
    );
    rs.stop();
}

/// A stand-in process of `tests/support`, and the port it says it listens on.
struct Fake {
    child: Child,
    port: u16,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fake(d: &Data, script: &str, name: &str, rules: &Value) -> Fake {
    let at = |n: &str| d.dir.path().join(n);
    std::fs::write(at(&format!("{name}.json")), rules.to_string()).unwrap();
    let mut child = Command::new("node")
        .arg(harness::support().join(script))
        .arg(at(&format!("{name}.log")))
        .arg(at(&format!("{name}.json")))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let port = harness::first_line(&mut child)["port"].as_u64().unwrap() as u16;
    Fake { child, port }
}

/// QRZ, Club Log, HamQTH and World Radio League, each taking everything.
fn services(d: &Data) -> Fake {
    let rule = |when: &str, reply: &str| json!({ "when": when, "reply": reply });
    let qrz = |action: &str| format!("req.path === '/qrz/api' && req.form.ACTION === '{action}'");
    fake(
        d,
        "fake-svc.mjs",
        "svc",
        &json!({ "rules": [
            rule(&qrz("STATUS"), "return { body: 'RESULT=OK&CALLSIGN=N0CALL&COUNT=0' };"),
            rule(&qrz("INSERT"), "return { body: 'RESULT=OK&LOGID=' + (5000 + ++state.seq) };"),
            rule(&qrz("DELETE"), "return { body: 'RESULT=OK&COUNT=1' };"),
            rule(&qrz("FETCH"), "return { body: 'RESULT=OK&COUNT=0&ADIF=' };"),
            rule("req.path === '/clublog/v1/qso/batch'", "return { json: { results: req.json.qsos.map((q) => { const k = 'c' + /<CALL:\\d+>(\\S+)/.exec(q.adif ?? q)?.[1]; return { status: state[k] ? 'updated' : 'created', qsoid: state[k] ??= 100000 + ++state.seq }; }) } };"),
            rule("req.path === '/clublog/v1/qso/deletions'", "return { json: { deleted: 1 } };"),
            rule("req.path.startsWith('/clublog/v1/logs/')", "return { json: { matches: [], next_cursor: null } };"),
            rule("req.path === '/hamqth/v2/verify'", "return { json: { log: false } };"),
            rule("req.path === '/hamqth/v2/login'", "return { json: { token: 'invented-session', expiresIn: 3600 } };"),
            rule("req.path === '/hamqth/v2/log/qso'", "return req.method === 'DELETE' ? { status: 204 } : { json: { ok: true } };"),
            rule("req.path === '/hamqth/v2/log/uploads'", "return { json: { id: 77 } };"),
            rule("req.path === '/hamqth/v2/log/uploads/77'", "return { json: { status: 'done', rejected: { total: 0, records: [] } } };"),
            rule("req.path === '/wrl/v1/me'", "return { json: { data: { defaultLogbook: { logbookId: 'book-d' } } } };"),
            rule("req.path === '/wrl/v1/logbooks' && req.method === 'GET'", "return { json: { data: [{ id: 'book-d', name: 'Mine', isLocked: false }], meta: { nextCursor: null } } };"),
            rule("req.path === '/wrl/v1/logbooks'", "return { json: { data: { id: 'book-' + ++state.seq, name: req.json.name, isLocked: false } } };"),
            rule("req.path === '/wrl/v1/contacts' && req.method === 'POST'", "return { status: 201, json: { data: { id: 'c-' + ++state.seq } } };"),
            rule("req.path.startsWith('/wrl/v1/contacts/')", "return { json: { data: { id: req.path.split('/').pop(), deleted: true } } };"),
        ] }),
    )
}

fn lotw(d: &Data) -> Fake {
    let empty = json!([{ "status": 200, "body": "ARRL Logbook of the World\n<APP_LoTW_NUMREC:1>0 <EOH>\n" }]);
    std::fs::create_dir_all(d.dir.path().join("data/tqsl")).unwrap();
    std::fs::write(
        d.dir.path().join("data/tqsl/fake.json"),
        json!({ "certs": ["N0CALL\tdxcc=291\tstatus=active\tserial=1001\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30"], "sign": { "code": 0 } })
            .to_string(),
    )
    .unwrap();
    fake(
        d,
        "fake-lotw.mjs",
        "lotw",
        &json!({ "qsos": empty, "qsls": empty,
            "upload": [{ "status": 200, "body": "<html><!-- .UPL. accepted --></html>" }] }),
    )
}

fn said(d: &Data, file: &str) -> String {
    std::fs::read_to_string(d.dir.path().join(file)).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unlike_typescript_a_damaged_contact_is_left_out_named_and_never_taken_for_deleted() {
    let d = Data::seeded().await;
    let (svc, lt) = (services(&d), lotw(&d));
    let base = format!("http://127.0.0.1:{}", svc.port);
    let lotw_base = format!("http://127.0.0.1:{}", lt.port);
    let urls = [
        ("QRZ_LOGBOOK_URL", format!("{base}/qrz/api")),
        ("CLUBLOG_API_URL", format!("{base}/clublog/v1")),
        ("HAMQTH_API_URL", format!("{base}/hamqth/v2")),
        ("WRL_API_URL", format!("{base}/wrl")),
    ];
    let mut env: Vec<(&str, &str)> = urls.iter().map(|(k, v)| (*k, v.as_str())).collect();
    env.extend([
        ("QRZ_LOGBOOKS", "home=invented-qrz-key-0001"), // gitleaks:allow (invented)
        ("QRZ_FROM", "2024-01-01"),
        ("CLUBLOG_TOKEN", "invented-clublog-token-0001"), // gitleaks:allow (invented)
        ("HAMQTH_API_KEY", "invented-hamqth-key-0001"),   // gitleaks:allow (invented)
        ("WRL_API_KEY", "invented-wrl-key-0001"),         // gitleaks:allow (invented)
        ("LOTW_USERNAME", "n0call"),
        ("LOTW_PASSWORD", "invented-pass"), // gitleaks:allow (invented)
        ("LOTW_BASE_URL", lotw_base.as_str()),
        ("TQSL_KEY_PASSWORD", "invented-pass"), // gitleaks:allow (invented)
        ("W1GIV_SERVICE_GAP_MS", "0"),
        ("W1GIV_KICK_DELAY_MS", "86400000"),
        ("W1GIV_START_KICK_MS", "86400000"),
        ("W1GIV_CONFIRM_DELAY_MS", "10"),
        ("W1GIV_RUST_SCHEDULE", "off"),
    ]);
    // five contacts of the home profile with calls of their own, waiting to go everywhere
    let ids: Vec<i64> = {
        let c = d.db();
        let mut st = c
            .prepare("SELECT id FROM qsos WHERE station = 'home' ORDER BY ts DESC LIMIT 5")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let calls = ["K9NEW", "K9DFL", "K9NUL", "K9NUM", "K9BRK"];
    for (id, call) in ids.iter().zip(calls) {
        d.db()
            .execute(
                "UPDATE qsos SET call = ?1, fields = json_set(fields, '$.CALL', ?1), lotw_status = 'new', qrz_status = 'new',
                 lotw_uploaded_at = NULL, lotw_attempted_at = NULL WHERE id = ?2",
                rusqlite::params![call, id],
            )
            .unwrap();
    }
    let [new, defaults, null, number, broken] = ids[..] else {
        panic!("five contacts")
    };
    let sql = |q: &str, id: i64| {
        d.db().execute(q, [id]).unwrap();
    };
    // damaged before anything was sent, and a null that is only an absent value
    sql("UPDATE qsos SET fields = '{not json' WHERE id = ?", new);
    sql(
        "UPDATE qsos SET fields = json_set(fields, '$.COMMENT', json('null')) WHERE id = ?",
        null,
    );
    let sync = async |rs: &Running| {
        for path in [
            "/api/qrz/sync",
            "/api/clublog/sync",
            "/api/hamqth/sync",
            "/api/wrl/sync",
        ] {
            let (status, text) = rs.ask("POST", path, None).await;
            assert_eq!(status, 200, "{path}: {text}\n{}", rs.log_text());
            assert!(!text.contains("\"ok\":false"), "{path}: {text}");
        }
    };
    let rs = d.start(Kind::Alone, &env).await;
    sync(&rs).await;
    rs.stop();
    let first = said(&d, "svc.log");
    for call in ["K9DFL", "K9NUL", "K9NUM", "K9BRK"] {
        assert!(first.contains(call), "{call} never sent");
    }
    assert!(!first.contains("K9NEW"), "an unreadable contact was sent");
    assert!(!first.contains(":4>null"), "a null went out as text");
    // now the others are damaged, after every service holds them
    sql(
        "UPDATE qsos SET defaults = '{not json' WHERE id = ?",
        defaults,
    );
    sql(
        "UPDATE qsos SET fields = json_set(fields, '$.COMMENT', 5) WHERE id = ?",
        number,
    );
    sql("UPDATE qsos SET fields = '[1]' WHERE id = ?", broken);
    sql(
        "UPDATE qsos SET lotw_status = 'new', lotw_uploaded_at = NULL, lotw_attempted_at = NULL WHERE id IN (?, (SELECT id FROM qsos WHERE call = 'K9NUL'))",
        defaults,
    );
    // the server starts, and the healthy ones still go
    let rs = d.start(Kind::Alone, &env).await;
    sql(
        "UPDATE qsos SET fields = json_set(fields, '$.COMMENT', 'again'), qrz_status = 'new' WHERE id = ?",
        null,
    );
    sync(&rs).await;
    let after = said(&d, "svc.log")[first.len()..].to_string();
    assert!(
        after.contains("K9NUL"),
        "the healthy contact was not sent again: {after}"
    );
    for call in ["K9NEW", "K9DFL", "K9NUM", "K9BRK"] {
        assert!(!after.contains(call), "{call} sent though damaged: {after}");
    }
    let all = said(&d, "svc.log");
    assert!(!all.contains("ACTION\":\"DELETE"), "{all}");
    assert!(
        !all.contains("\"DELETE\""),
        "a delete went to a service: {all}"
    );
    assert!(!all.contains("/qso/deletions"), "{all}");
    // an edit rewrites the fields: a null in them does not come back as the text "null"
    sql(
        "UPDATE qsos SET fields = json_set(fields, '$.QTH', json('null')) WHERE id = ?",
        null,
    );
    let (status, text) = rs
        .ask(
            "PUT",
            &format!("/api/qsos/{null}"),
            Some(json!({ "notes": "invented note" })),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(
        count(
            &d,
            &format!(
                "SELECT COUNT(*) FROM qsos WHERE id = {null} AND json_extract(fields, '$.QTH') IS 'null'"
            )
        ),
        0
    );
    // a whole file would replace the log at HamQTH without the damaged ones: it is not sent, even when asked
    let mut c = Command::new(env!("CARGO_BIN_EXE_w1giv-server"));
    c.args(["hamqth", "sync", "--replace"])
        .env_clear()
        .envs(d.env())
        .envs(env.iter().copied())
        .current_dir(harness::root());
    let out = c.output().unwrap();
    let words = String::from_utf8_lossy(&out.stdout);
    assert!(words.contains("was not replaced"), "{words}");
    assert!(!said(&d, "svc.log").contains("/log/uploads"));
    // LoTW: what is signed holds none of them
    let (status, text) = rs.ask("POST", "/api/sync", None).await;
    assert_eq!(status, 200, "{text}\n{}", rs.log_text());
    let signed = said(&d, "data/tqsl/calls.jsonl");
    assert!(signed.contains("K9NUL"), "{signed}");
    assert!(
        !signed.contains("K9DFL") && !signed.contains("K9NUM"),
        "{signed}"
    );
    assert!(!signed.contains(":4>null"), "{signed}");
    assert_eq!(
        count(
            &d,
            &format!("SELECT COUNT(*) FROM qsos WHERE id = {defaults} AND lotw_status = 'new'")
        ),
        1
    );
    // named: in health, in an event
    let (_, health) = rs.ask("GET", "/api/health", None).await;
    for id in [new, defaults, number, broken] {
        assert!(health.contains(&id.to_string()), "{id}: {health}");
    }
    assert!(health.contains("cannot be read"), "{health}");
    assert_eq!(
        count(&d, "SELECT COUNT(*) > 0 FROM events WHERE kind = 'damaged'"),
        1
    );
    // deleted and put back: it happens and is named, or it does not happen
    for id in [new, defaults] {
        let (status, text) = rs.ask("DELETE", &format!("/api/qsos/{id}"), None).await;
        let there = || count(&d, &format!("SELECT COUNT(*) FROM qsos WHERE id = {id}"));
        if status != 200 {
            assert_eq!(there(), 1, "{text}");
            continue;
        }
        let v: Value = serde_json::from_str(&text).unwrap();
        let Some(undo) = v["undo"].as_i64() else {
            continue;
        };
        let (status, text) = rs
            .ask("POST", &format!("/api/qsos/restore/{undo}"), None)
            .await;
        if status == 200 {
            let (_, health) = rs.ask("GET", "/api/health", None).await;
            assert!(
                health.contains("cannot be read"),
                "put back unsaid: {text} {health}"
            );
        } else {
            assert_eq!(
                count(
                    &d,
                    "SELECT COUNT(*) FROM qsos WHERE call IN ('K9NEW', 'K9DFL')"
                ),
                1,
                "{text}"
            );
        }
    }
    rs.stop();
    // the export says what it cannot write instead of leaving something out
    let (code, out) = command(&d, &["export"]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("cannot be read"), "{out}");
}

#[tokio::test]
async fn unlike_typescript_a_lost_secret_key_is_replaced_only_when_a_person_says_so() {
    let a = Data::seeded().await;
    let rs = a.start(Kind::Alone, &[]).await;
    let put = async |rs: &Running, body: Value| rs.ask("PUT", "/api/settings", Some(body)).await;
    let (status, text) = put(
        &rs,
        json!({ "CLUBLOG_TOKEN": "invented-token-0001", "TQSL_KEY_PASSWORD": "invented-pass-0001" }), // gitleaks:allow (invented)
    )
    .await;
    assert_eq!(status, 200, "{text}");
    rs.stop();
    let key = a.dir.path().join("data/secret.key");
    std::fs::remove_file(&key).unwrap();
    let before = secrets(&a);
    let rs = a.start(Kind::Alone, &[]).await;
    let request = json!({ "call": "N0CALL", "name": "Pat Example", "addr1": "1 Example St", "city": "Denver",
        "state": "CO", "zip": "00000", "email": "ham@example.org", "notBefore": "2025-01-01" });
    for (method, path, body) in [
        (
            "PUT",
            "/api/settings",
            json!({ "WRL_API_KEY": "invented-wrl-0001" }),
        ), // gitleaks:allow (invented)
        ("POST", "/api/setup/certificate/request", request),
    ] {
        let (status, text) = rs.ask(method, path, Some(body)).await;
        assert_eq!(status, 422, "{path}: {text}\n{}", rs.log_text());
        assert!(text.contains("secret.key"), "{text}");
        assert!(!key.exists(), "{path} made a key");
        assert_eq!(secrets(&a), before, "{path} wrote the settings");
    }
    let (status, text) = put(
        &rs,
        json!({ "WRL_API_KEY": "invented-wrl-0001", "newSecretKey": true }), // gitleaks:allow (invented)
    )
    .await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(std::fs::read(&key).unwrap().len(), 32);
    for k in ["CLUBLOG_TOKEN", "TQSL_KEY_PASSWORD"] {
        assert_eq!(
            secrets(&a)[k],
            before[k],
            "the old value is kept until typed again"
        );
    }
    // the certificate request still does not write over the passphrase it cannot read
    let request = json!({ "call": "N0CALL", "name": "Pat Example", "addr1": "1 Example St", "city": "Denver",
        "state": "CO", "zip": "00000", "email": "ham@example.org", "notBefore": "2025-01-01" });
    let (status, text) = rs
        .ask(
            "POST",
            "/api/setup/certificate/request",
            Some(request.clone()),
        )
        .await;
    assert_eq!(status, 422, "{text}");
    assert!(text.contains("Certificate key passphrase"), "{text}");
    assert_eq!(
        secrets(&a)["TQSL_KEY_PASSWORD"],
        before["TQSL_KEY_PASSWORD"]
    );
    let (status, text) = put(&rs, json!({ "TQSL_KEY_PASSWORD": "invented-pass-0001" })).await; // gitleaks:allow (invented)
    assert_eq!(status, 200, "{text}");
    let (status, text) = rs
        .ask("POST", "/api/setup/certificate/request", Some(request))
        .await;
    assert_eq!(status, 200, "{text}\n{}", rs.log_text());
    rs.stop();
}

#[tokio::test]
async fn unlike_typescript_a_wrong_p12_passphrase_does_not_replace_the_saved_one() {
    let d = Data::seeded().await;
    std::fs::create_dir_all(d.dir.path().join("data/tqsl")).unwrap();
    std::fs::write(
        d.dir.path().join("data/tqsl/fake.json"),
        json!({ "certs": ["N0CALL\tdxcc=291\tstatus=active\tserial=1001\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30"],
            "import": { "password": "invented-right-0001" } }) // gitleaks:allow (invented)
        .to_string(),
    )
    .unwrap();
    let rs = d.start(Kind::Alone, &[]).await;
    let (status, text) = rs
        .ask(
            "PUT",
            "/api/settings",
            Some(json!({ "P12_PASSWORD": "invented-saved-0001" })), // gitleaks:allow (invented)
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let saved = secrets(&d)["P12_PASSWORD"].clone();
    let up = async |pass: &str| {
        let res = reqwest::Client::new()
            .post(format!(
                "{}/api/setup/certificate/upload?name=n0call.p12",
                rs.base
            ))
            .header("x-w1giv", "1")
            .header("x-p12-password", pass)
            .body(b"invented p12".to_vec())
            .send()
            .await
            .unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    };
    let (status, text) = up("invented-wrong-0001").await; // gitleaks:allow (invented)
    assert_eq!(status, 200, "{text}");
    assert!(text.contains("\"installed\":false"), "{text}");
    assert_eq!(secrets(&d)["P12_PASSWORD"], saved, "a wrong one was saved");
    // the same file again at once, with the right one: no six hour wait, and now it is kept
    let (status, text) = up("invented-right-0001").await; // gitleaks:allow (invented)
    assert_eq!(status, 200, "{text}");
    assert!(
        text.contains("\"installed\":true"),
        "{text}\n{}",
        rs.log_text()
    );
    assert!(text.contains("backup"), "{text}");
    assert_ne!(secrets(&d)["P12_PASSWORD"], saved);
    rs.stop();
}

#[tokio::test]
async fn stations_with_leading_zeros_and_a_byte_order_mark_are_read_and_saved_as_there() {
    let a = Data::seeded().await;
    std::fs::write(
        a.dir.path().join("stations.yaml"),
        "\u{feff}callsign: N0CALL\nstations:\n  - id: 007\n    name: 010\n    grid: DM79wa\n    county: '007'\n    rig: Model 007\n    cq_zone: 04\n",
    )
    .unwrap();
    let b = a.copy();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let both = async |method: &str, path: &str, body: Option<Value>| {
        let x = ts.ask(method, path, body.clone()).await;
        let y = rs.ask(method, path, body).await;
        assert_eq!(x, y, "{method} {path}\n{}", rs.log_text());
        x
    };
    let (status, text) = both("GET", "/api/stations", None).await;
    assert_eq!(status, 200, "{text}");
    assert!(text.contains("\"id\":\"7\""), "{text}");
    // a save works on the file with the mark, and reads back the same
    let (status, text) = both(
        "POST",
        "/api/stations",
        Some(json!({ "name": "Cabin", "grid": "DN70aa", "callsign": "N0CALL" })),
    )
    .await;
    assert_eq!(status, 200, "{text}");
    both("GET", "/api/stations", None).await;
    ts.stop();
    rs.stop();
}

/// A log this server made with every kind of write, then the TypeScript server on the same files; and World Radio
/// League with one profile (`/v1/me` names the logbook), a damaged contact among what it already holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_typescript_server_reads_what_this_one_wrote_and_wrl_gets_no_damaged_contact() {
    let d = Data::new(Some(
        "callsign: N0CALL\nstations:\n  - id: home\n    name: Home\n    grid: DM79wa\n    upload: true\n    tqsl_location: Home DM79wa\n",
    ));
    let (svc, lt) = (services(&d), lotw(&d));
    let base = format!("http://127.0.0.1:{}", svc.port);
    let lotw_base = format!("http://127.0.0.1:{}", lt.port);
    let urls = [
        ("QRZ_LOGBOOK_URL", format!("{base}/qrz/api")),
        ("CLUBLOG_API_URL", format!("{base}/clublog/v1")),
        ("HAMQTH_API_URL", format!("{base}/hamqth/v2")),
        ("WRL_API_URL", format!("{base}/wrl")),
    ];
    let mut env: Vec<(&str, &str)> = urls.iter().map(|(k, v)| (*k, v.as_str())).collect();
    env.extend([
        ("QRZ_LOGBOOKS", "home=invented-qrz-key-0001"), // gitleaks:allow (invented)
        ("LOTW_USERNAME", "n0call"),
        ("LOTW_PASSWORD", "invented-pass"), // gitleaks:allow (invented)
        ("LOTW_BASE_URL", lotw_base.as_str()),
        ("TQSL_KEY_PASSWORD", "invented-pass"), // gitleaks:allow (invented)
        ("W1GIV_SERVICE_GAP_MS", "0"),
        ("W1GIV_KICK_DELAY_MS", "86400000"),
        ("W1GIV_START_KICK_MS", "86400000"),
        ("W1GIV_CONFIRM_DELAY_MS", "10"),
        ("W1GIV_RUST_SCHEDULE", "off"),
    ]);
    let rs = d.start(Kind::Alone, &env).await;
    let ok = async |method: &str, path: &str, body: Option<Value>| {
        let (status, text) = rs.ask(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {text}\n{}", rs.log_text());
        text
    };
    let qsos: Vec<Value> = (1..=5)
        .map(|i| {
            json!({ "CALL": format!("K{i}ABC"), "BAND": "20M", "MODE": "FT8", "FREQ": "14.074000",
                "QSO_DATE": "20250301", "TIME_ON": format!("1{i}0000") })
        })
        .collect();
    ok("POST", "/api/qsos", Some(json!(qsos))).await;
    let res = reqwest::Client::new()
        .post(format!("{}/api/import?name=x.adi", rs.base))
        .header("x-w1giv", "1")
        .header("content-type", "text/plain")
        .body("<CALL:6>K6ABCD <BAND:3>40M <FREQ:5>7.030 <MODE:2>CW <QSO_DATE:8>20250302 <TIME_ON:6>010000 <NAME:5>Zo\u{eb}!! <EOR>\n")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    ok("PUT", "/api/settings", Some(json!({ "CLUBLOG_TOKEN": "invented-clublog-token-0001", "HAMQTH_API_KEY": "invented-hamqth-key-0001", "WRL_API_KEY": "invented-wrl-key-0001" }))).await; // gitleaks:allow (invented)
    ok("PUT", "/api/settings", Some(json!({ "SYNC_AT": "04:10" }))).await;
    for path in [
        "/api/qrz/sync",
        "/api/clublog/sync",
        "/api/hamqth/sync",
        "/api/wrl/sync",
        "/api/sync",
    ] {
        let text = ok("POST", path, None).await;
        assert!(
            !text.contains("\"ok\":false"),
            "{path}: {text} {}",
            said(&d, "svc.log")
        );
        assert!(!text.contains("\"ok\":false"), "{path}: {text}");
    }
    assert!(
        said(&d, "svc.log").contains("/wrl/v1/me"),
        "{}",
        said(&d, "svc.log")
    );
    ok("PUT", "/api/qsos/1", Some(json!({ "comment": "edited" }))).await;
    let v: Value = serde_json::from_str(&ok("DELETE", "/api/qsos/2", None).await).unwrap();
    if let Some(undo) = v["undo"].as_i64() {
        ok("POST", &format!("/api/qsos/restore/{undo}"), None).await;
    }
    ok("DELETE", "/api/qsos/3", None).await;
    ok(
        "POST",
        "/api/stations",
        Some(json!({ "name": "Cabin", "grid": "DN70aa", "callsign": "N0CALL" })),
    )
    .await;
    ok(
        "PUT",
        "/api/stations/cabin",
        Some(json!({ "name": "Lake", "state": "CO" })),
    )
    .await;
    ok("DELETE", "/api/stations/cabin", None).await;
    let paths = [
        "/api/qsos",
        "/api/qsos.adi",
        "/api/qsos/1",
        "/api/stations",
        "/api/settings",
        "/api/qrz",
        "/api/clublog",
        "/api/hamqth",
        "/api/wrl",
    ];
    let mut mine = vec![];
    for path in paths {
        mine.push(ok("GET", path, None).await);
    }
    let _ = ok;
    rs.stop();
    let other = d.copy();
    let ts = other.start(Kind::Ts, &env).await;
    for (path, mine) in paths.iter().zip(&mine) {
        let (status, text) = ts.ask("GET", path, None).await;
        assert_eq!(status, 200, "{path}: {text}\n{}", ts.log_text());
        assert_eq!(&text, mine, "{path}");
    }
    let (status, text) = ts
        .ask("PUT", "/api/qsos/1", Some(json!({ "comment": "there" })))
        .await;
    assert_eq!(status, 200, "{text}");
    ts.stop();
    // World Radio League holds contact 4; it is damaged, and another is edited so a run has work to do
    d.db()
        .execute("UPDATE qsos SET fields = '{not json' WHERE id = 4", [])
        .unwrap();
    let held = count(
        &d,
        "SELECT COUNT(*) FROM wrl_qsos WHERE qso_id = 4 AND wrl_id IS NOT NULL",
    );
    assert_eq!(held, 1);
    let sent = said(&d, "svc.log").len();
    let rs = d.start(Kind::Alone, &env).await;
    for (method, path, body) in [
        ("PUT", "/api/qsos/5", Some(json!({ "rstSent": "-07" }))),
        ("POST", "/api/wrl/sync", None),
    ] {
        let (status, text) = rs.ask(method, path, body).await;
        assert_eq!(status, 200, "{path}: {text}\n{}", rs.log_text());
    }
    rs.stop();
    let after = said(&d, "svc.log")[sent..].to_string();
    assert!(after.contains("PATCH") && after.contains("-07"), "{after}");
    // what was deleted by hand comes off; the damaged one does not
    let there: String = d
        .db()
        .query_row("SELECT wrl_id FROM wrl_qsos WHERE qso_id = 4", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!after.contains("K4ABC"), "{after}");
    assert!(
        !after.contains(&format!("/wrl/v1/contacts/{there}\"")),
        "{there}: {after}"
    );
    assert_eq!(
        count(
            &d,
            "SELECT COUNT(*) FROM wrl_qsos WHERE qso_id = 4 AND wrl_id IS NOT NULL"
        ),
        held
    );
}

/// TrustedQSL's own words for a .p12 it has installed already (openssl_cert.cpp, 2.8.1), as the helper prints them.
const DUPLICATE: &str = "result: Duplicate Trusted Root Authority certificate:   Invented Root\nresult: Duplicate Certificate Authority certificate:   Invented CA\nresult: Duplicate Callsign certificate:   N0CALL  DXCC = 291\n";

#[tokio::test]
async fn unlike_typescript_a_certificate_installed_before_is_not_tried_for_ever() {
    for (words, before) in [
        (DUPLICATE.to_string(), true),
        (
            format!(
                "{DUPLICATE}result: A newer certificate for this callsign is already installed\n"
            ),
            false,
        ),
        (String::new(), false),
    ] {
        let d = Data::seeded().await;
        let dir = d.dir.path().join("data");
        std::fs::create_dir_all(dir.join("tqsl")).unwrap();
        std::fs::create_dir_all(dir.join("inbox")).unwrap();
        std::fs::write(
            dir.join("tqsl/fake.json"),
            json!({ "certs": ["N0CALL\tdxcc=291\tstatus=active\tserial=1001\tqso_from=2015-01-01\tqso_to=\texpires=2028-06-30"],
                "import": { "code": 1, "stdout": words } })
            .to_string(),
        )
        .unwrap();
        std::fs::write(dir.join("inbox/W1GIV.p12"), b"invented p12").unwrap();
        let failures = "SELECT count(*) FROM events WHERE kind = 'certificate' AND NOT ok";
        let had = count(&d, failures);
        let (code, text) = command(&d, &["inbox"]);
        assert_eq!(code, 0, "{text}");
        assert_eq!(
            count(&d, failures) - had,
            i64::from(!before),
            "{words}: {text}"
        );
        let state: String = d
            .db()
            .query_row("SELECT v FROM state WHERE k LIKE 'inbox.%'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(
            state.contains(&format!("\"ok\":{before}")),
            "{words}: {state}"
        );
        assert_eq!(
            text.contains("\"detail\": \"already installed"),
            before,
            "{text}"
        );
    }
}

#[tokio::test]
async fn an_address_taken_off_the_wsjtx_list_is_shut_out_at_once() {
    let d = Data::seeded().await;
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rs = d
        .start(
            Kind::Alone,
            &[
                ("W1GIV_WSJTX_PORT", &port.to_string()),
                // the hub's own look at the settings is far off: the save itself has to be what counts
                ("W1GIV_HUB_ENV_MS", "3600000"),
            ],
        )
        .await;
    let from = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let status = |id: &str| {
        // only a real Status starts an instance
        let bytes = w1giv_core::wsjtx::codec::status(
            id,
            &w1giv_core::wsjtx::types::Status {
                dial_hz: 14_074_000.0,
                mode: "FT8".into(),
                de_call: "N0CALL".into(),
                de_grid: "DM79".into(),
                ..Default::default()
            },
        );
        from.send_to(&bytes, ("127.0.0.1", port)).unwrap();
    };
    let listed = async |id: &str| {
        let (status, text) = rs.ask("GET", "/api/wsjtx", None).await;
        assert_eq!(status, 200, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        v["instances"].to_string().contains(id)
    };
    let heard = async |id: &str| {
        for _ in 0..200 {
            status(id);
            if listed(id).await {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
    };
    let allow = async |v: &str| {
        let (status, text) = rs
            .ask(
                "PUT",
                "/api/settings",
                Some(json!({ "W1GIV_WSJTX_ALLOW": v })),
            )
            .await;
        assert_eq!(status, 200, "{text}");
    };
    assert!(
        heard("first").await,
        "{}\n{}",
        rs.ask("GET", "/api/wsjtx", None).await.1,
        rs.log_text()
    );
    allow("192.0.2.0/24").await;
    for _ in 0..20 {
        status("shutout");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!listed("shutout").await, "it still talks to the link");
    allow("127.0.0.0/8").await;
    assert!(heard("back").await, "{}", rs.log_text());
    assert!(!listed("shutout").await);
    rs.stop();
}

#[tokio::test]
async fn cert_backup_uses_the_passphrase_the_app_stored() {
    let d = Data::seeded().await;
    let rs = d.start(Kind::Alone, &[]).await;
    let (status, text) = rs
        .ask(
            "PUT",
            "/api/settings",
            Some(json!({ "P12_PASSWORD": "invented-saved-0001", "TQSL_KEY_PASSWORD": "invented-key-0001" })), // gitleaks:allow (invented)
        )
        .await;
    assert_eq!(status, 200, "{text}");
    rs.stop();
    let (code, text) = command(&d, &["cert", "backup", "out.p12"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        !text.contains("invented-"),
        "a passphrase was printed: {text}"
    );
}
