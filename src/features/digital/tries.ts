// Our calls to stations and how they went. Transmissions (perf_tx) are grouped into tries: one run of messages to
// one station on one band. What happened, and why, is read from the saved messages around it. Where they do not
// show a reason, the answer is "not known".
import type { Log } from '../../db.js';
import { flush, read, sentBy, type Read } from './messages.js';

export const SCHEMA = `
CREATE TABLE IF NOT EXISTS digital_tries (
  id INTEGER PRIMARY KEY, until INTEGER NOT NULL, call TEXT NOT NULL, band TEXT NOT NULL, mode TEXT NOT NULL, tries INTEGER NOT NULL, outcome TEXT NOT NULL,
  cause TEXT NOT NULL, text TEXT NOT NULL, confidence TEXT NOT NULL, cold INTEGER NOT NULL, answered INTEGER NOT NULL, heard INTEGER NOT NULL,
  tail INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS digital_tries_call ON digital_tries(band, id);
`;

export interface TryResult { id: number; at: string; call: string; band: string; tries: number; outcome: 'worked' | 'no-answer' | 'lost'; cause: 'busy' | 'not-copied' | 'faded' | 'you' | 'unknown'; text: string; confidence: 'likely' | 'maybe' | 'unknown'; /** A tail-end: called as its contact with someone else ended. */ tail: boolean }
export interface Tx { start: number; end: number; band: string; mode: string; msg: string; fwd: number | null; swr: number | null; what: Read['what'] }
export interface Group { call: string; band: string; mode: string; txs: Tx[] }
export interface TryCtx { me: string; /** SWR at which the server stops transmitting. */ swrStop: number; notices: { at: string; text: string; level?: string }[]; /** The station being worked right now: not over yet. */ active: string | null }

const GAP_MS = 5 * 60_000;
const HOUR = 3600_000;
export const periodMsOf = (mode: string) => (mode.toUpperCase() === 'FT4' ? 7500 : mode.toUpperCase() === 'FT8' ? 15_000 : 60_000);
const sameCall = (a: string | null, b: string) => a === b.toUpperCase();

/**
 * Runs of transmissions to one station on one band; a CQ or 5 minutes ends a run, and so does another station unless
 * `interleaved`: then working someone in between and coming back is one try.
 */
export function groupTries(txs: (Omit<Tx, 'what'>)[], me: string, interleaved = false): Group[] {
  const out: Group[] = [];
  let open = 0; // the first run that a CQ has not closed
  for (const t of txs) {
    const r = read(t.msg);
    const call = r.what !== 'cq' && sameCall(r.from, me) ? r.to : null;
    if (!call) { open = out.length; continue; }
    const x = { ...t, what: r.what };
    const from = interleaved ? open : Math.max(open, out.length - 1);
    const run = out.slice(from).findLast((g) => g.call === call && g.band === t.band && t.start - g.txs.at(-1)!.start <= GAP_MS);
    if (run) run.txs.push(x);
    else out.push({ call, band: t.band, mode: t.mode, txs: [x] });
  }
  return out;
}

type Verdict = Pick<TryResult, 'tries' | 'outcome' | 'cause' | 'text' | 'confidence' | 'tail'> & { cold: boolean; answered: boolean };

/**
 * A tail-end: the last we heard of the station before our first call, at most two periods earlier, was its RR73, RRR
 * or 73 to someone else.
 */
export function isTail(last: Pick<Read, 'what' | 'to'> & { at: number } | undefined, firstAt: number, P: number, me: string): boolean {
  return !!last && firstAt - last.at <= 2 * P + 2000 && (last.what === 'roger' || last.what === '73') && !!last.to && !sameCall(last.to, me);
}

const migrated = new WeakSet<Log>();
/** A table from before the tail column gets it, and its tail-ends marked from the messages kept (once per log). */
function withTail(log: Log, me = ''): void {
  if (!migrated.has(log)) {
    migrated.add(log);
    const cols = (log.db.prepare('PRAGMA table_info(digital_tries)').all() as { name: string }[]).map((c) => c.name);
    if (!cols.includes('tail')) log.db.exec('ALTER TABLE digital_tries ADD COLUMN tail INTEGER NOT NULL DEFAULT 0');
  }
  // the backfill needs our call, so it waits for the first settle
  if (me && !log.getState('tries.tails')) { markTails(log, me); log.setState('tries.tails', new Date().toISOString()); }
}

