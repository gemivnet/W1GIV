//! SSTV against the TypeScript one, live: the same requests of the page and of the station app go to both servers over
//! real sockets, with a fake rigctld as the radio; answers, the file the app plays, the rows written and what the radio
//! was told must be the same. Only 127.0.0.1.
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/hub_sides.rs"]
mod sides;

use app::*;
use serde_json::{Value, json};
use sides::*;
use w1giv_core::sstv::encode::{EncodeOpts, Rgb, encode};
use w1giv_core::sstv::modes::mode_by_id;

struct Pair {
    ts: Theirs,
    rs: Ours,
    ta: App,
    ra: App,
}

impl Pair {
    async fn start() -> Pair {
        let ts = theirs(&[], "").await;
        let rs = ours(&[], "").await;
        ts.connect(&idle()).await;
        rs.connect(&idle()).await;
        let (ta, ra) = (App::pair(&ts).await, App::pair(&rs).await);
        Pair { ts, rs, ta, ra }
    }

    /// The same page request to both, the same answer from both.
    async fn page(&self, name: &str, method: &str, path: &str, body: Option<Value>) -> Value {
        let (t, r) = tokio::join!(
            call(&self.ts, None, method, path, body.clone()),
            call(&self.rs, None, method, path, body.clone())
        );
        assert_eq!(
            (r.0, steady(&r.1)),
            (t.0, steady(&t.1)),
            "{name}: {method} {path} (Rust, then TypeScript)"
        );
        r.1
    }

    async fn says(&self, name: &str, playing: Option<(i64, &str)>) -> Value {
        let (t, r) = tokio::join!(
            self.ta.says(&self.ts, playing),
            self.ra.says(&self.rs, playing)
        );
        assert_eq!(r, t, "{name}: the poll (Rust, then TypeScript)");
        r
    }

    async fn settled(&self, name: &str) {
        let (t, r) = tokio::join!(free(&self.ts), free(&self.rs));
        assert_eq!(steady(&r), steady(&t), "{name}: the page's status");
        self.rows(name);
    }

