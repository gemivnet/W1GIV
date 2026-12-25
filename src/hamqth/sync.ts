// HamQTH sync: every QSO of every station profile goes to the HamQTH log of the profile's callsign, with the nightly run
// or by hand, never after each contact (the owner, 2026-12-19: HamQTH emails the log's owner about an uploaded file).
//
// As with Club Log, a run works out from the log itself what HamQTH should hold, so no edit path needs to remember it:
//   - a few changes (up to WHOLE_AT) go one at a time: a new QSO with POST, an edit or a new confirmation with PUT
//     naming the copy as it is there, a QSO that left (deleted, busted, unassigned) with DELETE.
//   - more than that go as one file with the whole log of the callsign (POST /log/uploads). HamQTH REPLACES its log
//     with that file and emails its owner the result, so it is used only for a log W1GIV itself filled: when a
//     callsign first comes up, GET /verify says whether HamQTH already holds a log of it. If it does, nothing is ever
//     replaced: QSOs are added one at a time, at most CAP a run (`w1giv hamqth sync --replace` overrules that).
//   - HamQTH keeps duplicates a file holds twice, so each key goes into the file once.
//   - the nightly run then asks whether the other station's HamQTH log has our QSOs (GET /verify, date and band): shown
//     on the QSO, never counted for awards. A call with no log there is not asked about again for RECHECK_DAYS.
//
// Polite: one request at a time, GAP_MS apart (HamQTH names no limit for the log), CHECKS questions a night. A refused
// login stops automatic runs until it changes (HamQTH locks a login after several wrong passwords); a 429 waits.

import { rollback } from '../dbsafe.js';
import { noStations, type Config, type Station } from '../config.js';
import { notGet, ownedFetch } from '../locks.js';
import { uploadProblem, Log } from '../db.js';
import type { AdifRecord } from '../adif.js';
import { gzipSync } from 'node:zlib';
import { cardOf, logRows, MASS_DELETE, offReason, type LogRow } from '../clublog/sync.js';
import { qrzAdif } from '../qrzlog/record.js';
import { Hamqth, HamqthError, loginId, type HamqthLogin } from './client.js';
import { asJson, hamqthFields, hamqthHash, keyFrom, keyOf, keyText } from './record.js';
import { gapMs } from '../gap.js';

/** Changes sent one at a time; more go as one file. */
export const WHOLE_AT = 200;
/** QSOs sent one at a time in a run when the log there may not be replaced. */
export const CAP = 1000;
export const GAP_MS = 1000;
/** QSOs asked about in the other stations' logs per nightly run. */
export const CHECKS = 300;
export const RECHECK_DAYS = 30;
/** How long HamQTH may take to import a file. */
const IMPORT_MS = 10 * 60_000;

export interface HamqthRun {
  ok: boolean; started: string; finished: string;
  uploaded: number; refused: number; left: number; deleted: number;
  /** The log went up as one file. */
  whole: boolean;
  /** Asked about in the other station's HamQTH log, and found there. */
  checked: number; matched: number;
  error?: string;
}

export interface RunOpts {
  fetchImpl?: typeof fetch;
  gapMs?: number;
  retryErrors?: boolean;
  allowDeletes?: boolean;
  /** Replace a log on HamQTH that W1GIV did not fill. */
  replace?: boolean;
  manual?: boolean;
  /** QSOs to ask about in the other stations' logs (default none; the nightly run passes CHECKS). */
  checks?: number;
  wholeAt?: number;
  now?: () => Date;
}

interface Prev { qso_id: number; call: string; key: string | null; hash: string; status: 'uploaded' | 'error'; uploaded_at: string | null; error: string | null; matched_at: string | null; checked_at: string | null }
interface Item { id: number; call: string; rec: AdifRecord; key: string; hash: string; prev?: Prev }
interface Plan { send: Item[]; problems: (Item & { why: string })[]; gone: Prev[]; current: Item[]; held: number }

const sleep = (ms: number) => (ms > 0 ? new Promise((r) => setTimeout(r, ms)) : Promise.resolve());

function item(cfg: Config, r: LogRow, prev?: Prev): Item {
  const st = cfg.stations.find((s) => s.id === r.station) as Station;
  const rec = hamqthFields(r, st.callsign, cardOf(r));
  return { id: r.id, call: st.callsign.toUpperCase(), rec, key: keyText(keyOf(rec)), hash: hamqthHash(rec), prev };
}

const isCurrent = (it: Item): boolean => it.prev?.hash === it.hash && it.prev.call === it.call;

