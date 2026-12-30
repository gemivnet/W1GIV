// Writing to the log without holding up the server. The server's event loop also runs Halt TX, the SWR cutoff and the
// rules that stop calling, so it never sits waiting for another process (a CLI import, a backup) to let go of the
// database: it waits a moment (SERVER_BUSY_MS), and what can wait is tried again later.
import type { DatabaseSync } from 'node:sqlite';
import { statfsSync } from 'node:fs';
import { dirname } from 'node:path';
import type { Log } from './db.js';
import { LOG, readBytes } from './net.js';

/** How long the server's own connection may block on a lock (the CLI waits longer: src/db.ts). */
export const SERVER_BUSY_MS = 40;
export const shortWaits = (log: Log): void => log.db.exec(`PRAGMA busy_timeout = ${SERVER_BUSY_MS}`);

/** Another connection holds the database. */
export const isBusy = (e: unknown): boolean => {
  const x = e as { errcode?: number; message?: string } | null;
  return ((x?.errcode ?? 0) & 0xff) === 5 || /database is (locked|busy)/i.test(x?.message ?? '');
};

/** The disk is full, or cannot be written or read. */
const isFull = (e: unknown): boolean => [8, 10, 13, 14].includes(((e as { errcode?: number } | null)?.errcode ?? 0) & 0xff);

/** Undo the open transaction, if there still is one: SQLite has ended it by itself after a full disk, and a ROLLBACK that fails must not hide why. */
export function rollback(db: DatabaseSync): void {
  try { if (db.isTransaction) db.exec('ROLLBACK'); } catch (e) { console.error('rollback:', (e as Error).message); }
}

/** Run reads as of one moment, whatever another program writes meanwhile; inside a transaction they already are. */
export function inSnapshot<T>(db: DatabaseSync, fn: () => T): T {
  if (db.isTransaction) return fn();
  db.exec('BEGIN');
  try { return fn(); } finally { if (db.isTransaction) db.exec('COMMIT'); }
}

/**
 * Run `fn` in one transaction that holds the write lock from its first read, so what it reads is what it writes over
 * (another process waits, or gets "busy"). Inside a transaction already open, `fn` is just part of it.
 */
export function inTx<T>(db: DatabaseSync, fn: () => T): T {
  if (db.isTransaction) {
    db.exec('SAVEPOINT nested');
    try {
      const r = fn();
      db.exec('RELEASE nested');
      return r;
    } catch (e) {
      if (db.isTransaction) db.exec('ROLLBACK TO nested; RELEASE nested'); // not when SQLite ended the lot itself
      throw e;
    }
  }
  db.exec('BEGIN IMMEDIATE');
  try { const r = fn(); db.exec('COMMIT'); return r; } catch (e) { rollback(db); throw e; }
}

const sleep = (ms: number) => new Promise<void>((r) => { setTimeout(r, ms); });

/** Wait, without blocking, until nothing else holds the write lock. False when it is still held after `ms`. */
export async function writable(log: Log, ms = 30_000): Promise<boolean> {
  const db = log.db, until = Date.now() + ms;
  for (let waited = false;; waited = true) {
    if (db.isTransaction) return true;
    const was = (db.prepare('PRAGMA busy_timeout').get() as { timeout: number }).timeout;
    try {
      db.exec('PRAGMA busy_timeout = 0');
      db.exec('BEGIN IMMEDIATE');
      db.exec('ROLLBACK');
      // the beats could not be written while it was held: before anyone takes this run for dead
      if (waited) log.renewBeats?.();
      return true;
    } catch (e) {
      rollback(db);
      if (!isBusy(e)) return true; // a full disk is not a lock: the write itself says so
    } finally { db.exec(`PRAGMA busy_timeout = ${was}`); }
    if (Date.now() >= until) return false;
    await sleep(100);
  }
}

/** fetch, whose answer comes back when nothing else holds the log: what is written after it goes in. */
export const patientFetch = (log: Log, fetchImpl: typeof fetch = fetch): typeof fetch => async (url, init) => {
  const res = await fetchImpl(url, init);
  // the largest honest answer (a LoTW report); each caller holds its own to its own limit
  const body = await readBytes(res, LOG);
  await writable(log);
  return new Response([101, 204, 205, 304].includes(res.status) ? null : new Uint8Array(body), { status: res.status, statusText: res.statusText, headers: res.headers });
};

