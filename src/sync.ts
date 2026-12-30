// The nightly job: pull from LoTW, fold it into the local log, upload what LoTW is missing, pull again.

import { inTx, writable } from './dbsafe.js';
import { isStopping } from './locks.js';
import type { Config, Station } from './config.js';
import { gunzipSync } from 'node:zlib';
import { isBusted, Log, NOT_BUSTED, uploadProblem, type QsoRow } from './db.js';
import { usCqZone } from './features/dxcc.js';
import { usItuZone } from './features/profiles.js';
import { fetchReport, lotwKey, type ReportResult } from './lotw/report.js';
import { signAndUpload, listCertificates, type CertInfo } from './lotw/tqsl.js';
import { baseCall, localDay } from './stations.js';
import type { AdifRecord } from './adif.js';
import { linkedStations, qrzSync, type QrzRunSummary } from './qrzlog/sync.js';
import { clublogSync, kickClublog, type ClublogRun } from './clublog/sync.js';
import { CHECKS, hamqthSync, type HamqthRun } from './hamqth/sync.js';
import { wrlSync, type WrlRun } from './wrl/sync.js';
import { kickUploads } from './kick.js';
import { clock } from './extras.js';

export interface PullSummary {
  qsos: number;
  qsls: number;
  newToLog: number;
  newQsls: number;
}

/** Fold one LoTW record into the log. Returns whether it created a log row and whether it is a new QSL. */
export function applyLotwRecord(log: Log, rec: AdifRecord): { created: boolean; newQsl: boolean } | null {
  // LoTW pads some values with its own notes; the length-delimited parser already cut those off.
  const res = log.addQso(rec, 'lotw', { lotwStatus: 'in_lotw' });
  if (!res) return null;
  const before = log.qso(res.id)!;
  const qsl = rec.QSL_RCVD === 'Y';
  log.setLotw(res.id, {
    status: 'in_lotw',
    qsl: qsl || before.lotw_qsl === 1,
    qslDate: qsl ? (rec.QSLRDATE ?? before.lotw_qsl_date) : before.lotw_qsl_date,
  });
  log.upsertLotwRecord(lotwKey(rec), res.id, rec);
  return { created: res.created, newQsl: qsl && before.lotw_qsl !== 1 };
}

/** Whether LoTW may be asked for what came after `mark` ("YYYY-MM-DD HH:MM:SS", or the date alone): a real time, no later
 *  than a day from now. A later one would end all downloads until that day, without a word. */
export function usableMark(mark: string, now = clock().getTime()): boolean {
  if (!/^\d{4}-\d{2}-\d{2}( \d{2}:\d{2}:\d{2})?$/.test(mark)) return false;
  const full = mark.length === 10 ? `${mark} 00:00:00` : mark;
  const t = Date.parse(`${full.replace(' ', 'T')}Z`);
  // the day of the month too: Date rolls 30 February over
  return Number.isFinite(t) && new Date(t).toISOString().slice(0, 19).replace('T', ' ') === full && t <= now + 86_400_000;
}

export async function pull(cfg: Config, log: Log, fetchImpl: typeof fetch = fetch): Promise<PullSummary> {
  const { username, password, baseUrl } = cfg.lotw;
  if (!username || !password) throw new Error('LOTW_USERNAME / LOTW_PASSWORD are not set');
  const creds = { username, password, baseUrl };
  const sum: PullSummary = { qsos: 0, qsls: 0, newToLog: 0, newQsls: 0 };
  const asked = new Date().toISOString();
  for (const kind of ['qsos', 'qsls'] as const) {
    const stateKey = `lotw.${kind}.since`;
    // a mark kept before it was checked is judged too: a full download, not silence until its date
    const kept = log.getState(stateKey);
    const since = kept && usableMark(kept) ? kept : undefined;
    const r: ReportResult = await fetchReport(creds, { kind, since }, fetchImpl);
    inTx(log.db, () => {
      for (const rec of r.records) {
        const a = applyLotwRecord(log, rec);
        if (!a) continue;
        if (a.created) sum.newToLog++;
        if (a.newQsl) sum.newQsls++;
      }
      if (r.watermark && usableMark(r.watermark)) log.setState(stateKey, r.watermark);
      else if (r.watermark) log.event('pull', false, `LoTW's ${kind} download gave a date for the next one that is no date or lies ahead: the one before is kept`);
    });
    sum[kind] = r.records.length;
  }
  log.setState(PULLED, asked);
  await writable(log);
  pruneUnanswered(log);
  log.event('pull', true, `LoTW: ${sum.qsos} QSOs and ${sum.qsls} QSLs downloaded, ${sum.newToLog} new to the log, ${sum.newQsls} new confirmations`, sum);
  return sum;
}

