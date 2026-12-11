// The chance that a station answers a call: a small logistic model, learned from every call of ours that has ended.
// On few calls it leans on the starting weights below (first measured on 137 calls, 2026-12-10); as calls add up it
// follows them. Each call is kept with the chance worked out from the calls before it only, so the page can say
// honestly how right it has been. Receivers near a station are left out: they turned out no better than chance.
import type { Log } from '../../db.js';
import { flush, read } from './messages.js';
import { groupTries, inLog, periodMsOf, type Tx } from './tries.js';

export const SCHEMA = `
CREATE TABLE IF NOT EXISTS digital_chances (
  id INTEGER PRIMARY KEY, until INTEGER NOT NULL, call TEXT NOT NULL, band TEXT NOT NULL, x TEXT NOT NULL, p REAL NOT NULL, ans INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS digital_chances_band ON digital_chances(band, id);
`;

/** What is known when the call is made. */
export interface Facts {
  /** How we copy them, dB. */ snr: number | null;
  /** They copied us within the hour. */ heard: boolean; /** Their report of us, dB. */ heardSnr: number | null;
  /** Our last calls to others on this band in two hours. */ recent: { n: number; answered: number };
  /** Calls to them on this band in a day that got nothing. */ missed: number;
  /** Others calling them just now. */ others: number;
  /** All our earlier calls to others on this band. */ band?: { n: number; answered: number };
}
const BASE = 0.35;
/** Of all his calls, the share answered (188, 2026-12-11). By band it went from 23% on 40 m to 53% on 20 m. */
const ALL = 0.38;
const lg = (p: number) => Math.log(p / (1 - p));
const cap = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
/** 1, then one number per fact, near -2..2. */
const vec = (f: Facts) => [1, (cap(f.snr ?? -13, -24, 5) + 13) / 8, f.heard ? 1 : 0, f.heard && f.heardSnr !== null ? (cap(f.heardSnr, -24, 5) + 12) / 8 : 0,
  lg((f.recent.answered + 3 * BASE) / (f.recent.n + 3)) - lg(BASE), Math.min(3, f.missed), Math.min(5, f.others),
  f.band ? lg((f.band.answered + 12 * ALL) / (f.band.n + 12)) - lg(ALL) : 0];
const START = [-0.75, 0.4, 0.8, 0.2, 0.4, -0.4, -0.25, 0.5], HOLD = [2, 6, 6, 6, 6, 6, 6, 6];
const LEARN = 1000;

const at = (w: number[], v: number[]) => 1 / (1 + Math.exp(-w.reduce((s, a, i) => s + a * v[i]!, 0)));
/** Ridge logistic regression towards START, by Newton's method. */
export function fit(rows: { f: Facts; ans: boolean }[]): number[] {
  const n = START.length;
  let w = [...START];
  const vs = rows.map((r) => ({ v: vec(r.f), y: r.ans ? 1 : 0 }));
  for (let it = 0; it < 12; it++) {
    const m = w.map((x, i) => { const r = Array<number>(n + 1).fill(0); r[i] = HOLD[i]!; r[n] = HOLD[i]! * (START[i]! - x); return r; });
    for (const { v, y } of vs) {
      const p = at(w, v), q = p * (1 - p);
      for (let i = 0; i < n; i++) { m[i]![n]! += (y - p) * v[i]!; for (let j = 0; j < n; j++) m[i]![j]! += q * v[i]! * v[j]!; }
    }
    // the matrix is positive definite (HOLD is on its diagonal): no pivoting needed
    for (let i = 0; i < n; i++) {
      const d = m[i]![i]!;
      for (let j = i; j <= n; j++) m[i]![j]! /= d;
      for (let k = 0; k < n; k++) if (k !== i) { const c = m[k]![i]!; for (let j = i; j <= n; j++) m[k]![j]! -= c * m[i]![j]!; }
    }
    const step = m.map((r) => cap(r[n]!, -1, 1));
    w = w.map((x, i) => x + step[i]!);
    if (step.every((s) => Math.abs(s) < 1e-4)) break;
  }
  return w;
}

