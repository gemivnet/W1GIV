// QRZ Logbook sync: one QRZ logbook per station profile, each with its own API key (QRZ_LOGBOOKS).
//
// A run, per linked station: STATUS (checks the key, notes the book's call and size), INSERT every QSO that needs
// it one at a time (OPTION=REPLACE when QRZ already has it under a log id), then FETCH the confirmations modified
// since the last good pull and mark the matching QSOs. A QRZ record the log lacks is only counted, never added.
// QRZ confirmations are shown next to LoTW; the Awards page counts them only when its Confirmed by is QRZ or Either.
//
// Polite: one request in flight, a short pause between QSOs, at most UPLOAD_CAP QSOs per run (the rest go next run),
// and a book stops at the first AUTH answer or network failure. API keys never reach an event, the state table or
// an API reply: only "linked" and the last four characters.

import { patientFetch, rollback, writable } from '../dbsafe.js';
import type { Config, Station } from '../config.js';
import { ownedFetch } from '../locks.js';
import { isBusted, uploadProblem, Log, type QsoRow } from '../db.js';
import { core, type QsoCore } from '../qso.js';
import { isAuth, isDuplicate, qrzPost, redact, type QrzReply } from './client.js';
import { qrzAdif, qrzFields, qrzHash } from './record.js';
import { gapMs, kickDelayMs } from '../gap.js';

/** QSOs uploaded per run, all books together. */
export const UPLOAD_CAP = 1000;
/** A QRZ confirmation matches a QSO on the same station, call, band and mode group, starting within this. */
export const QRZ_MATCH_MS = 15 * 60 * 1000;

export interface BookRun {
  station: string;
  /** Records taken off the book because the QSO was deleted or moved. */
  deleted?: number;
  ok: boolean;
  /** Inserted or replaced. */
  uploaded: number;
  /** QRZ already had them: counted as uploaded. */
  duplicates: number;
  errors: number;
  /** Left for the next run (cap reached, or the book stopped). */
  left: number;
  confirmed: number;
  matched: number;
  unmatched: number;
  error?: string;
}

export interface QrzRunSummary {
  ok: boolean;
  books: BookRun[];
  started: string;
  finished: string;
}

export interface BookInfo { callsign?: string; count?: number; confirmed?: number; startDate?: string; endDate?: string; checkedAt: string }

export const keyHint = (key: string) => `…${key.slice(-4)}`;
const books = (cfg: Config) => cfg.qrzLogbooks ?? {};

/** Linked stations, in stations.yaml order. */
export function linkedStations(cfg: Config): Station[] {
  const b = books(cfg);
  return cfg.stations.filter((s) => b[s.id]);
}

const sleep = (ms: number) => (ms > 0 ? new Promise((r) => setTimeout(r, ms)) : Promise.resolve());

export interface RunOpts {
  fetchImpl?: typeof fetch;
  /** Pause between QSO uploads (ms). */
  delayMs?: number;
  cap?: number;
  /** Only this station. */
  station?: string;
  /** Put QSOs that failed before back in the queue first. */
  retryErrors?: boolean;
  /** Today, for the pull watermark (tests). */
  now?: () => Date;
}

/** Run the whole QRZ sync under its own lock (shared by CLI and server). */
/**
 * A new QSO goes up within a minute instead of waiting for the night: each call (re)starts a 30 s timer, so a run of
 * QSOs (a contest, an FT8 evening) goes in one sync. Does nothing when no book is linked, while a sync runs, or
 * outside `serve` (W1GIV_QRZ_LIVE=0 turns it off).
 */
let kickTimer: NodeJS.Timeout | null = null;
export function kickQrz(cfg: Config, log: Log, delayMs = kickDelayMs()): void {
  if (!Object.keys(cfg.qrzLogbooks ?? {}).length || process.env.W1GIV_QRZ_LIVE === '0' || process.env.W1GIV_SERVING !== '1') return;
  if (kickTimer) clearTimeout(kickTimer);
  kickTimer = setTimeout(() => {
    kickTimer = null;
    writable(log).then(() => qrzSync(cfg, log, { fetchImpl: patientFetch(log) })).catch((e) => { if (!/already running|another QRZ sync/i.test(String(e))) log.event('qrz', false, `QRZ upload after a new QSO failed: ${(e as Error).message}`); });
  }, delayMs);
  kickTimer.unref();
}

