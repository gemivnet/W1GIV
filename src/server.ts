// HTTP API for front ends (and anything else on the LAN) plus the nightly scheduler.
//
//   GET  /healthz                    liveness
//   GET  /api/version                this W1GIV's version, commit, database schema and where its source is
//   GET  /licenses                   third-party notices (THIRD_PARTY_NOTICES.txt, written by the image build); /licenses/w1giv: the AGPL
//   GET  /api/status                 per-station counts, certificate state, last sync, recent events
//   GET  /api/stations               station profiles
//   GET  /api/qsos                   QSOs as JSON. ?station= &since= &until= &call= &lotw= &limit= &offset=
//   GET  /api/qsos.adi               same filters, as ADIF
//   GET  /api/qsos/:id               one QSO with every field
//   PUT  /api/qsos/:id               change a QSO (call, band, mode, time, reports, name, notes); a sent one is corrected
//   DELETE /api/qsos/:id             delete a QSO LoTW has not seen; a sent one is marked busted. ?call= &updated= (as the
//                                   page showed it) refuse with 409 when it is not that any more
//   POST /api/qsos/:id/unbust        a QSO marked busted by mistake counts again
//   POST /api/qsos                   log QSOs: a JSON object or array of ADIF fields, or an ADIF body
//   POST /api/import?name=           import an ADIF file (raw bytes): history too, archive stations included
//   POST /api/sync                   run the LoTW sync now (?upload=false to only pull)
//   GET  /api/qrz                    QRZ Logbook per station: linked (key hint only), counts, last run, last error
//   POST /api/qrz/sync               run the QRZ Logbook sync now (?station= ?retry=errors); 202 while it runs on
//   GET  /api/clublog                Club Log: linked (token hint only), counts, last run, held deletes, a wait asked for
//   POST /api/clublog/sync           run the Club Log sync now (?retry=errors); 202 while it runs on
//   GET  /api/hamqth                 HamQTH: linked (callsign or key hint only), counts, last run, a wait asked for
//   POST /api/hamqth/sync            run the HamQTH sync now (?retry=errors); 202 while it runs on
//   GET  /api/wrl                    World Radio League: linked, counts, last run, a wait asked for
//   POST /api/wrl/sync               run the World Radio League sync now (?retry=errors); 202 while it runs on
//
// No login: it binds to the LAN/docker bridge only.

import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { awards, contests, viaOf } from './extras.js';
import { isBusy, patientFetch, writable, writeProblem, inTx } from './dbsafe.js';
import { sendBody, serveStatic } from './http.js';
import { stationsJson } from './features/profiles.js';
import { agentsJson, helperRefused } from './features/station.js';
import { FEATURES } from './features/index.js';
import { Reply, type Ctx } from './features/types.js';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import type { Config } from './config.js';
import { Conflict, isBusted, isSent, Log, LosesConfirmation, uploadProblem, type QsoEdit, type QsoFilter, type QsoRow } from './db.js';
import { writeAdif, type AdifRecord } from './adif.js';
import { importAdif } from './importer.js';
import { parseAdif } from './adif.js';
import { assignStation, newQsoProblems } from './stations.js';
export { newQsoProblems };
import { lastSlot, msUntil, onlyCapped, sync, syncRest, transientFailure, waitingRetry } from './sync.js';
import { listCertificates, type CertInfo } from './lotw/tqsl.js';
import { processInbox } from './inbox.js';
import { qrzStatus, qrzSync, type QrzRunSummary } from './qrzlog/sync.js';
import { kickUploads, kickUploadsHere } from './kick.js';
import { lockLive, rowOf, isStopping } from './locks.js';
import { ownedUnits, ownsProblem } from './owns.js';
import { kickClublog } from './clublog/sync.js';
import { timingSafeEqual } from 'node:crypto';
import { clublogFor, clublogForRows, clublogStatus, clublogSync, type ClublogRun } from './clublog/sync.js';
import { hamqthForRows, hamqthStatus, hamqthSync, type HamqthRun } from './hamqth/sync.js';
import { wrlForRows, wrlStatus, wrlSync, type WrlRun } from './wrl/sync.js';
import { COMMIT, LICENSE_FILE, NOTICES_FILE, SOURCE_URL, VERSION } from './version.js';
import { existsSync, readFileSync } from 'node:fs';
import { SCHEMA_VERSION } from './schema.js';
import { serviceWaitMs } from './gap.js';
import { secretFetch } from './net.js';

/** `linked`: station ids with a QRZ logbook (QRZ_LOGBOOKS); omitted, QRZ state is shown without it. */
export function qsoJson(r: QsoRow, linked?: Record<string, string>) {
  const fields = Log.fullFields(r);
  return {
    id: r.id, station: r.station, call: r.call, band: r.band, mode: r.mode, submode: r.submode || undefined,
    time: r.ts, freq: r.freq ?? undefined, source: r.source, updated: r.updated_at,
    lotw: { status: r.lotw_status, uploadedAt: r.lotw_uploaded_at ?? undefined, confirmed: r.lotw_qsl === 1, confirmedOn: r.lotw_qsl_date ?? undefined,
      sent: isSent(r), /** why it stays off LoTW */ problem: (r.lotw_status === 'not_for_upload' && !isBusted(r) && uploadProblem(fields)) || undefined },
    qrz: {
      status: r.qrz_status ?? 'new', linked: linked ? !!linked[r.station] : undefined, logid: r.qrz_logid ?? undefined,
      uploadedAt: r.qrz_uploaded_at ?? undefined, confirmedOn: r.qrz_confirmed_at ?? undefined, error: r.qrz_error ?? undefined,
    },
    fields,
  };
}

/** ADIF QSL_SENT_VIA / QSL_RCVD_VIA for a card route. */
const VIA: Record<string, string> = { direct: 'D', bureau: 'B', manager: 'M' };
const ymd = (iso: string | null | undefined) => (iso ? iso.slice(0, 10).replace(/-/g, '') : '');

