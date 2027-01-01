//! The card manager's own routes (`/api/qsl/desk/...`), on an invented log made with the TypeScript schema, and the
//! TypeScript server reading that log again afterwards. Nothing here reaches outside: QRZ is a stand-in in this process.
//!
//! `cargo test -p w1giv-server --test qsl_desk` needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/harness.rs"]
mod harness;

use harness::{root, start_ts, support};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Command;
use w1giv_server::{Options, serve};

fn skip() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1")
}

struct Desk {
    _server: harness::Server,
    client: reqwest::Client,
    port: u16,
    work: tempfile::TempDir,
    db: PathBuf,
}

/// A contact: call, station, band, mode, day, extra fields.
fn qso(c: &Connection, id: i64, station: &str, call: &str, band: &str, ts: &str, fields: Value) {
    c.execute(
        "INSERT INTO qsos (id, station, call, band, mode, mode_group, ts, freq, source, fields, created_at, updated_at) VALUES (?, ?, ?, ?, 'FT8', 'DATA', ?, '14.074', 'manual', ?, ?, ?)",
        params![id, station, call, band, ts, fields.to_string(), ts, ts],
    )
    .unwrap();
}

fn known(c: &Connection, call: &str, fields: Value, raw: Value) {
    c.execute(
        "INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', '2025-06-01T00:00:00.000Z', 1, ?)",
        params![call, json!({ "fields": fields, "raw": raw, "notes": [] }).to_string()],
    )
    .unwrap();
}

fn address(name: &str, city: &str, state: &str) -> Value {
    json!({ "name": name, "street": "12 Invented Road", "city": city, "state": state, "zip": "12345", "country": "United States" })
}

fn seed(c: &Connection) {
    let f = |state: &str, dxcc: &str| json!({ "STATE": state, "DXCC": dxcc, "RST_SENT": "-05", "RST_RCVD": "-12" });
    // Ohio: two candidates, K8AAA says paper, K8BBB says nothing
    qso(
        c,
        1,
        "home",
        "K8AAA",
        "20m",
        "2025-03-01T01:02:00.000Z",
        f("OH", "291"),
    );
    qso(
        c,
        2,
        "home",
        "K8AAA/P",
        "40m",
        "2025-03-02T01:02:00.000Z",
        f("OH", "291"),
    );
    qso(
        c,
        3,
        "home",
        "K8AAA",
        "15m",
        "2025-03-03T01:02:00.000Z",
        f("OH", "291"),
    );
    qso(
        c,
        4,
        "home",
        "K8AAA",
        "10m",
        "2025-03-04T01:02:00.000Z",
        f("OH", "291"),
    );
    qso(
        c,
        5,
        "home",
        "K8BBB",
        "20m",
        "2025-04-01T01:02:00.000Z",
        f("OH", "291"),
    );
    // wants an envelope, bureau only, says no cards, portable of an archive station
    qso(
        c,
        6,
        "home",
        "W9ENV",
        "20m",
        "2025-03-05T01:02:00.000Z",
        f("IL", "291"),
    );
    qso(
        c,
        7,
        "home",
        "W5BUR",
        "20m",
        "2025-03-05T02:02:00.000Z",
        f("TX", "291"),
    );
    qso(
        c,
        8,
        "home",
        "W4NOC",
        "20m",
        "2025-03-05T03:02:00.000Z",
        f("FL", "291"),
    );
    qso(
        c,
        9,
        "oldqth",
        "K1OLD",
        "20m",
        "2015-03-05T03:02:00.000Z",
        f("MA", "291"),
    );
    // Germany, confirmed nowhere; Japan already confirmed on LoTW
    qso(
        c,
        10,
        "home",
        "DL1AAA",
        "20m",
        "2025-02-01T03:02:00.000Z",
        f("", "230"),
    );
    qso(
        c,
        11,
        "home",
        "JA1AAA",
        "20m",
        "2025-02-02T03:02:00.000Z",
        f("", "339"),
    );
    c.execute("UPDATE qsos SET lotw_qsl = 1 WHERE id = 11", [])
        .unwrap();
    // damaged and odd rows: none of them may break a list
    qso(
        c,
        12,
        "home",
        "K0BAD",
        "20m",
        "2025-02-03T03:02:00.000Z",
        json!({}),
    );
    c.execute(
        "UPDATE qsos SET fields = '{not json', defaults = 'x' WHERE id = 12",
        [],
    )
    .unwrap();
    qso(
        c,
        13,
        "home",
        "ÅÄÖ1",
        "20m",
        "junk",
        json!({ "STATE": 5, "DXCC": "x" }),
    );
    c.execute("INSERT INTO lookup_cache (call, source, at, found, data) VALUES ('K0BAD', 'qrz', 'x', 1, 'nonsense')", []).unwrap();
    known(
        c,
        "K8AAA",
        address("Ann Example", "Dayton", "OH"),
        json!({ "qslmgr": "DIRECT OR LOTW" }),
    );
    known(c, "K8BBB", address("Bo Example", "Akron", "OH"), json!({}));
    known(
        c,
        "W9ENV",
        address("Cy Example", "Peoria", "IL"),
        json!({ "qslmgr": "DIRECT WITH SASE" }),
    );
    known(
        c,
        "W5BUR",
        address("Di Example", "Austin", "TX"),
        json!({ "qslmgr": "VIA BURO" }),
    );
    known(
        c,
        "W4NOC",
        address("Ed Example", "Tampa", "FL"),
        json!({ "qslmgr": "VIA LOTW ONLY NO CARDS PLEASE" }),
    );
    known(
        c,
        "DL1AAA",
        json!({ "name": "Fritz Beispiel", "street": "Musterweg 3", "city": "Musterstadt", "zip": "10115", "country": "Germany" }),
        json!({ "qslmgr": "QSL DIRECT OK" }),
    );
    known(
        c,
        "K1OLD",
        address("Old Example", "Boston", "MA"),
        json!({ "qslmgr": "DIRECT" }),
    );
}

async fn desk() -> Desk {
    desk_with(&[]).await
}

async fn desk_with(more: &[(&str, &str)]) -> Desk {
    desk_seeded(more, &|_| {}).await
}

/// `extra` adds contacts before the server starts: its background reading plans its work at the first step, and not
/// again for ten minutes.
async fn desk_seeded(more: &[(&str, &str)], extra: &dyn Fn(&Connection)) -> Desk {
    let work = tempfile::tempdir().unwrap();
    let db = work.path().join("w1giv.sqlite");
    let made = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("make-db.ts"))
        .arg(&db)
        .current_dir(root())
        .status()
        .unwrap();
    assert!(made.success());
    {
        let c = Connection::open(&db).unwrap();
        seed(&c);
        extra(&c);
    }
    let mut env: HashMap<String, String> = [
        ("W1GIV_DATA", work.path().to_str().unwrap()),
        ("W1GIV_DB", db.to_str().unwrap()),
        (
            "W1GIV_STATIONS",
            root().join("test/fixtures/stations.yaml").to_str().unwrap(),
        ),
        ("W1GIV_APP_ROOT", root().to_str().unwrap()),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z"),
        ("W1GIV_DXCLUSTER", "off"),
        ("W1GIV_RBN", "0"),
        ("W1GIV_POTA", "0"),
        ("W1GIV_CALLOOK", "off"),
        ("W1GIV_CTY_URL", "off"),
        ("W1GIV_WSJTX_PORT", "off"),
        ("W1GIV_PSK_MQTT", "off"),
        ("W1GIV_PSK_URL", "http://127.0.0.1:9"),
        ("W1GIV_SOLAR_URL", "http://127.0.0.1:9"),
        ("SATS_TLE_URL", "http://127.0.0.1:9"),
        ("SATS_TX_URL", "off"),
        ("LOTW_BASE_URL", "http://127.0.0.1:9"),
        ("W1GIV_QRZ_XML_URL", "http://127.0.0.1:9"),
        ("W1GIV_QSL_FETCH", "off"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for (k, v) in more {
        env.insert(k.to_string(), v.to_string());
    }
    let o = Options {
        env,
        ts_url: "http://127.0.0.1:9".into(),
        app_root: root(),
    };
    let (addr, task) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    Desk {
        _server: harness::Server(task),
        client: reqwest::Client::builder()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .build()
            .unwrap(),
        port: addr.port(),
        work,
        db,
    }
}

impl Desk {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/api/qsl/desk/{path}", self.port)
    }
    async fn send(&self, method: &str, path: &str, ct: &str, body: Vec<u8>) -> (u16, Value) {
        let r = self
            .client
            .request(method.parse().unwrap(), self.url(path))
            .header("X-W1GIV", "1")
            .header("Content-Type", ct)
            .body(body)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (
            status,
            serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null),
        )
    }
    async fn get(&self, path: &str) -> Value {
        let (s, v) = self.send("GET", path, "application/json", vec![]).await;
        assert_eq!(s, 200, "GET {path}: {v}");
        v
    }
    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (s, v) = self
            .send(
                method,
                path,
                "application/json",
                body.to_string().into_bytes(),
            )
            .await;
        assert_eq!(s, 200, "{method} {path} {body}: {v}");
        v
    }
    async fn refused(&self, method: &str, path: &str, body: Value) -> String {
        let (s, v) = self
            .send(
                method,
                path,
                "application/json",
                body.to_string().into_bytes(),
            )
            .await;
        assert_eq!(s, 422, "{method} {path} {body}: {v}");
        v["error"].as_str().unwrap().to_string()
    }
    async fn upload(&self, query: &str, bytes: Vec<u8>) -> (u16, Value) {
        self.send(
            "POST",
            &format!("files?{query}"),
            "application/octet-stream",
            bytes,
        )
        .await
    }
    fn sql(&self) -> Connection {
        let c = Connection::open(&self.db).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        c
    }
}

fn calls(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|x| x["call"].as_str().unwrap())
        .collect()
}

