// Client for src/features/spots.ts: the live spot feed (DX cluster, POTA, optional RBN) marked against the log.
import { useEffect } from 'react';
import { ApiError, useLoad } from '../api';

export type SpotSource = 'cluster' | 'rbn' | 'pota';
/** Why a spot is needed: a new entity, a call never worked, or a worked call on a new band. Null = worked. */
export type Needed = 'entity' | 'grid' | 'call' | 'band' | 'mode' | null;
export interface Spot {
  source: SpotSource; call: string; /** kHz */ freq: number; band: string; mode: string; spotter: string; time: string;
  comment: string; entity?: string; park?: string; parkName?: string; location?: string; snr?: number; wpm?: number;
  count: number; needed: Needed;
}
export interface SourceStatus { enabled: boolean; connected: boolean; target?: string; lastSpot: string | null; lastError: string | null; since: string | null }
export interface SpotsStatus { sources: Record<SpotSource, SourceStatus>; spots: number; lastSpot: string | null }
export interface HeardBand { band: string; reporters: number; farthestKm: number | null; bestSnr: number | null }
export interface Heard { enabled: boolean; connected: boolean; minutes: number; bands: HeardBand[] }
export interface SpotQuery { band?: string; mode?: string; source?: SpotSource[]; needed?: boolean; limit?: number }

async function get<T>(path: string): Promise<T> {
  const res = await fetch(path);
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

const qs = (q: SpotQuery) => {
  const p = new URLSearchParams();
  if (q.band) p.set('band', q.band);
  if (q.mode) p.set('mode', q.mode);
  if (q.source) p.set('source', q.source.join(','));
  if (q.needed) p.set('needed', 'true');
  if (q.limit) p.set('limit', String(q.limit));
  return p.toString();
};

export const spotsApi = {
  /** Newest first. `source: []` returns nothing; leave it out for every source. */
  list: (q: SpotQuery = {}) => (q.source && q.source.length === 0 ? Promise.resolve([] as Spot[]) : get<Spot[]>(`/api/spots?${qs(q)}`)),
  status: () => get<SpotsStatus>('/api/spots/status'),
  /** Spot count per band ("20M": 12) in the buffer, optionally for some sources only. */
  bands: (source?: SpotSource[]) => get<Record<string, number>>(`/api/spots/bands${source ? `?source=${source.join(',')}` : ''}`),
  /** RBN skimmers that heard the live station in the last 30 minutes, per band (needs W1GIV_RBN=1). */
  heard: () => get<Heard>('/api/spots/heard'),
};

/** useLoad that refetches every `ms` (spots: 30 s). */
export function usePoll<T>(fn: () => Promise<T>, deps: unknown[] = [], ms = 30_000) {
  const r = useLoad(fn, deps);
  const { reload } = r;
  useEffect(() => {
    const t = setInterval(reload, ms);
    return () => clearInterval(t);
  }, [reload, ms]);
  return r;
}

/** 14025 kHz -> "14.025.0", the canvas's frequency style. */
export function spotFreq(khz: number): string {
  const [i, d = '0'] = khz.toFixed(1).split('.');
  const mhz = Math.floor(Number(i) / 1000), rest = String(Number(i) % 1000).padStart(3, '0');
  return `${mhz}.${rest}.${d}`;
}

/** Label and chip class for the Why column. POTA spots get the green chip. */
export function why(s: Pick<Spot, 'needed' | 'source'>): { label: string; cls: string } {
  const pota = s.source === 'pota';
  if (s.needed === 'entity') return { label: 'New one', cls: 'chip info' };
  if (s.needed === 'call') return { label: 'New call', cls: pota ? 'chip ok' : 'chip' };
  if (s.needed === 'band') return { label: 'New band', cls: pota ? 'chip ok' : 'chip' };
  if (s.needed === 'grid') return { label: 'New grid', cls: 'chip info' };
  if (s.needed === 'mode') return { label: 'New mode', cls: pota ? 'chip ok' : 'chip' };
  return pota ? { label: 'POTA', cls: 'chip ok' } : { label: 'Worked', cls: 'chip' };
}
