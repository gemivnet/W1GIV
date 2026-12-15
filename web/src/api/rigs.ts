// Client for the rigs feature (src/features/rigs/): inventory, live rig state via rigctld, memories, antenna lab.
import { netFetch } from '../api';
import { useEffect, useState } from 'react';
import { DIAL } from './wsjtx';

export type RigKind = 'transceiver' | 'receiver' | 'accessory';
export type Control = 'rigctld' | 'manual' | 'none';
export type AntStatus = 'up' | 'stored' | 'planned' | 'retired';

export interface Rig {
  id: number; name: string; maker: string; model: string; kind: RigKind; bands: string[]; modes: string[];
  maxPower: number | null; control: Control; rigctld: string; hamlibModel: number | null; civ: string; notes: string;
  channels: number | null; active: boolean; sort: number;
  /** Receive coverage in MHz ranges, "0.03-199.999, 400-470"; '' = not known. */
  coverage: string;
  preset: { antennaId: number | null; antenna: string | null; power: number | null };
  qsos: { count: number; last: string | null };
}
export type RigInput = Partial<Omit<Rig, 'id' | 'active' | 'preset' | 'qsos'>> & { preset?: { antennaId?: number | null; power?: number | null }; active?: boolean };

/** online: rigctld answered. offline: it did not (error says why). unconfigured: control=rigctld but no address yet. */
export type LinkStatus = 'online' | 'offline' | 'unconfigured' | 'manual' | 'none';
export interface RigState {
  id: number; status: LinkStatus;
  /** Hz */ freq?: number; mode?: string; passband?: number;
  /** Something the server did on its own with the last change (lowered power for the 60 m rules). */ notice?: string;
  /** dB relative to S9 */ strength?: number;
  /** set RF power: fraction 0..1, and watts when the rig's max power is known */ powerLevel?: number; power?: number;
  swr?: number; fwd?: number; alc?: number; ptt?: boolean; error?: string; at: string;
  /** Set by the page, not the server: the station server itself stopped answering, so the rest is the last known. */
  unreachable?: boolean;
}

export interface Antenna { id: number; name: string; type: string; bands: string[]; status: AntStatus; notes: string; sort: number; sweeps: number }
export interface Memory {
  id: number; name: string; /** Hz */ freq: number; mode: string; /** Hz, TX = freq + offset */ offset: number;
  toneMode: '' | 'Tone' | 'TSQL'; tone: number | null; group: string; notes: string; radios: { rig: number; channel: number }[];
}
export type MemoryInput = Partial<Omit<Memory, 'id' | 'radios'>>;
export interface Sweep { id: number; antennaId: number; taken: string; label: string; filename: string; points: [number, number][] }

/** A rig the server can steer: control is rigctld and it has a rigctld address. */
export const rigControllable = (r: Pick<Rig, 'control' | 'rigctld'>) => r.control === 'rigctld' && !!r.rigctld.trim();
/** The one line every screen shows when a control button is disabled; '' when the rig can be controlled. */
export function rigControlWhy(r?: Pick<Rig, 'control' | 'rigctld'> | null): string {
  if (!r) return 'No active rig. Pick one on the Rigs page.';
  if (r.control !== 'rigctld') return 'This radio is not computer controlled. Set Control on the Rigs page.';
  if (!r.rigctld.trim()) return 'Set its address on the Rigs page.';
  return '';
}

/** CHIRP import: rejected rows with the reason, and rows moved to another channel because their Location was taken or invalid. */
export interface ChirpImport { rows: number; added: number; skipped: number; rejected?: string[]; moved?: { name: string; location: number | null; channel: number }[] }

export class RigApiError extends Error { constructor(public status: number, message: string) { super(message); } }

async function req<T>(path: string, init?: RequestInit & { json?: unknown }): Promise<T> {
  const { json, ...rest } = init ?? {};
  const res = await netFetch(path, json === undefined ? rest : { ...rest, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(json) });
  const text = await res.text();
  let body: unknown = text;
  try { body = JSON.parse(text); } catch { /* text */ }
  if (!res.ok) throw new RigApiError(res.status, (body as { error?: string })?.error ?? `HTTP ${res.status}`);
  return body as T;
}
const text = (body: string) => ({ method: 'POST', headers: { 'Content-Type': 'text/plain' }, body });

