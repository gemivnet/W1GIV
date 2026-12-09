// Typed client for the w1giv backend (same origin). Shapes mirror src/server.ts and src/extras.ts.
import { useCallback, useEffect, useState } from 'react';

export type StationKind = 'fixed' | 'portable' | 'mobile';
export interface Position { grid: string; state?: string; county?: string; at?: string; source?: string }
export interface Station {
  id: string; kind: StationKind; name: string; callsign: string; grid: string; from?: string; to?: string; dxcc?: number; state?: string;
  county?: string; cqZone?: number; ituZone?: number; rig?: string; antenna?: string; upload: boolean; archive: boolean;
  tqslLocation?: string;
  /** Where it is now: a mobile profile's last position, else its own grid. */
  here?: Position;
}
export type LotwStatus = 'new' | 'uploaded' | 'in_lotw' | 'not_for_upload';
export type QrzStatus = 'new' | 'uploaded' | 'confirmed' | 'error' | 'skip';
export interface Qso {
  id: number; station: string; call: string; band: string; mode: string; submode?: string; time: string; freq?: string;
  source: string;
  lotw: { status: LotwStatus; uploadedAt?: string; confirmed: boolean; confirmedOn?: string };
  /** QRZ Logbook state (src/qrzlog). `linked`: the QSO's station has a QRZ logbook. Never counts for awards. */
  qrz?: { status: QrzStatus; linked?: boolean; logid?: string; uploadedAt?: string; confirmedOn?: string; error?: string };
  fields: Record<string, string>;
}
export interface StationSummary {
  station: string; name: string; total: number; first: string | null; last: string | null; in_lotw: number;
  confirmed: number; to_upload: number; uploaded: number; not_for_upload: number;
}
export interface CertInfo { call: string; dxcc: number; status: string; serial?: string; qsoFrom?: string; qsoTo?: string; expires?: string }
export interface LogEvent { id: number; at: string; kind: string; ok: number; summary: string; detail: string | null }
export interface Status {
  stations: StationSummary[];
  certificates: CertInfo[] | { error: string };
  watermarks: { qsos: string | null; qsls: string | null };
  lastSync: { started: string; finished: string; ok: boolean; error?: string } | null;
  events: LogEvent[];
}
export interface Awards {
  station: string | null;
  dxcc: { worked: number; confirmed: number; byBand: Record<string, { worked: number; confirmed: number }>; entities: { dxcc: string; country: string; confirmed: boolean; bands: string[] }[] };
  was: { worked: number; confirmed: number; states: { state: string; confirmed: boolean }[]; combos?: Record<string, { state: string; confirmed: boolean }[]> };
  totals: { qsos: number; confirmed: number; bands: number; modes: number };
}
export interface Contest { title: string; link: string; when: string; start?: string; end?: string; /** hundreds to thousands of entrants */ major: boolean }

export class ApiError extends Error {
  constructor(public status: number, message: string, public body?: unknown) { super(message); }
}

/**
 * fetch() that turns a network failure (server down, Wi-Fi gone) into an ApiError with status 0 and a plain message.
 * A write says nothing was saved, so nobody wonders whether the QSO or the change went through.
 */
export async function netFetch(path: string, init?: RequestInit): Promise<Response> {
  try {
    return await fetch(path, init);
  } catch (e) {
    if (e instanceof DOMException && e.name === 'AbortError') throw e;
    const method = (init?.method ?? 'GET').toUpperCase();
    const write = method !== 'GET' && method !== 'HEAD';
    throw new ApiError(0, write ? 'Could not reach the w1giv server. Nothing was saved.' : 'Could not reach the w1giv server.');
  }
}

async function call<T>(path: string, init?: RequestInit): Promise<{ data: T; total?: number }> {
  const res = await netFetch(path, init);
  const text = await res.text();
  let body: unknown = text;
  try { body = JSON.parse(text); } catch { /* plain text */ }
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string })?.error ?? `HTTP ${res.status}`, body);
  const total = res.headers.get('X-Total-Count');
  return { data: body as T, total: total === null ? undefined : Number(total) };
}

export const api = {
  status: () => call<Status>('/api/status').then((r) => r.data),
  stations: () => call<Station[]>('/api/stations').then((r) => r.data),
  facets: () => call<{ bands: string[]; modes: string[] }>('/api/facets').then((r) => r.data),
  qsos: (params: Record<string, string | number | boolean | undefined>) => {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== '') q.set(k, String(v));
    return call<Qso[]>(`/api/qsos?${q}`).then((r) => ({ rows: r.data, total: r.total ?? r.data.length }));
  },
  qso: (id: number) => call<Qso>(`/api/qsos/${id}`).then((r) => r.data),
  awards: (station?: string) => call<Awards>(`/api/awards${station ? `?station=${encodeURIComponent(station)}` : ''}`).then((r) => r.data),
  contests: () => call<Contest[]>('/api/contests').then((r) => r.data),
  logQso: (rec: Record<string, string>) =>
    call<{ added: number; merged: number; skipped: number }>('/api/qsos', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(rec) }).then((r) => r.data),
  importAdif: (text: string) =>
    call<{ added: number; merged: number; skipped: number; records: number }>('/api/qsos', { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: text }).then((r) => r.data),
  sync: (upload: boolean) => call<{ ok: boolean }>(`/api/sync?upload=${upload}`, { method: 'POST' }).then((r) => r.data),
};

/** Load once (and again when deps change); `reload` refetches. */
export function useLoad<T>(fn: () => Promise<T>, deps: unknown[] = []) {
  const [state, setState] = useState<{ data?: T; error?: string; loading: boolean }>({ loading: true });
  const [tick, setTick] = useState(0);
  useEffect(() => {
    let live = true;
    setState((s) => ({ ...s, loading: true }));
    fn().then((data) => live && setState({ data, loading: false }), (e: Error) => live && setState({ error: e.message, loading: false }));
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, tick]);
  const reload = useCallback(() => setTick((t) => t + 1), []);
  return { ...state, reload };
}