interface Row { id: number; until: number; call: string; band: string; x: string; p: number; ans: number }
const models = new WeakMap<Log, { last: number; n: number; w: number[] }>();
function model(log: Log): { n: number; w: number[] } {
  const last = (log.db.prepare('SELECT MAX(id) m FROM digital_chances').get() as { m: number | null }).m ?? 0;
  const c = models.get(log);
  if (c && c.last === last) return c;
  const rows = log.db.prepare('SELECT band, x, ans FROM digital_chances ORDER BY id DESC LIMIT ?').all(LEARN) as unknown as Row[];
  // a call kept before the band counted: what had happened on it by then
  const by = new Map<string, { n: number; answered: number }>();
  const facts = rows.reverse().map((r) => {
    const f = JSON.parse(r.x) as Facts, b = by.get(r.band) ?? { n: 0, answered: 0 };
    by.set(r.band, { n: b.n + 1, answered: b.answered + r.ans });
    return { f: { ...f, band: f.band ?? b }, ans: !!r.ans };
  });
  const m = { last, n: rows.length, w: fit(facts) };
  models.set(log, m);
  return m;
}

const DAY = 86400_000;
/** How our calls on this band went, up to `now`. */
export function history(log: Log, band: string, now: number): { recent: (call: string) => Facts['recent']; missed: (call: string) => number; band: (call: string) => NonNullable<Facts['band']> } {
  const all = log.db.prepare('SELECT COUNT(*) n, coalesce(SUM(ans), 0) a FROM digital_chances WHERE band = ? AND until < ?').get(band, now) as { n: number; a: number };
  const own = new Map((log.db.prepare('SELECT call, COUNT(*) n, SUM(ans) a FROM digital_chances WHERE band = ? AND until < ? GROUP BY call').all(band, now) as { call: string; n: number; a: number }[]).map((r) => [r.call, r]));
  const rows = log.db.prepare('SELECT call, until, ans FROM digital_chances WHERE band = ? AND id > ? AND until < ? ORDER BY id DESC').all(band, now - DAY, now) as unknown as Row[];
  return {
    recent: (call) => { const r = rows.filter((x) => x.call !== call && x.until > now - 2 * 3600_000).slice(0, 10); return { n: r.length, answered: r.filter((x) => x.ans).length }; },
    band: (call) => ({ n: all.n - (own.get(call)?.n ?? 0), answered: all.a - (own.get(call)?.a ?? 0) }),
    missed: (call) => rows.filter((x) => x.call === call && !x.ans).length,
  };
}
/** Who is being called by whom on this band in the last minute before `now`: not us, and not the one being worked. */
export function callers(log: Log, band: string, me: string, now: number): Map<string, Set<string>> {
  const out = new Map<string, Set<string>>();
  for (const r of log.db.prepare('SELECT message FROM digital_messages WHERE at > ? AND at <= ? AND band = ? AND to_call IS NOT NULL').all(now - 60_000, now, band) as { message: string }[]) {
    const m = read(r.message);
    if (!m.to || !m.from || m.from === me || (m.what !== 'grid' && m.what !== 'call')) continue;
    out.set(m.to, (out.get(m.to) ?? new Set()).add(m.from));
  }
  return out;
}

