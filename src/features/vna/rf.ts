// RF math for NanoVNA scans (a port of the desktop tool's rf.py): reflection coefficient -> SWR, return loss and
// impedance, SWR dips, band statistics, distance to fault, and the loss of a coax run with a mismatch at its end.
// Reflection coefficients are kept as parallel re/im arrays so a scan stores and travels as plain JSON.

export const C = 299_792_458;
export const FT_PER_M = 3.28084;

export interface Cx { re: number; im: number }
export interface CArr { re: number[]; im: number[] }

export const swrFromMag = (m: number): number => { const x = Math.min(Math.max(m, 0), 0.999); return (1 + x) / (1 - x); };
export const magFromSwr = (s: number): number => (s - 1) / (s + 1);
export const magFromRl = (rl: number): number => 10 ** (-rl / 20);
/** Return loss in dB, positive (bigger = better match). */
export const returnLoss = (m: number): number => -20 * Math.log10(Math.max(m, 1e-6));
export const mags = (g: CArr): number[] => g.re.map((r, i) => Math.hypot(r, g.im[i]!));

/** Z = z0 (1 + g) / (1 - g). */
export function impedance(re: number, im: number, z0 = 50): Cx {
  const den = (1 - re) ** 2 + im ** 2;
  if (den < 1e-12) return { re: Infinity, im: 0 };
  return { re: (z0 * (1 - re * re - im * im)) / den, im: (z0 * 2 * im) / den };
}
/** g = (z - z0) / (z + z0). */
export function gammaFromZ(r: number, x: number, z0 = 50): Cx {
  const ar = r - z0, br = r + z0, den = br * br + x * x;
  return { re: (ar * br + x * x) / den, im: (x * br - ar * x) / den };
}
/** The same reflection referred to another reference impedance (75 ohm TV coax). */
export function renormalize(g: CArr, z0: number, from = 50): CArr {
  if (z0 === from) return g;
  const re: number[] = [], im: number[] = [];
  for (let i = 0; i < g.re.length; i++) {
    const z = impedance(g.re[i]!, g.im[i]!, from);
    const n = Number.isFinite(z.re) ? gammaFromZ(z.re, z.im, z0) : { re: 1, im: 0 };
    re.push(n.re); im.push(n.im);
  }
  return { re, im };
}

/** np.interp: linear, clamped at both ends; xs ascending. */
export function interp(x: number, xs: number[], ys: number[]): number {
  const n = xs.length;
  if (n === 0) return NaN;
  if (x <= xs[0]!) return ys[0]!;
  if (x >= xs[n - 1]!) return ys[n - 1]!;
  let lo = 0, hi = n - 1;
  while (hi - lo > 1) { const m = (lo + hi) >> 1; if (xs[m]! <= x) lo = m; else hi = m; }
  const t = (x - xs[lo]!) / (xs[hi]! - xs[lo]! || 1);
  return ys[lo]! + t * (ys[hi]! - ys[lo]!);
}

/** Running median over `width` samples (made odd); unchanged below 3. */
export function smooth(y: number[], width: number): number[] {
  const w = Math.floor(width) | 1;
  if (w < 3 || y.length < w) return y.slice();
  const h = w >> 1, n = y.length, out: number[] = [];
  for (let i = 0; i < n; i++) {
    const win: number[] = [];
    for (let k = i - h; k <= i + h; k++) win.push(y[Math.min(n - 1, Math.max(0, k))]!);
    win.sort((a, b) => a - b);
    out.push(win[h]!);
  }
  return out;
}

/** [index, prominence] of the local maxima of y that stand out by at least minProminence. */
export function peaks(y: number[], minProminence: number, floor = -Infinity): [number, number][] {
  const n = y.length, out: [number, number][] = [];
  for (let i = 1; i < n - 1; i++) {
    if (!(y[i]! > y[i - 1]! && y[i]! >= y[i + 1]! && y[i]! > floor)) continue;
    let j = i - 1, left = y[i]!;
    while (j >= 0 && y[j]! <= y[i]!) { left = Math.min(left, y[j]!); j--; }
    let k = i + 1, right = y[i]!;
    while (k < n && y[k]! <= y[i]!) { right = Math.min(right, y[k]!); k++; }
    const prom = y[i]! - Math.max(left, right);
    if (prom >= minProminence) out.push([i, prom]);
  }
  return out;
}

export interface Dip { f: number; i: number; swr: number; rl: number; prominence: number; z?: Cx }

