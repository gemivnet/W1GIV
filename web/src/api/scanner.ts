// Scanner client: /api/scanner (a scan runs on the server and steps the rig over rigctld).
import { ApiError, netFetch } from '../api';

export interface Channel { name: string; freq: number; mode: string; group: string }
export interface ScanState {
  id: number; rig: number; source: 'memories' | 'range'; label: string; channels: Channel[]; threshold: number; dwellMs: number; hangMs: number;
  status: 'scanning' | 'holding' | 'paused' | 'stopped' | 'error'; error?: string; index: number; current: Channel | null; level: number | null;
  since: string | null; peak: number | null; lockouts: number[]; levels: Record<number, { db: number; at: string }>; steps: number; hits: number; startedAt: string;
  /** Channels left out (outside the radio's coverage) or locked out because the radio refused them. */
  untunable?: { name: string; freq: number; why: 'coverage' | 'refused' }[];
  /** The rig is transmitting (or PTT cannot be read), so the scan holds and does not retune. */
  tx?: boolean; note?: string;
}
export interface ScanList { group: string; channels: number; skipped: number; lo: number; hi: number }
export interface ScanHit { id: number; at: string; rig: number; name: string; freq: number; mode: string; seconds: number; peak: number | null }
export interface ScannerView { scan: ScanState | null; lists: ScanList[]; hits: ScanHit[] }
export interface StartScan {
  rig?: number; groups?: string[]; range?: { fromHz: number; toHz: number; stepHz: number; mode: string };
  threshold: number; dwellMs: number; hangS: number;
}

async function req<T>(path: string, method = 'GET', body?: unknown): Promise<T> {
  const res = await netFetch(path, body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return j as T;
}

export const scannerApi = {
  get: () => req<ScannerView>('/api/scanner'),
  start: (b: StartScan) => req<ScanState>('/api/scanner/start', 'POST', b),
  stop: () => req<ScanState>('/api/scanner/stop', 'POST', {}),
  pause: () => req<ScanState>('/api/scanner/pause', 'POST', {}),
  resume: () => req<ScanState>('/api/scanner/resume', 'POST', {}),
  skip: () => req<ScanState>('/api/scanner/skip', 'POST', {}),
  lockout: (freq?: number) => req<ScanState>('/api/scanner/lockout', 'POST', freq === undefined ? {} : { freq }),
  clearLockouts: () => req<ScanState>('/api/scanner/lockout', 'POST', { clear: true }),
  clearHits: () => req<{ cleared: true }>('/api/scanner/hits', 'DELETE'),
};

export const running = (s: ScanState | null | undefined) => !!s && ['scanning', 'holding', 'paused'].includes(s.status);
