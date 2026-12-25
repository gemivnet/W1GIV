// Typed client for the w1giv backend (same origin). Shapes mirror src/server.ts and src/extras.ts.
import { useCallback, useEffect, useState, useRef } from 'react';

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
  /** When the row last changed: sent back with an edit or a delete, which the server refuses when it has changed since. */
  updated?: string;
  /** sent: LoTW has it, or may have it. problem: why this record stays off LoTW. */
  lotw: { status: LotwStatus; uploadedAt?: string; confirmed: boolean; confirmedOn?: string; sent?: boolean; problem?: string };
  /** QRZ Logbook state (src/qrzlog). `linked`: the QSO's station has a QRZ logbook. Never counts for awards. */
  qrz?: { status: QrzStatus; linked?: boolean; logid?: string; uploadedAt?: string; confirmedOn?: string; error?: string };
  /** Club Log state (src/clublog), on the single QSO and on list rows while Club Log is linked. A match is shown, never counted for awards. */
  clublog?: { linked: boolean; status: 'uploaded' | 'new' | 'changed' | 'error' | 'skip'; qsoid?: string; uploadedAt?: string; matchedAt?: string; error?: string; warning?: string; why?: string };
  /** HamQTH state (src/hamqth), as Club Log's: matched means the other station's HamQTH log has it. Never counted for awards. */
  hamqth?: { linked: boolean; status: 'uploaded' | 'new' | 'changed' | 'error' | 'skip'; uploadedAt?: string; matchedAt?: string; error?: string; why?: string };
  /** World Radio League state (src/wrl). Its confirmations are not in its API. */
  wrl?: { linked: boolean; status: 'uploaded' | 'new' | 'changed' | 'error' | 'skip'; uploadedAt?: string; error?: string; why?: string };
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
  lastSync: { started: string; finished: string; ok: boolean; error?: string; result?: { uploads?: { ok: boolean; count: number; meaning: string }[] } } | null;
  /** The last LoTW upload, and the retry the server set after a network failure. */
  lastUpload?: { at: string; ok: boolean; summary: string } | null;
  retry?: { at: string; attempt: number } | null;
  events: LogEvent[];
}
export interface AwardScope { stations: string[]; rule: string }
export interface Awards {
  station: string | null;
  /** Which profiles each award counts from (DXCC and WAZ: the whole entity; WAS: 50 miles; VUCC: 200 km). */
  scope?: { dxcc: AwardScope; was: AwardScope; waz: AwardScope; vucc: AwardScope };
  dxcc: { worked: number; confirmed: number; byBand: Record<string, { worked: number; confirmed: number }>; entities: { dxcc: string; country: string; confirmed: boolean; bands: string[]; fromCall?: boolean }[] };
  was: { worked: number; confirmed: number; states: { state: string; confirmed: boolean; derived?: boolean }[]; combos?: Record<string, { state: string; confirmed: boolean }[]> };
  totals: { qsos: number; confirmed: number; bands: number; modes: number };
  busted?: number;
}
/** What the QSO page may change (PUT /api/qsos/:id). */
export interface QsoEdit {
  call?: string; band?: string; mode?: string; submode?: string; freq?: string; time?: string;
  rstSent?: string; rstRcvd?: string; grid?: string; name?: string; qth?: string; comment?: string; notes?: string;
  state?: string; power?: string; rig?: string; antenna?: string;
  /** Yes, give up this QSO's LoTW confirmation. */
  loseConfirmation?: boolean;
}
/** A QSO typed by hand (src/features/logentry.ts). */
export interface Entry {
  call: string;
  /** 'now' (the server's clock) or the UTC start, 2026-12-09T14:32. */
  when: string;
  mode: string;
  /** MHz; or just the band. */
  freq?: string; band?: string;
  rstSent?: string; rstRcvd?: string; name?: string; grid?: string; qth?: string; state?: string; comment?: string;
  power?: string; rig?: string; antenna?: string;
  /** A station profile picked by hand, and where a mobile one was. */
  profile?: string; myGrid?: string; myState?: string;
}
/** What saving an Entry would do. */
export interface EntryCheck {
  problems: string[]; warnings: string[]; rec: Record<string, string>;
  station: { id: string; name: string; callsign: string; grid: string; kind: StationKind; archive: boolean; upload: boolean } | null;
  fate: string;
  choices: { id: string; name: string; grid: string; kind: StationKind }[];
  defaults: { rig: string; antenna: string };
  duplicates: Qso[];
}
export type KeptReason = 'lotw' | 'source' | 'changed' | 'card' | 'contest';
export interface ImportRecord {
  id: number; at: string; file: string; records: number; added: number; merged: number; skipped: number; filled: number;
  byStation: Record<string, number>; undoneAt?: string;
  /** Before undo: what it would take out. After: what it did. */
  undo: { remove: number; kept: { id: number; call: string; reason: KeptReason }[]; gone: number };
}
export interface SyncResult { ok: boolean; uploads?: { station: string; count: number; ok: boolean; sent: boolean; meaning: string }[] }
export type QueryParams = Record<string, string | number | boolean | undefined>;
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