/**
 * The ADIF of rows for an export. LoTW state goes in LOTW_QSL_SENT / LOTW_QSL_RCVD (and dates); QSL_SENT /
 * QSL_RCVD say what happened to paper cards (the QSL Cards page), and a QSL_RCVD that came from LoTW's own report
 * (which uses that field for LoTW) is left out. Internal fields (APP_W1GIV_*) only with `internal`.
 */
export function exportRecords(log: Log, rows: QsoRow[], opts: { internal?: boolean } = {}): AdifRecord[] {
  const has = (t: string) => !!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?").get(t);
  const cards = new Map<number, { route: string; queued_at: string | null; sent_at: string | null; rcvd_at: string | null; rcvd_route: string | null }>();
  if (has('qsl_cards')) for (const c of log.db.prepare('SELECT qso_id, route, queued_at, sent_at, rcvd_at, rcvd_route FROM qsl_cards').all() as { qso_id: number; route: string; queued_at: string | null; sent_at: string | null; rcvd_at: string | null; rcvd_route: string | null }[]) cards.set(c.qso_id, c);
  const fromLotw = new Set((log.db.prepare('SELECT DISTINCT qso_id FROM lotw_records').all() as { qso_id: number }[]).map((r) => r.qso_id));
  return rows.map((r) => {
    const f = Log.fullFields(r);
    if (!opts.internal) for (const k of Object.keys(f)) if (k.startsWith('APP_W1GIV_')) delete f[k];
    if (fromLotw.has(r.id)) { delete f.QSL_RCVD; delete f.QSLRDATE; }
    const c = cards.get(r.id);
    if (c) {
      if (c.sent_at) { f.QSL_SENT = 'Y'; f.QSLSDATE = ymd(c.sent_at); f.QSL_SENT_VIA = VIA[c.route] ?? ''; }
      else if (c.queued_at) { f.QSL_SENT = 'Q'; delete f.QSLSDATE; }
      if (c.rcvd_at) { f.QSL_RCVD = 'Y'; f.QSLRDATE = ymd(c.rcvd_at); f.QSL_RCVD_VIA = VIA[c.rcvd_route ?? c.route] ?? ''; }
    }
    const sent = r.lotw_status === 'uploaded' || r.lotw_status === 'in_lotw' || !!r.lotw_uploaded_at;
    if (sent) {
      f.LOTW_QSL_SENT = 'Y';
      if (r.lotw_uploaded_at) f.LOTW_QSLSDATE = ymd(r.lotw_uploaded_at);
      f.LOTW_QSL_RCVD = r.lotw_qsl === 1 ? 'Y' : 'N';
      if (r.lotw_qsl === 1 && r.lotw_qsl_date) f.LOTW_QSLRDATE = r.lotw_qsl_date.replace(/-/g, '').slice(0, 8);
    } else if (r.lotw_status === 'new') f.LOTW_QSL_SENT = 'R';
    else f.LOTW_QSL_SENT = 'N';
    return f;
  });
}

/** The last LoTW upload event, and when the server tries again after a network failure. */
function uploadState(log: Log) {
  const e = log.db.prepare("SELECT at, ok, summary FROM events WHERE kind = 'upload' ORDER BY id DESC LIMIT 1").get() as { at: string; ok: number; summary: string } | undefined;
  const retry = log.getState('sync.retry');
  return { lastUpload: e ? { at: e.at, ok: e.ok === 1, summary: e.summary } : null, retry: retry ? JSON.parse(retry) as { at: string; attempt: number } : null };
}

export async function statusReport(cfg: Config, log: Log) {
  let certificates: CertInfo[] | { error: string };
  try { certificates = await listCertificates(cfg); } catch (e) { certificates = { error: (e as Error).message }; }
  return {
    stations: log.summary().map((s) => ({ ...s, name: log.station(s.station)?.name ?? s.station })),
    certificates,
    watermarks: { qsos: log.getState('lotw.qsos.since') ?? null, qsls: log.getState('lotw.qsls.since') ?? null },
    lastSync: log.getState('sync.last') ? JSON.parse(log.getState('sync.last')!) : null,
    ...uploadState(log),
    events: log.events(20),
  };
}

let running: Promise<unknown> | null = null;

/** A run holds this lock just now, here or in another process. */
function lockedNow(log: Log, name: string): boolean {
  const v = log.getState(`lock.${name}`), row = v ? rowOf(v) : null;
  return !!row && lockLive(row);
}

/** Run one sync at a time; record the result and ping the heartbeat monitor. */
/** `qrz`: the nightly run. `auto`: any other run nobody asked for by hand. */
export async function runSync(cfg: Config, log: Log, opts: { upload?: boolean; qrz?: boolean; auto?: boolean } = {}) {
  if (running) throw new Error('a sync is already running');
  await writable(log);
  return withLock(log, 'sync', () => runSyncLocked(cfg, log, opts));
}

/** Hold the database-wide lock around fn, so a CLI run and the server never sync or upload at once. */
export async function withLock<T>(log: Log, name: string, fn: () => Promise<T>): Promise<T> {
  if (!log.tryLock(name)) throw new Error(`another ${name} is running (lock in the state table)`);
  try { return await fn(); } finally { log.unlock(name); }
}

/** Results and errors of runs that found their lock taken over: what they say is the other run's business now. */
const lostRuns = new WeakSet<object>();
/** Whether this run is no longer the holder of the sync lock; if so its outcome is remembered as such. */
async function lost(log: Log, outcome: unknown): Promise<boolean> {
  await writable(log);
  if (log.stillMine('sync')) return false;
  if (outcome && typeof outcome === 'object') lostRuns.add(outcome);
  return true;
}

async function runSyncLocked(cfg: Config, log: Log, opts: { upload?: boolean; qrz?: boolean; auto?: boolean }) {
  const started = new Date().toISOString();
  const p = sync(cfg, log, { ...opts, fetchImpl: patientFetch(log) });
  running = p;
  try {
    const res = await p;
    // stopped part way through the nightly run: not written down, so the start after this one runs what is left
    if (opts.qrz && isStopping()) return res;
    // another run took over: it writes down and reports what happened, not this one
    if (await lost(log, res)) return res;
    log.setState('sync.last', JSON.stringify({ started, finished: new Date().toISOString(), ok: res.ok, result: res }));
    await heartbeat(cfg, res.ok, res.ok ? 'ok' : 'upload problem');
    return res;
  } catch (e) {
    if (opts.qrz && isStopping()) throw e;
    if (await lost(log, e)) throw e;
    log.setState('sync.last', JSON.stringify({ started, finished: new Date().toISOString(), ok: false, error: (e as Error).message }));
    await heartbeat(cfg, false, (e as Error).message);
    throw e;
  } finally {
    running = null;
  }
}