    fn rows(&self, name: &str) {
        for q in [
            "SELECT json_group_array(json_array(id, dir, mode, freq, call, peer, width, height, lines, partial, shift, kind, state, qso_id)) FROM sstv_images",
            "SELECT json_group_array(json_array(kind, ok, summary)) FROM events WHERE kind IN ('sstv', 'station')",
            "SELECT v FROM state WHERE k = 'sstv.on'",
        ] {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let (t, r) = (self.ts.text(q), self.rs.text(q));
                let norm = |s: &str| {
                    serde_json::from_str(s).map_or_else(|_| json!(s), |v: Value| steady(&v))
                };
                if norm(&t) == norm(&r) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < end,
                    "{name}: {q}\nRust {r}\nTypeScript {t}"
                );
                std::thread::yield_now();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    /// What the radios were told that changes them, every `T 0` with it.
    fn told(&self, name: &str) {
        let set = |s: &Side| -> Vec<String> {
            s.rig
                .commands()
                .into_iter()
                .filter(|c| c.starts_with(|x: char| x.is_ascii_uppercase()))
                .collect()
        };
        assert_eq!(set(&self.rs), set(&self.ts), "{name}: told to the radio");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_from_switching_on_to_back_to_ft8() {
    if skip() {
        return;
    }
    let p = Pair::start().await;
    p.page("before", "GET", "/api/sstv", None).await;
    p.page(
        "send before on",
        "POST",
        "/api/sstv/send",
        Some(card("R36")),
    )
    .await;
    p.page(
        "no band",
        "POST",
        "/api/sstv/on",
        Some(json!({ "band": "160m" })),
    )
    .await;
    p.page("stop with nothing", "POST", "/api/sstv/stop", None)
        .await;
    p.page("off while off", "POST", "/api/sstv/off", None).await;
    p.page("on", "POST", "/api/sstv/on", Some(json!({}))).await;
    p.settled("on").await;
    // an app that was never heard, then one too old
    p.page("no app", "POST", "/api/sstv/send", Some(card("R36")))
        .await;
    let (t, r) = tokio::join!(
        p.ta.poll(&p.ts, json!({ "listening": true })),
        p.ra.poll(&p.rs, json!({ "listening": true }))
    );
    assert_eq!(r, t);
    p.page("too old", "POST", "/api/sstv/send", Some(card("R36")))
        .await;
    p.says("there", None).await;
    for (name, body) in [
        ("mode", json!({ "mode": "nope" })),
        ("no mode", json!({})),
        ("receive only", json!({ "mode": "PD290" })),
        (
            "size",
            json!({ "mode": "R36", "width": 1000, "height": 16 }),
        ),
        (
            "size not whole",
            json!({ "mode": "R36", "width": 16.5, "height": 16 }),
        ),
        (
            "pixels",
            json!({ "mode": "R36", "width": 16, "height": 16, "rgb": "AAAA" }),
        ),
    ] {
        p.page(name, "POST", "/api/sstv/send", Some(body)).await;
    }

    // one that runs to its end
    let sent = p
        .page("send", "POST", "/api/sstv/send", Some(card("R36")))
        .await;
    let id = sent["id"].as_i64().unwrap_or_else(|| panic!("{sent}"));
    p.page("twice", "POST", "/api/sstv/send", Some(card("R36")))
        .await;
    p.page("iss meanwhile", "POST", "/api/sstv/iss", Some(json!({})))
        .await;
    p.page("queued", "GET", "/api/sstv", None).await;
    p.page(
        "on meanwhile",
        "POST",
        "/api/sstv/on",
        Some(json!({ "band": "40m" })),
    )
    .await;
    let wav = format!("/api/sstv/agent/wav/{id}");
    let (t, r) = tokio::join!(
        raw(&p.ts, Some(&p.ta.token), "GET", &wav, "text/plain", vec![]),
        raw(&p.rs, Some(&p.ra.token), "GET", &wav, "text/plain", vec![])
    );
    assert_eq!((r.0, &r.1, r.2.len()), (t.0, &t.1, t.2.len()), "the file");
    assert!(r.2 == t.2 && r.2.len() > 800_000, "the file's bytes");
    let job = p.says("the job", None).await;
    assert_eq!(job["job"]["id"].as_i64(), Some(id), "{job}");
    p.says("playing", Some((id, "playing"))).await;
    p.page("playing", "GET", "/api/sstv", None).await;
    let (t, r) = tokio::join!(
        raw(&p.ts, Some(&p.ta.token), "GET", &wav, "text/plain", vec![]),
        raw(&p.rs, Some(&p.ra.token), "GET", &wav, "text/plain", vec![])
    );
    assert_eq!((r.0, r.2), (t.0, t.2), "no file once it plays");
    p.says("done", Some((id, "done"))).await;
    p.settled("done").await;
    p.told("done");

    // stopped while queued, while playing, by Halt, and by the app
    for (name, how) in [
        ("stop queued", "queued"),
        ("stop playing", "playing"),
        ("halt", "halt"),
        ("the app stopped", "app"),
        ("the app failed", "error"),
    ] {
        p.says("free", None).await;
        let sent = p
            .page(name, "POST", "/api/sstv/send", Some(card("M2")))
            .await;
        let id = sent["id"].as_i64().unwrap_or_else(|| panic!("{sent}"));
        if how != "queued" {
            p.says(name, None).await;
            p.says(name, Some((id, "playing"))).await;
        }
        match how {
            "halt" => {
                p.page(name, "POST", "/api/wsjtx/halt", Some(json!({})))
                    .await;
            }
            "app" | "error" => {
                let body = json!({ "canPlay": true, "playing": { "id": id, "state": if how == "app" { "stopped" } else { "error" }, "error": "x".repeat(if how == "app" { 0 } else { 300 }) } });
                let (t, r) = tokio::join!(
                    p.ta.poll(&p.ts, body.clone()),
                    p.ra.poll(&p.rs, body.clone())
                );
                assert_eq!(r, t, "{name}");
            }
            _ => {
                p.page(name, "POST", "/api/sstv/stop", None).await;
            }
        }
        if how == "playing" || how == "halt" {
            // the app hears of it, ends its side and says so
            let told = p.says(name, Some((id, "playing"))).await;
            assert_eq!(told["cancel"].as_i64(), Some(id), "{name}: {told}");
            p.says(name, Some((id, "stopped"))).await;
        }
        p.settled(name).await;
        p.told(name);
    }

    p.says("free", None).await;
    p.page("send again", "POST", "/api/sstv/send", Some(card("R36")))
        .await;
    p.page("back to ft8 with one out", "POST", "/api/sstv/off", None)
        .await;
    p.settled("off").await;
    p.told("off");
    p.page("after", "GET", "/api/sstv", None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_heard_and_kept() {
    if skip() {
        return;
    }
    let p = Pair::start().await;
    p.says("there", None).await;
    p.page("nothing coming", "GET", "/api/sstv/live.png", None)
        .await;
    // not listening: nothing is taken
    let quiet = vec![0i16; 1200];
    let (t, r) = tokio::join!(p.ta.audio(&p.ts, &quiet), p.ra.audio(&p.rs, &quiet));
    assert_eq!(r, t);
    p.page("on", "POST", "/api/sstv/on", Some(json!({}))).await;
    let m = mode_by_id("R36").unwrap();
    let img = Rgb {
        width: m.width,
        height: m.height,
        data: (0..m.width * m.height * 3)
            .map(|i| (i / 977) as u8)
            .collect(),
    };
    let o = EncodeOpts {
        lead_ms: 300.0,
        ..EncodeOpts::default()
    };
    let mut pcm = encode(m, &img, "K1ABC", &o);
    pcm.extend(vec![0i16; 12_000 * 4]);
    let parts: Vec<&[i16]> = pcm.chunks(48_000).collect();
    for (k, part) in parts.iter().enumerate() {
        let (t, r) = tokio::join!(p.ta.audio(&p.ts, part), p.ra.audio(&p.rs, part));
        assert_eq!(r, t, "audio {k}");
        if k == 3 {
            p.page("half way", "GET", "/api/sstv", None).await;
            let (t, r) = tokio::join!(
                raw(
                    &p.ts,
                    None,
                    "GET",
                    "/api/sstv/live.png",
                    "text/plain",
                    vec![]
                ),
                raw(
                    &p.rs,
                    None,
                    "GET",
                    "/api/sstv/live.png",
                    "text/plain",
                    vec![]
                )
            );
            assert_eq!((r.0, &r.1), (t.0, &t.1), "the live picture");
            assert_eq!(r.0, 200);
        }
    }
    p.rows("heard");
    assert_eq!(
        p.rs.text("SELECT call FROM sstv_images WHERE dir = 'rx'"),
        "K1ABC"
    );
    for path in [
        "/api/sstv/images",
        "/api/sstv/images?dir=rx&limit=1",
        "/api/sstv/images?dir=tx",
        "/api/sstv/images?dir=nope&limit=0&before=1",
        "/api/sstv/images?limit=1000&before=99",
        "/api/sstv/images/99.png",
        "/api/sstv/photos",
        "/api/sstv/photos/9",
    ] {
        p.page(path, "GET", path, None).await;
    }
    for (name, path, body) in [
        (
            "no qso",
            "/api/sstv/images/1/qso",
            json!({ "qsoId": 99999 }),
        ),
        (
            "not a number",
            "/api/sstv/images/1/qso",
            json!({ "qsoId": "x" }),
        ),
        (
            "no picture",
            "/api/sstv/images/99/qso",
            json!({ "qsoId": 1 }),
        ),
    ] {
        p.page(name, "POST", path, Some(body)).await;
    }
    p.page("no photo", "DELETE", "/api/sstv/photos/9", None)
        .await;
    let photo = b"\x89PNG-invented-bytes-long-enough-to-be-kept".to_vec();
    for (kind, path, body) in [
        ("text/plain", "/api/sstv/photos", photo.clone()),
        ("image/png", "/api/sstv/photos", vec![1; 31]),
        (
            "image/png",
            "/api/sstv/photos",
            vec![1; 8 * 1024 * 1024 + 1],
        ),
        (
            "image/PNG; x=1",
            "/api/sstv/photos?name=%20my%2F..%20photo%3F(1).png%C3%A9",
            photo.clone(),
        ),
        ("image/webp", "/api/sstv/photos?name=%3F%3F", photo.clone()),
        ("image/gif", "/api/sstv/photos", photo.clone()),
    ] {
        let (t, r) = tokio::join!(
            raw(&p.ts, None, "POST", path, kind, body.clone()),
            raw(&p.rs, None, "POST", path, kind, body.clone())
        );
        assert_eq!(
            (r.0, String::from_utf8_lossy(&r.2)),
            (t.0, String::from_utf8_lossy(&t.2)),
            "{kind} {path}"
        );
    }
    p.page("photos", "GET", "/api/sstv/photos", None).await;
    let (t, r) = tokio::join!(
        raw(
            &p.ts,
            None,
            "GET",
            "/api/sstv/photos/1",
            "text/plain",
            vec![]
        ),
        raw(
            &p.rs,
            None,
            "GET",
            "/api/sstv/photos/1",
            "text/plain",
            vec![]
        )
    );
    assert_eq!(r, t, "a photo");
    p.page("delete", "DELETE", "/api/sstv/photos/1", None).await;
    p.page("photos after", "GET", "/api/sstv/photos", None)
        .await;
    p.page(
        "iss: not a downlink",
        "POST",
        "/api/sstv/iss",
        Some(json!({ "hz": 1 })),
    )
    .await;
    p.page("iss: not listening", "POST", "/api/sstv/iss/stop", None)
        .await;
    p.page("off", "POST", "/api/sstv/off", None).await;
}
