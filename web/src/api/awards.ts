// Client for /api/awards/detail and /api/awards/missing (src/features/spots.ts): what is behind one square of an award.
import { ApiError, netFetch } from '../api';
import type { Spot } from './spots';

/** Whose confirmations count: LoTW, QRZ's logbook, or either. */
export type Via = 'lotw' | 'qrz' | 'both';
export type AwardKind = 'dxcc' | 'state' | 'zone' | 'grid';
export interface AwardContact { id: number; call: string; band: string; mode: string; time: string; station: string; confirmed: boolean; lotw?: boolean; qrz?: boolean; /** The state comes from the callsign lookup. */ derived: boolean }
export interface AwardDetail { kind: AwardKind; key: string; station: string | null; worked: boolean; confirmed: boolean; total: number; contacts: AwardContact[]; /** Counting for the live station: only then are there spots. */ live: boolean; spots: Spot[] }
export interface AwardMissing { station: string | null; entities: { dxcc: string; country: string; prefix: string; cont: string; cqz: number }[]; states: string[] }

async function get<T>(path: string): Promise<T> {
  const res = await netFetch(path);
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}
const qs = (o: Record<string, string | undefined>) => new URLSearchParams(Object.entries(o).filter((e): e is [string, string] => !!e[1])).toString();

export const awardsApi = {
  detail: (kind: AwardKind, key: string, o: { band?: string; station?: string; via?: Via } = {}) => get<AwardDetail>(`/api/awards/detail?${qs({ kind, key, ...o })}`),
  missing: (station?: string) => get<AwardMissing>(`/api/awards/missing?${qs({ station })}`),
};
