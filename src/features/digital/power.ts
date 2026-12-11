// A power to try, from how strongly stations have just reported us. A suggestion only: nothing here sets anything.
// Measured on his own signal (2026-12-11, 2,441 reports): the same receiver in the same hour reports 0.84 dB more for
// each dB of power. Reports come only from stations that heard us, so a weak share says who is about to be lost.
import type { Log } from '../../db.js';
import { BOOST_BANDS, BOOST_MAX_W } from '../boost.js';

export interface PowerAdvice { watts: number; why: string }
const STEPS = [5, 10, 15, 20, 30, 40, 50, 75, 100], DB = 0.84;
/** FT8 is lost near -21: at -18 and below a little fading is enough. */
const WEAK = -18;
const SPAN_S = 45 * 60, MIN_RX = 10;
/** Never more than the radio has already run on the band without trouble this month, or 50 W (80 m: 30 W, for the USB link). */
function capOf(log: Log, band: string, now: number): number {
  if (!BOOST_BANDS.has(band)) return band === '80M' ? 30 : 0;
  const r = log.db.prepare('SELECT MAX(watts) w FROM perf_tx WHERE band = ? AND start > ? AND start <= ? AND fwd > 0.6 * watts AND swr < 2').get(band, now - 30 * 86400_000, now) as { w: number | null };
  return Math.max(BOOST_MAX_W, Math.round(r.w ?? 0));
}
const gain = (from: number, to: number) => DB * 10 * Math.log10(to / from);
const db = (n: number) => `${n > 0 ? '+' : ''}${Math.round(n)} dB`;

/** The latest report of us from each receiver, as it would be at `watts`. */
export function reportsAt(log: Log, me: string, band: string, watts: number, now: number): Map<string, number> {
  const out = new Map<string, number>(), s = Math.floor(now / 1000) - SPAN_S;
  const tx = log.db.prepare('SELECT start, watts FROM perf_tx WHERE band = ? AND start >= ? AND watts > 0 ORDER BY start').all(band, s * 1000 - 60_000) as { start: number; watts: number }[];
  let i = 0;
  for (const r of log.db.prepare('SELECT rx_call AS c, snr, at FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at <= ? AND snr IS NOT NULL ORDER BY at').all(me, band, s, Math.floor(now / 1000)) as { c: string; snr: number; at: number }[]) {
    while (i + 1 < tx.length && Math.abs(tx[i + 1]!.start - r.at * 1000) <= Math.abs(tx[i]!.start - r.at * 1000)) i++;
    const t = tx[i];
    if (t && Math.abs(t.start - r.at * 1000) < 20_000) out.set(r.c, r.snr + gain(t.watts, watts));
  }
  return out;
}

export function suggestPower(log: Log, o: { me: string; band: string; watts: number; target?: string | null; /** A mismatch: no more power. */ noMore?: boolean; now: number }): PowerAdvice | null {
  const band = o.band.toUpperCase(), cap = capOf(log, band, o.now), w = o.watts;
  if (!cap || !(w >= 1)) return null;
  const reps = reportsAt(log, o.me, band, w, o.now);
  const up = (ok: (to: number) => boolean) => {
    if (o.noMore) return null;
    const above = STEPS.filter((x) => x <= cap && x >= w * 1.5);
    return above.find(ok) ?? above.at(-1) ?? null;
  };
  const t = o.target ? reps.get(o.target.toUpperCase()) : undefined;
  if (t !== undefined && t <= -15) {
    const to = up((x) => t + gain(w, x) >= -11);
    if (to) return { watts: to, why: `${o.target} hears you weakly, about ${db(t)} at ${Math.round(w)} W. ${to} W would be about ${db(t + gain(w, to))}.` };
  }
  if (reps.size < MIN_RX) return null;
  const weak = (x: number) => [...reps.values()].filter((v) => v + gain(w, x) <= WEAK).length / reps.size;
  const pc = (x: number) => (x ? `${Math.round(100 * x)}%` : 'none'), b = band.toLowerCase(), here = weak(w);
  if (here >= 0.25) {
    const to = up((x) => weak(x) <= 0.12);
    return to ? { watts: to, why: `${pc(here)} of the ${reps.size} stations hearing you on ${b} barely copy you. At ${to} W that would be about ${pc(weak(to))}.` } : null;
  }
  // a station that is weak, or the band, keeps the power it has; less is suggested only when it would hardly be missed
  const to = t !== undefined && t <= -10 ? undefined : STEPS.find((x) => x >= 10 && x <= w / 1.5 && weak(x) <= Math.max(0.1, here));
  return to ? { watts: to, why: `The ${reps.size} stations hearing you on ${b} copy you well. At ${to} W ${weak(to) ? `only about ${pc(weak(to))}` : 'none'} would barely copy you.` } : null;
}
