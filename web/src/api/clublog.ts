// Club Log: GET /api/clublog (linked, counts, last run) and POST /api/clublog/sync. The token never comes back, only
// its last four characters. A Club Log match is shown, never counted for awards.
import { ApiError, netFetch, type Qso } from '../api';
import type { ServiceState } from '../format';

export interface ClublogRun {
  ok: boolean; started: string; finished: string; uploaded: number; duplicates: number; refused: number; left: number;
  deleted: number; matched: number; unmatched: number; error?: string;
}
export interface ClublogState {
  linked: boolean; tokenHint: string | null; running: boolean; calls: string[]; lastRun: ClublogRun | null;
  counts: { total: number; uploaded: number; waiting: number; error: number; matched: number };
  pendingDeletes: number; holdUntil: string | null; tokenRefused: boolean;
}

async function req<T>(path: string, init?: RequestInit): Promise<{ status: number; body: T }> {
  const res = await netFetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return { status: res.status, body: j as T };
}

export const clublogApi = {
  state: () => req<ClublogState>('/api/clublog').then((r) => r.body),
  /** 200 with the run when it finished quickly, 202 { running } while it goes on (poll state()). */
  sync: (opts: { retryErrors?: boolean } = {}) => req<ClublogRun | { running: true }>(`/api/clublog/sync${opts.retryErrors ? '?retry=errors' : ''}`, { method: 'POST' }),
};

/** One run in a sentence. */
export function clublogLine(r: ClublogRun): string {
  const parts = [`${r.uploaded + r.duplicates} uploaded`, `${r.matched} new matches`];
  if (r.refused) parts.push(`${r.refused} refused`);
  if (r.left) parts.push(`${r.left} left for the next run`);
  if (r.deleted) parts.push(`${r.deleted} deleted`);
  return `Club Log sync ${r.ok ? 'finished' : 'had a problem'}: ${parts.join(', ')}.${r.error ? ` ${r.error}.` : ''}`;
}

/** The Logbook's Club Log chip. null: Club Log is not linked. A match is the other station's Club Log log holding the
 *  same QSO: shown like QRZ's confirmations, never counted for awards. */
export function clublogChip(q: Qso): ServiceState | null {
  const c = q.clublog;
  if (!c || !c.linked) return null;
  switch (c.status) {
    case 'uploaded': return c.matchedAt
      ? { label: 'Matched', kind: 'matched', cls: 'ss-tag ss-info', title: `${q.call} has this QSO in their Club Log log too (shown only: awards count LoTW)` }
      : { label: 'Uploaded', kind: 'there', cls: 'ss-tag ss-info', title: `In the Club Log log, no match yet: ${q.call} has not put it in a Club Log log` };
    // held back here ("Not sent: ...", the QSO itself is wrong) or refused by Club Log
    case 'error': return /^Not sent/.test(c.error ?? '')
      ? { label: 'Not sent', kind: 'problem', cls: 'ss-tag ss-bad', title: c.error! }
      : { label: 'Refused', kind: 'problem', cls: 'ss-tag ss-bad', title: `Club Log refused it: ${c.error ?? 'no reason given'}` };
    case 'skip': return { label: 'Not sent', kind: 'off', cls: 'ss-tag', title: `Stays off Club Log: ${c.why ?? ''}`.replace(/: $/, '') };
    case 'changed': return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Changed since it went up: Club Log gets the new version with its next sync' };
    default: return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Goes to Club Log with the next sync' };
  }
}

/** The Club Log line for a QSO. null: Club Log is not linked (or the server is older). */
export function clublogText(q: Qso): { label: string; title: string } | null {
  const c = q.clublog;
  if (!c || !c.linked) return null;
  switch (c.status) {
    case 'uploaded': return { label: c.matchedAt ? 'Uploaded, matched' : 'Uploaded', title: c.matchedAt ? `${q.call} has this QSO in their Club Log log too (shown only: awards count LoTW)` : 'In the Club Log log' };
    case 'error': return { label: /^Not sent/.test(c.error ?? '') ? c.error! : `Refused: ${c.error ?? 'no reason given'}`, title: 'Not sent again until the QSO changes' };
    case 'changed': return { label: 'Update waiting', title: 'Changed since it went up: Club Log gets the new version with its next sync' };
    case 'skip': return { label: `Not sent: ${c.why ?? ''}`.replace(/: $/, ''), title: 'This QSO stays off Club Log' };
    default: return { label: 'To upload', title: 'Goes to Club Log with the next sync' };
  }
}
