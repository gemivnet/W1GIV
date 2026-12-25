// World Radio League: GET /api/wrl (linked, counts, last run) and POST /api/wrl/sync. The key never comes back. It confirms
// contacts between its members on its own site, but its API does not say which, so nothing here shows as confirmed.
import { ApiError, netFetch, type Qso } from '../api';
import type { ServiceState } from '../format';

export interface WrlRun {
  ok: boolean; started: string; finished: string; uploaded: number; refused: number; left: number; deleted: number; file: boolean; error?: string;
}
export interface WrlState {
  linked: boolean; running: boolean; lastRun: WrlRun | null; counts: { total: number; uploaded: number; waiting: number; error: number };
  holdUntil: string | null; keyRefused: boolean;
}

async function req<T>(path: string, init?: RequestInit): Promise<{ status: number; body: T }> {
  const res = await netFetch(path, init);
  const j = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (j as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, j);
  return { status: res.status, body: j as T };
}

export const wrlApi = {
  state: () => req<WrlState>('/api/wrl').then((r) => r.body),
  /** 200 with the run when it finished quickly, 202 { running } while it goes on (poll state()). */
  sync: (opts: { retryErrors?: boolean } = {}) => req<WrlRun | { running: true }>(`/api/wrl/sync${opts.retryErrors ? '?retry=errors' : ''}`, { method: 'POST' }),
};

/** One run in a sentence. */
export function wrlLine(r: WrlRun): string {
  const parts = [`${r.uploaded} uploaded`];
  if (r.refused) parts.push(`${r.refused} refused`);
  if (r.left) parts.push(`${r.left} left for the next run`);
  if (r.deleted) parts.push(`${r.deleted} deleted`);
  return `World Radio League sync ${r.ok ? 'finished' : 'had a problem'}: ${parts.join(', ')}.${r.error ? ` ${r.error}.` : ''}`;
}

/** The World Radio League state of a QSO, for the Logbook's icon and the QSO page. null: not linked. */
export function wrlChip(q: Qso): ServiceState | null {
  const c = q.wrl;
  if (!c || !c.linked) return null;
  switch (c.status) {
    case 'uploaded': return { label: 'Uploaded', kind: 'there', cls: 'ss-tag ss-info', title: 'In the World Radio League log. Whether it is confirmed there shows only on its own site' };
    case 'error': return /^Not sent/.test(c.error ?? '')
      ? { label: 'Not sent', kind: 'problem', cls: 'ss-tag ss-bad', title: c.error! }
      : { label: 'Refused', kind: 'problem', cls: 'ss-tag ss-bad', title: `World Radio League refused it: ${c.error ?? 'no reason given'}` };
    case 'skip': return { label: 'Not sent', kind: 'off', cls: 'ss-tag', title: `Stays off World Radio League: ${c.why ?? ''}`.replace(/: $/, '') };
    case 'changed': return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Changed since it went up: World Radio League gets the new version with the nightly sync' };
    default: return { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Goes to World Radio League with the nightly sync' };
  }
}