export const rigsApi = {
  list: () => req<Rig[]>('/api/rigs'),
  active: () => req<Rig>('/api/rigs/active'),
  create: (r: RigInput) => req<Rig>('/api/rigs', { method: 'POST', json: r }),
  update: (id: number, r: RigInput) => req<Rig>(`/api/rigs/${id}`, { method: 'PUT', json: r }),
  remove: (id: number) => req<{ ok: true }>(`/api/rigs/${id}`, { method: 'DELETE' }),
  activate: (id: number) => req<Rig>(`/api/rigs/${id}/activate`, { method: 'POST' }),
  importInventory: (doc: unknown) => req<unknown>('/api/rigs/import', { method: 'POST', json: doc }),
  /** One reading (also keeps the server polling the rig for ~5 s). id may be 'active'. */
  state: (id: number | 'active') => req<RigState>(`/api/rigs/${id}/state`),
  /** Tune through rigctld. freq in Hz, mode a hamlib mode (USB, LSB, CW, AM, FM, PKTUSB...). Returns the new state. */
  /** Power alone: the server holds it until a transmission ends; ask again when one outlasts the request (WSPR). */
  setPower: async (id: number | 'active', power: number): Promise<RigState> => {
    for (let n = 1; ; n++) {
      try { return await rigsApi.set(id, { power }); } catch (e) { if ((e as { status?: number }).status !== 409 || n >= 4) throw e; }
    }
  },
  set: (id: number | 'active', v: { freq?: number; mode?: string; passband?: number; power?: number }) => req<RigState>(`/api/rigs/${id}/set`, { method: 'POST', json: v }),

  antennas: () => req<Antenna[]>('/api/rigs/antennas'),
  createAntenna: (a: Partial<Antenna>) => req<Antenna>('/api/rigs/antennas', { method: 'POST', json: a }),
  updateAntenna: (id: number, a: Partial<Antenna>) => req<Antenna>(`/api/rigs/antennas/${id}`, { method: 'PUT', json: a }),
  removeAntenna: (id: number) => req<{ ok: true }>(`/api/rigs/antennas/${id}`, { method: 'DELETE' }),

  memories: () => req<Memory[]>('/api/rigs/memories'),
  createMemory: (m: MemoryInput) => req<Memory>('/api/rigs/memories', { method: 'POST', json: m }),
  updateMemory: (id: number, m: MemoryInput) => req<Memory>(`/api/rigs/memories/${id}`, { method: 'PUT', json: m }),
  removeMemory: (id: number) => req<{ ok: true }>(`/api/rigs/memories/${id}`, { method: 'DELETE' }),
  assign: (id: number, rig: number, channel?: number) => req<{ rig: number; channel: number }>(`/api/rigs/memories/${id}/radios`, { method: 'POST', json: { rig, channel } }),
  unassign: (id: number, rig: number) => req<{ ok: true }>(`/api/rigs/memories/${id}/radios/${rig}`, { method: 'DELETE' }),
  importChirp: (csv: string, opts: { group?: string; rig?: number } = {}) => {
    const q = new URLSearchParams();
    if (opts.group) q.set('group', opts.group);
    if (opts.rig) q.set('rig', String(opts.rig));
    return req<ChirpImport>(`/api/rigs/memories/import?${q}`, text(csv));
  },
  /** Put a whole library group in a radio's channel plan; what it cannot receive, decode or fit is listed. */
  planGroup: (rig: number, group: string) => req<{ added: number; already: number; outside: string[]; mode: string[]; full: string[] }>('/api/rigs/memories/plan', { method: 'POST', json: { rig, group } }),
  chirpUrl: (rig?: number) => `/api/rigs/memories.csv${rig ? `?rig=${rig}` : ''}`,

  sweeps: (antenna?: number) => req<Sweep[]>(`/api/rigs/sweeps${antenna ? `?antenna=${antenna}` : ''}`),
  addSweep: (antenna: number, s1p: string, name: string) => req<Sweep>(`/api/rigs/antennas/${antenna}/sweeps?name=${encodeURIComponent(name)}`, text(s1p)),
  removeSweep: (id: number) => req<{ ok: true }>(`/api/rigs/sweeps/${id}`, { method: 'DELETE' }),
};