async function heartbeat(cfg: Config, ok: boolean, msg: string): Promise<void> {
  if (!cfg.kumaPushUrl) return;
  const u = new URL(cfg.kumaPushUrl);
  u.searchParams.set('status', ok ? 'up' : 'down');
  u.searchParams.set('msg', msg.slice(0, 200));
  try { await secretFetch(u, { signal: AbortSignal.timeout(15_000) }); } catch { /* monitor will notice the silence */ }
}

let qrzRunning: Promise<QrzRunSummary> | null = null;

/** Whether a QRZ run holds its lock (this process or the CLI, or the nightly chain). */
function qrzBusy(log: Log): boolean {
  if (qrzRunning) return true;
  return lockedNow(log, 'qrz');
}

/**
 * POST /api/qrz/sync: start a run; answer with its result when it finishes within `waitMs`, else 202 and the page
 * polls GET /api/qrz (a first run of a large log takes minutes).
 */
async function startQrz(cfg: Config, log: Log, opts: { station?: string; retryErrors?: boolean }, waitMs = serviceWaitMs()): Promise<{ status: number; body: unknown }> {
  if (qrzBusy(log)) return { status: 409, body: { error: 'a QRZ sync is already running' } };
  const linked = cfg.qrzLogbooks ?? {};
  if (!Object.keys(linked).length) return { status: 400, body: { error: 'no QRZ logbook is linked: set QRZ_LOGBOOKS (stationId=APIKEY, comma separated)' } };
  if (opts.station && !linked[opts.station]) return { status: 400, body: { error: `station ${opts.station} has no QRZ logbook linked` } };
  const p = qrzSync(cfg, log, { ...opts, fetchImpl: patientFetch(log) });
  qrzRunning = p;
  p.catch((e: Error) => log.event('qrz', false, `QRZ sync: ${e.message}`)).finally(() => { qrzRunning = null; });
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<'late'>((r) => { timer = setTimeout(() => r('late'), waitMs); });
  try {
    const r = await Promise.race([p, late]);
    return r === 'late' ? { status: 202, body: { running: true } } : { status: 200, body: r };
  } finally { clearTimeout(timer); }
}

let clublogRunning: Promise<ClublogRun> | null = null;

function clublogBusy(log: Log): boolean {
  if (clublogRunning) return true;
  return lockedNow(log, 'clublog');
}

/** POST /api/clublog/sync: as startQrz. A first run of a large log takes about a minute (batches of 100). */
async function startClublog(cfg: Config, log: Log, opts: { retryErrors?: boolean }, waitMs = serviceWaitMs()): Promise<{ status: number; body: unknown }> {
  if (!cfg.clublogToken) return { status: 400, body: { error: 'Club Log is not linked: set CLUBLOG_TOKEN' } };
  if (clublogBusy(log)) return { status: 409, body: { error: 'a Club Log sync is already running' } };
  await writable(log);
  const p = clublogSync(cfg, log, { ...opts, manual: true, fetchImpl: patientFetch(log) });
  clublogRunning = p;
  p.catch((e: Error) => log.event('clublog', false, `Club Log sync: ${e.message}`)).finally(() => { clublogRunning = null; });
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<'late'>((r) => { timer = setTimeout(() => r('late'), waitMs); });
  try {
    const r = await Promise.race([p, late]);
    return r === 'late' ? { status: 202, body: { running: true } } : { status: 200, body: r };
  } catch (e) {
    return { status: 409, body: { error: (e as Error).message } };
  } finally { clearTimeout(timer); }
}

let hamqthRunning: Promise<HamqthRun> | null = null;

function hamqthBusy(log: Log): boolean {
  if (hamqthRunning) return true;
  return lockedNow(log, 'hamqth');
}

/** POST /api/hamqth/sync: as startQrz. A large first run goes as one file; up to 200 changes go one a second. */
async function startHamqth(cfg: Config, log: Log, opts: { retryErrors?: boolean }, waitMs = serviceWaitMs()): Promise<{ status: number; body: unknown }> {
  if (!cfg.hamqth) return { status: 400, body: { error: 'HamQTH is not linked: set HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD' } };
  if (hamqthBusy(log)) return { status: 409, body: { error: 'a HamQTH sync is already running' } };
  await writable(log);
  const p = hamqthSync(cfg, log, { ...opts, manual: true, fetchImpl: patientFetch(log) });
  hamqthRunning = p;
  p.catch((e: Error) => log.event('hamqth', false, `HamQTH sync: ${e.message}`)).finally(() => { hamqthRunning = null; });
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<'late'>((r) => { timer = setTimeout(() => r('late'), waitMs); });
  try {
    const r = await Promise.race([p, late]);
    return r === 'late' ? { status: 202, body: { running: true } } : { status: 200, body: r };
  } catch (e) {
    return { status: 409, body: { error: (e as Error).message } };
  } finally { clearTimeout(timer); }
}

let wrlRunning: Promise<WrlRun> | null = null;

function wrlBusy(log: Log): boolean {
  if (wrlRunning) return true;
  return lockedNow(log, 'wrl');
}

/** POST /api/wrl/sync: as startQrz. A large first run goes as one file they import in their own time. */
async function startWrl(cfg: Config, log: Log, opts: { retryErrors?: boolean }, waitMs = serviceWaitMs()): Promise<{ status: number; body: unknown }> {
  if (!cfg.wrlKey) return { status: 400, body: { error: 'World Radio League is not linked: set WRL_API_KEY' } };
  if (wrlBusy(log)) return { status: 409, body: { error: 'a World Radio League sync is already running' } };
  await writable(log);
  const p = wrlSync(cfg, log, { ...opts, manual: true, fetchImpl: patientFetch(log) });
  wrlRunning = p;
  p.catch((e: Error) => log.event('wrl', false, `World Radio League sync: ${e.message}`)).finally(() => { wrlRunning = null; });
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<'late'>((r) => { timer = setTimeout(() => r('late'), waitMs); });
  try {
    const r = await Promise.race([p, late]);
    return r === 'late' ? { status: 202, body: { running: true } } : { status: 200, body: r };
  } catch (e) {
    return { status: 409, body: { error: (e as Error).message } };
  } finally { clearTimeout(timer); }
}

