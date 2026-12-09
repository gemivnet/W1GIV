// PSK Reporter: who decoded our signal. Every 5 minutes (their limit for a query) the server asks
// retrieve.pskreporter.info for reception reports of the live station's call, keeps them in psk_reports (for good: the
// antenna comparisons in perf.ts read them), and
// serves them with distance and bearing from the live station's grid: a map, per-band reach and SNR, and an SNR trend
// that shows whether a power or antenna change helped. W1GIV_PSK=off turns it off.
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { gridToLatLon, pathTo } from '../geo.js';
import { bandEdges, bandFromFreq } from '../qso.js';
import { liveStation } from '../stations.js';
import type { Feature } from './types.js';

export const PSK_URL = process.env.W1GIV_PSK_URL || 'https://retrieve.pskreporter.info/query';
const EVERY_MS = 5 * 60_000;

export interface PskReport { rxCall: string; rxGrid: string; freq: number; mode: string; snr: number | null; at: number; dxcc: string }

/** Reception reports out of PSK Reporter's XML (attributes of <receptionReport .../>); the rest is ignored. */
export function parsePskXml(xml: string): PskReport[] {
  const out: PskReport[] = [];
  for (const m of xml.matchAll(/<receptionReport\s([^>]*?)\/?>/g)) {
    const a: Record<string, string> = {};
    for (const kv of m[1]!.matchAll(/(\w+)="([^"]*)"/g)) a[kv[1]!] = kv[2]!;
    const at = Number(a.flowStartSeconds), freq = Number(a.frequency);
    if (!a.receiverCallsign || !Number.isFinite(at)) continue;
    const snr = a.sNR !== undefined && a.sNR !== '' ? Number(a.sNR) : null;
    out.push({ rxCall: a.receiverCallsign.toUpperCase(), rxGrid: a.receiverLocator ?? '', freq: Number.isFinite(freq) ? freq : 0, mode: a.mode ?? '', snr: Number.isFinite(snr) ? snr : null, at, dxcc: a.receiverDXCC ?? '' });
  }
  return out;
}

/** Poll status; exported so the screenshot script can mark a demo poll as done. */
export const pskState = { okAt: null as string | null, error: null as string | null, nextAt: 0, call: '', neighbours: null as null | { at: string; kind: string; band: string; stored: number; error: string | null; via?: string } };
const state = pskState;
export const pskHealth = () => ({ okAt: state.okAt, error: state.error });

/** One query: reports of `call` over the last `seconds`, stored (duplicates ignored). Returns how many were new. */
export async function pollPsk(log: Log, call: string, seconds = 3600, fetchImpl: typeof fetch = fetch): Promise<number> {
  const url = `${PSK_URL}?senderCallsign=${encodeURIComponent(call)}&flowStartSeconds=-${seconds}&rronly=1&noactive=1`;
  const res = await fetchImpl(url, { headers: { 'User-Agent': 'w1giv-station-console' }, signal: AbortSignal.timeout(60_000) });
  if (!res.ok) throw new Error(`PSK Reporter answered HTTP ${res.status}`);
  const text = await res.text();
  if (!/<receptionReports/.test(text)) throw new Error(`PSK Reporter sent something else: ${text.slice(0, 80).replace(/\s+/g, ' ')}`);
  const ins = log.db.prepare(`INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`);
  let n = 0;
  for (const r of parsePskXml(text)) {
    const band = bandFromFreq(String(r.freq / 1e6)) ?? '';
    n += Number(ins.run(call, r.rxCall, r.rxGrid, r.freq, band, r.mode, r.snr, r.at, r.dxcc).changes);
  }
  return n;
}

/**
 * Neighbours, for the antenna comparisons (perf.ts): nearby stations judged at the same moment by the same receivers,
 * so propagation cancels. `tx`: reports of every sender in our grid square on one band; `rx`: reports by every receiver
 * in our grid square on one band. All are kept (reach compares how many receivers each station got, so the ones that
 * missed us count too); our own call is left out. A busy evening is a few MB.
 */