// A POST to LoTW that no answer came back for (the server stopped, the connection broke) may have arrived. What it held
// is not sent again for an hour, and then only once a download made after it has not shown it.
const UNANSWERED = 'lotw.unanswered';
const PULLED = 'lotw.pulled';
export const UNANSWERED_WAIT_MS = 3_600_000;
/** The same, shortened for tests. */
const waitMs = () => Number(process.env.W1GIV_UNANSWERED_WAIT_MS ?? UNANSWERED_WAIT_MS);

/** How far ahead of this clock a kept time may be before it is taken for a wrong clock's. */
const AHEAD_MS = 2 * 60_000;
/** The start of every `meaning` and event about contacts that wait. */
export const WAITING_WORDS = 'waiting for LoTW to show them';

/** QSO id to the time of the POST that had it and got no answer. What does not read as a time is dropped, and a time
 *  from a clock that ran ahead counts from now, so nothing waits for that clock's date. */
function unanswered(log: Log, now = Date.now()): Record<string, string> {
  let v: unknown;
  try { v = JSON.parse(log.getState(UNANSWERED) ?? '{}'); } catch { return {}; }
  if (!v || typeof v !== 'object' || Array.isArray(v)) return {};
  const out: Record<string, string> = {};
  let changed = false;
  for (const [id, at] of Object.entries(v)) {
    const t = typeof at === 'string' ? Date.parse(at) : NaN;
    if (!Number.isFinite(t)) { changed = true; continue; }
    if (t > now + AHEAD_MS) { out[id] = new Date(now).toISOString(); changed = true; } else out[id] = at as string;
  }
  if (changed) saveUnanswered(log, out);
  return out;
}
function saveUnanswered(log: Log, m: Record<string, string>): void {
  if (Object.keys(m).length) log.setState(UNANSWERED, JSON.stringify(m));
  else log.db.prepare('DELETE FROM state WHERE k = ?').run(UNANSWERED);
}
/** QSO id to how often a POST of it was made again by itself (not by hand, not the nightly run) after one that got no
 *  answer, since the last nightly run. */
const RESENT = 'lotw.resent';
/** So many and no more, until the next nightly run: LoTW may have each of them. */
const RESENDS = 2;
function resent(log: Log): Record<string, number> {
  let v: unknown;
  try { v = JSON.parse(log.getState(RESENT) ?? '{}'); } catch { return {}; }
  if (!v || typeof v !== 'object' || Array.isArray(v)) return {};
  return Object.fromEntries(Object.entries(v).filter((e): e is [string, number] => typeof e[1] === 'number'));
}
function saveResent(log: Log, m: Record<string, number>): void {
  if (Object.keys(m).length) log.setState(RESENT, JSON.stringify(m));
  else log.db.prepare('DELETE FROM state WHERE k = ?').run(RESENT);
}
const utc = (ms: number) => `${new Date(ms).toISOString().slice(0, 16).replace('T', ' ')} UTC`;
/** What sends a contact that has had its tries, posted last at `at`. */
function nightlyAfter(cfg: Config, at: number): string {
  const now = Date.now(), open = at + waitMs(), next = now + msUntil(cfg.syncAt ?? '03:30', new Date(now));
  // a nightly run within the hour cannot send it: it gives the tries back, and the first sync after the hour does
  return next < open ? `sent again by the first sync after ${utc(open)}` : `sent again by the nightly sync at ${utc(next)}`;
}
/** The most recent `HH:MM` local time at or before `now`. */
export function lastSlot(hhmm: string, now = new Date()): Date {
  const [h, m] = hhmm.split(':').map(Number);
  for (let back = 0; back <= 2; back++) {
    const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() - back, h!, m!, 0, 0);
    if (d <= now) return d;
  }
  return new Date(now.getTime() - 24 * 3600 * 1000);
}
/** Where the date of the nightly slot whose run cleared the counts is kept. */
const RESENT_SLOT = 'lotw.resent.slot';
/** The first nightly run of a slot gives the tries back. A later one for the same slot (the server was stopped in it
 *  and caught up again) is like any other run that starts by itself, or stops would post every hour. */
