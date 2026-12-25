// Client for src/features/spots.ts: the live spot feed (DX cluster, POTA, optional RBN) marked against the log.
import { useEffect } from 'react';
import { ApiError, useLoad, netFetch } from '../api';
import { needLabel, needText } from '../components/spots/needs';

export type SpotSource = 'cluster' | 'rbn' | 'pota';
/** Why a spot is needed: a new DXCC entity, the entity on a new band or mode, or a new grid (6 m and up). Null = not needed.
 *  ('call' is only used for WSJT-X decodes.) */
export type Needed = 'entity' | 'grid' | 'call' | 'band' | 'mode' | null;
/** What a contact would add to one award of the live station (src/features/spots/needs.ts). */
export interface SpotNeed {
  award: 'DXCC' | 'WAS' | 'WAZ' | 'VUCC';
  /** Entity number, state, CQ zone or grid. */
  key: string; name: string; status: 'new' | 'unconfirmed';
  /** Only on this band: an entity worked on another one, or a VUCC grid. */
  band?: string;
}
export interface Spot {
  source: SpotSource; call: string; /** kHz */ freq: number; band: string; mode: string; spotter: string; time: string;
  comment: string; entity?: string; park?: string; parkName?: string; location?: string; snr?: number; wpm?: number;
  count: number; needed: Needed;
  /** A call never worked on any band. */
  newCall: boolean;
  /** Every source with this station on this band, newest first (one row per station and band). */
  sources: SpotSource[];
  /** US state: from the park, or from the callsign lookup cache. */
  state?: string; stateFrom?: 'park' | 'lookup';
  /** Strongest first. Empty with entityKnown: everything is confirmed. */
  awards?: SpotNeed[]; entityKnown?: boolean;
}
export interface SourceStatus { enabled: boolean; connected: boolean; target?: string; lastSpot: string | null; lastError: string | null; since: string | null }
export interface SpotsStatus { sources: Record<SpotSource, SourceStatus>; spots: number; lastSpot: string | null }
export interface HeardBand { band: string; reporters: number; farthestKm: number | null; bestSnr: number | null }
export interface Heard { enabled: boolean; connected: boolean; minutes: number; bands: HeardBand[] }
export interface SpotQuery { band?: string; mode?: string; source?: SpotSource[]; needed?: boolean; newCalls?: boolean; limit?: number; award?: string; status?: 'new' | 'unconfirmed' }

async function get<T>(path: string): Promise<T> {
  const res = await netFetch(path);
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
  if (q.newCalls) p.set('newcalls', 'true');
  if (q.award) p.set('award', q.award);
  if (q.status) p.set('status', q.status);
  if (q.limit) p.set('limit', String(q.limit));
  return p.toString();
};

export const spotsApi = {
  /** Newest first. `source: []` returns nothing; leave it out for every source. */
  list: (q: SpotQuery = {}) => (q.source && q.source.length === 0 ? Promise.resolve([] as Spot[]) : get<Spot[]>(`/api/spots?${qs(q)}`)),
  status: () => get<SpotsStatus>('/api/spots/status'),
  /** Rows per band ("20M": 12) for the same filters as list (the band filter left out), so the chips match the list. */
  bands: (q: Omit<SpotQuery, 'band' | 'limit'> = {}) => (q.source && q.source.length === 0 ? Promise.resolve({} as Record<string, number>) : get<Record<string, number>>(`/api/spots/bands?${qs(q)}`)),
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

/** 28495 kHz -> "28495.0 kHz". */
export const spotFreq = (khz: number) => `${khz.toFixed(1)} kHz`;

/**
 * Label and chip class for the Why column: new for an award (blue), worked but not confirmed (amber), a new band, mode
 * or call, confirmed (green). `title` says which award and all of what it would add.
 */
export function why(s: Pick<Spot, 'needed' | 'source'> & { newCall?: boolean; awards?: SpotNeed[]; entityKnown?: boolean }): { label: string; cls: string; title?: string } {
  const pota = s.source === 'pota';
  const title = s.awards?.length ? s.awards.map(needText).join('\n') : undefined;
  const t = <T extends object>(x: T) => (title ? { ...x, title } : x);
  const fresh = s.awards?.find((n) => n.status === 'new' && (!n.band || n.award === 'VUCC'));
  if (fresh) return t({ label: needLabel(fresh), cls: 'ss-tag ss-info' });
  if (s.needed === 'entity') return t({ label: 'New one', cls: 'ss-tag ss-info' });
  const un = s.awards?.find((n) => n.status === 'unconfirmed' && !n.band);
  if (un) return t({ label: needLabel(un), cls: 'ss-tag ss-warn' });
  if (s.needed === 'call') return t({ label: 'Never contacted', cls: pota ? 'ss-tag ss-good' : 'ss-tag' });
  if (s.needed === 'band') return t({ label: 'Country new on band', cls: pota && !s.awards ? 'ss-tag ss-good' : 'ss-tag' });
  if (s.needed === 'grid') return t({ label: 'New grid', cls: 'ss-tag ss-info' });
  if (s.needed === 'mode') return t({ label: 'New mode', cls: pota && !s.awards ? 'ss-tag ss-good' : 'ss-tag' });
  if (s.awards?.length) return t({ label: needLabel(s.awards[0]!), cls: 'ss-tag ss-warn' });
  if (s.newCall) return { label: 'Never contacted', cls: pota ? 'ss-tag ss-good' : 'ss-tag' };
  if (s.entityKnown) return { label: 'Confirmed', cls: 'ss-tag ss-good', title: 'Entity, state, zone and grid are all confirmed in LoTW' };
  return pota ? { label: 'POTA', cls: 'ss-tag ss-good' } : { label: 'Worked', cls: 'ss-tag' };
}
