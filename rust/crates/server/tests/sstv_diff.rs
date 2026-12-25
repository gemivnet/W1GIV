//! The SSTV codec against the TypeScript one on the same input: the encoder sample for sample, the decoder event for
//! event (mode, start, shift, lines, syncs, line period, picture, FSK ID), over every mode with noise, a mistuned
//! sender, a sound card's clock error, cut and joined signals and audio that is no picture at all. And decoding costs a
//! small part of the time the audio takes.
//!
//! Needs `tsx`; `W1GIV_SKIP_CONTRACT=1` skips the comparison on purpose.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use w1giv_core::sstv::RATE;
use w1giv_core::sstv::decode::{Decoder, Event, Picture};
use w1giv_core::sstv::encode::{EncodeOpts, Rgb, encode};
use w1giv_core::sstv::modes::{Mode, mode_by_id, modes};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

fn skip() -> bool {
    let off = std::env::var("W1GIV_SKIP_CONTRACT").as_deref() == Ok("1");
    if off {
        eprintln!("W1GIV_SKIP_CONTRACT=1: the SSTV comparison did NOT run");
    }
    off
}

struct Rnd(u64);
impl Rnd {
    fn next(&mut self) -> f64 {
        self.0 = (self.0 * 16807) % 2_147_483_647;
        self.0 as f64 / 2_147_483_647.0
    }
    fn gauss(&mut self) -> f64 {
        let (a, b) = (self.next(), self.next());
        (-2.0 * (a + 1e-12).ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
    }
}

fn picture(w: usize, h: usize, seed: u64) -> Rgb {
    let mut r = Rnd(seed);
    let mut d = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            d[i] = ((x * 255) / w.max(2)) as u8;
            d[i + 1] = ((y * 255) / h.max(2)) as u8;
            d[i + 2] = if (x / 16 + y / 16) % 2 == 0 {
                (r.next() * 255.0) as u8
            } else {
                200
            };
        }
    }
    Rgb {
        width: w,
        height: h,
        data: d,
    }
}

/// White noise of `level` (RMS, of full scale 32767) added, the clock off by `skew`.
fn received(pcm: &[i16], level: f64, skew: f64, seed: u64) -> Vec<i16> {
    let mut r = Rnd(seed);
    let n = (pcm.len() as f64 / skew).floor() as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 * skew;
            let a = t.floor() as usize;
            let fr = t - t.floor();
            let at = |k: usize| f64::from(*pcm.get(k).unwrap_or(&0));
            let v = at(a) * (1.0 - fr) + at(a + 1) * fr + r.gauss() * level;
            v.round().clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}

