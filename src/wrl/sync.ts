// World Radio League sync: every QSO of every station profile goes to one logbook of the account, each with its own
// station callsign and grid, with the nightly run or by hand, never after each contact.
//
// As with Club Log and HamQTH, a run works out from the log itself what should be there (wrl_qsos keeps the contact as it
// was last sent, and its id there):
//   - a new QSO goes with POST /v1/contacts, an edit with PATCH (only what changed), a QSO that left (deleted, busted,
//     unassigned) with DELETE. More than FILE_AT new ones, and those without a frequency (which POST insists on), go as
//     one ADIF file (POST /v1/imports, PUT the file, poll); the log there is then listed to learn their ids.
//   - nothing there is ever replaced. World Radio League refuses a QSO it already holds (same calls, band and mode within
//     15 minutes) and names the copy, so sending twice never stores twice and a run cut short is simply run again.
//   - it confirms contacts between its members, but its API does not say which, so nothing is shown as confirmed.

import { rollback } from '../dbsafe.js';
import { noStations, type Config, type Station } from '../config.js';
import { uploadProblem, Log } from '../db.js';
import { logRows, MASS_DELETE, offReason, type LogRow } from '../clublog/sync.js';
import { qrzAdif } from '../qrzlog/record.js';
import { keyId, Wrl, WrlError, type Reply } from './client.js';
import { metres, wrlAdif, wrlChanges, wrlContact, type WrlContact } from './record.js';

/** New QSOs sent one at a time; more go as one file. */
export const FILE_AT = 200;
/** Edits and single QSOs a run (5,000 writes a day are allowed, shared with the account's other programs). */
export const CAP = 1000;
/** QSOs in one file (10 MB at most; the rest waits for the next run). */
const FILE_MAX = 20_000;
/** Apart: 60 writes and 120 reads a minute are allowed. */
export const WRITE_MS = 1100, READ_MS = 600;
const IMPORT_MS = 45 * 60_000;
const PROGRAM = 'W1GIV';

export interface WrlRun {
  ok: boolean; started: string; finished: string;
  uploaded: number; refused: number; left: number; deleted: number;
  /** New QSOs went up as one file. */
  file: boolean;
  error?: string;
}

export interface RunOpts {
  fetchImpl?: typeof fetch;
  gapMs?: number;
  retryErrors?: boolean;
  allowDeletes?: boolean;
  manual?: boolean;
  fileAt?: number;
  now?: () => Date;
}

interface Prev { qso_id: number; wrl_id: string | null; sent: string; status: 'uploaded' | 'error'; uploaded_at: string | null; error: string | null }
interface Item { id: number; c: WrlContact; sent: string; prev?: Prev }
interface Plan { send: Item[]; problems: (Item & { why: string })[]; gone: Prev[]; current: Item[]; held: number }
interface Listed { id: string; call: string; stationCallsign: string | null; timestamp: string; band: number | null; mode: string | null }
interface Book { id: string; isLocked: boolean | null }

const sleep = (ms: number) => (ms > 0 ? new Promise((r) => setTimeout(r, ms)) : Promise.resolve());

function item(cfg: Config, r: LogRow, prev?: Prev): Item {
  const c = wrlContact(r, (cfg.stations.find((s) => s.id === r.station) as Station).callsign);
  return { id: r.id, c, sent: JSON.stringify(c), prev };
}

/** What World Radio League should get, and what should come off it. */
export function plan(cfg: Config, log: Log, opts: { retryErrors?: boolean } = {}): Plan {
  const prev = new Map((log.db.prepare('SELECT * FROM wrl_qsos').all() as unknown as Prev[]).map((p) => [p.qso_id, p]));
  const out: Plan = { send: [], problems: [], gone: [], current: [], held: 0 };
  for (const r of logRows(log)) {
    if (offReason(cfg, r)) continue;
    const p = prev.get(r.id), it = item(cfg, r, p), same = p?.sent === it.sent;
    prev.delete(r.id);
    const bad = uploadProblem(Log.fullFields(r));
    if (bad) { if (same && p!.status === 'error') out.held++; else out.problems.push({ ...it, why: bad }); } else if (same && (p!.status === 'uploaded' || !opts.retryErrors)) out.current.push(it);
    else out.send.push(it);
  }
  out.gone = [...prev.values()];
  return out;
}

/** World Radio League refused this very key, and it has not changed since. */
const isRefused = (log: Log, key: string): boolean => { const was = log.getState('wrl.refused'); return !!was && was === keyId(key); };

