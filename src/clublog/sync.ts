// Club Log sync: every QSO of every station profile goes to the Club Log log of the profile's callsign (the owner
// chose "everything", 2026-12-16: every profile, one log per callsign there, still kept apart here).
//
// A run works out what Club Log should hold, from the log itself, so no edit path needs to remember it:
//   - a QSO not sent yet, or whose record changed since (an edit, a LoTW confirmation, a card), goes up in batches of
//     100 (POST /qso/batch). Club Log answers created, updated, duplicate or rejected per QSO, with its qsoid.
//   - a QSO that left (deleted, marked busted, unassigned) comes off by qsoid (POST /qso/deletions), and so does an
//     old copy when an edited QSO came back as a new contact under another qsoid.
//   - then the log matches (GET /logs/{call}/matches, since the last look less a day): shown on the QSO, never
//     counted for awards (the owner, 2026-12-16).
// A refused record keeps its hash and is not sent again until the QSO changes (or a run with retryErrors).
//
// Polite: one request at a time, at least 1.1 s apart (Club Log allows 60 a minute), at most UPLOAD_CAP QSOs a run.
// A refused token (401) stops automatic runs until the token changes; a 429 waits for its Retry-After. The token never
// reaches an event, the state table or an API reply: only its last four characters.

import { createHash } from 'node:crypto';
import { patientFetch, rollback, writable } from '../dbsafe.js';
import { noStations, type Config, type Station } from '../config.js';
import { notGet, ownedFetch } from '../locks.js';
import { isBusted, uploadProblem, Log, type QsoRow } from '../db.js';
import { core } from '../qso.js';
import { UNASSIGNED } from '../stations.js';
import { clublogRequest, ClublogError, redact } from './client.js';
import { clublogAdif, clublogFields, clublogHash, type Card } from './record.js';
import { gapMs, kickDelayMs } from '../gap.js';

/** QSOs uploaded per run. */
export const UPLOAD_CAP = 5000;
/** Club Log's batch limit. */
export const BATCH = 100;
/** Club Log matches allow fifteen minutes either way; so does finding the QSO a match is about. */
export const MATCH_MS = 15 * 60 * 1000;
/** Requests are at least this far apart (60 a minute is the account's limit). */
export const GAP_MS = 1100;
/** More QSOs gone than this (or 5% of the log) in one run are held until a run allows it. */
export const MASS_DELETE = 25;

export type ClublogStatus = 'uploaded' | 'error';

export interface ClublogRun {
  ok: boolean;
  started: string;
  finished: string;
  /** Created or brought up to date. */
  uploaded: number;
  duplicates: number;
  refused: number;
  /** Left for the next run (cap reached, or the run stopped). */
  left: number;
  deleted: number;
  /** QSOs newly marked as matched in Club Log. */
  matched: number;
  /** Club Log matches that fit no QSO here. */
  unmatched: number;
  error?: string;
}

export const tokenHint = (t: string) => `…${t.slice(-4)}`;
const tokenId = (t: string) => createHash('sha256').update(t).digest('hex').slice(0, 12);
const sleep = (ms: number) => (ms > 0 ? new Promise((r) => setTimeout(r, ms)) : Promise.resolve());

export interface RunOpts {
  fetchImpl?: typeof fetch;
  /** Pause between requests (ms). */
  gapMs?: number;
  cap?: number;
  /** Send QSOs Club Log refused before again, unchanged. */
  retryErrors?: boolean;
  /** Take more than MASS_DELETE QSOs off Club Log in one run. */
  allowDeletes?: boolean;
  /** Started by hand: tries even after a refused token. */
  manual?: boolean;
  now?: () => Date;
}

interface Item { id: number; call: string; adif: string; hash: string; prev: Prev | undefined }
interface Prev { qso_id: number; call: string; qsoid: string | null; hash: string; status: ClublogStatus; uploaded_at: string | null; matched_at: string | null; error?: string | null; warning?: string | null }

export type LogRow = QsoRow & { sent_at?: string | null; rcvd_at?: string | null };

function hasCards(log: Log): boolean {
  return !!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'qsl_cards'").get();
}