export { lastSlot, msUntil };

/** Every 5 minutes: install a certificate dropped in the inbox, then upload what was waiting for it. */
/** The inbox folder and <data>/inbox (uploads from the setup page): a certificate found there is installed. */
export function watchInbox(cfg: Config, log: Log): void {
  const tick = async () => {
    try {
      const res = await processInbox(cfg, log, { p12Password: cfg.p12Password });
      for (const r of res) console.log(`inbox: ${r.file}: ${r.detail}`);
      if (res.some((r) => r.ok) && !running) await retryWaiting(cfg, log, await runSync(cfg, log, { auto: true }));
      // contacts another process left waiting (the command line, the other server) get their retry too
      if (!retryTimer && waitingRetry(log)?.due === false) await retryWaiting(cfg, log);
    } catch (e) {
      console.error('inbox check failed:', (e as Error).message);
    }
    setTimeout(tick, 5 * 60 * 1000);
  };
  setTimeout(tick, 10_000);
}

/** After a network failure (or LoTW busy) the sync runs again this long after the failed run: 1 h, then 3 h more. */
export const RETRY_DELAYS_MS = [3600_000, 3 * 3600_000];

/** The delay before retry number `attempt` (0 first), or null: the failure is not transient or the retries are used up. */
export function retryDelay(result: unknown, attempt: number): number | null {
  if (attempt >= RETRY_DELAYS_MS.length) return null;
  if (!result || typeof result !== 'object') return null;
  if (!transientFailure(result instanceof Error ? result : (result as Parameters<typeof transientFailure>[0]))) return null;
  return RETRY_DELAYS_MS[attempt]!;
}

let retryTimer: NodeJS.Timeout | null = null;
/** Which retry is the current one: one that fired just as a newer took its place stops there, so there is one chain. */
let retryGen = 0;
function dropRetry(): void {
  retryGen++;
  if (retryTimer) clearTimeout(retryTimer);
  retryTimer = null;
}

/** A sync by hand (or after a certificate) left contacts waiting: see that they go today. */
async function retryWaiting(cfg: Config, log: Log, result?: object): Promise<void> {
  // a run that lost its lock sets nothing over the winner's
  if (result && lostRuns.has(result)) return;
  // the sync itself went well: a log another program holds just now must not turn that into an error
  try {
    await writable(log);
    if (waitingRetry(log)) await retryLater(cfg, log, null, 0);
  } catch (e) { console.error('contacts that wait for LoTW: no retry set yet:', (e as Error).message); }
}

/** Run the sync again later, when it failed for a reason that fixes itself or contacts wait for LoTW to show them; the
 *  status page shows when. Never throws, and sets the timer before it writes anything: a log another program holds just
 *  now may cost the note about a retry, never the retry. */
async function retryLater(cfg: Config, log: Log, result: unknown, attempt: number): Promise<void> {
  // a run that lost its lock leaves the retry to the winner, and a stopping server to the next start
  if (isStopping() || (result && typeof result === 'object' && lostRuns.has(result))) return;
  const failed = retryDelay(result, attempt);
  let waits: ReturnType<typeof waitingRetry> = null, capped = false;
  try {
    await writable(log);
    waits = waitingRetry(log);
    capped = onlyCapped(log);
  } catch (e) { console.error('contacts that wait for LoTW could not be read:', (e as Error).message); }
  // one that could have gone already and did not is tried as often as a failure, no more
  const waiting = waits && (!waits.due || attempt < RETRY_DELAYS_MS.length) ? waits : null;
  dropRetry();
  const ms = failed === null && !waiting ? null : Math.min(failed ?? Infinity, waiting?.inMs ?? Infinity);
  // waiting for its hour does not use up the tries
  const next = failed !== null || waiting?.due ? attempt + 1 : attempt;
  const at = new Date(Date.now() + (ms ?? 0)).toISOString();
  if (ms !== null) {
    const my = retryGen;
    const again = async () => {
      if (my !== retryGen) return;
      let r: unknown;
      try { r = await runSync(cfg, log, { auto: true }); } catch (e) {
        if (lockHeld(e)) { if (my === retryGen) retryTimer = setTimeout(again, lockedRetryMs()).unref(); return; }
        r = e; console.error('sync retry failed:', (e as Error).message);
      }
      if (my !== retryGen) return;
      retryTimer = null;
      await retryLater(cfg, log, r, next);
    };
    retryTimer = setTimeout(again, ms).unref();
  }
  try {
    if (ms === null) { log.db.prepare("DELETE FROM state WHERE k = 'sync.retry'").run(); return; }
    log.setState('sync.retry', JSON.stringify({ at, attempt: next }));
    log.event('sync', failed === null, failed !== null
      ? `LoTW could not be reached; ${capped ? 'looking' : 'trying'} again at ${at.slice(11, 16)} UTC (retry ${next} of ${RETRY_DELAYS_MS.length})`
      : `${waiting!.count} QSOs wait for LoTW to show them; syncing again at ${at.slice(11, 16)} UTC`);
  } catch (e) { console.error('the retry could not be written down:', (e as Error).message); }
}

/** The run did not start because one is going on already. */
const lockHeld = (e: unknown): boolean => /is running|already running/.test((e as Error).message);

/** How long after a start the server waits before a catch-up sync: past the busy first minute, and a deploy that restarts twice runs it once. */
export const CATCH_UP_DELAY_MS = 2 * 60_000;

export type MissedSync = { inMs: number; nightly: boolean; attempt: number };

