// WSJT-X over its UDP link, through the server (src/features/wsjtx.ts).
import { ApiError } from '../api';

export interface WStatus {
  dialHz: number; mode: string; dxCall: string; report: string; txMode: string; txEnabled: boolean; transmitting: boolean;
  decoding: boolean; rxDf: number; txDf: number; deCall: string; deGrid: string; dxGrid: string; txWatchdog: boolean;
  subMode: string; fastMode: boolean; trPeriod: number | null; config: string; txMessage: string;
  specialOp?: number; freqTolerance?: number | null;
}
export interface WConfigure { mode?: string; freqTolerance?: number; submode?: string; fastMode?: boolean; trPeriod?: number; rxDf?: number; dxCall?: string; dxGrid?: string; generate?: boolean }
export const SPECIAL_OP = ['None', 'NA VHF contest', 'EU VHF contest', 'Field Day', 'RTTY Roundup', 'WW Digi', 'Fox', 'Hound', 'ARRL Digi'];
export const SUBMODES: Record<string, string[]> = { Q65: ['A', 'B', 'C', 'D', 'E'], JT65: ['A', 'B', 'C'], JT9: ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'] };
export const TR_PERIODS: Record<string, number[]> = { Q65: [15, 30, 60, 120, 300], FST4: [15, 30, 60, 120, 300, 900, 1800], MSK144: [5, 10, 15, 30] };
export const TOLERANCES = [10, 20, 50, 100, 200, 500, 1000];
export type Needed = 'entity' | 'grid' | 'call' | 'band' | 'mode' | null;
export interface WDecode {
  /** False for band activity WSJT-X sent again (after a restart): listed, but old. */
  isNew?: boolean;
  /** A directed CQ not meant for us ("CQ AS ..." from here), with why. */
  notForMe?: string;
  seq: number; utc: string; at: string; snr: number; dt: number; df: number; mode: string; message: string; lowConfidence: boolean;
  cq: boolean; call: string | null; grid: string | null; toMe: boolean; needed: Needed; /** '' when the radio's frequency was unknown, so `needed` says nothing */ band?: string; dx?: boolean; dxcc?: number;
  wspr?: { freqHz: number; drift: number; dbm: number };
  /** Worked from this QTH on this band in a data mode (not activating POTA): never shown. */
  dupe?: boolean;
  /** Worked on this band, but from another grid or activating POTA now: not counted as worked. */
  moved?: boolean;
  /** Could send a grid, sent none, and none heard from it in 24 hours: its calls to us, CQs and tail-ends are not shown. */
  noGrid?: boolean;
}
export interface WLogged { at: string; call: string; band: string; mode: string; id: number | null; error?: string; pending?: number }
/** A QSO WSJT-X logged that no live profile took: kept on the server until a retry logs it or it is removed. */
/** profile: no live station profile took it; unheard: the server never decoded the station calling (or was not watching). */
export interface WPending { kind: 'profile' | 'unheard' | 'await73'; id: number; at: string; instance: string; call: string; reason: string; band: string; mode: string; date: string; time: string; myGrid: string; stationCall: string }
export interface WInstance {
  id: string; address: string; version: string; lastSeen: string; online: boolean; status: WStatus | null; band: string | null;
  decodes: WDecode[]; lastSeq: number; logged: WLogged[];
  /** Calling CQ from the site, again after each contact, until it is stopped. */ run?: { since: string } | null;
  /** What the server last asked WSJT-X to send: CQ, or a call to `call` (null for other free text). */
  asked?: { cq: boolean; call: string | null; at: string } | null;
  /** The station called once this contact is over and it is free; `busyWith`: who it was last seen working. */
  queued?: { call: string; at: string; busyWith: string | null } | null;
  tries: { call: string; n: number; stopped: boolean } | null; notice: WNotice | null;
  /** What the server did on its own, newest first (20 at most). */
  notices?: WNotice[];
  /** Our own last transmissions: period start (HHMMSS), message, Tx offset. */
  sent?: { utc: string; message: string; df: number; at?: string }[];
  /** When the band last changed: the page lists only what came after. */
  bandSince?: string | null;
  /** Stations that addressed you on this band in the last 10 minutes, newest first. */
  callers?: { call: string; at: string; utc: string; snr: number; message: string }[];
  /** Seconds per T/R period (FT4 is 7.5). */
  periodS?: number | null;
  /** The oldest decode the server still holds; anything older is gone (cleared or trimmed). */
  firstSeq?: number | null;
  /** Seconds since WSJT-X last ran a decode pass, when that is over 3 periods (audio stalled); else null. */
  stalledS?: number | null;
  /** Seconds the station app has sent no receive audio from the radio's sound card (over 30 s), else null. */
  noAudioS?: number | null;
  /** Name and place by call, for calls in recent decodes whose lookup has finished. */
  who?: Record<string, { name: string; place: string; state?: string }>;
  meter: { at: string; swr: number | null; peakSwr: number | null; fwd: number | null; alc: number | null; band: string } | null;
}
export interface WNotice { at: string; text: string; level?: 'warn' | 'bad' }
export interface WsjtxReply {
  /** Changes when the server restarts: fetch everything again. */
  boot?: string;
  /** When no instance is linked: when WSJT-X was last heard, or last logged a QSO here. */
  lastHeard?: string | null;
  listening: { port: number; error: string | null; advertise: string | null }; instances: WInstance[]; triesLimit: number; /** The same for the opening call. */ firstTries?: number; boost?: { on: boolean; active: { call: string; from: number; to: number } | null } | null; swr: { warn: number; stop: number };
  /** Automatic FT8 drive: the PC helper's playback level for the radio's USB audio and the last change. */
  audio?: { volume: number | null; at: string | null; changedAt: string | null; from: number | null; reason: string | null; helper: boolean };
  /** The last Start WSJT-X from the site: when it was asked, and when the station app took it. */
  startWsjtx?: { requestedAt: string | null; takenAt: string | null };
  /** DXCC entities (numbers as strings) and US states worked and confirmed, over all stations. */
  awards?: { dxcc: { worked: string[]; confirmed: string[] }; states: { worked: string[]; confirmed: string[] } } }

async function send(path: string, body: unknown): Promise<void> {
  const res = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
}

export const wsjtxApi = {
  /** The link's state; with `since`, only decodes newer than that number. */
  get: async (since = 0): Promise<WsjtxReply> => {
    const res = await fetch(since ? `/api/wsjtx?since=${since}` : '/api/wsjtx');
    const j = await res.json().catch(() => undefined);
    if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
    return j as WsjtxReply;
  },
  pending: async (): Promise<WPending[]> => {
    const res = await fetch('/api/wsjtx/pending');
    if (!res.ok) throw new ApiError(res.status, `HTTP ${res.status}`);
    return ((await res.json()) as { pending: WPending[] }).pending;
  },
  retry: async (id?: number): Promise<{ logged: number; still: number }> => {
    const res = await fetch('/api/wsjtx/pending/retry', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(id ? { id } : {}) });
    const j = await res.json().catch(() => undefined);
    if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
    return j as { logged: number; still: number };
  },
  /** Log one held QSO the server never heard the station call for. */
  logAnyway: async (id: number): Promise<void> => send('/api/wsjtx/pending/log', { id }),
  dropPending: async (id: number) => { const res = await fetch(`/api/wsjtx/pending/${id}`, { method: 'DELETE' }); if (!res.ok) throw new ApiError(res.status, `HTTP ${res.status}`); },
  /** The message goes along: the server refuses when its number has come to mean another station. */
  /** Answer a decode; with `queue`, once the contact under way is over. `queued`: it waits (and who they are working). */
  reply: async (id: string, seq: number, message: string, queue = false): Promise<{ queued: { with: string | null } | null }> => {
    const res = await fetch('/api/wsjtx/reply', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id, seq, message, queue }) });
    const j = await res.json().catch(() => undefined) as { error?: string; queued?: { with: string | null } | null } | undefined;
    if (!res.ok) throw new ApiError(res.status, j?.error ?? `HTTP ${res.status}`, j);
    return { queued: j?.queued ?? null };
  },
  /** Forget the queued station. */
  unqueue: (id: string) => send('/api/wsjtx/unqueue', { id }),
  halt: (id: string, autoOnly = false) => send('/api/wsjtx/halt', { id, autoOnly }),
  /** A page of the site is open. */
  watching: () => fetch('/api/wsjtx/watching', { method: 'POST' }),
  stopCq: async (id: string): Promise<{ /** The contact under way, which goes on. */ contact: string | null }> => {
    const res = await fetch('/api/wsjtx/stop-cq', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id }) });
    const j = await res.json().catch(() => undefined) as { error?: string; contact?: string | null } | undefined;
    if (!res.ok) throw new ApiError(res.status, j?.error ?? `HTTP ${res.status}`, j);
    return { contact: j?.contact ?? null };
  },
  configure: (id: string, c: string | WConfigure) => send('/api/wsjtx/configure', { id, ...(typeof c === 'string' ? { mode: c } : c) }),
  clear: (id: string, window: 0 | 1 | 2) => send('/api/wsjtx/clear', { id, window }),
  /** Have the station app start WSJT-X (it quit, or runs without sending: that one is closed first). */
  start: () => send('/api/wsjtx/start', {}),
  setBoost: (on: boolean) => send('/api/wsjtx/boost', { on }),
  setTries: (tries: number, first = false) => send('/api/wsjtx/tries', { tries, ...(first ? { first } : {}) }),
  setSwr: (warn: number, stop: number) => send('/api/wsjtx/swr', { warn, stop }),
  replay: (id: string) => send('/api/wsjtx/replay', { id }),
  location: (id: string, grid: string) => send('/api/wsjtx/location', { id, grid }),
  configuration: (id: string, name: string) => send('/api/wsjtx/configuration', { id, name }),
  /** enableTx: 'helper' when the PC helper ticks WSJT-X's Enable Tx, 'click' when it was off and nobody can but you. */
  freeText: async (id: string, text: string, sendNow: boolean): Promise<{ enableTx?: 'helper' | 'click'; /** The clear spot our signal was moved to first. */ txDf?: number }> => {
    const res = await fetch('/api/wsjtx/freetext', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id, text, send: sendNow }) });
    const j = await res.json().catch(() => undefined) as { error?: string; enableTx?: 'helper' | 'click'; txDf?: number } | undefined;
    if (!res.ok) throw new ApiError(res.status, j?.error ?? `HTTP ${res.status}`, j);
    return { enableTx: j?.enableTx, txDf: j?.txDf };
  },
};

