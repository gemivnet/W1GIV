// What a scan says, and what changed between two scans of the same antenna from the same place (a port of the
// desktop tool's analysis.py), plus what the coax does to it: the SWR at the antenna end and the share of the
// power that gets there.
import * as rf from './rf.js';
import { bandsOf, sweepsOf, type Band, type Profile } from './profiles.js';

export interface SweepData { name: string; f: number[]; g: rf.CArr | null; mag: number[]; rlLo?: number[]; rlHi?: number[] }
export interface Spot { f: number; z: [number, number]; label?: string }
export interface Run { id: number; taken: string; location: string; source: string; note: string; sweeps: Record<string, SweepData>; spots: Spot[]; z0: number }

export type Level = 'ok' | 'watch' | 'changed';
const RANK: Record<Level, number> = { ok: 0, watch: 1, changed: 2 };
export interface Finding { item: string; before: string; now: string; change: string; level: Level; hint?: string }

export const fmtSwr = (s: number): string => (s < 10 ? s.toFixed(2) : s < 100 ? s.toFixed(0) : '>99');
export const fmtMhz = (hz: number): string => (hz / 1e6).toFixed(3).replace(/\.?0+$/, '');
const fmtDist = (m: number) => `${(m * rf.FT_PER_M).toFixed(1)} ft / ${m.toFixed(1)} m`;
export function tunerNeeded(swrWorst: number): string {
  if (swrWorst <= 2) return 'no tuner needed';
  if (swrWorst <= 3) return 'tuner needed';
  if (swrWorst <= 10) return 'wide-range tuner needed';
  return 'very hard to match';
}

/** Sweep data from stored arrays; magnitude-only sweeps (from a screenshot) carry return loss instead. */
export function sweepData(name: string, f: number[], re: number[] | null, im: number[] | null, rl?: number[] | null, rlLo?: number[], rlHi?: number[]): SweepData {
  const g = re && im ? { re, im } : null;
  return { name, f, g, mag: g ? rf.mags(g) : (rl ?? []).map(rf.magFromRl), rlLo, rlHi };
}
/** The run with its reflection coefficients referred to z0 (75 ohm TV coax). Stored scans stay against 50 ohm. */
export function renormalized(run: Run, z0: number): Run {
  if (z0 === run.z0) return run;
  const sweeps: Record<string, SweepData> = {};
  for (const [n, s] of Object.entries(run.sweeps)) {
    if (!s.g) { sweeps[n] = s; continue; }
    const g = rf.renormalize(s.g, z0, run.z0);
    sweeps[n] = { ...s, g, mag: rf.mags(g) };
  }
  return { ...run, sweeps, z0 };
}

const step = (s: SweepData) => (s.f[s.f.length - 1]! - s.f[0]!) / Math.max(1, s.f.length - 1);
const covers = (s: SweepData, f: number) => s.f.length > 1 && s.f[0]! <= f && f <= s.f[s.f.length - 1]!;
function finest(run: Run, f: number, needPhase = false): SweepData | undefined {
  return Object.values(run.sweeps).filter((s) => covers(s, f) && (s.g || !needPhase)).sort((a, b) => step(a) - step(b))[0];
}
const spotAt = (run: Run, f: number) => run.spots.find((s) => Math.abs(s.f - f) <= 1e-4 * f);
export function magAt(run: Run, f: number): number | null {
  const sp = spotAt(run, f);
  if (sp) { const g = rf.gammaFromZ(sp.z[0], sp.z[1], run.z0); return Math.hypot(g.re, g.im); }
  const s = finest(run, f);
  return s ? rf.interp(f, s.f, s.mag) : null;
}
export function zAt(run: Run, f: number): rf.Cx | null {
  const sp = spotAt(run, f);
  if (sp) return { re: sp.z[0], im: sp.z[1] };
  const s = finest(run, f, true);
  return s?.g ? rf.impedance(rf.interp(f, s.f, s.g.re), rf.interp(f, s.f, s.g.im), run.z0) : null;
}
const zOf = (s: SweepData, i: number, z0: number) => (s.g ? rf.impedance(s.g.re[i]!, s.g.im[i]!, z0) : undefined);
/** Curves are compared smoothed over 3% of the span, so cable ripple shifting with temperature is not a change. */
const smoothedMag = (s: SweepData, span: number) => rf.smooth(s.mag, (0.03 * span) / step(s));