function firstOfSlot(cfg: Config, log: Log): boolean {
  // a minute on: a timer that fires a moment early is still its own slot
  const slot = lastSlot(cfg.syncAt ?? '03:30', new Date(Date.now() + 60_000)).toISOString();
  if (log.getState(RESENT_SLOT) === slot) return false;
  // the slot last: when only one of the two gets written, the tries are given back again, not lost for a night
  saveResent(log, {});
  log.setState(RESENT_SLOT, slot);
  return true;
}
/** Contacts wait and all of them have had their tries: a sync before the nightly one only looks. */
export function onlyCapped(log: Log): boolean {
  const at = unanswered(log), n = resent(log);
  const queued = log.qsos({ lotwStatus: 'new' }).filter((r) => !isBusted(r));
  return queued.length > 0 && queued.every((r) => at[r.id] !== undefined && (n[r.id] ?? 0) >= RESENDS);
}
/** `HH:MM` local time: how long until the next one. */
export function msUntil(hhmm: string, now = new Date()): number {
  const [h, m] = hhmm.split(':').map(Number);
  // Pick the day first, then the time, so a DST jump on one day does not shift the next day's run.
  for (let add = 0; add <= 2; add++) {
    const next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + add, h!, m!, 0, 0);
    if (next > now) return next.getTime() - now.getTime();
  }
  return 24 * 3600 * 1000;
}

/** Take out what needs no waiting any more: a contact LoTW has shown (or that was marked uploaded), and one that is gone. */
function pruneUnanswered(log: Log): void {
  const m = unanswered(log), n = resent(log);
  let changed = false;
  for (const id of Object.keys(m)) {
    const q = log.qso(Number(id));
    if (!q || q.lotw_status !== 'new' || isBusted(q)) { delete m[id]; changed = true; }
  }
  if (changed) saveUnanswered(log, m);
  const kept = Object.fromEntries(Object.entries(n).filter(([id]) => m[id] !== undefined));
  if (Object.keys(kept).length !== Object.keys(n).length) saveResent(log, kept);
}

/** When the sync should look again at contacts that wait: `inMs` until the first of them may go, `due` when one could
 *  have gone already and did not. Null when nothing waits. */
export function waitingRetry(log: Log, now = Date.now()): { inMs: number; due: boolean; count: number } | null {
  const n = resent(log);
  // what has had its tries goes at the nightly run: no retry is set for it
  const sent = Object.entries(unanswered(log, now)).filter(([id]) => (n[id] ?? 0) < RESENDS && log.qso(Number(id))?.lotw_status === 'new').map(([, at]) => Date.parse(at));
  if (!sent.length) return null;
  const later = sent.map((t) => t + waitMs() - now).filter((ms) => ms > 0);
  return later.length ? { inMs: Math.min(...later) + Math.min(1000, waitMs()), due: false, count: sent.length } : { inMs: waitMs(), due: true, count: sent.length };
}

/** When each QSO that still has to wait was sent. */
function stillWaiting(log: Log, now = Date.now()): Map<number, string> {
  const pulled = Date.parse(log.getState(PULLED) ?? '');
  return new Map(Object.entries(unanswered(log))
    .filter(([, at]) => now - Date.parse(at) < waitMs() || !(pulled > Date.parse(at)))
    .map(([id, at]) => [Number(id), at]));
}

export interface UploadSummary {
  station: string;
  count: number;
  ok: boolean;
  /** True only when TQSL actually sent QSOs to LoTW. */
  sent: boolean;
  meaning: string;
  /** TQSL's exit code (TQSL_EXIT) when it ran. */
  code?: number;
}

/** TQSL exits that a later try can fix by itself: no connection to LoTW, LoTW busy. */
const TRANSIENT_CODES = new Set([11, 13]);
const TRANSIENT_ERROR = /fetch failed|ETIMEDOUT|ECONNRESET|ECONNREFUSED|ENOTFOUND|EAI_AGAIN|timed? ?out|aborted|socket hang up|LoTW busy/i;

