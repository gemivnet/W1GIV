//! A picture as SSTV audio: the calibration header and VIS code, the mode's line periods, then the FSK ID with our call.
//! One continuous-phase tone generator, and the time kept as a fraction so a 2-minute picture ends where the mode says
//! to the sample (rounding each pixel would drift by whole lines).

use super::RATE;
use super::modes::{Chan, Color, Mode, Seg, fsk_id, header, level_hz, periods, to_yuv};
use crate::jsutil;

/// An RGB picture, 3 bytes a pixel, row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Rgb {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

struct Tones {
    phase: f64,
    t: f64,   // seconds asked for so far
    n: usize, // samples written
    out: Vec<i16>,
    rate: f64,
    amp: f64,
    shift: f64,
}

impl Tones {
    fn new(seconds: f64, rate: usize, amp: f64, shift: f64) -> Self {
        let len = (seconds * rate as f64).ceil() as usize + rate;
        Tones {
            phase: 0.0,
            t: 0.0,
            n: 0,
            out: vec![0; len],
            rate: rate as f64,
            amp,
            shift,
        }
    }
    /// `ms` of a tone at `hz`.
    fn tone(&mut self, hz: f64, ms: f64) {
        self.t += ms / 1000.0;
        let end = jsutil::round(self.t * self.rate) as usize;
        let step = (2.0 * std::f64::consts::PI * (hz + self.shift)) / self.rate;
        while self.n < end {
            // an Int16Array stores a number modulo 2^16
            self.out[self.n] = (jsutil::round(self.phase.sin() * self.amp * 32767.0) as i64) as i16;
            self.n += 1;
            self.phase += step;
        }
        if self.phase > 1e6 {
            self.phase %= 2.0 * std::f64::consts::PI;
        }
    }
    /// A scan: `levels` (0-255) spread evenly over `ms`.
    fn scan(&mut self, levels: &[f32], ms: f64) {
        let w = levels.len();
        for &l in levels {
            self.tone(level_hz(f64::from(l)), ms / w as f64);
        }
    }
    fn silence(&mut self, ms: f64) {
        self.t += ms / 1000.0;
        let end = jsutil::round(self.t * self.rate) as usize;
        while self.n < end {
            self.out[self.n] = 0;
            self.n += 1;
        }
    }
    fn done(mut self) -> Vec<i16> {
        self.out.truncate(self.n);
        self.out
    }
}

/// One scan's levels for period `p`: a colour of one line, or for Robot and PD the chroma averaged over two lines.
fn levels(m: &Mode, img: &Rgb, yuv: Option<&[f32]>, p: usize, c: Chan) -> Vec<f32> {
    let w = m.width;
    let px =
        |x: usize, y: usize, k: usize| f64::from(img.data[(y.min(m.height - 1) * w + x) * 3 + k]);
    let yv = |x: usize, y: usize, k: usize| {
        f64::from(yuv.expect("yuv planes")[(y.min(m.height - 1) * w + x) * 3 + k])
    };
    // the lines this period stands for
    let y0 = p * m.lines_per;
    // Robot 36 pairs line 2n (R-Y) with 2n+1 (B-Y); both average the pair
    let pair = if m.id == "R36" { y0 - (y0 % 2) } else { y0 };
    (0..w)
        .map(|x| {
            (match c {
                Chan::R => px(x, y0, 0),
                Chan::G => px(x, y0, 1),
                Chan::B => px(x, y0, 2),
                Chan::Y | Chan::Y0 => yv(x, y0, 0),
                Chan::Y1 => yv(x, y0 + 1, 0),
                Chan::V => {
                    if m.id == "R72" {
                        yv(x, y0, 1)
                    } else {
                        (yv(x, pair, 1) + yv(x, pair + 1, 1)) / 2.0
                    }
                }
                Chan::U => {
                    if m.id == "R72" {
                        yv(x, y0, 2)
                    } else {
                        (yv(x, pair, 2) + yv(x, pair + 1, 2)) / 2.0
                    }
                }
            }) as f32
        })
        .collect()
}