/**
 * An EventSource that comes back. The browser retries a dropped stream by itself, but an error reply (the proxy's
 * 502 while the server restarts for a deploy) closes it for good: the page then showed stale readings, and no
 * transmit box, until a reload. Here a closed stream is opened again 3 s later, for as long as the page wants it.
 */
function stream(url: string, onData: (d: unknown) => void, onDown?: () => void): () => void {
  let es: EventSource | undefined, timer: ReturnType<typeof setTimeout> | undefined, stopped = false;
  const open = () => {
    if (stopped) return;
    es = new EventSource(url);
    es.onmessage = (e) => { try { onData(JSON.parse(e.data as string)); } catch { /* ignore */ } };
    es.onerror = () => {
      onDown?.();
      if (es?.readyState === EventSource.CLOSED) { clearTimeout(timer); timer = setTimeout(open, 3000); }
    };
  };
  open();
  return () => { stopped = true; clearTimeout(timer); es?.close(); };
}

/**
 * One stream per address for the whole tab, however many parts of the page read it, and none while the tab is hidden.
 * A browser opens six connections to a server at most, over all its tabs, and a stream holds one for good: with one
 * per component, two tabs left none for the Halt button.
 */
interface Shared { last?: unknown; down: boolean; users: Set<(d: unknown, down: boolean) => void>; stop: () => void }
const streams = new Map<string, Shared>();