/** Whether a sync result (or the error it threw) failed for a reason worth retrying soon (network, LoTW busy). */
export function transientFailure(r: { uploads?: UploadSummary[] } | Error): boolean {
  if (r instanceof Error) return TRANSIENT_ERROR.test(r.message);
  return (r.uploads ?? []).some((u) => !u.ok && u.code !== undefined && TRANSIENT_CODES.has(u.code));
}

/** `auto`: a run that started by itself and is not the nightly one. */
export async function upload(cfg: Config, log: Log, opts: { dryRun?: boolean; fetchImpl?: typeof fetch; auto?: boolean } = {}): Promise<UploadSummary[]> {
  // never without the sync lock: what it guards is that nothing is sent twice
  if (!opts.dryRun && !log.holdsLock('sync')) {
    if (!log.tryLock('sync')) throw new Error('another sync is running (lock in the state table)');
    try { return await upload(cfg, log, opts); } finally { log.unlock('sync'); }
  }
  const out: UploadSummary[] = [];
  const certs = opts.dryRun ? [] : await listCertificates(cfg);
  if (!opts.dryRun) { await writable(log); pruneUnanswered(log); }
  // An archived profile has upload off, but QSOs it still had queued (dated up to its `to`) go out under its old
  // TQSL location; reassign() leaves only those as 'new'.
  for (const st of cfg.stations.filter((s) => s.upload || s.archive)) {
    // the last check before LoTW, which keeps what it is sent: never a busted call, nor a record that does not add up
    const all = log.qsos({ station: st.id, lotwStatus: 'new' }).filter((r) => !isBusted(r));
    const wrong = all.flatMap((r) => { const why = uploadProblem(Log.fullFields(r)); return why ? [{ id: r.id, call: r.call, why }] : []; });
    if (wrong.length && !opts.dryRun) log.event('upload', false, `${st.id}: ${wrong.length} QSOs do not add up and are not sent to LoTW, for example ${wrong[0]!.call}: ${wrong[0]!.why}`, { wrong: wrong.slice(0, 20) });
    let queued = all.filter((r) => !wrong.some((w) => w.id === r.id));
    const waits = stillWaiting(log), at = unanswered(log), tries = resent(log);
    const capped = (id: number) => at[id] !== undefined && (tries[id] ?? 0) >= RESENDS;
    const held = queued.filter((r) => waits.has(r.id) || (opts.auto && capped(r.id)));
    queued = queued.filter((r) => !held.includes(r));
    for (const night of [false, true]) {
      const these = held.filter((r) => capped(r.id) === night);
      if (!these.length) continue;
      const last = Date.parse(these.map((r) => at[r.id]!).sort().at(-1)!);
      const meaning = `${WAITING_WORDS}; sent ${utc(last)}, ${night ? nightlyAfter(cfg, last) : `sent again by the first sync after ${utc(last + waitMs())}`}`;
      if (!opts.dryRun) log.event('upload', true, `${st.id}: ${these.length} QSOs ${meaning}`);
      // no failure: nothing is wrong that a person could put right, and a retry or the nightly run sends them
      out.push({ station: st.id, count: these.length, ok: true, sent: false, meaning });
    }
    if (queued.length === 0) continue;
    if (!st.upload && !st.tqslLocation) {
      log.event('upload', false, `${st.id}: ${queued.length} QSOs queued on an archived profile with no tqsl_location stay queued`);
      out.push({ station: st.id, count: queued.length, ok: false, sent: false, meaning: 'archive without a TQSL location' });
      continue;
    }
    // Profile dates are local days; a QSO assigned here but dated outside them (an edited profile, an import) stays
    // queued, and the event says how many, so it is never silently left behind.
    const rows = queued.filter((r) => inRange(r.ts, st.from, st.to));
    if (rows.length < queued.length) {
      log.event('upload', false, `${st.id}: ${queued.length - rows.length} QSOs are assigned here but dated outside ${st.from ?? 'open'} to ${st.to ?? 'open'} and stay queued; fix the profile dates or the QSOs`);
    }
    if (rows.length === 0) {
      out.push({ station: st.id, count: queued.length, ok: false, sent: false, meaning: 'dated outside the profile' });
      continue;
    }
    if (opts.dryRun) {
      out.push({ station: st.id, count: rows.length, ok: true, sent: false, meaning: 'dry run' });
      continue;
    }
    const cert = certificateFor(certs, st.callsign);
    if (!cert) {
      log.event('upload', true, `${st.id}: ${rows.length} QSOs waiting for an active ${st.callsign} (or ${baseCall(st.callsign)}) certificate`);
      out.push({ station: st.id, count: rows.length, ok: true, sent: false, meaning: 'waiting for certificate' });
      continue;
    }
    // TQSL (-a compliant) silently skips QSOs outside the certificate's QSO dates; keep those queued instead.
    const covered = rows.filter((r) => inRange(r.ts, validDate(cert.qsoFrom), validDate(cert.qsoTo), true));
    if (covered.length < rows.length) {
      log.event('upload', false, `${st.id}: ${rows.length - covered.length} QSOs fall outside the certificate's QSO dates (${cert.qsoFrom} to ${cert.qsoTo || 'open'}) and stay queued`);
    }
    if (covered.length === 0) {
      out.push({ station: st.id, count: rows.length, ok: false, sent: false, meaning: 'outside certificate dates' });
      continue;
    }
    // A mobile profile signs each grid (and state, county) under its own TQSL location, as rovers do.
    const groups = st.kind === 'mobile' ? mobileGroups(log, st, covered) : [{ loc: st, rows: covered }];
    for (const g of groups) {
      // Signed with the certificate found: W1GIV/M without a W1GIV/M certificate signs as W1GIV, and the
      // STATION_CALLSIGN LoTW sees is that call (see signAndUpload). upload: true lets an archive's location in.
      const loc: Station = { ...g.loc, callsign: cert.call, upload: true };
      // Only this hand-off to LoTW cannot be taken back, so it is written down first: the answer may never come. A QSO
      // that changed while it was being signed stops it; the next try sends what is right.
      let changed = '', signed: number[] | null = null, marked: number[] = [];
      // what was so before the POST, for the contacts that had one without an answer already
      let before: { at: Record<string, string>; tries: Record<string, number> } = { at: {}, tries: {} };
      const post = async (url: string | URL | Request, init?: RequestInit): Promise<Response> => {
        signed = await signedRows(init?.body, g.rows);
        // waited for first: between the check and the POST nothing else may come
        await writable(log);
        try {
          inTx(log.db, () => {
            if (isStopping()) throw new Error('stopped, nothing sent: the server is stopping');
            if (!log.stillMine('sync')) throw new Error('stopped, nothing sent: this sync lost its lock, another may be at work');
            const other = g.rows.find((r) => {
              const cur = log.qso(r.id);
              return !cur || cur.lotw_status !== 'new' || isBusted(cur) || cur.call !== r.call || cur.band !== r.band || cur.mode !== r.mode || cur.submode !== r.submode || cur.ts !== r.ts || cur.station !== r.station;
            });
            if (other) throw new Error(`stopped, nothing sent: QSO ${other.id} (${other.call}) changed while it was being signed`);
            const ids = signed ?? g.rows.map((r) => r.id), sentAt = new Date().toISOString(), m = unanswered(log);
            log.markAttempted(ids);
            const n = resent(log);
            before = { at: { ...m }, tries: { ...n } };
            for (const id of ids) {
              if (opts.auto && m[id] !== undefined) n[id] = (n[id] ?? 0) + 1;
              m[id] = sentAt;
            }
            saveUnanswered(log, m);
            saveResent(log, n);
            marked = ids;
          });
        } catch (e) {
          if ((e as Error).message.startsWith('stopped, nothing sent')) changed = (e as Error).message;
          throw e;
        }
        return (opts.fetchImpl ?? fetch)(url, init);
      };
      const res = await signAndUpload(cfg, loc, g.rows.map((r) => Log.fullFields(r)), post as typeof fetch);
      if (changed) res.meaning = changed;
      const now = new Date().toISOString();
      // 0: all sent. 9: some were skipped, and the signed file says which went. 8: nothing was signed. A skipped QSO
      // stays queued; so do all of a 9 whose file could not be read (the confirm pull finds the ones LoTW has).
      const went = new Set(res.code === 0 ? g.rows.map((r) => r.id) : res.code === 9 ? signed ?? [] : []);
      // A correction made while it was going out left this row as it was sent (editQso: it counts as sent already).
      await writable(log);
      inTx(log.db, () => {
        // only a row still waiting: one LoTW has meanwhile shown stays in_lotw. (The busted copy a correction made of
        // a row while it was going out was taken out of the queue by that correction, and it is what LoTW got.)
        if (res.ok) for (const id of went) {
          const cur = log.qso(id);
          if (cur && (cur.lotw_status === 'new' || (cur.lotw_status === 'not_for_upload' && isBusted(cur)))) log.setLotw(id, { status: 'uploaded', uploadedAt: now });
        }
        // answered one way or the other: nothing left to wait for
        if (marked.length && (res.ok || res.refused)) {
          const m = unanswered(log), n = resent(log);
          // a refusal (never reached, 503, 4xx, not accepted) says nothing about an earlier POST: that one stays as it was
          for (const id of marked) {
            if (!res.ok && before.at[id] !== undefined) {
              m[id] = before.at[id]!;
              if (before.tries[id] !== undefined) n[id] = before.tries[id]!; else delete n[id];
            } else { delete m[id]; delete n[id]; }
          }
          saveUnanswered(log, m);
          saveResent(log, n);
        }
      });
      // no answer and no tries left: say when it goes instead
      if (marked.length && !res.ok && !res.refused) {
        const n = resent(log);
        if (marked.some((id) => (n[id] ?? 0) >= RESENDS)) res.meaning = `${res.meaning}; ${nightlyAfter(cfg, Date.now())}`;
      }
      const left = res.code === 8 || res.code === 9 ? g.rows.length - went.size : 0;
      const ok = res.ok && res.code !== 8;
      const label = g.loc === st ? st.id : `${st.id} ${g.loc.grid}`;
      log.event('upload', ok && !left, `${label}: ${g.rows.length} QSOs, TQSL ${res.meaning}${left ? `; ${left} stay queued` : ''}${cert.call !== st.callsign ? ` (signed as ${cert.call})` : ''}`, { code: res.code, output: res.output.slice(-4000) });
      out.push({ station: st.id, count: g.rows.length, ok, sent: res.ok && (res.code === 0 || res.code === 9), meaning: g.loc === st ? res.meaning : `${g.loc.grid}: ${res.meaning}`, code: res.code });
    }
  }
  return out;
}