/**
 * The sync a restart made the server miss, or null. The scheduler only arms the next HH:MM, so a server that was down
 * or restarting at sync time (the 03:00 image updater restarted it at 03:30 on 2026-12-11) skipped that night, and a
 * retry waiting on a timer went with the old process while the status page still showed it. `last` is `sync.last`
 * (any sync, one started by hand too), `retry` is `sync.retry`.
 */
export function missedSync(syncAt: string, last: { started?: string } | null, retry: { at?: string; attempt?: number } | null, now = new Date()): MissedSync | null {
  const lastAt = last?.started ? Date.parse(last.started) : NaN;
  if (!(lastAt >= lastSlot(syncAt, now).getTime())) return { inMs: CATCH_UP_DELAY_MS, nightly: true, attempt: 0 };
  const at = retry?.at ? Date.parse(retry.at) : NaN;
  if (retry && Number.isFinite(at) && typeof retry.attempt === 'number') return { inMs: Math.max(CATCH_UP_DELAY_MS, at - now.getTime()), nightly: false, attempt: retry.attempt };
  return null;
}

function stateJson(log: Log, k: string): Record<string, unknown> | null {
  const v = log.getState(k);
  try { return v ? JSON.parse(v) as Record<string, unknown> : null; } catch { return null; }
}

export function schedule(cfg: Config, log: Log): void {
  const arm = () => {
    const night = async () => {
      // the QRZ logbooks, Club Log, HamQTH and World Radio League follow LoTW every night (src/sync.ts), even when LoTW failed
      let r: unknown;
      try { r = await runSync(cfg, log, { qrz: true }); } catch (e) {
        // another sync holds the lock (the command line, the other server): this run waits for it, it is not dropped
        if (lockHeld(e)) { setTimeout(night, lockedRetryMs()).unref(); return; }
        r = e; console.error('nightly sync failed:', (e as Error).message);
      }
      // whatever goes wrong here, the next night is set
      try { await retryLater(cfg, log, r, 0); } finally { arm(); }
    };
    setTimeout(night, msUntil(cfg.syncAt));
  };
  arm();
  catchUp(cfg, log);
}

/** At start: run the nightly sync this server missed, or the retry a restart dropped (see missedSync). */
function catchUp(cfg: Config, log: Log): void {
  if (!cfg.lotw?.username && !Object.keys(cfg.qrzLogbooks ?? {}).length && !cfg.clublogToken && !cfg.hamqth && !cfg.wrlKey) return;
  const retryAtStart = log.getState('sync.retry') ?? null;
  const due = missedSync(cfg.syncAt, stateJson(log, 'sync.last'), stateJson(log, 'sync.retry'));
  if (!due) return;
  const at = new Date(Date.now() + due.inMs);
  console.log(due.nightly
    ? `the ${cfg.syncAt} sync did not run since it was last due: running it at ${at.toISOString().slice(11, 16)} UTC`
    : `a LoTW retry was waiting when the server stopped: running it at ${at.toISOString().slice(11, 16)} UTC`);
  const run = async () => {
    // a sync going on here or in another process: look again when it may be over, not tomorrow
    if (running) { setTimeout(run, lockedRetryMs()).unref(); return; }
    // things may have moved on meanwhile (a start just before the nightly run, a sync by hand): only what is still due
    const still = missedSync(cfg.syncAt, stateJson(log, 'sync.last'), stateJson(log, 'sync.retry'));
    if (!still || still.nightly !== due.nightly || (!due.nightly && log.getState('sync.retry') !== retryAtStart)) return;
    let r: unknown;
    try { r = await runSync(cfg, log, due.nightly ? { qrz: true } : { auto: true }); } catch (e) {
      if (lockHeld(e)) { setTimeout(run, lockedRetryMs()).unref(); return; }
      r = e; console.error('catch-up sync failed:', (e as Error).message);
    }
    await retryLater(cfg, log, r, due.attempt);
  };
  setTimeout(run, Number(process.env.W1GIV_CATCH_UP_MS) || due.inMs).unref();
}

const lockedRetryMs = () => Number(process.env.W1GIV_CATCH_UP_MS) || CATCH_UP_DELAY_MS;

/**
 * On every response: no framing (clickjacking), no MIME sniffing, no referrer to other sites, and a CSP that allows
 * only this server plus the Google Fonts stylesheet the page loads, and images over https (QRZ photos on Operate). Inline style attributes and <style> blocks are
 * how the screens are styled, so styles allow 'unsafe-inline'; scripts do not.
 */
export const SECURITY_HEADERS: Record<string, string> = {
  'X-Frame-Options': 'DENY',
  'X-Content-Type-Options': 'nosniff',
  'Referrer-Policy': 'no-referrer',
  'Content-Security-Policy': [
    "default-src 'self'", "script-src 'self'", "style-src 'self' 'unsafe-inline'",
    "font-src 'self'", "img-src 'self' data: blob: https:", "connect-src 'self'", "object-src 'none'",
    "base-uri 'none'", "form-action 'self'", "frame-ancestors 'none'",
  ].join('; '),
};

function send(res: ServerResponse, code: number, body: unknown, type = 'application/json'): void {
  for (const [k, v] of Object.entries(SECURITY_HEADERS)) if (!res.headersSent) res.setHeader(k, v);
  if (res.headersSent) return;
  void sendBody(res, code, `${type}; charset=utf-8`, type === 'application/json' ? JSON.stringify(body) : String(body));
}

/** An answer other than 500. */
class HttpError extends Error { constructor(readonly status: number, message: string) { super(message); } }

/** A count in a query: undefined when it is not there; anything but digits is refused. */
function countOf(q: URLSearchParams, k: string): number | undefined {
  const v = q.get(k);
  if (!v) return undefined;
  if (!/^\d{1,9}$/.test(v)) throw new HttpError(400, `${k} must be a whole number`);
  return Number(v);
}
function jsonBody(text: string): unknown {
  try { return JSON.parse(text); } catch { throw new HttpError(400, 'send JSON'); }
}

async function readBody(req: IncomingMessage, max = 20 * 1024 * 1024): Promise<string> {
  return (await readBytes(req, max)).toString('utf8');
}

