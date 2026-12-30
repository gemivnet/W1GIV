// SSTV receive: the radio's audio (mono, RATE) in, pictures out. Steps, each on the frequency of the audio:
//   demodulate  mix down around 1900 Hz, low-pass, and take the frequency from the phase step of each sample
//   header      the calibration header and VIS code (the Dayton paper's table), read on 1 ms averages; the leader's
//               own frequency gives the mistuning, which every later level is read against
//   picture     each line period at its nominal time first (the picture shows as it comes in); every sync pulse found
//               is kept, and at the end a straight-line fit of where they were gives the true line rate, so the
//               finished picture is drawn again without the slant a sound card's clock error makes
//   FSK ID      up to 3 s after the picture: the sender's call, when its program sends one (QSSTV, MMSSTV)
// Pictures that lose their sync for 8 s in a row end early and are kept if they reached a fifth of their lines.
import { fromYuv, hzLevel, modeByVis, periodMs, periods, segMs, type Chan, type Mode } from './modes.js';

export const RATE = 12_000;
const MS = RATE / 1000;

/** A picture in progress or done. */
export interface Picture {
  mode: Mode;
  /** Sample number (from the decoder's start) where the picture's first period begins. */
  start: number;
  /** Mistuning in Hz: the leader's frequency minus 1900. */
  shift: number;
  /** RGB, width x height x 3. */
  rgb: Uint8Array;
  /** Lines drawn so far. */
  lines: number;
  /** Sync pulses found / looked for, the last time it was drawn. */
  syncs: { found: number; looked: number };
  /** Line period after the slant fit, in samples (nominal until the end). */
  periodSamples: number;
  done: boolean;
  /** Ended before its last line (lost). */
  partial: boolean;
  /** The FSK ID, when one came. */
  call: string | null;
}

export interface DecoderEvents {
  /** A VIS code was read and a picture starts. */
  start?: (p: Picture) => void;
  /** More lines are drawn. */
  progress?: (p: Picture) => void;
  /** The picture is finished (slant fitted); `call` may still arrive in `id`. */
  done?: (p: Picture) => void;
  /** The FSK ID after a finished picture. */
  id?: (p: Picture, call: string) => void;
}

// ── demodulator ────────────────────────────────────────────────────────────────────────────────────────────────────
const FC = 1900;
function lowpass(cutHz: number, taps: number): Float32Array {
  const h = new Float32Array(taps), m = (taps - 1) / 2, fc = cutHz / RATE;
  let sum = 0;
  for (let i = 0; i < taps; i++) {
    const x = i - m, sinc = x === 0 ? 2 * fc : Math.sin(2 * Math.PI * fc * x) / (Math.PI * x);
    h[i] = sinc * (0.54 - 0.46 * Math.cos((2 * Math.PI * i) / (taps - 1)));
    sum += h[i]!;
  }
  for (let i = 0; i < taps; i++) h[i]! /= sum;
  return h;
}
const LP = lowpass(1300, 41);

/** Frequency and amplitude of every sample, in order; keeps its filter state between calls. */
export class Demod {
  private iq: Float32Array = new Float32Array(LP.length * 2);
  private pos = 0;
  private n = 0;
  private prevI = 0;
  private prevQ = 0;
  push(pcm: ArrayLike<number>): { freq: Float32Array; amp: Float32Array } {
    const freq = new Float32Array(pcm.length), amp = new Float32Array(pcm.length), L = LP.length;
    const w = (2 * Math.PI * FC) / RATE;
    for (let k = 0; k < pcm.length; k++) {
      const x = pcm[k]! / 32768, ph = w * this.n++;
      this.iq[this.pos * 2] = x * Math.cos(ph);
      this.iq[this.pos * 2 + 1] = -x * Math.sin(ph);
      this.pos = (this.pos + 1) % L;
      let i = 0, q = 0;
      for (let j = 0; j < L; j++) { const at = (this.pos + j) % L; i += LP[j]! * this.iq[at * 2]!; q += LP[j]! * this.iq[at * 2 + 1]!; }
      const d = Math.atan2(q * this.prevI - i * this.prevQ, i * this.prevI + q * this.prevQ);
      this.prevI = i; this.prevQ = q;
      freq[k] = FC + (d * RATE) / (2 * Math.PI);
      amp[k] = Math.hypot(i, q);
      if (this.n > 1e9) this.n = 0;
    }
    return { freq, amp };
  }
}

// ── the decoder ────────────────────────────────────────────────────────────────────────────────────────────────────
const KEEP_IDLE = 2 * RATE; // samples kept while waiting for a header
const LOST_MS = 8000;
const MIN_SHARE = 0.2;

