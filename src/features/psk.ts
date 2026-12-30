// PSK Reporter: who decoded our signal. Every 20 minutes (one query per 5 minutes in all, their limit) the server asks
// retrieve.pskreporter.info for reception reports of the live station's call, keeps them in psk_reports (for good: the
// antenna comparisons in perf.ts read them), and
// serves them with distance and bearing from the live station's grid: a map, per-band reach and SNR, and an SNR trend
// that shows whether a power or antenna change helped. W1GIV_PSK=off turns it off.
// Beside the polling, PSK Reporter's live feed (MQTT, http://www.mqtt.pskreporter.info/) brings the same reports within
// seconds. When it cannot connect nothing else changes. W1GIV_PSK_MQTT=off turns it off; host:port points it elsewhere.
import { inChunks, inTx, isBusy } from '../dbsafe.js';
import { offload } from '../offload.js';
import { pskEveryMs, pskFirstMs } from '../gap.js';
import { rustOwns } from '../owns.js';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { gridToLatLon, pathTo } from '../geo.js';
import { bandEdges, bandFromFreq } from '../qso.js';
import { liveStation } from '../stations.js';
import { resolveCall } from './dxcc.js';
import { subscribe, type SubState } from './digital/mqtt.js';
import type { Feature } from './types.js';
import { FEED, readText, safeFetch } from '../net.js';

export const PSK_URL = process.env.W1GIV_PSK_URL || 'https://retrieve.pskreporter.info/query';
/** How long reports of and by neighbors are kept. */

export interface PskReport { rxCall: string; rxGrid: string; freq: number; mode: string; snr: number | null; at: number; dxcc: string }

/** Reception reports out of PSK Reporter's XML (attributes of <receptionReport .../>); the rest is ignored. */
/** Every step stops at the next tag or word, so unclosed ones cost no more than closed ones. */
export function parsePskXml(xml: string): PskReport[] {
  const out: PskReport[] = [];
  for (const m of xml.matchAll(/<receptionReport\s([^<>]*)>/g)) {
    const a: Record<string, string> = {};
    for (const kv of m[1]!.matchAll(/\b(\w{1,64})="([^"]*)"/g)) a[kv[1]!] = kv[2]!;
    const at = Number(a.flowStartSeconds), freq = Number(a.frequency);
    if (!a.receiverCallsign || !Number.isFinite(at)) continue;
    const snr = a.sNR !== undefined && a.sNR !== '' ? Number(a.sNR) : null;
    out.push({ rxCall: a.receiverCallsign.toUpperCase(), rxGrid: a.receiverLocator ?? '', freq: Number.isFinite(freq) ? freq : 0, mode: a.mode ?? '', snr: Number.isFinite(snr) ? snr : null, at, dxcc: a.receiverDXCC ?? '' });
  }
  return out;
}

/** Poll status; exported so the screenshot script can mark a demo poll as done. */
export const pskState = { okAt: null as string | null, error: null as string | null, nextAt: 0, call: '', neighbours: null as null | { at: string; kind: string; band: string; stored: number; error: string | null; via?: string }, live: null as SubState | null };
const state = pskState;
export const pskHealth = () => ({ okAt: state.okAt, error: state.error });

/** One query: reports of `call` over the last `seconds`, stored (duplicates ignored). Returns how many were new. */
export async function pollPsk(log: Log, call: string, seconds = 3600, fetchImpl: typeof fetch = fetch): Promise<number> {
  const url = `${PSK_URL}?senderCallsign=${encodeURIComponent(call)}&flowStartSeconds=-${seconds}&rronly=1&noactive=1`;
  const res = await safeFetch(url, { headers: { 'User-Agent': 'w1giv-station-console' }, signal: AbortSignal.timeout(60_000) }, fetchImpl);
  if (!res.ok) throw new Error(`PSK Reporter answered HTTP ${res.status}`);
  const text = await readText(res, FEED);
  if (!/<receptionReports/.test(text)) throw new Error(`PSK Reporter sent something else: ${text.slice(0, 80).replace(/\s+/g, ' ')}`);
  const ins = log.db.prepare(`INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`);
  let n = 0;
  await inChunks(log, parsePskXml(text), 500, (r) => {
    const band = bandFromFreq(String(r.freq / 1e6)) ?? '';
    n += Number(ins.run(call, r.rxCall, r.rxGrid, r.freq, band, r.mode, r.snr, r.at, r.dxcc).changes);
  });
  return n;
}