/** The ids of the rows in a signed log about to be posted; null when it does not read as exactly some of them. */
async function signedRows(body: unknown, rows: QsoRow[]): Promise<number[] | null> {
  try {
    const file = (body as FormData).get('upfile') as Blob;
    const contacts = gunzipSync(Buffer.from(await file.arrayBuffer())).toString('utf8').split(/<Rec_Type:8>tCONTACT/i).slice(1);
    const ids: number[] = [];
    for (const c of contacts) {
      const get = (k: string) => { const m = new RegExp(`<${k}:(\\d+)(?::\\w)?>`, 'i').exec(c); return m ? c.slice(m.index + m[0].length, m.index + m[0].length + Number(m[1])).toUpperCase() : ''; };
      const hits = rows.filter((r) => r.call === get('CALL') && r.band === get('BAND') && r.ts === `${get('QSO_DATE')}T${get('QSO_TIME')}`);
      if (hits.length !== 1) return null;
      ids.push(hits[0]!.id);
    }
    return ids.length ? ids : null;
  } catch { return null; }
}

/**
 * The certificate to sign a profile's QSOs with: the exact call, else the base call (W1GIV for W1GIV/M, /P, /AM,
 * /QRP). ARRL issues no certificates for portable suffixes; LoTW matches a QSO on the call the other station
 * logged, and they log the base call, so the base certificate and base STATION_CALLSIGN are what match.
 */