/** The log with each QSO's paper card dates (HamQTH reads it the same way). */
export function logRows(log: Log, ids?: number[]): LogRow[] {
  const join = hasCards(log) ? ', c.sent_at, c.rcvd_at FROM qsos q LEFT JOIN qsl_cards c ON c.qso_id = q.id' : ' FROM qsos q';
  const where = ids ? ` WHERE q.id IN (${ids.map(() => '?').join(',')})` : '';
  return log.db.prepare(`SELECT q.*${join}${where} ORDER BY q.ts`).all(...(ids ?? [])) as unknown as LogRow[];
}

/** Why a QSO stays off Club Log and HamQTH, or null. */
export function offReason(cfg: Config, r: QsoRow): string | null {
  if (isBusted(r)) return 'A busted call is never sent';
  if (r.station === UNASSIGNED || !cfg.stations.some((s) => s.id === r.station)) return 'It belongs to no station profile';
  return null;
}

export const cardOf = (r: LogRow): Card | null => (r.sent_at !== undefined ? { sent_at: r.sent_at ?? null, rcvd_at: r.rcvd_at ?? null } : null);

function record(cfg: Config, r: LogRow): { call: string; adif: string; hash: string } {
  const st = cfg.stations.find((s) => s.id === r.station) as Station;
  const adif = clublogAdif(clublogFields(r, st.callsign, cardOf(r)));
  return { call: st.callsign.toUpperCase(), adif, hash: clublogHash(adif) };
}

function prevMap(log: Log): Map<number, Prev> {
  return new Map((log.db.prepare('SELECT * FROM clublog_qsos').all() as unknown as Prev[]).map((p) => [p.qso_id, p]));
}

interface Plan { send: Item[]; problems: (Item & { why: string })[]; gone: Prev[]; current: number; /** Problems already recorded. */ held: number }

/** What Club Log should get, and what should come off it. */
export function plan(cfg: Config, log: Log, opts: { retryErrors?: boolean } = {}): Plan {
  const prev = prevMap(log);
  const out: Plan = { send: [], problems: [], gone: [], current: 0, held: 0 };
  const seen = new Set<number>();
  for (const r of logRows(log)) {
    if (offReason(cfg, r)) continue;
    seen.add(r.id);
    const rec = record(cfg, r), p = prev.get(r.id);
    const item: Item = { id: r.id, ...rec, prev: p };
    const bad = uploadProblem(Log.fullFields(r));
    if (bad) { if (p && p.hash === rec.hash && p.status === 'error') out.held++; else out.problems.push({ ...item, why: bad }); continue; }
    if (p && p.hash === rec.hash && p.call === rec.call && (p.status === 'uploaded' || !opts.retryErrors)) { out.current++; continue; }
    out.send.push(item);
  }
  for (const p of prev.values()) if (!seen.has(p.qso_id)) out.gone.push(p);
  return out;
}

/**
 * A new QSO goes up within a minute instead of waiting for the night: each call (re)starts a 30 s timer. Does nothing
 * without a token, outside `serve`, or with W1GIV_CLUBLOG_LIVE=0.
 */
let kickTimer: NodeJS.Timeout | null = null;
export function kickClublog(cfg: Config, log: Log, delayMs = kickDelayMs()): void {
  if (!cfg.clublogToken || process.env.W1GIV_CLUBLOG_LIVE === '0' || process.env.W1GIV_SERVING !== '1') return;
  if (kickTimer) clearTimeout(kickTimer);
  kickTimer = setTimeout(() => {
    kickTimer = null;
    writable(log).then(() => clublogSync(cfg, log, { fetchImpl: patientFetch(log) })).catch((e) => {
      if (!/already running|another Club Log sync|waiting|refused the token earlier/i.test(String(e))) log.event('clublog', false, `Club Log upload after a new QSO failed: ${(e as Error).message}`);
    });
  }, delayMs);
  kickTimer.unref();
}

export async function clublogSync(cfg: Config, log: Log, opts: RunOpts = {}): Promise<ClublogRun> {
  const token = cfg.clublogToken;
  if (!token) throw new Error('Club Log is not linked: set CLUBLOG_TOKEN');
  const now = opts.now ?? (() => new Date());
  const hold = log.getState('clublog.hold_until');
  if (hold && Date.parse(hold) > now().getTime()) throw new Error(`Club Log asked to wait: waiting until ${hold.slice(11, 16)} UTC`);
  if (!opts.manual && log.getState('clublog.refused_token') === tokenId(token)) throw new Error('Club Log refused the token earlier: replace CLUBLOG_TOKEN, or sync by hand to try it again');
  const none = noStations(cfg, log);
  if (none) throw new Error(none);
  if (!log.tryLock('clublog')) throw new Error('another Club Log sync is running (lock in the state table)');
  opts = { ...opts, fetchImpl: ownedFetch(log, 'clublog', notGet, opts.fetchImpl) };
  try { return await run(cfg, log, token, opts, now); } finally { log.unlock('clublog'); }
}