fn jpeg(seed: u8) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xe0];
    v.extend((0..300).map(|i| (i as u8).wrapping_mul(seed)));
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn suggests_new_states_and_countries_first_and_keeps_the_others_apart() {
    if skip() {
        return;
    }
    let d = desk().await;
    let v = d.get("send").await;
    let ohio = v["newState"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["state"] == "OH")
        .expect("Ohio");
    // the one that says paper beats the newer one that says nothing
    assert_eq!(ohio["call"], "K8AAA");
    assert_eq!(ohio["alternates"], json!(["K8BBB"]));
    assert_eq!(ohio["want"], "New state: Ohio");
    assert_eq!(ohio["verdict"], "replies");
    assert_eq!(ohio["evidence"][0]["words"], "DIRECT OR LOTW");
    assert_eq!(ohio["picks"].as_array().unwrap().len(), 3);
    assert_eq!(ohio["contacts"], 4);
    assert_eq!(
        ohio["address"],
        json!([
            "ATTN K8AAA",
            "ANN EXAMPLE",
            "12 INVENTED ROAD",
            "DAYTON OH 12345"
        ])
    );
    let germany = &v["newCountry"][0];
    assert_eq!(
        (germany["call"].as_str(), germany["stamp"].as_str()),
        (Some("DL1AAA"), Some("intl"))
    );
    assert_eq!(
        germany["address"].as_array().unwrap().last().unwrap(),
        "GERMANY"
    );
    assert_eq!(calls(&v["envelope"]), ["W9ENV"]);
    let all: Vec<&str> = ["newState", "newCountry", "others"]
        .iter()
        .flat_map(|k| calls(&v[*k]))
        .collect();
    for not in ["W9ENV", "W5BUR", "W4NOC", "K1OLD", "JA1AAA"] {
        assert!(!all.contains(&not), "{not} in {all:?}");
    }
    assert_eq!(v["counts"]["overseasConfirmed"], 1);
    assert_eq!(v["counts"]["bureau"], 1);
    assert_eq!(v["counts"]["suspected"], 1);
    let check = d.get("check").await;
    assert_eq!(calls(&check), ["W4NOC"]);
    assert_eq!(check[0]["reasons"], json!(["suspected"]));
    assert_eq!(
        check[0]["evidence"][0]["words"],
        "VIA LOTW ONLY NO CARDS PLEASE"
    );
    let o = d.get("overview").await;
    assert_eq!(
        (
            o["states"].as_u64(),
            o["postageUs"].as_i64(),
            o["postageIntl"].as_i64()
        ),
        (Some(0), Some(65), Some(175))
    );
    assert_eq!(o["check"], 1);
    for path in [
        "marks",
        "cards",
        "stats",
        "awards",
        "files",
        "settings",
        "sheet",
        "station?call=K0BAD",
        "station?call=K8AAA%2FP",
    ] {
        d.get(path).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn marks_are_his_alone_and_can_be_undone() {
    if skip() {
        return;
    }
    let d = desk().await;
    // nothing marks by itself, however sure the words are
    d.get("send").await;
    d.get("check").await;
    let n: i64 = d
        .sql()
        .query_row("SELECT COUNT(*) FROM qsl_marks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
    let r = d
        .ok(
            "PUT",
            "mark",
            json!({ "call": "w4noc", "mark": "no", "reason": "page says so" }),
        )
        .await;
    assert_eq!(r["previous"], Value::Null);
    assert_eq!(d.get("check").await, json!([]));
    assert_eq!(d.get("station?call=W4NOC").await["verdict"], "confirmed_no");
    assert_eq!(d.get("send").await["counts"]["confirmedNo"], 1);
    let list = d.get("marks").await;
    assert_eq!(
        (
            list[0]["call"].as_str(),
            list[0]["reason"].as_str(),
            list[0]["date"].as_str()
        ),
        (Some("W4NOC"), Some("page says so"), Some("2025-06-14"))
    );
    // his yes beats the words
    let r = d
        .ok("PUT", "mark", json!({ "call": "W4NOC", "mark": "yes" }))
        .await;
    assert_eq!(r["previous"]["mark"], "no");
    assert_eq!(
        d.get("station?call=W4NOC").await["verdict"],
        "confirmed_yes"
    );
    assert!(calls(&d.get("send").await["newState"]).contains(&"W4NOC"));
    // by way of a manager: the mark names them, and undo hands the same word back
    d.ok(
        "PUT",
        "mark",
        json!({ "call": "W4NOC", "mark": "via K1ABC" }),
    )
    .await;
    let r = d
        .ok("PUT", "mark", json!({ "call": "W4NOC", "mark": "yes" }))
        .await;
    assert_eq!(r["previous"]["mark"], "via K1ABC");
    d.ok("PUT", "mark", json!({ "call": "W4NOC", "mark": "" }))
        .await;
    assert_eq!(d.get("marks").await, json!([]));
    assert_eq!(
        d.get("station?call=W4NOC").await["history"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    // ask me later, and back
    d.ok("PUT", "snooze", json!({ "call": "W4NOC", "kind": "ask" }))
        .await;
    assert_eq!(d.get("check").await, json!([]));
    d.ok(
        "PUT",
        "snooze",
        json!({ "call": "W4NOC", "kind": "ask", "off": true }),
    )
    .await;
    assert_eq!(calls(&d.get("check").await), ["W4NOC"]);
    // not now
    d.ok("PUT", "snooze", json!({ "call": "K8AAA", "kind": "hide" }))
        .await;
    let v = d.get("send").await;
    assert_eq!(calls(&v["hidden"]), ["K8AAA"]);
    assert_eq!(v["hidden"][0]["until"], "2025-09-12");
    assert!(calls(&v["newState"]).contains(&"K8BBB"));
    for bad in [
        json!({}),
        json!({ "call": "A B", "mark": "no" }),
        json!({ "call": "K1ABC", "mark": "maybe" }),
    ] {
        d.refused("PUT", "mark", bad).await;
    }
    d.refused("PUT", "snooze", json!({ "call": "K1ABC", "kind": "ever" }))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_copy_sheet_mail_and_their_card() {
    if skip() {
        return;
    }
    let d = desk().await;
    d.ok("PUT", "settings", json!({ "stockUs": 2, "stockIntl": 0 }))
        .await;
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "calls": ["K8AAA", "DL1AAA", "K8AAA"] }),
        )
        .await;
    assert_eq!(q["queued"].as_array().unwrap().len(), 2);
    let again = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    assert_eq!(again["skipped"][0]["why"], "already in the queue");
    let ohio = q["queued"][0]["cardId"].as_i64().unwrap();
    let germany = q["queued"][1]["cardId"].as_i64().unwrap();
    let extras: i64 = d
        .sql()
        .query_row(
            "SELECT COUNT(*) FROM qsl_card_qsos WHERE card_id = ?",
            [ohio],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(extras, 2);
    let o = d.get("overview").await;
    assert_eq!(
        (
            o["toWrite"].as_u64(),
            o["needUs"].as_u64(),
            o["needIntl"].as_u64()
        ),
        (Some(2), Some(1), Some(1))
    );

    let s = d.get(&format!("sheet?ids={germany},{ohio}")).await;
    assert_eq!(s["myCall"], "N0CALL");
    assert_eq!(s["sheets"][0]["cardId"].as_i64(), Some(germany));
    assert_eq!(s["sheets"][0]["stamp"], "intl");
    let sheet = &s["sheets"][1];
    assert_eq!(
        sheet["address"],
        json!([
            "ATTN K8AAA",
            "ANN EXAMPLE",
            "12 INVENTED ROAD",
            "DAYTON OH 12345"
        ])
    );
    assert_eq!(sheet["boxes"][0]["lines"], json!(["K8AAA"]));
    assert_eq!(sheet["rows"], 3);
    assert_eq!(sheet["contacts"].as_array().unwrap().len(), 3);
    assert_eq!(sheet["others"].as_array().unwrap().len(), 1);
    assert_eq!(sheet["problems"], json!([]));

    // other contacts chosen by hand
    d.ok(
        "PUT",
        &format!("card/{ohio}"),
        json!({ "contacts": [1, 2], "remark": "Hello" }),
    )
    .await;
    let s = d.get(&format!("sheet?ids={ohio}")).await;
    assert_eq!(s["sheets"][0]["contacts"].as_array().unwrap().len(), 2);
    assert_eq!(s["sheets"][0]["remark"], "Hello");
    d.refused("PUT", &format!("card/{ohio}"), json!({ "contacts": [5] }))
        .await;
    d.refused(
        "PUT",
        &format!("card/{ohio}"),
        json!({ "contacts": [1, 2, 3, 4] }),
    )
    .await;
    d.refused("PUT", &format!("card/{ohio}"), json!({ "contacts": [] }))
        .await;
    d.ok("PUT", &format!("card/{ohio}"), json!({ "written": true }))
        .await;
    assert_eq!(d.get("overview").await["written"], 1);

    let m = d
        .ok(
            "POST",
            "mail",
            json!({ "ids": [ohio, germany], "at": "2025-06-13" }),
        )
        .await;
    assert_eq!(m["cents"], 65 + 175);
    let twice = d.ok("POST", "mail", json!({ "ids": [ohio] })).await;
    assert_eq!(
        (twice["alreadyMailed"].as_u64(), twice["cents"].as_i64()),
        (Some(1), Some(0))
    );
    let o = d.get("overview").await;
    assert_eq!(
        (
            o["mailed"].as_u64(),
            o["stockUs"].as_i64(),
            o["stockIntl"].as_i64()
        ),
        (Some(2), Some(1), Some(0))
    );
    d.refused("PUT", &format!("card/{ohio}"), json!({ "contacts": [1] }))
        .await;
    d.ok("POST", "unmail", json!({ "ids": [germany] })).await;
    // there was no international stamp to take, so none comes back; the card is still the written one only if it was
    assert_eq!(d.get("overview").await["stockIntl"], 0);
    d.refused("POST", "mail", json!({ "ids": [ohio], "at": "2031-01-01" }))
        .await;
    d.refused("POST", "mail", json!({ "ids": [99999] })).await;
    d.refused("POST", "mail", json!({ "ids": ["1"] })).await;

    // their card arrives: the mark he had set goes, and the answer says so
    d.ok("PUT", "mark", json!({ "call": "K8AAA", "mark": "no" }))
        .await;
    let r = d
        .ok(
            "POST",
            "received",
            json!({ "cardId": ohio, "at": "2025-06-14" }),
        )
        .await;
    assert_eq!(
        (r["markCleared"].as_bool(), r["card"]["state"].as_str()),
        (Some(true), Some("answered"))
    );
    assert_eq!(d.get("marks").await, json!([]));
    let a = d.get("awards").await;
    let oh = a["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["state"] == "OH")
        .unwrap();
    assert_eq!(oh["call"], "K8AAA");
    let stats = d.get("stats").await;
    assert_eq!(
        stats["overall"],
        json!({ "name": "All cards", "settled": 1, "answered": 1 })
    );
    assert_eq!(stats["medianDays"], 1);
    // a card that came first is ours to write; with no reply owed it is not
    let r = d.ok("POST", "received", json!({ "qsoId": 7 })).await;
    assert_eq!(
        (&r["card"]["state"], &r["card"]["owed"]),
        (&json!("write"), &json!(true))
    );
    let id = r["card"]["id"].as_i64().unwrap();
    d.ok("PUT", &format!("card/{id}"), json!({ "noReply": true }))
        .await;
    assert_eq!(d.get("overview").await["owed"], 0);
    d.refused("DELETE", &format!("card/{id}"), json!({})).await;
    // the card only existed for that receipt: it goes with it
    d.ok("POST", "not-received", json!({ "cardId": id })).await;
    d.refused("DELETE", &format!("card/{id}"), json!({})).await;
    d.ok("DELETE", &format!("card/{germany}"), json!({})).await;
    d.refused("POST", "received", json!({ "qsoId": 424242 }))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_unanswered_past_the_limit_only_asks() {
    if skip() {
        return;
    }
    let d = desk().await;
    let q = d
        .ok("POST", "queue", json!({ "calls": ["K8BBB", "DL1AAA"] }))
        .await;
    let ids: Vec<i64> = q["queued"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["cardId"].as_i64().unwrap())
        .collect();
    // 190 days: past the US limit, not the overseas one
    d.sql()
        .execute("UPDATE qsos SET ts = '2024-11-01T00:00:00Z' WHERE id IN (SELECT qso_id FROM qsl_cards) OR id IN (SELECT qso_id FROM qsl_card_qsos)", [])
        .unwrap();
    d.ok("POST", "mail", json!({ "ids": ids, "at": "2024-12-06" }))
        .await;
    let check = d.get("check").await;
    let k = check
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["call"] == "K8BBB")
        .expect("asked");
    assert_eq!(k["reasons"], json!(["overdue"]));
    assert!(!calls(&check).contains(&"DL1AAA"));
    assert_eq!(d.get("marks").await, json!([]));
    d.ok("PUT", "mark", json!({ "call": "K8BBB", "mark": "no" }))
        .await;
    assert!(!calls(&d.get("check").await).contains(&"K8BBB"));
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_are_checked_and_a_damaged_layout_is_the_common_one() {
    if skip() {
        return;
    }
    let d = desk().await;
    let v = d.get("settings").await;
    assert_eq!(
        v["layout"]["contact_rows"]
            .as_u64()
            .or(v["layout"]["contactRows"].as_u64()),
        Some(3)
    );
    let mut layout = v["layout"].clone();
    layout["fields"] = json!([{ "no": 1, "label": "To", "value": "to_radio" }]);
    d.ok(
        "PUT",
        "settings",
        json!({ "layout": layout, "postageUs": 66 }),
    )
    .await;
    let v = d.get("settings").await;
    assert_eq!(v["layout"]["fields"].as_array().unwrap().len(), 1);
    assert_eq!(v["postageUs"], 66);
    for bad in [
        json!({ "postageUs": 0 }),
        json!({ "stockUs": -1 }),
        json!({ "stockUs": 1.5 }),
        json!({ "fetch": "yes" }),
        json!({ "layout": 5 }),
        json!({ "layout": { "fields": [{ "no": 1, "label": "x", "value": "nothing" }] } }),
        // one bad part: nothing is saved
        json!({ "postageUs": 70, "postageIntl": 0 }),
    ] {
        d.refused("PUT", "settings", bad).await;
    }
    assert_eq!(d.get("settings").await["postageUs"], 66);
    d.sql()
        .execute("UPDATE state SET v = '{broken' WHERE k = 'qsl.layout'", [])
        .unwrap();
    assert!(
        d.get("settings").await["layout"]["fields"]
            .as_array()
            .unwrap()
            .len()
            > 5
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn scans_are_matched_paired_and_kept() {
    if skip() {
        return;
    }
    let d = desk().await;
    let (s, front) = d.upload("name=K8BBB%20front.jpg", jpeg(1)).await;
    assert_eq!(s, 200, "{front}");
    assert_eq!(
        (
            front["file"]["call"].as_str(),
            front["file"]["kind"].as_str()
        ),
        (Some("K8BBB"), Some("front"))
    );
    assert_eq!(front["file"]["qsoId"], 5);
    assert_eq!(front["received"], true);
    let (_, back) = d.upload("name=K8BBB%20back.jpg", jpeg(3)).await;
    assert_eq!(back["file"]["pairId"], front["file"]["id"]);
    assert_eq!(back["file"]["qsoId"], 5);
    let cards = d.get("cards").await;
    assert_eq!(
        cards
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["call"] == "K8BBB")
            .count(),
        1
    );
    assert_eq!(
        (&cards[0]["state"], &cards[0]["owed"]),
        (&json!("write"), &json!(true))
    );
    // the same picture again is the same file
    let (_, same) = d.upload("name=other.jpg", jpeg(1)).await;
    assert_eq!(same["duplicate"], true);
    // an electronic card is never half of a paper pair, asked for or not
    let (_, e) = d
        .upload("name=K8BBB%20eqsl.jpg&kind=digital&source=eqsl", jpeg(41))
        .await;
    let (_, odd) = d
        .upload(
            &format!(
                "name=spare.jpg&kind=back&pair={}",
                e["file"]["id"].as_str().unwrap()
            ),
            jpeg(42),
        )
        .await;
    assert_eq!(odd["file"]["pairId"], Value::Null, "{odd}");
    // several contacts and no card: the page asks
    let (_, ask) = d.upload("name=K8AAA.jpg", jpeg(5)).await;
    assert_eq!(
        (
            ask["file"]["qsoId"].clone(),
            ask["file"]["candidates"].as_array().unwrap().len()
        ),
        (Value::Null, 4)
    );
    let id = ask["file"]["id"].as_str().unwrap().to_string();
    let r = d
        .ok(
            "PUT",
            &format!("file/{id}"),
            json!({ "kind": "front", "qsoId": 2, "rcvdAt": "2025-05-01" }),
        )
        .await;
    assert_eq!(r["received"], true);
    let got: String = d
        .sql()
        .query_row("SELECT rcvd_at FROM qsl_cards WHERE qso_id = 2", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(got, "2025-05-01T12:00:00.000Z");
    // an electronic card is kept and counts for nothing
    let before = d.get("awards").await;
    let (_, dig) = d
        .upload(
            "name=eQSL_DL1AAA.png&kind=digital",
            [b"\x89PNG\r\n\x1a\n".to_vec(), jpeg(7)].concat(),
        )
        .await;
    assert_eq!(
        (dig["file"]["kind"].as_str(), dig["received"].as_bool()),
        (Some("digital"), Some(false))
    );
    assert_eq!(d.get("awards").await, before);
    let n: i64 = d
        .sql()
        .query_row(
            "SELECT COUNT(*) FROM qsl_cards WHERE qso_id = 10",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
    let lotw: i64 = d
        .sql()
        .query_row("SELECT lotw_qsl FROM qsos WHERE id = 10", [], |r| r.get(0))
        .unwrap();
    assert_eq!(lotw, 0);

    // rotate and crop are kept beside the original
    let f1 = front["file"]["id"].as_str().unwrap().to_string();
    let r = d
        .ok(
            "PUT",
            &format!("file/{f1}"),
            json!({ "rotate": 90, "crop": { "x": 0.1, "y": 0.1, "w": 0.5, "h": 0.5 } }),
        )
        .await;
    assert_eq!(r["file"]["rotate"], 90);
    assert_eq!(
        std::fs::read(d.work.path().join("qsl-files").join(format!("{f1}.jpg"))).unwrap(),
        jpeg(1)
    );
    for bad in [
        json!({ "rotate": 45 }),
        json!({ "crop": { "x": 0.9, "y": 0, "w": 0.5, "h": 1 } }),
        json!({ "kind": "photo" }),
        json!({ "qsoId": 999 }),
    ] {
        d.refused("PUT", &format!("file/{f1}"), bad).await;
    }

    // headers: never a page of this site
    let get = |path: String| d.client.get(d.url(&path)).send();
    let r = get(format!("file/{f1}/raw")).await.unwrap();
    assert_eq!(r.headers()["content-type"], "image/jpeg");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert!(
        r.headers()
            .get_all("content-security-policy")
            .iter()
            .any(|v| v.to_str().unwrap().contains("sandbox"))
    );
    let (_, pdf) = d
        .upload(
            "name=%3Cscript%3E..%2F..%2Fx.pdf",
            [b"%PDF-1.4 ".to_vec(), jpeg(9)].concat(),
        )
        .await;
    let pid = pdf["file"]["id"].as_str().unwrap();
    let r = get(format!("file/{pid}/raw")).await.unwrap();
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    let names: Vec<String> = std::fs::read_dir(d.work.path().join("qsl-files"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| n.split('.').next().unwrap().parse::<u32>().is_ok()),
        "{names:?}"
    );

    let (s, _) = d
        .send("PUT", &format!("file/{f1}/thumb"), "image/jpeg", jpeg(2))
        .await;
    assert_eq!(s, 200);
    let (s, _) = d
        .send(
            "PUT",
            &format!("file/{f1}/thumb"),
            "image/jpeg",
            b"<svg>".to_vec(),
        )
        .await;
    assert_eq!(s, 422);

    // refused kinds and sizes
    for (bytes, words) in [
        (
            b"<html><script>alert(1)</script></html>".repeat(5),
            "not a JPEG",
        ),
        (b"\x00\x00\x00\x18ftypheic".repeat(20), "HEIC"),
        (vec![0xff, 0xd8, 0xff], "too small"),
    ] {
        let (s, v) = d.upload("name=x", bytes).await;
        assert!(s >= 400, "{v}");
        assert!(v["error"].as_str().unwrap().contains(words), "{s} {v}");
    }
    // over the size limit: refused while it is still being sent
    let big = [vec![0xff, 0xd8, 0xff], vec![0; 21 * 1024 * 1024]].concat();
    let r = d
        .client
        .post(d.url("files?name=big.jpg"))
        .header("X-W1GIV", "1")
        .body(big)
        .send()
        .await;
    assert!(r.is_err() || r.unwrap().status() == 413);

    // delete, and undo
    d.ok("DELETE", &format!("file/{f1}"), json!({})).await;
    let v = d.get("files").await;
    assert_eq!(v["deleted"][0]["id"], f1.as_str());
    assert!(
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["id"] != f1.as_str())
    );
    d.refused("DELETE", &format!("file/{f1}"), json!({})).await;
    d.ok("POST", &format!("file/{f1}/restore"), json!({})).await;
    d.refused("POST", &format!("file/{f1}/restore"), json!({}))
        .await;
    d.sql()
        .execute(
            "UPDATE qsl_files SET deleted_at = '2025-04-01T00:00:00.000Z' WHERE id = ?",
            [&f1],
        )
        .unwrap();
    assert!(
        d.refused("POST", &format!("file/{f1}/restore"), json!({}))
            .await
            .contains("30 days")
    );
    assert!(
        d.work
            .path()
            .join("qsl-files")
            .join(format!("{f1}.jpg"))
            .exists()
    );

    // search and damaged rows
    d.sql().execute("INSERT INTO qsl_files (file, mime, kind, source, call, pair_id, name, note, size, sha256, uploaded_at, thumb, rotate, crop) VALUES ('../../etc/passwd', 'text/html', 'x', '', '', NULL, '', '', 0, '', '', '', 0, '{')", []).unwrap();
    let bad: i64 = d.sql().last_insert_rowid().max(
        d.sql()
            .query_row("SELECT MAX(id) FROM qsl_files", [], |r| r.get(0))
            .unwrap(),
    );
    let v = d.get("files?q=k8aaa").await;
    assert_eq!(v["files"].as_array().unwrap().len(), 1);
    assert_eq!(
        d.get("files?kind=digital").await["files"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        d.get("files?state=OH&year=2025&kind=paper").await["files"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let r = get(format!("file/{bad}/raw")).await.unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_at_once() {
    if skip() {
        return;
    }
    let d = desk().await;
    let (a, b) = tokio::join!(
        d.upload("name=K8BBB.jpg", jpeg(1)),
        d.upload("name=K8BBB.jpg", jpeg(1))
    );
    assert_eq!((a.0, b.0), (200, 200));
    assert_ne!(a.1["duplicate"], b.1["duplicate"]);
    let (a, b) = tokio::join!(
        d.upload("name=K8AAA%20front.jpg", jpeg(11)),
        d.upload("name=K8AAA%20back.jpg", jpeg(13))
    );
    assert_eq!((a.0, b.0), (200, 200));
    let pairs: i64 = d
        .sql()
        .query_row(
            "SELECT COUNT(*) FROM qsl_files WHERE call = 'K8AAA' AND pair_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pairs, 2);
    let (a, b) = tokio::join!(
        d.ok("PUT", "mark", json!({ "call": "W5BUR", "mark": "no" })),
        d.ok("PUT", "mark", json!({ "call": "W5BUR", "mark": "yes" }))
    );
    assert!(a["previous"].is_null() != b["previous"].is_null());
    let (a, b) = tokio::join!(
        d.ok("POST", "queue", json!({ "calls": ["W5BUR"] })),
        d.ok("POST", "queue", json!({ "calls": ["W5BUR"] }))
    );
    assert_eq!(
        a["queued"].as_array().unwrap().len() + b["queued"].as_array().unwrap().len(),
        1
    );
    let id = a["queued"][0]["cardId"]
        .as_i64()
        .or(b["queued"][0]["cardId"].as_i64())
        .unwrap();
    d.ok("PUT", "settings", json!({ "stockUs": 5 })).await;
    let (a, b) = tokio::join!(
        d.ok("POST", "mail", json!({ "ids": [id] })),
        d.ok("POST", "mail", json!({ "ids": [id] }))
    );
    assert_eq!(
        a["cents"].as_i64().unwrap() + b["cents"].as_i64().unwrap(),
        65
    );
    assert_eq!(d.get("overview").await["stockUs"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn odd_requests_are_refused_plainly() {
    if skip() {
        return;
    }
    let d = desk().await;
    for (method, path, status) in [
        ("GET", "nothing", 404),
        ("GET", "file/abc/raw", 404),
        ("GET", "file/999/raw", 404),
        ("POST", "nothing", 404),
        ("DELETE", "send", 404),
    ] {
        let (s, v) = d
            .send(method, path, "application/json", b"{}".to_vec())
            .await;
        assert_eq!(s, status, "{method} {path} {v}");
    }
    let (s, _) = d
        .send("PUT", "mark", "application/json", b"[1]".to_vec())
        .await;
    assert_eq!(s, 400);
    let (s, _) = d.send("PUT", "mark", "text/plain", b"{}".to_vec()).await;
    assert_eq!(s, 400);
    // a write without the header every write needs
    let r = d.client.put(d.url("mark")).body("{}").send().await.unwrap();
    assert_eq!(r.status(), 403);
}

/// The released TypeScript server (this checkout's is 1.15.4) on the log after the card manager used it.
/// The ticked "PSE QSL VIA" boxes of a card's sheet.
async fn via_of(d: &Desk, card: i64) -> Vec<String> {
    let s = d.get(&format!("sheet?ids={card}")).await;
    let boxes = s["sheets"][0]["boxes"].as_array().unwrap();
    let via = boxes.iter().find(|b| b["value"] == "qsl_via").unwrap();
    via["ticks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["on"] == true)
        .map(|t| t["key"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_card_says_the_call_as_logged() {
    if skip() {
        return;
    }
    let d = desk().await;
    let to_radio = async |card: i64| {
        let s = d.get(&format!("sheet?ids={card}")).await;
        let boxes = s["sheets"][0]["boxes"].as_array().unwrap().clone();
        let to = boxes.iter().find(|b| b["value"] == "to_radio").unwrap()["lines"][0].clone();
        (to.as_str().unwrap().to_string(), s["sheets"][0].clone())
    };
    // pressed on the portable contact: its call, and no other call's contacts with it
    let made = d.ok("POST", "write", json!({ "qsoId": 2 })).await;
    let card = made["cardId"].as_i64().unwrap();
    let (call, sheet) = to_radio(card).await;
    assert_eq!(call, "K8AAA/P");
    assert_eq!(sheet["contacts"].as_array().unwrap().len(), 1);
    assert_eq!(sheet["address"][0], "ATTN K8AAA");
    // pressed on a contact under the other call: the card waiting is named, nothing is mixed
    let again = d.ok("POST", "write", json!({ "qsoId": 1 })).await;
    assert_eq!(again["cardId"].as_i64(), Some(card));
    assert!(
        again["note"].as_str().unwrap().contains("K8AAA/P"),
        "{again}"
    );
    assert_eq!(
        to_radio(card).await.1["contacts"].as_array().unwrap().len(),
        1
    );
    // mixed by hand: said
    d.ok(
        "PUT",
        &format!("card/{card}"),
        json!({ "contacts": [2, 1] }),
    )
    .await;
    let (_, sheet) = to_radio(card).await;
    assert!(
        sheet["problems"]
            .to_string()
            .contains("logged as K8AAA and K8AAA/P"),
        "{sheet}"
    );
    // an automatic pick takes one logged call
    d.ok("DELETE", &format!("card/{card}"), json!({})).await;
    let made = d.ok("POST", "write", json!({ "call": "K8AAA" })).await;
    let (call, sheet) = to_radio(made["cardId"].as_i64().unwrap()).await;
    assert_eq!(call, "K8AAA");
    assert_eq!(sheet["contacts"].as_array().unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_tap_opens_a_card_with_how_to_answer_ticked() {
    if skip() {
        return;
    }
    let d = desk().await;
    let made = d.ok("POST", "write", json!({ "call": "k8aaa" })).await;
    let card = made["cardId"].as_i64().unwrap();
    assert_eq!(made["call"], "K8AAA");
    // the same station again is the same card
    let again = d.ok("POST", "write", json!({ "call": "K8AAA" })).await;
    assert_eq!(again["cardId"].as_i64(), Some(card));
    let s = d.get(&format!("sheet?ids={card}")).await;
    assert_eq!(s["sheets"][0]["contacts"].as_array().unwrap().len(), 3);
    // not confirmed on LoTW: asked for there too
    assert_eq!(via_of(&d, card).await, ["direct", "lotw"]);
    // every contact on it confirmed there: not asked
    d.sql().execute("UPDATE qsos SET lotw_qsl = 1", []).unwrap();
    assert_eq!(via_of(&d, card).await, ["direct"]);
    d.sql().execute("UPDATE qsos SET lotw_qsl = 0", []).unwrap();
    // changed by hand, and kept
    let path = format!("card/{card}");
    d.ok("PUT", &path, json!({ "qslVia": ["buro", "direct"] }))
        .await;
    assert_eq!(via_of(&d, card).await, ["direct", "buro"]);
    d.ok("PUT", &path, json!({ "qslVia": null })).await;
    assert_eq!(via_of(&d, card).await, ["direct", "lotw"]);
    d.refused("PUT", &path, json!({ "qslVia": "lotw" })).await;
    // their own words
    d.sql()
        .execute(
            "UPDATE lookup_cache SET data = json_set(data, '$.raw.qslmgr', 'DIRECT, NO LOTW') WHERE call = 'K8AAA' AND source = 'qrz'",
            [],
        )
        .unwrap();
    assert_eq!(via_of(&d, card).await, ["direct"]);
    // a US address without its state is said
    d.sql()
        .execute(
            "UPDATE lookup_cache SET data = json_set(data, '$.fields.state', '', '$.fields.zip', '1000') WHERE call = 'K8AAA' AND source = 'qrz'",
            [],
        )
        .unwrap();
    let s = d.get(&format!("sheet?ids={card}")).await;
    let problems = s["sheets"][0]["problems"].to_string();
    assert!(problems.contains("no state or a short ZIP"), "{problems}");
    // by a contact, and calls that are not in the log
    let by = d.ok("POST", "write", json!({ "qsoId": 5 })).await;
    assert_eq!(by["call"], "K8BBB");
    d.refused("POST", "write", json!({ "call": "K9NOBODY" }))
        .await;
    d.refused("POST", "write", json!({ "qsoId": 99999 })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_released_server_reads_the_log_afterwards() {
    if skip() {
        return;
    }
    let d = desk().await;
    let q = d
        .ok("POST", "queue", json!({ "calls": ["K8AAA", "DL1AAA"] }))
        .await;
    let id = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [id] })).await;
    d.upload("name=K8AAA.jpg&qso=1&kind=front", jpeg(1)).await;
    d.upload("name=K8BBB.jpg&kind=digital", jpeg(3)).await;
    d.ok("PUT", "mark", json!({ "call": "W4NOC", "mark": "no" }))
        .await;
    d.ok("PUT", "settings", json!({ "stockUs": 3 })).await;
    let version: i64 = d
        .sql()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7);
    // a copy, without the rows made damaged on purpose
    let copy = tempfile::tempdir().unwrap();
    d.sql()
        .execute("DELETE FROM qsos WHERE id IN (12, 13)", [])
        .unwrap();
    d.sql()
        .execute("DELETE FROM lookup_cache WHERE call = 'K0BAD'", [])
        .unwrap();
    d.sql()
        .execute(
            "VACUUM INTO ?",
            [copy.path().join("w1giv.sqlite").to_str().unwrap()],
        )
        .unwrap();
    let env: BTreeMap<String, String> = [(
        "W1GIV_STATIONS".to_string(),
        root()
            .join("test/fixtures/stations.yaml")
            .to_str()
            .unwrap()
            .to_string(),
    )]
    .into();
    let ts = start_ts(copy.path(), true, &env);
    let get = async |path: &str| -> Value {
        let r = d
            .client
            .get(format!("http://127.0.0.1:{}{path}", ts.port))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{path}");
        r.json().await.unwrap()
    };
    for path in [
        "/api/qsl/summary",
        "/api/qsl/cards?tab=send",
        "/api/qsl/cards?tab=await",
        "/api/qsl/cards?tab=recv",
        "/api/qsl/suggest",
        "/api/qsl/scans",
        "/api/qsl/qso/1",
        "/api/qsos",
        "/api/status",
    ] {
        get(path).await;
    }
    let cards = get("/api/qsl/cards?tab=recv").await;
    assert!(cards.to_string().contains("K8AAA"), "{cards}");
    // the old server deletes a contact that is only one of a card's others: its own rules still hold
    let r = d
        .client
        .delete(format!("http://127.0.0.1:{}/api/qsos/3", ts.port))
        .header("X-W1GIV", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    get("/api/qsl/cards?tab=recv").await;
}

/// Every contact of a shared card deleted and put back, in every order of both: one card, all three on it, its picture
/// and its date kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_card_is_one_card_after_any_order_of_delete_and_undo() {
    if skip() {
        return;
    }
    let d = desk().await;
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let id = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [id], "at": "2025-06-13" }))
        .await;
    d.sql()
        .execute(
            "INSERT INTO qsl_scans (id, file, mime, call, note, uploaded_at, card_id) VALUES (900, 'a.jpg', 'image/jpeg', 'K8AAA', '', '2025-06-20T00:00:00.000Z', ?)",
            [id],
        )
        .unwrap();
    let on = || -> Vec<i64> {
        d.sql()
            .prepare("SELECT qso_id FROM qsl_cards WHERE id = ?1 UNION SELECT qso_id FROM qsl_card_qsos WHERE card_id = ?1 ORDER BY 1")
            .unwrap()
            .query_map([id], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    let three = on();
    assert_eq!(three.len(), 3);
    let base = format!("http://127.0.0.1:{}", d.port);
    let ask = async |m: reqwest::Method, p: String| -> Value {
        let r = d
            .client
            .request(m, format!("{base}{p}"))
            .header("X-W1GIV", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{p}");
        r.json().await.unwrap()
    };
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for del in orders {
        for back in orders {
            let mut undo = [0; 3];
            for i in del {
                let r = ask(reqwest::Method::DELETE, format!("/api/qsos/{}", three[i])).await;
                undo[i] = r["undo"].as_i64().unwrap_or_else(|| panic!("{r}"));
            }
            for i in back {
                ask(
                    reqwest::Method::POST,
                    format!("/api/qsos/restore/{}", undo[i]),
                )
                .await;
            }
            let seen = format!("deleted {del:?}, put back {back:?}");
            let one = |sql: &str| -> i64 { d.sql().query_row(sql, [], |r| r.get(0)).unwrap() };
            assert_eq!(one("SELECT COUNT(*) FROM qsl_cards"), 1, "{seen}");
            assert_eq!(on(), three, "{seen}");
            assert_eq!(
                one("SELECT COUNT(*) FROM qsl_cards WHERE sent_at LIKE '2025-06-13%'"),
                1,
                "{seen}"
            );
            assert_eq!(
                one("SELECT COALESCE(card_id, 0) FROM qsl_scans WHERE id = 900"),
                id,
                "{seen}"
            );
            assert_eq!(one("SELECT COUNT(*) FROM qsl_kept"), 0, "{seen}");
        }
    }
}

/// Deliberately unlike TypeScript: a contact that shares a card is answered and exported with that card. TypeScript
/// keeps one row per contact and says nothing for the others.
#[tokio::test(flavor = "multi_thread")]
async fn differs_from_typescript_a_shared_card_shows_on_every_contact_on_it() {
    if skip() {
        return;
    }
    let d = desk().await;
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let id = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [id], "at": "2025-06-13" }))
        .await;
    let base = format!("http://127.0.0.1:{}", d.port);
    let main: i64 = d
        .sql()
        .query_row("SELECT qso_id FROM qsl_cards WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .unwrap();
    let extra: i64 = d
        .sql()
        .query_row(
            "SELECT qso_id FROM qsl_card_qsos WHERE card_id = ? LIMIT 1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let card = async |qso: i64| -> Value {
        d.client
            .get(format!("{base}/api/qsl/qso/{qso}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    };
    assert_eq!(card(extra).await["card"]["id"], id);
    assert_eq!(card(extra).await["card"]["qsoId"], main);
    // the two contacts that cannot be read stop an export here (it is TypeScript's to answer)
    d.sql()
        .execute(
            "UPDATE qsos SET fields = '{}', defaults = '{}' WHERE id IN (12, 13)",
            [],
        )
        .unwrap();
    let adif = d
        .client
        .get(format!("{base}/api/qsos.adi"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let sent = adif.matches("<QSLSDATE:8>20250613").count();
    assert_eq!(sent, 3, "{adif}");
    // another station's contact that got a deleted contact's id is not on the card
    d.sql()
        .execute("UPDATE qsos SET call = 'K1NEW' WHERE id = ?", [extra])
        .unwrap();
    assert_eq!(card(extra).await["card"], Value::Null);
    let adif = d
        .client
        .get(format!("{base}/api/qsos.adi"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(adif.matches("<QSLSDATE:8>20250613").count(), 2);
}

/// A stand-in for QRZ XML on a loopback port: what was asked, and an error to answer every lookup with when set.
async fn fake_qrz(
    error: Option<&'static str>,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::extract::RawQuery;
    let seen: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let s = seen.clone();
    let app = axum::Router::new().fallback(move |RawQuery(q): RawQuery| {
        let s = s.clone();
        async move {
            let q = q.unwrap_or_default();
            let wrap = |inner: &str| format!("<?xml version=\"1.0\"?>\n<QRZDatabase>{inner}</QRZDatabase>");
            if q.contains("username=") {
                s.lock().unwrap().push("login".into());
                return wrap("<Session><Key>invented-key</Key></Session>");
            }
            if let Some((_, call)) = q.split_once("html=") {
                s.lock().unwrap().push(format!("bio {call}"));
                if let Some(said) = error.and_then(|e| e.strip_prefix("PAGES:")) {
                    return wrap(&format!("<Session><Key>invented-key</Key>{said}</Session>"));
                }
                return "<html><head><style>p{}</style></head><body><p>I enjoy gardening.</p><p>QSL: paper cards welcome, direct or bureau.</p></body></html>".into();
            }
            let call = q.split_once("callsign=").map(|x| x.1.to_string()).unwrap_or_default();
            s.lock().unwrap().push(format!("call {call}"));
            if let Some(e) = error.filter(|e| !e.starts_with("PAGES:")) {
                return wrap(&format!("<Session><Error>{e}</Error></Session>"));
            }
            wrap(&format!("<Callsign><call>{call}</call><fname>New</fname><name>Person</name><addr1>5 Invented Way</addr1><addr2>Toledo</addr2><state>OH</state><zip>43601</zip><country>United States</country><bio>900</bio><biodate>2025-01-02 03:04:05</biodate></Callsign><Session><Key>invented-key</Key></Session>"))
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}/xml/", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, seen)
}

async fn fetching(url: &str, owns: &str, extra: &dyn Fn(&Connection)) -> Desk {
    desk_seeded(
        &[
            ("W1GIV_QSL_FETCH", "on"),
            ("W1GIV_QSL_FETCH_MS", "10"),
            ("W1GIV_FAKE_NOW", ""),
            ("W1GIV_QRZ_XML_URL", url),
            ("QRZ_USERNAME", "N0CALL"),
            ("QRZ_PASSWORD", "invented-password"),
            ("W1GIV_RUST_OWNS", owns),
            ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ],
        extra,
    )
    .await
}

/// Wait for what the server has done, not for the stand-in to fall quiet: the stand-in notes a request when it arrives,
/// before the server has the answer.
async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..600 {
        if done().await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("never happened: {what}");
}

/// A contact of the live station that nothing is known about yet.
fn unknown_station(c: &Connection, id: i64, call: &str) {
    let fields = json!({ "STATE": "OH", "DXCC": "291" });
    qso(
        c,
        id,
        "home",
        call,
        "20m",
        "2025-05-05T01:02:00.000Z",
        fields,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_qrz_pages_slowly_and_keeps_only_the_qsl_sentences() {
    if skip() {
        return;
    }
    let (url, seen) = fake_qrz(None).await;
    let d = fetching(&url, "lookup", &|c| unknown_station(c, 40, "K8NEW")).await;
    // nobody has opened the card manager: nothing is asked of anyone
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
    d.get("overview").await;
    until("the page of K8NEW is kept", async || {
        d.sql()
            .query_row("SELECT 1 FROM qsl_bio WHERE call = 'K8NEW'", [], |_| Ok(()))
            .is_ok()
    })
    .await;
    let asked = seen.lock().unwrap().clone();
    assert_eq!(
        asked.iter().filter(|a| *a == "login").count(),
        1,
        "{asked:?}"
    );
    // ÅÄÖ1 is in the log and is no callsign: it is never put to QRZ
    assert!(!asked.iter().any(|a| a.contains('%')), "{asked:?}");
    assert!(asked.contains(&"call K8NEW".to_string()), "{asked:?}");
    assert!(asked.contains(&"bio K8NEW".to_string()), "{asked:?}");
    assert_eq!(asked.iter().filter(|a| *a == "bio K8NEW").count(), 1);
    // not for an archive station's contact
    assert!(!asked.iter().any(|a| a.ends_with("K1OLD")), "{asked:?}");
    let (text, sentences): (String, String) = d
        .sql()
        .query_row(
            "SELECT text, sentences FROM qsl_bio WHERE call = 'K8NEW'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(!text.contains('<') && !text.contains("p{}"), "{text}");
    assert!(
        sentences.contains("paper cards welcome") && !sentences.contains("gardening"),
        "{sentences}"
    );
    let s = d.get("station?call=K8NEW").await;
    assert_eq!(s["verdict"], "replies", "{s}");
    assert!(s["evidence"].to_string().contains("QRZ bio"), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stops_for_the_day_on_a_limit_and_reads_no_page_it_does_not_own() {
    if skip() {
        return;
    }
    let (url, seen) = fake_qrz(Some("exceeded maximum number of lookups")).await;
    let d = fetching(&url, "lookup", &|c| {
        for (id, call) in [(40, "K8NEW"), (41, "K8NEX"), (42, "K8NEY")] {
            unknown_station(c, id, call);
        }
    })
    .await;
    until("the reading stopped", async || {
        d.get("settings").await["fetching"]["stopped"].is_string()
    })
    .await;
    // many steps later: still the one request
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let asked = seen.lock().unwrap().clone();
    assert_eq!(
        asked.iter().filter(|a| a.starts_with("call ")).count(),
        1,
        "{asked:?}"
    );
    let f = d.get("settings").await["fetching"].clone();
    assert!(f["stopped"].as_str().unwrap().contains("exceeded"), "{f}");

    // without the unit `lookup` the QRZ session is the other server's: no page is read here
    let (url, seen) = fake_qrz(None).await;
    let d = fetching(&url, "", &|_| {}).await;
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert!(
        seen.lock().unwrap().is_empty(),
        "{:?}",
        seen.lock().unwrap()
    );
    assert_eq!(d.get("settings").await["fetching"]["pages"], false);

    // the switch
    let (url, seen) = fake_qrz(None).await;
    let d = desk_with(&[
        ("W1GIV_QSL_FETCH_MS", "10"),
        ("W1GIV_QSL_FETCH", "on"),
        ("W1GIV_FAKE_NOW", "2025-06-14T18:30:00Z"),
        ("W1GIV_QRZ_XML_URL", &url),
        ("QRZ_USERNAME", "N0CALL"),
        ("QRZ_PASSWORD", "x"),
        ("W1GIV_RUST_OWNS", "lookup"),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
    ])
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(d.get("settings").await["fetching"]["available"], false);
}

/// QRZ can answer a page request with neither a page nor an error: the stop says so instead of ending in "QRZ: ".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_always_says_why() {
    if skip() {
        return;
    }
    for (said, want) in [
        ("PAGES:", "gave no reason"),
        (
            "PAGES:<Message>Pages rest today</Message>",
            "Pages rest today",
        ),
    ] {
        let (url, _seen) = fake_qrz(Some(said)).await;
        let d = fetching(&url, "lookup", &|c| {
            for (id, call) in [(40, "K8NEW"), (41, "K8NEX"), (42, "K8NEY")] {
                unknown_station(c, id, call);
                // looked up already: only its page is left to read
                let raw = json!({ "qslmgr": "", "bio": "900", "biodate": "2025-01-02 03:04:05" });
                known(c, call, address("New Person", "Toledo", "OH"), raw);
            }
        })
        .await;
        until("the reading stopped", async || {
            d.get("settings").await["fetching"]["stopped"].is_string()
        })
        .await;
        let f = d.get("settings").await["fetching"].clone();
        assert!(f["stopped"].as_str().unwrap().contains(want), "{f}");
    }
}

/// (rcvd_at, queued_at) of the card whose main contact this is; None: no card.
fn receipt(d: &Desk, qso: i64) -> Option<(Option<String>, Option<String>)> {
    d.sql()
        .query_row(
            "SELECT rcvd_at, queued_at FROM qsl_cards WHERE qso_id = ?",
            [qso],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
}

async fn states_on_paper(d: &Desk) -> u64 {
    d.get("overview").await["states"].as_u64().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_that_says_nothing_marks_nothing_and_a_withdrawn_one_takes_back_what_it_said() {
    if skip() {
        return;
    }
    let d = desk().await;
    // a bare call: kept and matched, marks nothing
    let (_, r) = d.upload("name=K8BBB.jpg", jpeg(1)).await;
    assert_eq!(
        (r["file"]["kind"].as_str(), r["received"].as_bool()),
        (Some("unsorted"), Some(false))
    );
    assert_eq!(receipt(&d, 5), None);
    assert_eq!(states_on_paper(&d).await, 0);
    assert_eq!(
        d.get("files?kind=unmatched").await["files"][0]["kind"],
        "unsorted"
    );
    let id = r["file"]["id"].as_str().unwrap().to_string();
    let file = format!("file/{id}");

    // he says it is their paper card
    let r = d.ok("PUT", &file, json!({ "kind": "front" })).await;
    assert_eq!(r["received"], true);
    assert_eq!(states_on_paper(&d).await, 1);
    // ... no, an electronic one: the card made for it is gone, and so is the state
    d.ok("PUT", &file, json!({ "kind": "digital" })).await;
    assert_eq!(receipt(&d, 5), None);
    assert_eq!(states_on_paper(&d).await, 0);

    // moved to another contact: only that one is received
    d.ok("PUT", &file, json!({ "kind": "front" })).await;
    d.ok("PUT", &file, json!({ "qsoId": 1 })).await;
    assert_eq!(receipt(&d, 5), None);
    assert!(receipt(&d, 1).unwrap().0.is_some());

    // deleted: taken back; restored: there again
    d.ok("DELETE", &file, json!({})).await;
    assert_eq!(receipt(&d, 1), None);
    d.ok("POST", &format!("{file}/restore"), json!({})).await;
    assert!(receipt(&d, 1).unwrap().0.is_some());

    // another paper picture of the same card holds it up
    let (_, back) = d.upload("name=K8AAA%20back.jpg&qso=1", jpeg(2)).await;
    assert_eq!(back["file"]["kind"], "back");
    d.ok("DELETE", &file, json!({})).await;
    assert!(receipt(&d, 1).unwrap().0.is_some());
    let back = back["file"]["id"].as_str().unwrap().to_string();
    d.ok("DELETE", &format!("file/{back}"), json!({})).await;
    assert_eq!(receipt(&d, 1), None);

    // what he said himself does not hang on a picture
    d.ok("POST", "received", json!({ "qsoId": 5 })).await;
    let (_, r) = d.upload("name=K8BBB%20front.jpg&qso=5", jpeg(3)).await;
    let id = r["file"]["id"].as_str().unwrap().to_string();
    d.ok("DELETE", &format!("file/{id}"), json!({})).await;
    assert!(receipt(&d, 5).unwrap().0.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn his_mark_comes_back_on_undo_and_an_old_card_leaves_it() {
    if skip() {
        return;
    }
    let d = desk().await;
    let marked = async || d.get("marks").await.as_array().unwrap().len();
    d.ok(
        "PUT",
        "mark",
        json!({ "call": "K8BBB", "mark": "no", "reason": "said so" }),
    )
    .await;
    // a card from before the mark changes nothing
    let r = d
        .ok(
            "POST",
            "received",
            json!({ "qsoId": 5, "at": "2019-04-01" }),
        )
        .await;
    assert_eq!(r["markCleared"], false);
    assert_eq!(marked().await, 1);
    // ... and so does a later scan of its back
    let (_, r2) = d.upload("name=K8BBB%20back.jpg&qso=5", jpeg(1)).await;
    assert_eq!(r2["markCleared"], false);
    assert_eq!(marked().await, 1);
    let card = r["card"]["id"].as_i64().unwrap();
    d.ok("POST", "not-received", json!({ "cardId": card }))
        .await;

    // pressed by mistake today, then undone: the mark is as it was
    let before = d.get("marks").await;
    let r = d.ok("POST", "received", json!({ "qsoId": 5 })).await;
    assert_eq!(r["markCleared"], true);
    assert_eq!(marked().await, 0);
    let card = r["card"]["id"].as_i64().unwrap();
    d.ok("POST", "not-received", json!({ "cardId": card }))
        .await;
    assert_eq!(d.get("marks").await, before);

    // a scan that cleared it, then dated back: the mark is back
    let (_, r) = d.upload("name=K8BBB%20front.jpg&qso=5", jpeg(2)).await;
    assert_eq!(r["markCleared"], true);
    let id = r["file"]["id"].as_str().unwrap().to_string();
    d.ok(
        "PUT",
        &format!("file/{id}"),
        json!({ "rcvdAt": "2019-04-01" }),
    )
    .await;
    assert_eq!(marked().await, 1);
}

/// Club Log and HamQTH stood in for: what each was sent, and an answer that takes it.
async fn services_stand_in() -> (
    String,
    std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
) {
    let seen: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>> = Default::default();
    let s = seen.clone();
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let s = s.clone();
        async move {
            let what = format!("{} {}", req.method(), req.uri().path());
            let body = axum::body::to_bytes(req.into_body(), 4 << 20).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let sent = body["qsos"].as_array().map_or(0, Vec::len);
            s.lock().unwrap().push((what.clone(), body));
            let answer = if what.ends_with("/clublog/qso/batch") {
                json!({ "results": (0..sent).map(|i| json!({ "status": "created", "qsoid": 1000 + i })).collect::<Vec<_>>() })
            } else if what.ends_with("/matches") {
                json!({ "matches": [], "next_cursor": null })
            } else if what.ends_with("/verify") {
                json!({ "log": false })
            } else if what.ends_with("/login") {
                json!({ "token": "invented-token", "expiresIn": 3600 })
            } else {
                json!({ "ok": true })
            };
            axum::Json(answer)
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_receipt_goes_to_club_log_and_hamqth_again_without_it() {
    if skip() {
        return;
    }
    let (url, seen) = services_stand_in().await;
    let (cl, hq) = (format!("{url}/clublog"), format!("{url}/hamqth"));
    let d = desk_with(&[
        ("W1GIV_RUST_OWNS", "sync,services"),
        ("W1GIV_INTERNAL_TOKEN", harness::TOKEN),
        ("CLUBLOG_TOKEN", "invented-clublog-token-0001"), // gitleaks:allow (invented)
        ("CLUBLOG_API_URL", &cl),
        ("HAMQTH_API_KEY", "invented-hamqth-key-0001"), // gitleaks:allow (invented)
        ("HAMQTH_API_URL", &hq),
        ("W1GIV_SERVICE_GAP_MS", "0"),
        ("W1GIV_KICK_DELAY_MS", "86400000"),
        ("W1GIV_START_KICK_MS", "86400000"),
        ("W1GIV_SERVICE_WAIT_MS", "600000"),
        ("LOTW_USERNAME", ""),
    ])
    .await;
    // the services refuse a log with a damaged row: not what is under test
    d.sql()
        .execute("DELETE FROM qsos WHERE id IN (12, 13)", [])
        .unwrap();
    // as a real log has them, the fields carry the contact itself
    d.sql()
        .execute_batch("UPDATE qsos SET fields = json_set(fields, '$.CALL', call, '$.BAND', band, '$.MODE', mode, '$.QSO_DATE', replace(substr(ts, 1, 10), '-', ''), '$.TIME_ON', replace(substr(ts, 12, 8), ':', ''))")
        .unwrap();
    let sync = async || {
        seen.lock().unwrap().clear();
        for s in ["clublog", "hamqth"] {
            let r = d
                .client
                .post(format!("http://127.0.0.1:{}/api/{s}/sync", d.port))
                .header("X-W1GIV", "1")
                .send()
                .await
                .unwrap();
            let st = r.status();
            let t = r.text().await.unwrap();
            assert_eq!(st, 200, "{s}: {t}");
            assert!(t.contains("\"ok\":true"), "{s}: {t}");
        }
        // what was sent of K8BBB: Club Log's ADIF, HamQTH's fields
        let (mut club, mut ham) = (None, None);
        for (what, body) in seen.lock().unwrap().iter() {
            for q in body["qsos"].as_array().into_iter().flatten() {
                let a = q["adif"].as_str().unwrap_or("").to_uppercase();
                if a.contains("K8BBB") {
                    club = Some(a);
                }
            }
            if what.ends_with("/log/qso") && body["qso"]["call"] == "K8BBB" {
                ham = Some(body["qso"].to_string());
            }
        }
        (club, ham)
    };
    let (_, r) = d.upload("name=K8BBB%20front.jpg&qso=5", jpeg(1)).await;
    assert_eq!(r["received"], true);
    let (club, ham) = sync().await;
    assert!(club.as_ref().unwrap().contains("<QSL_RCVD:1>Y"), "{club:?}");
    assert!(ham.as_ref().unwrap().contains("qsl_rcvd"), "{ham:?}");
    let id = r["file"]["id"].as_str().unwrap();
    d.ok("DELETE", &format!("file/{id}"), json!({})).await;
    let (club, ham) = sync().await;
    assert!(
        !club.as_ref().expect("sent again").contains("QSL_RCVD:1>Y"),
        "{club:?}"
    );
    assert!(
        !ham.as_ref().expect("sent again").contains("\"qsl_rcvd\""),
        "{ham:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stamp_and_the_country_line_follow_the_address() {
    if skip() {
        return;
    }
    let d = desk_seeded(&[], &|c| {
        let at = |id, call: &str, dxcc: &str| {
            qso(c, id, "home", call, "20m", "2025-05-05T01:02:00.000Z", json!({ "DXCC": dxcc, "RST_SENT": "-05" }));
        };
        let home = |call: &str, fields: Value| known(c, call, fields, json!({ "qslmgr": "DIRECT" }));
        // a German station met from Pennsylvania, a Utah one from Anguilla, a French one with no country on file
        at(40, "W3/DL2BBB", "291");
        home("DL2BBB", json!({ "name": "Invented Person", "street": "Erfundenweg 1", "city": "Musterstadt", "zip": "12345", "country": "Germany" }));
        at(41, "VP2E/K7PPP", "12");
        home("K7PPP", address("Invented Person", "Sampletown", "UT"));
        at(42, "F5NOC", "227");
        home("F5NOC", json!({ "name": "Invented Person", "street": "1 rue Inventee", "city": "Villeneuve", "zip": "12345" }));
    })
    .await;
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "calls": ["DL2BBB", "K7PPP", "F5NOC"] }),
        )
        .await;
    let ids: Vec<i64> = q["queued"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["cardId"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 3, "{q}");
    let s = d
        .get(&format!("sheet?ids={},{},{}", ids[0], ids[1], ids[2]))
        .await;
    let of = |i: usize| {
        let s = &s["sheets"][i];
        (
            s["stamp"].as_str().unwrap().to_string(),
            s["address"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap().to_string())
                .collect::<Vec<_>>(),
            s["problems"].to_string().contains("no country"),
        )
    };
    let (stamp, lines, warned) = of(0);
    assert_eq!(
        (stamp.as_str(), lines.last().unwrap().as_str(), warned),
        ("intl", "GERMANY", false)
    );
    let (stamp, lines, warned) = of(1);
    assert_eq!((stamp.as_str(), warned), ("us", false));
    assert!(!lines.iter().any(|l| l == "UNITED STATES"), "{lines:?}");
    let (stamp, _, warned) = of(2);
    assert_eq!((stamp.as_str(), warned), ("intl", true));
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_json_that_cannot_be_read_is_said_and_never_written_over() {
    if skip() {
        return;
    }
    let d = desk().await;
    let kept = |sql: &str| -> String { d.sql().query_row(sql, [], |r| r.get(0)).unwrap() };
    d.sql()
        .execute(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('qsl.layout', '{\"contactRows\": ')",
            [],
        )
        .unwrap();
    let s = d.get("settings").await;
    assert_eq!(s["layoutDamaged"], true);
    assert_eq!(s["layout"]["contactRows"], 3);
    // another setting is saved, a card is written: the damaged layout is still there
    d.ok("PUT", "settings", json!({ "stockUs": 4 })).await;
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let id = q["queued"][0]["cardId"].as_i64().unwrap();
    let sheet = d.get(&format!("sheet?ids={id}")).await;
    assert_eq!(sheet["layoutDamaged"], true);
    assert!(sheet["sheets"][0]["boxes"].as_array().unwrap().len() > 5);
    assert_eq!(
        kept("SELECT v FROM state WHERE k = 'qsl.layout'"),
        "{\"contactRows\": "
    );
    // until he saves one
    d.ok("PUT", "settings", json!({ "layout": s["layout"] }))
        .await;
    assert_eq!(d.get("settings").await["layoutDamaged"], false);

    // a crop: said, and not written over by another change of the picture
    let (_, r) = d.upload("name=K8BBB%20front.jpg&qso=5", jpeg(1)).await;
    let file = r["file"]["id"].as_str().unwrap().to_string();
    d.sql()
        .execute("UPDATE qsl_files SET crop = '{\"x\":'", [])
        .unwrap();
    let r = d
        .ok("PUT", &format!("file/{file}"), json!({ "note": "seen" }))
        .await;
    assert_eq!(
        (
            r["file"]["cropDamaged"].as_bool(),
            r["file"]["crop"].is_null()
        ),
        (Some(true), true)
    );
    assert_eq!(kept("SELECT crop FROM qsl_files"), "{\"x\":");

    // a lookup that cannot be read is a station not looked up, not one with no address
    d.sql()
        .execute(
            "UPDATE lookup_cache SET data = '{\"fields\":' WHERE call = 'W9ENV' AND source = 'qrz'",
            [],
        )
        .unwrap();
    let s = d.get("station?call=W9ENV").await;
    assert_eq!(
        (s["verdict"].as_str(), s["addressFound"].is_null()),
        (Some("unknown"), true),
        "{s}"
    );
}

/// The date their card is marked with.
fn rcvd(d: &Desk, qso: i64) -> String {
    receipt(d, qso).and_then(|r| r.0).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn undoing_a_deleted_picture_never_changes_a_date_he_set() {
    if skip() {
        return;
    }
    let d = desk().await;
    let id = |r: &(u16, Value)| r.1["file"]["id"].as_str().unwrap().to_string();
    // he enters the card, then adds its picture, deletes it and takes that back
    d.ok(
        "POST",
        "received",
        json!({ "qsoId": 5, "at": "2025-02-02" }),
    )
    .await;
    let one = id(&d.upload("name=K8BBB%20front.jpg&qso=5", jpeg(1)).await);
    d.ok("DELETE", &format!("file/{one}"), json!({})).await;
    d.ok("POST", &format!("file/{one}/restore"), json!({}))
        .await;
    assert!(rcvd(&d, 5).starts_with("2025-02-02"), "{}", rcvd(&d, 5));
    // the date set on a picture that is the only thing saying the card came
    let two = id(&d.upload("name=K8AAA%20front.jpg&qso=1", jpeg(2)).await);
    d.ok(
        "PUT",
        &format!("file/{two}"),
        json!({ "rcvdAt": "2025-03-09" }),
    )
    .await;
    d.ok("DELETE", &format!("file/{two}"), json!({})).await;
    assert_eq!(rcvd(&d, 1), "");
    d.ok("POST", &format!("file/{two}/restore"), json!({}))
        .await;
    assert!(rcvd(&d, 1).starts_with("2025-03-09"), "{}", rcvd(&d, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn their_card_for_one_contact_is_not_credited_to_another() {
    if skip() {
        return;
    }
    let d = desk().await;
    // our card for the 20 m contact is in the mail; theirs is for the 40 m one under the other call
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "items": [{ "call": "K8AAA", "qsoIds": [1] }] }),
        )
        .await;
    let ours = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [ours] })).await;
    d.ok(
        "POST",
        "received",
        json!({ "qsoId": 2, "at": "2025-06-14" }),
    )
    .await;
    assert!(rcvd(&d, 2).starts_with("2025-06-14"), "{}", rcvd(&d, 2));
    assert_eq!(rcvd(&d, 1), "");
    // no second card of ours is queued for them
    assert_eq!(receipt(&d, 2).unwrap().1, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_dated_ahead_never_waits_less_than_no_days() {
    if skip() {
        return;
    }
    let d = desk().await;
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let card = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [card], "at": "2025-06-16" }))
        .await;
    let days = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"].as_i64() == Some(card))
            .unwrap()["waitingDays"]
            .as_f64()
    };
    assert_eq!(days(&d.get("cards").await), Some(0.0));
    // the released page's own route
    let old: Value = d
        .client
        .get(format!(
            "http://127.0.0.1:{}/api/qsl/cards?tab=await",
            d.port
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let list = if old.is_array() { &old } else { &old["cards"] };
    assert_eq!(days(list), Some(0.0));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_answer_to_who_a_card_goes_to() {
    if skip() {
        return;
    }
    let d = desk().await;
    let sql = d.sql();
    let us = address("MIA MANAGER", "Invented", "NY");
    known(&sql, "K4ZZZ", us.clone(), us);
    let mut own = address("BEA EXAMPLE", "Springfield", "OH");
    own["country"] = json!("United States");
    sql.execute("DELETE FROM lookup_cache WHERE call = 'K8BBB'", [])
        .unwrap();
    known(&sql, "K8BBB", own, json!({ "qslmgr": "QSL VIA K4ZZZ" }));
    // an old card: direct, nothing in via
    sql.execute(
        "INSERT INTO qsl_cards (id, qso_id, route, via, reason, queued_at, enclosed, note, created_at) VALUES (501, 5, 'direct', '', '', '2025-05-01T00:00:00.000Z', '', '', '2025-05-01T00:00:00.000Z')",
        [],
    )
    .unwrap();
    let sheet = async |card: i64| d.get(&format!("sheet?ids={card}")).await["sheets"][0].clone();
    let via = |s: &Value| {
        let boxes = s["boxes"].as_array().unwrap();
        boxes
            .iter()
            .find(|b| b["value"] == "to_radio" || b["value"] == "via")
            .unwrap();
        s["to"].as_str().unwrap().to_string()
    };
    let s = sheet(501).await;
    assert_eq!(via(&s), "K4ZZZ");
    assert!(s["boxes"].to_string().contains("K4ZZZ"), "{s}");
    assert!(
        s["problems"].to_string().contains("Addressed to K4ZZZ"),
        "{s}"
    );
    // a manager typed and then emptied on the tracking page stays emptied
    let old = async |body: Value| {
        let r = d
            .client
            .put(format!("http://127.0.0.1:{}/api/qsl/cards/501", d.port))
            .header("X-W1GIV", "1")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{}", r.status());
    };
    old(json!({ "route": "manager", "via": "K4ZZZ" })).await;
    old(json!({ "route": "direct", "via": "" })).await;
    let s = sheet(501).await;
    assert_eq!(via(&s), "K8BBB");
    assert!(!s["boxes"].to_string().contains("K4ZZZ"), "{s}");
    // a station abroad with a manager at home: the sheet, the price and the stock say the same stamp
    d.ok("PUT", "settings", json!({ "stockUs": 2, "stockIntl": 2 }))
        .await;
    sql.execute(
        "INSERT INTO qsl_cards (id, qso_id, route, via, reason, queued_at, enclosed, note, created_at) VALUES (502, 10, 'manager', 'K4ZZZ', '', '2025-05-01T00:00:00.000Z', '', '', '2025-05-01T00:00:00.000Z')",
        [],
    )
    .unwrap();
    assert_eq!(sheet(502).await["stamp"], "us");
    let m = d.ok("POST", "mail", json!({ "ids": [502] })).await;
    assert_eq!(m["cents"], 65);
    let o = d.get("overview").await;
    assert_eq!(
        (o["stockUs"].as_i64(), o["stockIntl"].as_i64()),
        (Some(1), Some(2))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_contact_does_not_take_the_card_record_with_it() {
    if skip() {
        return;
    }
    let d = desk().await;
    let delete = async |id: i64| {
        let r = d
            .client
            .delete(format!("http://127.0.0.1:{}/api/qsos/{id}", d.port))
            .header("X-W1GIV", "1")
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    };
    let kept = || -> i64 {
        d.sql()
            .query_row("SELECT COUNT(*) FROM qsl_kept", [], |r| r.get(0))
            .unwrap()
    };
    let main = || -> Option<i64> {
        d.sql()
            .query_row(
                "SELECT qso_id FROM qsl_cards WHERE sent_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .ok()
    };
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "items": [{ "call": "K8AAA", "qsoIds": [4, 3] }] }),
        )
        .await;
    let card = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [card] })).await;
    d.ok(
        "POST",
        "received",
        json!({ "cardId": card, "at": "2025-06-14" }),
    )
    .await;
    // the card moves to its other contact
    delete(4).await;
    assert_eq!((main(), kept()), (Some(3), 0));
    // with none left, what happened is kept and still counted
    delete(3).await;
    assert_eq!((main(), kept()), (None, 1));
    let years = d.get("stats").await["years"].clone();
    assert_eq!(
        (
            years[0]["mailed"].as_i64(),
            years[0]["cents"].as_i64(),
            years[0]["received"].as_i64()
        ),
        (Some(1), Some(65), Some(1)),
        "{years}"
    );
    let history = d.get("station?call=K8AAA").await["history"].to_string();
    assert!(
        history.contains("card record kept") && history.contains("2025-06-14"),
        "{history}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_card_counts_only_the_place_it_was_sent_for() {
    if skip() {
        return;
    }
    let d = desk().await;
    d.sql()
        .execute(
            "UPDATE qsos SET fields = json_set(fields, '$.STATE', 'NV') WHERE id = 3",
            [],
        )
        .unwrap();
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "items": [{ "call": "K8AAA", "qsoIds": [1, 3] }] }),
        )
        .await;
    let card = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [card] })).await;
    d.ok("POST", "received", json!({ "cardId": card })).await;
    let paper = d.get("awards").await.to_string();
    assert_eq!(states_on_paper(&d).await, 1, "{paper}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_the_layout_has_no_row_for_is_said() {
    if skip() {
        return;
    }
    let d = desk().await;
    let made = d.ok("POST", "write", json!({ "call": "K8AAA" })).await;
    let card = made["cardId"].as_i64().unwrap();
    let mut layout = d.get("settings").await["layout"].clone();
    layout["contactRows"] = json!(1);
    d.ok("PUT", "settings", json!({ "layout": layout })).await;
    let s = d.get(&format!("sheet?ids={card}")).await["sheets"][0].clone();
    assert!(
        s["problems"]
            .to_string()
            .contains("2 more on this card are not written"),
        "{s}"
    );
    assert_eq!(s["contacts"].as_array().unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_card_that_should_not_be_a_postcard_is_said() {
    if skip() {
        return;
    }
    let d = desk().await;
    let made = d.ok("POST", "write", json!({ "call": "K8BBB" })).await;
    let card = made["cardId"].as_i64().unwrap();
    d.sql()
        .execute("UPDATE qsl_cards SET route = 'bureau' WHERE id = ?", [card])
        .unwrap();
    d.sql()
        .execute(
            "UPDATE qsos SET fields = json_set(fields, '$.APP_W1GIV_BUSTED', 'Y') WHERE id = 5",
            [],
        )
        .unwrap();
    let s = d.get(&format!("sheet?ids={card}")).await["sheets"][0].to_string();
    assert!(s.contains("go by the bureau"), "{s}");
    assert!(s.contains("marked as a busted call"), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_comes_from_the_lookup_and_an_old_unanswered_card_stops_holding_it() {
    if skip() {
        return;
    }
    let d = desk().await;
    let ohio = async || {
        let v = d.get("send").await;
        v["newState"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["state"] == "OH")
    };
    // logged without a state: the one QRZ has for the call counts
    d.sql()
        .execute(
            "UPDATE qsos SET fields = json_remove(fields, '$.STATE') WHERE id IN (1, 2, 3, 4, 5)",
            [],
        )
        .unwrap();
    assert!(ohio().await);
    // a card on its way holds the state, until it is past the waiting time
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let card = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [card], "at": "2025-06-13" }))
        .await;
    assert!(!ohio().await);
    d.sql()
        .execute(
            "UPDATE qsl_cards SET sent_at = '2024-06-13T00:00:00.000Z' WHERE id = ?",
            [card],
        )
        .unwrap();
    assert!(ohio().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn mail_then_undo_puts_back_only_what_mailing_did() {
    if skip() {
        return;
    }
    let d = desk().await;
    d.ok("PUT", "settings", json!({ "stockUs": 0 })).await;
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let card = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [card] })).await;
    d.ok("POST", "unmail", json!({ "ids": [card] })).await;
    let o = d.get("overview").await;
    assert_eq!(o["stockUs"].as_i64(), Some(0));
    // it is still to be written
    let sheets = d.get("sheet").await["sheets"].clone();
    assert_eq!(sheets.as_array().unwrap().len(), 1, "{sheets}");
    assert_eq!(sheets[0]["written"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_up_for_the_day_after_three_requests_without_an_answer() {
    if skip() {
        return;
    }
    let five = |c: &Connection| {
        for (id, call) in (40..45).zip(["K8NEW", "K8NEX", "K8NEY", "K8NEZ", "K8NFA"]) {
            unknown_station(c, id, call);
        }
    };
    let (url, seen) = fake_qrz(Some("something went wrong")).await;
    let d = fetching(&url, "lookup", &five).await;
    d.get("overview").await;
    until("the reading stopped", async || {
        d.get("settings").await["fetching"]["stopped"].is_string()
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let asked = seen.lock().unwrap().clone();
    assert_eq!(
        asked.iter().filter(|a| a.starts_with("call ")).count(),
        3,
        "{asked:?}"
    );
    let kept: String = d
        .sql()
        .query_row("SELECT v FROM state WHERE k = 'qsl.stopped'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(kept.contains("something went wrong"), "{kept}");

    // a restart the same day reads the stop back
    let (url, seen) = fake_qrz(None).await;
    let d = fetching(&url, "lookup", &|c| {
        five(c);
        c.execute(
            "INSERT OR REPLACE INTO state (k, v) VALUES ('qsl.stopped', strftime('%Y-%m-%d', 'now') || char(9) || 'earlier today')",
            [],
        )
        .unwrap();
    })
    .await;
    d.get("overview").await;
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn many_uploads_at_once_are_all_taken() {
    if skip() {
        return;
    }
    let d = desk().await;
    let all = (0..30).map(|i| d.upload("name=K8BBB.jpg", jpeg(100 + i)));
    let got: Vec<u16> = futures_util::future::join_all(all)
        .await
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(got, vec![200; 30]);
}

#[tokio::test(flavor = "multi_thread")]
async fn fronts_pair_with_their_own_backs_and_a_stranded_picture_is_unmatched() {
    if skip() {
        return;
    }
    let d = desk().await;
    let mut ids = std::collections::HashMap::new();
    for (i, name) in [
        "K8BBB front 1",
        "K8BBB front 2",
        "K8BBB back 1",
        "K8BBB back 2",
    ]
    .iter()
    .enumerate()
    {
        let q = format!("name={}.jpg&qso=5", name.replace(' ', "%20"));
        let (s, v) = d.upload(&q, jpeg(40 + i as u8)).await;
        assert_eq!(s, 200, "{v}");
        ids.insert(*name, v["file"]["id"].as_str().unwrap().to_string());
    }
    let pair = |name: &str| -> String {
        d.sql()
            .query_row(
                "SELECT CAST(pair_id AS TEXT) FROM qsl_files WHERE id = ?",
                [&ids[name]],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(pair("K8BBB back 1"), ids["K8BBB front 1"]);
    assert_eq!(pair("K8BBB back 2"), ids["K8BBB front 2"]);
    // the contact goes: its pictures wait to be matched again
    let unmatched = async || d.get("files?kind=unmatched").await["files"].to_string();
    assert!(!unmatched().await.contains("K8BBB front 1"));
    let r = d
        .client
        .delete(format!("http://127.0.0.1:{}/api/qsos/5", d.port))
        .header("X-W1GIV", "1")
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert!(
        unmatched().await.contains("K8BBB front 1"),
        "{}",
        unmatched().await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_licence_and_the_logs_own_qsl_via_are_said() {
    if skip() {
        return;
    }
    let d = desk().await;
    d.sql()
        .execute(
            "INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES ('K8BBB', 'callook', '2025-06-01T00:00:00.000Z', 1, ?)",
            [json!({ "fields": { "licenseStatus": "Expired" } }).to_string()],
        )
        .unwrap();
    d.sql()
        .execute(
            "UPDATE qsos SET fields = json_set(fields, '$.QSL_VIA', 'K8MGR') WHERE id = 5",
            [],
        )
        .unwrap();
    let station = d.get("station?call=K8BBB").await;
    let evidence = station["evidence"].to_string();
    assert!(
        evidence.contains("your log") && evidence.contains("K8MGR"),
        "{evidence}"
    );
    let made = d.ok("POST", "write", json!({ "call": "K8BBB" })).await;
    let s = d.get(&format!("sheet?ids={}", made["cardId"])).await["sheets"][0].clone();
    assert!(
        s["problems"].to_string().contains("licence is expired"),
        "{s}"
    );
    assert_eq!(s["to"], "K8MGR");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_heic_picture_is_kept_beside_what_was_made_of_it() {
    if skip() {
        return;
    }
    let d = desk().await;
    let (_, v) = d.upload("name=K8BBB%20front.jpg&qso=5", jpeg(1)).await;
    let id = v["file"]["id"].as_str().unwrap().to_string();
    let mut heic = b"\0\0\0\x18ftypheic".to_vec();
    heic.extend([7u8; 64]);
    let path = format!("file/{id}/original");
    let (s, v) = d
        .send("PUT", &path, "application/octet-stream", jpeg(2))
        .await;
    assert_eq!(s, 422, "{v}");
    let (s, v) = d
        .send("PUT", &path, "application/octet-stream", heic.clone())
        .await;
    assert_eq!(s, 200, "{v}");
    let r = d.client.get(d.url(&path)).send().await.unwrap();
    assert_eq!(r.headers()["content-type"], "image/heic");
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(r.bytes().await.unwrap().to_vec(), heic);
    let listed = d.get("station?call=K8BBB").await["files"].to_string();
    assert!(listed.contains(&path), "{listed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_to_was_and_dxcc_counts_as_the_awards_do() {
    if skip() {
        return;
    }
    let d = desk().await;
    let got = async || {
        let o = d.get("overview").await;
        ["states", "statesWaiting", "countries", "countriesWaiting"].map(|k| o[k].as_i64().unwrap())
    };
    // one card to Ohio and one to Germany in the mail
    let q = d
        .ok("POST", "queue", json!({ "calls": ["K8AAA", "DL1AAA"] }))
        .await;
    let ids: Vec<i64> = q["queued"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["cardId"].as_i64().unwrap())
        .collect();
    d.ok("POST", "mail", json!({ "ids": ids })).await;
    // the United States is a country too: Ohio's card may bring it
    assert_eq!(got().await, [0, 1, 0, 2]);
    let send = d.get("send").await["counts"].clone();
    assert_eq!(
        (
            send["paperStatesWaiting"].as_i64(),
            send["paperCountriesWaiting"].as_i64()
        ),
        (Some(1), Some(2))
    );
    // a card for a contact made far from here: no state toward WAS, the country still counts
    d.ok("POST", "received", json!({ "qsoId": 9 })).await;
    assert_eq!(got().await, [0, 1, 1, 1]);
}

/// What is chosen unasked for the remarks has to be true: another station of his counts, and so does not knowing.
#[tokio::test(flavor = "multi_thread")]
async fn a_remark_says_nothing_that_may_be_wrong() {
    if skip() {
        return;
    }
    let d = desk_seeded(&[], &|c| {
        let at = |state: &str, grid: &str| json!({ "STATE": state, "DXCC": "291", "GRIDSQUARE": grid, "MY_GRIDSQUARE": "DM79wa", "RST_SENT": "-05" });
        // Texas from the old place years ago, and again now
        qso(c, 50, "oldqth", "K5OLD", "20m", "2015-01-05T01:00:00.000Z", at("TX", "EM10"));
        qso(c, 51, "home", "K5NEW", "20m", "2025-01-05T01:00:00.000Z", at("TX", "EM10"));
        // Oregon never before
        qso(c, 52, "home", "K7ORE", "20m", "2025-01-06T01:00:00.000Z", at("OR", "CN85"));
        // Nevada never before that he knows of, but K0BAD (3 February) has no state
        qso(c, 53, "home", "K7NEV", "20m", "2025-02-06T01:00:00.000Z", at("NV", "DM26"));
        // logged far from the home its state is taken from
        qso(c, 54, "home", "K7FAR", "20m", "2025-01-07T01:00:00.000Z",
            json!({ "DXCC": "291", "GRIDSQUARE": "EM57", "MY_GRIDSQUARE": "DM79wa", "RST_SENT": "-05" }));
        for (call, state, grid) in [("K5NEW", "TX", "EM10dg"), ("K7ORE", "OR", "CN87aa"), ("K7FAR", "MT", "DN28aa")] {
            let mut f = address("Al Example", "Sometown", state);
            f["grid"] = grid.into();
            known(c, call, f, json!({ "qslmgr": "DIRECT" }));
        }
    })
    .await;
    let sheet = async |call: &str| {
        let q = d.ok("POST", "queue", json!({ "calls": [call] })).await;
        let id = q["queued"][0]["cardId"].as_i64().unwrap();
        d.get(&format!("sheet?ids={id}")).await["sheets"][0].clone()
    };
    let texas = sheet("K5NEW").await;
    // his grid and QRZ's six characters are known, and QRZ's is the finer form of the one logged
    let said = texas["remark"].as_str().unwrap();
    assert!(
        said.ends_with(" between us") && !said.starts_with("About"),
        "{said}"
    );
    assert!(
        !texas["remarks"].to_string().contains("first contact"),
        "{texas}"
    );
    let oregon = sheet("K7ORE").await;
    assert_eq!(oregon["remark"], "My first contact with Oregon");
    // QRZ's grid is another square than the one logged: that one stands, and four characters are not exact
    let far = oregon["remarks"][1].as_str().unwrap();
    assert!(far.starts_with("About ") && far.contains("0 km ("), "{far}");
    assert!(
        !sheet("K7NEV").await["remarks"]
            .to_string()
            .contains("first contact")
    );
    let away = sheet("K7FAR").await;
    assert!(
        !away["remarks"].to_string().contains("first contact"),
        "{away}"
    );
    let warned = away["problems"].to_string();
    assert!(
        warned.contains("Montana") && warned.contains("EM57") && warned.contains("DN28"),
        "{warned}"
    );
    assert!(
        !oregon["problems"].to_string().contains("home address"),
        "{oregon}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_country_confirmed_from_another_place_gets_no_overseas_card() {
    if skip() {
        return;
    }
    let d = desk_seeded(&[], &|c| {
        qso(
            c,
            50,
            "oldqth",
            "DL9OLD",
            "20m",
            "2015-01-05T01:00:00.000Z",
            json!({ "DXCC": "230" }),
        );
        c.execute("UPDATE qsos SET lotw_qsl = 1 WHERE id = 50", [])
            .unwrap();
    })
    .await;
    let list = d.get("send").await;
    assert!(!list.to_string().contains("DL1AAA"), "{list}");
}

/// Evening in Denver is the next day in UTC: the card says the day he had. What a tap takes away stays readable.
#[tokio::test(flavor = "multi_thread")]
async fn dates_are_his_day_and_a_tap_loses_none() {
    if skip() {
        return;
    }
    let d = desk_with(&[
        ("TZ", "America/Denver"),
        ("W1GIV_FAKE_NOW", "2025-06-15T01:30:00Z"),
    ])
    .await;
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let card = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [card] })).await;
    // the mark is set that evening, and their card comes the same evening: it clears it
    d.ok("PUT", "mark", json!({ "call": "K8AAA", "mark": "no" }))
        .await;
    let got = d.ok("POST", "received", json!({ "cardId": card })).await;
    assert_eq!(got["markCleared"], true);
    let (sent, rcvd): (String, String) = d
        .sql()
        .query_row(
            "SELECT sent_at, rcvd_at FROM qsl_cards WHERE id = ?",
            [card],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((&sent[..10], &rcvd[..10]), ("2025-06-14", "2025-06-14"));
    d.ok("POST", "not-received", json!({ "cardId": card }))
        .await;
    d.ok("POST", "unmail", json!({ "ids": [card] })).await;
    let h = d.get("station?call=K8AAA").await["history"].to_string();
    assert!(h.contains("marked mailed on 2025-06-14, 65 cents"), "{h}");
    assert!(h.contains("marked received on 2025-06-14"), "{h}");
}

/// What was read is kept between requests: whatever another program changes in the log shows in the next answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_by_another_program_shows_at_once() {
    if skip() {
        return;
    }
    let d = desk().await;
    let c = Connection::open(&d.db).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let station = |v: &Value| (v["name"].clone(), v["allContacts"].as_array().map(Vec::len));
    qso(
        &c,
        9001,
        "home",
        "K9ZZZ",
        "20m",
        "2025-05-01T10:00:00.000Z",
        json!({ "DXCC": "291" }),
    );
    let first = station(&d.get("station?call=K9ZZZ").await);
    assert_eq!(first.1, Some(1));
    assert_eq!(first, station(&d.get("station?call=K9ZZZ").await));
    // a contact
    qso(
        &c,
        9002,
        "home",
        "K9ZZZ",
        "40m",
        "2025-05-02T10:00:00.000Z",
        json!({ "DXCC": "291" }),
    );
    assert_eq!(station(&d.get("station?call=K9ZZZ").await).1, Some(2));
    // a lookup, and one that takes its place
    for name in ["First Example", "Other Example"] {
        c.execute("DELETE FROM lookup_cache WHERE call = 'K9ZZZ'", [])
            .unwrap();
        known(&c, "K9ZZZ", address(name, "Austin", "TX"), json!({}));
        c.execute(
            "UPDATE lookup_cache SET at = at || ? WHERE call = 'K9ZZZ'",
            [name],
        )
        .unwrap();
        assert_eq!(d.get("station?call=K9ZZZ").await["name"], json!(name));
    }
    // a mark
    assert!(d.get("station?call=K9ZZZ").await["mark"].is_null());
    c.execute(
        "INSERT INTO qsl_marks (call, mark, reason, set_at) VALUES ('K9ZZZ', 'no', 'said so', '2025-06-01T00:00:00.000Z')",
        [],
    )
    .unwrap();
    assert_eq!(d.get("station?call=K9ZZZ").await["mark"]["mark"], "no");
    // a contact taken away
    c.execute("DELETE FROM qsos WHERE id = 9002", []).unwrap();
    assert_eq!(station(&d.get("station?call=K9ZZZ").await).1, Some(1));
}

/// Every card in exactly one stage, whatever order things happen in, and each count the length of its list.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_is_in_one_stage_and_the_counts_are_its_lists() {
    if skip() {
        return;
    }
    let d = desk().await;
    let agree = async |what: &str| {
        let (o, cards) = (d.get("overview").await, d.get("cards").await);
        let n = |s: &str| {
            cards
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["state"] == s)
                .count() as u64
        };
        for (k, s) in [
            ("toWrite", "write"),
            ("written", "written"),
            ("mailed", "mailed"),
            ("answered", "answered"),
            ("received", "received"),
        ] {
            assert_eq!(o[k].as_u64(), Some(n(s)), "{what}: {k} in {o}");
        }
        let sheet = d.get("sheet").await;
        assert_eq!(
            sheet["total"].as_u64(),
            Some(n("write")),
            "{what}: the copy sheet"
        );
        assert_eq!(
            sheet["sheets"].as_array().unwrap().len() as u64,
            n("write"),
            "{what}: the copy sheet"
        );
    };
    let state = async |id: i64| {
        let cards = d.get("cards").await;
        cards
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .map(|c| {
                (
                    c["state"].as_str().unwrap().to_string(),
                    c["owed"] == true,
                    c["queuedAt"].as_str().unwrap_or("").to_string(),
                )
            })
    };
    let s = |a: &str, owed: bool| Some((a.to_string(), owed));
    let short = |v: Option<(String, bool, String)>| v.map(|v| (v.0, v.1));
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "calls": ["K8AAA", "K8BBB", "W5BUR", "DL1AAA"] }),
        )
        .await;
    let ids: Vec<i64> = q["queued"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["cardId"].as_i64().unwrap())
        .collect();
    let (a, b, bureau, abroad) = (ids[0], ids[1], ids[2], ids[3]);
    d.sql()
        .execute(
            "UPDATE qsl_cards SET route = 'bureau' WHERE id = ?",
            [bureau],
        )
        .unwrap();
    agree("queued").await;
    // the bureau's card is on the sheet and takes no stamp
    let o = d.get("overview").await;
    assert_eq!(
        (o["needUs"].as_u64(), o["needIntl"].as_u64()),
        (Some(2), Some(1))
    );

    // written, then theirs comes first: still to be mailed, never back to be written
    let card = |id: i64| format!("card/{id}");
    d.ok("PUT", &card(a), json!({ "written": true })).await;
    assert_eq!(short(state(a).await), s("written", false));
    d.ok("POST", "received", json!({ "cardId": a })).await;
    assert_eq!(short(state(a).await), s("written", true));
    agree("theirs came for a written card").await;
    // theirs first, then ours written: on to the mail
    d.ok("POST", "received", json!({ "cardId": b })).await;
    assert_eq!(short(state(b).await), s("write", true));
    let place = state(b).await.unwrap().2;
    d.ok("PUT", &card(b), json!({ "noReply": true })).await;
    assert_eq!(short(state(b).await), s("received", false));
    agree("no reply").await;
    // taking the receipt back puts the card where it was, in its old place
    d.ok("POST", "not-received", json!({ "cardId": b })).await;
    assert_eq!(state(b).await, Some(("write".into(), false, place)));
    d.refused("PUT", &card(b), json!({ "noReply": true })).await;
    d.ok("PUT", &card(b), json!({ "first": true })).await;
    // another type is refused, never taken for "no"
    for b_ in [
        json!({ "written": "true" }),
        json!({ "written": null }),
        json!({ "noReply": 1 }),
        json!({ "first": "yes" }),
        json!({ "remark": 5 }),
    ] {
        d.refused("PUT", &card(b), b_).await;
    }
    d.refused("POST", "received", json!({ "cardId": b, "at": 5 }))
        .await;
    d.refused("POST", "mail", json!({ "ids": [b], "at": 20250614 }))
        .await;
    assert_eq!(d.get("sheet").await["sheets"][0]["cardId"], b);
    d.refused("PUT", &card(a), json!({ "first": true })).await;

    d.ok("POST", "mail", json!({ "ids": [a, abroad] })).await;
    assert_eq!(short(state(a).await), s("answered", false));
    assert_eq!(short(state(abroad).await), s("mailed", false));
    agree("mailed").await;
    d.refused("PUT", &card(abroad), json!({ "written": false }))
        .await;
    d.refused("DELETE", &card(abroad), json!({})).await;
    d.refused("POST", "mail", json!({ "ids": [b], "at": "2014-01-01" }))
        .await;

    // taken off, and put back exactly
    d.ok(
        "PUT",
        &card(b),
        json!({ "remark": "Hello", "written": true }),
    )
    .await;
    let before = d.get("cards").await;
    let gone = d.ok("DELETE", &card(b), json!({})).await;
    assert_eq!(state(b).await, None);
    agree("taken off").await;
    d.ok("POST", "put-back", json!({ "card": gone["card"] }))
        .await;
    let after = d.get("cards").await;
    let bare = |v: &Value| {
        let mut v = v.clone();
        for c in v.as_array_mut().unwrap() {
            c["id"] = Value::Null;
        }
        v
    };
    assert_eq!(bare(&before), bare(&after));
    // twice is refused
    d.refused("POST", "put-back", json!({ "card": gone["card"] }))
        .await;
    d.refused("POST", "put-back", json!({})).await;
}

/// Theirs names another contact than the card we wrote: ours stops waiting, the contact named keeps the credit.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_for_another_contact_still_answers_ours() {
    if skip() {
        return;
    }
    let d = desk().await;
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "items": [{ "call": "K8AAA", "qsoIds": [1] }] }),
        )
        .await;
    let ours = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [ours], "at": "2025-06-10" }))
        .await;
    let r = d
        .ok(
            "POST",
            "received",
            json!({ "qsoId": 3, "at": "2025-06-14" }),
        )
        .await;
    assert_eq!(
        (&r["card"]["id"], &r["card"]["state"]),
        (&json!(ours), &json!("answered"))
    );
    let cards = d.get("cards").await;
    assert_eq!(cards.as_array().unwrap().len(), 1, "{cards}");
    assert_eq!(
        (rcvd(&d, 1).as_str(), &rcvd(&d, 3)[..10]),
        ("", "2025-06-14")
    );
    let stats = d.get("stats").await;
    assert_eq!(stats["overall"]["answered"], 1);
    assert_eq!(stats["years"][0]["received"], 1);
    d.ok("POST", "not-received", json!({ "cardId": ours }))
        .await;
    let cards = d.get("cards").await;
    assert_eq!(cards[0]["state"], "mailed", "{cards}");
    assert_eq!(cards.as_array().unwrap().len(), 1);
}

/// They sent a grid far from home: the home state is not where the contact was made.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_away_from_home_counts_for_no_state() {
    if skip() {
        return;
    }
    let d = desk_seeded(&[], &|c| {
        c.execute(
            "UPDATE qsos SET fields = json_set(json_remove(fields, '$.STATE'), '$.GRIDSQUARE', 'DM79') WHERE id IN (1, 2, 3, 4, 5)",
            [],
        )
        .unwrap();
        c.execute(
            "UPDATE lookup_cache SET data = json_set(data, '$.fields.grid', 'EM89') WHERE call IN ('K8AAA', 'K8BBB')",
            [],
        )
        .unwrap();
    })
    .await;
    let v = d.get("send").await;
    assert!(!v["newState"].to_string().contains("K8AAA"), "{v}");
    let row = v["others"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["call"] == "K8AAA")
        .unwrap()
        .clone();
    assert!(row["away"].as_str().unwrap().contains("Ohio"), "{row}");
    let q = d.ok("POST", "queue", json!({ "calls": ["K8AAA"] })).await;
    let id = q["queued"][0]["cardId"].as_i64().unwrap();
    let sheet = d.get(&format!("sheet?ids={id}")).await["sheets"][0]["problems"].to_string();
    assert!(sheet.contains("does not count for Ohio"), "{sheet}");
    d.ok("POST", "mail", json!({ "ids": [id] })).await;
    d.ok("POST", "received", json!({ "cardId": id })).await;
    assert_eq!(states_on_paper(&d).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn their_card_counts_exactly_the_contacts_ticked_off_it() {
    if skip() {
        return;
    }
    let d = desk().await;
    // ours names one contact; theirs names that one and another we never wrote
    let q = d
        .ok(
            "POST",
            "queue",
            json!({ "items": [{ "call": "K8AAA", "qsoIds": [1] }] }),
        )
        .await;
    let ours = q["queued"][0]["cardId"].as_i64().unwrap();
    d.ok("POST", "mail", json!({ "ids": [ours] })).await;
    let named = |v: &Value| -> Vec<i64> {
        v["card"]["theirs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_i64().unwrap())
            .collect()
    };
    let r = d.ok("POST", "received", json!({ "qsoIds": [3, 1] })).await;
    assert_eq!(named(&r), [1, 3]);
    assert_eq!(r["card"]["theirs"][0]["rstRcvd"], "-12");
    d.refused("POST", "received", json!({ "qsoIds": [1, 5] }))
        .await;
    d.refused("POST", "received", json!({ "qsoIds": [] })).await;
    // taken back, then only one of the two: the other is not assumed from the same state
    d.ok(
        "POST",
        "not-received",
        json!({ "cardId": ours, "cardIds": r["cardIds"] }),
    )
    .await;
    assert_eq!(rcvd(&d, 1), "");
    let r = d.ok("POST", "received", json!({ "qsoIds": [1] })).await;
    assert_eq!(named(&r), [1]);
}