export function certificateFor(certs: CertInfo[], call: string): CertInfo | undefined {
  const active = certs.filter((c) => c.status === 'active');
  const up = call.toUpperCase();
  return active.find((c) => c.call.toUpperCase() === up) ?? active.find((c) => c.call.toUpperCase() === baseCall(up));
}

function validDate(d?: string): string | undefined {
  return d && /^\d{4}-\d{2}-\d{2}$/.test(d) && !d.startsWith('0000') ? d : undefined;
}

/** Profile dates are local days; certificate dates are UTC days (utc = true). */
function inRange(ts: string, from?: string, to?: string, utc = false): boolean {
  const day = utc ? ts.slice(0, 10) : localDay(ts);
  return (!from || day >= from) && (!to || day <= to);
}

/** QSOs TQSL reported as uploaded more than `hours` ago that LoTW still does not show. */
export function stuckUploads(log: Log, hours = STUCK_HOURS): number {
  const cutoff = new Date(Date.now() - hours * 3600 * 1000).toISOString();
  const r = log.db
    .prepare(`SELECT COUNT(*) n FROM qsos WHERE lotw_status = 'uploaded' AND lotw_uploaded_at < ? AND ${NOT_BUSTED}`)
    .get(cutoff) as { n: number };
  return r.n;
}

