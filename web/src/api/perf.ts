// Station performance (src/features/perf.ts): antenna variants, what is being collected, and comparisons judged
// against the neighbours (nearby stations, same receivers, same minutes).
import { ApiError } from '../api';

export interface Variant { id: number; station: string; antennaId: number | null; name: string; details: string; bands: string[]; effective: string; notes: string; until: string | null; current: boolean }
export interface Bench {
  pairs: number; neighbours: number; receivers: number; advantage: number | null; lo: number | null; hi: number | null; advantageRaw: number | null;
  reach: number | null; reachWindows: number; sectors: { sector: string; pairs: number; advantage: number | null }[];
}
export interface Heard {
  reports: number; stations: number; perActive10min: number | null; medianSnr: number | null; medianSnr100W: number | null; medianKm: number | null;
  farthest: { call: string; km: number } | null; distance: { label: string; stations: number }[]; sectors: { sector: string; stations: number; medianSnr: number | null }[];
}
export interface PeriodBand {
  tx: { minutes: number; transmissions: number; watts: number | null; fwd: number | null; swr: number | null; swrPeak: number | null; alc: number | null };
  psk: Heard; rbn: Heard; wspr: Heard; rx: Heard; qsos: number; activeMinutes: number; hours: number[];
  tune: { at: string; watts: number; points: { freq: number; swr: number | null }[] }[];
  bench: { tx: Bench; rx: Bench; wspr: Bench };
}
export interface Shift { change: number | null; lo: number | null; hi: number | null }
export interface Compare {
  a: { from: number; to: number; label: string; solar: { hours: number; sfi: number | null; a: number | null; kMax: number | null } };
  b: { from: number; to: number; label: string; solar: { hours: number; sfi: number | null; a: number | null; kMax: number | null } };
  bands: { band: string; a: PeriodBand; b: PeriodBand; change: { tx: Shift; rx: Shift; wspr: Shift; txReach: Shift; rxReach: Shift }; sameHours: number | null }[];
}
export interface Day {
  day: string; vsTx: number | null; vsTxPairs: number; vsTxReach: number | null; vsRx: number | null; vsRxPairs: number; vsRxReach: number | null; vsWspr: number | null; vsWsprPairs: number;
  txMinutes: number; watts: number | null; swr: number | null; qsos: number; heardBy: number; heardPer10: number | null; snr100W: number | null; farthestKm: number | null;
  heard: number; heardPer10Rx: number | null; rxSnr: number | null; sfi: number | null; kMax: number | null;
}
export interface Score { db: number | null; lo: number | null; hi: number | null; pct: number | null; pctLo: number | null; pctHi: number | null; pairs: number; neighbours: number; receivers: number }
export interface Side { db: number | null; pct: number | null; pairs: number }
export interface Scorecard {
  period: { from: number; to: number; label: string };
  tx: Score; wspr: Score; rx: Score & { decodes: number | null };
  distance: { key: string; label: string; tx: Side; rx: Side }[];
  sectors: { sector: string; tx: Side; rx: Side }[];
  previous: null | { label: string; variant: number; tx: Shift; rx: Shift; nearTx: Shift; farTx: Shift };
  bands: { band: string; tx: Score; rx: Score; decodes: number | null; txMinutes: number; watts: number | null }[];
}
export interface SourceStatus { source: string; rows: number; first: string | null; last: string | null }

async function call<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return j as T;
}
const json = (method: string, body?: unknown): RequestInit => ({ method, headers: { 'Content-Type': 'application/json' }, body: body === undefined ? undefined : JSON.stringify(body) });

export type VariantIn = { name: string; details: string; effective: string; antennaId: number | null; bands: string[]; notes: string };
export const perfApi = {
  variants: () => call<{ variants: Variant[] }>('/api/perf/variants'),
  addVariant: (v: VariantIn) => call<{ variants: Variant[] }>('/api/perf/variants', json('POST', v)),
  saveVariant: (id: number, v: VariantIn) => call<{ variants: Variant[] }>(`/api/perf/variants/${id}`, json('PUT', v)),
  deleteVariant: (id: number) => call<{ variants: Variant[] }>(`/api/perf/variants/${id}`, json('DELETE')),
  status: () => call<{ sources: SourceStatus[] }>('/api/perf/status'),
  compare: (a: string, b: string) => call<Compare>(`/api/perf/compare?a=${encodeURIComponent(a)}&b=${encodeURIComponent(b)}`),
  score: (p: string, band = '') => call<Scorecard>(`/api/perf/score?p=${encodeURIComponent(p)}${band ? `&band=${encodeURIComponent(band)}` : ''}`),
  daily: (band: string, days = 60) => call<{ band: string; days: Day[]; variants: Variant[] }>(`/api/perf/daily?band=${encodeURIComponent(band)}&days=${days}`),
};

/** Plain words for a change in standing: better or worse only when the 95% range is all on one side of zero. */
export function verdict(s: Shift, unit = 'dB'): { text: string; tone: 'good' | 'bad' | 'none' } {
  if (s.change === null) return { text: 'Not enough data in both periods yet', tone: 'none' };
  const v = `${s.change > 0 ? '+' : ''}${s.change} ${unit}`;
  if (s.lo === null || s.hi === null) return { text: `${v}, too few pairs to tell`, tone: 'none' };
  const range = `95% range ${s.lo > 0 ? '+' : ''}${s.lo} to ${s.hi > 0 ? '+' : ''}${s.hi}`;
  if (s.lo > 0) return { text: `Better by ${v.replace('+', '')} (${range})`, tone: 'good' };
  if (s.hi < 0) return { text: `Worse by ${v.replace('-', '')} (${range})`, tone: 'bad' };
  return { text: `No clear difference: ${v} (${range})`, tone: 'none' };
}
export const sdb = (x: number | null, unit = ' dB') => (x === null ? '–' : `${x > 0 ? '+' : ''}${x}${unit}`);

/** dB against the neighbours as a share of their signal power: 0 dB = 100%, -3 dB = 50%, +3 dB = 200%. */
export const pctOf = (db: number | null) => (db === null ? null : Math.round(100 * 10 ** (db / 10)));
