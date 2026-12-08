// Client for the rigs feature (src/features/rigs/): inventory, live rig state via rigctld, memories, antenna lab.
import { useEffect, useState } from 'react';

export type RigKind = 'transceiver' | 'receiver' | 'accessory';
export type Control = 'rigctld' | 'manual' | 'none';
export type AntStatus = 'up' | 'stored' | 'planned' | 'retired';

export interface Rig {
  id: number; name: string; maker: string; model: string; kind: RigKind; bands: string[]; modes: string[];
  maxPower: number | null; control: Control; rigctld: string; hamlibModel: number | null; civ: string; notes: string;
  channels: number | null; active: boolean; sort: number;
  preset: { antennaId: number | null; antenna: string | null; power: number | null };
  qsos: { count: number; last: string | null };
}
export type RigInput = Partial<Omit<Rig, 'id' | 'active' | 'preset' | 'qsos'>> & { preset?: { antennaId?: number | null; power?: number | null }; active?: boolean };

/** online: rigctld answered. offline: it did not (error says why). unconfigured: control=rigctld but no address yet. */
export type LinkStatus = 'online' | 'offline' | 'unconfigured' | 'manual' | 'none';
export interface RigState {
  id: number; status: LinkStatus;
  /** Hz */ freq?: number; mode?: string; passband?: number;
  /** dB relative to S9 */ strength?: number;
  /** set RF power: fraction 0..1, and watts when the rig's max power is known */ powerLevel?: number; power?: number;
  swr?: number; ptt?: boolean; error?: string; at: string;
}

export interface Antenna { id: number; name: string; type: string; bands: string[]; status: AntStatus; notes: string; sort: number; sweeps: number }
export interface Memory {
  id: number; name: string; /** Hz */ freq: number; mode: string; /** Hz, TX = freq + offset */ offset: number;
  toneMode: '' | 'Tone' | 'TSQL'; tone: number | null; group: string; notes: string; radios: { rig: number; channel: number }[];
}
export type MemoryInput = Partial<Omit<Memory, 'id' | 'radios'>>;
export interface Sweep { id: number; antennaId: number; taken: string; label: string; filename: string; points: [number, number][] }
export interface AbTest { id: number; a: number; b: number; band: string; method: 'sequential' | 'alternating'; start: string; days: number; callsign: string }
export interface AbResult {
  spots: [number, number]; reporters: [number, number]; common: number; snrDelta: number | null; bestDx: [number, number];
  hourly: (number | null)[]; first: string | null; last: string | null;
}
export interface AbOutcome { test: AbTest; day: number; finished: boolean; fetchedAt: string | null; error?: string; result: AbResult | null }

export class RigApiError extends Error { constructor(public status: number, message: string) { super(message); } }

async function req<T>(path: string, init?: RequestInit & { json?: unknown }): Promise<T> {
  const { json, ...rest } = init ?? {};
  const res = await fetch(path, json === undefined ? rest : { ...rest, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(json) });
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
  set: (id: number | 'active', v: { freq?: number; mode?: string; passband?: number }) => req<RigState>(`/api/rigs/${id}/set`, { method: 'POST', json: v }),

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
    return req<{ rows: number; added: number; skipped: number }>(`/api/rigs/memories/import?${q}`, text(csv));
  },
  chirpUrl: (rig?: number) => `/api/rigs/memories.csv${rig ? `?rig=${rig}` : ''}`,

  sweeps: (antenna?: number) => req<Sweep[]>(`/api/rigs/sweeps${antenna ? `?antenna=${antenna}` : ''}`),
  addSweep: (antenna: number, s1p: string, name: string) => req<Sweep>(`/api/rigs/antennas/${antenna}/sweeps?name=${encodeURIComponent(name)}`, text(s1p)),
  removeSweep: (id: number) => req<{ ok: true }>(`/api/rigs/sweeps/${id}`, { method: 'DELETE' }),
  abTests: () => req<{ callsign: string; tests: AbTest[] }>('/api/rigs/abtests'),
  createAbTest: (t: { a: number; b: number; band: string; method: AbTest['method']; days?: number; start?: string }) => req<AbTest>('/api/rigs/abtests', { method: 'POST', json: t }),
  removeAbTest: (id: number) => req<{ ok: true }>(`/api/rigs/abtests/${id}`, { method: 'DELETE' }),
  abResult: (id: number) => req<AbOutcome>(`/api/rigs/abtests/${id}/result`),
};

/** Live state of one rig ('active' follows the active rig) from the server-sent event stream. */
export function useRigState(id: number | 'active' | null): RigState | undefined {
  const [s, setS] = useState<RigState>();
  useEffect(() => {
    setS(undefined);
    if (id === null) return;
    const es = new EventSource(`/api/rigs/${id}/stream`);
    es.onmessage = (e) => { try { setS(JSON.parse(e.data as string) as RigState); } catch { /* ignore */ } };
    return () => es.close();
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
    const es = new EventSource('/api/rigs/stream');
    es.onmessage = (e) => { try { setS(JSON.parse(e.data as string) as Record<number, RigState>); } catch { /* ignore */ } };
    return () => es.close();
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
