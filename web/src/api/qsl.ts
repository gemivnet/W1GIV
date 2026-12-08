// Paper QSL cards client: queue, mail, receive, scans, suggestions, labels.
import { ApiError, netFetch } from '../api';

export type Route = 'direct' | 'bureau' | 'manager';
export type Tab = 'send' | 'await' | 'recv';
export interface Card {
  id: number; qsoId: number; route: Route; via: string; reason: string; queuedAt: string | null; sentAt: string | null;
  postageCents: number | null; enclosed: string; rcvdAt: string | null; rcvdRoute: string | null; note: string;
  qso: { call: string; ts: string; band: string; mode: string; freq: string | null; rstSent: string; rstRcvd: string; station: string };
  entity: string | null; dxcc: number | null; domestic: boolean; lotwConfirmed: boolean; waitingDays: number | null; scans: number[];
}
export interface QslSettings { returnAddress: string; postageUs: number; postageIntl: number }
export interface QslSummary { toSend: number; toSendDirect: number; awaiting: number; received: number; postageYear: number; postageAll: number; unmatchedScans: number; year: string; settings: QslSettings }
/** How a station confirms, from the lookup, and the card route that fits (src/features/qsl.ts adviseCard). */
export interface QslAdvice {
  call: string; manager: string | null; managerFrom: string | null;
  lotw: boolean | null; eqsl: boolean | null; paper: boolean | null;
  route: Route; direct: boolean;
  address: { to: string; lines: string[]; from: string } | null;
  alternatives: ('LoTW' | 'eQSL')[]; notes: string[]; qrzUrl: string; error?: string;
}
export interface Suggestion { qsoId: number; call: string; ts: string; band: string; mode: string; entity: string | null; dxcc: number; qsos: number; via: string; reason: string; route: Route; advice: QslAdvice }
export interface Scan { id: number; call: string; note: string; uploadedAt: string; cardId: number | null; candidates: { qsoId: number; ts: string; band: string; mode: string }[] }

async function req<T>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
  const res = await netFetch(path, init?.body === undefined ? { method: init?.method } : { method: init.method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(init.body) });
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

export const qslApi = {
  summary: () => req<QslSummary>('/api/qsl/summary'),
  cards: (tab: Tab) => req<Card[]>(`/api/qsl/cards?tab=${tab}`),
  suggest: () => req<Suggestion[]>('/api/qsl/suggest'),
  advice: (cardId: number) => req<QslAdvice>(`/api/qsl/cards/${cardId}/advice`),
  forQso: (id: number) => req<{ card: Card | null }>(`/api/qsl/qso/${id}`),
  queue: (b: { qsoId: number; route?: Route; via?: string; reason?: string }) => req<Card>('/api/qsl/cards', { method: 'POST', body: b }),
  received: (qsoId: number, b: { route?: Route; reply?: boolean } = {}) => req<Card>(`/api/qsl/qso/${qsoId}/received`, { method: 'POST', body: b }),
  update: (id: number, b: Partial<{ route: Route; via: string; reason: string; note: string; sent: { at?: string; postageCents?: number; enclosed?: string } | false; rcvd: { at?: string; route?: Route } | false; skip: boolean }>) =>
    req<Card>(`/api/qsl/cards/${id}`, { method: 'PUT', body: b }),
  drop: (id: number) => req<{ deleted: number }>(`/api/qsl/cards/${id}`, { method: 'DELETE' }),
  markSent: (ids: number[]) => req<{ sent: number; postageCents: number }>('/api/qsl/cards/sent', { method: 'POST', body: { ids } }),
  settings: (b: Partial<QslSettings>) => req<QslSettings>('/api/qsl/settings', { method: 'PUT', body: b }),
  scans: () => req<Scan[]>('/api/qsl/scans'),
  addScan: (image: string, call: string) => req<Scan>('/api/qsl/scans', { method: 'POST', body: { image, call } }),
  setScanCall: (id: number, call: string) => req<Scan>(`/api/qsl/scans/${id}`, { method: 'PUT', body: { call } }),
  match: (id: number, qsoId: number) => req<Card>(`/api/qsl/scans/${id}/match`, { method: 'POST', body: { qsoId } }),
  dropScan: (id: number) => req<{ deleted: number }>(`/api/qsl/scans/${id}`, { method: 'DELETE' }),
  scanUrl: (id: number) => `/api/qsl/scans/${id}/image`,
  labelsUrl: (ids: number[], kind: 'qso' | 'address') => `/api/qsl/labels?kind=${kind}&ids=${ids.join(',')}`,
};

export const dollars = (cents: number) => `$${(cents / 100).toFixed(2)}`;

/** Shrink a photo to at most 1600 px on the long side as JPEG, so a phone photo uploads small. */
export async function shrinkImage(file: File, max = 1600): Promise<string> {
  const url = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((ok, bad) => { const i = new Image(); i.onload = () => ok(i); i.onerror = () => bad(new Error('not an image')); i.src = url; });
    const k = Math.min(1, max / Math.max(img.naturalWidth, img.naturalHeight));
    const c = document.createElement('canvas');
    c.width = Math.round(img.naturalWidth * k); c.height = Math.round(img.naturalHeight * k);
    c.getContext('2d')!.drawImage(img, 0, 0, c.width, c.height);
    return c.toDataURL('image/jpeg', 0.85);
  } finally { URL.revokeObjectURL(url); }
}