const median = (a: ArrayLike<number>, from: number, to: number) => {
  const xs = Array.prototype.slice.call(a, Math.max(0, from), Math.max(0, to)) as number[];
  if (!xs.length) return NaN;
  xs.sort((x, y) => x - y);
  return xs[xs.length >> 1]!;
};

export class Decoder {
  private demod = new Demod();
  /** Frequency of every sample since `base` (the decoder's sample number of freq[0]). */
  private buf = new Float32Array(RATE * 8);
  private flen = 0;
  private base = 0;
  /** 1 ms averages since `msBase` (ms number). */
  private ms: number[] = [];
  private msBase = 0;
  private total = 0; // samples pushed
  private pic: Picture | null = null;
  /** Sync positions found (absolute sample numbers), by period. */
  private syncAt: (number | null)[] = [];
  private lastSync = 0;
  /** After a finished picture: where to look for the FSK ID, and until when. */
  private idFrom: { pic: Picture; at: number; until: number } | null = null;
  private drawnPeriods = 0;

  constructor(private ev: DecoderEvents = {}) {}

  /** The frequency at index i of the buffer (i = sample number - base), or undefined outside it. */
  private f(i: number): number | undefined { return i >= 0 && i < this.flen ? this.buf[i] : undefined; }

  get current(): Picture | null { return this.pic; }

  /** Forget everything (our own transmission, a band change). */
  reset(): void {
    if (this.pic && !this.pic.done) this.finish(true);
    this.flen = 0; this.base = this.total; this.ms = []; this.msBase = Math.floor(this.total / MS);
    this.pic = null; this.idFrom = null; this.syncAt = []; this.drawnPeriods = 0;
  }

  push(pcm: ArrayLike<number>): void {
    if (!pcm.length) return;
    const { freq } = this.demod.push(pcm);
    if (this.flen + freq.length > this.buf.length) {
      const grown = new Float32Array(Math.max(this.buf.length * 2, this.flen + freq.length));
      grown.set(this.buf.subarray(0, this.flen)); this.buf = grown;
    }
    this.buf.set(freq, this.flen); this.flen += freq.length;
    this.total += pcm.length;
    // 1 ms averages
    while ((this.msBase + this.ms.length + 1) * MS <= this.total) {
      const at = (this.msBase + this.ms.length) * MS - this.base;
      let s = 0; for (let i = 0; i < MS; i++) s += this.f(at + i) ?? 0;
      this.ms.push(s / MS);
    }
    if (this.pic && !this.pic.done) this.draw(false);
    else {
      if (this.idFrom) this.lookForId();
      this.lookForHeader();
    }
    this.trim();
  }

  private trim(): void {
    // waiting: keep the last 2 s; drawing: keep from the picture's start
    const keepFrom = this.pic && !this.pic.done ? this.pic.start - RATE : this.idFrom ? this.idFrom.at - RATE : this.total - KEEP_IDLE;
    const cut = Math.max(0, Math.floor(keepFrom - this.base));
    if (cut > RATE) { this.buf.copyWithin(0, cut, this.flen); this.flen -= cut; this.base += cut; }
    const msCut = Math.floor(keepFrom / MS) - this.msBase;
    if (msCut > 1000) { this.ms.splice(0, msCut); this.msBase += msCut; }
  }

  // ── header ──
  private headerFrom = 0; // ms already searched
  private lookForHeader(): void {
    const ms = this.ms, last = this.msBase + ms.length;
    // the header's start bit begins at k; it needs 300 ms of leader before and 300 ms after
    for (let k = Math.max(this.headerFrom, this.msBase + 300); k + 300 <= last; k++) {
      this.headerFrom = k + 1;
      const v = this.readHeader(k);
      if (!v) continue;
      const mode = modeByVis(v.vis);
      if (!mode) continue;
      // refine the edge to the sample: where the frequency crosses between the leader and the start bit
      const mid = 1550 + v.shift;
      let edge = k * MS;
      // (the windows above let k pass up to 15 ms either side of the edge; the break 300 ms earlier is far enough away)
      for (let s = (k - 15) * MS; s < (k + 20) * MS; s++) {
        const a = this.f(s - this.base), b = this.f(s + 1 - this.base);
        if (a !== undefined && b !== undefined && a > mid && b <= mid) { edge = s + 1; break; }
      }
      this.begin(mode, edge + 300 * MS, v.shift);
      return;
    }
  }

