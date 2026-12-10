// Every fresh decoded message, kept 90 days (digital_messages): who called whom is not in perf_rx, and cannot be
// rebuilt. Writes are collected for a second and go in as one transaction, so a busy period costs one commit.
import { inTx, isBusy, pruneOld } from '../../dbsafe.js';
import { offload } from '../../offload.js';
import type { Config } from '../../config.js';
import type { Log } from '../../db.js';

export const SCHEMA = `
CREATE TABLE IF NOT EXISTS digital_messages (
  at INTEGER NOT NULL, band TEXT NOT NULL, dial INTEGER NOT NULL, df INTEGER NOT NULL, mode TEXT NOT NULL, snr INTEGER NOT NULL,
  message TEXT NOT NULL, call TEXT, to_call TEXT, PRIMARY KEY (at, band, message)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS digital_messages_call ON digital_messages(call, at);
CREATE INDEX IF NOT EXISTS digital_messages_to ON digital_messages(to_call, at) WHERE to_call IS NOT NULL;
`;
const KEEP_MS = 90 * 86400_000;
/** And never more than this many (about 500 MB), however busy the bands. */
const KEEP_ROWS = 4_000_000;

/** What a message says: a call to someone (with or without a grid), a report, an R-report, RR73/RRR, 73, or a CQ. */
export type What = 'cq' | 'call' | 'grid' | 'report' | 'rreport' | 'roger' | '73' | 'other';
export interface Read { from: string | null; to: string | null; what: What; /** The report in it, "-12". */ report: string | null }

const bare = (x: string | undefined) => (x ?? '').replace(/[<>;]/g, '').toUpperCase();
const isCall = (x: string) => x.length >= 3 && /\d/.test(x) && /[A-Z]/.test(x);
const orNull = (x: string) => (isCall(x) ? x : null);

/** Read an FT8-style message. `me` matters only for a Fox message, which speaks to two stations at once. */
export function read(message: string, me = ''): Read {
  const w = message.trim().toUpperCase().split(/\s+/);
  if (w[0] === 'CQ' || w[0] === 'QRZ') {
    const call = w.slice(1).map(bare).find((x) => isCall(x) && !/^\d{3}$/.test(x) && !/^[A-R]{2}\d{2}$/.test(x)) ?? null;
    return { from: call, to: null, what: 'cq', report: null };
  }
  if (w.length >= 4 && w[1]!.endsWith(';')) {
    const from = orNull(bare(w[3]));
    if (me && bare(w[0]) === me.toUpperCase()) return { from, to: orNull(bare(w[0])), what: 'roger', report: null };
    const rep = /^[+-]\d{2}$/.test(w.at(-1)!) ? w.at(-1)! : null;
    return { from, to: orNull(bare(w[2])), what: rep ? 'report' : 'other', report: rep };
  }
  if (w.length < 2) return { from: null, to: null, what: 'other', report: null };
  const to = orNull(bare(w[0])), from = orNull(bare(w[1])), last = w.at(-1)!;
  const r = (what: What, report: string | null = null): Read => ({ from, to, what, report });
  if (w.length === 2) return r('call');
  if (/^(RR73|RRR)$/.test(last)) return r('roger');
  if (last === '73') return r('73');
  if (/^R[+-]\d{2}$/.test(last)) return r('rreport', last.slice(1));
  if (/^[+-]\d{2}$/.test(last)) return r('report', last);
  if (/^[A-R]{2}\d{2}$/.test(last)) return r(w[2] === 'R' ? 'rreport' : 'grid');
  return r('other');
}

export interface Message { at: number; band: string; dial: number; df: number; mode: string; snr: number; message: string; call: string | null }
interface Buf { rows: Message[]; timer?: NodeJS.Timeout }
const bufs = new WeakMap<Log, Buf>();

/** Keep a fresh decode. Never throws. */
export function recordMessage(log: Log, m: Message): void {
  if (!m.band || !m.message.trim()) return;
  let b = bufs.get(log);
  if (!b) bufs.set(log, (b = { rows: [] }));
  b.rows.push(m);
  if (b.timer) return;
  b.timer = setTimeout(() => flush(log), 1000);
  b.timer.unref?.();
}

