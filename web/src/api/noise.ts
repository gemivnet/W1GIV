// Noise client: /api/noise (src/features/noise.ts). Scans of all HF the operator starts, and the log the server keeps
// while WSJT-X runs FT8 or FT4. Levels are the radio's S-meter in dB relative to S9.
import { ApiError, netFetch } from '../api';

export type RefKey = 'city' | 'residential' | 'rural' | 'quiet';
export interface ScanState {
  id: number; rig: number; status: 'scanning' | 'done' | 'stopped' | 'error'; started: string; finished?: string;
  total: number; done: number; hz: number | null; db: number | null; error?: string; tx?: 'tx' | 'unknown' | false;
  before?: { freq: number; mode?: string; passband?: number; preamp: number | null; att: number | null };
  restore?: { ok: boolean; warnings: string[] };
  kind?: 'full' | 'quick'; label?: string | null;
}
export interface ScanRow {
  id: number; started: string; finished: string | null; status: string; total: number; done: number; mode: string; passband: number;
  agc: string | null; nb: string | null; preampBefore: number | null; attBefore: number | null; error: string | null;
  /** the radio's tuner was put in bypass for the scan; null for a scan from before that, or a radio that does not say */
  tunerBefore: string | null; bypassed: boolean | null; rf: number | null; kind?: string; label?: string | null;
  restore: { ok: boolean; warnings: string[] } | null;
}
export interface BandFloor { band: string; from: number; to: number; n: number; floor: number | null; median: number | null; refs: Record<RefKey, number>; audioFloor?: number | null }
export interface ScanDetail {
  scan: ScanRow; points: { hz: number; db: number; audio?: number | null }[]; bands: BandFloor[]; segments: { from: number; to: number; floor: number }[];
  /** the receive audio at the same steps (dB of full scale, the spectrum's median): absent for scans from before it */
  audio?: { n: number; segments: { from: number; to: number; floor: number }[] };
}
/** The PC helper's audio levels: one value a second (dB of full scale), and whether it is sending. */
export interface AudioLive {
  helper: 'live' | 'error' | 'silent' | 'never'; device: string | null; error: string | null; lastAt: string | null; now: number | null;
  series: { t: number; db: number; tx: boolean; clipped: boolean }[];
}
export interface LogBand {
  band: string; n: number; median: number | null; last: { at: number; hz: number; db: number }; audio?: number | null;
  refs: Record<RefKey, number>;
  setups: { id: number; name: string; n: number; median: number | null; from: string; to: string }[];
}
/** The quick check: hot spots from a loud and a quiet full scan, and each check's readings there. */
export interface QuickView {
  references: { quiet: number; loud: number } | null;
  spots: { hz: number; quiet: number; loud: number }[];
  checks: (ScanRow & { spots: { hz: number; db: number; above: number; share: number }[]; above: number | null; share: number | null })[];
}
export interface NoiseView {
  quick?: QuickView;
  scan: ScanState | null; scans: ScanRow[]; steps: number; refs: { key: RefKey; label: string }[];
  log: { days: number; count: number; skipped: number; bands: LogBand[]; series?: { at: number; db: number; audio?: number | null; preamp: number | null; att: number | null; setup: string | null }[] };
}

async function req<T>(path: string, method = 'GET', body?: unknown): Promise<T> {
  const res = await netFetch(path, body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return j as T;
}

export const noiseApi = {
  get: (band?: string, days = 7) => req<NoiseView>(`/api/noise?days=${days}${band ? `&band=${encodeURIComponent(band)}` : ''}`),
  scan: (id: number) => req<ScanDetail>(`/api/noise/scans/${id}`),
  start: () => req<ScanState>('/api/noise/scan', 'POST', {}),
  stop: () => req<ScanState>('/api/noise/scan/stop', 'POST', {}),
  quick: (label: string) => req<ScanState>('/api/noise/quick', 'POST', { label }),
  live: (minutes = 10) => req<AudioLive>(`/api/noise/audio?minutes=${minutes}`),
  remove: (id: number) => req<{ scans: ScanRow[] }>(`/api/noise/scans/${id}`, 'DELETE'),
};

/** dB relative to S9 as an S-meter reading: S9+12, S6.5. Six dB per S-unit, the usual convention. */
export function sMeter(db: number): string {
  if (db >= 0) return db < 0.5 ? 'S9' : `S9+${Math.round(db)}`;
  const s = 9 + db / 6;
  return s < 0.05 ? 'S0' : `S${s.toFixed(1)}`;
}
/** An estimate of the power at the receiver, taking S9 as -73 dBm. */
export const dbm = (db: number) => Math.round(-73 + db);