/** What HamQTH should get, and what should come off it. */
export function plan(cfg: Config, log: Log, opts: { retryErrors?: boolean } = {}): Plan {
  const prev = new Map((log.db.prepare('SELECT * FROM hamqth_qsos').all() as unknown as Prev[]).map((p) => [p.qso_id, p]));
  const out: Plan = { send: [], problems: [], gone: [], current: [], held: 0 };
  for (const r of logRows(log)) {
    if (offReason(cfg, r)) continue;
    const p = prev.get(r.id), it = item(cfg, r, p);
    prev.delete(r.id);
    const bad = uploadProblem(Log.fullFields(r));
    if (bad) { if (isCurrent(it) && p!.status === 'error') out.held++; else out.problems.push({ ...it, why: bad }); continue; }
    if (isCurrent(it) && (p!.status === 'uploaded' || !opts.retryErrors)) out.current.push(it); else out.send.push(it);
  }
  out.gone = [...prev.values()];
  return out;
}

/** HamQTH refused this very login, and it has not changed since. */
const isRefused = (log: Log, l: HamqthLogin): boolean => { const was = log.getState('hamqth.refused'); return !!was && was === loginId(l); };

export async function hamqthSync(cfg: Config, log: Log, opts: RunOpts = {}): Promise<HamqthRun> {
  const login = cfg.hamqth;
  if (!login) throw new Error('HamQTH is not linked: set HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD');
  const now = opts.now ?? (() => new Date());
  const hold = log.getState('hamqth.hold_until');
  if (hold && Date.parse(hold) > now().getTime()) throw new Error(`HamQTH asked to wait: waiting until ${hold.slice(11, 16)} UTC`);
  if (!opts.manual && isRefused(log, login)) throw new Error('HamQTH refused the login earlier: correct it, or sync by hand to try it again');
  const none = noStations(cfg, log);
  if (none) throw new Error(none);
  if (!log.tryLock('hamqth')) throw new Error('another HamQTH sync is running (lock in the state table)');
  // logging in changes nothing there
  opts = { ...opts, fetchImpl: ownedFetch(log, 'hamqth', (url, init) => notGet(url, init) && !url.endsWith('/login'), opts.fetchImpl) };
  try { return await run(cfg, log, login, opts, now); } finally { log.unlock('hamqth'); }
}

