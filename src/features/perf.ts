// Station performance: always collecting, so antenna changes are judged on data. The server records, around the clock
// and whether or not a page is open:
//   - who heard us: PSK Reporter (psk.ts, kept forever), Reverse Beacon Network skimmers (CW), wspr.live (WSPR);
//   - what we heard: every WSJT-X decode (perf_rx), the receive side of an antenna;
//   - each transmission: power set, forward watts, SWR, ALC (perf_tx); every Tune check (perf_tune);
//   - conditions: solar flux, A and K every hour (perf_solar), so a better night is not mistaken for a better antenna.
// Antenna variants (perf_variants) put the station's setups on a timeline with effective dates ("G5RV Jr, 90° inverted
// V, apex low near the roof, from 2026-12-08"). Nothing stores a variant id: each data point belongs to the variant in
// effect at its time, so moving an effective date re-files the data. Comparisons take any two periods (two variants,
// two days, two ranges) per band; the fairest number is the paired one: stations that heard us (or that we heard) in
// both periods, and how their SNR changed, with a bootstrap 95% range.
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { gridToLatLon, pathTo } from '../geo.js';
import { bandFromFreq } from '../qso.js';
import { liveStation, localDay } from '../stations.js';
import { WSPR_URL, WSPR_BANDS } from './rigs/lab.js';
import { Reply, type Feature } from './types.js';

const SCHEMA = `
CREATE TABLE IF NOT EXISTS perf_variants (
  id INTEGER PRIMARY KEY AUTOINCREMENT, station TEXT NOT NULL DEFAULT '', antenna_id INTEGER, name TEXT NOT NULL,
  details TEXT NOT NULL DEFAULT '', bands TEXT NOT NULL DEFAULT '', effective TEXT NOT NULL, notes TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS perf_tx (
  start INTEGER NOT NULL, end INTEGER NOT NULL, band TEXT NOT NULL, freq INTEGER NOT NULL, mode TEXT NOT NULL, msg TEXT NOT NULL DEFAULT '',
  watts REAL, fwd REAL, swr REAL, swr_peak REAL, alc REAL, PRIMARY KEY (start, band));
CREATE TABLE IF NOT EXISTS perf_tune (at INTEGER PRIMARY KEY, band TEXT NOT NULL, mode TEXT NOT NULL, watts REAL, points TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS perf_rx (
  at INTEGER NOT NULL, band TEXT NOT NULL, freq INTEGER NOT NULL, mode TEXT NOT NULL, call TEXT NOT NULL, grid TEXT NOT NULL DEFAULT '',
  snr INTEGER NOT NULL, dt REAL, PRIMARY KEY (at, band, call, freq)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS perf_rbn (
  at INTEGER NOT NULL, skimmer TEXT NOT NULL, freq REAL NOT NULL, band TEXT NOT NULL, mode TEXT NOT NULL, snr INTEGER, wpm INTEGER,
  PRIMARY KEY (at, skimmer, freq)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS perf_wspr (
  at INTEGER NOT NULL, band TEXT NOT NULL, freq INTEGER NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '', snr INTEGER NOT NULL,
  dbm INTEGER, PRIMARY KEY (at, rx_call, band)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS perf_wspr_ref (
  at INTEGER NOT NULL, band TEXT NOT NULL, rx_call TEXT NOT NULL, rx_grid TEXT NOT NULL DEFAULT '', ref_call TEXT NOT NULL, snr INTEGER NOT NULL,
  dbm INTEGER NOT NULL, PRIMARY KEY (at, band, rx_call, ref_call)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS perf_solar (at INTEGER PRIMARY KEY, sfi REAL, a REAL, k REAL, ssn REAL, xray TEXT);
CREATE INDEX IF NOT EXISTS perf_tx_band ON perf_tx(band, start);
CREATE INDEX IF NOT EXISTS perf_rx_band ON perf_rx(band, at);
CREATE INDEX IF NOT EXISTS perf_rbn_band ON perf_rbn(band, at);
CREATE INDEX IF NOT EXISTS perf_wspr_band ON perf_wspr(band, at);
`;

// ── Recording (called from wsjtx.ts, tune.ts, spots.ts, solar.ts) ───────────────────────────────────────────────

export function recordRx(log: Log, r: { at: number; band: string; freq: number; mode: string; call: string; grid: string | null; snr: number; dt: number }): void {
  if (!r.band || !r.call) return;
  log.db.prepare('INSERT OR IGNORE INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, ?)')
    .run(r.at, r.band.toUpperCase(), Math.round(r.freq), r.mode, r.call.toUpperCase(), r.grid ?? '', Math.round(r.snr), r.dt);
}