export async function qrzSync(cfg: Config, log: Log, opts: RunOpts = {}): Promise<QrzRunSummary> {
  if (!log.tryLock('qrz')) throw new Error('another QRZ sync is running (lock in the state table)');
  opts = { ...opts, fetchImpl: ownedFetch(log, 'qrz', (_url, init) => /(^|&)ACTION=(INSERT|DELETE)(&|$)/.test(String(init?.body)), opts.fetchImpl) };
  try { return await qrzSyncLocked(cfg, log, opts); } finally { log.unlock('qrz'); }
}

async function qrzSyncLocked(cfg: Config, log: Log, opts: RunOpts): Promise<QrzRunSummary> {
  const now = opts.now ?? (() => new Date());
  const started = now().toISOString();
  const keys = books(cfg);
  let list = linkedStations(cfg);
  if (opts.station) list = list.filter((s) => s.id === opts.station);
  // an edit since the last run sends that QSO again
  log.qrzRefresh();
  if (opts.retryErrors) {
    for (const st of list) log.db.prepare("UPDATE qsos SET qrz_status = 'new', qrz_error = NULL WHERE station = ? AND qrz_status = 'error'").run(st.id);
  }
  let budget = opts.cap ?? UPLOAD_CAP;
  const out: BookRun[] = [];
  for (const st of list) {
    const key = keys[st.id]!;
    const run: BookRun = { station: st.id, ok: true, uploaded: 0, duplicates: 0, errors: 0, left: 0, confirmed: 0, matched: 0, unmatched: 0 };
    try {
      await checkBook(log, st, key, opts.fetchImpl);
      const tried = { n: 0 };
      try { await uploadBook(log, st, key, budget, run, tried, opts); } finally { budget -= tried.n; }
      const pulled = await pullBook(log, st, key, opts.fetchImpl, now);
      Object.assign(run, pulled);
    } catch (e) {
      run.ok = false;
      run.error = redact((e as Error).message, key);
      run.left = (log.db.prepare("SELECT COUNT(*) n FROM qsos WHERE station = ? AND qrz_status = 'new'").get(st.id) as { n: number }).n;
      if (run.errors) log.event('qrz', false, `QRZ ${st.id}: ${run.errors} QSOs refused before the book stopped`);
    }
    const summary = `${st.id}: ${run.uploaded} uploaded, ${run.duplicates} already in QRZ, ${run.errors} refused, ${run.left} left${run.deleted ? `, ${run.deleted} deleted` : ''}; ${run.confirmed} new confirmations, ${run.unmatched} QRZ records not in the log${run.error ? `; stopped: ${run.error}` : ''}`;
    log.event('qrz', run.ok && run.errors === 0, `QRZ ${summary}`, run);
    log.setState(`qrz.${st.id}.last`, JSON.stringify({ at: now().toISOString(), ...run }));
    out.push(run);
  }
  const res: QrzRunSummary = { ok: out.every((b) => b.ok), books: out, started, finished: now().toISOString() };
  log.setState('qrz.last', JSON.stringify(res));
  return res;
}

/** STATUS: a bad key stops the book here; a good one notes the book's call and size. */
async function checkBook(log: Log, st: Station, key: string, fetchImpl?: typeof fetch): Promise<void> {
  const r = await qrzPost(key, { ACTION: 'STATUS' }, fetchImpl);
  if (isAuth(r)) throw new Error(`QRZ refused the API key for ${st.id}${r.reason ? ` (${redact(r.reason, key)})` : ''}`);
  if (r.result !== 'OK') throw new Error(`QRZ STATUS failed: ${redact(r.reason ?? r.result ?? 'no answer', key)}`);
  const num = (v?: string) => (v && /^\d+$/.test(v.trim()) ? Number(v) : undefined);
  const info: BookInfo = {
    callsign: r.raw.CALLSIGN?.trim().toUpperCase() || r.raw.OWNER?.trim().toUpperCase() || undefined,
    count: num(r.raw.COUNT), confirmed: num(r.raw.CONFIRMED),
    startDate: r.raw.START_DATE?.trim() || undefined, endDate: r.raw.END_DATE?.trim() || undefined,
    checkedAt: new Date().toISOString(),
  };
  log.setState(`qrz.${st.id}.book`, JSON.stringify(info));
}