async function run(cfg: Config, log: Log, login: HamqthLogin, opts: RunOpts, now: () => Date): Promise<HamqthRun> {
  const res: HamqthRun = { ok: true, started: now().toISOString(), finished: '', uploaded: 0, refused: 0, left: 0, deleted: 0, whole: false, checked: 0, matched: 0 };
  const api = new Hamqth(login, opts.fetchImpl);
  const gap = opts.gapMs ?? gapMs(GAP_MS);
  let requests = 0;
  const call = async <T,>(method: 'GET' | 'POST' | 'PUT' | 'DELETE', path: string, body?: unknown, auth = true): Promise<T> => {
    if (requests++ > 0) await sleep(gap);
    return api.request<T>(method, path, body, auth);
  };
  /** The request, or the HTTP status when it is one of these (an answer about this QSO, not a failure of the run). */
  const ask = async (statuses: number[], ...a: Parameters<typeof call>): Promise<{ status: number; why: string }> => {
    try { await call(...a); return { status: 200, why: '' }; } catch (e) {
      if (e instanceof HamqthError && statuses.includes(e.status)) return { status: e.status, why: e.message.replace(/^HamQTH answered HTTP \d+: /, '') };
      throw e;
    }
  };
  const reasons = new Map<string, number>();
  const save = (it: Item, o: { key: string | null; error?: string }): void => {
    // another call, date, time, band or mode: what the other log was asked no longer holds
    const same = it.prev?.key === it.key && it.prev.call === it.call, at = now().toISOString();
    // marked only as it was read: another run may have written this row meanwhile
    const cur = log.db.prepare('SELECT call, key, hash, status FROM hamqth_qsos WHERE qso_id = ?').get(it.id) as Pick<Prev, 'call' | 'key' | 'hash' | 'status'> | undefined;
    if (cur && (!it.prev || cur.call !== it.prev.call || cur.key !== it.prev.key || cur.hash !== it.prev.hash || cur.status !== it.prev.status)) return;
    log.db.prepare(`INSERT INTO hamqth_qsos (qso_id, call, key, hash, status, uploaded_at, error, matched_at, checked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(qso_id) DO UPDATE SET call = excluded.call, key = excluded.key, hash = excluded.hash, status = excluded.status,
      uploaded_at = excluded.uploaded_at, error = excluded.error, matched_at = excluded.matched_at, checked_at = excluded.checked_at`)
      .run(it.id, it.call, o.key, it.hash, o.error ? 'error' : 'uploaded', o.error ? it.prev?.uploaded_at ?? null : at, o.error ?? null, same ? it.prev!.matched_at : null, same ? it.prev!.checked_at : null);
    if (o.error) { res.refused++; reasons.set(o.error, (reasons.get(o.error) ?? 0) + 1); } else res.uploaded++;
  };
  /** Another QSO here that is the same copy there. */
  const twin = (own: string, key: string, id: number): boolean =>
    !!log.db.prepare("SELECT 1 FROM hamqth_qsos WHERE call = ? AND key = ? AND qso_id <> ? AND status = 'uploaded'").get(own, key, id);
  const takeOff = async (own: string, key: string, id: number): Promise<void> => {
    if (twin(own, key, id)) return;
    await ask([404], 'DELETE', `/log/qso?${new URLSearchParams({ ...keyFrom(key), callsign: own })}`);
    res.deleted++;
  };

  const sendOne = async (it: Item): Promise<void> => {
    const old = it.prev?.key ?? null, put = (original: string) => ask([404, 409, 422], 'PUT', '/log/qso', { callsign: it.call, original: keyFrom(original), qso: asJson(it.rec) });
    if (old && it.prev!.call !== it.call) await takeOff(it.prev!.call, old, it.id);
    let there = old && it.prev!.call === it.call && !twin(it.call, old, it.id) ? old : null;
    let r = there ? await put(there) : { status: 404, why: '' };
    if (r.status === 409) { await takeOff(it.call, there!, it.id); there = null; r = { status: 404, why: '' }; }
    if (r.status === 404) {
      there = null;
      r = await ask([409, 422], 'POST', '/log/qso', { callsign: it.call, qso: asJson(it.rec) });
      // in the log there already: brought up to date
      if (r.status === 409) r = await put(it.key);
    }
    if (r.status === 200) save(it, { key: it.key }); else save(it, { key: there, error: r.why || `HamQTH answered HTTP ${r.status}` });
  };

  const sendWhole = async (own: string, items: Item[], gone: Prev[]): Promise<void> => {
    const byKey = new Map<string, Item>();
    for (const it of items) if (!byKey.has(it.key)) byKey.set(it.key, it);
    const adif = `W1GIV log of ${own}\n<ADIF_VER:5>3.1.4 <PROGRAMID:5>W1GIV <EOH>\n${[...byKey.values()].map((it) => qrzAdif(it.rec)).join('\n')}\n`;
    const form = new FormData();
    form.set('callsign', own);
    form.set('file', new Blob([gzipSync(adif)], { type: 'application/gzip' }), 'w1giv.adi.gz');
    const up = await call<{ id: number }>('POST', '/log/uploads', form);
    log.setState(`hamqth.${own}.log`, 'ours');
    interface Import { status: string; error?: string | null; rejected?: { total: number; records: { message: string; record: string }[] } }
    let st: Import;
    const until = Date.now() + IMPORT_MS;
    do {
      if (Date.now() > until) throw new Error('HamQTH is still importing the log: the next run sends it again');
      await sleep(gap * 2);
      st = await call<Import>('GET', `/log/uploads/${up.id}`);
    } while (st.status !== 'done' && st.status !== 'failed');
    if (st.status === 'failed') throw new Error(`HamQTH could not import the log: ${st.error ?? 'no reason given'}`);
    // "CALL=K1ABC QSO_DATE=20250301 TIME_ON=1500 BAND=20M MODE=CW": without the mode, which may be the submode here
    const short = (k: string) => k.split('|').slice(0, 4).join('|');
    const bad = new Map<string, string>();
    for (const x of st.rejected?.records ?? []) {
      const f = (n: string) => new RegExp(`(?:^| )${n}=(\\S+)`).exec(x.record)?.[1] ?? '';
      bad.set([f('CALL'), f('QSO_DATE'), f('TIME_ON').slice(0, 4), f('BAND')].join('|').toUpperCase(), x.message);
    }
    let placed = 0;
    log.db.exec('BEGIN');
    try {
      for (const it of items) {
        const why = bad.get(short(it.key).toUpperCase());
        if (why) placed++;
        save(it, why ? { key: null, error: why } : { key: it.key });
      }
      for (const g of gone) { log.db.prepare('DELETE FROM hamqth_qsos WHERE qso_id = ?').run(g.qso_id); if (g.key) res.deleted++; }
      log.db.exec('COMMIT');
    } catch (e) { rollback(log.db); throw e; }
    res.whole = true;
    const lost = (st.rejected?.total ?? 0) - placed;
    if (lost > 0) { res.ok = false; res.error = `HamQTH refused ${lost} more QSOs it did not name`; }
  };

  const notes: string[] = [];
  try {
    const p = plan(cfg, log, opts);
    res.left = p.send.length;
    const many = Math.max(MASS_DELETE, Math.ceil(p.current.length * 0.05));
    const hold = p.gone.length > many && !opts.allowDeletes;
    if (hold) notes.push(`${p.gone.length} QSOs left the log since the last run; nothing was taken off HamQTH. If that is right, run w1giv hamqth sync --allow-deletes`);
    for (const it of p.problems) {
      if (it.prev?.key) await takeOff(it.prev.call, it.prev.key, it.id);
      save(it, { key: null, error: `Not sent: ${it.why}` });
    }
    // a QSO whose station changed callsign comes off the old one's log, so that callsign is looked at too
    const calls = new Set([...p.send.map((i) => i.call), ...(hold ? [] : p.gone.map((g) => g.call)), ...(opts.replace ? p.current.map((i) => i.call) : [])]);
    for (const own of calls) {
      const send = p.send.filter((i) => i.call === own), gone = hold ? [] : p.gone.filter((g) => g.call === own);
      try {
        const state = `hamqth.${own}.log`;
        if (!log.getState(state)) {
          const v = await call<{ log?: boolean }>('GET', `/verify?${new URLSearchParams({ mycall: own, hiscall: own, date: now().toISOString().slice(0, 10), band: '20M' })}`, undefined, false);
          log.setState(state, v.log === false ? 'ours' : 'theirs');
        }
        const mayReplace = !hold && (opts.replace || log.getState(state) === 'ours');
        if (mayReplace && (opts.replace || send.length + gone.length > (opts.wholeAt ?? WHOLE_AT))) {
          // a QSO still on another callsign's log comes off that one first
          for (const it of send) if (it.prev?.key && it.prev.call !== own) await takeOff(it.prev.call, it.prev.key, it.id);
          const refused = (i: Item) => i.prev?.status === 'error';
          const keep = p.current.filter((i) => i.call === own && !refused(i));
          const before = res.uploaded;
          await sendWhole(own, [...send, ...keep], gone);
          res.uploaded = Math.max(before, res.uploaded - keep.length);
          res.left -= send.length;
          continue;
        }
        for (const g of gone) {
          if (g.key) await takeOff(g.call, g.key, g.qso_id);
          log.db.prepare('DELETE FROM hamqth_qsos WHERE qso_id = ?').run(g.qso_id);
        }
        for (const it of send.slice(0, CAP)) { await sendOne(it); res.left--; }
      } catch (e) {
        // not a callsign this login manages: said, and the other callsigns go on
        if (e instanceof HamqthError && e.status === 403) { notes.push(`${own}: ${e.message}`); continue; }
        throw e;
      }
    }
    if (requests > 0) log.setState('hamqth.refused', '');
    if (opts.checks) await check(log, opts.checks, call, res, now);
  } catch (e) {
    notes.push(api.redact((e as Error).message));
    if (e instanceof HamqthError && e.status === 401) log.setState('hamqth.refused', loginId(login));
    if (e instanceof HamqthError && e.status === 429) log.setState('hamqth.hold_until', new Date(now().getTime() + (e.retryAfterS ?? 300) * 1000).toISOString());
  }
  if (notes.length) { res.ok = false; res.error = [res.error, ...notes].filter(Boolean).join('; '); }
  res.finished = now().toISOString();
  if (reasons.size) log.event('hamqth', false, `HamQTH: ${res.refused} QSOs refused`, { reasons: Object.fromEntries(reasons) });
  log.event('hamqth', res.ok && res.refused === 0, `HamQTH: ${res.uploaded} uploaded${res.whole ? ' (whole log)' : ''}, ${res.refused} refused, ${res.left} left, ${res.deleted} deleted, ${res.matched} of ${res.checked} found in the other log${res.error ? `; stopped: ${res.error}` : ''}`, res);
  log.setState('hamqth.last', JSON.stringify(res));
  return res;
}

