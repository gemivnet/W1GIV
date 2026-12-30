//! The station app's routes against the TypeScript ones, live: pairing, hello, beat, the page's list, changing and
//! unpairing, and an app paired with one server that stays paired with the other. Only 127.0.0.1.
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/hub_sides.rs"]
mod sides;

use app::*;
use serde_json::{Value, json};
use sides::*;

struct Both {
    ts: Theirs,
    rs: Ours,
}

impl Both {
    async fn start(env: &[(&str, &str)]) -> Both {
        Both {
            ts: theirs(env, "").await,
            rs: ours(env, "").await,
        }
    }

    async fn page(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let t = call(&self.ts, None, method, path, body.clone()).await;
        let r = call(&self.rs, None, method, path, body.clone()).await;
        assert_eq!(
            (r.0, steady(&r.1)),
            (t.0, steady(&t.1)),
            "{method} {path} {body:?} (Rust, then TypeScript)"
        );
        r.1
    }

    async fn from(&self, ta: &App, ra: &App, path: &str, body: Value) -> Value {
        let t = call(&self.ts, Some(&ta.token), "POST", path, Some(body.clone())).await;
        let r = call(&self.rs, Some(&ra.token), "POST", path, Some(body.clone())).await;
        assert_eq!(
            (r.0, steady(&r.1)),
            (t.0, steady(&t.1)),
            "{path} {body} (Rust, then TypeScript)"
        );
        r.1
    }
}