/** The body as bytes (ADIF lengths are byte counts: a latin1 file must not be re-decoded). */
async function readBytes(req: IncomingMessage, max = 20 * 1024 * 1024): Promise<Buffer> {
  if (Number(req.headers['content-length']) > max) throw new HttpError(413, 'body too large');
  let size = 0;
  const chunks: Buffer[] = [];
  // not destroyed on the way out: the answer still goes back on it
  for await (const c of req.iterator({ destroyOnReturn: false })) {
    size += (c as Buffer).length;
    if (size > max) throw new HttpError(413, 'body too large');
    chunks.push(c as Buffer);
  }
  return Buffer.concat(chunks);
}

/** The built web app (web/dist), next to dist/ in the image and next to src/ in a checkout. */
const WEB_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', 'web', 'dist');

/**
 * The app has no login, so a request that changes anything must prove it came from this app's own page or a local
 * tool: it carries the header `X-W1GIV: 1`. A browser sends a custom header cross-site only after a CORS preflight,
 * which this server never answers, so another web page cannot forge it (form posts and text/plain fetches included).
 * Cross-site Sec-Fetch-Site (reads of /api/ too) or a foreign Origin is refused as well, and W1GIV_HOSTS (comma list) pins the Host header
 * against DNS rebinding. Returns the refusal, or null to go on.
 */