/** Marks the tail-ends among tries judged before the column existed, from the messages kept (2026-12-15). */
export function markTails(log: Log, me: string): number {
  const rows = log.db.prepare('SELECT id, call, band, mode FROM digital_tries WHERE tail = 0').all() as { id: number; call: string; band: string; mode: string }[];
  const prev = log.db.prepare('SELECT at, message FROM digital_messages WHERE call = ? AND band = ? AND at < ? AND at >= ? ORDER BY at DESC LIMIT 1');
  const set = log.db.prepare('UPDATE digital_tries SET tail = 1 WHERE id = ?');
  let n = 0;
  for (const r of rows) {
    const P = periodMsOf(r.mode), m = prev.get(r.call, r.band, r.id, r.id - 2 * P - 2000) as { at: number; message: string } | undefined;
    if (m && isTail({ ...read(m.message), at: m.at }, r.id, P, me)) { set.run(r.id); n++; }
  }
  return n;
}

/** Logged from this run: a QSO's time falls within it (or just before, when they called first). */
export const inLog = (log: Log, call: string, band: string, from: number, to: number) => {
  const iso = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z/, 'Z');
  return !!log.db.prepare('SELECT 1 FROM qsos WHERE call = ? AND upper(band) = ? AND ts >= ? AND ts <= ? AND coalesce(json_extract(fields, \'$.APP_W1GIV_BUSTED\'), \'\') != \'Y\'').get(call, band, iso(from - 150_000), iso(to + 90_000))
    || !!log.db.prepare('SELECT 1 FROM wsjtx_pending WHERE call = ? AND at >= ? AND at <= ?').get(call, iso(from), iso(to + 180_000));
};

/** Something wrong at our end over these transmissions, in words; null when nothing shows. */
function ourFault(txs: Tx[], P: number, ctx: TryCtx): string | null {
  if (!txs.length) return null;
  const metered = txs.filter((t) => t.fwd !== null);
  if (metered.length && metered.every((t) => t.fwd! < 1)) return 'Your radio put out 0 W.';
  const swr = Math.max(...txs.map((t) => t.swr ?? 0));
  if (swr >= ctx.swrStop) return `Your SWR was ${swr.toFixed(1)}.`;
  const from = txs[0]!.start, to = txs.at(-1)!.end + 2000;
  const bad = ctx.notices.find((n) => n.level === 'bad' && Date.parse(n.at) >= from && Date.parse(n.at) <= to);
  if (bad) return bad.text.split(/(?<=[.:]) /)[0]!.replace(/:$/, '.');
  if (txs.every((t) => t.end - t.start < 0.4 * P)) return 'Your transmission was cut short.';
  return null;
}

const MINE: Record<string, string> = { report: 'report', rreport: 'report', roger: 'RR73', '73': '73', grid: 'call', call: 'call' };