export function sharedStream(url: string, on: (d: unknown, down: boolean) => void): () => void {
  let s = streams.get(url);
  if (!s) {
    const me: Shared = { down: false, users: new Set(), stop: () => undefined };
    s = me;
    streams.set(url, me);
    const tell = () => { for (const u of [...me.users]) u(me.last, me.down); };
    let close: (() => void) | undefined;
    const seen = () => {
      const hidden = typeof document !== 'undefined' && document.hidden;
      if (hidden) { close?.(); close = undefined; }
      else close ??= stream(url, (d) => { me.last = d; me.down = false; tell(); }, () => { me.down = true; tell(); });
    };
    seen();
    if (typeof document !== 'undefined') document.addEventListener('visibilitychange', seen);
    me.stop = () => { close?.(); if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', seen); };
  }
  const st = s;
  st.users.add(on);
  if (st.last !== undefined || st.down) on(st.last, st.down);
  return () => {
    st.users.delete(on);
    if (!st.users.size && streams.get(url) === st) { streams.delete(url); st.stop(); }
  };
}

/** Live state of one rig ('active' follows the active rig) from the server-sent event stream. */
export function useRigState(id: number | 'active' | null): RigState | undefined {
  const [s, setS] = useState<RigState>();
  useEffect(() => {
    setS(undefined);
    if (id === null) return;
    // the stream itself broke (server down, network gone): keep the last reading but say it is not current
    return sharedStream(`/api/rigs/${id}/stream`, (d, down) => setS(down ? { ...((d as RigState | undefined) ?? { id: 0, status: 'offline', at: '' }), unreachable: true } : d as RigState));
  }, [id]);
  return s;
}

/** The active rig's live state (frequency, mode, S meter, power, SWR); status tells online / offline / manual. */
export const useActiveRigState = () => useRigState('active');

/** Tune the active rig. */
export const setActiveRig = (v: { freq?: number; mode?: string; passband?: number }) => rigsApi.set('active', v);

/** Every rig's live state keyed by id, from one stream. */
export function useAllRigStates(): Record<number, RigState> {
  const [s, setS] = useState<Record<number, RigState>>({});
  useEffect(() => {
    return sharedStream('/api/rigs/stream', (d, down) => {
      const all = (d ?? {}) as Record<number, RigState>;
      setS(down ? Object.fromEntries(Object.entries(all).map(([k, v]) => [k, { ...v, unreachable: true }])) : all);
    });
  }, []);
  return s;
}

// ---------- formatting shared by screens ----------

/** 14074000 -> "14.074.00" (MHz.kHz.10 Hz, the radio-face style the screens use). */
export function fmtFreq(hz: number): string {
  const mhz = Math.floor(hz / 1e6), khz = Math.floor((hz % 1e6) / 1e3), ten = Math.floor((hz % 1e3) / 10);
  return `${mhz}.${String(khz).padStart(3, '0')}.${String(ten).padStart(2, '0')}`;
}
/** 146520000 -> "146.520" */
export const fmtMhz = (hz: number, dec = 3) => (hz / 1e6).toFixed(dec);
/** dB over S9 -> "S7", "S9+20" */
export function fmtS(db: number): string {
  if (db > 0) return `S9+${Math.round(db / 10) * 10 || Math.round(db)}`;
  return `S${Math.max(0, Math.min(9, Math.round(9 + db / 6)))}`;
}
export const fmtOffset = (hz: number) => (hz ? `${hz > 0 ? '+' : '−'}${+(Math.abs(hz) / 1e6).toFixed(4)}` : '');

const DATA_MODES = /^(PKT|FT8|FT4|JS8|PSK|RTTY|MFSK|OLIVIA|JT|WSPR|Q65|MSK|DIGI|DATA)/;
/** The rig mode family a spot or mode name needs: CW, SSB, AM, FM or DATA (data runs over SSB). */
export function modeFamily(mode: string): 'CW' | 'SSB' | 'AM' | 'FM' | 'DATA' | '' {
  const m = mode.toUpperCase();
  if (!m) return '';
  if (m.startsWith('CW')) return 'CW';
  if (m === 'SSB' || m === 'USB' || m === 'LSB' || m === 'PHONE') return 'SSB';
  if (m === 'AM') return 'AM';
  if (m.includes('FM')) return 'FM';
  if (DATA_MODES.test(m)) return 'DATA';
  return '';
}

/** Can this rig transmit on the band (ADIF style, 20M) in that mode? An unknown mode only checks the band. */
export function rigCanWork(r: Pick<Rig, 'kind' | 'bands' | 'modes'>, band: string, mode: string): boolean {
  if (r.kind !== 'transceiver') return false;
  if (!r.bands.some((b) => b.toUpperCase() === band.toUpperCase())) return false;
  const fam = modeFamily(mode);
  if (!fam) return true;
  const has = new Set(r.modes.map((m) => modeFamily(m) || m.toUpperCase()));
  return fam === 'DATA' ? has.has('DATA') || has.has('SSB') : has.has(fam);
}

/**
 * A tune point's SWR, only when RF went out (1 W or more forward, or a rig that cannot read forward power): an IC-7100
 * with no carrier reads SWR 1.0, which is not a perfect match. Older stored checks have exactly that.
 */
export const tuneSwr = (p: { swr: number | null; fwd: number | null }): number | null =>
  p.swr === null ? null : p.fwd === null || p.fwd >= 1 ? p.swr : null;

/** US 60 m channel centres (kHz); the USB dial is 1.5 kHz below each. */
const CH60 = [5332, 5348, 5373, 5405];

/**
 * A spot (kHz, its mode) as a rigctld tune request: Hz and a hamlib mode (sideband by the usual convention).
 * FT8 and FT4 spots go to the standard dial for the band (the spot is the signal, the dial sits below it), and a
 * 60 m spot in a channel goes to where the rules want the radio: USB voice and data at the channel dial, CW on the
 * channel centre, whichever of the two the spotter wrote down.
 */
export function spotTune(khz: number, mode: string): { freq: number; mode?: string } {
  const fam = modeFamily(mode);
  const sideband = khz >= 10_000 || (khz >= 5_250 && khz <= 5_450) ? 'USB' : 'LSB';
  const m = fam === 'CW' ? 'CW' : fam === 'SSB' ? sideband : fam === 'DATA' ? 'PKTUSB' : fam || undefined;
  const ch = khz >= 5_250 && khz <= 5_450 ? CH60.find((c) => khz >= c - 1.8 && khz <= c + 1.4) : undefined;
  if (ch !== undefined) return { freq: Math.round((m === 'CW' ? ch : ch - 1.5) * 1000), mode: m === 'CW' ? 'CW' : m === 'PKTUSB' ? 'PKTUSB' : 'USB' };
  const wsjt = /^(FT8|FT4)$/.test(mode.toUpperCase()) ? DIAL[mode.toUpperCase()] : undefined;
  if (wsjt) {
    // the dial for this band whose 3 kHz passband holds the spot
    const dial = Object.values(wsjt).find((d) => khz * 1000 >= d && khz * 1000 <= d + 3_000);
    if (dial) return { freq: dial, mode: 'PKTUSB' };
  }
  return { freq: Math.round(khz * 1000), mode: m };
}

/**
 * A frequency as typed, in MHz: "14.074", "14,074", "14.074.000" (dots as thousands), "14074" (kHz) and
 * "14074000" (Hz) all give 14.074. Null when it is not a frequency.
 */
export function parseMhz(text: string): number | null {
  const t = text.trim().replace(/\s+/g, '').replace(/(mhz|khz|hz)$/i, '');
  if (!/^[\d.,]+$/.test(t)) return null;
  const parts = t.replace(/,/g, '.').split('.');
  let v = Number(parts.length > 1 ? `${parts[0]}.${parts.slice(1).join('')}` : parts[0]);
  if (!Number.isFinite(v) || v <= 0) return null;
  if (parts.length === 1 && v >= 1_300_000) v /= 1e6; // Hz
  else if (parts.length === 1 && v >= 1_300) v /= 1e3; // kHz
  if (!(v >= 0.1 && v < 1_300)) return null;
  return Math.round(v * 1e6) / 1e6;
}

/** Watts as typed ("9.1", "9,1", "50 W"); null when it is not a number. */
export function parseWatts(text: string): number | null {
  const t = text.trim().replace(/\s*w$/i, '').replace(',', '.');
  if (!/^\d+(\.\d+)?$/.test(t)) return null;
  return Number(t);
}

// ── Reading and writing a radio's memories over rigctld (a job on the server, polled) ──
export interface ChannelResult {
  channel: number; name?: string; freq?: number; ok: boolean; verified?: boolean; warnings: string[]; error?: string;
  /** What the channel held before it was overwritten (null = it was blank); absent when it could not be read. */
  previous?: { freq: number; mode: string } | null;
}
export interface ReadChannel { channel: number; freq: number; mode: string; offset: number; toneMode: '' | 'Tone' | 'TSQL'; tone: number | null }
export interface RadioJob {
  rig: number; kind: 'write' | 'read'; status: 'running' | 'done' | 'error'; error?: string;
  total: number; done: number; results: ChannelResult[]; read: ReadChannel[]; startedAt: string; endedAt: string | null;
  /** Which memory group (bank) the job used, in words. */
  note?: string;
  /** How putting the VFO back went (ok = the frequency read back matches). */
  restore?: { ok: boolean; warnings: string[] };
}
export const radioApi = {
  job: (rig: number) => req<{ job: RadioJob | null }>(`/api/rigs/${rig}/radio`),
  write: (rig: number) => req<RadioJob>(`/api/rigs/${rig}/radio/write`, { method: 'POST', json: {} }),
  read: (rig: number) => req<RadioJob>(`/api/rigs/${rig}/radio/read`, { method: 'POST', json: {} }),
  importRead: (rig: number) => req<{ added: number; skipped: number }>(`/api/rigs/${rig}/radio/import`, { method: 'POST', json: {} }),
};