export function recordTx(log: Log, t: { start: number; end: number; band: string; freq: number; mode: string; msg: string; watts: number | null; fwd: number | null; swr: number | null; swrPeak: number | null; alc: number | null }): void {
  if (!t.band || t.end <= t.start) return;
  log.db.prepare('INSERT OR REPLACE INTO perf_tx (start, end, band, freq, mode, msg, watts, fwd, swr, swr_peak, alc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
    .run(t.start, t.end, t.band.toUpperCase(), Math.round(t.freq), t.mode, t.msg, t.watts, t.fwd, t.swr, t.swrPeak, t.alc);
}

export function recordTune(log: Log, t: { at: string; band: string; mode: string; watts: number; points: unknown[] }): void {
  if (!t.band) return;
  log.db.prepare('INSERT OR REPLACE INTO perf_tune (at, band, mode, watts, points) VALUES (?, ?, ?, ?, ?)').run(Date.parse(t.at), t.band.toUpperCase(), t.mode, t.watts, JSON.stringify(t.points));
}

export function recordRbn(log: Log, s: { time: string; spotter: string; freq: number; band: string; mode: string; snr?: number; wpm?: number }): void {
  log.db.prepare('INSERT OR IGNORE INTO perf_rbn (at, skimmer, freq, band, mode, snr, wpm) VALUES (?, ?, ?, ?, ?, ?, ?)')
    .run(Date.parse(s.time), s.spotter.toUpperCase().replace(/-#$/, ''), s.freq, s.band.toUpperCase(), s.mode, s.snr ?? null, s.wpm ?? null);
}

/** One row per hour (the latest reading in it). */
export function recordSolar(log: Log, s: { sfi: number | null; a: number | null; k: number | null; sunspots: number | null; xray: string }, at = Date.now()): void {
  log.db.prepare('INSERT OR REPLACE INTO perf_solar (at, sfi, a, k, ssn, xray) VALUES (?, ?, ?, ?, ?, ?)').run(Math.floor(at / 3600_000) * 3600_000, s.sfi, s.a, s.k, s.sunspots, s.xray);
}

/** The station's own WSPR spots from wspr.live since `fromMs`, all bands. Returns how many were new. */
export async function pollWspr(log: Log, call: string, fromMs: number, fetchFn: typeof fetch = fetch): Promise<number> {
  if (!/^[A-Z0-9/]{3,15}$/.test(call)) return 0;
  const ts = new Date(fromMs).toISOString().slice(0, 19).replace('T', ' ');
  const sql = `SELECT toUnixTimestamp(time), band, frequency, rx_sign, rx_loc, snr, power FROM wspr.rx WHERE tx_sign = '${call}' AND time >= '${ts}' ORDER BY time LIMIT 50000 FORMAT JSONCompact`;
  const res = await fetchFn(`${WSPR_URL()}?query=${encodeURIComponent(sql)}`, { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(60_000) });
  if (!res.ok) throw new Error(`wspr.live answered HTTP ${res.status}`);
  const rows = (JSON.parse(await res.text()) as { data?: unknown[][] }).data ?? [];
  const byCode = new Map(Object.entries(WSPR_BANDS).map(([k, v]) => [v, k.replace(' ', '')]));
  const ins = log.db.prepare('INSERT OR IGNORE INTO perf_wspr (at, band, freq, rx_call, rx_grid, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, ?)');
  let n = 0;
  for (const r of rows) {
    const band = byCode.get(Number(r[1])) ?? bandFromFreq(String(Number(r[2]) / 1e6)) ?? '';
    if (!band) continue;
    n += Number(ins.run(Number(r[0]) * 1000, band.toUpperCase(), Number(r[2]), String(r[3]).toUpperCase(), String(r[4] ?? ''), Number(r[5]), Number(r[6])).changes);
  }
  return n;
}

/**
 * WSPR neighbours: spots of other stations in our grid square by the same receiver, in the same 2-minute slot, on the
 * same band as one of ours since `fromMs`. WSPR carries each sender's power, so the comparison is exact.
 */
export async function pollWsprNeighbours(log: Log, call: string, grid4: string, fromMs: number, fetchFn: typeof fetch = fetch): Promise<number> {
  if (!/^[A-Z0-9/]{3,15}$/.test(call) || !/^[A-R]{2}\d{2}$/i.test(grid4)) return 0;
  const ts = new Date(fromMs).toISOString().slice(0, 19).replace('T', ' ');
  const sql = `SELECT toUnixTimestamp(time), band, rx_sign, rx_loc, tx_sign, snr, power FROM wspr.rx WHERE time >= '${ts}' AND tx_loc LIKE '${grid4.toUpperCase()}%' AND tx_sign != '${call}'`
    + ` AND (time, band, rx_sign) IN (SELECT time, band, rx_sign FROM wspr.rx WHERE tx_sign = '${call}' AND time >= '${ts}') LIMIT 100000 FORMAT JSONCompact`;
  const res = await fetchFn(`${WSPR_URL()}?query=${encodeURIComponent(sql)}`, { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(90_000) });
  if (!res.ok) throw new Error(`wspr.live answered HTTP ${res.status}`);
  const rows = (JSON.parse(await res.text()) as { data?: unknown[][] }).data ?? [];
  const byCode = new Map(Object.entries(WSPR_BANDS).map(([k, v]) => [v, k.replace(' ', '')]));
  const ins = log.db.prepare('INSERT OR IGNORE INTO perf_wspr_ref (at, band, rx_call, rx_grid, ref_call, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, ?)');
  let n = 0;
  for (const r of rows) {
    const band = byCode.get(Number(r[1]));
    if (!band) continue;
    n += Number(ins.run(Number(r[0]) * 1000, band.toUpperCase(), String(r[2]).toUpperCase(), String(r[3] ?? ''), String(r[4]).toUpperCase(), Number(r[5]), Number(r[6])).changes);
  }
  return n;
}

/**
 * Backfill from WSJT-X's ALL.TXT ("261209_061645    14.074 Rx FT8    -18  0.1 1652 K9ATX XQ3SK +12"): Rx lines become
 * decodes, Tx lines transmissions (power unknown). Returns counts.
 */
export function importAllTxt(log: Log, text: string, me: string): { rx: number; tx: number } {
  let rx = 0, tx = 0;
  const re = /^(\d{6})_(\d{6})\s+([\d.]+)\s+(Rx|Tx)\s+(\S+)\s+(-?\d+)\s+(-?[\d.]+)\s+(\d+)\s+(.*)$/;
  for (const line of text.split(/\r?\n/)) {
    const m = re.exec(line.trim());
    if (!m) continue;
    const [, d, t, mhz, dir, mode, snr, dt, df, msg] = m;
    const at = Date.UTC(2000 + Number(d!.slice(0, 2)), Number(d!.slice(2, 4)) - 1, Number(d!.slice(4, 6)), Number(t!.slice(0, 2)), Number(t!.slice(2, 4)), Number(t!.slice(4, 6)));
    const dial = Math.round(Number(mhz) * 1e6);
    const band = bandFromFreq(String(Number(mhz))) ?? '';
    if (!band) continue;
    if (dir === 'Tx') {
      const before = (log.db.prepare('SELECT COUNT(*) n FROM perf_tx').get() as { n: number }).n;
      recordTx(log, { start: at, end: at + 12_640, band, freq: dial + Number(df), mode: mode!, msg: msg!.trim(), watts: null, fwd: null, swr: null, swrPeak: null, alc: null });
      tx += (log.db.prepare('SELECT COUNT(*) n FROM perf_tx').get() as { n: number }).n - before;
      continue;
    }
    const p = senderOf(msg!.trim(), me);
    if (!p.call) continue;
    const r = log.db.prepare('INSERT OR IGNORE INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, ?)')
      .run(at, band.toUpperCase(), dial + Number(df), mode!, p.call, p.grid ?? '', Number(snr), Number(dt));
    rx += Number(r.changes);
  }
  return { rx, tx };
}

/** The sender of an FT8-style message and its grid if it carries one: "CQ DX K1ABC FN42" -> K1ABC FN42. */
export function senderOf(msg: string, me = ''): { call: string | null; grid: string | null } {
  const w = msg.toUpperCase().split(/\s+/).filter(Boolean);
  if (!w.length) return { call: null, grid: null };
  const isCall = (x: string) => /^[A-Z0-9/]*\d[A-Z0-9/]*$/.test(x) && /[A-Z]/.test(x) && x.length >= 3 && !/^[RS]?[+-]?\d+$/.test(x);
  let i = 1;
  if (w[0] === 'CQ') { i = w[1] && !isCall(w[1]) && w[2] ? 2 : 1; }
  const call = w[i] && isCall(w[i]!) ? w[i]!.replace(/[<>]/g, '') : null;
  const g = w[i + 1];
  const grid = g && /^[A-R]{2}\d{2}$/.test(g) && g !== 'RR73' ? g : null;
  if (call && me && call === me.toUpperCase()) return { call: null, grid: null };
  return { call, grid };
}

// ── Variants ─────────────────────────────────────────────────────────────────────────────────────────────────

export interface Variant { id: number; station: string; antennaId: number | null; name: string; details: string; bands: string[]; effective: string; notes: string; until: string | null; current: boolean }

interface VRow { id: number; station: string; antenna_id: number | null; name: string; details: string; bands: string; effective: string; notes: string }

export function listVariants(log: Log): Variant[] {
  const rows = log.db.prepare('SELECT id, station, antenna_id, name, details, bands, effective, notes FROM perf_variants ORDER BY effective, id').all() as unknown as VRow[];
  const vs = rows.map((r) => ({ id: r.id, station: r.station, antennaId: r.antenna_id, name: r.name, details: r.details, bands: r.bands ? r.bands.split(',') : [], effective: r.effective, notes: r.notes, until: null as string | null, current: false }));
  const overlaps = (a: string[], b: string[]) => !a.length || !b.length || a.some((x) => b.includes(x));
  const now = new Date().toISOString();
  for (const v of vs) {
    const next = vs.find((w) => w !== v && w.station === v.station && w.effective > v.effective && overlaps(v.bands, w.bands));
    v.until = next?.effective ?? null;
    v.current = v.effective <= now && (!v.until || v.until > now);
  }
  return vs.reverse();
}

function variantBody(b: Record<string, unknown>, cfg: Config): Omit<VRow, 'id'> {
  const name = String(b.name ?? '').trim();
  if (!name) throw new Bad('name: what the antenna setup is, e.g. "G5RV Jr, 90° inverted V"');
  const eff = String(b.effective ?? '').trim();
  const t = Date.parse(eff);
  if (!eff || !Number.isFinite(t)) throw new Bad('effective: a date or date-time');
  const bands = Array.isArray(b.bands) ? b.bands.map((x) => String(x).toUpperCase().replace(/\s+/g, '')).filter((x) => /^\d+(M|CM)$/.test(x)) : [];
  const station = String(b.station ?? '') || liveStation(cfg.stations)?.id || '';
  const aid = b.antennaId === null || b.antennaId === undefined || b.antennaId === '' ? null : Number(b.antennaId);
  return { station, antenna_id: Number.isInteger(aid) ? aid : null, name: name.slice(0, 120), details: String(b.details ?? '').slice(0, 2000), bands: bands.join(','), effective: new Date(t).toISOString(), notes: String(b.notes ?? '').slice(0, 2000) };
}

// ── Analysis ─────────────────────────────────────────────────────────────────────────────────────────────────

export interface Period { from: number; to: number; label: string; variant?: number; station?: string }

const median = (xs: number[]) => { if (!xs.length) return null; const s = [...xs].sort((a, b) => a - b); const m = s.length >> 1; return s.length % 2 ? s[m]! : (s[m - 1]! + s[m]!) / 2; };
const r1 = (x: number | null) => (x === null ? null : Math.round(x * 10) / 10);
const SECTORS = ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'];
const sector = (b: number) => SECTORS[Math.round(((b % 360) + 360) % 360 / 45) % 8]!;
const DIST = [[0, 1000, '< 1,000 km'], [1000, 3000, '1,000 to 3,000'], [3000, 6000, '3,000 to 6,000'], [6000, 99999, '6,000 km +']] as const;
/** SNR as if sent with 100 W: each doubling of power is worth about 3 dB at the far end. */
const adj100 = (snr: number, watts: number | null | undefined) => (watts && watts > 0 ? snr - 10 * Math.log10(watts / 100) : null);

/** Median of B minus A over paired items, with a 95% bootstrap range (seeded, so the page shows the same numbers). */
export function pairedDiff(diffs: number[]): { n: number; median: number | null; lo: number | null; hi: number | null } {
  if (!diffs.length) return { n: 0, median: null, lo: null, hi: null };
  let seed = 12345;
  const rnd = () => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed / 0x7fffffff; };
  const meds: number[] = [];
  for (let k = 0; k < 400; k++) meds.push(median(Array.from({ length: diffs.length }, () => diffs[Math.floor(rnd() * diffs.length)]!))!);
  meds.sort((a, b) => a - b);
  return { n: diffs.length, median: r1(median(diffs)), lo: diffs.length >= 5 ? r1(meds[Math.floor(meds.length * 0.025)]!) : null, hi: diffs.length >= 5 ? r1(meds[Math.ceil(meds.length * 0.975) - 1]!) : null };
}

interface Heard { call: string; at: number; snr: number | null; adj: number | null; grid: string }

function geoFor(cfg: Config) {
  const cache = new Map<string, { lat: number; lon: number } | null>();
  const stationAt = (ms: number) => liveStation(cfg.stations, localDay(ms));
  return (ms: number, grid: string): { km: number; bearing: number } | null => {
    const st = stationAt(ms);
    if (!st || !grid) return null;
    const key = st.grid;
    if (!cache.has(key)) cache.set(key, gridToLatLon(st.grid));
    const me = cache.get(key);
    const p = gridToLatLon(grid);
    return me && p ? pathTo(me, p) : null;
  };
}

/** Summary of one source (who heard us, or whom we heard) over a period. `buckets` = 10-minute windows with activity. */
function summarize(items: Heard[], geo: ReturnType<typeof geoFor>, buckets: number) {
  const calls = new Map<string, Heard[]>();
  for (const h of items) { const a = calls.get(h.call); if (a) a.push(h); else calls.set(h.call, [h]); }
  const per10 = new Map<number, Set<string>>();
  for (const h of items) { const k = Math.floor(h.at / 600_000); let s = per10.get(k); if (!s) per10.set(k, (s = new Set())); s.add(h.call); }
  const perBucket = buckets ? [...per10.values()].reduce((n, s) => n + s.size, 0) / buckets : null;
  const dist = DIST.map(([lo, hi, label]) => ({ label, stations: 0, lo, hi }));
  const sect = SECTORS.map((s) => ({ sector: s, stations: 0, snrs: [] as number[] }));
  let farthest: { call: string; km: number } | null = null;
  const kms: number[] = [];
  for (const [call, hs] of calls) {
    const g = hs.find((h) => h.grid)?.grid ?? '';
    const p = g ? geo(hs[0]!.at, g) : null;
    if (!p) continue;
    kms.push(p.km);
    dist.find((d) => p.km >= d.lo && p.km < d.hi)!.stations++;
    const sc = sect.find((s) => s.sector === sector(p.bearing))!;
    sc.stations++;
    const best = median(hs.map((h) => h.adj ?? h.snr).filter((x): x is number => x !== null));
    if (best !== null) sc.snrs.push(best);
    if (!farthest || p.km > farthest.km) farthest = { call, km: Math.round(p.km) };
  }
  const snrs = items.map((h) => h.snr).filter((x): x is number => x !== null);
  const adjs = items.map((h) => h.adj).filter((x): x is number => x !== null);
  return {
    reports: items.length, stations: calls.size, perActive10min: r1(perBucket),
    medianSnr: r1(median(snrs)), medianSnr100W: r1(median(adjs)),
    medianKm: kms.length ? Math.round(median(kms)!) : null, farthest,
    distance: dist.map(({ label, stations }) => ({ label, stations })),
    sectors: sect.map((s) => ({ sector: s.sector, stations: s.stations, medianSnr: r1(median(s.snrs)) })),
    byCall: calls,
  };
}

/** Paired comparison: for each station in both periods, its median SNR (power-adjusted when known) in B minus in A. */
function paired(a: Map<string, Heard[]>, b: Map<string, Heard[]>) {
  const diffs: number[] = [];
  for (const [call, ha] of a) {
    const hb = b.get(call);
    if (!hb) continue;
    const useAdj = ha.every((h) => h.adj !== null) && hb.every((h) => h.adj !== null);
    const va = median(ha.map((h) => (useAdj ? h.adj : h.snr)).filter((x): x is number => x !== null));
    const vb = median(hb.map((h) => (useAdj ? h.adj : h.snr)).filter((x): x is number => x !== null));
    if (va !== null && vb !== null) diffs.push(vb - va);
  }
  return pairedDiff(diffs);
}

/** Everything measured on one band in one period. */
function periodBand(cfg: Config, log: Log, p: Period, band: string, call: string) {
  const B = band.toUpperCase();
  const geo = geoFor(cfg);
  const inStation = (ms: number) => !p.station || liveStation(cfg.stations, localDay(ms))?.id === p.station;
  const tx = (log.db.prepare('SELECT start, end, freq, mode, watts, fwd, swr, swr_peak, alc FROM perf_tx WHERE band = ? AND start >= ? AND start < ? ORDER BY start').all(B, p.from, p.to) as
    { start: number; end: number; freq: number; mode: string; watts: number | null; fwd: number | null; swr: number | null; swr_peak: number | null; alc: number | null }[]).filter((t) => inStation(t.start));
  const txBuckets = new Set(tx.map((t) => Math.floor(t.start / 600_000)));
  // power at a moment: the transmission that covers it (reports are stamped with the time of our transmission)
  const wattsAt = (ms: number) => {
    let lo = 0, hi = tx.length - 1;
    while (lo <= hi) { const m = (lo + hi) >> 1; const t = tx[m]!; if (t.end + 20_000 < ms) lo = m + 1; else if (t.start - 20_000 > ms) hi = m - 1; else return t.watts; }
    return null;
  };
  const psk = (log.db.prepare('SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at < ?').all(call, B, Math.floor(p.from / 1000), Math.ceil(p.to / 1000)) as
    { rx_call: string; rx_grid: string; snr: number | null; at: number }[])
    .filter((r) => inStation(r.at * 1000))
    .map((r) => ({ call: r.rx_call, at: r.at * 1000, snr: r.snr, adj: r.snr === null ? null : adj100(r.snr, wattsAt(r.at * 1000)), grid: r.rx_grid }));
  const pskBuckets = new Set([...txBuckets, ...psk.map((h) => Math.floor(h.at / 600_000))]);
  const rbn = (log.db.prepare('SELECT skimmer, snr, at FROM perf_rbn WHERE band = ? AND at >= ? AND at < ?').all(B, p.from, p.to) as { skimmer: string; snr: number | null; at: number }[])
    .filter((r) => inStation(r.at)).map((r) => ({ call: r.skimmer, at: r.at, snr: r.snr, adj: null, grid: '' }));
  const wspr = (log.db.prepare('SELECT rx_call, rx_grid, snr, dbm, at FROM perf_wspr WHERE band = ? AND at >= ? AND at < ?').all(B, p.from, p.to) as { rx_call: string; rx_grid: string; snr: number; dbm: number | null; at: number }[])
    .filter((r) => inStation(r.at)).map((r) => ({ call: r.rx_call, at: r.at, snr: r.snr, adj: r.dbm === null ? null : r.snr - (r.dbm - 50), grid: r.rx_grid }));
  const rx = (log.db.prepare('SELECT call, grid, snr, at FROM perf_rx WHERE band = ? AND at >= ? AND at < ?').all(B, p.from, p.to) as { call: string; grid: string; snr: number; at: number }[])
    .filter((r) => inStation(r.at)).map((r) => ({ call: r.call, at: r.at, snr: r.snr, adj: null, grid: r.grid }));
  const rxBuckets = new Set(rx.map((h) => Math.floor(h.at / 600_000)));
  const bench = { tx: benchTx(cfg, log, p, B, call, wattsAt), rx: benchRx(cfg, log, p, B), wspr: benchWspr(cfg, log, p, B) };
  const tune = (log.db.prepare('SELECT at, watts, points FROM perf_tune WHERE band = ? AND at >= ? AND at < ? ORDER BY at').all(B, p.from, p.to) as { at: number; watts: number; points: string }[])
    .map((t) => ({ at: new Date(t.at).toISOString(), watts: t.watts, points: (JSON.parse(t.points) as { freq: number; swr: number | null }[]).map((x) => ({ freq: x.freq, swr: x.swr })) }));
  const qsos = (log.db.prepare("SELECT COUNT(*) n FROM qsos WHERE upper(band) = ? AND ts >= ? AND ts < ?").get(B, new Date(p.from).toISOString(), new Date(p.to).toISOString()) as { n: number }).n;
  const hours = Array.from({ length: 24 }, () => 0);
  for (const b of new Set([...txBuckets, ...rxBuckets])) hours[new Date(b * 600_000).getUTCHours()]! += 10;
  const swrs = tx.map((t) => t.swr).filter((x): x is number => x !== null);
  return {
    tx: {
      minutes: Math.round(tx.reduce((s, t) => s + (t.end - t.start), 0) / 60_000), transmissions: tx.length,
      watts: r1(median(tx.map((t) => t.watts).filter((x): x is number => x !== null))), fwd: r1(median(tx.map((t) => t.fwd).filter((x): x is number => x !== null))),
      swr: swrs.length ? Math.round(median(swrs)! * 100) / 100 : null, swrPeak: tx.some((t) => t.swr_peak !== null) ? Math.max(...tx.map((t) => t.swr_peak ?? 0)) : null,
      alc: r1(median(tx.map((t) => t.alc).filter((x): x is number => x !== null))),
    },
    psk: summarize(psk, geo, pskBuckets.size), rbn: summarize(rbn, geo, 0), wspr: summarize(wspr, geo, 0), rx: summarize(rx, geo, rxBuckets.size),
    tune, qsos, activeMinutes: hours.reduce((s, h) => s + h, 0), hours, bench,
  };
}

// ── Against the neighbours ────────────────────────────────────────────────────────────────────────────────────
// The fair test (the owner's rule: compare with similar stations, not across days). Each value is one receiver in one
// 10-minute window: the median over the neighbours it heard of (our SNR - theirs). Power-adjusted values put ours at
// 100 W (theirs is unknown on FT8, and steady enough to cancel between two periods); WSPR is exact both ways.

interface BenchSide { values: number[]; raw: number[]; sectors: Map<string, number[]>; dist: { near: number[]; far: number[] }; reach: number[]; refs: Set<string>; receivers: Set<string> }
/** Near paths (under 1,000 km: high-angle, one short hop) against far ones (low-angle, DX): where an antenna's height shows. */
export const NEAR_KM = 1000;
const place = (out: BenchSide, g: { km: number; bearing: number } | null, v: number) => {
  if (!g) return;
  const sc = sector(g.bearing); const a = out.sectors.get(sc); if (a) a.push(v); else out.sectors.set(sc, [v]);
  out.dist[g.km < NEAR_KM ? 'near' : 'far'].push(v);
};
const blank = (): BenchSide => ({ values: [], raw: [], sectors: new Map(), dist: { near: [], far: [] }, reach: [], refs: new Set(), receivers: new Set() });

function benchTx(cfg: Config, log: Log, p: Period, band: string, call: string, wattsAt: (ms: number) => number | null): BenchSide {
  const geo = geoFor(cfg);
  const mine = log.db.prepare('SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at < ? AND snr IS NOT NULL').all(call, band, Math.floor(p.from / 1000), Math.ceil(p.to / 1000)) as { rx_call: string; rx_grid: string; snr: number; at: number }[];
  const refs = log.db.prepare('SELECT rx_call, ref_call, snr, at FROM psk_ref_tx WHERE band = ? AND at >= ? AND at < ?').all(band, Math.floor(p.from / 1000) - 600, Math.ceil(p.to / 1000) + 600) as { rx_call: string; ref_call: string; snr: number; at: number }[];
  const byRx = new Map<string, typeof refs>();
  for (const r of refs) { const a = byRx.get(r.rx_call); if (a) a.push(r); else byRx.set(r.rx_call, [r]); }
  const cell = new Map<string, { adj: number[]; raw: number[]; grid: string; at: number }>();
  const out = blank();
  for (const m of mine) {
    const near = (byRx.get(m.rx_call) ?? []).filter((r) => Math.abs(r.at - m.at) <= 300);
    if (!near.length) continue;
    const w = wattsAt(m.at * 1000);
    const key = `${m.rx_call}|${Math.floor(m.at / 600)}`;
    let c = cell.get(key); if (!c) cell.set(key, (c = { adj: [], raw: [], grid: m.rx_grid, at: m.at * 1000 }));
    const best = new Map<string, number>(); // each neighbour once: its report nearest in time
    for (const r of near.sort((x, y) => Math.abs(x.at - m.at) - Math.abs(y.at - m.at))) if (!best.has(r.ref_call)) best.set(r.ref_call, r.snr);
    for (const [ref, snr] of best) { out.refs.add(ref); c.raw.push(m.snr - snr); const a = adj100(m.snr, w); if (a !== null) c.adj.push(a - snr); }
    out.receivers.add(m.rx_call);
  }
  for (const c of cell.values()) {
    const v = median(c.adj.length ? c.adj : c.raw)!; out.values.push(v); out.raw.push(median(c.raw)!);
    place(out, geo(c.at, c.grid), v);
  }
  // No transmit reach: neighbour reports come only from receivers that heard us (PSK Reporter has no
  // search for the senders in a grid), so counting receivers would always flatter us.
  return out;
}

function benchRx(cfg: Config, log: Log, p: Period, band: string): BenchSide {
  const mine = log.db.prepare('SELECT call, grid, snr, at FROM perf_rx WHERE band = ? AND at >= ? AND at < ?').all(band, p.from, p.to) as { call: string; grid: string; snr: number; at: number }[];
  // a sender's grid from any of its messages (reports and RR73 carry none)
  const gridOf = new Map<string, string>();
  for (const m of mine) if (m.grid) gridOf.set(m.call, m.grid);
  const geo = geoFor(cfg);
  const sectCell = new Map<string, number[]>();
  const refs = log.db.prepare('SELECT sender, rx_call, snr, at FROM psk_ref_rx WHERE band = ? AND at >= ? AND at < ?').all(band, Math.floor(p.from / 1000) - 60, Math.ceil(p.to / 1000) + 60) as { sender: string; rx_call: string; snr: number; at: number }[];
  const bySender = new Map<string, typeof refs>();
  for (const r of refs) { const a = bySender.get(r.sender); if (a) a.push(r); else bySender.set(r.sender, [r]); }
  const out = blank();
  const cell = new Map<string, number[]>();
  for (const m of mine) {
    const t = m.at / 1000;
    for (const r of bySender.get(m.call) ?? []) {
      if (Math.abs(r.at - t) > 30) continue;
      out.refs.add(r.rx_call);
      const key = `${r.rx_call}|${Math.floor(t / 600)}`;
      const c = cell.get(key); if (c) c.push(m.snr - r.snr); else cell.set(key, [m.snr - r.snr]);
      const g = gridOf.get(m.call) ? geo(m.at, gridOf.get(m.call)!) : null;
      if (g) { const k = `${Math.round(g.bearing)}|${Math.round(g.km)}|${key}`; const x = sectCell.get(k); if (x) x.push(m.snr - r.snr); else sectCell.set(k, [m.snr - r.snr]); }
    }
  }
  for (const v of cell.values()) { const x = median(v)!; out.values.push(x); out.raw.push(x); }
  for (const [k, v] of sectCell) { const [b, km] = k.split('|'); place(out, { bearing: Number(b), km: Number(km) }, median(v)!); }
  // decodes: in each 10-minute window we listened, our distinct senders over the typical neighbour receiver's
  const buckets = new Set(mine.map((m) => Math.floor(m.at / 600_000)));
  for (const b of buckets) {
    const lo = b * 600, hi = lo + 600;
    const me = new Set(mine.filter((m) => m.at >= lo * 1000 && m.at < hi * 1000).map((m) => m.call)).size;
    const per = new Map<string, Set<string>>();
    for (const r of refs) if (r.at >= lo && r.at < hi) { let x = per.get(r.rx_call); if (!x) per.set(r.rx_call, (x = new Set())); x.add(r.sender); }
    const counts = [...per.values()].map((x) => x.size).filter((x) => x > 0);
    if (counts.length && me) out.reach.push(me / median(counts)!);
  }
  return out;
}

function benchWspr(cfg: Config, log: Log, p: Period, band: string): BenchSide {
  const geo = geoFor(cfg);
  const rows = log.db.prepare(`SELECT w.rx_call, w.rx_grid, w.at, (w.snr - w.dbm) - (r.snr - r.dbm) AS d, r.ref_call FROM perf_wspr w JOIN perf_wspr_ref r
    ON r.at = w.at AND r.band = w.band AND r.rx_call = w.rx_call WHERE w.band = ? AND w.at >= ? AND w.at < ? AND w.dbm IS NOT NULL`).all(band, p.from, p.to) as { rx_call: string; rx_grid: string; at: number; d: number; ref_call: string }[];
  const out: BenchSide = { ...blank(), refs: new Set(rows.map((r) => r.ref_call)), receivers: new Set(rows.map((r) => r.rx_call)) };
  const cell = new Map<string, { d: number[]; grid: string; at: number }>();
  for (const r of rows) { const k = `${r.rx_call}|${Math.floor(r.at / 600_000)}`; const c = cell.get(k); if (c) c.d.push(r.d); else cell.set(k, { d: [r.d], grid: r.rx_grid, at: r.at }); }
  for (const c of cell.values()) {
    const x = median(c.d)!; out.values.push(x); out.raw.push(x);
    place(out, geo(c.at, c.grid), x);
  }
  return out;
}

const benchOut = (b: BenchSide) => ({
  pairs: b.values.length, neighbours: b.refs.size, receivers: b.receivers.size,
  ...(() => { const d = pairedDiff(b.values); return { advantage: d.median, lo: d.lo, hi: d.hi }; })(),
  advantageRaw: r1(median(b.raw)),
  reach: b.reach.length ? Math.round(median(b.reach)! * 100) / 100 : null, reachWindows: b.reach.length,
  sectors: SECTORS.map((s) => ({ sector: s, pairs: b.sectors.get(s)?.length ?? 0, advantage: r1(median(b.sectors.get(s) ?? [])) })),
});

/** B's standing minus A's, with a 95% bootstrap range (each period resampled on its own). */
export function shift(a: number[], b: number[]): { change: number | null; lo: number | null; hi: number | null } {
  if (!a.length || !b.length) return { change: null, lo: null, hi: null };
  let seed = 777;
  const rnd = () => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed / 0x7fffffff; };
  const res = (xs: number[]) => median(Array.from({ length: xs.length }, () => xs[Math.floor(rnd() * xs.length)]!))!;
  const ds: number[] = [];
  for (let k = 0; k < 400; k++) ds.push(res(b) - res(a));
  ds.sort((x, y) => x - y);
  const ok = a.length >= 5 && b.length >= 5;
  return { change: r1(median(b)! - median(a)!), lo: ok ? r1(ds[10]!) : null, hi: ok ? r1(ds[389]!) : null };
}

function solarIn(log: Log, p: Period) {
  const rows = log.db.prepare('SELECT sfi, a, k FROM perf_solar WHERE at >= ? AND at < ?').all(Math.floor(p.from / 3600_000) * 3600_000, p.to) as { sfi: number | null; a: number | null; k: number | null }[];
  const num = (k: 'sfi' | 'a' | 'k') => rows.map((r) => r[k]).filter((x): x is number => x !== null);
  return { hours: rows.length, sfi: r1(median(num('sfi'))), a: r1(median(num('a'))), kMax: num('k').length ? Math.max(...num('k')) : null };
}

const strip = <T extends { byCall: unknown }>(s: T) => { const { byCall: _b, ...rest } = s; return rest; };

export function compare(cfg: Config, log: Log, a: Period, b: Period, bands?: string[]) {
  const call = liveStation(cfg.stations)?.callsign ?? cfg.stations[0]?.callsign ?? '';
  const seen = (p: Period) => (log.db.prepare(`SELECT band FROM perf_tx WHERE start >= ? AND start < ? UNION SELECT band FROM perf_rx WHERE at >= ? AND at < ?
    UNION SELECT upper(band) FROM psk_reports WHERE call = ? AND at >= ? AND at < ? UNION SELECT band FROM perf_wspr WHERE at >= ? AND at < ? UNION SELECT band FROM perf_rbn WHERE at >= ? AND at < ?`)
    .all(p.from, p.to, p.from, p.to, call, Math.floor(p.from / 1000), Math.ceil(p.to / 1000), p.from, p.to, p.from, p.to) as { band: string }[]).map((r) => r.band).filter(Boolean);
  const list = bands?.length ? bands.map((x) => x.toUpperCase()) : [...new Set([...seen(a), ...seen(b)])].sort((x, y) => parseFloat(y) - parseFloat(x));
  const out = list.map((band) => {
    const A = periodBand(cfg, log, a, band, call), Bp = periodBand(cfg, log, b, band, call);
    const overlap = A.hours.reduce((s, h, i) => s + Math.min(h, Bp.hours[i]!), 0);
    return {
      band,
      a: { ...A, psk: strip(A.psk), rbn: strip(A.rbn), wspr: strip(A.wspr), rx: strip(A.rx), bench: { tx: benchOut(A.bench.tx), rx: benchOut(A.bench.rx), wspr: benchOut(A.bench.wspr) } },
      b: { ...Bp, psk: strip(Bp.psk), rbn: strip(Bp.rbn), wspr: strip(Bp.wspr), rx: strip(Bp.rx), bench: { tx: benchOut(Bp.bench.tx), rx: benchOut(Bp.bench.rx), wspr: benchOut(Bp.bench.wspr) } },
      // the headline: how B's standing against the neighbours differs from A's
      change: {
        tx: shift(A.bench.tx.values, Bp.bench.tx.values), rx: shift(A.bench.rx.values, Bp.bench.rx.values), wspr: shift(A.bench.wspr.values, Bp.bench.wspr.values),
        txReach: shift(A.bench.tx.reach, Bp.bench.tx.reach), rxReach: shift(A.bench.rx.reach, Bp.bench.rx.reach),
      },
      paired: { psk: paired(A.psk.byCall, Bp.psk.byCall), rbn: paired(A.rbn.byCall, Bp.rbn.byCall), wspr: paired(A.wspr.byCall, Bp.wspr.byCall), rx: paired(A.rx.byCall, Bp.rx.byCall) },
      // share of active time at the same hours of the UTC day (propagation follows the clock)
      sameHours: Math.min(A.activeMinutes, Bp.activeMinutes) ? Math.round((overlap / Math.min(A.activeMinutes, Bp.activeMinutes)) * 100) : null,
    };
  });
  return { a: { ...a, solar: solarIn(log, a) }, b: { ...b, solar: solarIn(log, b) }, bands: out };
}

// ── Scorecard: one or two numbers ────────────────────────────────────────────────────────────────────────────
// "How good is the station next to the neighbours", as a percentage of their signal power: 100% = even,
// 50% = 3 dB behind, 200% = 3 dB ahead. Transmit pools PSK Reporter (same receiver, same minutes, ours at 100 W) and
// WSPR (exact power); receive is our SNR minus a neighbour receiver's for the same sender at the same moment.

export const pct = (db: number | null) => (db === null ? null : Math.round(100 * 10 ** (db / 10)));
function scoreOf(values: number[], neighbours: number, receivers: number) {
  const d = pairedDiff(values);
  return { db: r1(d.median), lo: d.lo, hi: d.hi, pct: pct(d.median), pctLo: pct(d.lo), pctHi: pct(d.hi), pairs: values.length, neighbours, receivers };
}

type Pool = { tx: number[]; rx: number[]; wspr: number[]; txN: Set<string>; rxN: Set<string>; wsprN: Set<string>; txR: Set<string>; reach: number[];
  near: { tx: number[]; rx: number[] }; far: { tx: number[]; rx: number[] }; sect: Map<string, { tx: number[]; rx: number[] }> };
const pool = (): Pool => ({ tx: [], rx: [], wspr: [], txN: new Set(), rxN: new Set(), wsprN: new Set(), txR: new Set(), reach: [],
  near: { tx: [], rx: [] }, far: { tx: [], rx: [] }, sect: new Map(SECTORS.map((x) => [x, { tx: [], rx: [] }])) });

function collect(cfg: Config, log: Log, p: Period, call: string, list: string[]) {
  const all = pool();
  const per = list.map((band) => {
    const r = periodBand(cfg, log, p, band, call);
    const t = r.bench.tx, w = r.bench.wspr, x = r.bench.rx;
    const tx = [...t.values, ...w.values];
    all.tx.push(...tx); all.rx.push(...x.values); all.wspr.push(...w.values); all.reach.push(...x.reach);
    for (const n of t.refs) all.txN.add(n);
    for (const n of w.refs) { all.txN.add(n); all.wsprN.add(n); }
    for (const n of x.refs) all.rxN.add(n);
    for (const n of [...t.receivers, ...w.receivers]) all.txR.add(n);
    for (const [k, v] of [...t.sectors, ...w.sectors]) all.sect.get(k)!.tx.push(...v);
    for (const [k, v] of x.sectors) all.sect.get(k)!.rx.push(...v);
    all.near.tx.push(...t.dist.near, ...w.dist.near); all.far.tx.push(...t.dist.far, ...w.dist.far);
    all.near.rx.push(...x.dist.near); all.far.rx.push(...x.dist.far);
    return { band, tx: scoreOf(tx, new Set([...t.refs, ...w.refs]).size, new Set([...t.receivers, ...w.receivers]).size), rx: scoreOf(x.values, x.refs.size, 0),
      decodes: x.reach.length ? Math.round(median(x.reach)! * 100) : null, txMinutes: r.tx.minutes, watts: r.tx.watts };
  }).filter((b) => b.tx.pairs || b.rx.pairs || b.txMinutes);
  return { all, per };
}

const bandsIn = (log: Log, p: Period) => (log.db.prepare(`SELECT band FROM perf_tx WHERE start >= ? AND start < ? UNION SELECT band FROM perf_rx WHERE at >= ? AND at < ?
    UNION SELECT band FROM perf_wspr WHERE at >= ? AND at < ?`).all(p.from, p.to, p.from, p.to, p.from, p.to) as { band: string }[]).map((r) => r.band).filter(Boolean);

/** The scorecard for a period; for an antenna variant, also the change from the variant before it (automatic). */
export function scorecard(cfg: Config, log: Log, p: Period, bands?: string[]) {
  const call = liveStation(cfg.stations)?.callsign ?? cfg.stations[0]?.callsign ?? '';
  const pick = (q: Period) => (bands?.length ? bands.map((x) => x.toUpperCase()) : [...new Set(bandsIn(log, q))]).sort((x, y) => parseFloat(y) - parseFloat(x));
  const { all, per } = collect(cfg, log, p, call, pick(p));
  const m = (xs: number[]) => r1(median(xs));
  const sideScore = (xs: number[]) => ({ db: m(xs), pct: pct(m(xs)), pairs: xs.length });
  // the variant before this one (the one that ended when this began), judged the same way
  let previous: null | { label: string; variant: number; tx: ReturnType<typeof shift>; rx: ReturnType<typeof shift>; nearTx: ReturnType<typeof shift>; farTx: ReturnType<typeof shift> } = null;
  if (p.variant) {
    const vs = listVariants(log), cur = vs.find((v) => v.id === p.variant);
    const prev = cur && vs.find((v) => v.until === cur.effective && v.id !== cur.id);
    if (prev) {
      const q = parsePeriod(log, `v:${prev.id}`);
      const before = collect(cfg, log, q, call, bands?.length ? pick(q) : [...new Set([...pick(q), ...pick(p)])]).all;
      previous = { label: prev.name, variant: prev.id, tx: shift(before.tx, all.tx), rx: shift(before.rx, all.rx), nearTx: shift(before.near.tx, all.near.tx), farTx: shift(before.far.tx, all.far.tx) };
    }
  }
  return {
    period: p,
    tx: scoreOf(all.tx, all.txN.size, all.txR.size),
    wspr: scoreOf(all.wspr, all.wsprN.size, 0),
    rx: { ...scoreOf(all.rx, all.rxN.size, 0), decodes: all.reach.length ? Math.round(median(all.reach)! * 100) : null },
    distance: [
      { key: 'near', label: `Near (under ${NEAR_KM.toLocaleString('en-US')} km)`, tx: sideScore(all.near.tx), rx: sideScore(all.near.rx) },
      { key: 'far', label: `Far (${NEAR_KM.toLocaleString('en-US')} km and more)`, tx: sideScore(all.far.tx), rx: sideScore(all.far.rx) },
    ],
    sectors: SECTORS.map((x) => { const v = all.sect.get(x)!; return { sector: x, tx: sideScore(v.tx), rx: sideScore(v.rx) }; }),
    bands: per,
    previous,
  };
}

/** Day by day (station-local days) for one band: the trend view, variants marked by the page. */
export function daily(cfg: Config, log: Log, band: string, days: number) {
  const call = liveStation(cfg.stations)?.callsign ?? cfg.stations[0]?.callsign ?? '';
  const out = [];
  const today = localDay();
  for (let i = days - 1; i >= 0; i--) {
    const day = localDay(Date.now() - i * 86400_000);
    const from = dayStart(day), to = dayStart(nextDay(day));
    const r = periodBand(cfg, log, { from, to, label: day }, band, call);
    if (!r.tx.transmissions && !r.rx.reports && !r.psk.reports && !r.wspr.reports && !r.rbn.reports && day !== today) continue;
    const s = solarIn(log, { from, to, label: day });
    const bt = benchOut(r.bench.tx), br = benchOut(r.bench.rx), bw = benchOut(r.bench.wspr);
    out.push({ day, vsTx: bt.advantage, vsTxPairs: bt.pairs, vsTxReach: bt.reach, vsRx: br.advantage, vsRxPairs: br.pairs, vsRxReach: br.reach, vsWspr: bw.advantage, vsWsprPairs: bw.pairs, txMinutes: r.tx.minutes, watts: r.tx.watts, swr: r.tx.swr, qsos: r.qsos,
      heardBy: r.psk.stations + r.wspr.stations + r.rbn.stations, heardPer10: r.psk.perActive10min, snr100W: r.psk.medianSnr100W ?? r.wspr.medianSnr100W, farthestKm: Math.max(r.psk.farthest?.km ?? 0, r.wspr.farthest?.km ?? 0) || null,
      heard: r.rx.stations, heardPer10Rx: r.rx.perActive10min, rxSnr: r.rx.medianSnr, sfi: s.sfi, kMax: s.kMax });
  }
  return out;
}

/** Midnight of a station-local day, in ms (the server's TZ, like localDay). */
export function dayStart(day: string): number {
  const [y, m, d] = day.split('-').map(Number);
  let t = Date.UTC(y!, m! - 1, d!, 12); // noon UTC is the same calendar day everywhere in the Americas and Europe
  while (localDay(t) === day) t -= 3600_000;
  while (localDay(t) !== day) t += 60_000;
  return t;
}
const nextDay = (day: string) => { const [y, m, d] = day.split('-').map(Number); return new Date(Date.UTC(y!, m! - 1, d! + 1)).toISOString().slice(0, 10); };

/** "v:3", "d:2026-12-08" (a station-local day), or "r:<from ISO>,<to ISO>". */
export function parsePeriod(log: Log, s: string): Period {
  if (s.startsWith('v:')) {
    const v = listVariants(log).find((x) => x.id === Number(s.slice(2)));
    if (!v) throw new Bad(`no variant ${s.slice(2)}`);
    return { from: Date.parse(v.effective), to: v.until ? Date.parse(v.until) : Date.now(), label: v.name, variant: v.id, station: v.station || undefined };
  }
  if (s.startsWith('d:') && /^\d{4}-\d{2}-\d{2}$/.test(s.slice(2))) { const d = s.slice(2); return { from: dayStart(d), to: dayStart(nextDay(d)), label: d }; }
  if (s.startsWith('r:')) {
    const [f, t] = s.slice(2).split(',').map((x) => Date.parse(x));
    if (Number.isFinite(f) && Number.isFinite(t) && t! > f!) return { from: f!, to: t!, label: `${new Date(f!).toISOString().slice(0, 16)} to ${new Date(t!).toISOString().slice(0, 16)}` };
  }
  throw new Bad('a period is v:<variant id>, d:<YYYY-MM-DD> or r:<from>,<to>');
}

/** What has been collected, per source: rows, the latest, and since when. */
export function collectionStatus(log: Log, call: string) {
  const q = (sql: string, ...a: (string | number)[]) => log.db.prepare(sql).get(...a) as { n: number; first: number | null; last: number | null };
  const iso = (x: number | null, s = 1) => (x ? new Date(x * s).toISOString() : null);
  const f = (name: string, r: { n: number; first: number | null; last: number | null }, s = 1) => ({ source: name, rows: r.n, first: iso(r.first, s), last: iso(r.last, s) });
  return [
    f('PSK Reporter (who heard you)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM psk_reports WHERE call = ?', call), 1000),
    f('Reverse Beacon (CW skimmers)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM perf_rbn')),
    f('WSPR (wspr.live)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM perf_wspr')),
    f('Decodes you heard (WSJT-X)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM perf_rx')),
    f('Transmissions (power, SWR, ALC)', q('SELECT COUNT(*) n, MIN(start) first, MAX(start) last FROM perf_tx')),
    f('Tune checks', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM perf_tune')),
    f('Neighbours heard by the same receivers (PSK)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM psk_ref_tx'), 1000),
    f('Neighbour receivers (PSK)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM psk_ref_rx'), 1000),
    f('WSPR neighbours, same slot and receiver', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM perf_wspr_ref')),
    f('Solar conditions (hourly)', q('SELECT COUNT(*) n, MIN(at) first, MAX(at) last FROM perf_solar')),
  ];
}