  /** The VIS code whose start bit begins at ms `k`, or null. */
  private readHeader(k: number): { vis: number; shift: number } | null {
    const at = (m: number) => this.ms[m - this.msBase]!;
    const win = (from: number, to: number) => median(this.ms, from - this.msBase, to - this.msBase);
    const lead = win(k - 250, k - 10);
    if (!(lead > 1650 && lead < 2150)) return null;
    // a steady leader: most of it close to its median
    let near = 0; for (let m = k - 250; m < k - 10; m++) if (Math.abs(at(m) - lead) < 50) near++;
    if (near < 240 * 0.7) return null;
    const shift = lead - 1900, ok = (v: number, hz: number) => Math.abs(v - (hz + shift)) < 65;
    if (!ok(win(k + 5, k + 25), 1200) || !ok(win(k + 275, k + 295), 1200)) return null;
    let vis = 0, ones = 0;
    for (let b = 0; b < 8; b++) {
      const v = win(k + 30 + b * 30 + 6, k + 30 + b * 30 + 24);
      if (ok(v, 1100)) { if (b < 7) vis |= 1 << b; ones++; } else if (!ok(v, 1300)) return null;
    }
    if (ones % 2) return null;
    return { vis, shift };
  }

  // ── picture ──
  private begin(mode: Mode, start: number, shift: number): void {
    this.idFrom = null;
    this.pic = {
      mode, start, shift, rgb: new Uint8Array(mode.width * mode.height * 3), lines: 0, syncs: { found: 0, looked: 0 },
      periodSamples: periodMs(mode) * MS, done: false, partial: false, call: null,
    };
    this.syncAt = []; this.drawnPeriods = 0; this.lastSync = start;
    this.ev.start?.(this.pic);
  }

  /** Where period p begins (sample number), on the nominal rate or the fitted one. */
  private periodStart(p: number, fit?: { a: number; b: number }): number {
    const pic = this.pic!, first = segMs(pic.mode.first) * MS;
    return fit ? fit.a + fit.b * p : pic.start + first + p * pic.periodSamples;
  }

  private draw(final: boolean): void {
    const pic = this.pic!, m = pic.mode, P = periods(m), end = this.base + this.flen;
    const per = pic.periodSamples;
    // find syncs for periods whose sync has arrived
    // each sync is looked for where the line rate fitted so far puts it: a sound card off by 0.05% drifts 20 ms over
    // a Scottie 1 picture, more than the search window
    let fit = this.fit(false);
    for (let p = this.syncAt.length; p < P; p++) {
      const expect = (fit ? fit.a + fit.b * p : this.periodStart(p)) + m.syncAtMs * MS;
      if (expect + m.syncMs * MS + 6 * MS > end) break;
      this.syncAt.push(this.findSync(expect, m.syncMs * MS, pic.shift));
      if (this.syncAt[p] !== null) { this.lastSync = this.syncAt[p]!; if (p % 8 === 0 || !fit) fit = this.fit(false); }
    }
    // draw periods whose data has arrived, at the nominal rate corrected by the syncs so far
    fit = this.fit(false);
    let p = this.drawnPeriods;
    for (; p < P; p++) {
      const s = fit ? fit.a + fit.b * p : this.periodStart(p);
      if (s + per > end) break;
      this.drawPeriod(p, s);
    }
    if (p > this.drawnPeriods) { this.drawnPeriods = p; pic.lines = Math.min(m.height, p * m.linesPer); this.ev.progress?.(pic); }
    const lost = end - this.lastSync > LOST_MS * MS && end - pic.start > LOST_MS * MS;
    if (p >= P || lost || final) this.finish(lost || p < P);
  }

  /**
   * The best match for a sync pulse near `expect`: the start of `len` samples at 1200 Hz with no 1200 Hz right after
   * (Martin's first sync follows the VIS stop bit, also 1200 Hz, with nothing between), the closest to `expect` of
   * equal ones; or null.
   */
  private findSync(expect: number, len0: number, shift: number): number | null {
    const len = Math.round(len0), span = Math.round(6 * MS), after = Math.round(MS / 2), target = 1200 + shift;
    let best = -Infinity, bestAt = 0;
    const from = Math.round(expect - span) - this.base, to = Math.round(expect + span) - this.base;
    const hit = (i: number) => { const f = this.f(i); return f !== undefined && Math.abs(f - target) < 120 ? 1 : 0; };
    let cnt = 0, tail = 0;
    for (let i = from; i < from + len; i++) cnt += hit(i);
    for (let i = from + len; i < from + len + after; i++) tail += hit(i);
    const mid = Math.round(expect) - this.base;
    for (let i = from; i <= to; i++) {
      const score = cnt - 2 * tail;
      if (score > best || (score === best && Math.abs(i - mid) < Math.abs(bestAt - mid))) { best = score; bestAt = i; }
      cnt += hit(i + len) - hit(i);
      tail += hit(i + len + after) - hit(i + len);
    }
    return best >= len * 0.6 ? bestAt + this.base : null;
  }