/** Many writes, a few at a time: one transaction per chunk, with the event loop (and other processes) let in between. */
export async function inChunks<T>(log: Log, items: T[], size: number, fn: (item: T) => void): Promise<void> {
  for (let i = 0; i < items.length; i += size) {
    await writable(log);
    inTx(log.db, () => { for (const x of items.slice(i, i + size)) fn(x); });
    await sleep(0);
  }
}

/** Delete rows older than `before` from a table ordered by `col`, a chunk at a time. Returns how many went. */
export async function pruneOld(log: Log, table: string, col: string, before: number, size = 2000): Promise<number> {
  let n = 0;
  for (;;) {
    const edge = log.db.prepare(`SELECT ${col} AS at FROM ${table} WHERE ${col} < ? ORDER BY ${col} LIMIT 1 OFFSET ?`).get(before, size) as { at: number } | undefined;
    if (!await writable(log)) return n;
    n += Number(log.db.prepare(`DELETE FROM ${table} WHERE ${col} < ?`).run(edge ? edge.at + 1 : before).changes);
    if (!edge) return n;
    await sleep(20);
  }
}

// ── Records that may wait a second: decodes, saved messages ─────────────────────────────────────────────────────

const MAX_WAITING = 20_000;
interface Waiting { fns: (() => void)[]; timer?: NodeJS.Timeout; failedAt: number; saidAt: number }
const waiting = new WeakMap<Log, Waiting>();

/** Run a write within the second, together with the others waiting (one commit for a whole period of decodes). */
export function defer(log: Log, fn: () => void): void {
  let w = waiting.get(log);
  if (!w) waiting.set(log, (w = { fns: [], failedAt: 0, saidAt: 0 }));
  w.fns.push(fn);
  if (w.fns.length > MAX_WAITING) w.fns.splice(0, w.fns.length - MAX_WAITING);
  arm(log, w);
}
function arm(log: Log, w: Waiting): void {
  if (w.timer) return;
  w.timer = setTimeout(() => { w.timer = undefined; flushDeferred(log); }, 1000);
  w.timer.unref?.();
}

/** Write what is waiting now. Kept for another try when the log cannot be written; never throws. */
export function flushDeferred(log: Log, now = false): void {
  const w = waiting.get(log);
  if (!w || !w.fns.length || (!now && Date.now() - w.failedAt < 900)) return;
  clearTimeout(w.timer); w.timer = undefined;
  const fns = w.fns;
  try {
    inTx(log.db, () => { for (const f of fns) f(); });
    w.fns = [];
  } catch (e) {
    if (!isBusy(e) && !isFull(e)) { // one of them is no good: the rest go in on their own
      w.fns = [];
      for (const f of fns) try { f(); } catch (x) { console.error('saving decodes:', (x as Error).message); }
      return;
    }
    w.failedAt = Date.now();
    if (!isBusy(e) && Date.now() - w.saidAt > 60_000) { w.saidAt = Date.now(); console.error('saving decodes:', (e as Error).message); }
    arm(log, w);
  }
}

/** Run a write now; when another process holds the log, within the second instead. */
export function writeSoon(log: Log, fn: () => void): void {
  try { fn(); } catch (e) { if (!isBusy(e)) throw e; defer(log, fn); }
}

// ── Is the log writable at all? ─────────────────────────────────────────────────────────────────────────────────

const MIN_FREE = 20 * 2 ** 20;
const tested = new WeakMap<Log, { at: number; error: string | null }>();
/** Why the log cannot be written (a full disk, a read-only mount), or null. Another process writing right now is fine. */
export function writeProblem(log: Log, maxAgeMs = 15_000): string | null {
  const c = tested.get(log);
  if (c && Date.now() - c.at < maxAgeMs) return c.error;
  let error: string | null = null;
  try { inTx(log.db, () => log.setState('health.write', `${new Date().toISOString()} ${'x'.repeat(1000)}`)); } catch (e) { if (!isBusy(e)) error = (e as Error).message; }
  // that small write may fit in space SQLite already has when the next QSO would not
  const file = log.db.location();
  if (!error && file) try { const f = statfsSync(dirname(file)); if (f.bavail * f.bsize < MIN_FREE) error = `the disk with the log is full (${Math.round((f.bavail * f.bsize) / 2 ** 20)} MB left)`; } catch { /* no such call on this system */ }
  tested.set(log, { at: Date.now(), error });
  return error;
}