class Bad extends Error {}
const wrap = (fn: (c: Parameters<NonNullable<Feature['routes']>[number]['handle']>[0]) => unknown) => async (c: Parameters<NonNullable<Feature['routes']>[number]['handle']>[0]) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new Reply(400, { error: e.message }); throw e; }
};
const obj = async (c: { body: () => Promise<unknown> }) => { const b = await c.body(); if (!b || typeof b !== 'object') throw new Bad('send JSON'); return b as Record<string, unknown>; };

const wsprState = { okAt: null as string | null, error: null as string | null };
export const wsprHealth = () => wsprState;

export const perf: Feature = {
  name: 'perf',
  schema: SCHEMA,
  routes: [
    { method: 'GET', path: '/api/perf/variants', handle: ({ log }) => ({ variants: listVariants(log) }) },
    {
      method: 'POST', path: '/api/perf/variants', handle: wrap(async (c) => {
        const v = variantBody(await obj(c), c.cfg);
        const r = c.log.db.prepare('INSERT INTO perf_variants (station, antenna_id, name, details, bands, effective, notes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)')
          .run(v.station, v.antenna_id, v.name, v.details, v.bands, v.effective, v.notes, new Date().toISOString());
        return { id: Number(r.lastInsertRowid), variants: listVariants(c.log) };
      }),
    },
    {
      method: 'PUT', path: /^\/api\/perf\/variants\/(?<id>\d+)$/, handle: wrap(async (c) => {
        const v = variantBody(await obj(c), c.cfg);
        const r = c.log.db.prepare('UPDATE perf_variants SET station = ?, antenna_id = ?, name = ?, details = ?, bands = ?, effective = ?, notes = ? WHERE id = ?')
          .run(v.station, v.antenna_id, v.name, v.details, v.bands, v.effective, v.notes, Number(c.params.id));
        if (!r.changes) return new Reply(404, { error: 'no such variant' });
        return { variants: listVariants(c.log) };
      }),
    },
    {
      method: 'DELETE', path: /^\/api\/perf\/variants\/(?<id>\d+)$/, handle: ({ log, params }) => {
        log.db.prepare('DELETE FROM perf_variants WHERE id = ?').run(Number(params.id));
        return { variants: listVariants(log) };
      },
    },
    { method: 'GET', path: '/api/perf/status', handle: ({ cfg, log }) => ({ sources: collectionStatus(log, liveStation(cfg.stations)?.callsign ?? ''), wspr: wsprState }) },
    {
      method: 'GET', path: '/api/perf/compare', handle: wrap(({ cfg, log, url }) => {
        const a = parsePeriod(log, url.searchParams.get('a') ?? ''), b = parsePeriod(log, url.searchParams.get('b') ?? '');
        const bands = (url.searchParams.get('band') ?? '').split(',').map((x) => x.trim()).filter(Boolean);
        return compare(cfg, log, a, b, bands);
      }),
    },
    {
      method: 'GET', path: '/api/perf/score', handle: wrap(({ cfg, log, url }) => {
        const p = parsePeriod(log, url.searchParams.get('p') ?? '');
        const bands = (url.searchParams.get('band') ?? '').split(',').map((x) => x.trim()).filter(Boolean);
        return scorecard(cfg, log, p, bands);
      }),
    },
    {
      method: 'GET', path: '/api/perf/daily', handle: wrap(({ cfg, log, url }) => {
        const band = url.searchParams.get('band') ?? '';
        if (!/^\d+(M|CM)$/i.test(band)) throw new Bad('band, e.g. 40M');
        return { band: band.toUpperCase(), days: daily(cfg, log, band, Math.max(2, Math.min(366, Number(url.searchParams.get('days')) || 60))), variants: listVariants(log) };
      }),
    },
    {
      method: 'POST', path: '/api/perf/import-all', handle: wrap(async (c) => {
        const b = await c.body();
        const text = typeof b === 'string' ? b : String((b as { text?: unknown })?.text ?? '');
        if (!text) throw new Bad('send the text of ALL.TXT');
        return importAllTxt(c.log, text, liveStation(c.cfg.stations)?.callsign ?? '');
      }),
    },
  ],
  start: (cfg, log) => {
    if (process.env.W1GIV_WSPR_POLL === 'off') return;
    let timer: NodeJS.Timeout | undefined, first = true;
    const tick = async () => {
      const call = liveStation(cfg.stations)?.callsign ?? cfg.stations[0]?.callsign ?? '';
      try {
        const last = (log.db.prepare('SELECT MAX(at) m FROM perf_wspr').get() as { m: number | null }).m;
        const from = first || !last ? Date.now() - 30 * 86400_000 : last - 3 * 3600_000;
        const n = await pollWspr(log, call, from);
        const grid = liveStation(cfg.stations)?.grid.slice(0, 4) ?? '';
        if ((n || first) && grid) await pollWsprNeighbours(log, call, grid, from);
        first = false; wsprState.okAt = new Date().toISOString(); wsprState.error = null;
      } catch (e) { wsprState.error = (e as Error).message; }
      timer = setTimeout(() => void tick(), 30 * 60_000); timer.unref();
    };
    timer = setTimeout(() => void tick(), 20_000); timer.unref();
    return () => clearTimeout(timer);
  },
};
