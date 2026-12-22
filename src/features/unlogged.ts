// A QSO WSJT-X logged that the log could not take (a full disk, another program writing): WSJT-X sends it only once,
// so it is kept in memory and as ADIF in unlogged.adi (beside the log, or in the temporary folder when that disk is
// full) and tried again every few seconds, also after a restart.
import { createHash } from 'node:crypto';
import { appendFileSync, existsSync, readFileSync, renameSync, rmSync, statSync, truncateSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { parseAdif, writeAdif, type AdifRecord } from '../adif.js';
import type { Log } from '../db.js';

/** `kind`: what a held one waits for; none means a check by the operator. */
export interface Unlogged { rec: AdifRecord; instance: string; hold: string | null; kind?: 'await73' }
interface Kept { list: Unlogged[]; timer?: NodeJS.Timeout; put?: (u: Unlogged) => void; loaded: boolean; /** Files that are there and could not be read: never replaced or removed. */ unread: Set<string> }
const kept = new WeakMap<Log, Kept>();
export const unloggedTiming = { retryMs: 2000 };

/** Where the file may be; none for a log in memory. */
function files(log: Log): string[] {
  const db = log.db.location();
  return db ? [join(dirname(db), 'unlogged.adi'), join(tmpdir(), `w1giv-unlogged-${createHash('sha1').update(db).digest('hex').slice(0, 10)}.adi`)] : [];
}
const toAdif = (u: Unlogged): string => writeAdif([{ ...u.rec, APP_W1GIV_FROM: u.instance, ...(u.hold ? { APP_W1GIV_HOLD: u.hold } : {}), ...(u.kind ? { APP_W1GIV_KIND: u.kind } : {}) }]).replace(/^[\s\S]*?<EOH>\s*/i, '');
function fromAdif(r: AdifRecord): Unlogged {
  const { APP_W1GIV_FROM: instance = '', APP_W1GIV_HOLD: hold, APP_W1GIV_KIND: kind, ...rec } = r;
  return { rec, instance, hold: hold ?? null, ...(kind === 'await73' ? { kind } : {}) };
}
const keyOf = (u: Unlogged) => JSON.stringify([u.rec.CALL, u.rec.QSO_DATE, u.rec.TIME_ON, u.rec.BAND]);

function state(log: Log): Kept {
  let k = kept.get(log);
  if (!k) kept.set(log, (k = { list: [], loaded: false, unread: new Set() }));
  if (!k.loaded) {
    k.loaded = true;
    for (const f of files(log)) load(k, f);
  }
  return k;
}
function load(k: Kept, f: string): void {
  try {
    if (existsSync(f)) for (const r of parseAdif(readFileSync(f)).records) { const u = fromAdif(r); if (!k.list.some((x) => keyOf(x) === keyOf(u))) k.list.push(u); }
    k.unread.delete(f);
  } catch (e) { if (!k.unread.has(f)) console.error('unlogged QSOs:', (e as Error).message); k.unread.add(f); }
}

/** Keep one. Returns the file it is in, or null when it is only in memory. */
export function keepUnlogged(log: Log, u: Unlogged): string | null {
  const k = state(log);
  k.list.push(u);
  arm(log, k);
  for (const f of files(log)) {
    let size = 0;
    try { size = existsSync(f) ? statSync(f).size : 0; appendFileSync(f, toAdif(u), { mode: 0o600 }); return f; } catch (e) {
      console.error(`${f}:`, (e as Error).message);
      try { truncateSync(f, size); } catch { /* no file at all */ } // half a record would spoil the next one
    }
  }
  return null;
}

export const unloggedCount = (log: Log): number => state(log).list.length;

/** Start trying: `put` logs one, and throws when the log still cannot take it. */
export function retryUnlogged(log: Log, put: (u: Unlogged) => void): void {
  const k = state(log);
  k.put = put;
  arm(log, k);
}
export function stopUnlogged(log: Log): void { const k = kept.get(log); if (k) { clearTimeout(k.timer); k.timer = undefined; k.put = undefined; } }

function arm(log: Log, k: Kept): void {
  if (k.timer || (!k.list.length && !k.unread.size)) return;
  k.timer = setTimeout(() => { k.timer = undefined; drain(log, k); arm(log, k); }, unloggedTiming.retryMs);
  k.timer.unref?.();
}
function drain(log: Log, k: Kept): void {
  if (!k.put) return;
  for (const f of [...k.unread]) load(k, f); // readable by now?
  const before = k.list.length;
  while (k.list.length) {
    try { k.put(k.list[0]!); k.list.shift(); } catch { break; } // still not: the log says the same about the next one
  }
  if (k.list.length === before) return;
  // what is left is written first: a crash here means a QSO is tried twice, and the log merges it
  const [main, ...rest] = files(log);
  try {
    if (main && k.unread.has(main)) { if (k.list.length) return; } // its QSOs are in no other place
    else if (main && k.list.length) { writeFileSync(`${main}.new`, k.list.map(toAdif).join(''), { mode: 0o600 }); renameSync(`${main}.new`, main); } else if (main) rmSync(main, { force: true });
    for (const f of rest) if (!k.unread.has(f)) rmSync(f, { force: true });
  } catch (e) { console.error('unlogged QSOs:', (e as Error).message); }
}
