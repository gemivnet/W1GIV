// QRZ Logbook: GET /api/qrz (per station: linked, counts, last run) and POST /api/qrz/sync. Keys never come back,
// only their last four characters.
import { ApiError, netFetch, type Qso } from '../api';
import type { ServiceState } from '../format';

export interface QrzBookRun {
  station: string; ok: boolean; uploaded: number; duplicates: number; errors: number; left: number;
  confirmed: number; matched: number; unmatched: number; error?: string; at?: string;
  /** Records taken off the book (QSOs deleted, moved or busted). */
  deleted?: number;
}
export interface QrzRun { ok: boolean; books: QrzBookRun[]; started: string; finished: string }
export interface QrzStation {
  station: string; name: string; callsign: string; archive: boolean; linked: boolean; keyHint: string | null;
  counts: { total: number; new: number; uploaded: number; confirmed: number; error: number; skip: number };
  /** QRZ records still to delete (QSOs deleted, moved or busted); a book no longer linked never sends them. */
  pendingDeletes?: number;
  book: { callsign?: string; count?: number; confirmed?: number; checkedAt: string } | null;
  since: string | null; lastRun: (QrzBookRun & { at: string }) | null; lastError: string | null;
}
export interface QrzState { running: boolean; lastRun: QrzRun | null; stations: QrzStation[] }

async function req<T>(path: string, init?: RequestInit): Promise<{ status: number; body: T }> {
  const res = await netFetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return { status: res.status, body: j as T };
}

export const qrzApi = {
  state: () => req<QrzState>('/api/qrz').then((r) => r.body),
  /** 200 with the run when it finished quickly, 202 { running } while it goes on (poll state()). */
  sync: (opts: { station?: string; retryErrors?: boolean } = {}) => {
    const q = new URLSearchParams();
    if (opts.station) q.set('station', opts.station);
    if (opts.retryErrors) q.set('retry', 'errors');
    return req<QrzRun | { running: true }>(`/api/qrz/sync${q.size ? `?${q}` : ''}`, { method: 'POST' });
  },
};

/** One run in a sentence: "12 uploaded, 3 new confirmations" (books that stopped say why). */
export function runLine(r: QrzRun): string {
  const sum = (k: 'uploaded' | 'duplicates' | 'errors' | 'confirmed' | 'left' | 'unmatched') => r.books.reduce((a, b) => a + b[k], 0);
  const parts = [`${sum('uploaded') + sum('duplicates')} uploaded`, `${sum('confirmed')} new confirmations`];
  if (sum('errors')) parts.push(`${sum('errors')} refused`);
  if (sum('left')) parts.push(`${sum('left')} left for the next run`);
  if (sum('unmatched')) parts.push(`${sum('unmatched')} QRZ records not in the log`);
  const deleted = r.books.reduce((a, b) => a + (b.deleted ?? 0), 0);
  if (deleted) parts.push(`${deleted} deleted`);
  const stopped = r.books.filter((b) => b.error).map((b) => `${b.station}: ${b.error}`);
  return `QRZ sync ${r.ok ? 'finished' : 'had a problem'}: ${parts.join(', ')}.${stopped.length ? ` ${stopped.join('. ')}.` : ''}`;
}

/** The QRZ chip for a QSO, beside LoTW's. null: its station has no QRZ logbook (or the server is older). */
export function qrzChip(q: Qso): ServiceState | null {
  const z = q.qrz;
  if (!z || z.linked === false) return null;
  switch (z.status) {
    case 'confirmed': return { label: 'Confirmed', kind: 'confirmed', cls: 'ss-tag ss-good', title: `Confirmed on QRZ${z.confirmedOn ? ` ${z.confirmedOn}` : ''}` };
    case 'uploaded': return { label: 'Uploaded', kind: 'there', cls: 'ss-tag ss-info', title: `In the QRZ logbook${z.logid ? `, log id ${z.logid}` : ''}` };
    case 'error': return { label: 'Error', kind: 'problem', cls: 'ss-tag ss-bad', title: `QRZ refused it: ${z.error ?? 'no reason given'}` };
    case 'skip': return { label: 'Not for QRZ', kind: 'off', cls: 'ss-tag', title: 'Not sent to QRZ: dated before QRZ logging began, or a busted call' };
    default: return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: z.logid ? 'Changed since it went up: QRZ gets the new version next sync' : 'Goes to QRZ with the next sync' };
  }
}
