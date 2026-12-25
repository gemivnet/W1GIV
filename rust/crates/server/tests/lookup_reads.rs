//! `GET /api/lookup/:call` in Rust against the TypeScript server, with every provider settled without the network: QRZ and
//! callook answers are in `lookup_cache` (made just now by the seed, from invented records), the local license build is a
//! folder of gzipped shards this test writes. The TypeScript server runs with `fetch` replaced by a function that throws, so a
//! request that would have gone out shows as a "NETWORK" source error (and the test refuses any). Each request is made to
//! the TypeScript server, to Rust in front of it, and to Rust with the TypeScript server unreachable (so it was Rust that
//! answered). `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/harness.rs"]
mod harness;
use flate2::{Compression, write::GzEncoder};
use harness::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;
use w1giv_server::{Options, serve};

fn fnv(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for u in s.encode_utf16() {
        h ^= u as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

/// A license build with the invented licensees of the test: 3 shards each for ids and places.
fn build(dir: &Path) {
    let n = 3u32;
    let mut ids: Vec<serde_json::Map<String, Value>> = (0..n).map(|_| Default::default()).collect();
    let mut places: Vec<serde_json::Map<String, Value>> =
        (0..n).map(|_| Default::default()).collect();
    let mut add = |call: &str, place: &str, a: Value, person: Value| {
        let slug = format!("p-{call}");
        ids[(fnv(call) % n) as usize]
            .insert(call.into(), json!([["call", place, slug, "am", "r1"]]));
        let mut person = person;
        person["p"] = json!(slug);
        places[(fnv(place) % n) as usize].insert(
            place.into(),
            json!({ "b": "x", "a": a, "people": [person] }),
        );
    };
    let rec = |call: &str, extra: Value| {
        let mut r = json!({ "s": "am", "d": { "call": call } });
        for (k, v) in extra.as_object().unwrap() {
            if k == "d" {
                for (k2, v2) in v.as_object().unwrap() {
                    r["d"][k2] = v2.clone();
                }
            } else {
                r[k] = v.clone();
            }
        }
        r
    };
    add(
        "K1ABC",
        "pl-1",
        json!({ "st": "1 MAIN ST", "c": "ANYTOWN", "s": "CO", "z": "80000" }),
        json!({ "n": { "first": "PAT", "middle": "Q", "last": "EXAMPLE", "sfx": "III" }, "r": [
            rec("K1ABC", json!({ "d": { "cls": "G", "st": "E", "g": "2010-01-01" } })),
            rec("K1ABC", json!({ "cur": 1, "latest": 1, "d": { "cls": "E", "st": "A", "g": "2020-01-02", "e": "2030-01-02", "pc": "K1OLD" } })),
            rec("K1ABC", json!({ "latest": 1, "d": { "cls": "X", "st": "C", "g": "2021-01-01" } })),
        ] }),
    );
    add(
        "W1AW",
        "pl-2",
        json!({ "st": "5 CLUB RD", "c": "NEWINGTON", "s": "CT", "z": "06111" }),
        json!({ "n": { "k": "o", "org": "EXAMPLE ARC OF ARRL" }, "r": [
            rec("W1AW", json!({ "cur": 1, "withheld": 1, "d": { "cls": "E", "st": "A", "g": "2015-05-05" } })),
        ] }),
    );
    add(
        "KH6ABC",
        "pl-3",
        json!({ "st": "9 PALM WAY", "c": "HILO", "s": "HI", "z": "96720" }),
        json!({ "n": { "d": "LEI of the ISLANDS" }, "r": [
            rec("KH6ABC", json!({ "cur": 1, "d": { "cls": "T", "st": "A", "g": "2022-02-02", "e": "2032-02-02" } })),
            // a record of another call under the same person, and one from another source: neither is this call's
            json!({ "s": "am", "d": { "call": "KH6OLD", "cls": "N" } }),
            json!({ "s": "gm", "d": { "call": "KH6ABC", "cls": "N" } }),
        ] }),
    );
    // a call whose place is missing from its shard, and one whose person has no records
    ids[(fnv("K1GHOST") % n) as usize].insert(
        "K1GHOST".into(),
        json!([["call", "pl-none", "p-x", "am", "r1"]]),
    );
    for (i, (idm, plm)) in ids.iter().zip(places.iter()).enumerate() {
        for (what, m) in [("ids", idm), ("places", plm)] {
            let d = dir.join("b1").join(what);
            std::fs::create_dir_all(&d).unwrap();
            let mut z = GzEncoder::new(Vec::new(), Compression::default());
            z.write_all(serde_json::to_string(m).unwrap().as_bytes())
                .unwrap();
            std::fs::write(d.join(format!("{i}.json.gz")), z.finish().unwrap()).unwrap();
        }
    }
    std::fs::write(
        dir.join("manifest.json"),
        json!({ "build": "b1", "shards": { "ids": { "n": n }, "places": { "n": n } } }).to_string(),
    )
    .unwrap();
}

struct A {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

async fn get(c: &reqwest::Client, port: u16, path: &str) -> A {
    let res = c
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on {port}: {e}"));
    let status = res.status().as_u16();
    let mut headers = BTreeMap::new();
    for (k, v) in res.headers() {
        if [
            "date",
            "connection",
            "keep-alive",
            "content-length",
            "transfer-encoding",
            "x-powered-by",
        ]
        .contains(&k.as_str())
        {
            continue;
        }
        headers.insert(
            k.as_str().to_string(),
            v.to_str().unwrap_or("<binary>").to_string(),
        );
    }
    A {
        status,
        headers,
        body: res.bytes().await.unwrap().to_vec(),
    }
}

async fn run(licenses: &str, paths: &[&str], expect: &[(&str, &str)]) {
    let work = tempfile::tempdir().unwrap();
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in [
        ("W1GIV_SEED_LOOKUP", "1"),
        ("W1GIV_SEED_NO_NET", "1"),
        ("W1GIV_FAKE_NOW", ""),
        ("W1GIV_CALLOOK", "on"),
        ("QRZ_USERNAME", "n0call-invented"),
        ("QRZ_PASSWORD", "invented-password"),
        ("W1GIV_LICENSES_DIR", licenses),
    ] {
        env.insert(k.into(), v.into());
    }
    let ts = start_ts(&work.path().join("ts"), false, &env);
    let rdir = work.path().join("rust");
    std::fs::create_dir_all(&rdir).unwrap();
    let rdb = rdir.join("w1giv.sqlite");
    std::fs::copy(&ts.db, &rdb).unwrap();
    let root = root();
    let mut renv: HashMap<String, String> = env.clone().into_iter().collect();
    for (k, v) in [
        ("W1GIV_DATA", rdir.to_str().unwrap().to_string()),
        ("W1GIV_DB", rdb.to_str().unwrap().to_string()),
        (
            "W1GIV_STATIONS",
            root.join("test/fixtures/stations.yaml")
                .to_str()
                .unwrap()
                .to_string(),
        ),
        ("W1GIV_APP_ROOT", root.to_str().unwrap().to_string()),
        ("TZ", "America/Denver".to_string()),
        ("PATH", std::env::var("PATH").unwrap_or_default()),
        (
            "HOME",
            std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
        ),
    ] {
        renv.insert(k.into(), v);
    }
    let o = Options {
        env: renv,
        ts_url: format!("http://127.0.0.1:{}", ts.port),
        app_root: root.clone(),
    };
    let (front, _t1) = serve(&o, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let o2 = Options {
        ts_url: "http://127.0.0.1:9".into(),
        ..o.clone()
    };
    let (alone, _t2) = serve(&o2, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let c = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut bad = vec![];
    for p in paths {
        let t = get(&c, ts.port, p).await;
        let text = String::from_utf8_lossy(&t.body).to_string();
        assert!(
            !text.contains("NETWORK"),
            "{p} would have gone to the network: {text}"
        );
        for (what, port) in [
            ("Rust in front of TypeScript", front.port()),
            ("Rust alone", alone.port()),
        ] {
            // a percent-escaped path is the TypeScript server's (it decodes it), so Rust alone cannot answer it
            if p.contains('%') && what == "Rust alone" {
                continue;
            }
            let r = get(&c, port, p).await;
            if r.status != t.status || r.headers != t.headers || r.body != t.body {
                bad.push(format!(
                    "{p} ({what}): status {} vs {} (TypeScript)\n  TypeScript {}\n  Rust       {}",
                    r.status,
                    t.status,
                    text,
                    String::from_utf8_lossy(&r.body)
                ));
            }
        }
    }
    // the answers are the ones the seed means, so what was compared was not an empty shell
    for (p, needle) in expect {
        let t = get(&c, ts.port, p).await;
        let text = String::from_utf8_lossy(&t.body).to_string();
        assert!(text.contains(needle), "{p} lacks {needle}: {text}");
    }
    assert!(
        bad.is_empty(),
        "{} differ:\n{}",
        bad.len(),
        bad.join("\n\n")
    );
    eprintln!(
        "lookup: {} paths x 2, identical (licenses: {licenses:?})",
        paths.len()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_looks_a_call_up_like_typescript_without_the_network() {
    if std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1") {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the lookup test did NOT run");
        return;
    }
    let lic = tempfile::tempdir().unwrap();
    build(lic.path());
    let dir = lic.path().to_str().unwrap();
    run(
        dir,
        &[
            "/api/lookup/K1ABC",
            "/api/lookup/k1abc",
            "/api/lookup/K1ABC/P",
            "/api/lookup/K1ABC/MM",
            "/api/lookup/W1AW",
            "/api/lookup/VP2E/W1AW",
            "/api/lookup/N0CALL",
            "/api/lookup/KH6ABC",
            "/api/lookup/KL7ABC",
            "/api/lookup/VE3XYZ",
            "/api/lookup/5B4ABC",
            "/api/lookup/JA1ZZZ",
            "/api/lookup/AB",
            "/api/lookup/ABC",
            "/api/lookup/K1AB%20C",
            "/api/lookup/%E9",
            "/api/lookup/AAAAAAAAAAAAAAAAAAAA1",
        ],
        &[
            ("/api/lookup/K1ABC", "\"licenseClass\":\"Amateur Extra\""),
            ("/api/lookup/K1ABC", "\"qslVia\":\"K9ABC\""),
            ("/api/lookup/W1AW", "Example ARC Of ARRL"),
            ("/api/lookup/N0CALL", "\"from\""),
            ("/api/lookup/VP2E/W1AW", "\"homeCall\":\"W1AW\""),
            ("/api/lookup/KH6ABC", "LEI of the ISLANDS"),
        ],
    )
    .await;
    // no license build: the same error text, callook and QRZ from the cache
    run(
        &lic.path().join("nowhere").to_string_lossy(),
        &[
            "/api/lookup/K1ABC",
            "/api/lookup/N0CALL",
            "/api/lookup/VE3XYZ",
        ],
        &[("/api/lookup/K1ABC", "no license build in")],
    )
    .await;
    // no license folder set at all
    run(
        "",
        &["/api/lookup/K1ABC", "/api/lookup/KL7ABC"],
        &[("/api/lookup/K1ABC", "W1GIV_LICENSES_DIR not set")],
    )
    .await;
}
