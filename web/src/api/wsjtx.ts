// WSJT-X over its UDP link, through the server (src/features/wsjtx.ts).
import { ApiError } from '../api';

export interface WStatus {
  dialHz: number; mode: string; dxCall: string; report: string; txMode: string; txEnabled: boolean; transmitting: boolean;
  decoding: boolean; rxDf: number; txDf: number; deCall: string; deGrid: string; dxGrid: string; txWatchdog: boolean;
  subMode: string; fastMode: boolean; trPeriod: number | null; config: string; txMessage: string;
}
export type Needed = 'entity' | 'grid' | 'call' | 'band' | 'mode' | null;
export interface WDecode {
  seq: number; utc: string; at: string; snr: number; dt: number; df: number; mode: string; message: string; lowConfidence: boolean;
  cq: boolean; call: string | null; grid: string | null; toMe: boolean; needed: Needed;
}
export interface WLogged { at: string; call: string; band: string; mode: string; id: number | null; error?: string }
export interface WInstance {
  id: string; address: string; version: string; lastSeen: string; online: boolean; status: WStatus | null; band: string | null;
  decodes: WDecode[]; lastSeq: number; logged: WLogged[];
}
export interface WsjtxReply { listening: { port: number; error: string | null; advertise: string | null }; instances: WInstance[] }

async function send(path: string, body: unknown): Promise<void> {
  const res = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
}

export const wsjtxApi = {
  get: async (): Promise<WsjtxReply> => {
    const res = await fetch('/api/wsjtx');
    const j = await res.json().catch(() => undefined);
    if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
    return j as WsjtxReply;
  },
  reply: (id: string, seq: number) => send('/api/wsjtx/reply', { id, seq }),
  halt: (id: string, autoOnly = false) => send('/api/wsjtx/halt', { id, autoOnly }),
  freeText: (id: string, text: string, sendNow: boolean) => send('/api/wsjtx/freetext', { id, text, send: sendNow }),
};

export const NEEDED_LABEL: Record<Exclude<Needed, null>, string> = { entity: 'New DXCC', grid: 'New grid', call: 'New call', band: 'New band', mode: 'New mode' };

/** "14.074.000" */
export const dial = (hz: number) => {
  const s = String(Math.round(hz)).padStart(7, '0');
  return `${s.slice(0, -6)}.${s.slice(-6, -3)}.${s.slice(-3)}`;
};
