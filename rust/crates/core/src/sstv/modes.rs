//! SSTV modes: the timings of JL Barber N7CXI, "Proposal for SSTV Mode Specifications" (the Dayton paper, 20 May 2000),
//! which took Scottie, Martin and Robot from the Robot 1200C firmware and the PD modes from their author. Each mode is a
//! run of line periods (sync to sync); a period is a list of tones and scans. The encoder plays them in order and the
//! decoder reads the scans back at the same offsets, so one table serves both.
//!
//! Colour: Martin and Scottie send Green, Blue, Red (1500 Hz black to 2300 Hz white). Robot and PD send Y, R-Y, B-Y
//! (Appendix B of the paper, ITU-R BT.601 scaling). Robot 36 sends R-Y on even lines and B-Y on odd ones, each the
//! average of two lines; PD sends two lines a period: Y of the first, R-Y and B-Y averaged, Y of the second.

use std::sync::LazyLock;

/// R, G, B; Y of the period's line (Y) or of its first or second line (Y0, Y1 in PD); V = R-Y, U = B-Y.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Chan {
    R,
    G,
    B,
    Y,
    Y0,
    Y1,
    V,
    U,
}

/// One tone of the period (a sync, porch or separator), or one scan of `width` pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    Tone { hz: f64, ms: f64 },
    Scan { chan: Chan, ms: f64 },
}