/** Write what is waiting (before anything reads the table, and on stop). */
export function flush(log: Log): void {
  const b = bufs.get(log);
  if (!b) return;
  clearTimeout(b.timer); b.timer = undefined;
  if (!b.rows.length) return;
  const rows = b.rows.slice(-KEEP_WAITING);
  try {
    inTx(log.db, () => {
      const ins = log.db.prepare('INSERT OR IGNORE INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
      for (const m of rows) {
        const msg = m.message.trim().toUpperCase();
        ins.run(Math.round(m.at), m.band.toUpperCase(), Math.round(m.dial), Math.round(m.df), m.mode, Math.round(m.snr), msg, m.call?.toUpperCase() ?? null, read(msg).to);
      }
    });
    b.rows = [];
  } catch (e) {
    if (!isBusy(e)) console.error('digital:', (e as Error).message);
    // another program has the log, or the disk is full: kept, and tried again
    b.rows = rows;
    b.timer = setTimeout(() => flush(log), isBusy(e) ? 1000 : 30_000);
    b.timer.unref?.();
  }
}
/** Messages that wait in memory at most, while the log cannot be written. */
const KEEP_WAITING = 20_000;

/** Messages older than this must go for the table to hold no more than `rows`; null when it holds fewer. */
export function overCap(log: Log, rows = KEEP_ROWS): number | null {
  return (log.db.prepare('SELECT at FROM digital_messages ORDER BY at DESC LIMIT 1 OFFSET ?').get(rows) as { at: number } | undefined)?.at ?? null;
}

/** Drop what is too old or too many, a little at a time. */
export async function prune(cfg: Config, log: Log, now = Date.now()): Promise<number> {
  const old = await pruneOld(log, 'digital_messages', 'at', now - KEEP_MS);
  const over = await offload(cfg, log, 'digital', 'digital.overCap', { rows: KEEP_ROWS }, () => overCap(log), 0);
  return old + (over === null ? 0 : await pruneOld(log, 'digital_messages', 'at', over + 1));
}

export interface Row { at: number; band: string; mode: string; snr: number; df: number; message: string; call: string | null }
const COLS = 'at, band, mode, snr, df, message, call';

/** What a station sent on a band in a span, oldest first. */
export function sentBy(log: Log, call: string, band: string, from: number, to: number): (Row & Read)[] {
  const rows = log.db.prepare(`SELECT ${COLS} FROM digital_messages WHERE call = ? AND at >= ? AND at <= ? AND band = ? ORDER BY at`).all(call, from, to, band.toUpperCase()) as unknown as Row[];
  return rows.map((r) => ({ ...r, ...read(r.message) }));
}

/**
 * Saved messages with a call or any text in them, newest first. A text search reads the newest days first and stops after
 * `capMs`; `searchedTo` is then the moment it got back to, and null when nothing was left out.
 */
export function search(log: Log, q: string, limit: number, now = Date.now(), capMs = 400): { rows: Row[]; searchedTo: number | null } {
  flush(log);
  const s = q.trim().toUpperCase().slice(0, 40);
  if (!s) return { rows: log.db.prepare(`SELECT ${COLS} FROM digital_messages ORDER BY at DESC LIMIT ?`).all(limit) as unknown as Row[], searchedTo: null };
  if (/^[A-Z0-9/]{3,13}$/.test(s) && isCall(s)) {
    const rows = log.db.prepare(`SELECT ${COLS} FROM (SELECT * FROM (SELECT ${COLS} FROM digital_messages WHERE call = ? ORDER BY at DESC LIMIT ?)
      UNION SELECT * FROM (SELECT ${COLS} FROM digital_messages WHERE to_call = ? ORDER BY at DESC LIMIT ?)) ORDER BY at DESC LIMIT ?`).all(s, limit, s, limit, limit) as unknown as Row[];
    if (rows.length) return { rows, searchedTo: null };
  }
  const out: Row[] = [], t0 = Date.now(), day = 86400_000;
  const st = log.db.prepare(`SELECT ${COLS} FROM digital_messages WHERE at >= ? AND at < ? AND message LIKE ? ESCAPE '\\' ORDER BY at DESC LIMIT ?`);
  const like = `%${s.replace(/[\\%_]/g, '\\$&')}%`;
  let hi = now + day;
  for (; hi > now - KEEP_MS && out.length < limit && Date.now() - t0 < capMs; hi -= day)
    out.push(...(st.all(hi - day, hi, like, limit - out.length) as unknown as Row[]));
  return { rows: out, searchedTo: hi > now - KEEP_MS && out.length < limit ? hi : null };
}