/** Ask whether the other stations' HamQTH logs have our QSOs, newest first. */
async function check(log: Log, limit: number, call: <T>(m: 'GET', p: string, b?: unknown, auth?: boolean) => Promise<T>, res: HamqthRun, now: () => Date): Promise<void> {
  const at = now().toISOString(), old = new Date(now().getTime() - RECHECK_DAYS * 86_400_000).toISOString();
  const rows = log.db.prepare(`SELECT h.qso_id, h.call, h.key FROM hamqth_qsos h JOIN qsos q ON q.id = h.qso_id
    WHERE h.status = 'uploaded' AND h.matched_at IS NULL AND (h.checked_at IS NULL OR h.checked_at < ?) ORDER BY h.checked_at IS NOT NULL, q.ts DESC`).all(old) as { qso_id: number; call: string; key: string }[];
  const without = new Set((log.db.prepare('SELECT call FROM hamqth_nolog WHERE at >= ?').all(old) as { call: string }[]).map((r) => r.call));
  for (const r of rows) {
    if (res.checked >= limit) return;
    const k = keyFrom(r.key);
    if (without.has(k.call)) continue;
    const date = k.qso_date.replace(/^(\d{4})(\d\d)(\d\d)$/, '$1-$2-$3');
    const v = await call<{ log?: boolean; found?: boolean }>('GET', `/verify?${new URLSearchParams({ mycall: r.call, hiscall: k.call, date, band: k.band })}`, undefined, false);
    res.checked++;
    if (v.log === false) { without.add(k.call); log.db.prepare('INSERT INTO hamqth_nolog (call, at) VALUES (?, ?) ON CONFLICT(call) DO UPDATE SET at = excluded.at').run(k.call, at); continue; }
    log.db.prepare('UPDATE hamqth_qsos SET checked_at = ?, matched_at = ? WHERE qso_id = ?').run(at, v.found ? at : null, r.qso_id);
    if (v.found) res.matched++;
  }
}