impl Seg {
    pub fn ms(&self) -> f64 {
        match *self {
            Seg::Tone { ms, .. } | Seg::Scan { ms, .. } => ms,
        }
    }
    /// The tone's frequency, None for a scan.
    pub fn hz(&self) -> Option<f64> {
        match *self {
            Seg::Tone { hz, .. } => Some(hz),
            Seg::Scan { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Rgb,
    Yuv,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Family {
    Martin { scan_ms: f64 },
    Scottie { scan_ms: f64 },
    Pd { scan_ms: f64 },
    Robot36,
    Robot72,
}

/// An SSTV mode.
#[derive(Debug, Clone, PartialEq)]
pub struct Mode {
    pub id: &'static str,
    pub name: &'static str,
    pub vis: u32,
    pub width: usize,
    pub height: usize,
    pub color: Color,
    /// Lines a period carries: 2 in PD.
    pub lines_per: usize,
    /// Where the sync pulse starts inside a period, and how long it is.
    pub sync_at_ms: f64,
    pub sync_ms: f64,
    /// Long modes are received but not sent: a full carrier for over three minutes.
    pub send: bool,
    family: Family,
}

const SYNC: f64 = 1200.0;
const BLACK: f64 = 1500.0;
const fn tone(hz: f64, ms: f64) -> Seg {
    Seg::Tone { hz, ms }
}
const fn scan(chan: Chan, ms: f64) -> Seg {
    Seg::Scan { chan, ms }
}

impl Mode {
    /// The period's segments; `p` is the period number from 0.
    pub fn layout(&self, p: usize) -> Vec<Seg> {
        use Chan::*;
        match self.family {
            Family::Martin { scan_ms: s } => {
                let sep = 0.572;
                vec![
                    tone(SYNC, 4.862),
                    tone(BLACK, sep),
                    scan(G, s),
                    tone(BLACK, sep),
                    scan(B, s),
                    tone(BLACK, sep),
                    scan(R, s),
                    tone(BLACK, sep),
                ]
            }
            Family::Scottie { scan_ms: s } => vec![
                tone(BLACK, 1.5),
                scan(G, s),
                tone(BLACK, 1.5),
                scan(B, s),
                tone(SYNC, 9.0),
                tone(BLACK, 1.5),
                scan(R, s),
            ],
            Family::Pd { scan_ms: s } => vec![
                tone(SYNC, 20.0),
                tone(BLACK, 2.08),
                scan(Y0, s),
                scan(V, s),
                scan(U, s),
                scan(Y1, s),
            ],
            Family::Robot36 => {
                if p.is_multiple_of(2) {
                    vec![
                        tone(SYNC, 9.0),
                        tone(BLACK, 3.0),
                        scan(Y, 88.0),
                        tone(BLACK, 4.5),
                        tone(1900.0, 1.5),
                        scan(V, 44.0),
                    ]
                } else {
                    vec![
                        tone(SYNC, 9.0),
                        tone(BLACK, 3.0),
                        scan(Y, 88.0),
                        tone(2300.0, 4.5),
                        tone(1900.0, 1.5),
                        scan(U, 44.0),
                    ]
                }
            }
            Family::Robot72 => vec![
                tone(SYNC, 9.0),
                tone(BLACK, 3.0),
                scan(Y, 138.0),
                tone(BLACK, 4.5),
                tone(1900.0, 1.5),
                scan(V, 69.0),
                tone(2300.0, 4.5),
                tone(BLACK, 1.5),
                scan(U, 69.0),
            ],
        }
    }

    /// Sent once before the first period (Scottie's starting sync).
    pub fn first(&self) -> Vec<Seg> {
        match self.family {
            Family::Scottie { .. } => vec![tone(SYNC, 9.0)],
            _ => vec![],
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn mk(
    id: &'static str,
    name: &'static str,
    vis: u32,
    width: usize,
    height: usize,
    color: Color,
    lines_per: usize,
    family: Family,
    send: bool,
) -> Mode {
    let (sync_at_ms, sync_ms) = match family {
        Family::Martin { .. } => (0.0, 4.862),
        Family::Scottie { scan_ms } => (1.5 + scan_ms + 1.5 + scan_ms, 9.0),
        Family::Pd { .. } => (0.0, 20.0),
        Family::Robot36 | Family::Robot72 => (0.0, 9.0),
    };
    Mode {
        id,
        name,
        vis,
        width,
        height,
        color,
        lines_per,
        sync_at_ms,
        sync_ms,
        send,
        family,
    }
}

fn martin(id: &'static str, name: &'static str, vis: u32, scan_ms: f64) -> Mode {
    mk(
        id,
        name,
        vis,
        320,
        256,
        Color::Rgb,
        1,
        Family::Martin { scan_ms },
        true,
    )
}
fn scottie(id: &'static str, name: &'static str, vis: u32, scan_ms: f64, send: bool) -> Mode {
    mk(
        id,
        name,
        vis,
        320,
        256,
        Color::Rgb,
        1,
        Family::Scottie { scan_ms },
        send,
    )
}
fn pd(
    id: &'static str,
    name: &'static str,
    vis: u32,
    width: usize,
    height: usize,
    scan_ms: f64,
    send: bool,
) -> Mode {
    mk(
        id,
        name,
        vis,
        width,
        height,
        Color::Yuv,
        2,
        Family::Pd { scan_ms },
        send,
    )
}

static TABLE: LazyLock<Vec<Mode>> = LazyLock::new(|| {
    vec![
        mk(
            "R36",
            "Robot 36",
            8,
            320,
            240,
            Color::Yuv,
            1,
            Family::Robot36,
            true,
        ),
        mk(
            "R72",
            "Robot 72",
            12,
            320,
            240,
            Color::Yuv,
            1,
            Family::Robot72,
            true,
        ),
        martin("M1", "Martin 1", 44, 146.432),
        martin("M2", "Martin 2", 40, 73.216),
        scottie("S1", "Scottie 1", 60, 138.24, true),
        scottie("S2", "Scottie 2", 56, 88.064, true),
        scottie("SDX", "Scottie DX", 76, 345.6, false),
        pd("PD50", "PD 50", 93, 320, 256, 91.52, true),
        pd("PD90", "PD 90", 99, 320, 256, 170.24, true),
        pd("PD120", "PD 120", 95, 640, 496, 121.6, true),
        pd("PD160", "PD 160", 98, 512, 400, 195.584, true),
        pd("PD180", "PD 180", 96, 640, 496, 183.04, true),
        pd("PD240", "PD 240", 97, 640, 496, 244.48, false),
        pd("PD290", "PD 290", 94, 800, 616, 228.8, false),
    ]
});

/// Every mode, in the order the pages list them.
pub fn modes() -> &'static [Mode] {
    &TABLE
}

/// A mode by id (any case).
pub fn mode_by_id(id: &str) -> Option<&'static Mode> {
    TABLE
        .iter()
        .find(|m| m.id.to_uppercase() == id.to_uppercase())
}

/// A mode by its VIS code.
pub fn mode_by_vis(vis: u32) -> Option<&'static Mode> {
    TABLE.iter().find(|m| m.vis == vis)
}

/// Total milliseconds of a run of segments.
pub fn seg_ms(s: &[Seg]) -> f64 {
    s.iter().fold(0.0, |a, x| a + x.ms())
}
/// Line periods in the picture.
pub fn periods(m: &Mode) -> usize {
    m.height / m.lines_per
}
/// One period, in ms (the same for every period of a mode).
pub fn period_ms(m: &Mode) -> f64 {
    seg_ms(&m.layout(0))
}
/// The picture after the VIS code, in seconds.
pub fn image_seconds(m: &Mode) -> f64 {
    (seg_ms(&m.first()) + periods(m) as f64 * period_ms(m)) / 1000.0
}

/// The calibration header and VIS code (the paper's table): 7 bits LSB first, even parity, 1100 Hz = 1, 1300 Hz = 0.
pub fn header(vis: u32) -> Vec<Seg> {
    let bits: Vec<u32> = (0..7).map(|i| (vis >> i) & 1).collect();
    let parity = bits.iter().fold(0, |a, b| a ^ b);
    let mut out = vec![
        tone(1900.0, 300.0),
        tone(1200.0, 10.0),
        tone(1900.0, 300.0),
        tone(1200.0, 30.0),
    ];
    out.extend(
        bits.iter()
            .chain([&parity])
            .map(|&b| tone(if b == 1 { 1100.0 } else { 1300.0 }, 30.0)),
    );
    out.push(tone(1200.0, 30.0));
    out
}

/// The FSK ID after the picture, as QSSTV sends it (txfunctions.cpp, by DL3YAP) and MMSSTV reads it: 45.45 baud
/// (22 ms a bit), 6-bit symbols LSB first, 1900 Hz = 1, 2100 Hz = 0; 0x2A, each character minus 0x20, 0x01, then the
/// XOR of the characters. Only A-Z, 0-9 and / go out.
pub fn fsk_id(call: &str) -> Vec<Seg> {
    let chars: Vec<u32> = call
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '/')
        .take(10)
        .map(|c| c as u32 - 0x20)
        .collect();
    if chars.is_empty() {
        return vec![];
    }
    let sym = |v: u32| -> Vec<Seg> {
        (0..6)
            .map(|i| tone(if (v >> i) & 1 == 1 { 1900.0 } else { 2100.0 }, 22.0))
            .collect()
    };
    let sum = chars.iter().fold(0, |a, c| a ^ c) & 0x3f;
    let mut out = vec![tone(1500.0, 300.0), tone(2100.0, 100.0), tone(1900.0, 22.0)];
    out.extend(sym(0x2a));
    for &c in &chars {
        out.extend(sym(c));
    }
    out.extend(sym(0x01));
    out.extend(sym(sum));
    out.push(tone(1900.0, 100.0));
    out
}

// ── colour ───────────────────────────────────────────────────────────────────────────────────────────────────────
/// RGB (0-255) to Y, R-Y, B-Y scaled 0-255, the paper's Appendix B.
pub fn to_yuv(r: f64, g: f64, b: f64) -> [f64; 3] {
    [
        16.0 + 0.003906 * (65.738 * r + 129.057 * g + 25.064 * b),
        128.0 + 0.003906 * (112.439 * r - 94.154 * g - 18.285 * b),
        128.0 + 0.003906 * (-37.945 * r - 74.494 * g + 112.439 * b),
    ]
}
fn clip(v: f64) -> f64 {
    if v < 0.0 {
        0.0
    } else if v > 255.0 {
        255.0
    } else {
        crate::jsutil::round(v)
    }
}
/// Y, R-Y, B-Y back to RGB, the same appendix.
pub fn from_yuv(y: f64, ry: f64, by: f64) -> [f64; 3] {
    [
        clip(0.003906 * (298.082 * (y - 16.0) + 408.583 * (ry - 128.0))),
        clip(0.003906 * (298.082 * (y - 16.0) - 100.291 * (by - 128.0) - 208.12 * (ry - 128.0))),
        clip(0.003906 * (298.082 * (y - 16.0) + 516.411 * (by - 128.0))),
    ]
}
/// A level 0-255 as a frequency.
pub fn level_hz(v: f64) -> f64 {
    1500.0 + v * 3.1372549
}
/// A frequency as a level 0-255.
pub fn hz_level(hz: f64) -> f64 {
    clip((hz - 1500.0) / 3.1372549)
}
