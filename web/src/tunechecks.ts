// The last SWR check per band (/api/tune), shared by Tune & SWR and the Antennas page.
import { tuneSwr } from './api/rigs';

export interface Point { freq: number; swr: number | null; fwd: number | null; alc: number | null }
export interface Result { at: string; band: string; mode: string; watts: number; points: Point[]; warnings: string[] }

export async function loadTune(): Promise<Record<string, Result>> {
  const r = await fetch('/api/tune');
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  // only checks: the same list on the server could hold a setting
  return Object.fromEntries(Object.entries(await r.json() as Record<string, Result>).filter(([, v]) => Array.isArray(v?.points) && v.points.length > 0));
}

/** "40m" and "40M" are one band. */
export const sameBand = (a: string, b: string) => a.trim().toUpperCase() === b.trim().toUpperCase();

export const swrTone = (s: number | null) => (s === null ? 'ss-tag ss-warn' : s >= 3 ? 'ss-tag ss-bad' : s >= 2 ? 'ss-tag ss-warn' : 'ss-tag ss-good');

/** A check as a chip: "1.32", "1.10 to 2.40", or that no SWR was read. */
export function tuneWords(r: Result): { text: string; cls: string } {
  const s = r.points.map(tuneSwr).filter((x): x is number => x !== null);
  const lo = s.length ? Math.min(...s) : null, hi = s.length ? Math.max(...s) : null;
  return { text: lo === null ? `No reading (${r.points[0]?.fwd ?? 0} W out)` : lo === hi ? lo.toFixed(2) : `${lo.toFixed(2)} to ${hi!.toFixed(2)}`, cls: swrTone(hi) };
}
