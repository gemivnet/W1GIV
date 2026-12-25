// HamQTH: GET /api/hamqth (linked, counts, last run) and POST /api/hamqth/sync. The key and the password never come back.
// A QSO found in the other station's HamQTH log is shown, never counted for awards.
import { ApiError, netFetch, type Qso } from '../api';
import type { ServiceState } from '../format';

export interface HamqthRun {
  ok: boolean; started: string; finished: string; uploaded: number; refused: number; left: number; deleted: number;
  whole: boolean; checked: number; matched: number; error?: string;
}
export interface HamqthState {
  linked: boolean; login: string | null; running: boolean; calls: string[]; lastRun: HamqthRun | null;
  counts: { total: number; uploaded: number; waiting: number; error: number; matched: number };
  holdUntil: string | null; loginRefused: boolean;
}

async function req<T>(path: string, init?: RequestInit): Promise<{ status: number; body: T }> {
  const res = await netFetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return { status: res.status, body: j as T };
}

export const hamqthApi = {
  state: () => req<HamqthState>('/api/hamqth').then((r) => r.body),
  /** 200 with the run when it finished quickly, 202 { running } while it goes on (poll state()). */
  sync: (opts: { retryErrors?: boolean } = {}) => req<HamqthRun | { running: true }>(`/api/hamqth/sync${opts.retryErrors ? '?retry=errors' : ''}`, { method: 'POST' }),
};

/** One run in a sentence. */
export function hamqthLine(r: HamqthRun): string {
  const parts = [`${r.uploaded} uploaded`];
  if (r.refused) parts.push(`${r.refused} refused`);
  if (r.left) parts.push(`${r.left} left for the next run`);
  if (r.deleted) parts.push(`${r.deleted} deleted`);
  if (r.checked) parts.push(`${r.matched} of ${r.checked} found in the other log`);
  return `HamQTH sync ${r.ok ? 'finished' : 'had a problem'}: ${parts.join(', ')}.${r.error ? ` ${r.error}.` : ''}`;
}

/** The HamQTH state of a QSO, for the Logbook's chip and the QSO page. null: HamQTH is not linked. */
export function hamqthChip(q: Qso): ServiceState | null {
  const c = q.hamqth;
  if (!c || !c.linked) return null;
  switch (c.status) {
    case 'uploaded': return c.matchedAt
      ? { label: 'Matched', kind: 'matched', cls: 'ss-tag ss-info', title: `${q.call} has a QSO with you on this date and band in their HamQTH log (shown only: awards never count it)` }
      : { label: 'Uploaded', kind: 'there', cls: 'ss-tag ss-info', title: `In the HamQTH log, not found in a HamQTH log of ${q.call}` };
    case 'error': return /^Not sent/.test(c.error ?? '')
      ? { label: 'Not sent', kind: 'problem', cls: 'ss-tag ss-bad', title: c.error! }
      : { label: 'Refused', kind: 'problem', cls: 'ss-tag ss-bad', title: `HamQTH refused it: ${c.error ?? 'no reason given'}` };
    case 'skip': return { label: 'Not sent', kind: 'off', cls: 'ss-tag', title: `Stays off HamQTH: ${c.why ?? ''}`.replace(/: $/, '') };
    case 'changed': return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Changed since it went up: HamQTH gets the new version with the nightly sync' };
    default: return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Goes to HamQTH with the nightly sync' };
  }
}