/** SWR dips (return-loss peaks): the strongest `maxCount`, sorted by frequency. */
export function findDips(f: number[], mag: number[], minProminenceDb = 3, maxCount = 4): Dip[] {
  const rl = mag.map(returnLoss), rs = smooth(rl, 3);
  const found: Dip[] = [];
  for (const [i, prom] of peaks(rs, minProminenceDb)) {
    const y0 = rs[i - 1]!, y1 = rs[i]!, y2 = rs[i + 1]!;
    const den = y0 - 2 * y1 + y2;
    const off = den ? Math.min(1, Math.max(-1, (0.5 * (y0 - y2)) / den)) : 0;
    found.push({ f: f[i]! + (off * (f[i + 1]! - f[i - 1]!)) / 2, i, swr: swrFromMag(mag[i]!), rl: rl[i]!, prominence: prom });
  }
  found.sort((a, b) => b.prominence - a.prominence);
  return found.slice(0, maxCount).sort((a, b) => a.f - b.f);
}

export interface BandStats {
  fBest: number; magBest: number; swrBest: number; swrWorst: number; magMid: number;
  swrLo: number; swrMid: number; swrHi: number; swrMedian: number; pctLe2: number;
}
export function bandStats(f: number[], mag: number[], lo: number, hi: number): BandStats | null {
  const idx: number[] = [];
  for (let i = 0; i < f.length; i++) if (f[i]! >= lo && f[i]! <= hi) idx.push(i);
  if (idx.length < 2) return null;
  let best = idx[0]!;
  for (const i of idx) if (mag[i]! < mag[best]!) best = i;
  const s = idx.map((i) => swrFromMag(mag[i]!));
  const sorted = [...s].sort((a, b) => a - b);
  const median = sorted.length % 2 ? sorted[sorted.length >> 1]! : (sorted[sorted.length / 2 - 1]! + sorted[sorted.length / 2]!) / 2;
  const at = (x: number) => interp(x, f, mag);
  return {
    fBest: f[best]!, magBest: mag[best]!, swrBest: swrFromMag(mag[best]!), swrWorst: Math.max(...s), magMid: at((lo + hi) / 2),
    swrLo: swrFromMag(at(lo)), swrMid: swrFromMag(at((lo + hi) / 2)), swrHi: swrFromMag(at(hi)),
    swrMedian: median, pctLe2: (100 * s.filter((v) => v <= 2).length) / s.length,
  };
}

/** The span around sample i where SWR stays at or below limit: [lo, hi, clippedLo, clippedHi], or null. */
export function spanBelow(f: number[], mag: number[], i: number, limitSwr: number): [number, number, boolean, boolean] | null {
  const lim = magFromSwr(limitSwr);
  if (mag[i]! > lim) return null;
  let a = i, b = i;
  while (a > 0 && mag[a - 1]! <= lim) a--;
  while (b < mag.length - 1 && mag[b + 1]! <= lim) b++;
  const cross = (inside: number, outside: number) => {
    const m0 = mag[inside]!, m1 = mag[outside]!;
    const t = m1 !== m0 ? (lim - m0) / (m1 - m0) : 0;
    return f[inside]! + t * (f[outside]! - f[inside]!);
  };
  return [a === 0 ? f[0]! : cross(a, a - 1), b === f.length - 1 ? f[f.length - 1]! : cross(b, b + 1), a === 0, b === f.length - 1];
}

// ---- distance to fault ---------------------------------------------------------------------------------------

function besselI0(x: number): number {
  let sum = 1, term = 1;
  for (let k = 1; k < 60; k++) { term *= (x / (2 * k)) ** 2; sum += term; if (term < 1e-12 * sum) break; }
  return sum;
}
export function kaiser(n: number, beta: number): number[] {
  if (n === 1) return [1];
  const d = besselI0(beta);
  return Array.from({ length: n }, (_, i) => { const r = (2 * i) / (n - 1) - 1; return besselI0(beta * Math.sqrt(Math.max(0, 1 - r * r))) / d; });
}
/** In-place radix-2 FFT; sign +1 = inverse direction (no 1/n scaling). */
export function fft(re: Float64Array, im: Float64Array, sign: 1 | -1): void {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) { [re[i], re[j]] = [re[j]!, re[i]!]; [im[i], im[j]] = [im[j]!, im[i]!]; }
  }
  for (let len = 2; len <= n; len <<= 1) {
    const ang = (sign * 2 * Math.PI) / len, wr = Math.cos(ang), wi = Math.sin(ang);
    for (let i = 0; i < n; i += len) {
      let cr = 1, ci = 0;
      for (let k = 0; k < len / 2; k++) {
        const a = i + k, b = a + len / 2;
        const tr = re[b]! * cr - im[b]! * ci, ti = re[b]! * ci + im[b]! * cr;
        re[b] = re[a]! - tr; im[b] = im[a]! - ti; re[a] = re[a]! + tr; im[a] = im[a]! + ti;
        const ncr = cr * wr - ci * wi; ci = cr * wi + ci * wr; cr = ncr;
      }
    }
  }
}

/**
 * Band-pass time-domain reflectometry: reflection level (dB) against one-way distance (m). A single reflection of
 * size |g| at distance d shows as a peak of 20 log10 |g| at d.
 */