/** How long after an upload the confirm pull waits (LoTW takes a little while; W1GIV_CONFIRM_DELAY_MS is for tests). */
const confirmDelayMs = () => Number(process.env.W1GIV_CONFIRM_DELAY_MS ?? 60_000);

/** How long LoTW gets to show an upload before the QSO goes back in the queue. */
export const STUCK_HOURS = 72;

export interface SyncSummary {
  pull: PullSummary;
  uploads: UploadSummary[];
  confirm?: PullSummary;
  stuck: number;
  ok: boolean;
  /** The QRZ Logbook run chained after it (opts.qrz). It never changes `ok`, which is LoTW's. */
  qrz?: QrzRunSummary | { error: string };
  /** The Club Log run chained after QRZ (opts.qrz, the nightly run). It never changes `ok` either. */
  clublog?: ClublogRun | { error: string };
  /** The HamQTH run chained after Club Log (opts.qrz, the nightly run). It never changes `ok` either. */
  hamqth?: HamqthRun | { error: string };
  /** The World Radio League run after that, likewise. */
  wrl?: WrlRun | { error: string };
}

/** The services after LoTW (the nightly run): the QRZ logbooks, Club Log, HamQTH and World Radio League, each whether or not the one before worked. */
export async function syncRest(cfg: Config, log: Log, fetchImpl?: typeof fetch): Promise<Pick<SyncSummary, 'qrz' | 'clublog' | 'hamqth' | 'wrl'>> {
  const out: Pick<SyncSummary, 'qrz' | 'clublog' | 'hamqth' | 'wrl'> = {};
  if (linkedStations(cfg).length) {
    try { out.qrz = await qrzSync(cfg, log, { fetchImpl }); } catch (e) {
      out.qrz = { error: (e as Error).message };
      log.event('qrz', false, `QRZ sync: ${(e as Error).message}`);
    }
  }
  if (cfg.clublogToken) {
    try { out.clublog = await clublogSync(cfg, log, { fetchImpl }); } catch (e) {
      out.clublog = { error: (e as Error).message };
      log.event('clublog', false, `Club Log sync: ${(e as Error).message}`);
    }
  }
  if (cfg.hamqth) {
    try { out.hamqth = await hamqthSync(cfg, log, { fetchImpl, checks: CHECKS }); } catch (e) {
      out.hamqth = { error: (e as Error).message };
      log.event('hamqth', false, `HamQTH sync: ${(e as Error).message}`);
    }
  }
  if (cfg.wrlKey) {
    try { out.wrl = await wrlSync(cfg, log, { fetchImpl }); } catch (e) {
      out.wrl = { error: (e as Error).message };
      log.event('wrl', false, `World Radio League sync: ${(e as Error).message}`);
    }
  }
  return out;
}

/** LoTW, then (opts.qrz, the nightly run) the rest (syncRest), whether or not LoTW worked. */
export async function sync(cfg: Config, log: Log, opts: { upload?: boolean; fetchImpl?: typeof fetch; qrz?: boolean; auto?: boolean } = {}): Promise<SyncSummary> {
  let res: SyncSummary | undefined, failed: unknown;
  try { res = await lotwSync(cfg, log, opts); } catch (e) { failed = e; }
  // a server that is stopping starts nothing more
  const rest = opts.qrz && !isStopping() ? await syncRest(cfg, log, opts.fetchImpl) : {};
  // a daytime pull (a button, a retry): a QSO new to the log goes to QRZ and Club Log, a new confirmation to Club Log
  // (its record carries LoTW's), within a minute instead of at the nightly run. Only while serving.
  if (res && !opts.qrz) {
    const got = [res.pull, res.confirm].filter((p): p is PullSummary => !!p);
    if (got.some((p) => p.newToLog > 0)) kickUploads(cfg, log);
    else if (got.some((p) => p.newQsls > 0)) kickClublog(cfg, log);
  }
  if (failed) throw failed;
  return { ...res!, ...(rest.qrz ? { qrz: rest.qrz } : {}), ...(rest.clublog ? { clublog: rest.clublog } : {}), ...(rest.hamqth ? { hamqth: rest.hamqth } : {}), ...(rest.wrl ? { wrl: rest.wrl } : {}) };
}

