// Client for src/features/sats.ts: amateur satellite passes (CelesTrak elements, SGP4), transmitters (SatNOGS DB)
// and Doppler from the range rate.
import { ApiError, useLoad, netFetch } from '../api';

export type SatKind = 'FM' | 'Linear' | 'Other';
export interface TrackPoint { t: string; az: number; el: number; /** Range rate, km/s (positive = moving away). */ rr: number }
export interface SatPass {
  id: string; norad: number; sat: string; name: string; kind: SatKind; mode: string;
  /** On the server's curated list of voice satellites in use. */
  active: boolean;
  aos: string; los: string; tca: string; maxEl: number; aosAz: number; losAz: number; maxAz: number;
  durationS: number;
  /** Its path across the sky: fetched for one pass at a time (satsApi.track). */
  track?: TrackPoint[];
}
export interface LinkInfo { hz: number; lowHz?: number; highHz?: number; mode: string | null }
export interface SatInfo {
  norad: number; sat: string; name: string; epoch: string; kind: SatKind; mode: string; transmitters: number; active: boolean;
  primary?: { description: string; uplink?: LinkInfo; downlink?: LinkInfo; invert: boolean };
}
interface Meta { tleUpdated: string | null; txUpdated: string | null; error: string | null; grid: string | null }
export interface PassesReply extends Meta { now: string; passes: SatPass[] }
export interface SatsReply extends Meta { sats: SatInfo[] }

async function get<T>(path: string): Promise<T> {
  const res = await netFetch(path);
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

export const satsApi = {
  list: () => get<SatsReply>('/api/sats'),
  /** Without the path points, which are 90% of the size. */
  passes: (hours = 24, minEl = 0) => get<PassesReply>(`/api/sats/passes?hours=${hours}&minEl=${minEl}&track=0`),
  track: (p: Pick<SatPass, 'norad' | 'aos'>) => get<{ id: string; track: TrackPoint[] }>(`/api/sats/passes/track?norad=${p.norad}&aos=${encodeURIComponent(p.aos)}`),
};

/** The next pass (in progress or upcoming) at or above `minEl` degrees, optionally of one kind ('FM', 'Linear'), of a
 *  satellite on the curated active list unless `active: false`. Undefined when there is none in the next 24 hours or
 *  no elements yet. For Operate's "Up next". */
export async function nextPass(opts: { minEl?: number; kinds?: SatKind[]; active?: boolean } = {}): Promise<SatPass | undefined> {
  const q = new URLSearchParams({ minEl: String(opts.minEl ?? 15), ...(opts.kinds ? { kinds: opts.kinds.join() } : {}), ...(opts.active === false ? { active: '0' } : {}) });
  return (await get<{ pass: SatPass | null }>(`/api/sats/next?${q}`)).pass ?? undefined;
}

/** Hook form of nextPass: `{ data, error, loading, reload }`. */
export const useNextPass = (opts: { minEl?: number; kinds?: SatKind[] } = {}) =>
  useLoad(() => nextPass(opts), [opts.minEl, opts.kinds?.join()]);

/** Seconds as "in 19 min 18 s", "in 2 h 05 min" or "in 40 s". */
export function countdown(s: number): string {
  if (s >= 3600) return `in ${Math.floor(s / 3600)} h ${String(Math.floor(s / 60) % 60).padStart(2, '0')} min`;
  if (s >= 60) return `in ${Math.floor(s / 60)} min ${s % 60} s`;
  return `in ${s} s`;
}

/** Speed of light, km/s. */
const C = 299_792.458;
/** Doppler-corrected frequency: what you hear for a downlink, what to transmit so the satellite hears the nominal uplink. */
export const doppler = (hz: number, rangeRate: number, dir: 'up' | 'down') => (dir === 'down' ? hz * (1 - rangeRate / C) : hz / (1 - rangeRate / C));

/** Range rate (km/s) at time t, interpolated along the pass track; clamped to the ends outside the pass. */
export function rangeRateAt(p: { track: TrackPoint[] }, t: number): { rr: number; rate: number } {
  const tr = p.track;
  const ts = tr.map((x) => Date.parse(x.t));
  let i = ts.findIndex((x) => x > t);
  if (i <= 0) i = i === 0 ? 1 : tr.length - 1;
  const a = tr[i - 1]!, b = tr[i]!, ta = ts[i - 1]!, tb = ts[i]!;
  const f = Math.min(1, Math.max(0, (t - ta) / (tb - ta || 1)));
  // rate: change in range rate per second, km/s², used for how fast the Doppler moves.
  return { rr: a.rr + (b.rr - a.rr) * f, rate: (b.rr - a.rr) / ((tb - ta) / 1000 || 1) };
}

// ── Doppler tracking (runs on the server, retunes the rig over rigctld) ──
export interface TrackSide { nominalHz: number; hz: number; mode: string | null; set: number | null }
export interface TrackState {
  norad: number; sat: string; rig: number; aos: string; los: string; maxEl: number;
  status: 'waiting' | 'tracking' | 'done' | 'stopped' | 'error'; error?: string; note?: string;
  az: number | null; el: number | null; down: TrackSide | null; up: TrackSide | null; split: boolean | null;
  offsetHz: number; intervalS: number; updates: number; lastAt: string | null;
  /** The rig is transmitting, so Doppler retunes are on hold. */
  tx?: boolean;
}
async function send<T>(path: string, method: string, body: unknown): Promise<T> {
  const res = await netFetch(path, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new Error((j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`);
  return j as T;
}
export const trackApi = {
  get: () => get<{ track: TrackState | null }>('/api/sats/track'),
  arm: (norad: number, aos?: string, link?: string) => send<TrackState>('/api/sats/track', 'POST', { norad, aos, link }),
  offset: (offsetHz: number) => send<TrackState>('/api/sats/track', 'PUT', { offsetHz }),
  stop: () => send<TrackState>('/api/sats/track/stop', 'POST', {}),
};
export const tracking = (t: TrackState | null | undefined) => !!t && (t.status === 'waiting' || t.status === 'tracking');