async function run(cfg: Config, log: Log, token: string, opts: RunOpts, now: () => Date): Promise<ClublogRun> {
  const res: ClublogRun = { ok: true, started: now().toISOString(), finished: '', uploaded: 0, duplicates: 0, refused: 0, left: 0, deleted: 0, matched: 0, unmatched: 0 };
  const gap = opts.gapMs ?? gapMs(GAP_MS);
  let requests = 0;
  const call = async <T,>(method: 'GET' | 'POST' | 'DELETE', path: string, body?: unknown): Promise<T> => {
    if (requests++ > 0) await sleep(gap);
    return clublogRequest<T>(token, method, path, body, opts.fetchImpl);
  };
  const reasons = new Map<string, number>();
  const badCalls = new Map<string, string>();
  try {
    const p = plan(cfg, log, opts);
    const at = now().toISOString();
    // a QSO that cannot go (no call, not a band...): said once, not sent; an old copy comes off
    for (const it of p.problems) {
      const why = `Not sent: ${it.why}`;
      // a copy sent before it went wrong comes off
      if (it.prev?.qsoid) queueDelete(log, it.prev.qsoid, it.prev.call, at);
      upsert(log, { qso_id: it.id, call: it.call, qsoid: null, hash: it.hash, status: 'error', uploaded_at: it.prev?.uploaded_at ?? null, error: why, warning: null, matched_at: it.prev?.matched_at ?? null, at });
      reasons.set(why, (reasons.get(why) ?? 0) + 1);
      res.refused++;
    }
    // QSOs that left come off Club Log. Many at once is more likely a profile dropped from stations.yaml than a
    // real clear-out: those wait for a run that allows it (`w1giv clublog sync --allow-deletes`).
    const many = Math.max(MASS_DELETE, Math.ceil(p.current * 0.05));
    if (p.gone.length > many && !opts.allowDeletes) {
      res.ok = false;
      res.error = `${p.gone.length} QSOs left the log since the last run; nothing was taken off Club Log. If that is right, run w1giv clublog sync --allow-deletes`;
    } else for (const g of p.gone) {
      if (g.qsoid) queueDelete(log, g.qsoid, g.call, at);
      log.db.prepare('DELETE FROM clublog_qsos WHERE qso_id = ?').run(g.qso_id);
    }
    const cap = opts.cap ?? UPLOAD_CAP;
    const send = p.send.slice(0, cap);
    res.left = p.send.length;
    const byCall = new Map<string, Item[]>();
    for (const it of send) byCall.set(it.call, [...(byCall.get(it.call) ?? []), it]);
    for (const [cs, items] of byCall) {
      for (let i = 0; i < items.length; i += BATCH) {
        const chunk = items.slice(i, i + BATCH);
        let reply: { results?: { status?: string; qsoid?: number | string | null; message?: string; warning?: string }[] };
        try {
          reply = await call('POST', '/qso/batch', { qsos: chunk.map((it) => ({ call: cs, adif: it.adif })) });
        } catch (e) {
          if (e instanceof ClublogError && e.status === 403) { badCalls.set(cs, e.message); break; }
          throw e;
        }
        const results = reply.results ?? [];
        if (results.length !== chunk.length) throw new Error(`Club Log answered ${results.length} results for ${chunk.length} QSOs`);
        const when = now().toISOString();
        log.db.exec('BEGIN');
        try {
          for (const [k, it] of chunk.entries()) {
            const r = results[k]!, st = (r.status ?? '').toLowerCase();
            const qsoid = r.qsoid === null || r.qsoid === undefined || r.qsoid === '' ? null : String(r.qsoid);
            res.left--;
            // marked only as it was read: another run may have written this row meanwhile
            const cur = log.db.prepare('SELECT hash, status, qsoid FROM clublog_qsos WHERE qso_id = ?').get(it.id) as { hash: string; status: string; qsoid: string | null } | undefined;
            if (cur && (!it.prev || cur.hash !== it.prev.hash || cur.status !== it.prev.status || cur.qsoid !== it.prev.qsoid)) continue;
            if (st === 'created' || st === 'updated' || st === 'duplicate') {
              const keep = it.prev?.call === cs ? it.prev?.qsoid ?? null : null;
              // an edit Club Log took as a new contact: its old copy comes off (unless it is the same one)
              if (it.prev?.qsoid && qsoid && it.prev.qsoid !== qsoid) queueDelete(log, it.prev.qsoid, it.prev.call, when);
              if (it.prev?.qsoid && it.prev.call !== cs && !qsoid) queueDelete(log, it.prev.qsoid, it.prev.call, when);
              upsert(log, { qso_id: it.id, call: cs, qsoid: qsoid ?? keep, hash: it.hash, status: 'uploaded', uploaded_at: st === 'duplicate' ? it.prev?.uploaded_at ?? when : when, error: null, warning: r.warning ? String(r.warning).slice(0, 300) : null, matched_at: it.prev?.matched_at ?? null, at: when });
              if (st === 'duplicate') res.duplicates++; else res.uploaded++;
            } else {
              const why = redact(r.message ? String(r.message) : `Club Log answered ${st || 'nothing'}`, token).slice(0, 300);
              upsert(log, { qso_id: it.id, call: cs, qsoid: it.prev?.qsoid ?? null, hash: it.hash, status: 'error', uploaded_at: it.prev?.uploaded_at ?? null, error: why, warning: null, matched_at: it.prev?.matched_at ?? null, at: when });
              reasons.set(why, (reasons.get(why) ?? 0) + 1);
              res.refused++;
            }
          }
          log.db.exec('COMMIT');
        } catch (e) { rollback(log.db); throw e; }
      }
    }
    res.deleted = await sendDeletes(log, call);
    for (const cs of new Set(cfg.stations.map((s) => s.callsign.toUpperCase()))) {
      if (badCalls.has(cs)) continue;
      try {
        const m = await pullMatches(cfg, log, cs, call, now);
        res.matched += m.matched; res.unmatched += m.unmatched;
      } catch (e) {
        if (e instanceof ClublogError && e.status === 403) { badCalls.set(cs, e.message); continue; }
        throw e;
      }
    }
    if (requests > 0) log.setState('clublog.refused_token', '');
    if (badCalls.size) { res.ok = false; res.error = [res.error, ...[...badCalls].map(([c, m]) => `${c}: ${m}`)].filter(Boolean).join('; '); }
  } catch (e) {
    res.ok = false;
    res.error = redact((e as Error).message, token);
    if (e instanceof ClublogError && e.status === 401) log.setState('clublog.refused_token', tokenId(token));
    if (e instanceof ClublogError && e.status === 429) log.setState('clublog.hold_until', new Date(now().getTime() + (e.retryAfterS ?? 300) * 1000).toISOString());
  }
  res.finished = now().toISOString();
  if (reasons.size) log.event('clublog', false, `Club Log: ${res.refused} QSOs refused`, { reasons: Object.fromEntries(reasons) });
  const parts = [`${res.uploaded} uploaded`, `${res.duplicates} already there`, `${res.refused} refused`, `${res.left} left`, `${res.deleted} deleted`, `${res.matched} new matches`];
  log.event('clublog', res.ok && res.refused === 0, `Club Log: ${parts.join(', ')}${res.error ? `; stopped: ${res.error}` : ''}`, res);
  log.setState('clublog.last', JSON.stringify(res));
  return res;
}