/** Upload a book's queue, counting into `run` as it goes (an AUTH or network stop keeps what was done). */
async function uploadBook(log: Log, st: Station, key: string, budget: number, run: BookRun, count: { n: number }, opts: RunOpts): Promise<void> {
  const total = (log.db.prepare("SELECT COUNT(*) n FROM qsos WHERE station = ? AND qrz_status = 'new'").get(st.id) as { n: number }).n;
  const rows = budget > 0 ? log.db.prepare("SELECT * FROM qsos WHERE station = ? AND qrz_status = 'new' ORDER BY ts LIMIT ?").all(st.id, budget) as unknown as QsoRow[] : [];
  run.left = total;
  const reasons = new Map<string, number>();
  // QRZ refuses a record whose STATION_CALLSIGN is not the book's call ("wrong station_callsign"): a W1GIV/M profile
  // with a book made for W1GIV sends W1GIV. The book's call comes from STATUS; until then, the profile's.
  const call = log.qrzCall(st);
  await deleteGone(log, st, key, run, opts);
  for (const [i, row] of rows.entries()) {
    if (i > 0) await sleep(opts.delayMs ?? gapMs(300));
    const adif = qrzAdif(qrzFields(row, call));
    const hash = qrzHash(adif);
    const bad = uploadProblem(Log.fullFields(row));
    if (bad) { log.setQrz(row.id, { status: 'error', error: `Not sent: ${bad}`, hash }); reasons.set(bad, (reasons.get(bad) ?? 0) + 1); run.errors++; run.left--; continue; }
    const form: Record<string, string> = { ACTION: 'INSERT', ADIF: adif };
    // QRZ has a version of it already (with no log id, because QRZ only ever said "duplicate"): replace that one
    if (row.qrz_logid || row.qrz_uploaded_at) form.OPTION = 'REPLACE';
    let r: QrzReply;
    try { r = await qrzPost(key, form, opts.fetchImpl); } catch (e) {
      throw new Error(`${(e as Error).message} after ${count.n} QSOs`, { cause: e });
    }
    if (isAuth(r)) throw new Error(`QRZ refused the API key for ${st.id} after ${count.n} QSOs`);
    count.n++;
    run.left--;
    const now = new Date().toISOString();
    // a QSO confirmed before keeps its confirmation through a replace
    const done = row.qrz_confirmed_at ? 'confirmed' : 'uploaded';
    const cur = log.qso(row.id);
    if (!cur || cur.station !== st.id || isBusted(cur)) {
      // deleted, moved or marked busted while it was on its way: what QRZ just took comes off again
      const took = r.result === 'OK' || r.result === 'REPLACE' ? r.logid : undefined;
      if (took && !log.db.prepare('SELECT 1 FROM qrz_deletes WHERE station = ? AND logid = ?').get(st.id, took)) {
        log.db.prepare('INSERT INTO qrz_deletes (station, logid, at) VALUES (?, ?, ?)').run(st.id, took, now);
      }
      continue;
    }
    // marked only as it was read: another run, or a confirmation pull, may have written it meanwhile
    if (cur.qrz_status !== row.qrz_status || cur.qrz_logid !== row.qrz_logid) continue;
    if (r.result === 'OK' || r.result === 'REPLACE') {
      log.setQrz(row.id, { status: done, logid: r.logid ?? row.qrz_logid, uploadedAt: now, error: null, hash });
      run.uploaded++;
    } else if (isDuplicate(r) && !form.OPTION) {
      log.setQrz(row.id, { status: done, uploadedAt: row.qrz_uploaded_at ?? now, error: null, hash });
      run.duplicates++;
    } else {
      const reason = redact(r.reason ?? `QRZ answered ${r.result || 'nothing'}`, key).slice(0, 300);
      log.setQrz(row.id, { status: 'error', error: reason, hash });
      reasons.set(reason, (reasons.get(reason) ?? 0) + 1);
      run.errors++;
    }
  }
  if (reasons.size) log.event('qrz', false, `QRZ ${st.id}: ${run.errors} QSOs refused`, { reasons: Object.fromEntries(reasons) });
}

