// Who uploads to LoTW, and when they last did: ARRL's public list (call,date,time), fetched weekly into
// digital_lotw. A failure is silent: until a list has loaded, nothing is said either way. W1GIV_LOTW_USERS=off.
import { rollback } from '../../dbsafe.js';
import type { Log } from '../../db.js';
import { baseCall } from '../../stations.js';
import { readText, safeFetch, USERS } from '../../net.js';

export const SCHEMA = 'CREATE TABLE IF NOT EXISTS digital_lotw (call TEXT PRIMARY KEY, last TEXT NOT NULL) WITHOUT ROWID;';
const URL_ = 'https://lotw.arrl.org/lotw-user-activity.csv';
const WEEK = 7 * 86400_000;
const KEY = 'digital.lotw.at';

export function parseUsers(csv: string): [string, string][] {
  const out: [string, string][] = [];
  for (const line of csv.split('\n')) {
    const m = /^\s*"?([A-Z0-9/]{3,15})"?,\s*"?(\d{4}-\d{2}-\d{2})/i.exec(line);
    if (m && /\d/.test(m[1]!)) out.push([m[1]!.toUpperCase(), m[2]!]);
  }
  return out;
}

/** Fetch the list when the last one is a week old. Written in small batches so decoding is never held up. */
export async function refreshUsers(log: Log, o: { fetch?: typeof fetch; now?: number; min?: number } = {}): Promise<'off' | 'fresh' | number> {
  if (process.env.W1GIV_LOTW_USERS === 'off') return 'off';
  const now = o.now ?? Date.now();
  const last = log.getState(KEY);
  if (last && now - Date.parse(last) < WEEK) return 'fresh';
  const res = await safeFetch(process.env.W1GIV_LOTW_USERS_URL || URL_, { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(120_000) }, o.fetch);
  if (!res.ok) throw new Error(`LoTW user list: HTTP ${res.status}`);
  const users = parseUsers(await readText(res, USERS));
  if (users.length < (o.min ?? 10_000)) throw new Error(`LoTW user list: only ${users.length} calls`);
  const ins = log.db.prepare('INSERT INTO digital_lotw (call, last) VALUES (?, ?) ON CONFLICT(call) DO UPDATE SET last = excluded.last');
  for (let i = 0; i < users.length; i += 2000) {
    log.db.exec('BEGIN');
    try { for (const u of users.slice(i, i + 2000)) ins.run(...u); log.db.exec('COMMIT'); } catch (e) { rollback(log.db); throw e; }
    await new Promise((r) => setImmediate(r));
  }
  log.setState(KEY, new Date(now).toISOString());
  loaded.delete(log);
  return users.length;
}

const loaded = new WeakMap<Log, { t: number; at: string | null }>();
/** When the list was last loaded; null while there is none. */
export function listLoaded(log: Log): string | null {
  const c = loaded.get(log);
  if (c && Date.now() - c.t < 2000 && Date.now() >= c.t) return c.at;
  const at = log.getState(KEY) ?? null;
  loaded.set(log, { t: Date.now(), at });
  return at;
}

const memo = new WeakMap<Log, { at: string; calls: Map<string, { last: string } | null> }>();
/** undefined: no list yet. null: not on it. */
export function lotwOf(log: Log, call: string): { last: string } | null | undefined {
  const at = listLoaded(log);
  if (!at) return undefined;
  let m = memo.get(log);
  if (!m || m.at !== at || m.calls.size > 5000) memo.set(log, (m = { at, calls: new Map() }));
  const hit = m.calls.get(call);
  if (hit !== undefined) return hit;
  const q = log.db.prepare('SELECT last FROM digital_lotw WHERE call = ?');
  const b = baseCall(call);
  const v = ((q.get(call) ?? (b !== call ? q.get(b) : undefined)) as { last: string } | undefined) ?? null;
  m.calls.set(call, v);
  return v;
}