export async function pollNeighbours(log: Log, kind: 'tx' | 'rx', grid4: string, band: string, me: string, seconds = 1500, fetchImpl: typeof fetch = fetch, via = ''): Promise<number> {
  const e = bandEdges(band);
  if (!e || !/^[A-R]{2}\d{2}$/i.test(grid4)) return 0;
  // PSK Reporter's grid search (callsign=<grid>&modify=grid) matches receivers in the grid only, and
  // senderCallsign=<grid> returns nothing. So the receive side asks for the receivers in our grid, and the
  // transmit side asks one receiver that heard us (`via`) for everything it heard, keeping the senders in our grid.
  const G = grid4.toUpperCase();
  const inGrid = (loc: string | undefined) => (loc ?? '').toUpperCase().startsWith(G);
  if (kind === 'tx' && !via) return 0;
  const q = kind === 'tx' ? `receiverCallsign=${encodeURIComponent(via.toUpperCase())}` : `callsign=${G}&modify=grid`;
  const url = `${PSK_URL}?${q}&flowStartSeconds=-${seconds}&rronly=1&noactive=1&frange=${Math.round(e[0] * 1e6)}-${Math.round(e[1] * 1e6)}`;
  const res = await fetchImpl(url, { headers: { 'User-Agent': 'w1giv-station-console' }, signal: AbortSignal.timeout(90_000) });
  if (!res.ok) throw new Error(`PSK Reporter answered HTTP ${res.status}`);
  const text = await res.text();
  if (!/<receptionReports/.test(text)) throw new Error(`PSK Reporter sent something else: ${text.slice(0, 80).replace(/\s+/g, ' ')}`);
  const B = band.toUpperCase();
  let n = 0;
  if (kind === 'tx') {
    const ins = log.db.prepare('INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr) VALUES (?, ?, ?, ?, ?, ?, ?)');
    for (const m of text.matchAll(/<receptionReport\s([^>]*?)\/?>/g)) {
      const a = attrs(m[1]!);
      const ref = (a.senderCallsign ?? '').toUpperCase(), rx = (a.receiverCallsign ?? '').toUpperCase();
      if (!ref || !rx || ref === me || a.sNR === undefined || !inGrid(a.senderLocator)) continue;
      n += Number(ins.run(Number(a.flowStartSeconds), B, rx, a.receiverLocator ?? '', ref, a.senderLocator ?? '', Number(a.sNR)).changes);
    }
  } else {
    const ins = log.db.prepare('INSERT OR IGNORE INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr) VALUES (?, ?, ?, ?, ?, ?)');
    for (const m of text.matchAll(/<receptionReport\s([^>]*?)\/?>/g)) {
      const a = attrs(m[1]!);
      const snd = (a.senderCallsign ?? '').toUpperCase(), rx = (a.receiverCallsign ?? '').toUpperCase();
      if (!rx || !snd || rx === me || a.sNR === undefined || !inGrid(a.receiverLocator)) continue;
      n += Number(ins.run(Number(a.flowStartSeconds), B, snd, rx, a.receiverLocator ?? '', Number(a.sNR)).changes);
    }
  }
  return n;
}
const attrs = (s: string) => { const a: Record<string, string> = {}; for (const kv of s.matchAll(/(\w+)="([^"]*)"/g)) a[kv[1]!] = kv[2]!; return a; };

interface Row { rx_call: string; rx_grid: string; freq: number; band: string; mode: string; snr: number | null; at: number; dxcc: string }
const median = (xs: number[]) => { if (!xs.length) return null; const s = [...xs].sort((a, b) => a - b); const m = s.length >> 1; return s.length % 2 ? s[m]! : Math.round((s[m - 1]! + s[m]!) / 2); };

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
    return { band, receivers: rs.length, best: snrs.length ? Math.max(...snrs) : null, median: median(snrs), farthestKm: Math.max(0, ...rs.map((r) => r.km ?? 0)) || null,
      farthest: rs.reduce<null | (typeof rs)[number]>((m, r) => (r.km !== null && (!m || r.km > (m.km ?? 0)) ? r : m), null)?.call ?? null };
  }).sort((a, b) => b.receivers - a.receivers);
  // 5-minute buckets, oldest first: receivers and median SNR, to see a change take effect
  const bucket = 300;
  const trend: { at: string; receivers: number; median: number | null }[] = [];
  for (let t = Math.floor(since / bucket) * bucket; t <= Date.now() / 1000; t += bucket) {
    const in5 = rows.filter((r) => r.at >= t && r.at < t + bucket);
    trend.push({ at: new Date(t * 1000).toISOString(), receivers: new Set(in5.map((r) => r.rx_call)).size, median: median(in5.filter((r) => r.snr !== null).map((r) => r.snr!)) });
  }
  return {
    enabled: process.env.W1GIV_PSK !== 'off', call, from: st ? { grid: st.grid, lat: me?.lat ?? null, lon: me?.lon ?? null } : null,
    minutes, okAt: state.okAt, error: state.error, neighbours: state.neighbours, nextAt: state.nextAt ? new Date(state.nextAt).toISOString() : null,
    receivers, bands, trend: trend.slice(-72),
    summary: { receivers: receivers.length, reports: rows.length, median: median(rows.filter((r) => r.snr !== null).map((r) => r.snr!)),
      best: receivers.reduce((m, r) => (r.best !== null && (m === null || r.best > m) ? r.best : m), null as number | null),
      farthestKm: Math.max(0, ...receivers.map((r) => r.km ?? 0)) || null },
  };
}