async function lotwSync(cfg: Config, log: Log, opts: { upload?: boolean; fetchImpl?: typeof fetch; qrz?: boolean; auto?: boolean }): Promise<SyncSummary> {
  try {
    // the nightly run: what had its tries since the last one has them again
    let auto = opts.auto;
    if (opts.qrz) { await writable(log); auto = !firstOfSlot(cfg, log); }
    const first = await pull(cfg, log, opts.fetchImpl);
    let uploads: UploadSummary[] = [];
    let confirm: PullSummary | undefined;
    const canUpload = opts.upload !== false && Boolean(cfg.tqsl.keyPassword);
    if (canUpload) {
      uploads = await upload(cfg, log, { fetchImpl: opts.fetchImpl, auto });
      // LoTW takes a little while to process an upload; tomorrow's pull will see anything this one misses.
      if (uploads.some((u) => u.sent)) {
        await new Promise((r) => setTimeout(r, confirmDelayMs()));
        confirm = await pull(cfg, log, opts.fetchImpl);
      }
    }
    // Uploaded QSOs LoTW has not reported within 72 hours (LoTW lost them) go
    // back in the queue for the next run; the check stays failed for this run so the monitor sees it.
    const stuck = stuckUploads(log);
    if (stuck > 0) {
      const requeued = log.requeueStuck(STUCK_HOURS);
      log.event('check', false, `${stuck} uploaded QSOs still not in LoTW after ${STUCK_HOURS} hours; ${requeued} queued for upload again`);
    }
    const ok = uploads.every((u) => u.ok) && stuck === 0;
    return { pull: first, uploads, confirm, stuck, ok };
  } catch (e) {
    log.event('sync', false, (e as Error).message);
    throw e;
  }
}

/** A mobile profile's queued QSOs by where they were made: one TQSL location per grid, state and county. */
export function mobileGroups(log: Log, st: Station, rows: QsoRow[]): { loc: Station; rows: QsoRow[] }[] {
  const by = new Map<string, { loc: Station; rows: QsoRow[] }>();
  let missing = 0, noState = 0;
  for (const r of rows) {
    const f = Log.fullFields(r);
    const grid = (f.MY_GRIDSQUARE ?? '').trim();
    if (!/^[A-R]{2}\d{2}([A-X]{2})?$/i.test(grid)) { missing++; continue; }
    const state = (f.MY_STATE ?? '').trim().toUpperCase() || (/^[A-Z]{2},/i.test(f.MY_CNTY ?? '') ? f.MY_CNTY!.slice(0, 2).toUpperCase() : undefined);
    const county = (f.MY_CNTY ?? '').replace(/^[A-Z]{2},/i, '').trim() || undefined;
    // TQSL needs the state of a US location, and the CQ zone follows the state; without it the QSO waits.
    if (st.dxcc === 291 && !state) { noState++; continue; }
    const g = grid.slice(0, 4).toUpperCase() + grid.slice(4, 6).toLowerCase();
    const key = `${g}|${state ?? ''}|${county ?? ''}`;
    if (!by.has(key)) {
      const name = [st.tqslLocation ?? `${st.callsign} mobile`, g, state, county].filter(Boolean).join(' ');
      // CQ zone from the state (US zones follow state lines, so a grid alone cannot give it), ITU zone from the grid.
      const cqZone = (st.dxcc === 291 && state ? usCqZone(state) : undefined) ?? st.cqZone;
      const ituZone = (st.dxcc === 291 ? usItuZone(g) : undefined) ?? st.ituZone;
      by.set(key, { loc: { ...st, grid: g, state, county, cqZone, ituZone, tqslLocation: name }, rows: [] });
    }
    by.get(key)!.rows.push(r);
  }
  if (missing) log.event('upload', false, `${st.id}: ${missing} mobile QSOs have no MY_GRIDSQUARE and stay queued`);
  if (noState) log.event('upload', false, `${st.id}: ${noState} mobile QSOs have no MY_STATE (TQSL needs the state of a US location) and stay queued`);
  return [...by.values()];
}
