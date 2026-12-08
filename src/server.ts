// HTTP API for front ends (and anything else on the LAN) plus the nightly scheduler.
//
//   GET  /healthz                    liveness
//   GET  /api/status                 per-station counts, certificate state, last sync, recent events
//   GET  /api/stations               station profiles
//   GET  /api/qsos                   QSOs as JSON. ?station= &since= &until= &call= &lotw= &limit= &offset=
//   GET  /api/qsos.adi               same filters, as ADIF
//   GET  /api/qsos/:id               one QSO with every field
//   POST /api/qsos                   log QSOs: a JSON object or array of ADIF fields, or an ADIF body
//   POST /api/sync                   run the LoTW sync now (?upload=false to only pull)
//
// No login: it binds to the LAN/docker bridge only.

import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { awards, contests, serveStatic } from './extras.js';
import { FEATURES } from './features/index.js';
import { Reply, type Ctx } from './features/types.js';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import type { Config } from './config.js';
import { Log, type QsoFilter, type QsoRow } from './db.js';
import { writeAdif, type AdifRecord } from './adif.js';
import { importAdifText } from './importer.js';
import { parseAdif } from './adif.js';
import { assignStation, UNASSIGNED } from './stations.js';
import { sync } from './sync.js';
import { listCertificates, type CertInfo } from './lotw/tqsl.js';
import { processInbox } from './inbox.js';

export function qsoJson(r: QsoRow) {
  return {
    id: r.id, station: r.station, call: r.call, band: r.band, mode: r.mode, submode: r.submode || undefined,
    time: r.ts, freq: r.freq ?? undefined, source: r.source,
    lotw: { status: r.lotw_status, uploadedAt: r.lotw_uploaded_at ?? undefined, confirmed: r.lotw_qsl === 1, confirmedOn: r.lotw_qsl_date ?? undefined },
    fields: Log.fullFields(r),
  };
}

export async function statusReport(cfg: Config, log: Log) {
  let certificates: CertInfo[] | { error: string };
  try { certificates = await listCertificates(cfg); } catch (e) { certificates = { error: (e as Error).message }; }
  return {
    stations: log.summary().map((s) => ({ ...s, name: log.station(s.station)?.name ?? s.station })),
    certificates,
    watermarks: { qsos: log.getState('lotw.qsos.since') ?? null, qsls: log.getState('lotw.qsls.since') ?? null },
    lastSync: log.getState('sync.last') ? JSON.parse(log.getState('sync.last')!) : null,
    events: log.events(20),
  };
}

let running: Promise<unknown> | null = null;

/** Run one sync at a time; record the result and ping the heartbeat monitor. */
export async function runSync(cfg: Config, log: Log, opts: { upload?: boolean } = {}) {
  if (running) throw new Error('a sync is already running');
  return withLock(log, 'sync', () => runSyncLocked(cfg, log, opts));
}

/** Hold the database-wide lock around fn, so a CLI run and the server never sync or upload at once. */
export async function withLock<T>(log: Log, name: string, fn: () => Promise<T>): Promise<T> {
  if (!log.tryLock(name)) throw new Error(`another ${name} is running (lock in the state table)`);
  try { return await fn(); } finally { log.unlock(name); }
}

async function runSyncLocked(cfg: Config, log: Log, opts: { upload?: boolean }) {
  const started = new Date().toISOString();
  const p = sync(cfg, log, opts);
  running = p;
  try {
    const res = await p;
    log.setState('sync.last', JSON.stringify({ started, finished: new Date().toISOString(), ok: res.ok, result: res }));
    await heartbeat(cfg, res.ok, res.ok ? 'ok' : 'upload problem');
    return res;
  } catch (e) {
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
  try { await fetch(u, { signal: AbortSignal.timeout(15_000) }); } catch { /* monitor will notice the silence */ }
}

/** Milliseconds until the next HH:MM local time. */
export function msUntil(hhmm: string, now = new Date()): number {
  const [h, m] = hhmm.split(':').map(Number);
  // Pick the day first, then the time, so a DST jump on one day does not shift the next day's run.
  for (let add = 0; add <= 2; add++) {
    const next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + add, h!, m!, 0, 0);
    if (next > now) return next.getTime() - now.getTime();
  }
  return 24 * 3600 * 1000;
}

/** Every 5 minutes: install a certificate dropped in the inbox, then upload what was waiting for it. */
export function watchInbox(cfg: Config, log: Log): void {
  if (!cfg.inboxDir) return;
  const tick = async () => {
    try {
      const res = await processInbox(cfg, log, { p12Password: cfg.p12Password });
      for (const r of res) console.log(`inbox: ${r.file}: ${r.detail}`);
      if (res.some((r) => r.ok) && !running) await runSync(cfg, log);
    } catch (e) {
      console.error('inbox check failed:', (e as Error).message);
    }
    setTimeout(tick, 5 * 60 * 1000);
  };
  setTimeout(tick, 10_000);
}

export function schedule(cfg: Config, log: Log): void {
  const arm = () => {
    setTimeout(async () => {
      try { await runSync(cfg, log); } catch (e) { console.error('nightly sync failed:', (e as Error).message); }
      arm();
    }, msUntil(cfg.syncAt));
  };
  arm();
}