export function guard(req: { method?: string; url?: string; headers: Record<string, string | string[] | undefined> }): { status: number; error: string } | null {
  const h = (k: string) => { const v = req.headers[k]; return Array.isArray(v) ? v[0] : v; };
  const host = (h('host') ?? '').toLowerCase();
  const allowed = (process.env.W1GIV_HOSTS ?? '').split(',').map((x) => x.trim().toLowerCase()).filter(Boolean);
  const hostName = host.replace(/:\d+$/, '');
  if (allowed.length && !['localhost', '127.0.0.1', '172.17.0.1', ''].includes(hostName) && !allowed.includes(hostName)) return { status: 421, error: `unknown host ${hostName}` };
  const reads = req.method === 'GET' || req.method === 'HEAD';
  // another site's page may link here, but not load the log (or start the radio's sound) from its own
  if (h('sec-fetch-site') === 'cross-site' && (!reads || /^\/+api\//i.test(req.url ?? ''))) return { status: 403, error: 'cross-site request refused' };
  if (reads) return null;
  const origin = h('origin');
  if (origin && origin !== 'null') {
    try { if (new URL(origin).host.toLowerCase() !== host) return { status: 403, error: 'cross-origin request refused' }; } catch { return { status: 403, error: 'bad Origin' }; }
  } else if (origin === 'null') return { status: 403, error: 'opaque origin refused' };
  if (h('x-w1giv') !== '1') return { status: 403, error: 'changes need the X-W1GIV: 1 header (the web app sends it)' };
  return null;
}

/** Loopback caller with the shared token; refused when the token is not set. */
export function internalKickAllowed(addr: string | undefined, header: string | string[] | undefined, token: string | undefined): boolean {
  if (!token || typeof header !== 'string') return false;
  if (!addr || !(addr === '127.0.0.1' || addr === '::1' || addr === '::ffff:127.0.0.1')) return false;
  // compared as bytes: timingSafeEqual throws on buffers of different lengths
  const a = Buffer.from(header), b = Buffer.from(token);
  return a.length === b.length && timingSafeEqual(a, b);
}

/** "application/json; charset=utf-8" is JSON; "text/plain; x=json" is not. */
export const isJson = (ct: string | undefined) => (ct ?? '').split(';')[0]!.trim().toLowerCase() === 'application/json';

const BUSY = 'the log is in use by another program; try again in a moment';
/** How long a change waits for another program to finish with the log. */
const BUSY_WAIT_MS = 30_000;
/**
 * What drives the radio, above all what stops it, waits for nothing: a Halt behind a busy log is no Halt. Everything
 * else that changes something waits its turn.
 */
export const NO_WAIT = /^\/api\/(wsjtx\/(halt|reply|freetext|audio|configure|clear|replay|location|configuration|restart-rig|start)|tune(\/tuner)?|scanner\/(start|stop|pause|resume|skip)|sats\/track(\/stop)?|rigs\/(\d+|active)\/(set|morse))$/;

export function createApp(cfg: Config, log: Log) {
  return createServer(async (req, res) => {
    for (const [k, v] of Object.entries(SECURITY_HEADERS)) res.setHeader(k, v);
    try {
      let url: URL;
      try { url = new URL(`http://local${req.url ?? '/'}`); } catch { return send(res, 400, { error: 'bad address' }); }
      const p = url.pathname, method = req.method === 'HEAD' ? 'GET' : req.method;
      // the Rust server tells this one that a QSO changed, so uploads start here (loopback and a shared token only)
      if (p.startsWith('/api/internal/') && (p === '/api/internal/kick-uploads' || p === '/api/internal/sync-rest' || p === '/api/internal/owns')) {
        if (!internalKickAllowed(req.socket.remoteAddress, req.headers['x-w1giv-internal'], process.env.W1GIV_INTERNAL_TOKEN)) return send(res, 403, { error: 'refused' });
        // the timers start HERE, whoever asked: with the Rust server owning the sync, kickUploads would send it back
        if (method === 'POST' && p === '/api/internal/kick-uploads') {
          const d = url.searchParams.get('delay'), delay = d !== null && /^\d+$/.test(d) ? Number(d) : undefined;
          if (url.searchParams.get('only') === 'clublog') kickClublog(cfg, log, delay); else kickUploadsHere(cfg, log, delay);
          return send(res, 200, { ok: true });
        }
        // the part of the nightly run after LoTW, for the Rust server that runs LoTW's part
        if (method === 'POST' && p === '/api/internal/sync-rest') return send(res, 200, await syncRest(cfg, log, patientFetch(log)));
        if (method === 'GET' && p === '/api/internal/owns') return send(res, 200, { owns: ownedUnits(), problem: ownsProblem() });
      }
      const refused = guard(req);
      if (refused) return send(res, refused.status, { error: refused.error });
      const stranger = method === 'POST' ? helperRefused(log, p, req.headers.authorization) : null;
      if (stranger) return send(res, 401, { error: stranger });
      if (method === 'GET' && p === '/healthz') {
        const problem = writeProblem(log);
        return problem ? send(res, 503, { ok: false, error: `the log cannot be written: ${problem}` }) : send(res, 200, { ok: true });
      }
      // another program writing the log (an import on the command line): wait for it here, without holding up the server
      if (method !== 'GET' && p.startsWith('/api/') && !NO_WAIT.test(p) && !await writable(log, BUSY_WAIT_MS)) return send(res, 503, { error: BUSY });
      if (method === 'GET' && p === '/api/version') {
        // the paired station computers' app versions too, for the sidebar (a light read: no device lists)
        let stations: { name: string; version: string | null; online: boolean }[] = [];
        try { stations = agentsJson(log).map((a) => ({ name: a.name, version: a.version, online: a.online })); } catch { /* no station table yet */ }
        return send(res, 200, { version: VERSION, commit: COMMIT, schema: SCHEMA_VERSION, source: SOURCE_URL, stations });
      }
      if (method === 'GET' && (p === '/licenses' || p === '/licenses/w1giv')) {
        const f = p === '/licenses' ? NOTICES_FILE : LICENSE_FILE;
        return existsSync(f) ? send(res, 200, readFileSync(f, 'utf8'), 'text/plain; charset=utf-8') : send(res, 404, { error: 'not in this build: see the source repository' });
      }
      if (method === 'GET' && p === '/api/status') return send(res, 200, await statusReport(cfg, log));
      if (method === 'GET' && p === '/api/stations') return send(res, 200, stationsJson(cfg, log));
      if (method === 'GET' && p === '/api/facets') return send(res, 200, log.facets());
      if (method === 'GET' && p === '/api/awards') return send(res, 200, awards(log, url.searchParams.get('station') || undefined, viaOf(url.searchParams.get('via'))));
      if (method === 'GET' && p === '/api/contests') return send(res, 200, await contests());
      if (method === 'GET' && (p === '/api/qsos' || p === '/api/qsos.adi')) {
        const q = url.searchParams;
        const get = (k: string) => q.get(k) || undefined;
        const filter: QsoFilter = {
          station: get('station'), since: get('since'), until: get('until'), call: get('call'), lotwStatus: get('lotw'), qrzStatus: get('qrz'), clublog: get('clublog'), hamqth: get('hamqth'), wrl: get('wrl'),
          q: get('q'), band: get('band'), mode: get('mode'),
          confirmed: q.get('confirmed') === null ? undefined : q.get('confirmed') === 'true' || q.get('confirmed') === '1',
          sort: q.get('sort') === 'qsl' ? 'qsl' : 'time',
          notStations: q.get('archive') === 'false' ? cfg.stations.filter((s) => s.archive).map((s) => s.id) : undefined,
          ids: q.get('ids') ? q.get('ids')!.split(',').map(Number).filter((n) => Number.isInteger(n) && n > 0) : undefined,
        };
        // a QRZ state means a QRZ logbook: rows of stations without one (and unassigned rows) are not "to upload"
        if (filter.qrzStatus) {
          const off = [...cfg.stations.filter((s) => !(cfg.qrzLogbooks ?? {})[s.id]).map((s) => s.id), 'unassigned'];
          filter.notStations = [...(filter.notStations ?? []), ...off];
        }
        const rows = log.qsos({
          ...filter,
          limit: countOf(q, 'limit') ?? (p.endsWith('.adi') ? undefined : 500),
          offset: countOf(q, 'offset'),
        });
        if (p.endsWith('.adi')) {
          res.setHeader('Content-Disposition', `attachment; filename="w1giv-${rows.length}-qsos.adi"`);
          return send(res, 200, writeAdif(exportRecords(log, rows, { internal: q.get('internal') === '1' })), 'text/plain');
        }
        res.setHeader('X-Total-Count', String(log.countQsos(filter)));
        const cl = cfg.clublogToken ? clublogForRows(cfg, log, rows.map((r) => r.id)) : null;
        const hq = cfg.hamqth ? hamqthForRows(cfg, log, rows.map((r) => r.id)) : null;
        const wrl = cfg.wrlKey ? wrlForRows(cfg, log, rows.map((r) => r.id)) : null;
        return send(res, 200, rows.map((r) => ({ ...qsoJson(r, cfg.qrzLogbooks), ...(cl ? { clublog: cl.get(r.id) } : {}), ...(hq ? { hamqth: hq.get(r.id) } : {}), ...(wrl ? { wrl: wrl.get(r.id) } : {}) })));
      }
      const one = p.match(/^\/api\/qsos\/(\d+)$/);
      if (method === 'GET' && one) {
        const r = log.qso(Number(one[1]));
        return r ? send(res, 200, { ...qsoJson(r, cfg.qrzLogbooks), clublog: clublogFor(cfg, log, r.id), hamqth: hamqthForRows(cfg, log, [r.id]).get(r.id), wrl: wrlForRows(cfg, log, [r.id]).get(r.id) }) : send(res, 404, { error: 'not found' });
      }
      const undo = /^\/api\/qsos\/restore\/(\d+)$/.exec(p);
      if (req.method === 'POST' && undo) {
        try { const id = log.restoreQso(Number(undo[1])); kickUploads(cfg, log); return send(res, 200, { id }); } catch (e) { return send(res, e instanceof Conflict ? 409 : 422, { error: (e as Error).message }); }
      }
      const unbust = /^\/api\/qsos\/(\d+)\/unbust$/.exec(p);
      if (req.method === 'POST' && unbust) {
        try { log.unbust(Number(unbust[1])); kickUploads(cfg, log); return send(res, 200, { id: Number(unbust[1]) }); } catch (e) { return send(res, e instanceof Conflict ? 409 : 422, { error: (e as Error).message }); }
      }
      if ((req.method === 'PUT' || req.method === 'DELETE') && one) {
        const id = Number(one[1]);
        if (!log.qso(id)) return send(res, 404, { error: 'not found' });
        try {
          if (req.method === 'DELETE') { const r = inTx(log.db, () => { log.expect(id, { call: url.searchParams.get('call'), updated: url.searchParams.get('updated') }); return log.deleteQso(id); }); kickUploads(cfg, log); return send(res, 200, r); }
          const body = JSON.parse((await readBody(req)) || '{}') as Record<string, unknown>;
          const edit: QsoEdit = {};
          for (const k of ['call', 'band', 'mode', 'submode', 'freq', 'time', 'rstSent', 'rstRcvd', 'grid', 'name', 'qth', 'comment', 'notes'] as const) {
            if (body[k] !== undefined && body[k] !== null) edit[k] = String(body[k]);
          }
          if (body.loseConfirmation === true) edit.loseConfirmation = true;
          const r = inTx(log.db, () => { log.expect(id, body.expect as { call?: string; updated?: string } | undefined); return log.editQso(id, edit); });
          kickUploads(cfg, log);
          return send(res, 200, { ...r, qso: qsoJson(log.qso(r.id)!, cfg.qrzLogbooks) });
        } catch (e) {
          if (e instanceof SyntaxError) return send(res, 400, { error: 'send JSON' });
          return send(res, e instanceof Conflict ? 409 : 422, { error: (e as Error).message, ...(e instanceof LosesConfirmation ? { losesConfirmation: true } : {}) });
        }
      }
      if (req.method === 'POST' && p === '/api/import') {
        // A whole file, history included: archive stations may be filled, nothing is refused for its station
        const name = (url.searchParams.get('name') ?? 'upload.adi').replace(/[^\w.\- ]/g, '').slice(0, 80) || 'upload.adi';
        const imported = await importAdif(log, await readBytes(req), `import:${name}`);
        kickUploads(cfg, log);
        return send(res, 200, imported);
      }
      if (req.method === 'POST' && p === '/api/qsos') {
        const body = await readBody(req);
        let adif = body;
        if (isJson(req.headers['content-type'])) {
          const parsed = jsonBody(body) as AdifRecord | AdifRecord[];
          const list = (Array.isArray(parsed) ? parsed : [parsed]).map((r) =>
            Object.fromEntries(Object.entries(r).map(([k, v]) => [k.toUpperCase(), String(v)])));
          adif = writeAdif(list);
        }
        const records = parseAdif(adif).records;
        // the station first; then what the log form would refuse (this goes to LoTW)
        const refused = newQsoProblems(cfg, records);
        if (!refused.length) records.forEach((r, index) => {
          const st = cfg.stations.find((s) => s.id === assignStation(r, cfg.stations))!;
          const reason = uploadProblem({ STATION_CALLSIGN: st.callsign, ...r });
          if (reason) refused.push({ index, call: r.CALL, reason });
        });
        if (refused.length) return send(res, 422, { error: 'nothing was logged', refused });
        const imported = await importAdif(log, adif, 'api');
        kickUploads(cfg, log);
        return send(res, 200, imported);
      }
      if (req.method === 'POST' && p === '/api/sync') {
        if (running) return send(res, 409, { error: 'a sync is already running' });
        const r = await runSync(cfg, log, { upload: url.searchParams.get('upload') !== 'false' });
        await retryWaiting(cfg, log, r);
        return send(res, 200, r);
      }
      if (method === 'GET' && p === '/api/qrz') return send(res, 200, qrzStatus(cfg, log, qrzBusy(log)));
      if (req.method === 'POST' && p === '/api/qrz/sync') {
        const r = await startQrz(cfg, log, { station: url.searchParams.get('station') || undefined, retryErrors: url.searchParams.get('retry') === 'errors' });
        return send(res, r.status, r.body);
      }
      if (method === 'GET' && p === '/api/clublog') return send(res, 200, clublogStatus(cfg, log, clublogBusy(log)));
      if (req.method === 'POST' && p === '/api/clublog/sync') {
        const r = await startClublog(cfg, log, { retryErrors: url.searchParams.get('retry') === 'errors' });
        return send(res, r.status, r.body);
      }
      if (method === 'GET' && p === '/api/wrl') return send(res, 200, wrlStatus(cfg, log, wrlBusy(log)));
      if (req.method === 'POST' && p === '/api/wrl/sync') {
        const r = await startWrl(cfg, log, { retryErrors: url.searchParams.get('retry') === 'errors' });
        return send(res, r.status, r.body);
      }
      if (method === 'GET' && p === '/api/hamqth') return send(res, 200, hamqthStatus(cfg, log, hamqthBusy(log)));
      if (req.method === 'POST' && p === '/api/hamqth/sync') {
        const r = await startHamqth(cfg, log, { retryErrors: url.searchParams.get('retry') === 'errors' });
        return send(res, r.status, r.body);
      }
      for (const f of FEATURES) for (const r of f.routes ?? []) {
        if (r.method !== method) continue;
        const m = typeof r.path === 'string' ? (r.path === p ? { groups: {} } : null) : p.match(r.path);
        if (!m) continue;
        const ctx: Ctx = {
          cfg, log, req, res, url, params: { ...(m.groups ?? {}) },
          body: async () => {
            const text = await readBody(req);
            const b: unknown = isJson(req.headers['content-type']) ? jsonBody(text || 'null') : text;
            if (!NO_WAIT.test(p) && !await writable(log, BUSY_WAIT_MS)) throw new HttpError(503, BUSY);
            return b;
          },
          raw: (max?: number) => readBytes(req, max),
        };
        const out = await r.handle(ctx);
        if (req.method === 'HEAD' && res.headersSent && !res.writableEnded) res.end(); // a stream: only its headers
        if (res.headersSent || res.writableEnded) return;
        if (out instanceof Reply) return send(res, out.status, out.body, out.type);
        return send(res, 200, out ?? { ok: true });
      }
      if (method === 'GET' && !p.startsWith('/api/') && serveStatic(WEB_ROOT, p, res, url.searchParams.get('v'))) return;
      return send(res, 404, { error: 'not found' });
    } catch (e) {
      if (e instanceof HttpError) {
        if (e.status === 413) res.setHeader('Connection', 'close'); // the rest of it is not read
        return send(res, e.status, { error: e.message });
      }
      if (isBusy(e)) return send(res, 503, { error: BUSY });
      return send(res, 500, { error: (e as Error).message });
    }
  });
}
