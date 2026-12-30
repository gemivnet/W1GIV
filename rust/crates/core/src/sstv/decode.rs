//! SSTV receive: the radio's audio (mono, [`RATE`]) in, pictures out. Steps, each on the frequency of the audio:
//!
//! - demodulate: mix down around 1900 Hz, low-pass, and take the frequency from the phase step of each sample
//! - header: the calibration header and VIS code (the Dayton paper's table), read on 1 ms averages; the leader's own
//!   frequency gives the mistuning, which every later level is read against
//! - picture: each line period at its nominal time first (the picture shows as it comes in); every sync pulse found is
//!   kept, and at the end a straight-line fit of where they were gives the true line rate, so the finished picture is
//!   drawn again without the slant a sound card's clock error makes
//! - FSK ID: up to 3 s after the picture: the sender's call, when its program sends one (QSSTV, MMSSTV)
//!
//! Pictures that lose their sync for 8 s in a row end early and are kept if they reached a fifth of their lines.
//!
//! The numbers follow the TypeScript decoder step for step, single-precision buffers included.

use super::RATE;
use super::modes::{
    Chan, Color, Mode, from_yuv, hz_level, mode_by_vis, period_ms, periods, seg_ms,
};
use crate::jsutil;
use std::collections::HashMap;

const MS: f64 = RATE as f64 / 1000.0;
const MSI: i64 = RATE as i64 / 1000;

/// A picture in progress or done.
#[derive(Debug, Clone)]
pub struct Picture {
    pub mode: &'static Mode,
    /// Sample number (from the decoder's start) where the picture's first period begins.
    pub start: i64,
    /// Mistuning in Hz: the leader's frequency minus 1900.
    pub shift: f64,
    /// RGB, width x height x 3.
    pub rgb: Vec<u8>,
    /// Lines drawn so far.
    pub lines: usize,
    /// Sync pulses found / looked for, the last time it was drawn.
    pub syncs_found: usize,
    pub syncs_looked: usize,
    /// Line period after the slant fit, in samples (nominal until the end).
    pub period_samples: f64,
    pub done: bool,
    /// Ended before its last line (lost).
    pub partial: bool,
    /// The FSK ID, when one came.
    pub call: Option<String>,
}