/** New contacts must land on a live station: never an archive, never unassigned. */
export function newQsoProblems(cfg: Config, records: AdifRecord[]): { index: number; call?: string; reason: string }[] {
  const out: { index: number; call?: string; reason: string }[] = [];
  records.forEach((r, index) => {
    const id = assignStation(r, cfg.stations);
    const st = cfg.stations.find((s) => s.id === id);
    if (id === UNASSIGNED || !st) out.push({ index, call: r.CALL, reason: 'matches no station profile (check MY_GRIDSQUARE / STATION_CALLSIGN)' });
    else if (st.archive) out.push({ index, call: r.CALL, reason: `station ${st.id} is an archive; nothing new can be logged to it` });
  });
  return out;
}

function send(res: ServerResponse, code: number, body: unknown, type = 'application/json'): void {
  const data = type === 'application/json' ? JSON.stringify(body, null, 2) : String(body);
  res.writeHead(code, { 'Content-Type': `${type}; charset=utf-8` });
  res.end(data);
}

async function readBody(req: IncomingMessage, max = 20 * 1024 * 1024): Promise<string> {
  let size = 0;
  const chunks: Buffer[] = [];
  for await (const c of req) {
    size += (c as Buffer).length;
    if (size > max) throw new Error('body too large');
    chunks.push(c as Buffer);
  }
  return Buffer.concat(chunks).toString('utf8');
}

/** The built web app (web/dist), next to dist/ in the image and next to src/ in a checkout. */
const WEB_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', 'web', 'dist');

export function createApp(cfg: Config, log: Log) {
  return createServer(async (req, res) => {
    const url = new URL(req.url ?? '/', 'http://local');
    const p = url.pathname;
    try {
      if (req.method === 'GET' && p === '/healthz') return send(res, 200, { ok: true });
      if (req.method === 'GET' && p === '/api/status') return send(res, 200, await statusReport(cfg, log));
      if (req.method === 'GET' && p === '/api/stations') return send(res, 200, cfg.stations);
      if (req.method === 'GET' && p === '/api/facets') return send(res, 200, log.facets());
      if (req.method === 'GET' && p === '/api/awards') return send(res, 200, awards(log, url.searchParams.get('station') || undefined));
      if (req.method === 'GET' && p === '/api/contests') return send(res, 200, await contests());
      if (req.method === 'GET' && (p === '/api/qsos' || p === '/api/qsos.adi')) {
        const q = url.searchParams;
        const get = (k: string) => q.get(k) || undefined;
        const filter: QsoFilter = {
          station: get('station'), since: get('since'), until: get('until'), call: get('call'), lotwStatus: get('lotw'),
          q: get('q'), band: get('band'), mode: get('mode'),
          confirmed: q.get('confirmed') === null ? undefined : q.get('confirmed') === 'true' || q.get('confirmed') === '1',
          sort: q.get('sort') === 'qsl' ? 'qsl' : 'time',
          notStations: q.get('archive') === 'false' ? cfg.stations.filter((s) => s.archive).map((s) => s.id) : undefined,
        };
        const rows = log.qsos({
          ...filter,
          limit: q.get('limit') ? Number(q.get('limit')) : p.endsWith('.adi') ? undefined : 500,
          offset: q.get('offset') ? Number(q.get('offset')) : undefined,
        });
        if (p.endsWith('.adi')) return send(res, 200, writeAdif(rows.map((r) => Log.fullFields(r))), 'text/plain');
        res.setHeader('X-Total-Count', String(log.countQsos(filter)));
        return send(res, 200, rows.map(qsoJson));
      }
      const one = p.match(/^\/api\/qsos\/(\d+)$/);
      if (req.method === 'GET' && one) {
        const r = log.qso(Number(one[1]));
        return r ? send(res, 200, qsoJson(r)) : send(res, 404, { error: 'not found' });
      }
      if (req.method === 'POST' && p === '/api/qsos') {
        const body = await readBody(req);
        let adif = body;
        if ((req.headers['content-type'] ?? '').includes('json')) {
          const parsed = JSON.parse(body) as AdifRecord | AdifRecord[];
          const list = (Array.isArray(parsed) ? parsed : [parsed]).map((r) =>
            Object.fromEntries(Object.entries(r).map(([k, v]) => [k.toUpperCase(), String(v)])));
          adif = writeAdif(list);
        }
        const refused = newQsoProblems(cfg, parseAdif(adif).records);
        if (refused.length) return send(res, 422, { error: 'nothing was logged', refused });
        return send(res, 200, importAdifText(log, adif, 'api'));
      }
      if (req.method === 'POST' && p === '/api/sync') {
        if (running) return send(res, 409, { error: 'a sync is already running' });
        const r = await runSync(cfg, log, { upload: url.searchParams.get('upload') !== 'false' });
        return send(res, 200, r);
      }
      for (const f of FEATURES) for (const r of f.routes ?? []) {
        if (r.method !== req.method) continue;
        const m = typeof r.path === 'string' ? (r.path === p ? { groups: {} } : null) : p.match(r.path);
        if (!m) continue;
        const ctx: Ctx = {
          cfg, log, req, res, url, params: { ...(m.groups ?? {}) },
          body: async () => {
            const text = await readBody(req);
            return (req.headers['content-type'] ?? '').includes('json') ? JSON.parse(text || 'null') : text;
          },
        };
        const out = await r.handle(ctx);
        if (res.headersSent || res.writableEnded) return;
        if (out instanceof Reply) return send(res, out.status, out.body, out.type);
        return send(res, 200, out ?? { ok: true });
      }
      if (req.method === 'GET' && !p.startsWith('/api/') && serveStatic(WEB_ROOT, p, res)) return;
      return send(res, 404, { error: 'not found' });
    } catch (e) {
      return send(res, 500, { error: (e as Error).message });
    }
  });
}