fn hex(d: &[u8]) -> String {
    Sha256::digest(d)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn pcm_bytes(p: &[i16]) -> Vec<u8> {
    p.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn pic(p: &Picture) -> Value {
    json!({ "mode": p.mode.id, "start": p.start, "shift": p.shift, "lines": p.lines, "found": p.syncs_found, "looked": p.syncs_looked, "periodSamples": p.period_samples, "partial": p.partial, "call": p.call, "rgb": hex(&p.rgb) })
}

fn decode(pcm: &[i16], chunks: &[usize], reset: usize) -> Value {
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    let e = events.clone();
    let mut d = Decoder::with_events(move |ev| {
        e.lock().unwrap().push(match ev {
            Event::Start(p) => json!(["start", p.mode.id, p.start, p.shift]),
            Event::Progress(p) => json!(["progress", p.lines, hex(&p.rgb)]),
            Event::Done(p) => json!(["done", pic(p)]),
            Event::Id(_, c) => json!(["id", c]),
        });
    });
    let (mut at, mut k, mut was) = (0usize, 0usize, false);
    while at < pcm.len() {
        let n = chunks[k % chunks.len()];
        d.push(&pcm[at..(at + n).min(pcm.len())]);
        at += n;
        k += 1;
        if reset > 0 && !was && at >= reset {
            d.reset();
            was = true;
        }
    }
    let events = events.lock().unwrap().clone();
    json!({ "events": events })
}

/// Numbers as JavaScript reads them: 1900.0 and 1900 are one.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

struct Case {
    name: String,
    pcm: Vec<i16>,
    chunks: Vec<usize>,
    reset: usize,
}

fn tx(m: &'static Mode, seed: u64, call: &str, shift: f64) -> Vec<i16> {
    let o = EncodeOpts {
        lead_ms: 300.0,
        shift_hz: shift,
        ..EncodeOpts::default()
    };
    encode(m, &picture(m.width, m.height, seed), call, &o)
}

fn silence(s: f64) -> Vec<i16> {
    vec![0; (s * RATE as f64) as usize]
}

fn cases() -> Vec<Case> {
    let mut out = vec![];
    let mut add = |name: String, pcm: Vec<i16>, chunks: &[usize], reset: usize| {
        out.push(Case {
            name,
            pcm,
            chunks: chunks.to_vec(),
            reset,
        });
    };
    // every mode, each with its own trouble
    for (k, m) in modes().iter().enumerate() {
        let call = ["N0CALL", "K1ABC", "", "K1ABC/P"][k % 4];
        let shift = [0.0, 60.0, -80.0, 25.0, -3.5][k % 5];
        let skew = [1.0, 1.0005, 0.9994, 1.002, 1.0][(k + 1) % 5];
        let level: f64 = [0.0, 600.0, 3000.0, 6000.0][(k + 2) % 4];
        let mut a = silence(0.5);
        a.extend(tx(m, k as u64 + 3, call, shift));
        a.extend(silence(4.0));
        add(
            format!("{} shift {shift} skew {skew} noise {level}", m.id),
            received(&a, level.max(1.0), skew, 11 + k as u64),
            &[1200, 7, 4096],
            0,
        );
    }
    let short = ["R36", "M2", "S2", "PD50"];
    for (k, id) in short.iter().enumerate() {
        let m = mode_by_id(id).unwrap();
        let t = tx(m, 40 + k as u64, "N0CALL", 0.0);
        let tail = silence(10.0);
        let mut cut = t[..t.len() * 3 / 5].to_vec();
        cut.extend(&tail);
        add(
            format!("{id} cut at three fifths"),
            received(&cut, 300.0, 1.0, 5),
            &[12_000],
            0,
        );
        let mut short_cut = t[..t.len() / 8].to_vec();
        short_cut.extend(&tail);
        add(
            format!("{id} cut at an eighth"),
            received(&short_cut, 300.0, 1.0, 6),
            &[960],
            0,
        );
        let mut late = t[t.len() / 3..].to_vec();
        late.extend(&tail);
        add(
            format!("{id} joined in the middle"),
            received(&late, 300.0, 1.0, 7),
            &[960],
            0,
        );
        let mut hole = t.clone();
        let (a, b) = (hole.len() / 3, hole.len() / 2);
        hole.drain(a..b);
        hole.extend(&tail);
        add(
            format!("{id} a stretch missing"),
            received(&hole, 300.0, 1.0, 8),
            &[960],
            0,
        );
        let mut quiet = t.clone();
        for s in &mut quiet[t.len() / 3..t.len() / 2] {
            *s = 0;
        }
        quiet.extend(&tail);
        add(
            format!("{id} a fade"),
            received(&quiet, 200.0, 1.0, 9),
            &[960],
            0,
        );
        let mut twice = t.clone();
        twice.extend(tx(mode_by_id("R36").unwrap(), 2, "K1ABC", 40.0));
        twice.extend(&tail);
        add(
            format!("{id} then R36 at once"),
            received(&twice, 500.0, 1.0, 10),
            &[5000],
            0,
        );
        let mut over = t[..t.len() / 2].to_vec();
        over.extend(tx(m, 3, "K1ABC", 0.0));
        over.extend(&tail);
        add(
            format!("{id} another starts over it"),
            received(&over, 500.0, 1.0, 11),
            &[5000],
            0,
        );
        let mut r = t.clone();
        r.extend(&tail);
        add(
            format!("{id} forgotten halfway"),
            received(&r, 500.0, 1.0, 12),
            &[4000],
            t.len() / 2,
        );
        add(
            format!("{id} noisy"),
            received(&r, 9000.0, 1.0, 13),
            &[4000],
            0,
        );
        add(
            format!("{id} very noisy"),
            received(&r, 20_000.0, 1.0, 14),
            &[4000],
            0,
        );
    }
    // no picture at all
    add("silence".into(), silence(30.0), &[12_000], 0);
    add(
        "noise".into(),
        received(&silence(60.0), 8000.0, 1.0, 21),
        &[12_000, 3],
        0,
    );
    let tone = |hz: f64, s: f64| -> Vec<i16> {
        (0..(s * RATE as f64) as usize)
            .map(|i| {
                (20_000.0 * (2.0 * std::f64::consts::PI * hz * i as f64 / RATE as f64).sin()) as i16
            })
            .collect()
    };
    for hz in [1100.0, 1200.0, 1900.0, 2300.0] {
        add(format!("a tone at {hz}"), tone(hz, 12.0), &[12_000], 0);
    }
    // random bursts of the tones a header is made of
    let mut r = Rnd(99);
    let mut bursts = vec![];
    for _ in 0..700 {
        let hz =
            [1100.0, 1200.0, 1300.0, 1500.0, 1900.0, 2100.0, 2300.0][(r.next() * 7.0) as usize % 7];
        let s = [0.01, 0.022, 0.03, 0.1, 0.3][(r.next() * 5.0) as usize % 5];
        bursts.extend(tone(hz, s));
    }
    add("header tones at random".into(), bursts, &[777], 0);
    // a VIS code for a picture and nothing after it
    let head = tx(mode_by_id("S1").unwrap(), 1, "", 0.0)[..RATE * 2].to_vec();
    let mut h = head.clone();
    h.extend(received(&silence(20.0), 3000.0, 1.0, 22));
    add("a header and then noise".into(), h, &[6000], 0);
    out
}

#[test]
fn the_codec_is_the_typescript_one() {
    if skip() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut jobs = vec![];
    let mut mine = vec![];
    let mut names = vec![];
    // the encoder: every mode, sizes that need fitting, calls, lead and mistuning
    for (k, m) in modes().iter().enumerate() {
        let (w, h) = [(m.width, m.height), (320, 256), (16, 16), (800, 616)][k % 4];
        let img = picture(w, h, 7 + k as u64);
        let call = ["N0CALL", "k1abc/qrp", "", "!!", "ABCDEFGHIJKLMNOP"][k % 5];
        let lead = [300.0, 0.0, 12.5][k % 3];
        let shift = [0.0, -55.5, 120.0][(k / 2) % 3];
        let rgb = format!("enc{k}.rgb");
        std::fs::write(d.join(&rgb), &img.data).unwrap();
        jobs.push(json!({ "kind": "encode", "rgb": rgb, "width": w, "height": h, "mode": m.id, "call": call, "leadMs": lead, "shiftHz": shift }));
        let o = EncodeOpts {
            lead_ms: lead,
            shift_hz: shift,
            ..EncodeOpts::default()
        };
        let pcm = encode(m, &img, call, &o);
        mine.push(json!({ "samples": pcm.len(), "sha": hex(&pcm_bytes(&pcm)) }));
        names.push(format!("encode {}", m.id));
    }
    for (k, c) in cases().into_iter().enumerate() {
        let file = format!("dec{k}.pcm");
        std::fs::write(d.join(&file), pcm_bytes(&c.pcm)).unwrap();
        jobs.push(json!({ "kind": "decode", "pcm": file, "chunks": c.chunks, "reset": c.reset }));
        mine.push(decode(&c.pcm, &c.chunks, c.reset));
        names.push(c.name);
    }
    std::fs::write(d.join("jobs.json"), serde_json::to_vec(&jobs).unwrap()).unwrap();
    let r = root();
    let status = Command::new(r.join("node_modules/.bin/tsx"))
        .arg(r.join("rust/crates/server/tests/support/sstv-diff.ts"))
        .arg(d)
        .current_dir(&r)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", d)
        .status()
        .expect("start tsx");
    assert!(status.success());
    let theirs: Vec<Value> =
        serde_json::from_slice(&std::fs::read(d.join("answers.json")).unwrap()).unwrap();
    assert_eq!(theirs.len(), mine.len());
    let (mut pictures, mut partial, mut calls) = (0, 0, 0);
    for ((name, a), b) in names.iter().zip(&mine).zip(&theirs) {
        for e in a["events"].as_array().into_iter().flatten() {
            match e[0].as_str() {
                Some("done") => {
                    pictures += 1;
                    partial += usize::from(e[1]["partial"] == true);
                }
                Some("id") => calls += 1,
                _ => {}
            }
        }
        if !same(a, b) {
            let brief = |v: &Value| {
                v["events"].as_array().map_or_else(
                    || v.to_string(),
                    |e| {
                        e.iter()
                            .filter(|e| e[0] != "progress")
                            .map(Value::to_string)
                            .collect::<Vec<_>>()
                            .join("\n  ")
                    },
                )
            };
            panic!(
                "{name} differs.\nRust:\n  {}\nTypeScript:\n  {}",
                brief(a),
                brief(b)
            );
        }
    }
    // the cases did reach what they are for
    println!(
        "{} cases, {pictures} pictures ({partial} partial), {calls} FSK IDs",
        names.len()
    );
    assert!(
        pictures > 40 && partial > 5 && calls > 15,
        "{pictures} {partial} {calls}"
    );
}

/// Processor time of this thread: not the clock, so other work on the machine does not count.
fn cpu() -> f64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the pointer is to a timespec of this frame
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 * 1e-9
}

/// The worst there is: noise (a header is looked for all the time) and the longest pictures (drawn twice), fed as the
/// station app feeds it. An unoptimized build passes too, with room to spare.
#[test]
fn decoding_costs_far_less_than_real_time() {
    let mut audio = received(&silence(120.0), 8000.0, 1.0, 31);
    for id in ["PD290", "PD120", "SDX"] {
        audio.extend(tx(mode_by_id(id).unwrap(), 5, "N0CALL", 0.0));
    }
    let done = Arc::new(Mutex::new(0));
    let n = done.clone();
    let mut d = Decoder::with_events(move |e| {
        if matches!(e, Event::Done(_)) {
            *n.lock().unwrap() += 1;
        }
    });
    let from = cpu();
    for c in audio.chunks(RATE) {
        d.push(c);
    }
    let took = cpu() - from;
    let seconds = audio.len() as f64 / RATE as f64;
    println!("{seconds:.0} s of audio in {took:.2} s of processor time");
    assert_eq!(*done.lock().unwrap(), 3);
    assert!(took < seconds / 4.0, "{took} s for {seconds} s of audio");
}
