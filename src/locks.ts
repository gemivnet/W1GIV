// The sync locks in the state table (Log.tryLock): one row per lock, `lock.<name>`, shared by the server, the command line
// and the Rust server. The holder renews `beat` while it runs, and a row whose beat is 2 minutes old is dead. A process
// number or host name says nothing across containers, so neither decides. A row without `beat` was written by W1GIV
// 1.14.5 or older and is judged as it was then: held for two hours from `at`, and cleared at start when its process is gone.
import { hostname } from 'node:os';
import { writable } from './dbsafe.js';
import type { Log } from './db.js';

/** How often a holder renews its beat, and how old a beat may be before the lock is dead. */
export const beatMs = () => Number(process.env.W1GIV_LOCK_BEAT_MS) || 20_000;
export const DEAD_MS = 2 * 60_000;

interface Row { at?: string; pid?: number; host?: string; id?: string; beat?: string }

export const rowOf = (v: string): Row | null => { try { return (JSON.parse(v) as Row | null) ?? null; } catch { return null; } };

/** Whether this row still keeps others out. */
export function lockLive(row: Row, staleMinutes = 120, now = Date.now()): boolean {
  // a beat far ahead of this clock was written by no holder that still runs
  if (row.beat !== undefined) { const age = now - Date.parse(row.beat); return age < DEAD_MS && age > -DEAD_MS; }
  return now - Date.parse(row.at ?? '') < staleMinutes * 60_000;
}

let stopping = false;
/** The process is stopping: no lock is taken and nothing more is sent. */
export function stopNewWork(on = true): void { stopping = on; }
export const isStopping = (): boolean => stopping;

/** Nothing was sent: this run is no longer the holder of its lock. */
export class LockLost extends Error {}

/**
 * The check just before a request that changes something elsewhere: the lock row still has this run's id (and its beat is
 * renewed with it, so nobody takes it while the request is out). A run that was paused, or could not write its beats,
 * may have been taken over: then it sends nothing.
 */
export async function mustOwn(log: Log, name: string): Promise<void> {
  await writable(log);
  if (stopping) throw new LockLost('stopped, nothing sent: the server is stopping');
  if (!log.stillMine(name)) throw new LockLost(`stopped, nothing sent: this ${name} run lost its lock, another may be at work`);
}

/** fetch for a run that holds `lock.<name>`: a request `changes` calls a change goes out only while it still does. */
export const ownedFetch = (log: Log, name: string, changes: (url: string, init?: RequestInit) => boolean, base: typeof fetch = fetch): typeof fetch => async (url, init) => {
  if (changes(String(url), init)) await mustOwn(log, name);
  return base(url, init);
};
/** Anything but a read. */
export const notGet = (_url: string, init?: RequestInit): boolean => (init?.method ?? 'GET') !== 'GET';

const held = (log: Log) => log.db.prepare("SELECT k, v FROM state WHERE k LIKE 'lock.%'").all() as { k: string; v: string }[];
const drop = (log: Log, rows: { k: string; v: string }[]): string[] => {
  // the value too: a lock taken by someone else in the meantime stays
  for (const r of rows) log.db.prepare('DELETE FROM state WHERE k = ? AND v = ?').run(r.k, r.v);
  return rows.map((r) => r.k.slice(5));
};

/** Shutdown: give up the locks this process holds. */
export function releaseOwn(log: Log): string[] {
  const mine = drop(log, held(log).filter((r) => {
    const l = rowOf(r.v);
    if (!l) return false;
    if (l.beat !== undefined) return log.holds(r.k.slice(5), l.id);
    return l.pid === process.pid && (!l.host || l.host === hostname());
  }));
  log.stopBeats();
  return mine;
}

/** The server starts: clear locks nobody holds any more. */
export function clearDead(log: Log, alive: (pid: number) => boolean = running): string[] {
  return drop(log, held(log).filter((r) => {
    const l = rowOf(r.v);
    if (!l) return true;
    // the other server may be at work right now, in another container: only its silence says it is not
    if (l.beat !== undefined) return !lockLive(l);
    // 1.14.5 or older: a lock with our own process number is from before this start
    if (l.host && l.host !== hostname()) return true; // another container: this one replaced it
    return !l.pid || l.pid === process.pid || !alive(l.pid);
  }));
}
function running(pid: number): boolean {
  try { process.kill(pid, 0); return true; } catch (e) { return (e as NodeJS.ErrnoException).code === 'EPERM'; }
}