/** Adds mode and freq to the neighbour tables of an older database (safe to call any number of times). */
const migrated = new WeakSet<object>();
export function ensureRefColumns(log: Log): void {
  if (migrated.has(log.db)) return;
  for (const t of ['psk_ref_tx', 'psk_ref_rx']) {
    const cols = (log.db.prepare(`PRAGMA table_info(${t})`).all() as { name: string }[]).map((c) => c.name);
    if (!cols.length) continue;
    if (!cols.includes('mode')) log.db.exec(`ALTER TABLE ${t} ADD COLUMN mode TEXT`);
    if (!cols.includes('freq')) log.db.exec(`ALTER TABLE ${t} ADD COLUMN freq INTEGER`);
  }
  log.db.exec(`CREATE TABLE IF NOT EXISTS psk_ref_cov (kind TEXT NOT NULL, band TEXT NOT NULL, via TEXT NOT NULL DEFAULT '', from_s INTEGER NOT NULL, to_s INTEGER NOT NULL, rows INTEGER NOT NULL, at INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS psk_ref_cov_band ON psk_ref_cov(kind, band, to_s);`);
  migrated.add(log.db);
}

/**
 * Neighbours, for the antenna comparisons (perf.ts): nearby stations judged at the same moment by the same receivers,
 * so propagation cancels. `tx`: reports of every sender in our grid square on one band, as heard by one receiver that
 * heard us (`via`); `rx`: reports by every receiver in our grid square on one band. Mode and frequency are kept so a
 * comparison matches modes. Each query's coverage window is recorded (psk_ref_cov): from the earliest report it
 * returned (PSK Reporter answers these with the last few minutes only, whatever is asked) to the time of the query,
 * so "not heard" can be told from "not asked". Our own call is left out.
 */