/** Every call of ours that has ended since the last one kept: what was known when it began, and whether it was answered. */
export function learn(log: Log, me: string, now = Date.now()): void {
  if (!me) return;
  flush(log);
  const from = (log.db.prepare('SELECT MAX(until) m FROM digital_chances').get() as { m: number | null }).m ?? 0;
  const txs = log.db.prepare('SELECT start, end, band, mode, msg, fwd, swr FROM perf_tx WHERE start > ? AND start <= ? ORDER BY start').all(from, now) as unknown as Omit<Tx, 'what'>[];
  for (const g of groupTries(txs, me)) {
    const first = g.txs[0]!, last = g.txs.at(-1)!, t = first.start;
    if (now - last.start < Math.max(120_000, 8 * periodMsOf(g.mode))) break; // not over yet, nor is anything after it
    if (first.what !== 'grid' && first.what !== 'call') continue; // they called us
    const seen = log.db.prepare('SELECT cold, answered FROM digital_tries WHERE id = ?').get(t) as { cold: number; answered: number } | undefined;
    if (seen && !seen.cold) continue;
    const ans = g.txs.some((x) => x.what !== 'grid' && x.what !== 'call') || !!seen?.answered || inLog(log, g.call, g.band, t, last.end);
    // no power, or cut short: that says nothing about them
    if (!ans && g.txs.every((x) => (x.fwd !== null && x.fwd < 1) || x.end - x.start < 0.5 * periodMsOf(g.mode))) continue;
    const snr = (log.db.prepare('SELECT snr FROM perf_rx WHERE band = ? AND at >= ? AND at <= ? AND call = ? ORDER BY at DESC LIMIT 1').get(g.band, t - 900_000, t, g.call) as { snr: number } | undefined)?.snr ?? null;
    const rep = log.db.prepare('SELECT snr FROM psk_reports WHERE call = ? AND at >= ? AND at <= ? AND rx_call = ? AND upper(band) = ? ORDER BY at DESC LIMIT 1').get(me, Math.floor(t / 1000) - 3600, Math.floor(t / 1000) - 8, g.call, g.band) as { snr: number | null } | undefined;
    const h = history(log, g.band, t);
    const f: Facts = { snr, heard: !!rep, heardSnr: rep?.snr ?? null, recent: h.recent(g.call), missed: h.missed(g.call), others: callers(log, g.band, me, t).get(g.call)?.size ?? 0, band: h.band(g.call) };
    log.db.prepare('INSERT OR IGNORE INTO digital_chances (id, until, call, band, x, p, ans) VALUES (?, ?, ?, ?, ?, ?, ?)').run(t, last.end, g.call, g.band, JSON.stringify(f), at(model(log).w, vec(f)), ans ? 1 : 0);
  }
}

export interface Chance { pct: number; why: string }
/** The chance of an answer, to the nearest 5%, and what it rests on. */
export function chanceOf(log: Log, f: Facts): Chance {
  const { w, n } = model(log);
  const pct = cap(Math.round(at(w, vec(f)) * 20) * 5, 5, 80);
  const why = [
    f.snr === null ? null : `You copy them ${f.snr >= -8 ? 'well' : f.snr >= -16 ? 'fairly' : 'weakly'} (${f.snr > 0 ? '+' : ''}${f.snr} dB)`,
    f.heard ? `They heard you in the last hour${f.heardSnr === null ? '' : ` (${f.heardSnr > 0 ? '+' : ''}${f.heardSnr} dB)`}` : 'No sign yet that they hear you',
    f.recent.n ? `${f.recent.answered} of your last ${f.recent.n} calls on this band got an answer` : null,
    f.band && f.band.n >= 10 ? `${f.band.answered} of all your ${f.band.n} calls on this band did` : null,
    f.missed ? `You called them ${f.missed === 1 ? 'once' : `${f.missed} times`} today with no answer` : null,
    f.others ? `${f.others} other${f.others === 1 ? '' : 's'} calling them now` : null,
  ].filter(Boolean).join('. ');
  return { pct, why: `About ${pct}% chance of an answer${n < 20 ? ', a rough guess so far' : `, going by ${n} calls of yours`}. ${why}.` };
}

/** How right it has been: calls it gave at least even odds, and those it gave little. Null until there is something to say. */
export function record(log: Log): string | null {
  const r = log.db.prepare('SELECT coalesce(SUM(p >= 0.5), 0) hi, coalesce(SUM(p >= 0.5 AND ans), 0) hia, coalesce(SUM(p < 0.25), 0) lo, coalesce(SUM(p < 0.25 AND ans), 0) loa FROM (SELECT p, ans FROM digital_chances ORDER BY id DESC LIMIT 300)').get() as { hi: number; hia: number; lo: number; loa: number };
  return r.hi >= 10 && r.lo >= 10 ? `Chance of an answer, checked: ${r.hia} of ${r.hi} answered at 50% or more, ${r.loa} of ${r.lo} under 25%.` : null;
}