export async function wrlSync(cfg: Config, log: Log, opts: RunOpts = {}): Promise<WrlRun> {
  const key = cfg.wrlKey;
  if (!key) throw new Error('World Radio League is not linked: set WRL_API_KEY');
  const now = opts.now ?? (() => new Date());
  const hold = log.getState('wrl.hold_until');
  if (hold && Date.parse(hold) > now().getTime()) throw new Error(`World Radio League asked to wait: waiting until ${hold.slice(11, 16)} UTC`);
  if (!opts.manual && isRefused(log, key)) throw new Error('World Radio League refused the API key earlier: correct it, or sync by hand to try it again');
  const none = noStations(cfg, log);
  if (none) throw new Error(none);
  if (!log.tryLock('wrl')) throw new Error('another World Radio League sync is running (lock in the state table)');
  try { return await run(cfg, log, key, opts, now); } finally { log.unlock('wrl'); }
}

async function run(cfg: Config, log: Log, key: string, opts: RunOpts, now: () => Date): Promise<WrlRun> {
  const res: WrlRun = { ok: true, started: now().toISOString(), finished: '', uploaded: 0, refused: 0, left: 0, deleted: 0, file: false };
  const api = new Wrl(key, opts.fetchImpl);
  let requests = 0;
  const call = async <T,>(method: 'GET' | 'POST' | 'PATCH' | 'DELETE', path: string, body?: unknown): Promise<Reply<T>> => {
    for (let tries = 0; ; tries++) {
      if (requests++ > 0) await sleep(opts.gapMs ?? (method === 'GET' ? READ_MS : WRITE_MS));
      try { return await api.request<T>(method, path, body); } catch (e) {
        // the minute's budget, shared with the account's other programs: wait it out; a spent day ends the run
        if (!(e instanceof WrlError) || e.status !== 429 || (e.retryAfterS ?? 999) > 90 || tries >= 2) throw e;
        await sleep(opts.gapMs ?? e.retryAfterS! * 1000);
      }
    }
  };
  const all = async <T,>(path: string): Promise<T[]> => {
    const out: T[] = [];
    for (let cursor: string | null | undefined = ''; cursor !== null && cursor !== undefined;) {
      const r: Reply<T[]> = await call<T[]>('GET', `${path}${path.includes('?') ? '&' : '?'}limit=100${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      out.push(...r.data);
      cursor = r.meta?.nextCursor;
    }
    return out;
  };

  const reasons = new Map<string, number>();
  const save = (it: Item, o: { id: string | null; error?: string }): void => {
    log.db.prepare(`INSERT INTO wrl_qsos (qso_id, wrl_id, sent, status, uploaded_at, error) VALUES (?, ?, ?, ?, ?, ?)
      ON CONFLICT(qso_id) DO UPDATE SET wrl_id = excluded.wrl_id, sent = excluded.sent, status = excluded.status, uploaded_at = excluded.uploaded_at, error = excluded.error`)
      .run(it.id, o.id, it.sent, o.error ? 'error' : 'uploaded', o.error ? it.prev?.uploaded_at ?? null : now().toISOString(), o.error ?? null);
    if (o.error) { res.refused++; reasons.set(o.error, (reasons.get(o.error) ?? 0) + 1); } else res.uploaded++;
  };
  /** Another QSO here that is the same copy there (two within 15 minutes are one contact for them). */
  const twin = (wrlId: string, id: number): boolean => !!log.db.prepare('SELECT 1 FROM wrl_qsos WHERE wrl_id = ? AND qso_id <> ?').get(wrlId, id);
  const takeOff = async (wrlId: string, id: number): Promise<void> => {
    if (twin(wrlId, id)) return;
    try { await call('DELETE', `/v1/contacts/${wrlId}`); } catch (e) { if (!(e instanceof WrlError) || e.status !== 404) throw e; }
    res.deleted++;
  };
  /** An answer about this one QSO, not a failure of the run. */
  const about = (e: unknown): e is WrlError => e instanceof WrlError && (e.status === 400 || e.status === 422) && e.code !== 'LOGBOOK_REQUIRED';
  const why = (e: WrlError) => e.message.replace(/^World Radio League answered HTTP \d+: /, '');

  const sendOne = async (it: Item, book: string): Promise<void> => {
    const old = it.prev?.wrl_id && !twin(it.prev.wrl_id, it.id) ? it.prev.wrl_id : null;
    if (old) {
      // refused last time: what is there now is not known, so the whole contact goes
      const change = it.prev!.status === 'error' ? { ...it.c } : wrlChanges(JSON.parse(it.prev!.sent) as WrlContact, it.c);
      try { await call('PATCH', `/v1/contacts/${old}`, change); save(it, { id: old }); return; } catch (e) {
        if (about(e)) { save(it, { id: old, error: why(e) }); return; }
        if (!(e instanceof WrlError) || e.status !== 404) throw e; // 404: deleted there, so it goes again as a new one
      }
    }
    try { save(it, { id: (await call<{ id: string }>('POST', '/v1/contacts', { programId: PROGRAM, logbookId: book, ...it.c })).data.id }); } catch (e) {
      if (e instanceof WrlError && e.code === 'DUPLICATE_CONTACT' && e.existing) save(it, { id: e.existing });
      else if (about(e)) save(it, { id: null, error: why(e) });
      else throw e;
    }
  };

  const sendFile = async (items: Item[], book: string): Promise<void> => {
    const start = (await call<{ id: string; upload: { url: string } }>('POST', '/v1/imports', { programId: PROGRAM, logbookId: book })).data;
    await api.putFile(start.upload.url, `W1GIV log\n<ADIF_VER:5>3.1.4 <PROGRAMID:5>W1GIV <EOH>\n${items.map((i) => qrzAdif(wrlAdif(i.c))).join('\n')}\n`);
    interface Import { status: string; errorCode?: string | null }
    let st: Import;
    const until = Date.now() + IMPORT_MS;
    do {
      if (Date.now() > until) throw new Error('World Radio League is still importing the log: the next run looks again');
      await sleep(opts.gapMs ?? 5000);
      st = (await call<Import>('GET', `/v1/imports/${start.id}`)).data;
    } while (['awaiting_upload', 'uploaded', 'queued', 'processing'].includes(st.status));
    const done = st.status.startsWith('complete');
    if (!done && st.status !== 'failed') throw new Error(`World Radio League did not import the log: ${st.errorCode ?? st.status}`);
    // what is there now, by call, so each QSO gets its id; a duplicate it skipped is the copy within 15 minutes
    const there = new Map<string, Listed[]>();
    for (const l of await all<Listed>('/v1/contacts')) there.set(l.call.toUpperCase(), [...(there.get(l.call.toUpperCase()) ?? []), l]);
    let missing = 0;
    log.db.exec('BEGIN');
    try {
      for (const it of items) {
        const t = Date.parse(it.c.timestamp), off = (l: Listed) => Math.abs(Date.parse(l.timestamp) - t);
        const hit = (there.get(it.c.call) ?? [])
          .filter((l) => (l.stationCallsign ?? it.c.stationCallsign).toUpperCase() === it.c.stationCallsign && (l.band === null || Math.abs(l.band - metres(it.c.band)) < 0.001) && off(l) <= 15 * 60_000)
          .sort((a, b) => off(a) - off(b) || Number(b.mode?.toUpperCase() === it.c.mode) - Number(a.mode?.toUpperCase() === it.c.mode))[0];
        if (hit) save(it, { id: hit.id });
        else if (done) save(it, { id: null, error: 'Not in the log there after the import' });
        else missing++;
      }
      log.db.exec('COMMIT');
    } catch (e) { rollback(log.db); throw e; }
    res.file = true;
    res.left -= items.length - missing;
    if (!done) throw new Error(`World Radio League stopped the import: ${st.errorCode ?? 'no reason given'}`);
  };

  /** The logbook everything goes to: the one used before, the account's default, its only one, or a new one. */
  const logbook = async (): Promise<string> => {
    const books = await all<Book>('/v1/logbooks'), open = books.filter((b) => !b.isLocked), was = log.getState('wrl.logbook');
    if (was && open.some((b) => b.id === was)) return was;
    const standard = (await call<{ defaultLogbook?: { logbookId: string | null } }>('GET', '/v1/me')).data.defaultLogbook?.logbookId;
    let id = open.find((b) => b.id === standard)?.id ?? (open.length === 1 ? open[0].id : undefined);
    if (!id && open.length) throw new Error('the account has several logbooks: choose the default one on World Radio League under Integrations, Developer API');
    if (!id) {
      const own = cfg.stations.find((s) => !s.archive) ?? cfg.stations[0];
      id = (await call<Book>('POST', '/v1/logbooks', { name: own.callsign.toUpperCase(), defaultCallSign: own.callsign.toUpperCase(), description: 'Uploaded by W1GIV' })).data.id;
    }
    // the logbook used before was deleted there, and its contacts with it: everything goes again
    if (was && !books.some((b) => b.id === was)) log.db.exec('DELETE FROM wrl_qsos');
    log.setState('wrl.logbook', id);
    return id;
  };

  const notes: string[] = [];
  try {
    let p = plan(cfg, log, opts);
    if (p.send.length || p.gone.length) {
      res.left = p.send.length;
      const book = await logbook();
      p = plan(cfg, log, opts);
      res.left = p.send.length;
      const hold = p.gone.length > Math.max(MASS_DELETE, Math.ceil(p.current.length * 0.05)) && !opts.allowDeletes;
      if (hold) notes.push(`${p.gone.length} QSOs left the log since the last run; nothing was taken off World Radio League. If that is right, run w1giv wrl sync --allow-deletes`);
      for (const g of hold ? [] : p.gone) {
        if (g.wrl_id) await takeOff(g.wrl_id, g.qso_id);
        log.db.prepare('DELETE FROM wrl_qsos WHERE qso_id = ?').run(g.qso_id);
      }
      const fresh = p.send.filter((i) => !i.prev?.wrl_id), many = fresh.length > (opts.fileAt ?? FILE_AT);
      const inFile = fresh.filter((i) => many || i.c.freq === undefined).slice(0, FILE_MAX), single = p.send.filter((i) => i.prev?.wrl_id || (!many && i.c.freq !== undefined));
      if (inFile.length) await sendFile(inFile, book);
      for (const it of single.slice(0, CAP)) { await sendOne(it, book); res.left--; }
    }
    for (const it of p.problems) {
      if (it.prev?.wrl_id) await takeOff(it.prev.wrl_id, it.id);
      save(it, { id: null, error: `Not sent: ${it.why}` });
    }
    if (requests > 0) log.setState('wrl.refused', '');
  } catch (e) {
    notes.push(api.redact((e as Error).message));
    if (e instanceof WrlError && e.status === 401) log.setState('wrl.refused', keyId(key));
    if (e instanceof WrlError && e.status === 429) log.setState('wrl.hold_until', new Date(now().getTime() + (e.retryAfterS ?? 300) * 1000).toISOString());
  }
  if (notes.length) { res.ok = false; res.error = notes.join('; '); }
  res.finished = now().toISOString();
  if (reasons.size) log.event('wrl', false, `World Radio League: ${res.refused} QSOs refused`, { reasons: Object.fromEntries(reasons) });
  log.event('wrl', res.ok && res.refused === 0, `World Radio League: ${res.uploaded} uploaded${res.file ? ' (as a file)' : ''}, ${res.refused} refused, ${res.left} left, ${res.deleted} deleted${res.error ? `; stopped: ${res.error}` : ''}`, res);
  log.setState('wrl.last', JSON.stringify(res));
  return res;
}

export interface WrlQso {
  linked: boolean;
  /** uploaded, new (not sent yet), changed (goes again), error (refused), skip (never sent). */
  status: 'uploaded' | 'new' | 'changed' | 'error' | 'skip';
  uploadedAt?: string; error?: string; why?: string;
}

/** The World Radio League state of a page of QSOs (the Logbook list), read in one go. */
export function wrlForRows(cfg: Config, log: Log, ids: number[]): Map<number, WrlQso> {
  const out = new Map<number, WrlQso>();
  if (!ids.length) return out;
  const prev = new Map((log.db.prepare(`SELECT * FROM wrl_qsos WHERE qso_id IN (${ids.map(() => '?').join(',')})`).all(...ids) as unknown as Prev[]).map((p) => [p.qso_id, p]));
  for (const r of logRows(log, ids)) {
    const p = prev.get(r.id), off = offReason(cfg, r);
    const base = { linked: !!cfg.wrlKey, uploadedAt: p?.uploaded_at ?? undefined, error: p?.error ?? undefined };
    out.set(r.id, off ? { ...base, status: 'skip', why: off } : { ...base, status: !p ? 'new' : item(cfg, r, p).sent === p.sent ? p.status : 'changed' });
  }
  return out;
}

/** GET /api/wrl and `w1giv wrl status`: never the key. */
export function wrlStatus(cfg: Config, log: Log, running = false) {
  const last = log.getState('wrl.last'), hold = log.getState('wrl.hold_until');
  const out = {
    linked: !!cfg.wrlKey, running, lastRun: last ? JSON.parse(last) as WrlRun : null,
    counts: { total: 0, uploaded: 0, waiting: 0, error: 0 },
    holdUntil: hold && Date.parse(hold) > Date.now() ? hold : null,
    keyRefused: !!cfg.wrlKey && isRefused(log, cfg.wrlKey),
  };
  if (!cfg.wrlKey) return out;
  const p = plan(cfg, log), n = (s: string) => (log.db.prepare('SELECT COUNT(*) n FROM wrl_qsos WHERE status = ?').get(s) as { n: number }).n;
  out.counts = { total: p.current.length + p.send.length + p.problems.length + p.held, uploaded: n('uploaded'), waiting: p.send.length, error: n('error') };
  return out;
}
