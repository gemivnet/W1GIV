// Client for src/features/dxcc.ts (callsign to DXCC entity from the cty country file) and the awards counts that
// use it (src/extras.ts awards()).
import { ApiError, type Awards, netFetch } from '../api';

export interface Dxcc {
  call: string; dxcc: number; entity: string; area?: string; prefix: string; cqz: number; ituz: number; cont: string;
  lat: number; lon: number; tz: number; matched: string;
  source: { source: 'cty.csv' | 'built-in'; url?: string; fetchedAt?: string; checkedAt?: string; entities: number };
}

/** /api/awards with everything the backend counts (api.ts's Awards has the DXCC and WAS part). */
export interface AwardsFull extends Awards {
  dxcc: Awards['dxcc'] & { resolved: number; unknown: number };
  waz: { worked: number; confirmed: number; zones: { zone: number; confirmed: boolean }[] };
  vucc: Record<string, { worked: number; confirmed: number; goal: number; grids: { grid: string; confirmed: boolean }[] }>;
  rigs: { rig: string | null; qsos: number }[];
}

async function get<T>(path: string): Promise<T> {
  const res = await netFetch(path);
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

export const dxccApi = {
  /** Rejects with ApiError 404 when no entity matches (or the call is /MM). */
  resolve: (call: string) => get<Dxcc>(`/api/dxcc/${encodeURIComponent(call.trim().toUpperCase())}`),
  awards: (station?: string, via: 'lotw' | 'qrz' | 'both' = 'lotw') => get<AwardsFull>(`/api/awards?${new URLSearchParams({ ...(station ? { station } : {}), via }).toString()}`),
};