  /** Straight line through the syncs found: period start = a + b * p. Null with too few. */
  private fit(final: boolean): { a: number; b: number } | null {
    const pic = this.pic!, m = pic.mode, nominal = pic.periodSamples;
    let pts: [number, number][] = [];
    this.syncAt.forEach((s, p) => { if (s !== null) pts.push([p, s - m.syncAtMs * MS]); });
    if (pts.length < (final ? 10 : 6)) return null;
    let a = 0, b = nominal;
    for (let round = 0; round < 4; round++) {
      const n = pts.length, sx = pts.reduce((x, q) => x + q[0], 0), sy = pts.reduce((x, q) => x + q[1], 0);
      const sxx = pts.reduce((x, q) => x + q[0] * q[0], 0), sxy = pts.reduce((x, q) => x + q[0] * q[1], 0);
      const den = n * sxx - sx * sx;
      if (den <= 0) return null;
      b = (n * sxy - sx * sy) / den; a = (sy - b * sx) / n;
      // drop syncs more than 2 ms off the line (noise that looked like a sync), then fit again
      const keep = pts.filter(([p, s]) => Math.abs(s - (a + b * p)) < 2 * MS);
      if (keep.length === pts.length || keep.length < 6) break;
      pts = keep;
    }
    // a sound card is off by well under 1%; more means the fit went wrong
    if (Math.abs(b - nominal) > nominal * 0.01) return null;
    return { a, b };
  }

  private level(from: number, to: number, shift: number): number {
    const i0 = Math.floor(from) - this.base, i1 = Math.max(i0 + 1, Math.ceil(to) - this.base);
    let s = 0, n = 0;
    for (let i = i0; i < i1; i++) { const f = this.f(i); if (f !== undefined) { s += f; n++; } }
    return n ? hzLevel(s / n - shift) : 0;
  }

  private chan = new Map<string, Float32Array>();
  private drawPeriod(p: number, start: number): void {
    const pic = this.pic!, m = pic.mode, w = m.width;
    let off = 0;
    const got: Partial<Record<Chan, Float32Array>> = {};
    for (const s of m.layout(p)) {
      if ('scan' in s) {
        const row = new Float32Array(w), px = (s.ms * MS) / w;
        for (let x = 0; x < w; x++) row[x] = this.level(start + off * MS + x * px, start + off * MS + (x + 1) * px, pic.shift);
        got[s.scan] = row;
      }
      off += s.ms;
    }
    const y0 = p * m.linesPer, put = (y: number, x: number, r: number, g: number, b: number) => {
      if (y < 0 || y >= m.height) return;
      const i = (y * w + x) * 3; pic.rgb[i] = r; pic.rgb[i + 1] = g; pic.rgb[i + 2] = b;
    };
    if (m.color === 'rgb') {
      for (let x = 0; x < w; x++) put(y0, x, got.R![x]!, got.G![x]!, got.B![x]!);
      return;
    }
    if (m.linesPer === 2) {
      for (let x = 0; x < w; x++) {
        put(y0, x, ...fromYuv(got.Y0![x]!, got.V![x]!, got.U![x]!));
        put(y0 + 1, x, ...fromYuv(got.Y1![x]!, got.V![x]!, got.U![x]!));
      }
      return;
    }
    // Robot: keep each line's Y and the chroma it carried; Robot 36 pairs line 2n (R-Y) with 2n+1 (B-Y)
    this.chan.set(`Y${y0}`, got.Y!);
    if (got.V) this.chan.set(`V${y0}`, got.V);
    if (got.U) this.chan.set(`U${y0}`, got.U);
    const lines = m.id === 'R36' ? (y0 % 2 ? [y0 - 1, y0] : [y0]) : [y0];
    for (const y of lines) {
      const pair = y - (y % 2), Y = this.chan.get(`Y${y}`);
      const V = this.chan.get(`V${m.id === 'R36' ? pair : y}`), U = this.chan.get(`U${m.id === 'R36' ? pair + 1 : y}`);
      if (!Y) continue;
      for (let x = 0; x < w; x++) put(y, x, ...fromYuv(Y[x]!, V?.[x] ?? 128, U?.[x] ?? 128));
    }
    if (m.id === 'R36' && y0 % 2 === 0) this.chan.delete(`Y${y0 - 2}`);
  }