function upsert(log: Log, r: Prev & { error: string | null; warning: string | null; at: string }): void {
  log.db.prepare(`INSERT INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, error, warning, matched_at, at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(qso_id) DO UPDATE SET call = excluded.call, qsoid = excluded.qsoid, hash = excluded.hash,
    status = excluded.status, uploaded_at = excluded.uploaded_at, error = excluded.error, warning = excluded.warning, matched_at = excluded.matched_at, at = excluded.at`)
    .run(r.qso_id, r.call, r.qsoid, r.hash, r.status, r.uploaded_at, r.error, r.warning, r.matched_at, r.at);
}

function queueDelete(log: Log, qsoid: string, call: string, at: string): void {
  log.db.prepare('INSERT OR IGNORE INTO clublog_deletes (qsoid, call, at) VALUES (?, ?, ?)').run(qsoid, call, at);
}

/** Send the queued deletes, except a qsoid a QSO here still holds (Club Log answered a re-upload with it again). */
async function sendDeletes(log: Log, call: <T>(m: 'POST', p: string, b: unknown) => Promise<T>): Promise<number> {
  log.db.exec('DELETE FROM clublog_deletes WHERE qsoid IN (SELECT qsoid FROM clublog_qsos WHERE qsoid IS NOT NULL)');
  const ids = (log.db.prepare('SELECT qsoid FROM clublog_deletes ORDER BY id').all() as { qsoid: string }[]).map((r) => r.qsoid);
  let n = 0;
  for (let i = 0; i < ids.length; i += BATCH) {
    const chunk = ids.slice(i, i + BATCH);
    // deleted or not found: either way it is not on Club Log any more
    await call('POST', '/qso/deletions', { qsoids: chunk.map((q) => (/^\d+$/.test(q) ? Number(q) : q)) });
    const del = log.db.prepare('DELETE FROM clublog_deletes WHERE qsoid = ?');
    for (const q of chunk) del.run(q);
    n += chunk.length;
  }
  return n;
}