/** Take QSOs that left this station (deleted, or moved to another book) off its QRZ book. */
async function deleteGone(log: Log, st: Station, key: string, run: BookRun, opts: RunOpts): Promise<void> {
  const gone = log.db.prepare('SELECT id, logid FROM qrz_deletes WHERE station = ? ORDER BY id').all(st.id) as { id: number; logid: string }[];
  const refused = new Map<string, number>();
  for (const g of gone) {
    const r = await qrzPost(key, { ACTION: 'DELETE', LOGIDS: g.logid }, opts.fetchImpl);
    if (isAuth(r)) throw new Error(`QRZ refused the API key for ${st.id}`);
    // OK, or QRZ no longer has it: either way it is off the book
    if (r.result === 'OK' || /not found|no such|invalid logid/i.test(r.reason ?? '')) {
      log.db.prepare('DELETE FROM qrz_deletes WHERE id = ?').run(g.id);
      run.deleted = (run.deleted ?? 0) + 1;
    } else {
      const why = redact(r.reason ?? `QRZ answered ${r.result || 'nothing'}`, key).slice(0, 200);
      refused.set(why, (refused.get(why) ?? 0) + 1);
    }
    await sleep(opts.delayMs ?? gapMs(300));
  }
  // kept for the next run, and said: a record QRZ will not delete stays on the book until someone looks
  if (refused.size) log.event('qrz', false, `QRZ ${st.id}: ${[...refused.values()].reduce((a, b) => a + b, 0)} deletes refused, tried again next run`, { reasons: Object.fromEntries(refused) });
}

/** QRZ's QSL date (YYYYMMDD) as YYYY-MM-DD; today when it gives none. */
function qslDate(d: string | undefined, now: Date): string {
  const v = (d ?? '').trim();
  return /^\d{8}$/.test(v) ? `${v.slice(0, 4)}-${v.slice(4, 6)}-${v.slice(6, 8)}` : now.toISOString().slice(0, 10);
}

/**
 * A confirmed record carries the other station's state and county, which the log often lacks (FT8 sends neither, and
 * LoTW has them only once confirmed there). Taken only where the log has no state; LoTW's word still wins later.
 */
function takeState(log: Log, id: number, rec: Record<string, string>, now: Date): void {
  const state = rec.STATE?.trim().toUpperCase(), county = rec.CNTY?.trim();
  if (!state) return;
  const set = county ? "'$.STATE', ?, '$.CNTY', ?" : "'$.STATE', ?";
  log.db.prepare(`UPDATE qsos SET fields = json_set(fields, ${set}), updated_at = ? WHERE id = ? AND json_valid(fields) AND coalesce(json_extract(fields, '$.STATE'), '') = '' AND coalesce(json_extract(iif(json_valid(defaults), defaults, NULL), '$.STATE'), '') = ''`)
    .run(...(county ? [state, county] : [state]), now.toISOString(), id);
}

async function pullBook(log: Log, st: Station, key: string, fetchImpl: typeof fetch | undefined, now: () => Date) {
  // 'since3': every log reads all its confirmations once more, for the states (takeState)
  const stateKey = `qrz.${st.id}.since3`;
  const since = log.getState(stateKey);
  const runDay = now().toISOString().slice(0, 10);
  // QRZ answers "no records" to STATUS:CONFIRMED;TYPE:ADIF (2027-01-01); ADIF is what it sends anyway
  const option = since ? `MODSINCE:${since};STATUS:CONFIRMED;TYPE:ADIF` : 'STATUS:CONFIRMED';
  const r = await qrzPost(key, { ACTION: 'FETCH', OPTION: option }, fetchImpl);
  if (isAuth(r)) throw new Error(`QRZ refused the API key for ${st.id} on the confirmation pull`);
  const empty = r.records.length === 0 && (r.count === 0 || /no (records|results|qsos)|nothing/i.test(r.reason ?? ''));
  if (r.result !== 'OK' && !empty) throw new Error(`QRZ FETCH failed: ${redact(r.reason ?? r.result ?? 'no answer', key)}`);
  let confirmed = 0, matched = 0, unmatched = 0;
  log.db.exec('BEGIN');
  try {
    for (const rec of r.records) {
      if ((rec.APP_QRZLOG_STATUS ?? 'C').trim().toUpperCase() !== 'C') continue;
      const row = matchQrz(log, st.id, rec);
      if (!row) { unmatched++; continue; }
      matched++;
      takeState(log, row.id, rec, now());
      const date = qslDate(rec.APP_QRZLOG_QSLDATE, now());
      // the log id this log uploaded under stays (it is what a REPLACE targets); else learn QRZ's
      const logid = row.qrz_logid || rec.APP_QRZLOG_LOGID?.trim() || null;
      // a busted call keeps 'skip'; a QSO waiting to be sent again (an edit) keeps its place in the queue
      const status = row.qrz_status === 'skip' || row.qrz_status === 'new' ? row.qrz_status : 'confirmed';
      if (row.qrz_status !== 'confirmed' && !row.qrz_confirmed_at) confirmed++;
      log.setQrz(row.id, { status, logid, confirmedAt: date, error: status === 'confirmed' ? null : row.qrz_error });
    }
    log.db.exec('COMMIT');
  } catch (e) {
    rollback(log.db);
    throw e;
  }
  // QRZ says how many it has; fewer records than that means a cut-off reply: pull the same window again next time
  const short = r.count !== undefined && r.count > r.records.length;
  if (short) log.event('qrz', false, `QRZ ${st.id}: the confirmation pull returned ${r.records.length} of ${r.count} records; the next run asks again`);
  else log.setState(stateKey, runDay);
  return { confirmed, matched, unmatched };
}

