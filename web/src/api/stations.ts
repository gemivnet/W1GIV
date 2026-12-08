// Station profiles editing: /api/stations (stations.yaml on the server) and a mobile profile's position.
import { ApiError, type Position, type Station, type StationKind, netFetch } from '../api';

export interface ProfileInput {
  kind?: StationKind; name?: string; callsign?: string; grid?: string; from?: string; to?: string; dxcc?: number; state?: string; county?: string;
  cqZone?: number | ''; ituZone?: number | ''; rig?: string; antenna?: string; upload?: boolean; archive?: boolean; tqslLocation?: string;
}

async function req<T>(path: string, method: string, body?: unknown): Promise<T> {
  const res = await netFetch(path, body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return j as T;
}

export const profilesApi = {
  create: (b: ProfileInput) => req<Station>('/api/stations', 'POST', b),
  update: (id: string, b: ProfileInput) => req<Station>(`/api/stations/${id}`, 'PUT', b),
  drop: (id: string) => req<{ deleted: string }>(`/api/stations/${id}`, 'DELETE'),
  position: (id: string, p: { grid: string; state?: string; county?: string; source?: 'gps' | 'typed' }) => req<Position>(`/api/stations/${id}/position`, 'PUT', p),
};

/** Latitude and longitude to a 6 character Maidenhead locator. */
export function toGrid(lat: number, lon: number): string {
  const x = lon + 180, y = lat + 90;
  const A = (n: number) => String.fromCharCode(65 + n), a = (n: number) => String.fromCharCode(97 + n);
  return A(Math.floor(x / 20)) + A(Math.floor(y / 10)) + String(Math.floor((x % 20) / 2)) + String(Math.floor(y % 10)) + a(Math.floor((x % 2) * 12)) + a(Math.floor((y % 1) * 24));
}

/** The browser's position as a grid (asks for location permission). */
export function gpsGrid(): Promise<string> {
  return new Promise((ok, bad) => {
    if (!('geolocation' in navigator)) { bad(new Error('this browser has no location')); return; }
    navigator.geolocation.getCurrentPosition((p) => ok(toGrid(p.coords.latitude, p.coords.longitude)), (e) => bad(new Error(e.code === 1 ? 'location permission was refused' : 'no position fix')), { enableHighAccuracy: true, timeout: 20_000, maximumAge: 60_000 });
  });
}
