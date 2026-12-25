//! The receive-audio noise meter's numbers, for platforms that hand the app raw samples (Linux, through parec; Windows,
//! through waveIn): every 50 ms block of 16-bit mono 48 kHz audio gives
//! [start ms, median power 300-2700 Hz in dBFS, RMS dBFS, peak dBFS], one decimal, as the server expects.
use crate::js_round;
use serde::Serialize;

pub const RATE: usize = 48_000;
pub const BLOCK: usize = 2400;
pub const NFFT: usize = 2048;

/// One block's numbers; serialised as the array `[start, median, rms, peak]` the server reads.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct NoiseBlock(pub i64, pub f64, pub f64, pub f64);

fn window() -> &'static (Vec<f64>, f64) {
    static W: std::sync::OnceLock<(Vec<f64>, f64)> = std::sync::OnceLock::new();
    W.get_or_init(|| {
        let w: Vec<f64> = (0..NFFT)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (NFFT - 1) as f64).cos())
            .collect();
        let s = w.iter().map(|x| x * x).sum();
        (w, s)
    })
}

fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = -2.0 * std::f64::consts::PI / len as f64;
        let (wr, wi) = (a.cos(), a.sin());
        let mut i = 0;
        while i < n {
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for j in 0..len / 2 {
                let (u, v) = (i + j, i + j + len / 2);
                let xr = re[v] * cr - im[v] * ci;
                let xi = re[v] * ci + im[v] * cr;
                re[v] = re[u] - xr;
                im[v] = im[u] - xi;
                re[u] += xr;
                im[u] += xi;
                let t = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = t;
            }
            i += len;
        }
        len <<= 1;
    }
}

fn f1(x: f64) -> f64 {
    js_round(x * 10.0) / 10.0
}

/// One block (BLOCK samples) that ended at `end_ms`.
pub fn analyse(pcm: &[i16], end_ms: i64) -> NoiseBlock {
    let (win, wsum) = window();
    let (lo, hi) = ((300 * NFFT).div_ceil(RATE), (2700 * NFFT) / RATE);
    let (mut sq, mut pk) = (0.0f64, 0.0f64);
    for &s in pcm {
        let v = s as f64 / 32768.0;
        sq += v * v;
        if v.abs() > pk {
            pk = v.abs();
        }
    }
    let (mut re, mut im) = (vec![0.0f64; NFFT], vec![0.0f64; NFFT]);
    let from = pcm.len().saturating_sub(NFFT);
    for i in 0..NFFT {
        let s = pcm.get(from + i).copied().unwrap_or(0);
        re[i] = (s as f64 / 32768.0) * win[i];
    }
    fft(&mut re, &mut im);
    let mut pw: Vec<f64> = (lo..=hi).map(|b| re[b] * re[b] + im[b] * im[b]).collect();
    pw.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = pw[pw.len() / 2] / (NFFT as f64 * wsum);
    let n = pcm.len().max(1) as f64;
    NoiseBlock(
        js_round(end_ms as f64 - (pcm.len() as f64 * 1000.0) / RATE as f64) as i64,
        f1(10.0 * med.max(1e-20).log10()),
        f1(10.0 * (sq / n).max(1e-20).log10()),
        f1(20.0 * pk.max(1e-10).log10()),
    )
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Cuts a byte stream of s16le samples into blocks and keeps the results until they are taken.
#[derive(Default)]
pub struct NoiseMeter {
    buf: Vec<u8>,
    out: Vec<NoiseBlock>,
    pub last_block: i64,
    // the same audio at 12 kHz for SSTV (each 4 samples averaged, as the Windows host does), up to 10 s
    pcm12: Vec<i16>,
    dec_acc: i32,
    dec_n: u8,
    odd: Option<u8>,
}

impl NoiseMeter {
    pub fn new() -> NoiseMeter {
        NoiseMeter::default()
    }

    pub fn push(&mut self, chunk: &[u8], now: i64) {
        let mut i = 0;
        if let (Some(odd), true) = (self.odd, !chunk.is_empty()) {
            self.decimate(i16::from_le_bytes([odd, chunk[0]]));
            i = 1;
            self.odd = None;
        }
        while i + 1 < chunk.len() {
            self.decimate(i16::from_le_bytes([chunk[i], chunk[i + 1]]));
            i += 2;
        }
        if i < chunk.len() {
            self.odd = Some(chunk[i]);
        }
        if self.pcm12.len() > 120_000 {
            let cut = self.pcm12.len() - 120_000;
            self.pcm12.drain(..cut);
        }
        self.buf.extend_from_slice(chunk);
        let bytes = BLOCK * 2;
        let blocks = self.buf.len() / bytes;
        for k in 0..blocks {
            let slice = &self.buf[k * bytes..(k + 1) * bytes];
            let pcm: Vec<i16> = slice
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            // the last block ends now; earlier ones 50 ms apart before it
            self.out
                .push(analyse(&pcm, now - (blocks - 1 - k) as i64 * 50));
            self.last_block = now;
        }
        self.buf.drain(..blocks * bytes);
        if self.out.len() > 1200 {
            let cut = self.out.len() - 1200;
            self.out.drain(..cut);
        }
    }

    pub fn drain(&mut self) -> Vec<NoiseBlock> {
        std::mem::take(&mut self.out)
    }

    fn decimate(&mut self, v: i16) {
        self.dec_acc += v as i32;
        self.dec_n += 1;
        if self.dec_n == 4 {
            self.pcm12.push((self.dec_acc / 4) as i16);
            self.dec_acc = 0;
            self.dec_n = 0;
        }
    }

    /// The 12 kHz audio since the last call, s16le.
    pub fn drain_pcm(&mut self) -> Vec<u8> {
        let b: Vec<u8> = self.pcm12.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.pcm12.clear();
        b
    }
}
