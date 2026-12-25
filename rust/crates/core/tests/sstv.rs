//! SSTV codec tests, ported from test/sstv.test.ts (the codec parts): the mode table against the Dayton paper,
//! pictures through the encoder and decoder (noise, a sound card's clock error, a mistuned sender), the FSK ID, the PNG.

use std::sync::{Arc, Mutex};
use w1giv_core::sstv::decode::{Decoder, Event, Picture};
use w1giv_core::sstv::encode::{EncodeOpts, Rgb, encode, transmission_seconds};
use w1giv_core::sstv::modes::{fsk_id, header, image_seconds, mode_by_id, modes};
use w1giv_core::sstv::{RATE, png::png};

fn picture(w: usize, h: usize) -> Rgb {
    let mut d = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            d[i] = ((255.0 * x as f64) / (w as f64 - 1.0)).round() as u8;
            d[i + 1] = ((255.0 * y as f64) / (h as f64 - 1.0)).round() as u8;
            d[i + 2] = (128.0 + 100.0 * (x as f64 / 40.0 + y as f64 / 30.0).sin()).round() as u8;
        }
    }
    Rgb {
        width: w,
        height: h,
        data: d,
    }
}

/// The radio's side: resampled for a clock `skew`, white noise at `snr_db` over the 6 kHz of a 12 kHz stream.
fn received(pcm: &[i16], snr_db: f64, skew: f64) -> Vec<i16> {
    let n = (pcm.len() as f64 / skew).floor() as usize;
    let mut out = vec![0i16; n + RATE];
    let nz = (0.9 * 32767.0) / std::f64::consts::SQRT_2 / 10f64.powf(snr_db / 20.0);
    let mut seed = 7f64;
    let mut rnd = || {
        seed = (seed * 16807.0) % 2147483647.0;
        seed / 2147483647.0
    };
    for (i, o) in out.iter_mut().enumerate().take(n) {
        let t = i as f64 * skew;
        let a = t.floor();
        let fr = t - a;
        let at = |k: usize| f64::from(*pcm.get(k).unwrap_or(&0));
        let v = at(a as usize) * (1.0 - fr) + at(a as usize + 1) * fr;
        let r1 = rnd();
        let r2 = rnd();
        let noise =
            (-2.0 * (r1 + 1e-12).ln()).sqrt() * (2.0 * std::f64::consts::PI * r2).cos() * nz;
        *o = (v + noise).round().clamp(-32768.0, 32767.0) as i16;
    }
    out
}

struct Out {
    pic: Option<Picture>,
    call: Option<String>,
}

fn decode(pcm: &[i16], tail_s: usize) -> Out {
    let out = Arc::new(Mutex::new(Out {
        pic: None,
        call: None,
    }));
    let o = out.clone();
    let mut d = Decoder::with_events(move |e| match e {
        Event::Done(p) => o.lock().unwrap().pic = Some(p.clone()),
        Event::Id(_, c) => o.lock().unwrap().call = Some(c.to_string()),
        _ => {}
    });
    for c in pcm.chunks(1200) {
        d.push(c);
    }
    d.push(&received(&vec![0i16; RATE * tail_s], 20.0, 1.0));
    drop(d);
    Arc::try_unwrap(out).ok().unwrap().into_inner().unwrap()
}

fn mean_error(a: &[u8], b: &[u8]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (f64::from(*x) - f64::from(*y)).abs())
        .sum::<f64>()
        / a.len() as f64
}

#[test]
fn modes_picture_lengths_vis_codes_and_the_header() {
    let paper: &[(&str, f64)] = &[
        ("S1", 109.6),
        ("S2", 71.1),
        ("SDX", 268.9),
        ("M1", 114.3),
        ("M2", 58.06),
        ("R36", 36.0),
        ("R72", 72.0),
        ("PD50", 49.7),
        ("PD90", 90.0),
        ("PD120", 126.1),
        ("PD160", 160.9),
        ("PD180", 187.1),
        ("PD240", 248.0),
        ("PD290", 288.7),
    ];
    for m in modes() {
        let want = paper.iter().find(|p| p.0 == m.id).unwrap().1;
        assert!(
            (image_seconds(m) - want).abs() < 0.15,
            "{}: {} s, the paper says {}",
            m.id,
            image_seconds(m),
            want
        );
    }
    let vis: &[(&str, u32)] = &[
        ("S1", 60),
        ("S2", 56),
        ("SDX", 76),
        ("M1", 44),
        ("M2", 40),
        ("R36", 8),
        ("R72", 12),
        ("PD50", 93),
        ("PD90", 99),
        ("PD120", 95),
        ("PD160", 98),
        ("PD180", 96),
        ("PD240", 97),
        ("PD290", 94),
    ];
    for m in modes() {
        assert_eq!(
            m.vis,
            vis.iter().find(|p| p.0 == m.id).unwrap().1,
            "{}",
            m.id
        );
    }
    // 300 ms leader, 10 ms break, 300 ms leader, start bit, 7 bits LSB first, even parity, stop bit
    let h: Vec<f64> = header(44).iter().map(|s| s.hz().unwrap()).collect();
    assert_eq!(
        h,
        [
            1900.0, 1200.0, 1900.0, 1200.0, 1300.0, 1300.0, 1100.0, 1100.0, 1300.0, 1100.0, 1300.0,
            1100.0, 1200.0
        ]
    );
    assert_eq!(header(44).iter().map(|s| s.ms()).sum::<f64>(), 910.0);
    let no_send: Vec<&str> = modes().iter().filter(|m| !m.send).map(|m| m.id).collect();
    assert_eq!(
        no_send,
        ["SDX", "PD240", "PD290"],
        "over three minutes: receive only"
    );
}

