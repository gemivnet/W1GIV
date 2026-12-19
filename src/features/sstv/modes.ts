// SSTV modes: the timings of JL Barber N7CXI, "Proposal for SSTV Mode Specifications" (the Dayton paper, 20 May 2000),
// which took Scottie, Martin and Robot from the Robot 1200C firmware and the PD modes from their author. Each mode is a
// run of line periods (sync to sync); a period is a list of tones and scans. The encoder plays them in order and the
// decoder reads the scans back at the same offsets, so one table serves both.
//
// Colour: Martin and Scottie send Green, Blue, Red (1500 Hz black to 2300 Hz white). Robot and PD send Y, R-Y, B-Y
// (Appendix B of the paper, ITU-R BT.601 scaling). Robot 36 sends R-Y on even lines and B-Y on odd ones, each the
// average of two lines; PD sends two lines a period: Y of the first, R-Y and B-Y averaged, Y of the second.

/** One tone of the period (a sync, porch or separator), or one scan of `width` pixels. */
export type Seg = { hz: number; ms: number } | { scan: Chan; ms: number };
/** R, G, B; Y of the period's line (Y) or of its first or second line (Y0, Y1 in PD); V = R-Y, U = B-Y. */
export type Chan = 'R' | 'G' | 'B' | 'Y' | 'Y0' | 'Y1' | 'V' | 'U';

export interface Mode {
  id: string;
  name: string;
  vis: number;
  width: number;
  height: number;
  color: 'rgb' | 'yuv';
  /** Lines a period carries: 2 in PD. */
  linesPer: 1 | 2;
  /** The period's segments; `p` is the period number from 0. */
  layout: (p: number) => Seg[];
  /** Sent once before the first period (Scottie's starting sync). */
  first: Seg[];
  /** Where the sync pulse starts inside a period, and how long it is. */
  syncAtMs: number;
  syncMs: number;
  /** Long modes are received but not sent: a full carrier for over three minutes. */
  send: boolean;
}

const SYNC = 1200, BLACK = 1500;
const tone = (hz: number, ms: number): Seg => ({ hz, ms });
const scan = (c: Chan, ms: number): Seg => ({ scan: c, ms });

function martin(id: string, name: string, vis: number, scanMs: number): Mode {
  const sep = 0.572;
  const segs: Seg[] = [tone(SYNC, 4.862), tone(BLACK, sep), scan('G', scanMs), tone(BLACK, sep), scan('B', scanMs), tone(BLACK, sep), scan('R', scanMs), tone(BLACK, sep)];
  return { id, name, vis, width: 320, height: 256, color: 'rgb', linesPer: 1, layout: () => segs, first: [], syncAtMs: 0, syncMs: 4.862, send: true };
}

function scottie(id: string, name: string, vis: number, scanMs: number, send: boolean): Mode {
  const segs: Seg[] = [tone(BLACK, 1.5), scan('G', scanMs), tone(BLACK, 1.5), scan('B', scanMs), tone(SYNC, 9), tone(BLACK, 1.5), scan('R', scanMs)];
  return { id, name, vis, width: 320, height: 256, color: 'rgb', linesPer: 1, layout: () => segs, first: [tone(SYNC, 9)], syncAtMs: 1.5 + scanMs + 1.5 + scanMs, syncMs: 9, send };
}

function pd(id: string, name: string, vis: number, width: number, height: number, scanMs: number, send: boolean): Mode {
  const segs: Seg[] = [tone(SYNC, 20), tone(BLACK, 2.08), scan('Y0', scanMs), scan('V', scanMs), scan('U', scanMs), scan('Y1', scanMs)];
  return { id, name, vis, width, height, color: 'yuv', linesPer: 2, layout: () => segs, first: [], syncAtMs: 0, syncMs: 20, send };
}

const robot36: Mode = {
  id: 'R36', name: 'Robot 36', vis: 8, width: 320, height: 240, color: 'yuv', linesPer: 1, first: [], syncAtMs: 0, syncMs: 9, send: true,
  layout: (p) => p % 2 === 0
    ? [tone(SYNC, 9), tone(BLACK, 3), scan('Y', 88), tone(BLACK, 4.5), tone(1900, 1.5), scan('V', 44)]
    : [tone(SYNC, 9), tone(BLACK, 3), scan('Y', 88), tone(2300, 4.5), tone(1900, 1.5), scan('U', 44)],
};

const robot72Segs: Seg[] = [tone(SYNC, 9), tone(BLACK, 3), scan('Y', 138), tone(BLACK, 4.5), tone(1900, 1.5), scan('V', 69), tone(2300, 4.5), tone(BLACK, 1.5), scan('U', 69)];
const robot72: Mode = { id: 'R72', name: 'Robot 72', vis: 12, width: 320, height: 240, color: 'yuv', linesPer: 1, layout: () => robot72Segs, first: [], syncAtMs: 0, syncMs: 9, send: true };

