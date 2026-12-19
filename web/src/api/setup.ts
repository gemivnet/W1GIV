// First-run setup, settings and the station computer: /api/setup, /api/settings, /api/station/* (src/features/setup.ts, station.ts).
import { ApiError, netFetch } from '../api';

async function req<T>(path: string, method = 'GET', body?: unknown, headers: Record<string, string> = {}): Promise<T> {
  const init: RequestInit = { method, headers: { ...headers } };
  if (body instanceof Blob || body instanceof ArrayBuffer) init.body = body as BodyInit;
  else if (body !== undefined) { init.body = JSON.stringify(body); (init.headers as Record<string, string>)['Content-Type'] = 'application/json'; }
  const res = await netFetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return j as T;
}

export interface SetupState {
  needed: boolean;
  supervised: boolean;
  steps: {
    profile: { done: boolean; stations: number; live: number; callsign: string | null };
    lotw: { done: boolean; username: string | null };
    certificate: { done: boolean; active: { call: string; expires?: string; qsoFrom?: string }[]; requests: string[]; error?: string };
    qrz: { done: boolean; books: string[]; xml: boolean };
    clublog: { done: boolean };
    hamqth: { done: boolean };
    wrl: { done: boolean };
    station: { done: boolean; agents: number; online: number };
    operator: { done: boolean; at: string | null; licenseClass: string | null; psk: boolean };
  };
}

export type SettingSource = 'environment' | 'app' | 'unset' | 'unreadable';
export interface Setting { key: string; group: 'operator' | 'lotw' | 'qrz' | 'clublog' | 'hamqth' | 'wrl' | 'server' | 'feeds'; label: string; help: string; secret: boolean; restart: boolean; choices?: { value: string; label: string }[]; source: SettingSource; value?: string; hint?: string }

export interface RadioConfig { model: number; port: string; baud?: number; civ?: string; rigctldPort?: number; extra?: string }
export interface CivConfig { port: string; baud?: number; radios: { model: string; address?: string; tcp: number }[] }
export interface StationConfig {
  radio?: RadioConfig; civ?: CivConfig; audio?: { playback?: string; capture?: string }; wsjtx?: { path?: string; manage?: boolean };
  jobs?: { drive?: boolean; noise?: boolean; vna?: boolean; clock?: boolean }; udp?: string; autoUpdate?: boolean;
}
export interface Agent {
  id: number; name: string; platform: string | null; host: string | null; version: string | null; pairedAt: string; lastSeen: string | null;
  online: boolean; upToDate: boolean; config: StationConfig;
  devices: { serial?: { path: string; name?: string; vid?: string; pid?: string }[]; playback?: string[]; capture?: string[] } | null;
  wsjtx: { found?: boolean; path?: string; version?: string; running?: boolean } | null;
  hamlib: { found?: boolean; path?: string; version?: string } | null;
  radio: { present?: boolean; answering?: boolean; detail?: string } | null;
  civ: { port: string; radios: { model: string; address: string; tcp: number; answering: boolean | null; detail?: string }[] } | null;
  addresses: string[];
  jobs: Record<string, { state: string; detail?: string }> | null;
  models: { model: number; maker: string; name: string }[] | null;
  problems: string[];
  update: { state?: string; detail?: string } | null;
}
export interface Idle { idle: boolean; reason: string; lastTx: string | null }

export const setupApi = {
  state: () => req<SetupState>('/api/setup'),
  settings: () => req<{ settings: Setting[]; supervised: boolean }>('/api/settings'),
  save: (changes: Record<string, string | null>) => req<{ changed: string[]; restart: string[]; settings: Setting[] }>('/api/settings', 'PUT', changes),
  testLotw: (b: { username?: string; password?: string } = {}) => req<{ ok: boolean; error?: string }>('/api/settings/test/lotw', 'POST', b),
  requestCert: (b: Record<string, string | number>) => req<{ file: string; download: string }>('/api/setup/certificate/request', 'POST', b),
  uploadCert: (file: File, p12Password?: string) => req<{ installed: boolean; detail: string }>(`/api/setup/certificate/upload?name=${encodeURIComponent(file.name)}`, 'POST', file, p12Password ? { 'X-P12-Password': p12Password, 'Content-Type': 'application/octet-stream' } : { 'Content-Type': 'application/octet-stream' }),
  restart: () => req<{ restarting: boolean }>('/api/restart', 'POST', {}),
  operator: (b: { ack: true; licenseClass: string; psk: boolean }) => req<{ ok: true }>('/api/setup/operator', 'POST', b),
  version: () => req<{ version: string; commit: string | null; schema: number; source: string; stations?: { name: string; version: string | null; online: boolean }[] }>('/api/version'),
};

export const stationApi = {
  agents: () => req<{ agents: Agent[]; server: { version: string }; idle: Idle }>('/api/station/agents'),
  pairCode: () => req<{ code: string; expiresAt: string }>('/api/station/pair-code', 'POST', {}),
  update: (id: number, b: { name?: string; config?: StationConfig }) => req<Agent>(`/api/station/agents/${id}`, 'PUT', b),
  unpair: (id: number) => req<{ ok: true }>(`/api/station/agents/${id}`, 'DELETE'),
};

/** Where the station app comes from for this server's version. */
export const REPO_URL = 'https://github.com/gemivnet/W1GIV';
export const DOCS_URL = 'https://w1giv.com';
export const installerUrl = (v: string) => `${REPO_URL}/releases/download/v${v}/W1GIV-Station-Setup-${v}.exe`;
export const releaseUrl = (v: string) => `${REPO_URL}/releases/tag/v${v}`;
export const isRelease = (v: string) => /^\d+\.\d+\.\d+(-[\w.]+)?$/.test(v) && v !== '0.0.0';