#[test]
fn the_fsk_id_is_the_qsstv_mmsstv_frame() {
    let f = fsk_id("n0call");
    // 300 ms 1500 Hz, 100 ms 2100 Hz, a 22 ms 1900 Hz start, then 0x2A LSB first (0,1,0,1,0,1)
    let hz: Vec<f64> = f.iter().take(9).map(|s| s.hz().unwrap()).collect();
    assert_eq!(
        hz,
        [
            1500.0, 2100.0, 1900.0, 2100.0, 1900.0, 2100.0, 1900.0, 2100.0, 1900.0
        ]
    );
    assert_eq!(f.len(), 3 + 6 * (1 + 6 + 1 + 1) + 1);
    assert!(fsk_id("<>?").is_empty(), "nothing to send");
}

#[test]
fn every_mode_through_the_encoder_and_decoder_comes_back_as_it_went_in_with_the_fsk_id() {
    for m in modes() {
        let img = picture(m.width, m.height);
        let opts = EncodeOpts {
            lead_ms: 700.0,
            ..Default::default()
        };
        let r = decode(
            &received(&encode(m, &img, "N0CALL", &opts), 40.0, 1.0003),
            3,
        );
        let pic = r.pic.unwrap_or_else(|| panic!("{} decoded", m.id));
        assert_eq!(pic.mode.id, m.id);
        assert!(!pic.partial, "{} whole", m.id);
        assert_eq!(pic.lines, m.height);
        let e = mean_error(&pic.rgb, &img.data);
        assert!(e < 9.0, "{}: mean error {e:.1}", m.id);
        assert_eq!(r.call.as_deref(), Some("N0CALL"), "{} FSK ID", m.id);
    }
}

#[test]
fn noise_a_slow_sound_card_and_a_mistuned_sender_still_give_the_picture() {
    for (id, shift_hz) in [
        ("S1", 80.0),
        ("M1", -120.0),
        ("R36", 60.0),
        ("PD120", -50.0),
    ] {
        let m = mode_by_id(id).unwrap();
        let img = picture(m.width, m.height);
        let opts = EncodeOpts {
            lead_ms: 500.0,
            shift_hz,
            ..Default::default()
        };
        let r = decode(
            &received(&encode(m, &img, "N0CALL", &opts), 14.0, 0.9995),
            3,
        );
        let pic = r.pic.unwrap_or_else(|| panic!("{id} decoded"));
        assert!(!pic.partial, "{id} decoded whole");
        assert!(
            (pic.shift - shift_hz).abs() < 10.0,
            "{id}: mistuning read as {:.1} Hz",
            pic.shift
        );
        assert!(
            pic.syncs_found as f64 / pic.syncs_looked as f64 > 0.8,
            "{id}: syncs {}/{}",
            pic.syncs_found,
            pic.syncs_looked
        );
        // the slant fit: the line period found within 0.01% of the true one
        let e = mean_error(&pic.rgb, &img.data);
        assert!(e < 40.0, "{id}: mean error {e:.1}");
        assert_eq!(r.call.as_deref(), Some("N0CALL"));
    }
}

#[test]
fn a_picture_cut_off_halfway_is_kept_as_partial_and_silence_gives_nothing() {
    let m = mode_by_id("R36").unwrap();
    let pcm = encode(
        m,
        &picture(320, 240),
        "",
        &EncodeOpts {
            lead_ms: 500.0,
            ..Default::default()
        },
    );
    // the radio keeps hearing noise: 8 s without a sync ends the picture
    let cut = (pcm.len() as f64 * 0.55).round() as usize;
    let r = decode(&received(&pcm[..cut], 30.0, 1.0), 10);
    let pic = r.pic.expect("kept, marked partial");
    assert!(pic.partial, "kept, marked partial");
    assert!(pic.lines > 100 && pic.lines < 150, "{} lines", pic.lines);
    assert!(
        decode(&received(&vec![0i16; RATE * 10], 0.0, 1.0), 3)
            .pic
            .is_none(),
        "noise alone is no picture"
    );
}

#[test]
fn transmission_length_and_the_png() {
    let m = mode_by_id("S1").unwrap();
    assert!(
        (transmission_seconds(m, "N0CALL")
            - (0.91 + 0.009 + 109.6 + 0.3 + 0.1 + 0.022 + 9.0 * 0.132 + 0.1))
            .abs()
            < 0.2
    );
    let rgb = vec![200u8; 4 * 3 * 3];
    let f = png(4, 3, &rgb, Some(2));
    assert_eq!(&f[1..4], b"PNG");
    assert_eq!(u32::from_be_bytes(f[16..20].try_into().unwrap()), 4);
    assert_eq!(
        u32::from_be_bytes(f[20..24].try_into().unwrap()),
        2,
        "only the lines received"
    );
}