/** A message that opens a QSO with you ("W1XYZ K1ABC", a grid or a plain report), not an R-report, RR73, RRR or 73. */
export function opensQso(msg: string): boolean {
  const w = msg.trim().toUpperCase().split(/\s+/);
  if (w[0] === 'CQ' || (w[1] ?? '').endsWith(';')) return false;
  if (w.length === 2) return true;
  const last = w[w.length - 1]!;
  return w.length === 3 && ((/^[A-R]{2}\d{2}$/.test(last) && last !== 'RR73') || /^[+-]\d{2}$/.test(last));
}

export const NEEDED_LABEL: Record<Exclude<Needed, null>, string> = { entity: 'New DXCC', grid: 'New grid', call: 'Never contacted', band: 'Not contacted on this band', mode: 'Not contacted in this mode' };

/** "14.074.000" */
export const dial = (hz: number) => {
  const s = String(Math.round(hz)).padStart(7, '0');
  return `${s.slice(0, -6)}.${s.slice(-6, -3)}.${s.slice(-3)}`;
};

/** Modes WSJT-X can be switched to from the page. */
export const WSJTX_MODES = ['FT8', 'FT4', 'WSPR', 'JT65', 'JT9', 'Q65', 'FST4', 'MSK144'];

/** Standard dial frequencies (Hz) by mode and band, from WSJT-X's own default list. */
export const DIAL: Record<string, Record<string, number>> = {
  FT8: { '160m': 1_840_000, '80m': 3_573_000, '60m': 5_357_000, '40m': 7_074_000, '30m': 10_136_000, '20m': 14_074_000, '17m': 18_100_000, '15m': 21_074_000, '12m': 24_915_000, '10m': 28_074_000, '6m': 50_313_000, '2m': 144_174_000, '70cm': 432_174_000 },
  FT4: { '80m': 3_575_000, '40m': 7_047_500, '30m': 10_140_000, '20m': 14_080_000, '17m': 18_104_000, '15m': 21_140_000, '12m': 24_919_000, '10m': 28_180_000, '6m': 50_318_000, '2m': 144_170_000 },
  WSPR: { '160m': 1_836_600, '80m': 3_568_600, '60m': 5_364_700, '40m': 7_038_600, '30m': 10_138_700, '20m': 14_095_600, '17m': 18_104_600, '15m': 21_094_600, '12m': 24_924_600, '10m': 28_124_600, '6m': 50_293_000, '2m': 144_489_000 },
  JT65: { '80m': 3_570_000, '40m': 7_076_000, '30m': 10_138_000, '20m': 14_076_000, '17m': 18_102_000, '15m': 21_076_000, '12m': 24_917_000, '10m': 28_076_000, '6m': 50_310_000 },
  JT9: { '80m': 3_572_000, '40m': 7_078_000, '30m': 10_140_000, '20m': 14_078_000, '17m': 18_104_000, '15m': 21_078_000, '12m': 24_919_000, '10m': 28_078_000, '6m': 50_312_000 },
};

