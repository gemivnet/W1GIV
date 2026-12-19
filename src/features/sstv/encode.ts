// A picture as SSTV audio: the calibration header and VIS code, the mode's line periods, then the FSK ID with our call.
// One continuous-phase tone generator, and the time kept as a fraction so a 2-minute picture ends where the mode says
// to the sample (rounding each pixel would drift by whole lines).
import { fromYuv, fskId, header, levelHz, periods, toYuv, type Chan, type Mode, type Seg } from './modes.js';

export const RATE = 12_000;

/** An RGB picture, 3 bytes a pixel, row by row. */
export interface Rgb { width: number; height: number; data: Uint8Array }

class Tones {
  private phase = 0;
  private t = 0; // seconds asked for so far
  private n = 0; // samples written
  readonly out: Int16Array;
  constructor(seconds: number, readonly rate = RATE, private amp = 0.9, private shift = 0) { this.out = new Int16Array(Math.ceil(seconds * rate) + rate); }
  /** `ms` of a tone at `hz`. */
  tone(hz: number, ms: number): void {
    this.t += ms / 1000;
    const end = Math.round(this.t * this.rate), step = (2 * Math.PI * (hz + this.shift)) / this.rate;
    for (; this.n < end; this.n++) { this.out[this.n] = Math.round(Math.sin(this.phase) * this.amp * 32767); this.phase += step; }
    if (this.phase > 1e6) this.phase %= 2 * Math.PI;
  }
  /** A scan: `levels` (0-255) spread evenly over `ms`. */
  scan(levels: ArrayLike<number>, ms: number): void {
    const w = levels.length;
    for (let i = 0; i < w; i++) this.tone(levelHz(levels[i]!), ms / w);
  }
  silence(ms: number): void {
    this.t += ms / 1000;
    const end = Math.round(this.t * this.rate);
    for (; this.n < end; this.n++) this.out[this.n] = 0;
  }
  done(): Int16Array { return this.out.slice(0, this.n); }
}

/** One scan's levels for period `p`: a colour of one line, or for Robot and PD the chroma averaged over two lines. */
function levels(m: Mode, img: Rgb, yuv: Float32Array | null, p: number, c: Chan): Float32Array {
  const w = m.width, out = new Float32Array(w);
  const px = (x: number, y: number, k: number) => img.data[(Math.min(y, m.height - 1) * w + x) * 3 + k]!;
  const yv = (x: number, y: number, k: number) => yuv![(Math.min(y, m.height - 1) * w + x) * 3 + k]!;
  // the lines this period stands for
  const y0 = p * m.linesPer;
  // Robot 36 pairs line 2n (R-Y) with 2n+1 (B-Y); both average the pair
  const pair = m.id === 'R36' ? y0 - (y0 % 2) : y0;
  for (let x = 0; x < w; x++) {
    switch (c) {
      case 'R': out[x] = px(x, y0, 0); break;
      case 'G': out[x] = px(x, y0, 1); break;
      case 'B': out[x] = px(x, y0, 2); break;
      case 'Y': case 'Y0': out[x] = yv(x, y0, 0); break;
      case 'Y1': out[x] = yv(x, y0 + 1, 0); break;
      case 'V': out[x] = m.id === 'R72' ? yv(x, y0, 1) : (yv(x, pair, 1) + yv(x, pair + 1, 1)) / 2; break;
      case 'U': out[x] = m.id === 'R72' ? yv(x, y0, 2) : (yv(x, pair, 2) + yv(x, pair + 1, 2)) / 2; break;
    }
  }
  return out;
}

function play(t: Tones, segs: Seg[], m: Mode, img: Rgb, yuv: Float32Array | null, p: number): void {
  for (const s of segs) {
    if ('hz' in s) t.tone(s.hz, s.ms);
    else t.scan(levels(m, img, yuv, p, s.scan), s.ms);
  }
}

/** The picture fitted to the mode's size (nearest pixel), so a card drawn for another size still goes out whole. */
export function fit(img: Rgb, w: number, h: number): Rgb {
  if (img.width === w && img.height === h) return img;
  const data = new Uint8Array(w * h * 3);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const sx = Math.min(img.width - 1, Math.floor((x * img.width) / w)), sy = Math.min(img.height - 1, Math.floor((y * img.height) / h));
    for (let k = 0; k < 3; k++) data[(y * w + x) * 3 + k] = img.data[(sy * img.width + sx) * 3 + k]!;
  }
  return { width: w, height: h, data };
}

/**
 * The whole transmission: `leadMs` of silence (the radio is keyed first), header and VIS, picture, FSK ID (when a call
 * is given). Mono 16-bit at RATE.
 */
export function encode(m: Mode, picture: Rgb, call = '', opts: { leadMs?: number; rate?: number; /** tests: a mistuned sender */ shiftHz?: number } = {}): Int16Array {
  const img = fit(picture, m.width, m.height);
  let yuv: Float32Array | null = null;
  if (m.color === 'yuv') {
    yuv = new Float32Array(m.width * m.height * 3);
    for (let i = 0; i < m.width * m.height; i++) {
      const [y, v, u] = toYuv(img.data[i * 3]!, img.data[i * 3 + 1]!, img.data[i * 3 + 2]!);
      yuv[i * 3] = y; yuv[i * 3 + 1] = v; yuv[i * 3 + 2] = u;
    }
  }
  const lead = opts.leadMs ?? 0;
  const t = new Tones(transmissionSeconds(m, call) + lead / 1000, opts.rate ?? RATE, 0.9, opts.shiftHz ?? 0);
  if (lead) t.silence(lead);
  for (const s of header(m.vis)) t.tone((s as { hz: number }).hz, s.ms);
  play(t, m.first, m, img, yuv, 0);
  for (let p = 0; p < periods(m); p++) play(t, m.layout(p), m, img, yuv, p);
  for (const s of fskId(call)) t.tone((s as { hz: number }).hz, s.ms);
  return t.done();
}

/** Seconds on the air: header, picture and FSK ID. */
export function transmissionSeconds(m: Mode, call = ''): number {
  const segs = [...header(m.vis), ...m.first, ...fskId(call)];
  let ms = segs.reduce((a, s) => a + s.ms, 0);
  for (let p = 0; p < periods(m); p++) ms += m.layout(p).reduce((a, s) => a + s.ms, 0);
  return ms / 1000;
}

/** PCM as a WAV file (mono 16-bit). */
export function wav(pcm: Int16Array, rate = RATE): Buffer {
  const b = Buffer.alloc(44 + pcm.length * 2);
  b.write('RIFF', 0); b.writeUInt32LE(36 + pcm.length * 2, 4); b.write('WAVE', 8); b.write('fmt ', 12);
  b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(rate, 24); b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write('data', 36); b.writeUInt32LE(pcm.length * 2, 40);
  Buffer.from(pcm.buffer, pcm.byteOffset, pcm.byteLength).copy(b, 44);
  return b;
}

export { fromYuv };