export async function pollNeighbours(log: Log, kind: 'tx' | 'rx', grid4: string, band: string, me: string, seconds = 1500, fetchImpl: typeof fetch = fetch, via = ''): Promise<number> {
  const e = bandEdges(band);
  if (!e || !/^[A-R]{2}\d{2}$/i.test(grid4)) return 0;
  ensureRefColumns(log);
  // PSK Reporter's grid search (callsign=<grid>&modify=grid) matches receivers in the grid only, and
  // senderCallsign=<grid> returns nothing. So the receive side asks for the receivers in our grid, and the
  // transmit side asks one receiver that heard us (`via`) for everything it heard, keeping the senders in our grid.
  const G = grid4.toUpperCase();
  const inGrid = (loc: string | undefined) => (loc ?? '').toUpperCase().startsWith(G);
  if (kind === 'tx' && !via) return 0;
  const q = kind === 'tx' ? `receiverCallsign=${encodeURIComponent(via.toUpperCase())}` : `callsign=${G}&modify=grid`;
  const url = `${PSK_URL}?${q}&flowStartSeconds=-${seconds}&rronly=1&noactive=1&frange=${Math.round(e[0] * 1e6)}-${Math.round(e[1] * 1e6)}`;
  const asked = Math.floor(Date.now() / 1000);
  const res = await safeFetch(url, { headers: { 'User-Agent': 'w1giv-station-console' }, signal: AbortSignal.timeout(90_000) }, fetchImpl);
  if (!res.ok) throw new Error(`PSK Reporter answered HTTP ${res.status}`);
  const text = await readText(res, FEED);
  if (!/<receptionReports/.test(text)) throw new Error(`PSK Reporter sent something else: ${text.slice(0, 80).replace(/\s+/g, ' ')}`);
  const B = band.toUpperCase();
  let n = 0, earliest = Infinity;
  const num = (x: string | undefined) => (x !== undefined && x !== '' && Number.isFinite(Number(x)) ? Number(x) : null);
  const ins = kind === 'tx'
    ? log.db.prepare('INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)')
    : log.db.prepare('INSERT OR IGNORE INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
  await inChunks(log, [...text.matchAll(/<receptionReport\s([^<>]*)>/g)], 500, (m) => {
    const a = attrs(m[1]!);
    const at = num(a.flowStartSeconds);
    if (at !== null) earliest = Math.min(earliest, at);
    const snd = (a.senderCallsign ?? '').toUpperCase(), rx = (a.receiverCallsign ?? '').toUpperCase(), snr = num(a.sNR);
    if (at === null || !snd || !rx || snr === null) return;
    const mode = (a.mode ?? '').toUpperCase() || null, freq = num(a.frequency);
    if (kind === 'tx') {
      if (snd === me || !inGrid(a.senderLocator)) return;
      n += Number(ins.run(at, B, rx, a.receiverLocator ?? '', snd, a.senderLocator ?? '', snr, mode, freq).changes);
    } else {
      if (rx === me || !inGrid(a.receiverLocator)) return;
      n += Number(ins.run(at, B, snd, rx, a.receiverLocator ?? '', snr, mode, freq).changes);
    }
  });
  const from = Number.isFinite(earliest) ? Math.max(asked - seconds, earliest) : asked - seconds;
  log.db.prepare('INSERT INTO psk_ref_cov (kind, band, via, from_s, to_s, rows, at) VALUES (?, ?, ?, ?, ?, ?, ?)').run(kind, B, via.toUpperCase(), from, asked, n, asked);
  return n;
}

/** The receiver to ask on the transmit side: a random one of those that heard us, not asked in the last hour. */
export function pickVia(calls: string[], asked: Map<string, number>, band: string, now = Date.now(), rnd: () => number = Math.random): string {
  const free = [...new Set(calls)].filter((c) => now - (asked.get(`${band}|${c}`) ?? 0) > 3600_000);
  return free.length ? free[Math.floor(rnd() * free.length)]! : '';
}

/** How far back our own reports are asked for: from the last success (plus 5 minutes), 30 minutes to 24 hours. */
export function ownWindow(lastOkMs: number | null, now = Date.now()): number {
  if (!lastOkMs) return 86400;
  return Math.min(86400, Math.max(1800, Math.ceil((now - lastOkMs) / 1000) + 300));
}
const attrs = (s: string) => { const a: Record<string, string> = {}; for (const kv of s.matchAll(/\b(\w{1,64})="([^"]*)"/g)) a[kv[1]!] = kv[2]!; return a; };

interface Row { rx_call: string; rx_grid: string; freq: number; band: string; mode: string; snr: number | null; at: number; dxcc: string }
const median = (xs: number[]) => { if (!xs.length) return null; const s = [...xs].sort((a, b) => a - b); const m = s.length >> 1; return s.length % 2 ? s[m]! : Math.round((s[m - 1]! + s[m]!) / 2); };

/** A long span is worked out off the server's own thread (src/worker.ts); what the polling is doing is added here. */
export const PSK_JOBS = { view: (cfg: Config, log: Log, o: { minutes?: number; band?: string; mode?: string }) => pskView(cfg, log, o) };
async function pskAnswer(cfg: Config, log: Log, o: { minutes: number; band?: string; mode?: string }) {
  if (o.minutes <= 360) return pskView(cfg, log, o);
  const v = await offload(cfg, log, 'digital', 'psk.view', o, () => pskView(cfg, log, o), 10_000);
  return { ...v, ...polling() };
}
const polling = () => ({ okAt: state.okAt, error: state.error, neighbours: state.neighbours, live: state.live, nextAt: state.nextAt ? new Date(state.nextAt).toISOString() : null });

/** What the pages show: reports of the last `minutes` (optionally one band and mode), with paths, per-band summary and trend. */
export function pskView(cfg: Config, log: Log, o: { minutes?: number; band?: string; mode?: string } = {}) {
  const st = liveStation(cfg.stations);
  const call = st?.callsign ?? cfg.stations[0]?.callsign ?? '';
  const me = st ? gridToLatLon(st.grid) : null;
  const minutes = Math.max(5, Math.min(7 * 1440, o.minutes ?? 60));
  const since = Math.floor(Date.now() / 1000) - minutes * 60;
  const rows = log.db.prepare(`SELECT rx_call, rx_grid, freq, band, mode, snr, at, dxcc FROM psk_reports WHERE call = ? AND at >= ?
    ${o.band ? 'AND upper(band) = upper(?)' : ''} ${o.mode ? 'AND upper(mode) = upper(?)' : ''} ORDER BY at DESC`)
    .all(...[call, since, ...(o.band ? [o.band] : []), ...(o.mode ? [o.mode] : [])]) as unknown as Row[];
  // one row per receiver: its latest report, its best SNR and how many times it heard us
  const by = new Map<string, { r: Row; best: number | null; n: number }>();
  for (const r of rows) {
    const k = `${r.rx_call}|${r.band}`;
    const e = by.get(k);
    if (!e) by.set(k, { r, best: r.snr, n: 1 });
    else { e.n++; if (r.snr !== null && (e.best === null || r.snr > e.best)) e.best = r.snr; }
  }
  const receivers = [...by.values()].map(({ r, best, n }) => {
    const p = gridToLatLon(r.rx_grid);
    const path = p && me ? pathTo(me, p) : null;
    return { call: r.rx_call, grid: r.rx_grid, lat: p?.lat ?? null, lon: p?.lon ?? null, km: path ? Math.round(path.km) : null, bearing: path ? Math.round(path.bearing) : null,
      band: r.band, mode: r.mode, freq: r.freq, snr: r.snr, best, reports: n, at: new Date(r.at * 1000).toISOString(), country: r.dxcc };
  }).sort((a, b) => (b.at.localeCompare(a.at)) || ((b.best ?? -99) - (a.best ?? -99)));
  const bands = [...new Set(receivers.map((r) => r.band))].filter(Boolean).map((band) => {
    const rs = receivers.filter((r) => r.band === band);
    const snrs = rows.filter((r) => r.band === band && r.snr !== null).map((r) => r.snr!);
    return { band, receivers: rs.length, best: snrs.length ? snrs.reduce((a, x) => Math.max(a, x)) : null, median: median(snrs), farthestKm: Math.max(0, ...rs.map((r) => r.km ?? 0)) || null,
      farthest: rs.reduce<null | (typeof rs)[number]>((m, r) => (r.km !== null && (!m || r.km > (m.km ?? 0)) ? r : m), null)?.call ?? null };
  }).sort((a, b) => b.receivers - a.receivers);
  // 5-minute buckets, oldest first: receivers and median SNR, to see a change take effect
  const bucket = 300;
  const trend: { at: string; receivers: number; median: number | null }[] = [];
  const inBucket = new Map<number, Row[]>();
  for (const r of rows) { const k = Math.floor(r.at / bucket); const a = inBucket.get(k); if (a) a.push(r); else inBucket.set(k, [r]); }
  const end = Math.floor(Date.now() / 1000 / bucket);
  for (let k = Math.max(Math.floor(since / bucket), end - 71); k <= end; k++) {
    const t = k * bucket, in5 = inBucket.get(k) ?? [];
    trend.push({ at: new Date(t * 1000).toISOString(), receivers: new Set(in5.map((r) => r.rx_call)).size, median: median(in5.filter((r) => r.snr !== null).map((r) => r.snr!)) });
  }
  return {
    enabled: process.env.W1GIV_PSK !== 'off', call, from: st ? { grid: st.grid, lat: me?.lat ?? null, lon: me?.lon ?? null } : null,
    minutes, ...polling(),
    receivers, bands, trend,
    summary: { receivers: receivers.length, reports: rows.length, median: median(rows.filter((r) => r.snr !== null).map((r) => r.snr!)),
      best: receivers.reduce((m, r) => (r.best !== null && (m === null || r.best > m) ? r.best : m), null as number | null),
      farthestKm: Math.max(0, ...receivers.map((r) => r.km ?? 0)) || null },
  };
}

// ── The live feed ────────────────────────────────────────────────────────────────────────────────────────────

/**
 * What to subscribe to: everyone hearing our call, and senders in our grid square on FT8 and FT4. Topic parts:
 * band/mode/sender/receiver/sender grid/receiver grid/sender country/receiver country; "/" in a call is ".".
 */
export function liveTopics(call: string, grid: string): string[] {
  const g = grid.slice(0, 4).toUpperCase(), out: string[] = [];
  if (/^[A-Z0-9/]{3,15}$/i.test(call)) out.push(`pskr/filter/v2/+/+/${call.toUpperCase().replace(/\//g, '.')}/#`);
  if (out.length && process.env.W1GIV_PSK_NEIGHBOURS !== 'off' && /^[A-R]{2}\d{2}$/.test(g)) for (const m of ['FT8', 'FT4']) out.push(`pskr/filter/v2/+/${m}/+/+/${g}/#`);
  return out;
}

const onBand = new WeakMap<Log, Map<string, { at: number; yes: boolean }>>();
/** Whether we heard or sent anything on a band in the last 25 minutes: neighbours elsewhere are never compared. */
function activeOn(log: Log, band: string, now: number): boolean {
  let m = onBand.get(log);
  if (!m) onBand.set(log, (m = new Map()));
  const c = m.get(band);
  if (c && now - c.at < 30_000) return c.yes;
  const from = now - 25 * 60_000;
  const yes = !!log.db.prepare('SELECT 1 FROM perf_rx WHERE band = ? AND at >= ? LIMIT 1').get(band, from) || !!log.db.prepare('SELECT 1 FROM perf_tx WHERE band = ? AND start >= ? LIMIT 1').get(band, from);
  m.set(band, { at: now, yes });
  return yes;
}

/** Store one spot from the feed: a report of us, or of a sender in our grid square on a band we are on. */
export function storeSpot(log: Log, me: string, grid: string, payload: string | Buffer, now = Date.now()): 'own' | 'neighbour' | null {
  let s: Record<string, unknown>;
  try { s = JSON.parse(payload.toString()) as Record<string, unknown>; } catch { return null; }
  if (!s || typeof s !== 'object') return null;
  const call = (x: unknown) => (typeof x === 'string' && /^[A-Z0-9/-]{3,20}$/i.test(x) ? x.toUpperCase() : '');
  const loc = (x: unknown) => (typeof x === 'string' && /^[A-R]{2}\d{2}/i.test(x) ? x.slice(0, 10) : '');
  const snd = call(s.sc), rx = call(s.rc), at = Number(s.t), freq = Math.round(Number(s.f));
  const snr = typeof s.rp === 'number' && Number.isFinite(s.rp) ? Math.round(s.rp) : null;
  if (!snd || !rx || !(freq > 0) || !(at > now / 1000 - 86400 && at < now / 1000 + 120) || (snr !== null && Math.abs(snr) > 60)) return null;
  const band = bandFromFreq(String(freq / 1e6)) ?? '', mode = (typeof s.md === 'string' ? s.md : '').toUpperCase().slice(0, 12);
  if (!band) return null;
  if (snd === me.toUpperCase()) {
    log.db.prepare('INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)')
      .run(me, rx, loc(s.rl), freq, band, mode, snr, Math.floor(at), resolveCall(log, rx)?.entity ?? '');
    return 'own';
  }
  if (snr === null || !loc(s.sl).toUpperCase().startsWith(grid.slice(0, 4).toUpperCase()) || !activeOn(log, band, now)) return null;
  log.db.prepare('INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)')
    .run(Math.floor(at), band, rx, loc(s.rl), snd, loc(s.sl), snr, mode || null, freq);
  return 'neighbour';
}

/** A report on the feed is about 250 bytes; one far past that is not a report. */
const MAX_SPOT = 2048;
const MAX_QUEUED_BYTES = 4 << 20;
/** The spots waiting to be stored, limited by count and by size. */
export interface SpotQueue { spots: string[]; bytes: number }
export function queueSpot(q: SpotQueue, payload: Buffer): void {
  if (payload.length > MAX_SPOT || q.spots.length >= 20_000) return;
  const s = payload.toString();
  if (q.bytes + s.length > MAX_QUEUED_BYTES) return;
  q.spots.push(s);
  q.bytes += s.length;
}

/**
 * A few seconds' spots, 300 to a transaction. What does not fit this turn, or meets a busy log, stays in the queue for the
 * next: a good opening brings over 500 at once, and everything heard is kept.
 */
export function storeQueue(log: Log, me: string, grid: string, queue: string[]): void {
  for (let k = 0; k < 10 && queue.length; k++) {
    const batch = queue.slice(0, 300);
    try {
      inTx(log.db, () => { for (const b of batch) storeSpot(log, me, grid, b); });
    } catch (e) {
      if (isBusy(e)) return;
      console.error('psk live:', (e as Error).message);
    }
    queue.splice(0, batch.length);
  }
}

function followLive(cfg: Config, log: Log): () => void {
  const where = process.env.W1GIV_PSK_MQTT || 'mqtt.pskreporter.info:1883';
  if (where === 'off' || process.env.W1GIV_PSK === 'off') return () => {};
  const [host, port] = where.split(':');
  const st = () => liveStation(cfg.stations);
  const sub = subscribe({
    host: host!, port: Number(port) || 1883, clientId: () => `w1giv-console-${Math.random().toString(16).slice(2, 10)}`,
    topics: () => { const s = st(); return s ? liveTopics(s.callsign, s.grid) : []; },
    onMessage: (_, payload) => queueSpot(queue, payload),
  });
  const queue: SpotQueue = { spots: [], bytes: 0 };
  const t = setInterval(() => {
    const s = st();
    if (!s || !queue.spots.length) return;
    storeQueue(log, s.callsign, s.grid, queue.spots);
    queue.bytes = queue.spots.reduce((n, x) => n + x.length, 0);
  }, 2000);
  t.unref();
  state.live = sub.state;
  return () => { sub.stop(); clearInterval(t); state.live = null; };
}

export const psk: Feature = {
  name: 'psk',
  schema: `CREATE TABLE IF NOT EXISTS psk_reports (
    call TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '', freq INTEGER NOT NULL, band TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL DEFAULT '', snr INTEGER, at INTEGER NOT NULL, dxcc TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (call, rx_call, at, freq));
    CREATE INDEX IF NOT EXISTS psk_reports_at ON psk_reports(call, at);
    CREATE TABLE IF NOT EXISTS psk_ref_tx (at INTEGER NOT NULL, band TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '',
      ref_call TEXT NOT NULL, ref_grid TEXT NOT NULL DEFAULT '', snr INTEGER NOT NULL, mode TEXT, freq INTEGER, PRIMARY KEY (at, band, rx_call, ref_call)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS psk_ref_rx (at INTEGER NOT NULL, band TEXT NOT NULL, sender TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '',
      snr INTEGER NOT NULL, mode TEXT, freq INTEGER, PRIMARY KEY (at, band, sender, rx_call)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS psk_ref_tx_band ON psk_ref_tx(band, at);
    CREATE INDEX IF NOT EXISTS psk_ref_rx_band ON psk_ref_rx(band, at);
    CREATE TABLE IF NOT EXISTS psk_ref_cov (kind TEXT NOT NULL, band TEXT NOT NULL, via TEXT NOT NULL DEFAULT '', from_s INTEGER NOT NULL, to_s INTEGER NOT NULL, rows INTEGER NOT NULL, at INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS psk_ref_cov_band ON psk_ref_cov(kind, band, to_s);`,
  routes: [
    {
      method: 'GET', path: '/api/psk', handle: ({ cfg, log, url }) => pskAnswer(cfg, log, {
        minutes: Number(url.searchParams.get('minutes')) || 60, band: url.searchParams.get('band') || undefined, mode: url.searchParams.get('mode') || undefined,
      }),
    },
  ],
  start: (cfg, log) => {
    if (process.env.W1GIV_PSK === 'off') return;
    ensureRefColumns(log);
    if (rustOwns('psk')) return; // the Rust server polls and follows the feed
    const stopLive = followLive(cfg, log);
    let lastOk: number | null = null, timer: NodeJS.Timeout | undefined, stopped = false, k = 0;
    const rr = { tx: 0, rx: 0 };
    // neighbours are kept forever like everything else (the operator, 2026-12-12), so an older antenna setup can still be compared
    const asked = new Map<string, number>(); // receivers asked for the senders they heard (band|call -> when)
    // One query per 5 minutes in all (PSK Reporter's limit), in a 20-minute cycle: our own reports (from the last
    // success, so a failed poll loses nothing), a transmit-side neighbour query (asks one receiver that heard us),
    // our own reports again, then the receive side. Neighbours are asked for only while we are on the band: data from other
    // times can never be compared, so the slots stay idle then. Each neighbour query asks back to the end of the last
    // one on that band (5 to 25 minutes).
    const tick = async () => {
      const st = liveStation(cfg.stations);
      const call = st?.callsign ?? cfg.stations[0]?.callsign ?? '';
      // own reports every 10 minutes (slots 0 and 2: "heard by" was up to 20 minutes behind), neighbours between
      const slot = k++ % 4;
      const kind = slot === 1 ? 'tx' : 'rx';
      try {
        if (slot === 0 || slot === 2 || lastOk === null) {
          const started = Date.now();
          await pollPsk(log, call, ownWindow(lastOk));
          lastOk = started; state.okAt = new Date().toISOString(); state.error = null;
        } else if (st && process.env.W1GIV_PSK_NEIGHBOURS !== 'off') {
          const now = Date.now();
          const bands = ((kind === 'tx'
            ? log.db.prepare('SELECT band FROM perf_tx WHERE start >= ? GROUP BY +band ORDER BY MAX(start) DESC').all(now - 25 * 60_000)
            : log.db.prepare('SELECT band FROM perf_rx WHERE at >= ? GROUP BY +band ORDER BY MAX(at) DESC').all(now - 25 * 60_000)) as { band: string }[]).map((b) => b.band);
          if (bands.length) {
            const band = bands[rr[kind]++ % bands.length]!;
            const last = (log.db.prepare('SELECT MAX(to_s) m FROM psk_ref_cov WHERE kind = ? AND band = ?').get(kind, band) as { m: number | null }).m;
            const secs = Math.min(1500, Math.max(300, last ? Math.floor(now / 1000) - last + 60 : 1500));
            let via = '';
            if (kind === 'tx') {
              const rows = log.db.prepare('SELECT DISTINCT rx_call FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ?').all(call, band, Math.floor(now / 1000) - 1500) as { rx_call: string }[];
              via = pickVia(rows.map((x) => x.rx_call), asked, band, now);
              for (const [k, t] of asked) if (now - t > 3600_000) asked.delete(k);
              if (via) asked.set(`${band}|${via}`, now);
            }
            if (kind === 'rx' || via) {
              const n = await pollNeighbours(log, kind, st.grid.slice(0, 4), band, call, secs, fetch, via);
              state.neighbours = { at: new Date().toISOString(), kind, band, stored: n, error: null, via: via || undefined };
            }
          }
        }
      } catch (e) {
        if (slot === 0 || slot === 2 || lastOk === null) state.error = (e as Error).message;
        else state.neighbours = { at: new Date().toISOString(), kind, band: '', stored: 0, error: (e as Error).message };
      }
      if (!stopped) { state.nextAt = Date.now() + pskEveryMs(); timer = setTimeout(() => void tick(), pskEveryMs()); timer.unref(); }
    };
    timer = setTimeout(() => void tick(), pskFirstMs()); timer.unref();
    return () => { stopped = true; clearTimeout(timer); stopLive(); };
  },
};