const query = (params: QueryParams): string => {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== '') q.set(k, String(v));
  return q.size ? `?${q}` : '';
};
const json = (method: string, body: unknown): RequestInit => ({ method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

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
  /** An ADIF file as bytes (lengths are byte counts), history included: POST /api/import. */
  importAdif: async (file: File) =>
    call<{ added: number; merged: number; skipped: number; records: number; importId?: number; byStation: Record<string, number>; held?: { id: number; call: string; why: string }[]; heldCount?: number }>(`/api/import?name=${encodeURIComponent(file.name)}`, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: await file.arrayBuffer() }).then((r) => r.data),
  /** An unsent QSO changes in place; a sent one whose call, band, mode or time changes comes back as a new id (the old one busted). */
  editQso: (q: Pick<Qso, 'id' | 'call' | 'updated'>, e: QsoEdit) =>
    call<{ id: number; busted?: number; qso: Qso }>(`/api/logentry/${q.id}`, json('PUT', { ...e, expect: { call: q.call, updated: q.updated } })).then((r) => r.data),
  deleteQso: (q: Pick<Qso, 'id' | 'call' | 'updated'>) =>
    call<{ deleted: boolean; busted: boolean; undo?: number }>(`/api/qsos/${q.id}${query({ call: q.call, updated: q.updated })}`, { method: 'DELETE' }).then((r) => r.data),
  /** A QSO marked busted by mistake counts again. */
  unbustQso: (id: number) => call<{ id: number }>(`/api/qsos/${id}/unbust`, { method: 'POST' }).then((r) => r.data),
  /** Put a deleted QSO back (`undo` from deleteQso). */
  restoreQso: (undo: number) => call<{ id: number }>(`/api/qsos/restore/${undo}`, { method: 'POST' }).then((r) => r.data),
  /** ADIF download URL for these filters (or ids). */
  adifUrl: (params: Record<string, string | number | boolean | undefined>) => {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== '' && k !== 'limit' && k !== 'offset') q.set(k, String(v));
    return `/api/qsos.adi${q.size ? `?${q}` : ''}`;
  },
  heldCount: () => netFetch('/api/wsjtx/pending').then((r) => (r.ok ? r.json() : { pending: [] })).then((j: { pending?: unknown[] }) => j.pending?.length ?? 0, () => 0),
  /** Log one QSO by hand: what it would do, then doing it (ApiError 409 with a check body: a likely duplicate). */
  checkEntry: (e: Entry) => call<EntryCheck>('/api/logentry/check', json('POST', e)).then((r) => r.data),
  addEntry: (e: Entry & { station?: string; duplicateOk?: boolean }) =>
    call<{ id: number; qso: Qso; station: EntryCheck['station']; fate: string }>('/api/logentry', json('POST', e)).then((r) => r.data),
  /** Every id the Logbook's filters match, and a QSO's neighbours in that list. */
  qsoIds: (params: QueryParams) => call<{ ids: number[] }>(`/api/logentry/ids${query(params)}`).then((r) => r.data.ids),
  neighbors: (id: number, params: QueryParams) =>
    call<{ newer: number | null; older: number | null; index: number; total: number }>(`/api/logentry/neighbors/${id}${query(params)}`).then((r) => r.data),
  exportIds: (ids: number[]) => call<string>('/api/logentry/export', json('POST', { ids })).then((r) => r.data),
  imports: () => call<{ imports: ImportRecord[] }>('/api/logentry/imports').then((r) => r.data.imports),
  undoImport: (id: number) => call<ImportRecord>(`/api/logentry/imports/${id}/undo`, { method: 'POST' }).then((r) => r.data),
  sync: (upload: boolean) => call<SyncResult>(`/api/sync?upload=${upload}`, { method: 'POST' }).then((r) => r.data),
};

/** ARRL DXCC endorsements: every 50 to 250, every 25 to 300, then every 5. */
export function nextEndorsement(confirmed: number): number {
  if (confirmed < 250) return Math.floor(confirmed / 50) * 50 + 50;
  if (confirmed < 300) return Math.floor(confirmed / 25) * 25 + 25;
  return Math.floor(confirmed / 5) * 5 + 5;
}

/**
 * Load once (and again when deps change); `reload` refetches. A refetch that fails keeps the last good data and says so
 * in `stale`; `error` means there is nothing to show (the first load, or new deps, failed).
 */
export function useLoad<T>(fn: () => Promise<T>, deps: unknown[] = []) {
  const [state, setState] = useState<{ data?: T; error?: string; stale?: string; loading: boolean }>({ loading: true });
  const [tick, setTick] = useState(0);
  const key = useRef<unknown[] | null>(null); // the deps the data on screen belongs to
  useEffect(() => {
    let live = true;
    setState((s) => ({ ...s, loading: true }));
    fn().then((data) => { if (live) { key.current = deps; setState({ data, loading: false }); } }, (e: Error) => {
      if (!live) return;
      const same = key.current !== null && key.current.length === deps.length && key.current.every((x, i) => Object.is(x, deps[i]));
      setState((s) => (same ? { data: s.data, stale: e.message, loading: false } : { error: e.message, loading: false }));
    });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, tick]);
  const reload = useCallback(() => setTick((t) => t + 1), []);
  return { ...state, reload };
}
