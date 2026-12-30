// SSTV on the Digital page (src/features/sstv/): switch over, the picture coming in, the gallery, cards to send, the ISS.
import { ApiError, netFetch } from '../api';

export interface SstvBand { band: string; freq: number; refused: string | null }
export interface SstvMode { id: string; name: string; width: number; height: number; seconds: number; send: boolean }
export interface SstvSend {
  id: number; mode: string; name: string; to: string | null; kind: string; state: 'queued' | 'playing' | 'done' | 'stopped' | 'error';
  seconds: number; error: string | null; imageId: number | null; elapsedS: number; endedAt: string | null;
}
export interface SstvTrack {
  status: 'waiting' | 'tracking' | 'done' | 'stopped' | 'error'; error?: string; aos: string; los: string; maxEl: number; el: number | null; az: number | null;
  down: { hz: number; mode: string } | null; restore?: { ok: boolean; warnings: string[] }; listen?: { hz: number; mode: string };
}
export interface SstvState {
  on: { since: string; band: string; freq: number; back: { freq: number; mode: string } | null } | null;
  held: string | null;
  bands: SstvBand[];
  rig: { freq: number; mode: string | null; band: string | null; refused: string | null } | null;
  station: { online: boolean; audio: boolean; listening: boolean; canPlay: boolean; device: string | null; error: string | null };
  listening: boolean;
  live: { mode: string; name: string; width: number; height: number; lines: number; at: string | null; shift: number; seconds: number } | null;
  last: number | null;
  send: SstvSend | null;
  iss: { track: SstvTrack | null; next: { aos: string; los: string; maxEl: number } | null; freqs: number[] };
  modes: SstvMode[];
  license: string | null;
  notice: string | null;
}
export interface SstvImage {
  id: number; at: string; dir: 'rx' | 'tx'; mode: string; name: string; freq: number | null; call: string | null; to: string | null;
  width: number; height: number; lines: number; partial: boolean; shift: number | null; kind: string | null; qsoId: number | null; state: string | null;
}
export interface SstvPhoto { id: number; at: string; name: string; mime: string; bytes: number }

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await netFetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return j as T;
}
const post = <T>(path: string, body: unknown = {}) => req<T>(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

export const sstvApi = {
  state: () => req<SstvState>('/api/sstv'),
  on: (band?: string) => post<{ on: SstvState['on'] }>('/api/sstv/on', band ? { band } : {}),
  off: () => post<{ back: { freq: number; mode: string } | null }>('/api/sstv/off'),
  images: (dir?: 'rx' | 'tx', before?: number) => req<{ images: SstvImage[] }>(`/api/sstv/images?limit=24${dir ? `&dir=${dir}` : ''}${before ? `&before=${before}` : ''}`).then((r) => r.images),
  linkQso: (id: number, qsoId: number) => post<{ ok: true }>(`/api/sstv/images/${id}/qso`, { qsoId }),
  photos: () => req<{ photos: SstvPhoto[] }>('/api/sstv/photos').then((r) => r.photos),
  addPhoto: (file: File) => req<{ id: number; name: string }>(`/api/sstv/photos?name=${encodeURIComponent(file.name)}`, { method: 'POST', headers: { 'Content-Type': file.type }, body: file }),
  deletePhoto: (id: number) => req<{ ok: true }>(`/api/sstv/photos/${id}`, { method: 'DELETE' }),
  send: (b: { mode: string; width: number; height: number; rgb: string; kind: string; to?: string }) => post<{ id: number; seconds: number; imageId: number }>('/api/sstv/send', b),
  stop: () => post<{ stopped: boolean }>('/api/sstv/stop'),
  iss: (hz: number) => post<{ track: SstvTrack }>('/api/sstv/iss', { hz }),
  issStop: () => post<{ track: SstvTrack }>('/api/sstv/iss/stop'),
};

export const imageUrl = (id: number) => `/api/sstv/images/${id}.png`;
export const photoUrl = (id: number) => `/api/sstv/photos/${id}`;

/** The mode a reply goes in: the received picture's, when it can be sent; else Scottie 1. */
export function replyMode(received: string | null | undefined, modes: SstvMode[]): string {
  const m = modes.find((x) => x.id === received);
  return m && m.send ? m.id : 'S1';
}

/** What a card says, by kind: the three lines drawn over the photo. */
export function cardLines(kind: 'cq' | 'reply' | '73' | 'photo', my: { call: string; grid: string }, to: string, rst: string): [string, string, string] {
  const t = to.trim().toUpperCase();
  switch (kind) {
    case 'cq': return [`CQ CQ`, `de ${my.call}`, my.grid ? `Grid ${my.grid.slice(0, 4)}` : ''];
    case 'reply': return [t ? `${t} de ${my.call}` : `de ${my.call}`, `UR ${rst || '595'}`, my.grid ? `Grid ${my.grid.slice(0, 4)}` : ''];
    case '73': return [t ? `${t} de ${my.call}` : `de ${my.call}`, 'TNX QSO 73', ''];
    default: return [my.call, '', ''];
  }
}