export interface HamqthQso {
  linked: boolean;
  /** uploaded, new (not sent yet), changed (goes again), error (refused), skip (never sent). */
  status: 'uploaded' | 'new' | 'changed' | 'error' | 'skip';
  uploadedAt?: string; matchedAt?: string; error?: string; why?: string;
}

/** The HamQTH state of a page of QSOs (the Logbook list), read in one go. */
export function hamqthForRows(cfg: Config, log: Log, ids: number[]): Map<number, HamqthQso> {
  const out = new Map<number, HamqthQso>();
  if (!ids.length) return out;
  const prev = new Map((log.db.prepare(`SELECT * FROM hamqth_qsos WHERE qso_id IN (${ids.map(() => '?').join(',')})`).all(...ids) as unknown as Prev[]).map((p) => [p.qso_id, p]));
  for (const r of logRows(log, ids)) {
    const p = prev.get(r.id), off = offReason(cfg, r);
    const base = { linked: !!cfg.hamqth, uploadedAt: p?.uploaded_at ?? undefined, matchedAt: p?.matched_at ?? undefined, error: p?.error ?? undefined };
    out.set(r.id, off ? { ...base, status: 'skip', why: off } : { ...base, status: !p ? 'new' : isCurrent(item(cfg, r, p)) ? p.status : 'changed' });
  }
  return out;
}

/** GET /api/hamqth and `w1giv hamqth status`: never the key or the password. */
export function hamqthStatus(cfg: Config, log: Log, running = false) {
  const l = cfg.hamqth, last = log.getState('hamqth.last'), hold = log.getState('hamqth.hold_until');
  const out = {
    linked: !!l, login: l ? (l.key ? `API key …${l.key.slice(-4)}` : l.username!.toUpperCase()) : null, running,
    calls: [...new Set(cfg.stations.map((s) => s.callsign.toUpperCase()))],
    lastRun: last ? JSON.parse(last) as HamqthRun : null,
    counts: { total: 0, uploaded: 0, waiting: 0, error: 0, matched: 0 },
    holdUntil: hold && Date.parse(hold) > Date.now() ? hold : null,
    loginRefused: !!l && isRefused(log, l),
  };
  if (!l) return out;
  const p = plan(cfg, log);
  const n = (where: string) => (log.db.prepare(`SELECT COUNT(*) n FROM hamqth_qsos WHERE ${where}`).get() as { n: number }).n;
  out.counts = { total: p.current.length + p.send.length + p.problems.length + p.held, uploaded: n("status = 'uploaded'"), waiting: p.send.length, error: n("status = 'error'"), matched: n('matched_at IS NOT NULL') };
  return out;
}