export function distanceToFault(f: number[], g: CArr, vf: number, beta = 6, pad = 8): { d: number[]; db: number[] } {
  const n = f.length, df = (f[n - 1]! - f[0]!) / (n - 1);
  const w = kaiser(n, beta), wsum = w.reduce((a, b) => a + b, 0);
  const nfft = 1 << Math.ceil(Math.log2(n * pad));
  const re = new Float64Array(nfft), im = new Float64Array(nfft);
  for (let i = 0; i < n; i++) { re[i] = g.re[i]! * w[i]!; im[i] = g.im[i]! * w[i]!; }
  fft(re, im, 1);
  const d: number[] = [], db: number[] = [];
  for (let k = 0; k < nfft; k++) {
    d.push((k * C * vf) / (2 * nfft * df));
    db.push(20 * Math.log10(Math.max(Math.hypot(re[k]!, im[k]!) / wsum, 1e-6)));
  }
  return { d, db };
}
/** Distance (m) between two reflections that can just be told apart (Kaiser window, about 1.5 bins). */
export const dtfResolution = (f: number[], vf: number): number => (1.5 * C * vf) / (2 * (f[f.length - 1]! - f[0]!));
export function dtfPeaks(d: number[], db: number[], floorDb = -40, minProminence = 6, maxCount = 6): { d: number; db: number }[] {
  return peaks(db, minProminence, floorDb).sort((a, b) => db[b[0]]! - db[a[0]]!).slice(0, maxCount)
    .map(([i]) => ({ d: d[i]!, db: db[i]! })).sort((a, b) => a.d - b.d);
}

// ---- coax loss -----------------------------------------------------------------------------------------------

/** Typical matched loss, dB per 100 ft, from makers' datasheets (MHz, dB). Interpolated on log-log axes. */
export const COAX: Record<string, { label: string; z0: number; vf: number; loss: [number, number][] }> = {
  'RG-58': { label: 'RG-58', z0: 50, vf: 0.66, loss: [[1, 0.4], [10, 1.4], [50, 3.3], [100, 4.9], [400, 11.5], [1000, 21.5]] },
  // Belden 9258 datasheet (nominal); the figures used until 2026-12-15 were 20 to 60 % higher
  'RG-8X': { label: 'RG-8X', z0: 50, vf: 0.8, loss: [[1, 0.3], [10, 0.9], [50, 2.1], [100, 3.1], [200, 4.5], [400, 6.6], [700, 9.1], [900, 10.7], [1000, 11.2]] },
  'RG-213': { label: 'RG-213', z0: 50, vf: 0.66, loss: [[1, 0.2], [10, 0.6], [50, 1.6], [100, 2.2], [400, 4.7], [1000, 8.0]] },
  'LMR-240': { label: 'LMR-240', z0: 50, vf: 0.84, loss: [[1, 0.24], [30, 1.3], [50, 1.7], [150, 3.0], [450, 5.3], [900, 7.6], [1500, 9.9]] },
  'LMR-400': { label: 'LMR-400', z0: 50, vf: 0.85, loss: [[1, 0.12], [30, 0.7], [50, 0.9], [150, 1.5], [450, 2.7], [900, 3.9], [1500, 5.1]] },
  'RG-6': { label: 'RG-6 (75 ohm)', z0: 75, vf: 0.85, loss: [[1, 0.25], [10, 0.6], [50, 1.4], [100, 2.0], [400, 4.0], [1000, 6.6]] },
};
/** Matched loss of `lengthFt` of this coax at fMhz, dB. */
export function coaxLossDb(type: string, fMhz: number, lengthFt: number): number | null {
  const c = COAX[type];
  if (!c) return null;
  const lx = c.loss.map(([m]) => Math.log(m)), ly = c.loss.map(([, l]) => Math.log(l));
  const x = Math.log(fMhz);
  let y: number;
  if (x <= lx[0]!) y = ly[0]! + ((ly[1]! - ly[0]!) / (lx[1]! - lx[0]!)) * (x - lx[0]!);
  else if (x >= lx[lx.length - 1]!) { const n = lx.length; y = ly[n - 1]! + ((ly[n - 1]! - ly[n - 2]!) / (lx[n - 1]! - lx[n - 2]!)) * (x - lx[n - 1]!); }
  else y = interp(x, lx, ly);
  return (Math.exp(y) * lengthFt) / 100;
}
/**
 * A coax run of matched loss `aDb` with a load reflecting |gL|: the total loss (dB) from the near end to the load,
 * mismatch included. |gIn| = |gL| / a, where a = 10^(aDb/10).
 */
export function lineLossDb(aDb: number, gL: number): number {
  const a = 10 ** (aDb / 10), r = Math.min(gL, 0.999);
  return 10 * Math.log10((a * a - r * r) / (a * (1 - r * r)));
}
/** |g| at the far end of the coax, from |g| measured at the near end. */
export const gammaAtLoad = (aDb: number, gIn: number): number => Math.min(0.999, gIn * 10 ** (aDb / 10));