export interface BandSummary extends rf.BandStats {
  band: string; lo: number; hi: number; sweep: string; zBest?: rf.Cx; bw2: [number, number, boolean, boolean] | null;
  dip: rf.Dip | null; deepest: rf.Dip | null; tuner: string;
  /** What the coax does (null when the place or the coax length is unknown). */
  atAntenna: AtAntenna | null;
}
/**
 * `uncertain`: worked back from the shack through a lossy coax, a big mismatch (or more than 2 dB of coax) at the far end shows as a small
 * difference in the shack, so small errors in the coax's real loss or the reading swing the result a lot. A scan at
 * the antenna end (junction, feedpoint) measures it directly.
 */
export interface AtAntenna { at: number; coaxDb: number; swrShack: number; swrAntenna: number; lossDb: number; reachPct: number; lengthFt: number; lengthFrom: 'profile' | 'echo'; uncertain: boolean }
export interface Summary {
  bands: BandSummary[];
  dips: Record<string, rf.Dip[]>;
  markers: { f: number; mag: number; swr: number; rl: number; z: rf.Cx | null }[];
  dtf: { d: number[]; db: number[]; peaks: { d: number; db: number }[]; res: number; farEnd: { d: number; db: number } | null } | null;
}

/** The most distant strong reflection: normally the antenna at the end of the coax. */
export function farEnd(pk: { d: number; db: number }[]): { d: number; db: number } | null {
  if (!pk.length) return null;
  const top = Math.max(...pk.map((p) => p.db));
  return pk.filter((p) => p.db >= top - 10).reduce((a, b) => (b.d > a.d ? b : a));
}

/** Places that are the antenna end of the coax (the rest of the system is past them). */
export const ANTENNA_END = new Set(['junction', 'feedpoint', 'antenna', 'balun']);

/**
 * SWR at the far end and the share of power that reaches it, at the band centre. From the shack, the coax hides the
 * mismatch (its loss makes the reflection look smaller), so the far-end reflection is the near-end one times the
 * coax loss, one way: |gL| = |gIn| x 10^(A/10).
 */
export function atAntenna(profile: Profile, location: string, f: number, magHere: number, echoFt: number | null): AtAntenna | null {
  const where = location.toLowerCase();
  const shack = where === 'shack';
  if (!shack && !ANTENNA_END.has(where)) return null;
  const lengthFt = profile.coax.lengthFt ?? (shack ? echoFt : null);
  if (!lengthFt || !rf.COAX[profile.coax.type]) return null;
  const a = rf.coaxLossDb(profile.coax.type, f / 1e6, lengthFt)!;
  const gL = shack ? rf.gammaAtLoad(a, magHere) : Math.min(0.999, magHere);
  const loss = rf.lineLossDb(a, gL);
  const gIn = shack ? magHere : gL / 10 ** (a / 10);
  return { at: f, coaxDb: a, swrShack: rf.swrFromMag(gIn), swrAntenna: rf.swrFromMag(gL), lossDb: loss, reachPct: 100 * 10 ** (-loss / 10), lengthFt, lengthFrom: profile.coax.lengthFt ? 'profile' : 'echo', uncertain: shack && (gL > 0.8 || a > 2) };
}

