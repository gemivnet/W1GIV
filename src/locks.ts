// The sync locks in the state table (Log.tryLock) when the process holding one is gone. A lock is stale after two
// hours by itself; a restart in the middle of a sync should not cost that long.
import { hostname } from 'node:os';
import type { Log } from './db.js';

const held = (log: Log) => log.db.prepare("SELECT k, v FROM state WHERE k LIKE 'lock.%'").all() as { k: string; v: string }[];
const drop = (log: Log, rows: { k: string; v: string }[]): string[] => {
  // the value too: a lock taken by someone else in the meantime stays
  for (const r of rows) log.db.prepare('DELETE FROM state WHERE k = ? AND v = ?').run(r.k, r.v);
  return rows.map((r) => r.k.slice(5));
};

/** Shutdown: give up the locks this process holds. */
export function releaseOwn(log: Log): string[] {
  return drop(log, held(log).filter((r) => { try { const l = JSON.parse(r.v) as { pid?: number; host?: string }; return l.pid === process.pid && (!l.host || l.host === hostname()); } catch { return false; } }));
}

/** The server starts: clear locks nobody holds any more. A lock with our own process number is from before this start. */
export function clearDead(log: Log, alive: (pid: number) => boolean = running): string[] {
  return drop(log, held(log).filter((r) => {
    let l: { pid?: number; host?: string };
    try { l = JSON.parse(r.v) as typeof l; } catch { return true; }
    if (l.host && l.host !== hostname()) return true; // another container: this one replaced it
    return !l.pid || l.pid === process.pid || !alive(l.pid);
  }));
}
function running(pid: number): boolean {
  try { process.kill(pid, 0); return true; } catch (e) { return (e as NodeJS.ErrnoException).code === 'EPERM'; }
}
