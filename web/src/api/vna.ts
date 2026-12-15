// Client for the NanoVNA feature (src/features/vna/): the analyser on the shack PC, driven from the site.
import { netFetch } from '../api';

export type Kind = 'resonant' | 'multiband' | 'broadband';
export type Level = 'ok' | 'watch' | 'changed';
export interface SweepSpec { name: string; start: number; stop: number; points: number; analyze?: string[] }
export interface Profile {
  kind: Kind; bands: string[]; sweeps: SweepSpec[]; bandPoints: number; bandMargin: number; average: number; dtfSweep: string | null;
  markers: number[]; z0: number; coax: { type: string; lengthFt: number | null; vf: number }; location: string; connect: string;
  thresholds: { gammaWatch: number; gammaChange: number; dipShiftPct: number; dtfNewDb: number };
}
export interface Profiles {
  templates: Record<string, string>;
  coax: Record<string, { label: string; vf: number; z0: number }>;
  bands: string[];
  profiles: { antennaId: number; profile: Profile }[];
}
export interface Job { id: number; kind: 'calibrate' | 'measure'; label: string; started: string; finished?: string; done: number; total: number; text: string; error?: string; result?: Record<string, unknown> }
export interface VnaStatus {
  agent: { online: boolean; present: boolean; port: string | null; error: string | null; host: string; lastSeen: string | null };
  device: { board: string; firmware: string; maxPoints: number; rescans?: number; lastBad?: { at: string; cmd: string; rows: number; expected: number; text: string } | null } | null;
  job: Job | null; live: boolean; calibrating: { done: string[]; grids: number } | null;
  calibration: { grid: string; start: number; stop: number; points: number; taken: string; ageDays: number; device: string; loadRlDb: number | null }[];
  txHeld: string | null;
}
export interface ScanItem { id: number; antennaId: number; taken: string; location: string; source: string; note: string; baseline: boolean; pinned: boolean; /** Calibrated within a day before the scan, longer ago, or not known. */ cal: 'fresh' | 'old' | 'none'; calTaken: string | null; /** When this antenna's setup last changed after the scan. */ changedSince: string | null }
export interface Z { r: number; x: number }
export interface AtAntenna { at: number; coaxDb: number; swrShack: number; swrAntenna: number; lossDb: number; reachPct: number; lengthFt: number; lengthFrom: 'profile' | 'echo'; uncertain: boolean; gated?: { lo: number; hi: number; magShack: number }; swrRange?: [number, number]; reachRange?: [number, number] }
export interface BandRow {
  band: string; lo: number; hi: number; sweep: string; swrLo: number; swrMid: number; swrHi: number; swrBest: number; fBest: number; swrWorst: number;
  swrMedian: number; pctLe2: number; zBest: Z | null; bw2: [number, number, boolean, boolean] | null; dip: { f: number; swr: number } | null;
  deepest: { f: number; swr: number } | null; tuner: string; atAntenna: AtAntenna | null;
}
export interface Finding { item: string; before: string; now: string; change: string; level: Level; hint?: string }
export interface Analysis {
  scan: { id: number; antennaId: number; antenna: string; taken: string; location: string; source: string; sourceLabel: string; note: string; meta: Record<string, unknown>; spots: { f: number; z: [number, number]; label?: string }[] };
  profile: { kind: Kind; z0: number; coax: Profile['coax'] };
  bands: BandRow[];
  dips: Record<string, { f: number; swr: number; z: Z | null }[]>;
  markers: { f: number; swr: number; rl: number; z: Z | null }[];
  sweeps: { name: string; start: number; stop: number; f: number[]; swr: number[]; smith: [number, number][] | null; bands: string[] }[];
  overlays: { role: 'baseline' | 'previous'; name: string; f: number[]; swr: number[] }[];
  dtf: { ft: number[]; db: number[]; peaks: { ft: number; db: number }[]; resFt: number; farEndFt: number | null; vf: number } | null;
  spikes?: { sweep: string; f: number }[];
  comparisons: { role: 'baseline' | 'previous'; scan: { id: number; taken: string; note: string; source: string }; findings: Finding[]; level: Level }[];
  verdict: Level | null;
}
export interface LiveFrame { f: number[]; swr: number[]; best: { f: number; swr: number }; calibrated: 'exact' | 'interpolated' | null; z0: number; markers: number[] }

export class VnaApiError extends Error { constructor(public status: number, message: string) { super(message); } }
async function req<T>(path: string, init?: RequestInit & { json?: unknown }): Promise<T> {
  const { json, ...rest } = init ?? {};
  const res = await netFetch(path, json === undefined ? rest : { ...rest, method: rest.method ?? 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(json) });
  const text = await res.text();
  let body: unknown = text;
  try { body = JSON.parse(text); } catch { /* text */ }
  if (!res.ok) throw new VnaApiError(res.status, (body as { error?: string })?.error ?? `HTTP ${res.status}`);
  return body as T;
}

export const vnaApi = {
  status: () => req<VnaStatus>('/api/vna/status'),
  profiles: () => req<Profiles>('/api/vna/profiles'),
  saveProfile: (antenna: number, body: { template: string } | { profile: Profile }) => req<{ profile: Profile }>(`/api/vna/profiles/${antenna}`, { method: 'PUT', json: body }),
  calibrate: (standard: 'open' | 'short' | 'load', antennas?: number[]) => req<Job>('/api/vna/calibrate', { json: { standard, antennas } }),
  cancelCal: () => req<{ ok: true }>('/api/vna/calibrate/cancel', { json: {} }),
  measure: (antenna: number, location: string, note: string) => req<Job>('/api/vna/measure', { json: { antenna, location, note } }),
  job: () => req<{ job: Job | null }>('/api/vna/job'),
  live: (antenna: number, sweep: string) => req<LiveFrame>('/api/vna/live', { json: { antenna, sweep } }),
  scans: (antenna: number) => req<ScanItem[]>(`/api/vna/scans?antenna=${antenna}`),
  scan: (id: number) => req<Analysis>(`/api/vna/scans/${id}`),
  removeScan: (id: number) => req<{ ok: true }>(`/api/vna/scans/${id}`, { method: 'DELETE' }),
  setBaseline: (id: number) => req<{ ok: true }>(`/api/vna/scans/${id}/baseline`, { json: {} }),
  /** A .s1p file (text) or a field capture / saved scan (JSON). */
  importFile: (antenna: number, name: string, text: string, location: string) => req<{ id: number; duplicate?: boolean }>(
    `/api/vna/import?antenna=${antenna}&name=${encodeURIComponent(name)}${location ? `&location=${encodeURIComponent(location)}` : ''}`,
    { method: 'POST', headers: { 'Content-Type': text.trimStart().startsWith('{') ? 'application/json' : 'text/plain' }, body: text }),
};