const pick = (o: Record<string, unknown>, ...keys: string[]): string => {
  for (const k of keys) { const v = o[k]; if (v !== undefined && v !== null && String(v).trim() !== '') return String(v).trim(); }
  return '';
};

/** A Club Log band ("20", "20m", 70 for 70 cm) as the log writes it ("20M", "70CM"). */
export function logBand(b: string): string {
  const v = b.trim().toUpperCase().replace(/\s+/g, '');
  if (/^\d+(\.\d+)?$/.test(v)) return ['70', '23', '13'].includes(v) ? `${v}CM` : `${v}M`;
  return v;
}

/** The QSO a Club Log match is about: same callsign's stations, call, band, mode group, within 15 minutes. */
export function matchRow(cfg: Config, log: Log, ownCall: string, m: Record<string, unknown>): QsoRow | undefined {
  const call = pick(m, 'dxcall', 'call', 'callsign', 'worked').toUpperCase();
  const when = pick(m, 'qsodate', 'datetime', 'qso_datetime', 'time', 'date');
  const t = Date.parse(when);
  if (!call || !Number.isFinite(t)) return undefined;
  const iso = new Date(t).toISOString();
  const c = core({ CALL: call, QSO_DATE: iso.slice(0, 10).replace(/-/g, ''), TIME_ON: iso.slice(11, 19).replace(/:/g, ''), BAND: logBand(pick(m, 'band')), MODE: pick(m, 'mode').toUpperCase(), SUBMODE: pick(m, 'submode').toUpperCase() });
  if (!c) return undefined;
  const stations = cfg.stations.filter((s) => s.callsign.toUpperCase() === ownCall).map((s) => s.id);
  if (!stations.length) return undefined;
  const at = (ms: number) => new Date(ms).toISOString().replace('.000Z', 'Z');
  const found = log.db.prepare(`SELECT * FROM qsos WHERE station IN (${stations.map(() => '?').join(',')}) AND call = ? AND band = ? AND ts BETWEEN ? AND ?`)
    .all(...stations, c.call, c.band, at(t - MATCH_MS), at(t + MATCH_MS)) as unknown as QsoRow[];
  // a mode Club Log names that the log does not know still matches on time; a known one must be the same group
  const hits = found.filter((r) => !isBusted(r) && (!c.mode || r.mode_group === c.modeGroup));
  hits.sort((a, b) => Math.abs(Date.parse(a.ts) - t) - Math.abs(Date.parse(b.ts) - t));
  return hits[0];
}