export function summarize(run: Run, profile: Profile): Summary {
  const out: Summary = { bands: [], dips: {}, markers: [], dtf: null };
  for (const s of Object.values(run.sweeps)) {
    const dips = rf.findDips(s.f, smoothedMag(s, s.f[s.f.length - 1]! - s.f[0]!));
    for (const d of dips) { d.swr = rf.swrFromMag(s.mag[d.i]!); const z = zOf(s, d.i, run.z0); if (z) d.z = z; }
    out.dips[s.name] = dips;
  }
  const w = profile.dtfSweep ? run.sweeps[profile.dtfSweep] : undefined;
  if (w?.g && w.f.length > 8) {
    const vf = profile.coax.vf;
    const { d, db } = rf.distanceToFault(w.f, w.g, vf);
    const pk = rf.dtfPeaks(d, db);
    out.dtf = { d, db, peaks: pk, res: rf.dtfResolution(w.f, vf), farEnd: farEnd(pk) };
  }
  const echoFt = out.dtf?.farEnd ? out.dtf.farEnd.d * rf.FT_PER_M : null;
  const specs = sweepsOf(profile);
  for (const b of bandsOf(profile)) {
    // the band's own zoom if the scan has it, else the finest sweep that covers the band (older scans had no 80 m zoom)
    const own = specs.find((s) => s.bands.some((x) => x.name === b.name));
    const s = (own && run.sweeps[own.name]) || Object.values(run.sweeps).filter((x) => covers(x, b.lo) && covers(x, b.hi)).sort((x, y) => step(x) - step(y))[0];
    if (!s) continue;
    const st = rf.bandStats(s.f, s.mag, b.lo, b.hi);
    if (!st) continue;
    let i = 0;
    for (let k = 1; k < s.f.length; k++) if (Math.abs(s.f[k]! - st.fBest) < Math.abs(s.f[i]! - st.fBest)) i = k;
    const centre = (b.lo + b.hi) / 2;
    // a wide sweep's dips far from the band say nothing about it: only those within 15 % (or a band width) count
    const reach = Math.max(b.hi - b.lo, 0.15 * centre);
    const dips = (out.dips[s.name] ?? []).filter((d) => (own && run.sweeps[own.name] === s) || Math.abs(d.f - centre) <= reach);
    const dip = dips.length ? dips.reduce((a, c) => (Math.abs(c.f - centre) < Math.abs(a.f - centre) ? c : a)) : null;
    const deepest = dips.length ? dips.reduce((a, c) => (c.swr < a.swr ? c : a)) : null;
    out.bands.push({
      ...st, band: b.name, lo: b.lo, hi: b.hi, sweep: s.name, zBest: zOf(s, i, run.z0), bw2: rf.spanBelow(s.f, s.mag, i, 2), dip, deepest,
      tuner: tunerNeeded(st.swrWorst), atAntenna: atAntenna(profile, run.location, centre, st.magMid, echoFt),
    });
  }
  for (const mhz of profile.markers) {
    const f = mhz * 1e6, m = magAt(run, f);
    if (m !== null) out.markers.push({ f, mag: m, swr: rf.swrFromMag(m), rl: rf.returnLoss(m), z: zAt(run, f) });
  }
  return out;
}

function nearestIdx(xs: number[], x: number): number {
  let i = 0;
  for (let k = 1; k < xs.length; k++) if (Math.abs(xs[k]! - x) < Math.abs(xs[i]! - x)) i = k;
  return i;
}