  private finish(partial: boolean): void {
    const pic = this.pic!, m = pic.mode;
    // draw again on the fitted line rate: no slant
    const fit = this.fit(true);
    if (fit) {
      pic.periodSamples = fit.b;
      this.chan.clear();
      for (let p = 0; p < this.drawnPeriods; p++) this.drawPeriod(p, fit.a + fit.b * p);
    }
    pic.syncs = { found: this.syncAt.filter((s) => s !== null).length, looked: this.syncAt.length };
    // a picture that ended early stops at its last line with a sync: what came after was noise
    if (partial) {
      let last = -1;
      this.syncAt.forEach((x, p) => { if (x !== null) last = p; });
      pic.lines = Math.min(pic.lines, (last + 1) * m.linesPer);
      this.drawnPeriods = Math.min(this.drawnPeriods, last + 1);
    }
    pic.done = true;
    pic.partial = partial;
    const keep = pic.lines >= m.height * MIN_SHARE;
    const endAt = fit ? fit.a + fit.b * this.drawnPeriods : this.periodStart(this.drawnPeriods);
    this.headerFrom = Math.ceil(endAt / MS);
    if (keep) {
      this.ev.done?.(pic);
      if (!partial) this.idFrom = { pic, at: Math.round(endAt), until: Math.round(endAt + 3 * RATE) };
    }
    this.chan.clear();
  }

  // ── FSK ID ──
  private lookForId(): void {
    const f = this.idFrom!, end = this.base + this.flen, shift = f.pic.shift;
    const ms = this.ms, m0 = this.msBase;
    // a run of at least 60 ms near 2100 Hz, then 1900 Hz within 3 ms (the 1 ms average that holds the edge is in
    // between): the edge the bits count from
    let run = 0, runEnd = -10;
    for (let k = Math.ceil(f.at / MS); k * MS < Math.min(end, f.until); k++) {
      const i = k - m0;
      if (i < 0 || i >= ms.length) continue;
      const v = ms[i]!;
      if (Math.abs(v - (2100 + shift)) < 80) { run++; runEnd = k; continue; }
      if (!(Math.abs(v - (1900 + shift)) < 60 && run >= 60 && k - runEnd <= 3)) { if (k - runEnd > 3) run = 0; continue; }
      let edge = k * MS;
      for (let s = (runEnd - 1) * MS; s < (k + 1) * MS; s++) {
        const a = this.f(s - this.base), b = this.f(s + 1 - this.base);
        if (a !== undefined && b !== undefined && a > 2000 + shift && b <= 2000 + shift) { edge = s + 1; break; }
      }
      const call = this.readId(edge, shift, end);
      if (call === undefined) return; // not all here yet
      if (call) { f.pic.call = call; this.ev.id?.(f.pic, call); }
      this.idFrom = null;
      return;
    }
    if (end >= f.until) this.idFrom = null;
  }

  /** The call after the edge, '' when the bits do not make one, undefined when they have not all arrived. */
  private readId(edge: number, shift: number, end: number): string | undefined {
    const bit = (n: number): number | undefined => {
      const c = edge + 22 * MS * (n + 1) + 11 * MS; // the start bit takes the first 22 ms
      if (c + 8 * MS > end) return undefined;
      let s = 0, k = 0;
      for (let i = Math.round(c - 8 * MS); i < c + 8 * MS; i++) { const v = this.f(i - this.base); if (v !== undefined) { s += v; k++; } }
      return k && s / k < 2000 + shift ? 1 : 0;
    };
    const sym = (j: number): number | undefined => {
      let v = 0;
      for (let b = 0; b < 6; b++) { const x = bit(j * 6 + b); if (x === undefined) return undefined; v |= x << b; }
      return v;
    };
    const first = sym(0);
    if (first === undefined) return undefined;
    if (first !== 0x2a) return '';
    let text = '', sum = 0;
    for (let j = 1; j <= 12; j++) {
      const v = sym(j);
      if (v === undefined) return undefined;
      if (v === 0x01) {
        const check = sym(j + 1);
        if (check === undefined) return undefined;
        // a call sign has a letter and a digit
        return check === (sum & 0x3f) && /^(?=.*[A-Z])(?=.*[0-9])[A-Z0-9/]{3,10}$/.test(text) ? text : '';
      }
      sum ^= v;
      text += String.fromCharCode(v + 0x20);
    }
    return '';
  }

  /** Samples pushed so far. */
  get samples(): number { return this.total; }
  /** The frequency track (for tests). */
  get debugFreq(): { base: number; freq: Float32Array } { return { base: this.base, freq: this.buf.subarray(0, this.flen) }; }
  get debugMs(): { base: number; ms: number[] } { return { base: this.msBase, ms: this.ms }; }
}

export { median };
