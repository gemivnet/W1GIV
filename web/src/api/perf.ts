// Station performance (src/features/perf.ts): antenna variants, what is being collected, and comparisons judged
// against the neighbours (nearby stations, same receivers, same minutes).
import { ApiError } from '../api';

export interface Variant { id: number; station: string; antennaId: number | null; name: string; details: string; bands: string[]; effective: string; notes: string; until: string | null; current: boolean }
export type Word = 'ahead' | 'behind' | 'even' | 'unclear';
/** Standing against the neighbours, with its evidence. `ok` false: too few neighbours or hours for a number. */
export interface Judged {
  db: number | null; lo: number | null; hi: number | null; pct: number | null; pctLo: number | null; pctHi: number | null; word: Word | null; ok: boolean;
  pairs: number; neighbours: string[]; hours: number; receivers: number; needed: number | null;
}
export interface Change { change: number | null; lo: number | null; hi: number | null; word: Word | null; neighbours: string[]; bands: string[] }
export interface Decodes { pct: number | null; windows: number }
export type Source = 'wspr' | 'psk';
export interface Power { measured: number; setOnly: number; none: number }
export interface Heard {
  reports: number; stations: number; perActive10min: number | null; medianSnr: number | null; medianSnr100W: number | null; medianKm: number | null;
  farthest: { call: string; km: number } | null; distance: { label: string; stations: number }[];
}
export interface CompareSide {
  psk: Judged; wspr: Judged; rx: Judged; decodes: Decodes; power: Power;
  tx: { minutes: number; transmissions: number; watts: number | null; fwd: number | null; measured: number; setOnly: number; noPower: number; swr: number | null; swrPeak: number | null; alc: number | null };
  psk_: Heard; rbn: Heard; wspr_: Heard; rx_: Heard; qsos: number; activeMinutes: number;
}
export interface Compare {
  a: { from: number; to: number; label: string; solar: { hours: number; sfi: number | null; a: number | null; kMax: number | null } };
  b: { from: number; to: number; label: string; solar: { hours: number; sfi: number | null; a: number | null; kMax: number | null } };
  bands: { band: string; a: CompareSide; b: CompareSide; change: { psk: Change; wspr: Change; rx: Change }; sameHours: number | null }[];
}
export interface Day {
  day: string; source: Source; tx: Judged; other: Judged; rx: Judged; decodes: Decodes;
  txMinutes: number; watts: number | null; swr: number | null; qsos: number; heardBy: number; heardPer10: number | null; snr100W: number | null; farthestKm: number | null;
  heard: number; rxSnr: number | null; sfi: number | null; kMax: number | null;
}
export interface Scorecard {
  period: { from: number; to: number; label: string };
  source: Source; tx: Judged; psk: Judged; wspr: Judged; rx: Judged & { decodes: Decodes }; power: Power;
  distance: { key: string; label: string; tx: Judged; rx: Judged }[];
  unplaced: { tx: number; rx: number };
  sectors: { sector: string; tx: Judged; rx: Judged }[];
  previous: null | { label: string; variants: number[]; source: Source; tx: Change; other: Change; rx: Change; near: Change; far: Change };
  bands: { band: string; source: Source; tx: Judged; psk: Judged; wspr: Judged; rx: Judged; decodes: Decodes; txMinutes: number; watts: number | null }[];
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

export const sdb = (x: number | null, unit = ' dB') => (x === null ? '–' : `${x > 0 ? '+' : ''}${x}${unit}`);
/** dB against the neighbours as a share of their signal power: 0 dB = 100%, -3 dB = 50%, +3 dB = 200%. */
export const pctOf = (db: number | null) => (db === null ? null : Math.round(100 * 10 ** (db / 10)));

/** The words for a standing (the server decides them with one rule: range clear of zero, and 1 dB or more). */
export const standing = (w: Word | null) => (w === 'ahead' ? 'Stronger than your neighbours' : w === 'behind' ? 'Weaker than your neighbours' : w === 'even' ? 'Even with your neighbours' : 'No clear difference from your neighbours yet');

/** Why there is no number yet, and roughly what it takes. */
export function notEnough(j: Judged): string {
  if (!j.pairs) return 'No comparisons yet.';
  const n = j.neighbours.length, more = [n < 3 ? `${3 - n} more neighbour${3 - n === 1 ? '' : 's'}` : '', j.hours < 3 ? `${3 - j.hours} more hour${3 - j.hours === 1 ? '' : 's'}` : '', j.needed ? `about ${j.needed} more comparisons` : ''].filter(Boolean);
  return `Not enough yet: ${n} neighbour${n === 1 ? '' : 's'}, ${j.hours} hour${j.hours === 1 ? '' : 's'}${more.length ? `. Needs ${more.join(', ')}.` : '.'}`;
}

/** Evidence behind a figure, in one line. */
export const evidence = (j: Judged) => `${j.pairs} comparisons · ${j.hours} hours · ${j.receivers} stations · vs ${j.neighbours.slice(0, 6).join(', ')}${j.neighbours.length > 6 ? ` and ${j.neighbours.length - 6} more` : ''}`;

/** Plain words for a change between two periods. */
export function verdict(s: Change, unit = 'dB'): { text: string; tone: 'good' | 'bad' | 'none' } {
  if (s.change === null) return { text: 'No neighbour heard in both periods yet', tone: 'none' };
  const v = `${s.change > 0 ? '+' : ''}${s.change} ${unit}`;
  if (s.lo === null || s.hi === null || !s.word) return { text: `${v}, from ${s.neighbours.length} neighbour${s.neighbours.length === 1 ? '' : 's'} in both periods: too few to tell`, tone: 'none' };
  const range = `95% range ${s.lo > 0 ? '+' : ''}${s.lo} to ${s.hi > 0 ? '+' : ''}${s.hi}, ${s.neighbours.length} neighbours`;
  if (s.word === 'ahead') return { text: `Better by ${v.replace('+', '')} (${range})`, tone: 'good' };
  if (s.word === 'behind') return { text: `Worse by ${v.replace('-', '')} (${range})`, tone: 'bad' };
  if (s.word === 'even') return { text: `The same within 1 dB (${range})`, tone: 'none' };
  return { text: `No clear difference: ${v} (${range})`, tone: 'none' };
}