/** The QSO a QRZ record is: by QRZ log id, else call, band, mode group and start within 15 minutes, on this station. */
export function matchQrz(log: Log, station: string, rec: Record<string, string>): QsoRow | undefined {
  const id = rec.APP_QRZLOG_LOGID?.trim();
  if (id) {
    const byId = log.db.prepare('SELECT * FROM qsos WHERE station = ? AND qrz_logid = ?').get(station, id) as unknown as QsoRow | undefined;
    if (byId) return byId;
  }
  const c: QsoCore | null = core(rec);
  if (!c) return undefined;
  const t = Date.parse(c.ts);
  const iso = (ms: number) => new Date(ms).toISOString().replace('.000Z', 'Z');
  const rows = log.db.prepare('SELECT * FROM qsos WHERE station = ? AND call = ? AND band = ? AND ts BETWEEN ? AND ?')
    .all(station, c.call, c.band, iso(t - QRZ_MATCH_MS), iso(t + QRZ_MATCH_MS)) as unknown as QsoRow[];
  const hits = rows.filter((r) => r.mode_group === c.modeGroup && !isBusted(r));
  hits.sort((a, b) => Math.abs(Date.parse(a.ts) - t) - Math.abs(Date.parse(b.ts) - t));
  return hits[0];
}

/** GET /api/qrz and `w1giv qrz status`: per station, never the key itself. */
export function qrzStatus(cfg: Config, log: Log, running = false) {
  const keys = books(cfg);
  const sums = new Map(log.qrzSummary().map((s) => [s.station, s]));
  const parse = <T,>(k: string): T | null => { const v = log.getState(k); try { return v ? JSON.parse(v) as T : null; } catch { return null; } };
  return {
    running,
    lastRun: parse<QrzRunSummary>('qrz.last'),
    stations: cfg.stations.map((s) => {
      const sum = sums.get(s.id);
      const last = parse<BookRun & { at: string }>(`qrz.${s.id}.last`);
      return {
        station: s.id, name: s.name, callsign: s.callsign, archive: s.archive,
        linked: !!keys[s.id], keyHint: keys[s.id] ? keyHint(keys[s.id]!) : null,
        counts: { total: sum?.total ?? 0, new: sum?.new ?? 0, uploaded: sum?.uploaded ?? 0, confirmed: sum?.confirmed ?? 0, error: sum?.error ?? 0, skip: sum?.skip ?? 0 },
        /** QRZ records still to delete (a QSO deleted, moved or busted); a book that is no longer linked never sends them. */
        pendingDeletes: (log.db.prepare('SELECT COUNT(*) n FROM qrz_deletes WHERE station = ?').get(s.id) as { n: number }).n,
        book: parse<BookInfo>(`qrz.${s.id}.book`),
        since: log.getState(`qrz.${s.id}.since3`) ?? null,
        lastRun: last,
        lastError: last?.error ?? null,
      };
    }),
  };
}