async function pullMatches(cfg: Config, log: Log, cs: string, call: <T>(m: 'GET', p: string) => Promise<T>, now: () => Date): Promise<{ matched: number; unmatched: number }> {
  const key = `clublog.${cs}.matches_since`;
  const last = log.getState(key);
  const started = now().toISOString();
  const q = new URLSearchParams({ limit: '5000' });
  // a day of overlap, as Club Log advises, so a match made during the last look is not missed
  if (last) q.set('since', new Date(Date.parse(last) - 86_400_000).toISOString().replace('.000Z', 'Z'));
  let matched = 0, unmatched = 0, cursor: string | null = null;
  const mark = log.db.prepare('UPDATE clublog_qsos SET matched_at = ? WHERE qso_id = ? AND matched_at IS NULL');
  do {
    if (cursor) q.set('cursor', cursor);
    const page = await call<{ matches?: Record<string, unknown>[]; next_cursor?: string | null }>('GET', `/logs/${encodeURIComponent(cs)}/matches?${q}`);
    for (const m of page.matches ?? []) {
      const r = matchRow(cfg, log, cs, m);
      if (!r) { unmatched++; continue; }
      if (Number(mark.run(started, r.id).changes) > 0) matched++;
    }
    cursor = page.next_cursor || null;
  } while (cursor);
  log.setState(key, started);
  return { matched, unmatched };
}

export interface ClublogQso {
  linked: boolean;
  /** uploaded, new (not sent yet), changed (goes again), error (refused), skip (never sent). */
  status: 'uploaded' | 'new' | 'changed' | 'error' | 'skip';
  qsoid?: string; uploadedAt?: string; matchedAt?: string; error?: string; warning?: string; why?: string;
}

/** One QSO's Club Log state, for the QSO page. */
export function clublogFor(cfg: Config, log: Log, id: number): ClublogQso | undefined {
  return clublogForRows(cfg, log, [id]).get(id);
}

/** The Club Log state of a page of QSOs (the Logbook list), read in one go. */
export function clublogForRows(cfg: Config, log: Log, ids: number[]): Map<number, ClublogQso> {
  const out = new Map<number, ClublogQso>();
  if (!ids.length) return out;
  const marks = ids.map(() => '?').join(',');
  const prev = new Map((log.db.prepare(`SELECT * FROM clublog_qsos WHERE qso_id IN (${marks})`).all(...ids) as unknown as Prev[]).map((p) => [p.qso_id, p]));
  for (const r of logRows(log, ids)) {
    const p = prev.get(r.id);
    const base = { linked: !!cfg.clublogToken, qsoid: p?.qsoid ?? undefined, uploadedAt: p?.uploaded_at ?? undefined, matchedAt: p?.matched_at ?? undefined };
    const off = offReason(cfg, r);
    if (off) { out.set(r.id, { ...base, status: 'skip', why: off }); continue; }
    if (!p) { out.set(r.id, { ...base, status: 'new' }); continue; }
    const rec = record(cfg, r);
    const extra = { error: p.error ?? undefined, warning: p.warning ?? undefined };
    out.set(r.id, p.hash !== rec.hash || p.call !== rec.call ? { ...base, status: 'changed', error: extra.error } : { ...base, status: p.status as ClublogQso['status'], ...extra });
  }
  return out;
}

/** GET /api/clublog and `w1giv clublog status`: never the token itself. */
export function clublogStatus(cfg: Config, log: Log, running = false) {
  const token = cfg.clublogToken;
  const parse = <T,>(k: string): T | null => { const v = log.getState(k); try { return v ? JSON.parse(v) as T : null; } catch { return null; } };
  const out = {
    linked: !!token, tokenHint: token ? tokenHint(token) : null, running,
    calls: [...new Set(cfg.stations.map((s) => s.callsign.toUpperCase()))],
    lastRun: parse<ClublogRun>('clublog.last'),
    counts: { total: 0, uploaded: 0, waiting: 0, error: 0, matched: 0 },
    pendingDeletes: (log.db.prepare('SELECT COUNT(*) n FROM clublog_deletes').get() as { n: number }).n,
    holdUntil: null as string | null,
    tokenRefused: !!token && log.getState('clublog.refused_token') === tokenId(token),
  };
  const hold = log.getState('clublog.hold_until');
  if (hold && Date.parse(hold) > Date.now()) out.holdUntil = hold;
  if (!token) return out;
  const p = plan(cfg, log);
  const st = log.db.prepare('SELECT status, COUNT(*) n, COUNT(matched_at) m FROM clublog_qsos GROUP BY status').all() as { status: string; n: number; m: number }[];
  out.counts.waiting = p.send.length;
  out.counts.error = (st.find((s) => s.status === 'error')?.n ?? 0);
  out.counts.uploaded = (st.find((s) => s.status === 'uploaded')?.n ?? 0);
  out.counts.matched = st.reduce((a, s) => a + s.m, 0);
  out.counts.total = p.current + p.send.length + p.problems.length + p.held;
  return out;
}