export function compare(cur: Run, ref: Run, profile: Profile, sCur: Summary, sRef: Summary): Finding[] {
  const th = profile.thresholds, out: Finding[] = [];
  const levelFor = (dm: number): Level => (Math.abs(dm) >= th.gammaChange ? 'changed' : Math.abs(dm) >= th.gammaWatch ? 'watch' : 'ok');

  // 1. single frequencies: the markers, plus exact readings the reference has
  const freqs = profile.markers.map((m) => m * 1e6);
  for (const s of ref.spots) if (freqs.every((m) => Math.abs(s.f - m) > 1e3)) freqs.push(s.f);
  for (const f of freqs.sort((a, b) => a - b)) {
    const a = magAt(ref, f), b = magAt(cur, f);
    if (a === null || b === null) continue;
    const sa = rf.swrFromMag(a), sb = rf.swrFromMag(b);
    out.push({ item: `SWR at ${fmtMhz(f)} MHz`, before: fmtSwr(sa), now: fmtSwr(sb), change: `${sb - sa >= 0 ? '+' : ''}${(sb - sa).toFixed(2)}`, level: levelFor(b - a) });
  }
  // 2. bands
  for (const b of sCur.bands) {
    const a = sRef.bands.find((x) => x.band === b.band);
    if (!a) continue;
    if (profile.kind === 'multiband' || profile.kind === 'broadband') {
      const trio = (s: BandSummary) => [s.swrLo, s.swrMid, s.swrHi].map(fmtSwr).join('/');
      const deltas = (['swrLo', 'swrMid', 'swrHi'] as const).map((k) => rf.magFromSwr(b[k]) - rf.magFromSwr(a[k]));
      const worst = deltas.reduce((x, y) => (Math.abs(y) > Math.abs(x) ? y : x));
      const d = b.swrMid - a.swrMid;
      out.push({ item: `${b.band} SWR low/mid/high`, before: trio(a), now: trio(b), change: `${d >= 0 ? '+' : ''}${d.toFixed(2)} mid`, level: levelFor(worst) });
    } else {
      const d = b.swrBest - a.swrBest;
      out.push({ item: `${b.band} best SWR`, before: `${fmtSwr(a.swrBest)} @ ${fmtMhz(a.fBest)}`, now: `${fmtSwr(b.swrBest)} @ ${fmtMhz(b.fBest)}`, change: `${d >= 0 ? '+' : ''}${d.toFixed(2)}`, level: levelFor(b.magBest - a.magBest) });
    }
  }
  // 3. resonance dips (single and dual band antennas)
  const specs = sweepsOf(profile);
  if (profile.kind === 'resonant') {
    for (const sw of specs.filter((s) => s.bands.length)) {
      const curDips = sCur.dips[sw.name] ?? [];
      for (const d of (sRef.dips[sw.name] ?? []).filter((x) => x.prominence >= 6)) {
        const near = curDips.length ? curDips.reduce((a, c) => (Math.abs(c.f - d.f) < Math.abs(a.f - d.f) ? c : a)) : null;
        if (!near || Math.abs(near.f - d.f) > 0.1 * d.f) {
          out.push({ item: `Resonance dip (${sw.name})`, before: `${fmtMhz(d.f)} MHz`, now: 'gone', change: '', level: 'changed', hint: 'the resonance seen before is no longer there' });
          continue;
        }
        const shift = (100 * (near.f - d.f)) / d.f, a = Math.abs(shift);
        out.push({ item: `Resonance dip (${sw.name})`, before: `${fmtMhz(d.f)} MHz`, now: `${fmtMhz(near.f)} MHz`, change: `${shift >= 0 ? '+' : ''}${shift.toFixed(1)}%`, level: a >= th.dipShiftPct ? 'changed' : a >= th.dipShiftPct / 2 ? 'watch' : 'ok' });
      }
    }
  }
  // 4. whole curves, smoothed (a multiband antenna's band zooms are already covered by 2)
  for (const sw of specs) {
    if (profile.kind === 'multiband' && sw.bands.length) continue;
    const a = ref.sweeps[sw.name], b = cur.sweeps[sw.name];
    if (!a || !b) continue;
    const lo = Math.max(a.f[0]!, b.f[0]!), hi = Math.min(a.f[a.f.length - 1]!, b.f[b.f.length - 1]!);
    if (hi - lo < 0.5 * (sw.stop - sw.start)) continue;
    const sa = smoothedMag(a, hi - lo), sb = smoothedMag(b, hi - lo);
    let moved = 0, sum = 0, swA = 0, swB = 0;
    for (let k = 0; k < 400; k++) {
      const x = lo + ((hi - lo) * k) / 399, ma = rf.interp(x, a.f, sa), mb = rf.interp(x, b.f, sb);
      if (Math.abs(mb - ma) >= th.gammaChange) moved++;
      sum += mb - ma; swA += rf.swrFromMag(ma); swB += rf.swrFromMag(mb);
    }
    const pct = moved / 4, level: Level = pct >= 25 ? 'changed' : pct >= 10 ? 'watch' : 'ok';
    const f: Finding = { item: `Whole curve, ${sw.name} (${fmtMhz(lo)}-${fmtMhz(hi)} MHz)`, before: `avg SWR ${(swA / 400).toFixed(2)}`, now: `avg SWR ${(swB / 400).toFixed(2)}`, change: `${pct.toFixed(0)}% of range moved`, level };
    if (level !== 'ok' && sum / 400 < -th.gammaWatch) f.hint = 'reflections are weaker across the range: usually more loss somewhere (wet coax, connector or antenna), not a better antenna';
    out.push(f);
  }
  // 5. distance to fault
  const dc = sCur.dtf, dr = sRef.dtf;
  if (dc && dr) {
    const cell = Math.max(dc.res, dr.res), endRef = dr.farEnd, endCur = dc.farEnd;
    // A far end that moved means another line (new coax, a jumper added or taken out, the antenna moved): points along
    // it no longer line up, so neither the reflections by position nor the echo strength can be compared (2026-12-15:
    // the dual-band's end went from 36 to 56 ft and the old code reported 21 dB more loss and five "connector" faults).
    if (endRef && endCur && Math.abs(endCur.d - endRef.d) > Math.max(2 * cell, 0.05 * endRef.d)) {
      const longer = endCur.d > endRef.d;
      out.push({ item: 'Far end of the coax', before: fmtDist(endRef.d), now: fmtDist(endCur.d), change: `${longer ? '+' : '-'}${fmtDist(Math.abs(endCur.d - endRef.d))}`, level: 'changed',
        hint: `the line to the antenna is ${longer ? 'longer' : 'shorter'} than in that scan: a different coax, a jumper ${longer ? 'added' : 'taken out'}, or the antenna moved. Reflections along the line and the far-end echo are not compared, since the points no longer line up` });
      return out;
    }
    for (const p of dc.peaks) {
      if (endRef && Math.abs(p.d - endRef.d) <= cell) continue;
      let before = -60;
      for (let k = 0; k < dr.d.length; k++) if (Math.abs(dr.d[k]! - p.d) <= cell) before = Math.max(before, dr.db[k]!);
      if (p.db - before >= th.dtfNewDb) {
        const past = endRef !== null && p.d > endRef.d + cell;
        out.push({ item: `Reflection at ${fmtDist(p.d)}`, before: `${before.toFixed(0)} dB`, now: `${p.db.toFixed(0)} dB`, change: `+${(p.db - before).toFixed(0)} dB`, level: 'changed',
          hint: past ? 'past the end of the coax, so in the antenna itself (ladder line, matching section, balun or choke), not a cable connector' : 'new or stronger reflection at this point along the cable: check connectors, splices or damage there' });
      }
    }
    if (endRef) {
      let now = -Infinity;
      for (let k = 0; k < dc.d.length; k++) if (Math.abs(dc.d[k]! - endRef.d) <= cell) now = Math.max(now, dc.db[k]!);
      if (Number.isFinite(now)) {
        const delta = now - endRef.db, a = Math.abs(delta);
        const f: Finding = { item: `Echo from far end (${fmtDist(endRef.d)})`, before: `${endRef.db.toFixed(1)} dB`, now: `${now.toFixed(1)} dB`, change: `${delta >= 0 ? '+' : ''}${delta.toFixed(1)} dB`, level: a >= 3 ? 'changed' : a >= 1.5 ? 'watch' : 'ok' };
        if (delta <= -1.5) f.hint = `weaker echo from the far end: about ${(a / 2).toFixed(1)} dB more loss each way (coax, connectors, or a wet antenna)`;
        else if (delta >= 1.5) f.hint = 'stronger echo from the far end: the antenna reflects more than before';
        out.push(f);
      }
    }
  }
  return out;
}

export const verdict = (fs: Finding[]): Level => fs.reduce<Level>((m, f) => (RANK[f.level] > RANK[m] ? f.level : m), 'ok');

/** Thin a curve for the browser: at most n points, always keeping the lowest one (the dip). */
export function thin<T>(xs: T[], n: number, keep?: number): T[] {
  if (xs.length <= n) return xs;
  const stepN = Math.ceil(xs.length / n);
  return xs.filter((_, i) => i % stepN === 0 || i === xs.length - 1 || i === keep);
}
export { nearestIdx };
export type { Band };