/// What the decoder reports; the picture is borrowed from the decoder.
#[derive(Debug)]
pub enum Event<'a> {
    /// A VIS code was read and a picture starts.
    Start(&'a Picture),
    /// More lines are drawn.
    Progress(&'a Picture),
    /// The picture is finished (slant fitted); the call may still arrive in `Id`.
    Done(&'a Picture),
    /// The FSK ID after a finished picture.
    Id(&'a Picture, &'a str),
}

// ── demodulator ──────────────────────────────────────────────────────────────────────────────────────────────────
const FC: f64 = 1900.0;

fn lowpass(cut_hz: f64, taps: usize) -> Vec<f32> {
    let mut h = vec![0f32; taps];
    let m = (taps as f64 - 1.0) / 2.0;
    let fc = cut_hz / RATE as f64;
    let mut sum = 0f64;
    for (i, hi) in h.iter_mut().enumerate() {
        let x = i as f64 - m;
        let sinc = if x == 0.0 {
            2.0 * fc
        } else {
            (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x)
        };
        *hi = (sinc
            * (0.54 - 0.46 * ((2.0 * std::f64::consts::PI * i as f64) / (taps as f64 - 1.0)).cos()))
            as f32;
        sum += f64::from(*hi);
    }
    for hi in &mut h {
        *hi = (f64::from(*hi) / sum) as f32;
    }
    h
}

/// Frequency and amplitude of every sample, in order; keeps its filter state between calls.
pub struct Demod {
    lp: Vec<f32>,
    iq: Vec<f32>,
    pos: usize,
    n: u64,
    prev_i: f64,
    prev_q: f64,
}

impl Default for Demod {
    fn default() -> Self {
        Self::new()
    }
}

impl Demod {
    pub fn new() -> Self {
        let lp = lowpass(1300.0, 41);
        Demod {
            iq: vec![0.0; lp.len() * 2],
            lp,
            pos: 0,
            n: 0,
            prev_i: 0.0,
            prev_q: 0.0,
        }
    }

    /// The frequency (Hz, single precision) and amplitude of each sample.
    pub fn push(&mut self, pcm: &[i16]) -> (Vec<f32>, Vec<f32>) {
        let mut freq = vec![0f32; pcm.len()];
        let mut amp = vec![0f32; pcm.len()];
        let l = self.lp.len();
        let w = (2.0 * std::f64::consts::PI * FC) / RATE as f64;
        for k in 0..pcm.len() {
            let x = f64::from(pcm[k]) / 32768.0;
            let ph = w * self.n as f64;
            self.n += 1;
            self.iq[self.pos * 2] = (x * ph.cos()) as f32;
            self.iq[self.pos * 2 + 1] = (-x * ph.sin()) as f32;
            self.pos = (self.pos + 1) % l;
            let (mut i, mut q) = (0f64, 0f64);
            for j in 0..l {
                let at = (self.pos + j) % l;
                i += f64::from(self.lp[j]) * f64::from(self.iq[at * 2]);
                q += f64::from(self.lp[j]) * f64::from(self.iq[at * 2 + 1]);
            }
            let d = (q * self.prev_i - i * self.prev_q).atan2(i * self.prev_i + q * self.prev_q);
            self.prev_i = i;
            self.prev_q = q;
            freq[k] = (FC + (d * RATE as f64) / (2.0 * std::f64::consts::PI)) as f32;
            amp[k] = i.hypot(q) as f32;
            if self.n > 1_000_000_000 {
                self.n = 0;
            }
        }
        (freq, amp)
    }
}

// ── the decoder ──────────────────────────────────────────────────────────────────────────────────────────────────
const KEEP_IDLE: i64 = 2 * RATE as i64; // samples kept while waiting for a header
const LOST_MS: f64 = 8000.0;
const MIN_SHARE: f64 = 0.2;

/// Median by sorting `a[from..to]` (clamped at 0); NaN when empty.
pub fn median(a: &[f64], from: i64, to: i64) -> f64 {
    let (from, to) = (from.max(0) as usize, to.max(0) as usize);
    let to = to.min(a.len());
    if from >= to {
        return f64::NAN;
    }
    let mut xs = a[from..to].to_vec();
    xs.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    xs[xs.len() >> 1]
}

struct IdWatch {
    at: i64,
    until: i64,
}

type Handler = Box<dyn FnMut(Event<'_>) + Send>;

/// The SSTV decoder: push audio, get pictures.
pub struct Decoder {
    handler: Option<Handler>,
    demod: Demod,
    /// Frequency of every sample since `base` (the decoder's sample number of freq[0]).
    buf: Vec<f32>,
    flen: usize,
    base: i64,
    /// 1 ms averages since `ms_base` (ms number).
    ms: Vec<f64>,
    ms_base: i64,
    total: i64, // samples pushed
    pic: Option<Picture>,
    /// Sync positions found (absolute sample numbers), by period.
    sync_at: Vec<Option<i64>>,
    last_sync: f64,
    /// After a finished picture: where to look for the FSK ID, and until when.
    id_from: Option<IdWatch>,
    drawn_periods: usize,
    header_from: i64, // ms already searched
    chan: HashMap<(char, i64), Vec<f32>>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

struct Fit {
    a: f64,
    b: f64,
}

impl Decoder {
    /// A decoder with no event handler: read pictures from [`Decoder::current`].
    pub fn new() -> Self {
        Decoder {
            handler: None,
            demod: Demod::new(),
            buf: vec![0.0; RATE * 8],
            flen: 0,
            base: 0,
            ms: vec![],
            ms_base: 0,
            total: 0,
            pic: None,
            sync_at: vec![],
            last_sync: 0.0,
            id_from: None,
            drawn_periods: 0,
            header_from: 0,
            chan: HashMap::new(),
        }
    }

    /// A decoder that reports starts, progress, finished pictures and FSK IDs.
    pub fn with_events(handler: impl FnMut(Event<'_>) + Send + 'static) -> Self {
        let mut d = Self::new();
        d.handler = Some(Box::new(handler));
        d
    }

    fn emit(&mut self, kind: u8, call: Option<&str>) {
        let mut h = self.handler.take();
        if let (Some(h), Some(pic)) = (h.as_mut(), self.pic.as_ref()) {
            match kind {
                0 => h(Event::Start(pic)),
                1 => h(Event::Progress(pic)),
                2 => h(Event::Done(pic)),
                _ => h(Event::Id(pic, call.unwrap_or(""))),
            }
        }
        self.handler = h;
    }

    /// The frequency at index i of the buffer (i = sample number - base), or None outside it.
    fn f(&self, i: i64) -> Option<f64> {
        if i >= 0 && (i as usize) < self.flen {
            Some(f64::from(self.buf[i as usize]))
        } else {
            None
        }
    }

    /// The picture in progress, or the last one finished.
    pub fn current(&self) -> Option<&Picture> {
        self.pic.as_ref()
    }

    /// Forget everything (our own transmission, a band change).
    pub fn reset(&mut self) {
        if self.pic.as_ref().is_some_and(|p| !p.done) {
            self.finish(true);
        }
        self.flen = 0;
        self.base = self.total;
        self.ms = vec![];
        self.ms_base = (self.total as f64 / MS).floor() as i64;
        self.pic = None;
        self.id_from = None;
        self.sync_at = vec![];
        self.drawn_periods = 0;
    }

    /// Feed audio (mono 16-bit at [`RATE`]).
    pub fn push(&mut self, pcm: &[i16]) {
        if pcm.is_empty() {
            return;
        }
        let (freq, _) = self.demod.push(pcm);
        if self.flen + freq.len() > self.buf.len() {
            let n = (self.buf.len() * 2).max(self.flen + freq.len());
            self.buf.resize(n, 0.0);
        }
        self.buf[self.flen..self.flen + freq.len()].copy_from_slice(&freq);
        self.flen += freq.len();
        self.total += pcm.len() as i64;
        // 1 ms averages
        while (self.ms_base + self.ms.len() as i64 + 1) * MSI <= self.total {
            let at = (self.ms_base + self.ms.len() as i64) * MSI - self.base;
            let mut s = 0f64;
            for i in 0..MSI {
                s += self.f(at + i).unwrap_or(0.0);
            }
            self.ms.push(s / MS);
        }
        if self.pic.as_ref().is_some_and(|p| !p.done) {
            self.draw(false);
        } else {
            if self.id_from.is_some() {
                self.look_for_id();
            }
            self.look_for_header();
        }
        self.trim();
    }

    fn trim(&mut self) {
        // waiting: keep the last 2 s; drawing: keep from the picture's start
        let keep_from = match (&self.pic, &self.id_from) {
            (Some(p), _) if !p.done => p.start - RATE as i64,
            (_, Some(f)) => f.at - RATE as i64,
            _ => self.total - KEEP_IDLE,
        };
        // (never past what is there)
        let cut = (keep_from - self.base).max(0).min(self.flen as i64);
        if cut > RATE as i64 {
            let cut = cut as usize;
            self.buf.copy_within(cut..self.flen, 0);
            self.flen -= cut;
            self.base += cut as i64;
        }
        let ms_cut = (keep_from as f64 / MS).floor() as i64 - self.ms_base;
        if ms_cut > 1000 {
            let n = (ms_cut as usize).min(self.ms.len());
            self.ms.drain(..n);
            self.ms_base += ms_cut;
        }
    }

    // ── header ──
    fn look_for_header(&mut self) {
        let last = self.ms_base + self.ms.len() as i64;
        // the header's start bit begins at k; it needs 300 ms of leader before and 300 ms after
        let mut k = self.header_from.max(self.ms_base + 300);
        while k + 300 <= last {
            self.header_from = k + 1;
            if let Some((vis, shift)) = self.read_header(k)
                && let Some(mode) = mode_by_vis(vis)
            {
                // refine the edge to the sample: where the frequency crosses between the leader and the start bit
                let mid = 1550.0 + shift;
                let mut edge = k * MSI;
                for s in (k - 15) * MSI..(k + 20) * MSI {
                    if let (Some(a), Some(b)) = (self.f(s - self.base), self.f(s + 1 - self.base))
                        && a > mid
                        && b <= mid
                    {
                        edge = s + 1;
                        break;
                    }
                }
                self.begin(mode, edge + 300 * MSI, shift);
                return;
            }
            k += 1;
        }
    }

    /// The VIS code whose start bit begins at ms `k`, and the mistuning, or None.
    fn read_header(&self, k: i64) -> Option<(u32, f64)> {
        let at = |m: i64| {
            self.ms
                .get((m - self.ms_base) as usize)
                .copied()
                .unwrap_or(f64::NAN)
        };
        let win = |from: i64, to: i64| median(&self.ms, from - self.ms_base, to - self.ms_base);
        let lead = win(k - 250, k - 10);
        if !(lead > 1650.0 && lead < 2150.0) {
            return None;
        }
        // a steady leader: most of it close to its median
        let mut near = 0;
        for m in k - 250..k - 10 {
            if (at(m) - lead).abs() < 50.0 {
                near += 1;
            }
        }
        if f64::from(near) < 240.0 * 0.7 {
            return None;
        }
        let shift = lead - 1900.0;
        let ok = |v: f64, hz: f64| (v - (hz + shift)).abs() < 65.0;
        if !ok(win(k + 5, k + 25), 1200.0) || !ok(win(k + 275, k + 295), 1200.0) {
            return None;
        }
        let (mut vis, mut ones) = (0u32, 0);
        for b in 0..8 {
            let v = win(k + 30 + b * 30 + 6, k + 30 + b * 30 + 24);
            if ok(v, 1100.0) {
                if b < 7 {
                    vis |= 1 << b;
                }
                ones += 1;
            } else if !ok(v, 1300.0) {
                return None;
            }
        }
        if ones % 2 == 1 {
            return None;
        }
        Some((vis, shift))
    }

    // ── picture ──
    fn begin(&mut self, mode: &'static Mode, start: i64, shift: f64) {
        self.id_from = None;
        self.pic = Some(Picture {
            mode,
            start,
            shift,
            rgb: vec![0; mode.width * mode.height * 3],
            lines: 0,
            syncs_found: 0,
            syncs_looked: 0,
            period_samples: period_ms(mode) * MS,
            done: false,
            partial: false,
            call: None,
        });
        self.sync_at = vec![];
        self.drawn_periods = 0;
        self.last_sync = start as f64;
        self.emit(0, None);
    }

    /// Where period p begins (sample number), on the nominal rate or the fitted one.
    fn period_start(&self, p: usize, fit: Option<&Fit>) -> f64 {
        let pic = self.pic.as_ref().unwrap();
        let first = seg_ms(&pic.mode.first()) * MS;
        match fit {
            Some(f) => f.a + f.b * p as f64,
            None => pic.start as f64 + first + p as f64 * pic.period_samples,
        }
    }

    fn draw(&mut self, final_: bool) {
        let (m, p_count, per, shift, start) = {
            let pic = self.pic.as_ref().unwrap();
            (
                pic.mode,
                periods(pic.mode),
                pic.period_samples,
                pic.shift,
                pic.start,
            )
        };
        let end = (self.base + self.flen as i64) as f64;
        // find syncs for periods whose sync has arrived
        // each sync is looked for where the line rate fitted so far puts it: a sound card off by 0.05% drifts 20 ms over
        // a Scottie 1 picture, more than the search window
        let mut fit = self.fit(false);
        for p in self.sync_at.len()..p_count {
            let expect = (match &fit {
                Some(f) => f.a + f.b * p as f64,
                None => self.period_start(p, None),
            }) + m.sync_at_ms * MS;
            if expect + m.sync_ms * MS + 6.0 * MS > end {
                break;
            }
            let s = self.find_sync(expect, m.sync_ms * MS, shift);
            self.sync_at.push(s);
            if let Some(s) = s {
                self.last_sync = s as f64;
                if p % 8 == 0 || fit.is_none() {
                    fit = self.fit(false);
                }
            }
        }
        // draw periods whose data has arrived, at the nominal rate corrected by the syncs so far
        fit = self.fit(false);
        let mut p = self.drawn_periods;
        while p < p_count {
            let s = match &fit {
                Some(f) => f.a + f.b * p as f64,
                None => self.period_start(p, None),
            };
            if s + per > end {
                break;
            }
            self.draw_period(p, s);
            p += 1;
        }
        if p > self.drawn_periods {
            self.drawn_periods = p;
            self.pic.as_mut().unwrap().lines = m.height.min(p * m.lines_per);
            self.emit(1, None);
        }
        let lost = end - self.last_sync > LOST_MS * MS && end - start as f64 > LOST_MS * MS;
        if p >= p_count || lost || final_ {
            self.finish(lost || p < p_count);
        }
    }

    /// The best match for a sync pulse near `expect`: the start of `len` samples at 1200 Hz with no 1200 Hz right after
    /// (Martin's first sync follows the VIS stop bit, also 1200 Hz, with nothing between), the closest to `expect` of
    /// equal ones; or None.
    fn find_sync(&self, expect: f64, len0: f64, shift: f64) -> Option<i64> {
        let len = jsutil::round(len0) as i64;
        let span = jsutil::round(6.0 * MS) as i64;
        let after = jsutil::round(MS / 2.0) as i64;
        let target = 1200.0 + shift;
        let (mut best, mut best_at) = (f64::NEG_INFINITY, 0i64);
        let from = jsutil::round(expect - span as f64) as i64 - self.base;
        let to = jsutil::round(expect + span as f64) as i64 - self.base;
        let hit =
            |i: i64| -> i64 { i64::from(self.f(i).is_some_and(|f| (f - target).abs() < 120.0)) };
        let (mut cnt, mut tail) = (0i64, 0i64);
        for i in from..from + len {
            cnt += hit(i);
        }
        for i in from + len..from + len + after {
            tail += hit(i);
        }
        let mid = jsutil::round(expect) as i64 - self.base;
        for i in from..=to {
            let score = (cnt - 2 * tail) as f64;
            if score > best || (score == best && (i - mid).abs() < (best_at - mid).abs()) {
                best = score;
                best_at = i;
            }
            cnt += hit(i + len) - hit(i);
            tail += hit(i + len + after) - hit(i + len);
        }
        if best >= len as f64 * 0.6 {
            Some(best_at + self.base)
        } else {
            None
        }
    }

    /// Straight line through the syncs found: period start = a + b * p. None with too few.
    fn fit(&self, final_: bool) -> Option<Fit> {
        let pic = self.pic.as_ref().unwrap();
        let m = pic.mode;
        let nominal = pic.period_samples;
        let mut pts: Vec<(f64, f64)> = vec![];
        for (p, s) in self.sync_at.iter().enumerate() {
            if let Some(s) = s {
                pts.push((p as f64, *s as f64 - m.sync_at_ms * MS));
            }
        }
        if pts.len() < if final_ { 10 } else { 6 } {
            return None;
        }
        let (mut a, mut b) = (0f64, nominal);
        for _round in 0..4 {
            let n = pts.len() as f64;
            let sx: f64 = pts.iter().fold(0.0, |x, q| x + q.0);
            let sy: f64 = pts.iter().fold(0.0, |x, q| x + q.1);
            let sxx: f64 = pts.iter().fold(0.0, |x, q| x + q.0 * q.0);
            let sxy: f64 = pts.iter().fold(0.0, |x, q| x + q.0 * q.1);
            let den = n * sxx - sx * sx;
            if den <= 0.0 {
                return None;
            }
            b = (n * sxy - sx * sy) / den;
            a = (sy - b * sx) / n;
            // drop syncs more than 2 ms off the line (noise that looked like a sync), then fit again
            let keep: Vec<(f64, f64)> = pts
                .iter()
                .copied()
                .filter(|&(p, s)| (s - (a + b * p)).abs() < 2.0 * MS)
                .collect();
            if keep.len() == pts.len() || keep.len() < 6 {
                break;
            }
            pts = keep;
        }
        self.checked(a, b, nominal)
    }

    fn checked(&self, a: f64, b: f64, nominal: f64) -> Option<Fit> {
        // a sound card is off by well under 1%; more means the fit went wrong
        if (b - nominal).abs() > nominal * 0.01 {
            None
        } else {
            Some(Fit { a, b })
        }
    }

    fn level(&self, from: f64, to: f64, shift: f64) -> f64 {
        let i0 = from.floor() as i64 - self.base;
        let i1 = (i0 + 1).max(to.ceil() as i64 - self.base);
        let (mut s, mut n) = (0f64, 0u32);
        for i in i0..i1 {
            if let Some(f) = self.f(i) {
                s += f;
                n += 1;
            }
        }
        if n > 0 {
            hz_level(s / f64::from(n) - shift)
        } else {
            0.0
        }
    }

    fn draw_period(&mut self, p: usize, start: f64) {
        let (m, shift) = {
            let pic = self.pic.as_ref().unwrap();
            (pic.mode, pic.shift)
        };
        let w = m.width;
        let mut off = 0f64;
        let mut got: HashMap<Chan, Vec<f32>> = HashMap::new();
        for s in m.layout(p) {
            if let super::modes::Seg::Scan { chan, ms } = s {
                let px = (ms * MS) / w as f64;
                let row: Vec<f32> = (0..w)
                    .map(|x| {
                        self.level(
                            start + off * MS + x as f64 * px,
                            start + off * MS + (x as f64 + 1.0) * px,
                            shift,
                        ) as f32
                    })
                    .collect();
                got.insert(chan, row);
            }
            off += s.ms();
        }
        let y0 = p * m.lines_per;
        let height = m.height;
        let pic = self.pic.as_mut().unwrap();
        let mut put = |y: usize, x: usize, c: [f64; 3]| {
            if y >= height {
                return;
            }
            let i = (y * w + x) * 3;
            pic.rgb[i] = c[0] as u8;
            pic.rgb[i + 1] = c[1] as u8;
            pic.rgb[i + 2] = c[2] as u8;
        };
        let g = |c: Chan, x: usize| f64::from(got[&c][x]);
        if m.color == Color::Rgb {
            for x in 0..w {
                put(y0, x, [g(Chan::R, x), g(Chan::G, x), g(Chan::B, x)]);
            }
            return;
        }
        if m.lines_per == 2 {
            for x in 0..w {
                put(
                    y0,
                    x,
                    from_yuv(g(Chan::Y0, x), g(Chan::V, x), g(Chan::U, x)),
                );
                put(
                    y0 + 1,
                    x,
                    from_yuv(g(Chan::Y1, x), g(Chan::V, x), g(Chan::U, x)),
                );
            }
            return;
        }
        // Robot: keep each line's Y and the chroma it carried; Robot 36 pairs line 2n (R-Y) with 2n+1 (B-Y)
        let r36 = m.id == "R36";
        let yy = y0 as i64;
        self.chan
            .insert(('Y', yy), got.remove(&Chan::Y).unwrap_or_default());
        if let Some(v) = got.remove(&Chan::V) {
            self.chan.insert(('V', yy), v);
        }
        if let Some(u) = got.remove(&Chan::U) {
            self.chan.insert(('U', yy), u);
        }
        let lines: Vec<i64> = if r36 && y0 % 2 == 1 {
            vec![yy - 1, yy]
        } else {
            vec![yy]
        };
        for y in lines {
            let pair = y - (y % 2);
            let Some(yrow) = self.chan.get(&('Y', y)) else {
                continue;
            };
            let vrow = self.chan.get(&('V', if r36 { pair } else { y }));
            let urow = self.chan.get(&('U', if r36 { pair + 1 } else { y }));
            for x in 0..w {
                let v = vrow.map_or(128.0, |r| f64::from(r[x]));
                let u = urow.map_or(128.0, |r| f64::from(r[x]));
                let c = from_yuv(f64::from(yrow[x]), v, u);
                let i = (y as usize * w + x) * 3;
                if (y as usize) < height {
                    pic.rgb[i] = c[0] as u8;
                    pic.rgb[i + 1] = c[1] as u8;
                    pic.rgb[i + 2] = c[2] as u8;
                }
            }
        }
        if r36 && y0.is_multiple_of(2) {
            self.chan.remove(&('Y', yy - 2));
        }
    }

    fn finish(&mut self, partial: bool) {
        let m = self.pic.as_ref().unwrap().mode;
        // draw again on the fitted line rate: no slant
        let fit = self.fit(true);
        if let Some(f) = &fit {
            self.pic.as_mut().unwrap().period_samples = f.b;
            self.chan.clear();
            for p in 0..self.drawn_periods {
                self.draw_period(p, f.a + f.b * p as f64);
            }
        }
        let found = self.sync_at.iter().filter(|s| s.is_some()).count();
        let looked = self.sync_at.len();
        // a picture that ended early stops at its last line with a sync: what came after was noise
        let mut last: i64 = -1;
        if partial {
            for (p, x) in self.sync_at.iter().enumerate() {
                if x.is_some() {
                    last = p as i64;
                }
            }
        }
        {
            let pic = self.pic.as_mut().unwrap();
            pic.syncs_found = found;
            pic.syncs_looked = looked;
            if partial {
                pic.lines = pic.lines.min(((last + 1) as usize) * m.lines_per);
            }
        }
        if partial {
            self.drawn_periods = self.drawn_periods.min((last + 1) as usize);
        }
        {
            let pic = self.pic.as_mut().unwrap();
            pic.done = true;
            pic.partial = partial;
        }
        let keep = self.pic.as_ref().unwrap().lines as f64 >= m.height as f64 * MIN_SHARE;
        let end_at = match &fit {
            Some(f) => f.a + f.b * self.drawn_periods as f64,
            None => self.period_start(self.drawn_periods, None),
        };
        self.header_from = (end_at / MS).ceil() as i64;
        if keep {
            self.emit(2, None);
            if !partial {
                let at = jsutil::round(end_at) as i64;
                self.id_from = Some(IdWatch {
                    at,
                    until: jsutil::round(end_at + 3.0 * RATE as f64) as i64,
                });
            }
        }
        self.chan.clear();
    }

    // ── FSK ID ──
    fn look_for_id(&mut self) {
        let (f_at, f_until) = {
            let f = self.id_from.as_ref().unwrap();
            (f.at, f.until)
        };
        let end = self.base + self.flen as i64;
        let shift = self.pic.as_ref().map_or(0.0, |p| p.shift);
        let m0 = self.ms_base;
        // a run of at least 60 ms near 2100 Hz, then 1900 Hz within 3 ms (the 1 ms average that holds the edge is in
        // between): the edge the bits count from
        let (mut run, mut run_end) = (0i64, -10i64);
        let mut k = (f_at as f64 / MS).ceil() as i64;
        while k * MSI < end.min(f_until) {
            let i = k - m0;
            if i < 0 || i as usize >= self.ms.len() {
                k += 1;
                continue;
            }
            let v = self.ms[i as usize];
            if (v - (2100.0 + shift)).abs() < 80.0 {
                run += 1;
                run_end = k;
                k += 1;
                continue;
            }
            if !((v - (1900.0 + shift)).abs() < 60.0 && run >= 60 && k - run_end <= 3) {
                if k - run_end > 3 {
                    run = 0;
                }
                k += 1;
                continue;
            }
            let mut edge = k * MSI;
            for s in (run_end - 1) * MSI..(k + 1) * MSI {
                if let (Some(a), Some(b)) = (self.f(s - self.base), self.f(s + 1 - self.base))
                    && a > 2000.0 + shift
                    && b <= 2000.0 + shift
                {
                    edge = s + 1;
                    break;
                }
            }
            let Some(call) = self.read_id(edge, shift, end) else {
                return;
            }; // not all here yet
            if !call.is_empty() {
                if let Some(p) = self.pic.as_mut() {
                    p.call = Some(call.clone());
                }
                self.emit(3, Some(&call));
            }
            self.id_from = None;
            return;
        }
        if end >= f_until {
            self.id_from = None;
        }
    }

    /// The call after the edge, an empty string when the bits do not make one, None when they have not all arrived.
    fn read_id(&self, edge: i64, shift: f64, end: i64) -> Option<String> {
        let bit = |n: i64| -> Option<u32> {
            let c = (edge + 22 * MSI * (n + 1) + 11 * MSI) as f64; // the start bit takes the first 22 ms
            if c + 8.0 * MS > end as f64 {
                return None;
            }
            let (mut s, mut k) = (0f64, 0u32);
            let mut i = jsutil::round(c - 8.0 * MS) as i64;
            while (i as f64) < c + 8.0 * MS {
                if let Some(v) = self.f(i - self.base) {
                    s += v;
                    k += 1;
                }
                i += 1;
            }
            Some(u32::from(k > 0 && s / f64::from(k) < 2000.0 + shift))
        };
        let sym = |j: i64| -> Option<u32> {
            let mut v = 0;
            for b in 0..6 {
                v |= bit(j * 6 + b)? << b;
            }
            Some(v)
        };
        let first = sym(0)?;
        if first != 0x2a {
            return Some(String::new());
        }
        let (mut text, mut sum) = (String::new(), 0u32);
        for j in 1..=12 {
            let v = sym(j)?;
            if v == 0x01 {
                let check = sym(j + 1)?;
                let valid = (3..=10).contains(&text.len())
                    && text
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'/')
                    // a call sign has a letter and a digit
                    && text.bytes().any(|c| c.is_ascii_uppercase())
                    && text.bytes().any(|c| c.is_ascii_digit());
                return Some(if check == (sum & 0x3f) && valid {
                    text
                } else {
                    String::new()
                });
            }
            sum ^= v;
            text.push(char::from_u32(v + 0x20).unwrap_or('?'));
        }
        Some(String::new())
    }

    /// Samples pushed so far.
    pub fn samples(&self) -> i64 {
        self.total
    }
}

#[cfg(test)]
mod cut_tests {
    use super::*;

    // What the call sign is looked for in may begin past the audio that is there.
    #[test]
    fn a_cut_never_passes_what_is_there() {
        let mut d = Decoder::new();
        d.push(&vec![0; RATE * 3]);
        let at = d.total + 10 * RATE as i64;
        d.id_from = Some(IdWatch { at, until: at + 1 });
        d.trim();
        assert_eq!(d.flen, 0);
        assert_eq!(d.base, d.total, "the next audio follows on");
    }
}

#[cfg(test)]
mod id_tests {
    use crate::sstv::decode::{Decoder, Event};
    use crate::sstv::encode::{EncodeOpts, Rgb, encode};
    use crate::sstv::modes::mode_by_id;
    use std::sync::{Arc, Mutex};

    #[test]
    fn an_id_that_is_no_call_sign_is_not_taken() {
        let m = mode_by_id("R36").unwrap();
        let picture = Rgb {
            width: m.width,
            height: m.height,
            data: vec![128; m.width * m.height * 3],
        };
        let opts = EncodeOpts {
            lead_ms: 300.0,
            ..EncodeOpts::default()
        };
        for (id, want) in [
            ("//////////", None),
            ("ABC", None),
            ("123", None),
            ("N0CALL/P", Some("N0CALL/P")),
        ] {
            let heard = Arc::new(Mutex::new(None));
            let h = heard.clone();
            let mut d = Decoder::with_events(move |e| {
                if let Event::Id(_, call) = e {
                    *h.lock().unwrap() = Some(call.to_string());
                }
            });
            let mut pcm = encode(m, &picture, id, &opts);
            pcm.extend(vec![0; super::RATE * 3]);
            for part in pcm.chunks(1200) {
                d.push(part);
            }
            assert_eq!(heard.lock().unwrap().as_deref(), want, "{id}");
        }
    }
}
