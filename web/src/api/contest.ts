// Contest logging client: sessions, QSOs, dupe check, band map, Cabrillo.
import { ApiError, netFetch } from '../api';

export type Fam = 'CW' | 'PH' | 'DG';
export interface Field { key: string; label: string; kind: string; optional?: boolean }
export interface ContestDef { id: string; name: string; cabrillo: string; bands: string[]; fams: Fam[]; sent: Field[]; rcvd: Field[]; dupe: string; multName: string | null; hasMultList: boolean; note: string | null; /** The modes that count. */ modes: string[]; /** No rules of its own: the score shown is not the contest's. */ generic: boolean }
export interface Session { id: number; def: string; title: string; cabrillo: string; station: string; callsign: string; sent: Record<string, string>; category: Record<string, string>; startedAt: string; endedAt: string | null; /** When the contest itself runs, when the calendar says so. */ from: string | null; to: string | null; qsos?: number }
export interface ContestQso { id: number; n: number; ts: string; call: string; band: string; mode: string; fam: Fam; freq: number | null; sent: Record<string, string>; rcvd: Record<string, string>; points: number; mults: string[]; newMults: string[]; dupe: boolean; qsoId: number | null; /** What looks wrong with the exchange. */ problems: string[]; /** Why it does not count at all. */ out: string | null }
export interface Stats { qsos: number; dupes: number; points: number; mults: number; score: number; rate10: number; rate60: number; hourly: { hour: string; qsos: number }[] }
export interface SessionView { session: Session; def: ContestDef; stats: Stats; nextSerial: number; needed: string[] | null; qsos: ContestQso[] }
export interface Check { call: string; dupe: ContestQso | null; worked: { band: string; mode: string; ts: string; dupe: boolean }[]; newMults: string[]; entity: string | null; cont: string | null; prefill: Record<string, string>; /** USA and Canada: a zone guessed from the call area, for the placeholder only. */ hints?: Record<string, string>; points: number; problems: string[] }
export interface BandSpot { call: string; freq: number; mode: string; tag: 'Dupe' | 'Mult' | 'New'; time: string }
export interface Suggestion { title: string; start?: string; end?: string; def: string; mode?: Fam; sessions: number }

async function req<T>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
  const res = await netFetch(path, init?.body === undefined ? { method: init?.method } : {
    method: init.method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(init.body),
  });
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

const S = (id: number, rest = '') => `/api/contest/sessions/${id}${rest}`;
export const contestApi = {
  defs: () => req<ContestDef[]>('/api/contest/defs'),
  suggest: () => req<Suggestion[]>('/api/contest/suggest'),
  /** The rules and mode that fit a contest's title. */
  match: (title: string) => req<{ title: string; def: string; mode?: Fam }>(`/api/contest/match?title=${encodeURIComponent(title)}`),
  sessions: () => req<Session[]>('/api/contest/sessions'),
  create: (b: { def: string; title?: string; cabrillo?: string; sent: Record<string, string>; category: Record<string, string> }) => req<Session>('/api/contest/sessions', { method: 'POST', body: b }),
  get: (id: number) => req<SessionView>(S(id)),
  update: (id: number, b: Partial<{ title: string; cabrillo: string; sent: Record<string, string>; category: Record<string, string>; end: boolean }>) => req<Session>(S(id), { method: 'PUT', body: b }),
  log: (id: number, b: { call: string; freq?: number | null; band?: string; mode: string; rcvd: Record<string, string>; sent?: Record<string, string>; force?: boolean }) => req<ContestQso>(S(id, '/qsos'), { method: 'POST', body: b }),
  edit: (id: number, qid: number, b: Partial<{ call: string; rcvd: Record<string, string>; band: string; mode: string; freq: number | null }>) => req<{ qso: ContestQso; mainLog: string }>(S(id, `/qsos/${qid}`), { method: 'PUT', body: b }),
  remove: (id: number, qid: number) => req<{ deleted: number; mainLog: string }>(S(id, `/qsos/${qid}`), { method: 'DELETE' }),
  check: (id: number, call: string, band: string, mode: string, rcvd: Record<string, string> = {}, freq: number | null = null) =>
    req<Check>(S(id, `/check?call=${encodeURIComponent(call)}&band=${band}&mode=${mode}&rcvd=${encodeURIComponent(JSON.stringify(rcvd))}${freq ? `&freq=${freq}` : ''}`)),
  bandMap: (id: number, band: string) => req<BandSpot[]>(S(id, `/bandmap?band=${band}`)),
  cabrilloUrl: (id: number) => S(id, '/cabrillo'),
};

/** Send CW through the active rig's keyer (or stop it). */
export const sendCw = (text: string) => req<{ sent: string }>('/api/rigs/active/morse', { method: 'POST', body: { text } });
export const stopCw = () => req<{ stopped: true }>('/api/rigs/active/morse', { method: 'POST', body: { stop: true } });