export const psk: Feature = {
  name: 'psk',
  schema: `CREATE TABLE IF NOT EXISTS psk_reports (
    call TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '', freq INTEGER NOT NULL, band TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL DEFAULT '', snr INTEGER, at INTEGER NOT NULL, dxcc TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (call, rx_call, at, freq));
    CREATE INDEX IF NOT EXISTS psk_reports_at ON psk_reports(call, at);
    CREATE TABLE IF NOT EXISTS psk_ref_tx (at INTEGER NOT NULL, band TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '',
      ref_call TEXT NOT NULL, ref_grid TEXT NOT NULL DEFAULT '', snr INTEGER NOT NULL, PRIMARY KEY (at, band, rx_call, ref_call)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS psk_ref_rx (at INTEGER NOT NULL, band TEXT NOT NULL, sender TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '',
      snr INTEGER NOT NULL, PRIMARY KEY (at, band, sender, rx_call)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS psk_ref_tx_band ON psk_ref_tx(band, at);
    CREATE INDEX IF NOT EXISTS psk_ref_rx_band ON psk_ref_rx(band, at);`,
  routes: [
    {
      method: 'GET', path: '/api/psk', handle: ({ cfg, log, url }) => pskView(cfg, log, {
        minutes: Number(url.searchParams.get('minutes')) || 60, band: url.searchParams.get('band') || undefined, mode: url.searchParams.get('mode') || undefined,
      }),
    },
  ],
  start: (cfg, log) => {
    if (process.env.W1GIV_PSK === 'off') return;
    let first = true, timer: NodeJS.Timeout | undefined, stopped = false, k = 0;
    const rr = { tx: 0, rx: 0 };
    const tried = new Map<string, number>(); // backfills asked for (kind|band -> when), once per 6 hours
    const asked = new Map<string, number>(); // receivers asked for the senders they heard (band|call -> when)
    // One query per 5 minutes in all (PSK Reporter's limit), in a 20-minute cycle: our own reports (30 minutes back, so
    // nothing is missed), then two transmit-side neighbour queries (each asks one receiver that heard us, the scarce
    // data), then the receive side (25 minutes back). With nothing on the air the neighbour slots are idle.
    const tick = async () => {
      const st = liveStation(cfg.stations);
      const call = st?.callsign ?? cfg.stations[0]?.callsign ?? '';
      const slot = k++ % 4;
      const kind = slot === 1 || slot === 2 ? 'tx' : 'rx';
      try {
        if (slot === 0 || first) {
          // the first query after a start fills the last 24 hours, then 30 minutes each time (overlap is ignored)
          await pollPsk(log, call, first ? 86400 : 1800);
          first = false; state.okAt = new Date().toISOString(); state.error = null;
        } else if (st && process.env.W1GIV_PSK_NEIGHBOURS !== 'off') {
          const table = kind === 'tx' ? 'psk_ref_tx' : 'psk_ref_rx';
          const active = (ms: number) => ((kind === 'tx'
            ? log.db.prepare('SELECT band FROM perf_tx WHERE start >= ? GROUP BY band ORDER BY MAX(start) DESC').all(Date.now() - ms)
            : log.db.prepare('SELECT band FROM perf_rx WHERE at >= ? GROUP BY band ORDER BY MAX(at) DESC').all(Date.now() - ms)) as { band: string }[]).map((b) => b.band);
          const hasRef = (band: string) => !!log.db.prepare(`SELECT 1 FROM ${table} WHERE band = ? AND at >= ? LIMIT 1`).get(band, Math.floor(Date.now() / 1000) - 86400);
          // a band used in the last day with no neighbour data yet: fetch the whole day PSK Reporter still holds
          const fresh = (b: string) => !hasRef(b) && Date.now() - (tried.get(`${kind}|${b}`) ?? 0) > 6 * 3600_000;
          // the band in use now first, then the others used today
          const backfill = active(40 * 60_000).find(fresh) ?? active(86400_000).find(fresh);
          if (backfill) tried.set(`${kind}|${backfill}`, Date.now());
          const bands = active(40 * 60_000);
          if (backfill || bands.length) {
            const band = backfill ?? bands[rr[kind]++ % bands.length]!;
            const secs = backfill ? 86400 : 1500;
            // transmit side: the receiver that heard us most in that window and has not been asked in the last hour
            let via = '';
            if (kind === 'tx') {
              const rows = log.db.prepare('SELECT rx_call, COUNT(*) n FROM psk_reports WHERE call = ? AND band = ? AND at >= ? GROUP BY rx_call ORDER BY n DESC LIMIT 40')
                .all(call, band, Math.floor(Date.now() / 1000) - secs) as { rx_call: string }[];
              via = rows.map((x) => x.rx_call).find((c) => Date.now() - (asked.get(`${band}|${c}`) ?? 0) > 3600_000) ?? '';
              if (via) asked.set(`${band}|${via}`, Date.now());
            }
            const n = await pollNeighbours(log, kind, st.grid.slice(0, 4), band, call, secs, fetch, via);
            state.neighbours = { at: new Date().toISOString(), kind, band, stored: n, error: null, via: via || undefined };
          }
        }
      } catch (e) {
        if (slot === 0) state.error = (e as Error).message;
        else state.neighbours = { at: new Date().toISOString(), kind, band: '', stored: 0, error: (e as Error).message };
      }
      if (!stopped) { state.nextAt = Date.now() + EVERY_MS; timer = setTimeout(() => void tick(), EVERY_MS); timer.unref(); }
    };
    timer = setTimeout(() => void tick(), 5_000); timer.unref();
    return () => { stopped = true; clearTimeout(timer); };
  },
};