fn play(t: &mut Tones, segs: &[Seg], m: &Mode, img: &Rgb, yuv: Option<&[f32]>, p: usize) {
    for s in segs {
        match *s {
            Seg::Tone { hz, ms } => t.tone(hz, ms),
            Seg::Scan { chan, ms } => t.scan(&levels(m, img, yuv, p, chan), ms),
        }
    }
}

/// The picture fitted to the mode's size (nearest pixel), so a card drawn for another size still goes out whole.
pub fn fit(img: &Rgb, w: usize, h: usize) -> Rgb {
    if img.width == w && img.height == h {
        return img.clone();
    }
    let mut data = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let sx = (img.width - 1).min(x * img.width / w);
            let sy = (img.height - 1).min(y * img.height / h);
            for k in 0..3 {
                data[(y * w + x) * 3 + k] = img.data[(sy * img.width + sx) * 3 + k];
            }
        }
    }
    Rgb {
        width: w,
        height: h,
        data,
    }
}

/// Options for [`encode`].
#[derive(Debug, Clone, Default)]
pub struct EncodeOpts {
    /// Silence before the header (the radio is keyed first).
    pub lead_ms: f64,
    /// Sample rate, [`RATE`] when None.
    pub rate: Option<usize>,
    /// Tests: a mistuned sender.
    pub shift_hz: f64,
}

/// The whole transmission: `lead_ms` of silence (the radio is keyed first), header and VIS, picture, FSK ID (when a call
/// is given). Mono 16-bit at the rate.
pub fn encode(m: &Mode, picture: &Rgb, call: &str, opts: &EncodeOpts) -> Vec<i16> {
    let img = fit(picture, m.width, m.height);
    let mut yuv: Option<Vec<f32>> = None;
    if m.color == Color::Yuv {
        let mut v = vec![0f32; m.width * m.height * 3];
        for i in 0..m.width * m.height {
            let [y, u, w] = to_yuv(
                f64::from(img.data[i * 3]),
                f64::from(img.data[i * 3 + 1]),
                f64::from(img.data[i * 3 + 2]),
            );
            v[i * 3] = y as f32;
            v[i * 3 + 1] = u as f32;
            v[i * 3 + 2] = w as f32;
        }
        yuv = Some(v);
    }
    let mut t = Tones::new(
        transmission_seconds(m, call) + opts.lead_ms / 1000.0,
        opts.rate.unwrap_or(RATE),
        0.9,
        opts.shift_hz,
    );
    if opts.lead_ms != 0.0 {
        t.silence(opts.lead_ms);
    }
    for s in header(m.vis) {
        if let Seg::Tone { hz, ms } = s {
            t.tone(hz, ms);
        }
    }
    play(&mut t, &m.first(), m, &img, yuv.as_deref(), 0);
    for p in 0..periods(m) {
        play(&mut t, &m.layout(p), m, &img, yuv.as_deref(), p);
    }
    for s in fsk_id(call) {
        if let Seg::Tone { hz, ms } = s {
            t.tone(hz, ms);
        }
    }
    t.done()
}

/// Seconds on the air: header, picture and FSK ID.
pub fn transmission_seconds(m: &Mode, call: &str) -> f64 {
    let mut ms = 0.0;
    for s in header(m.vis)
        .iter()
        .chain(m.first().iter())
        .chain(fsk_id(call).iter())
    {
        ms += s.ms();
    }
    for p in 0..periods(m) {
        ms += m.layout(p).iter().fold(0.0, |a, s| a + s.ms());
    }
    ms / 1000.0
}

/// PCM as a WAV file (mono 16-bit).
pub fn wav(pcm: &[i16], rate: usize) -> Vec<u8> {
    let mut b = Vec::with_capacity(44 + pcm.len() * 2);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + pcm.len() as u32 * 2).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&(rate as u32).to_le_bytes());
    b.extend_from_slice(&(rate as u32 * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(pcm.len() as u32 * 2).to_le_bytes());
    for s in pcm {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}
