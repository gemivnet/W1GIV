//! The radio's receive audio as a second noise meter (`src/features/noiseaudio.ts`): the station app posts 50 ms
//! levels; they are kept in memory for 15 minutes.

use super::rig_lease::lk;
use serde_json::{Map, Value, json};
use std::sync::Mutex;
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;
use w1giv_core::rigs::js_number;

const KEEP_MS: f64 = 15.0 * 60_000.0;
const BLOCK_MS: f64 = 50.0;
const LIVE_MS: f64 = 10_000.0;
const STOPPED_MS: f64 = 30_000.0;
/// A block dated further ahead than this would never age out; 15 minutes of blocks is 18,000.
const AHEAD_MS: f64 = 5_000.0;
const MAX_BLOCKS: usize = 20_000;

#[derive(Clone, Copy)]
struct Block {
    t: f64,
    med: f64,
    peak: f64,
    tx: bool,
}

#[derive(Default)]
struct Store {
    blocks: Vec<Block>,
    offsets: Vec<(f64, f64)>,
    last_post: Option<f64>,
    /// When the app began sending again after a pause, and when a batch last held audio.
    posting_since: f64,
    last_blocks: f64,
    device: String,
    error: Option<String>,
}

#[derive(Default)]
pub struct Audio(Mutex<Store>);

fn median(mut xs: Vec<f64>) -> Option<f64> {
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    (!xs.is_empty()).then(|| xs[(xs.len() - 1) / 2])
}

fn r1(v: f64) -> f64 {
    jsutil::round(v * 10.0) / 10.0
}

impl Audio {
    /// A batch from the station app. Returns how many blocks were taken.
    pub fn ingest(&self, body: &Map<String, Value>, tx: bool, now: i64) -> usize {
        let now = now as f64;
        let mut s = lk(&self.0);
        if s.last_post.is_none_or(|t| now - t >= LIVE_MS) {
            s.posting_since = now;
        }
        s.last_post = Some(now);
        if let Some(d) = body.get("device").and_then(Value::as_str) {
            s.device = jsutil::slice16(d, 0, 80);
        }
        s.error = body
            .get("error")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
            .map(|e| jsutil::slice16(e, 0, 200));
        let sent = body.get("sent").map_or(f64::NAN, js_number);
        if sent.is_finite() {
            s.offsets.push((now, now - sent));
            s.offsets.retain(|o| now - o.0 <= 60_000.0);
        }
        let off = s
            .offsets
            .iter()
            .map(|o| o.1)
            .fold(None, |m: Option<f64>, o| Some(m.map_or(o, |m| m.min(o))))
            .unwrap_or(0.0);
        let mut n = 0;
        for b in body
            .get("blocks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(400)
        {
            let Some(b) = b.as_array().filter(|b| b.len() >= 4) else {
                continue;
            };
            let v: Vec<f64> = b.iter().take(4).map(js_number).collect();
            if !v.iter().all(|x| x.is_finite()) {
                continue;
            }
            // judged on the server's clock, so a station computer set wrong loses nothing
            let t = v[0] + off;
            if t > now + AHEAD_MS || t < now - KEEP_MS {
                continue;
            }
            s.blocks.push(Block {
                t,
                med: v[1],
                peak: v[3],
                tx,
            });
            n += 1;
        }
        if n > 0 {
            s.last_blocks = now;
            s.blocks.sort_by(|a, b| a.t.total_cmp(&b.t));
            let cut = now - KEEP_MS;
            s.blocks.retain(|b| b.t >= cut);
            let over = s.blocks.len().saturating_sub(MAX_BLOCKS);
            s.blocks.drain(..over);
        }
        n
    }

    /// Seconds the app has kept sending with no audio in its batches and no error: the radio's sound card has
    /// stopped. None when audio comes, the app is not sending, it says why, or under 30 s.
    pub fn stopped_s(&self, now: i64) -> Option<f64> {
        let now = now as f64;
        let s = lk(&self.0);
        if s.last_post.is_none_or(|t| now - t >= LIVE_MS) || s.error.is_some() {
            return None;
        }
        let since = s.last_blocks.max(s.posting_since);
        (now - since >= STOPPED_MS).then(|| jsutil::round((now - since) / 1000.0))
    }

    /// The newest block's end: windows ending before it are complete.
    pub fn up_to(&self) -> f64 {
        lk(&self.0)
            .blocks
            .last()
            .map_or(f64::NEG_INFINITY, |b| b.t + BLOCK_MS)
    }

    /// The median of the spectrum medians over a window of the server's clock.
    pub fn over(&self, from: f64, to: f64) -> Option<f64> {
        let xs: Vec<f64> = lk(&self.0)
            .blocks
            .iter()
            .filter(|b| b.t >= from && b.t + BLOCK_MS <= to && !b.tx)
            .map(|b| b.med)
            .collect();
        median(xs).map(r1)
    }

    /// For the page: is the app sending, and the last `minutes` as one value a second.
    pub fn live(&self, minutes: f64, now: i64) -> Value {
        let now = now as f64;
        let s = lk(&self.0);
        let since = now - minutes * 60_000.0;
        let mut by: Vec<(i64, Vec<Block>)> = vec![];
        for b in s.blocks.iter().filter(|b| b.t >= since) {
            let k = (b.t / 1000.0).floor() as i64;
            match by.last_mut() {
                Some(l) if l.0 == k => l.1.push(*b),
                _ => by.push((k, vec![*b])),
            }
        }
        let series: Vec<(f64, f64, bool, bool)> = by
            .into_iter()
            .map(|(k, bs)| {
                let db = r1(median(bs.iter().map(|b| b.med).collect()).unwrap_or(0.0));
                (
                    k as f64 * 1000.0,
                    db,
                    bs.iter().any(|b| b.tx),
                    bs.iter().any(|b| b.peak > -0.5),
                )
            })
            .collect();
        let recent: Vec<f64> = series
            .iter()
            .filter(|p| !p.2 && p.0 >= now - 5000.0)
            .map(|p| p.1)
            .collect();
        let helper = match s.last_post {
            Some(t) if now - t < LIVE_MS => {
                if s.error.is_some() {
                    "error"
                } else {
                    "live"
                }
            }
            Some(t) if t > 0.0 => "silent",
            _ => "never",
        };
        json!({
            "helper": helper,
            "device": (!s.device.is_empty()).then_some(&s.device),
            "error": s.error,
            "lastAt": s.last_post.map(|t| iso_from_ms(t as i64)),
            "now": median(recent),
            "series": series.iter().map(|p| json!({ "t": p.0, "db": p.1, "tx": p.2, "clipped": p.3 })).collect::<Vec<_>>(),
        })
    }
}