fn report() -> Value {
    json!({
        "version": "0.9.0", "platform": "windows", "host": "shack-pc",
        "devices": {
            "serial": [{ "path": "COM6", "vid": "10C4", "pid": "EA60" }, { "path": "COM1" }],
            "playback": ["Speakers (USB Audio CODEC )", "Monitor"],
            "capture": ["Microphone (USB Audio CODEC )", "Line in (IC-7100)"],
        },
        "wsjtx": { "running": false }, "hamlib": "4.7.1", "radio": { "present": true }, "jobs": { "noise": "idle" },
        "rigctld": { "addresses": ["192.0.2.7:4532"] }, "problems": ["an invented problem"],
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_hello_and_the_station_page() {
    if skip() {
        return;
    }
    let p = Both::start(&[("W1GIV_WSJTX_ADVERTISE", "192.0.2.10")]).await;
    p.page("GET", "/api/station/agents", None).await;
    for body in [
        json!({}),
        json!({ "code": "XXXX-XXXX" }),
        json!({ "code": null, "name": "x" }),
        json!([1]),
        json!("text"),
    ] {
        p.page("POST", "/api/station/pair", Some(body)).await;
    }
    // no token, a wrong one, one too short
    for token in [None, Some("x"), Some("abcdefghijklmnopqrstuvwxyz0123")] {
        for path in [
            "/api/station/hello",
            "/api/station/beat",
            "/api/sstv/agent",
            "/api/sstv/agent/audio",
        ] {
            let t = call(&p.ts, token, "POST", path, Some(json!({}))).await;
            let r = call(&p.rs, token, "POST", path, Some(json!({}))).await;
            assert_eq!(r, t, "{path} {token:?}");
            assert_eq!(r.0, 401);
        }
    }
    // pair codes: the form, and each works once
    for s in [&p.ts.side, &p.rs.side] {
        let (c, v) = post(s, "/api/station/pair-code", json!({})).await;
        assert_eq!(c, 200);
        let code = v["code"].as_str().unwrap();
        let form = code.len() == 9 && code.as_bytes()[4] == b'-';
        let letters = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789-";
        assert!(form && code.chars().all(|c| letters.contains(c)), "{code}");
        let loose = format!(" {} ", code.to_lowercase().replace('-', " "));
        let (c, v) = post(
            s,
            "/api/station/pair",
            json!({ "code": loose, "host": "h".repeat(100) }),
        )
        .await;
        assert_eq!(c, 200, "{v}");
        assert_eq!(
            v["name"].as_str().unwrap().len(),
            80,
            "the host, when no name: {v}"
        );
        assert_eq!(v["token"].as_str().unwrap().len(), 43);
        let (c, v) = post(s, "/api/station/pair", json!({ "code": code })).await;
        assert_eq!(c, 403, "{v}");
        // an old code is no code
        let (_, v) = post(s, "/api/station/pair-code", json!({})).await;
        s.sql("UPDATE station_pair_codes SET expires_at = '2000-01-01T00:00:00.000Z'");
        let (c, _) = post(s, "/api/station/pair", json!({ "code": v["code"] })).await;
        assert_eq!(c, 403);
    }
    let (ta, ra) = (App::pair(&p.ts).await, App::pair(&p.rs).await);
    p.from(&ta, &ra, "/api/station/beat", json!({})).await;
    p.from(&ta, &ra, "/api/station/hello", json!({})).await;
    let h = p.from(&ta, &ra, "/api/station/hello", report()).await;
    assert!(h["config"]["audio"]["playback"].is_string(), "{h}");
    // a short one keeps what the full one said
    p.from(
        &ta,
        &ra,
        "/api/station/hello",
        json!({ "version": "0.9.1", "radio": { "present": false } }),
    )
    .await;
    p.page("GET", "/api/station/agents", None).await;
    let list = get(&p.rs, "/api/station/agents").await;
    let id = list["agents"][1]["id"].as_i64().unwrap();
    let path: &str = &format!("/api/station/agents/{id}");
    for body in [
        json!({ "name": "   " }),
        json!({ "name": null }),
        json!({ "name": format!("  {}  ", "n".repeat(70)) }),
        json!({ "config": null }),
        json!({ "config": [] }),
        json!({ "config": "x" }),
        json!({ "config": { "radio": null } }),
        json!({ "config": { "radio": [] } }),
        json!({ "config": { "radio": { "model": 3070.5, "port": "COM6" } } }),
        json!({ "config": { "radio": { "model": "3070", "port": "COM6" } } }),
        json!({ "config": { "radio": { "model": 3070 } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "a\nb" } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "baud": 300 } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "baud": "9600" } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "civ": "0x8" } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "civ": 88 } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "rigctldPort": 80 } } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "extra": "a;b" } } }),
        json!({ "config": { "civ": 1 } }),
        json!({ "config": { "civ": { "port": "  " } } }),
        json!({ "config": { "civ": { "port": "COM9", "baud": 57600 } } }),
        json!({ "config": { "civ": { "port": "COM9" } } }),
        json!({ "config": { "civ": { "port": "COM9", "radios": [null] } } }),
        json!({ "config": { "civ": { "port": "COM9", "radios": [{ "model": "IC-706" }] } } }),
        json!({ "config": { "civ": { "port": "COM9", "radios": [{ "model": "IC-735", "address": "4", "tcp": 4533 }] } } }),
        json!({ "config": { "civ": { "port": "COM9", "radios": [{ "model": "IC-735", "tcp": 4532 }] } } }),
        json!({ "config": { "radio": { "model": 1, "port": "", "rigctldPort": 4600 }, "civ": { "port": "COM9", "radios": [{ "model": "IC-735", "tcp": 4600 }] } } }),
        json!({ "config": { "civ": { "port": "COM9", "radios": [{ "model": "IC-735", "tcp": 4533 }, { "model": "IC-735", "tcp": 4534 }] } } }),
        json!({ "config": { "civ": { "port": "COM9", "radios": [{ "model": "IC-275", "address": "0x1A", "tcp": 4533 }, { "model": "IC-375", "address": "1a", "tcp": 4534 }] } } }),
        json!({ "config": { "audio": { "playback": 5 } } }),
        json!({ "config": { "audio": { "capture": "x".repeat(121) } } }),
        json!({ "config": { "wsjtx": { "path": "a\"b" } } }),
        json!({ "config": { "udp": "no port" } }),
        json!({ "config": { "udp": 12 } }),
        json!({ "config": { "radio": { "model": 3070, "port": "COM6", "baud": 19200, "civ": "88", "extra": "" }, "audio": {}, "udp": "10.0.0.5:2237", "autoUpdate": false, "later": [1.5, 1e21] } }),
        json!({ "name": "Attic", "config": { "autoUpdate": true } }),
    ] {
        p.page("PUT", path, Some(body)).await;
    }
    p.page(
        "PUT",
        "/api/station/agents/999",
        Some(json!({ "name": "x" })),
    )
    .await;
    p.from(&ta, &ra, "/api/station/hello", report()).await;
    p.page("GET", "/api/station/agents", None).await;
    p.page("DELETE", "/api/station/agents/999", None).await;
    p.page("DELETE", path, None).await;
    p.from(&ta, &ra, "/api/station/beat", json!({})).await;
    p.page("GET", "/api/station/agents", None).await;
    let q =
        "SELECT json_group_array(json_array(kind, ok, summary)) FROM events WHERE kind = 'station'";
    assert_eq!(p.rs.text(q), p.ts.text(q));
}