/** How one try went. `now` caps what can be known. Null when the run is only the tail of an earlier contact. */
export function judge(log: Log, g: Group, ctx: TryCtx): Verdict | null {
  const P = periodMsOf(g.mode), first = g.txs[0]!, last = g.txs.at(-1)!;
  if (first.what === 'roger' || first.what === '73' || first.what === 'other') return null;
  const heard = sentBy(log, g.call, g.band, first.start - 150_000, last.start + 6 * P);
  const toUs = (m: Read) => sameCall(m.to, ctx.me);
  const before = heard.filter((m) => m.at < first.start), after = heard.filter((m) => m.at >= first.start);
  const cold = !before.some(toUs), tail = isTail(before.at(-1), first.start, P, ctx.me);
  const ans = after.filter(toUs);
  const n = ans.length ? Math.max(1, g.txs.filter((t) => t.start < ans[0]!.at).length) : g.txs.length;
  const v = (outcome: TryResult['outcome'], cause: TryResult['cause'], text: string, confidence: TryResult['confidence']): Verdict => ({ tries: n, outcome, cause, text, confidence, tail, cold, answered: outcome === 'worked' || ans.length > 0 || !cold });
  const call = g.call;
  // busy: a report, R-report or grid to someone else (RR73 and 73 end a contact, so they say nothing)
  const working = (ms: typeof after) => ms.find((m) => m.to && !toUs(m) && ['report', 'rreport', 'grid', 'call'].includes(m.what));
  const cqs = (ms: typeof after) => ms.filter((m) => m.what === 'cq').length;
  const bandAlive = () => !!log.db.prepare('SELECT 1 FROM digital_messages WHERE at > ? AND at <= ? AND band = ? LIMIT 1').get(last.start + 1000, last.start + 5 * P, g.band);
  const said = (m: Read) => m.what === 'roger' || m.what === '73' || m.what === 'rreport';

  if (inLog(log, call, g.band, first.start, last.end)) return v('worked', 'unknown', cold && n > 1 ? `Worked after ${n} calls.` : 'Worked.', 'likely');

  if (ans.length || !cold) {
    const theirs = [...before.filter(toUs), ...ans], lt = theirs.at(-1)!;
    if (theirs.some(said) && g.txs.some((t) => ['report', 'rreport', 'roger', '73'].includes(t.what))) return v('worked', 'unknown', 'Both reports went across, but it is not in the log.', 'maybe');
    const mine = g.txs.filter((t) => t.start >= lt.at), later = after.filter((m) => m.at > lt.at);
    const other = working(later);
    if (!mine.length) {
      const next = (log.db.prepare('SELECT msg FROM perf_tx WHERE start >= ? AND start <= ? ORDER BY start').all(lt.at, lt.at + GAP_MS) as { msg: string }[])
        .map((t) => read(t.msg).to).find((to) => to && to !== g.call && to !== 'CQ');
      return v('lost', 'you', next ? `They answered while you were working ${next}, and got nothing back.` : 'They answered, and nothing was sent back.', 'likely');
    }
    const fault = ourFault(mine, P, ctx);
    if (fault) return v('lost', 'you', fault, 'likely');
    if (other) return v('lost', 'busy', `They answered you, then went on to ${other.to}.`, 'likely');
    const c = cqs(later);
    if (c) return v('lost', 'not-copied', `They went back to CQ, so your ${MINE[mine.at(-1)!.what] ?? 'message'} probably did not get through.`, c > 1 ? 'likely' : 'maybe');
    if (bandAlive()) return v('lost', 'faded', 'They answered, then you stopped hearing them.', mine.length > 1 ? 'likely' : 'maybe');
    return v('lost', 'unknown', 'They answered, then nothing more was decoded on the band. Not known why.', 'unknown');
  }

  const fault = ourFault(g.txs, P, ctx);
  if (fault) return v('no-answer', 'you', fault, 'likely');
  const other = working(after);
  if (other) {
    // only their last message before the call says whom they were working: one further back may be a contact they had
    // left, or a call nobody had answered yet
    const busy = (m: Read | undefined) => !!m && m.to === other.to && m.what !== 'roger' && m.what !== '73';
    const prev = before.at(-1);
    return v('no-answer', 'busy', busy(prev) ? `They were already working ${other.to}.`
      : prev && prev.to !== other.to && before.some(busy) ? `They went back to ${other.to}, whom they had called earlier.`
        : `They answered ${other.to} instead.`, 'likely');
  }
  const c = cqs(after);
  if (c) {
    const copied = log.db.prepare('SELECT 1 FROM psk_reports WHERE call = ? AND rx_call = ? AND at >= ? AND at <= ? AND upper(band) = ? LIMIT 1')
      .get(ctx.me, call, Math.floor(first.start / 1000), Math.ceil((last.start + 6 * P) / 1000), g.band);
    if (copied) return v('no-answer', 'unknown', 'They reported hearing you but kept calling CQ. Not known why.', 'unknown');
    // after a tail-end they had only just finished a contact: they started calling CQ, they did not keep at it
    if (tail) return v('no-answer', 'not-copied', 'They went on to call CQ, so they may not have copied you.', c > 1 ? 'likely' : 'maybe');
    return c > 1 ? v('no-answer', 'not-copied', 'They kept calling CQ, so they probably did not copy you.', 'likely') : v('no-answer', 'not-copied', 'They called CQ again, so they may not have copied you.', 'maybe');
  }
  // a tail-end often goes unanswered: the station may leave, or answer another caller we did not copy (2026-12-15)
  if (tail) return v('no-answer', 'unknown', after.length ? 'They did not answer you.' : 'They were not heard again after their contact.', 'unknown');
  return v('no-answer', 'unknown', after.length ? 'They did not answer you. Not known why.' : 'You did not hear them again. Not known why.', 'unknown');
}