/** The band a dial frequency sits in, for the band picker ("20m"), from any mode's list (within 150 kHz). */
export function bandOf(hz: number): string | null {
  for (const m of Object.values(DIAL)) for (const [b, f] of Object.entries(m)) if (Math.abs(f - hz) < 150_000) return b;
  return null;
}

/** Start of the period a decode or transmission belongs to (HHMMSS of today, yesterday's when that is ahead of now), ms. */
export function periodStart(utc: string, now = Date.now()): number {
  if (!/^\d{6}$/.test(utc)) return NaN;
  const day = Math.floor(now / 86400_000) * 86400_000;
  const t = day + (Number(utc.slice(0, 2)) * 3600 + Number(utc.slice(2, 4)) * 60 + Number(utc.slice(4))) * 1000;
  return t > now + 60_000 ? t - 86400_000 : t;
}
/** The same to the half second: WSJT-X sends FT4's 7.5 s as 7. */
const slotStart = (utc: string, p: number, now: number) => { const t = periodStart(utc, now); return p % 1000 ? Math.round(t / p) * p : t; };
/**
 * The last moment an answer to a decode still goes out in the next period: a reply that starts later than this into
 * our slot may be too short to decode. Same rule as the server's (src/features/wsjtx.ts answerDeadline).
 */
export function answerDeadline(utc: string, periodS: number, now = Date.now()): number {
  const p = periodS * 1000;
  // WSJT-X starts a late transmission until 75% of the slot (mainwindow.cpp, fTR < 0.75), skipping what was missed;
  // the other side still decodes it with a second or so lost. The operator's call: up to 1.5 s late on FT8
  // (FT4 0.75 s) is on time; after that the page says the answer goes out late.
  const late = p * 0.1;
  return slotStart(utc, p, now) + p + late;
}
/** A click now waits for the next slot: more than a third of ours has gone (5 s on FT8). The server's rule: TOO_LATE. */
export function waitsForNext(utc: string, periodS: number, now = Date.now()): boolean {
  const p = periodS * 1000, x = (now - slotStart(utc, p, now)) % (2 * p) - p;
  return periodS <= 15 && x >= p / 3;
}