export const MODES: Mode[] = [
  robot36, robot72,
  martin('M1', 'Martin 1', 44, 146.432), martin('M2', 'Martin 2', 40, 73.216),
  scottie('S1', 'Scottie 1', 60, 138.24, true), scottie('S2', 'Scottie 2', 56, 88.064, true), scottie('SDX', 'Scottie DX', 76, 345.6, false),
  pd('PD50', 'PD 50', 93, 320, 256, 91.52, true), pd('PD90', 'PD 90', 99, 320, 256, 170.24, true), pd('PD120', 'PD 120', 95, 640, 496, 121.6, true),
  pd('PD160', 'PD 160', 98, 512, 400, 195.584, true), pd('PD180', 'PD 180', 96, 640, 496, 183.04, true),
  pd('PD240', 'PD 240', 97, 640, 496, 244.48, false), pd('PD290', 'PD 290', 94, 800, 616, 228.8, false),
];

export const modeById = (id: string): Mode | undefined => MODES.find((m) => m.id.toUpperCase() === id.toUpperCase());
export const modeByVis = (vis: number): Mode | undefined => MODES.find((m) => m.vis === vis);

export const segMs = (s: Seg[]) => s.reduce((a, x) => a + x.ms, 0);
/** Line periods in the picture. */
export const periods = (m: Mode) => m.height / m.linesPer;
/** One period, in ms (the same for every period of a mode). */
export const periodMs = (m: Mode) => segMs(m.layout(0));
/** The picture after the VIS code, in seconds. */
export const imageSeconds = (m: Mode) => (segMs(m.first) + periods(m) * periodMs(m)) / 1000;

/** The calibration header and VIS code (the paper's table): 7 bits LSB first, even parity, 1100 Hz = 1, 1300 Hz = 0. */
export function header(vis: number): Seg[] {
  const bits = Array.from({ length: 7 }, (_, i) => (vis >> i) & 1);
  const parity = bits.reduce((a, b) => a ^ b, 0);
  return [tone(1900, 300), tone(1200, 10), tone(1900, 300), tone(1200, 30), ...[...bits, parity].map((b) => tone(b ? 1100 : 1300, 30)), tone(1200, 30)];
}

/**
 * The FSK ID after the picture, as QSSTV sends it (txfunctions.cpp, by DL3YAP) and MMSSTV reads it: 45.45 baud
 * (22 ms a bit), 6-bit symbols LSB first, 1900 Hz = 1, 2100 Hz = 0; 0x2A, each character minus 0x20, 0x01, then the
 * XOR of the characters. Only A-Z, 0-9 and / go out.
 */
export function fskId(call: string): Seg[] {
  const chars = [...call.toUpperCase()].filter((c) => /[A-Z0-9/]/.test(c)).slice(0, 10).map((c) => c.charCodeAt(0) - 0x20);
  if (!chars.length) return [];
  const sym = (v: number) => Array.from({ length: 6 }, (_, i) => tone((v >> i) & 1 ? 1900 : 2100, 22));
  const sum = chars.reduce((a, c) => a ^ c, 0) & 0x3f;
  return [tone(1500, 300), tone(2100, 100), tone(1900, 22), ...sym(0x2a), ...chars.flatMap(sym), ...sym(0x01), ...sym(sum), tone(1900, 100)];
}

// ── colour ────────────────────────────────────────────────────────────────────────────────────────────────────────
/** RGB (0-255) to Y, R-Y, B-Y scaled 0-255, the paper's Appendix B. */
export function toYuv(r: number, g: number, b: number): [number, number, number] {
  return [
    16 + 0.003906 * (65.738 * r + 129.057 * g + 25.064 * b),
    128 + 0.003906 * (112.439 * r - 94.154 * g - 18.285 * b),
    128 + 0.003906 * (-37.945 * r - 74.494 * g + 112.439 * b),
  ];
}
const clip = (v: number) => (v < 0 ? 0 : v > 255 ? 255 : Math.round(v));
/** Y, R-Y, B-Y back to RGB, the same appendix. */
export function fromYuv(y: number, ry: number, by: number): [number, number, number] {
  return [
    clip(0.003906 * (298.082 * (y - 16) + 408.583 * (ry - 128))),
    clip(0.003906 * (298.082 * (y - 16) - 100.291 * (by - 128) - 208.12 * (ry - 128))),
    clip(0.003906 * (298.082 * (y - 16) + 516.411 * (by - 128))),
  ];
}
/** A level 0-255 as a frequency, and back. */
export const levelHz = (v: number) => 1500 + v * 3.1372549;
export const hzLevel = (hz: number) => clip((hz - 1500) / 3.1372549);
