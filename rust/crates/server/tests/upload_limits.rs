//! Limits on what may be uploaded to this server: each refused what an honest sender never sends, and still takes what
//! one does. Only 127.0.0.1.
//!
//! Needs `tsx` (to make the log); `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

#[path = "support/sstv_app.rs"]
mod app;
#[path = "support/sstv_rig.rs"]
mod rig;
#[path = "support/hub_sides.rs"]
mod sides;

use app::*;
use rig::T;
use serde_json::{Value, json};
use sides::*;
use std::time::{SystemTime, UNIX_EPOCH};
use w1giv_core::sstv::encode::{EncodeOpts, Rgb, encode};
use w1giv_core::sstv::modes::mode_by_id;

fn count(s: &Side, table: &str) -> i64 {
    rusqlite::Connection::open(&s.db)
        .unwrap()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn sweep(n: usize) -> Value {
    let points: Vec<Value> = (0..n)
        .map(|i| json!({ "hz": 1_800_000 + i * 100, "db": -20 }))
        .collect();
    json!({ "started": "2025-06-01T00:00:00Z", "finished": "2025-06-01T00:09:00Z", "points": points })
}

safety!(a_noise_import_is_limited_and_all_or_nothing, {
    let t = T::new().await;
    let (c, v) = post(&t.rs, "/api/noise/import", sweep(10_001)).await;
    assert_eq!((c, v), (422, json!({ "error": "points: at most 10000" })));
    t.rs.sql("CREATE TRIGGER stop BEFORE INSERT ON noise_points WHEN NEW.hz = 1802000 BEGIN SELECT RAISE(ABORT, 'full'); END");
    let (c, v) = post(&t.rs, "/api/noise/import", sweep(50)).await;
    assert_ne!(c, 200, "{v}");
    assert_eq!(
        (count(&t.rs, "noise_scans"), count(&t.rs, "noise_points")),
        (0, 0)
    );
    t.rs.sql("DROP TRIGGER stop");
    let (c, v) = post(&t.rs, "/api/noise/import", sweep(10_000)).await;
    assert_eq!((c, v["points"].as_i64()), (200, Some(10_000)), "{v}");
});

safety!(noise_levels_outside_the_kept_quarter_hour_are_dropped, {
    let t = T::new().await;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let blocks: Vec<Value> = [-1000, 60_000, -16 * 60_000]
        .iter()
        .map(|d| json!([now + d, -60, -30, -20]))
        .collect();
    let body = json!({ "sent": now, "blocks": blocks });
    // only the paired computer may send them
    assert_eq!(post(&t.rs, "/api/noise/audio", body.clone()).await.0, 401);
    let token = Some(t.app.token.as_str());
    let (c, v) = call(&t.rs, token, "POST", "/api/noise/audio", Some(body)).await;
    assert_eq!((c, v["took"].as_i64()), (200, Some(1)), "{v}");
});

safety!(receive_audio_is_limited_to_near_real_time, {
    let t = T::new().await;
    let took = async |seconds: usize| {
        let (c, v) = t.app.audio(&t.rs, &vec![0; seconds * 12_000]).await;
        assert_eq!(c, 200, "{v}");
        v["took"].as_u64().unwrap() as usize / 12_000
    };
    assert_eq!(took(16).await, 0, "one post");
    for _ in 0..9 {
        assert_eq!(took(10).await, 10);
    }
    assert_eq!(took(10).await, 0, "100 s within a minute");
});

safety!(no_picture_is_saved_on_a_nearly_full_disk, {
    let t = T::with(&[("W1GIV_SSTV_MIN_FREE_BYTES", "18446744073709551615")], "").await;
    let m = mode_by_id("R36").unwrap();
    let img = Rgb {
        width: m.width,
        height: m.height,
        data: vec![128; m.width * m.height * 3],
    };
    let o = EncodeOpts {
        lead_ms: 300.0,
        ..EncodeOpts::default()
    };
    let mut pcm = encode(m, &img, "K1ABC", &o);
    pcm.extend(vec![0i16; 12_000 * 4]);
    for part in pcm.chunks(120_000) {
        let (c, v) = t.app.audio(&t.rs, part).await;
        assert_eq!((c, v["took"].as_u64()), (200, Some(part.len() as u64)));
    }
    assert_eq!(count(&t.rs, "sstv_images"), 0);
    let v = t.state().await;
    assert!(
        v["notice"].as_str().unwrap().contains("not being saved"),
        "{v}"
    );
});

safety!(an_analyzer_import_is_limited, {
    let t = T::new().await;
    let f: Vec<u32> = (0..6000).map(|i| 1_800_000 + i * 100).collect();
    let s = json!({ "name": "a", "f": f });
    let (c, v) = post(
        &t.rs,
        "/api/vna/import?antenna=1",
        json!({ "sweeps": [s.clone(), s] }),
    )
    .await;
    assert_eq!(
        (c, v),
        (
            422,
            json!({ "error": "at most 10000 points in one import" })
        )
    );
});