/** Finished tries since `since`, judged and kept in digital_tries (a later look may know more and corrects the row). */
export function settle(log: Log, ctx: TryCtx, now = Date.now(), since = now - 45 * 60_000): void {
  if (!ctx.me) return;
  withTail(log, ctx.me);
  flush(log);
  // messages were not always saved: a try from before that cannot be judged
  const from = (log.db.prepare('SELECT MIN(at) m FROM digital_messages').get() as { m: number | null }).m;
  if (from === null) return;
  const txs = log.db.prepare('SELECT start, end, band, mode, msg, fwd, swr FROM perf_tx WHERE start >= ? AND start <= ? ORDER BY start').all(since - 4 * GAP_MS, now) as unknown as Omit<Tx, 'what'>[];
  const newest = Math.max(...txs.map((t) => t.start));
  groupTries(txs, ctx.me, true).forEach((g) => {
    const first = g.txs[0]!, last = g.txs.at(-1)!;
    if (first.start < Math.max(since, from)) return;
    // a contact in the log is judged at once (it shows under Last calls as it is logged); any other waits until the
    // station has had its turn to answer our last message (1.5 s more: the decodes). Not for the minutes a late answer is
    // listened for (2027-01-01, "it seems to wait until i call someone again"): one that comes judges it again
    const done = inLog(log, g.call, g.band, first.start, last.end);
    if (!done && (now - last.start < 2 * periodMsOf(g.mode) + 1500 || (last.start === newest && g.call === ctx.active))) return;
    const v = judge(log, g, ctx);
    if (!v) return;
    const heard = log.db.prepare('SELECT 1 FROM psk_reports WHERE call = ? AND rx_call = ? AND at >= ? AND at <= ? AND upper(band) = ? LIMIT 1').get(ctx.me, g.call, Math.floor((first.start - HOUR) / 1000), Math.floor((first.start - 8000) / 1000), g.band);
    log.db.prepare(`INSERT INTO digital_tries (id, until, call, band, mode, tries, outcome, cause, text, confidence, cold, answered, heard, tail) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET until = excluded.until, tries = excluded.tries, outcome = excluded.outcome, cause = excluded.cause, text = excluded.text, confidence = excluded.confidence, cold = excluded.cold, answered = excluded.answered, tail = excluded.tail`)
      .run(first.start, last.end, g.call, g.band, g.mode, v.tries, v.outcome, v.cause, v.text, v.confidence, v.cold ? 1 : 0, v.answered ? 1 : 0, heard ? 1 : 0, v.tail ? 1 : 0);
  });
}

export function latest(log: Log, n = 10): TryResult[] {
  withTail(log);
  const rows = log.db.prepare('SELECT id, call, band, tries, outcome, cause, text, confidence, tail FROM digital_tries ORDER BY id DESC LIMIT ?').all(n) as unknown as (Omit<TryResult, 'at' | 'tail'> & { tail: number })[];
  return rows.map((r) => ({ ...r, tail: !!r.tail, at: new Date(r.id).toISOString() }));
}

/** Per call on a band: calls in the last 24 h that led nowhere, and when the last such try ended. */
export function missedOn(log: Log, band: string, now = Date.now()): Map<string, { n: number; until: number }> {
  const rows = log.db.prepare("SELECT call, SUM(tries) n, MAX(until) until FROM digital_tries WHERE band = ? AND id >= ? AND outcome != 'worked' AND cause != 'you' GROUP BY call").all(band, now - 24 * HOUR) as { call: string; n: number; until: number }[];
  return new Map(rows.map((r) => [r.call, r]));
}

/** Counts of first calls (not answers to a station that called us) and how many were answered. */
export function odds(log: Log): { tries: number; answered: number; percentReady: boolean; calibration: string | null; /** Tail-ends, counted apart (2026-12-15). */ tails: { n: number; worked: number } } {
  withTail(log);
  const t = log.db.prepare(`SELECT COUNT(*) n, coalesce(SUM(outcome = 'worked'), 0) w FROM digital_tries WHERE tail = 1 AND cause != 'you'`).get() as { n: number; w: number };
  const r = log.db.prepare(`SELECT COUNT(*) n, coalesce(SUM(answered), 0) a, coalesce(SUM(heard), 0) hn, coalesce(SUM(heard * answered), 0) ha FROM digital_tries WHERE cold = 1 AND tail = 0 AND cause != 'you'`).get() as { n: number; a: number; hn: number; ha: number };
  const ready = r.n >= 200;
  return { tries: r.n, answered: r.a, percentReady: ready, tails: { n: t.n, worked: t.w },
    calibration: ready && r.hn >= 20 && r.n - r.hn >= 20 ? `Stations that had reported your signal answered ${r.ha} of ${r.hn} calls; the rest ${r.a - r.ha} of ${r.n - r.hn}.` : null };
}