/// What only the station app sends: open while no computer is paired, then only with the token.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_helper_routes_need_the_token_once_a_computer_is_paired() {
    if skip() {
        return;
    }
    let p = Both::start(&[]).await;
    let asks = [
        ("/api/wsjtx/audio", json!({ "volume": 7 })),
        ("/api/noise/audio", json!({})),
        ("/api/vna/agent/result", json!({ "id": 1 })),
    ];
    for (path, body) in &asks {
        let r = call(&p.rs, None, "POST", path, Some(body.clone())).await;
        assert_ne!(r.0, 401, "{path}: {}", r.1);
    }
    let (ta, ra) = (App::pair(&p.ts).await, App::pair(&p.rs).await);
    for (path, body) in &asks {
        assert_eq!(
            call(&p.ts, None, "POST", path, Some(body.clone())).await.0,
            401
        );
        assert_eq!(
            call(&p.rs, None, "POST", path, Some(body.clone())).await.0,
            401
        );
        let wrong = "x".repeat(43);
        assert_eq!(
            call(&p.rs, Some(&wrong), "POST", path, Some(body.clone()))
                .await
                .0,
            401
        );
        let r = call(&p.rs, Some(&ra.token), "POST", path, Some(body.clone())).await;
        assert_ne!(r.0, 401, "{path}: {}", r.1);
        let t = call(&p.ts, Some(&ta.token), "POST", path, Some(body.clone())).await;
        assert_ne!(t.0, 401, "{path}: {}", t.1);
    }
    assert_eq!(
        call(&p.rs, None, "POST", "/api/vna/agent", Some(json!({})))
            .await
            .0,
        401
    );
}

/// The tokens are stored alike: an app paired with either server is paired with the other on the same log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paired_app_stays_paired_either_way() {
    if skip() {
        return;
    }
    let p = Both::start(&[]).await;
    let (ta, ra) = (App::pair(&p.ts).await, App::pair(&p.rs).await);
    for (from, to, token) in [(&p.ts.side, &p.rs.side, &ta), (&p.rs.side, &p.ts.side, &ra)] {
        let c = rusqlite::Connection::open(&from.db).unwrap();
        let hash: String = c
            .query_row(
                "SELECT token_hash FROM station_agents ORDER BY id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!hash.contains(&token.token));
        let (c1, _) = call(to, Some(&token.token), "POST", "/api/station/beat", None).await;
        assert_eq!(c1, 401);
        to.sql(&format!("INSERT INTO station_agents (name, token_hash, created_at) VALUES ('moved', '{hash}', '2025-01-01T00:00:00.000Z')"));
        let (c2, v) = call(to, Some(&token.token), "POST", "/api/station/beat", None).await;
        assert_eq!((c2, v), (200, json!({ "ok": true })));
        let (c3, v) = call(
            to,
            Some(&token.token),
            "POST",
            "/api/station/hello",
            Some(json!({})),
        )
        .await;
        assert_eq!(c3, 200, "{v}");
    }
}

/// Whether it is a moment to update: not with Enable Tx on, and not soon after a picture or a transmission.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whether_the_station_is_idle() {
    if skip() {
        return;
    }
    let p = Both::start(&[]).await;
    let (ta, ra) = (App::pair(&p.ts).await, App::pair(&p.rs).await);
    let idle_of = |v: &Value| v["idle"].clone();
    let h = p.from(&ta, &ra, "/api/station/hello", json!({})).await;
    assert_eq!(idle_of(&h)["idle"], true, "{h}");
    let ago = |min: i64| {
        format!(
            "(CAST(strftime('%s','now') AS INTEGER) - {}) * 1000",
            min * 60
        )
    };
    for (name, sql) in [
        ("long ago", format!("INSERT INTO perf_tx (start, end, band, freq, mode) VALUES ({0}, {0}, '20M', 14074000, 'FT8')", ago(90))),
        ("an old picture", "INSERT INTO sstv_images (at, dir, mode, width, height, lines, png) VALUES (strftime('%Y-%m-%dT%H:%M:%fZ','now','-50 minutes'), 'tx', 'R36', 1, 1, 1, x'00')".to_string()),
        ("a picture just now", "INSERT INTO sstv_images (at, dir, mode, width, height, lines, png) VALUES (strftime('%Y-%m-%dT%H:%M:%fZ','now','-10 minutes'), 'tx', 'R36', 1, 1, 1, x'00')".to_string()),
    ] {
        for s in [&p.ts.side, &p.rs.side] {
            s.sql(&sql);
        }
        let h = p.from(&ta, &ra, "/api/station/hello", json!({})).await;
        println!("{name}: {}", idle_of(&h));
    }
    let mut on = idle();
    on.tx_enabled = true;
    p.ts.connect(&on).await;
    p.rs.connect(&on).await;
    let h = p.from(&ta, &ra, "/api/station/hello", json!({})).await;
    assert_eq!(idle_of(&h)["reason"], "WSJT-X has Enable Tx on", "{h}");
}
