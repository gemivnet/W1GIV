// Station performance: always collecting, so antenna changes are judged on data. The server records, around the clock
// and whether or not a page is open:
//   - who heard us: PSK Reporter (psk.ts, kept forever), Reverse Beacon Network skimmers (CW), wspr.live (WSPR);
//   - what we heard: every WSJT-X decode (perf_rx), the receive side of an antenna;
//   - each transmission: power set, forward watts, SWR, ALC (perf_tx); every Tune check (perf_tune);
//   - conditions: solar flux, A and K every hour (perf_solar), so a better night is not mistaken for a better antenna.
// Antenna variants (perf_variants) put the station's setups on a timeline with effective dates ("Dipole, flat top at
// 25 ft, from 2026-01-10"). Nothing stores a variant id: each data point belongs to the variant in effect at its time
// on its band, so moving an effective date re-files the data. Every figure is "us minus a neighbour" (a station in our
// grid square, same receiver or same sender, same minutes), so propagation cancels; a change between two periods is
// paired per neighbour. Ranges are cluster bootstraps (neighbours, then hours), since one neighbour or one slot
// gives many values that are not independent.
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { gridToLatLon, pathTo } from '../geo.js';
import { bandFromFreq } from '../qso.js';
import { liveStation, localDay } from '../stations.js';
import { WSPR_URL, WSPR_BANDS } from './rigs/lab.js';
import { ensureRefColumns } from './psk.js';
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
 * Backfill from WSJT-X's ALL.TXT ("260110_031230    14.074 Rx FT8    -15  0.2 1200 K0AAA N0ZZZ -08"): Rx lines become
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

const covers = (v: { bands: string[] }, band: string) => !v.bands.length || v.bands.includes(band.toUpperCase());
const overlaps = (a: string[], b: string[]) => !a.length || !b.length || a.some((x) => b.includes(x));

export function listVariants(log: Log): Variant[] {
  const rows = log.db.prepare('SELECT id, station, antenna_id, name, details, bands, effective, notes FROM perf_variants ORDER BY effective, id').all() as unknown as VRow[];
  const vs = rows.map((r) => ({ id: r.id, station: r.station, antennaId: r.antenna_id, name: r.name, details: r.details, bands: r.bands ? r.bands.split(',').filter((x) => /^\d+(M|CM)$/.test(x)) : [], effective: r.effective, notes: r.notes, until: null as string | null, current: false }));
  const now = new Date().toISOString();
  for (const v of vs) {
    const next = vs.find((w) => w !== v && w.station === v.station && w.effective > v.effective && overlaps(v.bands, w.bands));
    v.until = next?.effective ?? null;
    v.current = v.effective <= now && (!v.until || v.until > now);
  }
  return vs.reverse();
}

/** On one band, the time a variant was in effect: from its date until the next variant of the same station that covers the band. */
function variantSpan(vs: Variant[], v: Variant, band: string): { from: number; to: number } | null {
  if (!covers(v, band)) return null;
  const next = vs.filter((w) => w !== v && w.station === v.station && w.effective > v.effective && covers(w, band)).sort((a, b) => a.effective.localeCompare(b.effective))[0];
  return { from: Date.parse(v.effective), to: next ? Date.parse(next.effective) : Date.now() };
}

/** On one band, the variant in use before this one (same station, the latest earlier one that covers the band). */
function variantBefore(vs: Variant[], v: Variant, band: string): Variant | undefined {
  return vs.filter((w) => w !== v && w.station === v.station && w.effective < v.effective && covers(w, band)).sort((a, b) => b.effective.localeCompare(a.effective))[0];
}

function variantBody(b: Record<string, unknown>, cfg: Config): Omit<VRow, 'id'> {
  const name = String(b.name ?? '').trim();
  if (!name) throw new Bad('name: what the antenna setup is, e.g. "Dipole, flat top at 25 ft"');
  const eff = String(b.effective ?? '').trim();
  const t = Date.parse(eff);
  if (!eff || !Number.isFinite(t)) throw new Bad('effective: a date or date-time');
  const bands = Array.isArray(b.bands) ? b.bands.map((x) => String(x).toUpperCase().replace(/\s+/g, '')).filter((x) => /^\d+(M|CM)$/.test(x)) : [];
  const station = String(b.station ?? '') || liveStation(cfg.stations)?.id || '';
  const aid = b.antennaId === null || b.antennaId === undefined || b.antennaId === '' ? null : Number(b.antennaId);
  return { station, antenna_id: Number.isInteger(aid) ? aid : null, name: name.slice(0, 120), details: String(b.details ?? '').slice(0, 2000), bands: bands.join(','), effective: new Date(t).toISOString(), notes: String(b.notes ?? '').slice(0, 2000) };
}

// ── Analysis ─────────────────────────────────────────────────────────────────────────────────────────────────

/** A period. A variant's period is worked out per band (its bands, its station, until the next variant on that band). */
export interface Period { from: number; to: number; label: string; variant?: number; station?: string; bands?: string[] }

const median = (xs: number[]) => { if (!xs.length) return null; const s = [...xs].sort((a, b) => a - b); const m = s.length >> 1; return s.length % 2 ? s[m]! : (s[m - 1]! + s[m]!) / 2; };
const r1 = (x: number | null) => (x === null ? null : Math.round(x * 10) / 10);
const SECTORS = ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'];
const sector = (b: number) => SECTORS[Math.round(((b % 360) + 360) % 360 / 45) % 8]!;
const DIST = [[0, 1000, '< 1,000 km'], [1000, 3000, '1,000 to 3,000'], [3000, 6000, '3,000 to 6,000'], [6000, 99999, '6,000 km +']] as const;
/** Near paths (under 1,000 km: high-angle, one short hop) against far ones (low-angle, DX): where an antenna's height shows. */
export const NEAR_KM = 1000;
/** A figure needs this many different neighbours and different hours before it is shown as a percentage. */
export const MIN_NEIGHBOURS = 3, MIN_HOURS = 3;
/** Differences smaller than this are called even: FT8 SNR comes in whole dB and decoders differ by about that much. */
export const DEAD_DB = 1;
const modeOk = (a: string | null | undefined, b: string | null | undefined) => !a || !b || a.toUpperCase() === b.toUpperCase();

/**
 * Power into the feed line during a transmission: the measured forward power less what the SWR sends back. Only
 * without a meter reading is the power set on the radio used (flagged); with neither, the transmission has no power.
 */
export function feedPower(t: { watts: number | null; fwd: number | null; swr: number | null }): { w: number; measured: boolean } | null {
  if (t.fwd !== null && t.fwd > 0) {
    const g = t.swr !== null && t.swr > 1 ? (t.swr - 1) / (t.swr + 1) : 0;
    return { w: t.fwd * (1 - g * g), measured: true };
  }
  if (t.watts !== null && t.watts > 0) return { w: t.watts, measured: false };
  return null;
}
/** SNR as if 100 W reached the feed line: SNR in 2500 Hz scales with power, so 10·log10 of the ratio. */
const adj100 = (snr: number, w: number) => snr - 10 * Math.log10(w / 100);

/** A station-local day runs from noon to noon, so an evening's operating stays in one day. */
const HOUR_FMT = new Map<string, Intl.DateTimeFormat>();
function localHour(t: number): number {
  const tz = process.env.TZ || undefined, key = tz ?? '';
  let f = HOUR_FMT.get(key);
  if (!f) {
    try { f = new Intl.DateTimeFormat('en-GB', { timeZone: tz, hour: '2-digit', hourCycle: 'h23' }); } catch { f = new Intl.DateTimeFormat('en-GB', { hour: '2-digit', hourCycle: 'h23' }); }
    HOUR_FMT.set(key, f);
  }
  return Number(f.formatToParts(new Date(t)).find((p) => p.type === 'hour')?.value ?? 0) % 24;
}
const shiftDay = (day: string, n: number) => { const [y, m, d] = day.split('-').map(Number); return new Date(Date.UTC(y!, m! - 1, d! + n)).toISOString().slice(0, 10); };
/** Local midnight of a calendar day, in ms (the server's TZ, like localDay). */
function midnight(day: string): number {
  const [y, m, d] = day.split('-').map(Number);
  let t = Date.UTC(y!, m! - 1, d!, 12); // noon UTC is the same calendar day everywhere in the Americas and Europe
  while (localDay(t) === day) t -= 3600_000;
  while (localDay(t) !== day) t += 60_000;
  return t;
}
/** The start of a station day: local noon of that date. */
export function dayStart(day: string): number {
  let t = midnight(day);
  for (let i = 0; i < 16 && localHour(t) < 12; i++) t += 3600_000;
  return t;
}
/** The station day a moment belongs to (before local noon it is still the day before). */
export function stationDay(ms = Date.now()): string { const d = localDay(ms); return localHour(ms) < 12 ? shiftDay(d, -1) : d; }

/** One comparison: our SNR minus one neighbour's, for one far station (receiver or sender), in one 10-minute slot. */
export interface Cell { v: number; nbr: string; far: string; slot: number; hour: number; band: string; geo: { km: number; bearing: number } | null }

/** Groups raw differences into cells (the median within each) so every cell has one neighbour, one far station, one slot. */
function cellsOf(raw: { v: number; nbr: string; far: string; atMs: number; band: string; geo: Cell['geo'] }[]): Cell[] {
  const by = new Map<string, { vs: number[]; r: (typeof raw)[number] }>();
  for (const r of raw) {
    const k = `${r.band}|${r.nbr}|${r.far}|${Math.floor(r.atMs / 600_000)}`;
    const e = by.get(k); if (e) e.vs.push(r.v); else by.set(k, { vs: [r.v], r });
  }
  return [...by.values()].map(({ vs, r }) => ({ v: median(vs)!, nbr: r.nbr, far: r.far, slot: Math.floor(r.atMs / 600_000), hour: Math.floor(r.atMs / 3600_000), band: r.band, geo: r.geo }));
}

const lcg = (seed: number) => () => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed / 0x7fffffff; };
const pick = <T>(xs: T[], rnd: () => number) => xs[Math.floor(rnd() * xs.length)]!;
const quant = (sorted: number[], q: number) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.round(q * (sorted.length - 1))))]!;
/** Cells grouped by neighbour, then by hour: the clusters the bootstrap resamples. */
const clusters = (cells: Cell[]) => {
  const by = new Map<string, Map<number, number[]>>();
  for (const c of cells) { let h = by.get(c.nbr); if (!h) by.set(c.nbr, (h = new Map())); const a = h.get(c.hour); if (a) a.push(c.v); else h.set(c.hour, [c.v]); }
  return [...by.values()].map((h) => [...h.values()]);
};
/** One cluster-bootstrap draw: neighbours with replacement, then each one's hours with replacement. */
const draw = (cl: number[][][], rnd: () => number) => { const out: number[] = []; for (let i = 0; i < cl.length; i++) { const hs = pick(cl, rnd); for (let j = 0; j < hs.length; j++) out.push(...pick(hs, rnd)); } return out; };

/** Cluster-bootstrap 95% range of the median (seeded, so the page shows the same numbers on every load). */
export function clusterRange(cells: Cell[], reps = 600): { lo: number; hi: number } | null {
  if (!cells.length) return null;
  const cl = clusters(cells), rnd = lcg(12345), meds: number[] = [];
  for (let k = 0; k < reps; k++) meds.push(median(draw(cl, rnd))!);
  meds.sort((a, b) => a - b);
  return { lo: quant(meds, 0.025), hi: quant(meds, 0.975) };
}

export type Word = 'ahead' | 'behind' | 'even' | 'unclear';
/** The one rule for words: ahead or behind only when the 95% range is clear of zero and the median is 1 dB or more away. */
export function wordFor(m: number, lo: number, hi: number): Word {
  if (lo > 0 && m >= DEAD_DB) return 'ahead';
  if (hi < 0 && m <= -DEAD_DB) return 'behind';
  if (lo >= -DEAD_DB && hi <= DEAD_DB) return 'even';
  return 'unclear';
}

export const pct = (db: number | null) => (db === null ? null : Math.round(100 * 10 ** (db / 10)));

export interface Judged {
  db: number | null; lo: number | null; hi: number | null; pct: number | null; pctLo: number | null; pctHi: number | null; word: Word | null; ok: boolean;
  pairs: number; neighbours: string[]; hours: number; receivers: number; needed: number | null;
}
/**
 * Standing against the neighbours from a set of cells: the median, a cluster-bootstrap range, a percentage of their
 * signal power, and the evidence. Shown as a number only with MIN_NEIGHBOURS neighbours over MIN_HOURS hours;
 * otherwise `needed` estimates how many more comparisons would give a range of about ±2 dB.
 */
export function judge(cells: Cell[]): Judged {
  const neighbours = [...new Set(cells.map((c) => c.nbr))].sort();
  const hours = new Set(cells.map((c) => c.hour)).size, receivers = new Set(cells.map((c) => c.far)).size;
  const ok = neighbours.length >= MIN_NEIGHBOURS && hours >= MIN_HOURS;
  const vs = cells.map((c) => c.v);
  const m = median(vs);
  const r = ok ? clusterRange(cells) : null;
  let needed: number | null = null;
  if (!ok) {
    const mean = vs.length ? vs.reduce((s, x) => s + x, 0) / vs.length : 0;
    const sd = vs.length >= 5 ? Math.sqrt(vs.reduce((s, x) => s + (x - mean) ** 2, 0) / (vs.length - 1)) : 6;
    needed = Math.max(0, Math.ceil(((1.96 * 1.25 * Math.max(sd, 4)) / 2) ** 2) - vs.length);
  }
  const db = ok ? r1(m) : null, lo = r ? r1(r.lo) : null, hi = r ? r1(r.hi) : null;
  return { db, lo, hi, pct: pct(db), pctLo: pct(lo), pctHi: pct(hi), word: ok && m !== null && r ? wordFor(m, r.lo, r.hi) : null, ok, pairs: cells.length, neighbours, hours, receivers, needed };
}

export interface Change { change: number | null; lo: number | null; hi: number | null; word: Word | null; neighbours: string[]; bands: string[] }
/**
 * B minus A, paired: on each band, for each neighbour in both periods, the change in our standing against that one
 * neighbour (so a different mix of neighbours cannot pass for a better antenna); the median over neighbours per band,
 * then the bands averaged with equal weights. The range resamples neighbours, then hours in each period.
 */
export function pairedChange(a: Cell[], b: Cell[]): Change {
  const group = (cs: Cell[]) => { const m = new Map<string, Map<string, Map<number, number[]>>>(); for (const c of cs) { let x = m.get(c.band); if (!x) m.set(c.band, (x = new Map())); let y = x.get(c.nbr); if (!y) x.set(c.nbr, (y = new Map())); const z = y.get(c.hour); if (z) z.push(c.v); else y.set(c.hour, [c.v]); } return m; };
  const A = group(a), B = group(b);
  const per: { band: string; nbrs: { nbr: string; a: number[][]; b: number[][] }[] }[] = [];
  for (const [band, an] of A) {
    const bn = B.get(band); if (!bn) continue;
    const nbrs = [...an.keys()].filter((n) => bn.has(n)).sort().map((n) => ({ nbr: n, a: [...an.get(n)!.values()], b: [...bn.get(n)!.values()] }));
    if (nbrs.length) per.push({ band, nbrs });
  }
  const neighbours = [...new Set(per.flatMap((p) => p.nbrs.map((n) => n.nbr)))].sort();
  const bands = per.map((p) => p.band);
  if (!per.length) return { change: null, lo: null, hi: null, word: null, neighbours, bands };
  const flat = (hs: number[][]) => hs.flat();
  const est = (f: (n: { a: number[][]; b: number[][] }) => number) => per.reduce((s, p) => s + median(p.nbrs.map(f))!, 0) / per.length;
  const change = est((n) => median(flat(n.b))! - median(flat(n.a))!);
  const pairsN = per.reduce((s, p) => s + p.nbrs.length, 0);
  if (pairsN < MIN_NEIGHBOURS) return { change: r1(change), lo: null, hi: null, word: null, neighbours, bands };
  const rnd = lcg(777), ds: number[] = [];
  for (let k = 0; k < 600; k++) {
    let s = 0;
    for (const p of per) {
      const d: number[] = [];
      for (let i = 0; i < p.nbrs.length; i++) {
        const n = pick(p.nbrs, rnd);
        const ra: number[] = [], rb: number[] = [];
        for (let j = 0; j < n.a.length; j++) ra.push(...pick(n.a, rnd));
        for (let j = 0; j < n.b.length; j++) rb.push(...pick(n.b, rnd));
        d.push(median(rb)! - median(ra)!);
      }
      s += median(d)!;
    }
    ds.push(s / per.length);
  }
  ds.sort((x, y) => x - y);
  const lo = quant(ds, 0.025), hi = quant(ds, 0.975);
  return { change: r1(change), lo: r1(lo), hi: r1(hi), word: wordFor(change, lo, hi), neighbours, bands };
}

function geoFor(cfg: Config) {
  const cache = new Map<string, { lat: number; lon: number } | null>();
  return (ms: number, grid: string): { km: number; bearing: number } | null => {
    const st = liveStation(cfg.stations, localDay(ms));
    if (!st || !grid) return null;
    if (!cache.has(st.grid)) cache.set(st.grid, gridToLatLon(st.grid));
    const me = cache.get(st.grid);
    const p = gridToLatLon(grid);
    return me && p ? pathTo(me, p) : null;
  };
}

interface TxRow { start: number; end: number; freq: number; mode: string; watts: number | null; fwd: number | null; swr: number | null; swr_peak: number | null; alc: number | null }
/** The transmissions on a band in a span and the feed-line power at a moment (reports are stamped with our slot). */
function txOf(log: Log, band: string, from: number, to: number, inStation: (ms: number) => boolean) {
  const tx = (log.db.prepare('SELECT start, end, freq, mode, watts, fwd, swr, swr_peak, alc FROM perf_tx WHERE band = ? AND start >= ? AND start < ? ORDER BY start').all(band, from - 60_000, to) as unknown as TxRow[]).filter((t) => inStation(t.start));
  const powerAt = (ms: number) => {
    let lo = 0, hi = tx.length - 1;
    while (lo <= hi) { const m = (lo + hi) >> 1; const t = tx[m]!; if (t.end + 20_000 < ms) lo = m + 1; else if (t.start - 20_000 > ms) hi = m - 1; else return feedPower(t); }
    return null;
  };
  return { tx: tx.filter((t) => t.start >= from), powerAt };
}

type Span = { from: number; to: number; station?: string };
interface BandData {
  psk: Cell[]; wspr: Cell[]; rx: Cell[];
  power: { measured: number; setOnly: number; none: number };
  decodes: { ratio: number; slot: number }[];
}

/** Every comparison against the neighbours on one band in one span. */
function bandData(cfg: Config, log: Log, s: Span, band: string, call: string): BandData {
  ensureRefColumns(log);
  const B = band.toUpperCase();
  const geo = geoFor(cfg);
  const inStation = (ms: number) => !s.station || liveStation(cfg.stations, localDay(ms))?.id === s.station;
  const { powerAt } = txOf(log, B, s.from, s.to, inStation);
  const fs = Math.floor(s.from / 1000), ts = Math.ceil(s.to / 1000);
  // transmit, PSK Reporter: same receiver within 5 minutes, ours as if 100 W reached the feed line
  const power = { measured: 0, setOnly: 0, none: 0 };
  const mine = (log.db.prepare('SELECT rx_call, rx_grid, snr, at, mode FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at < ? AND snr IS NOT NULL').all(call, B, fs, ts) as { rx_call: string; rx_grid: string; snr: number; at: number; mode: string }[])
    .filter((m) => inStation(m.at * 1000));
  const refs = log.db.prepare('SELECT rx_call, ref_call, snr, at, mode FROM psk_ref_tx WHERE band = ? AND at >= ? AND at < ?').all(B, fs - 600, ts + 600) as { rx_call: string; ref_call: string; snr: number; at: number; mode: string | null }[];
  const byRx = new Map<string, typeof refs>();
  for (const r of refs) { const a = byRx.get(r.rx_call); if (a) a.push(r); else byRx.set(r.rx_call, [r]); }
  const rawTx: Parameters<typeof cellsOf>[0] = [];
  for (const m of mine) {
    const near = (byRx.get(m.rx_call) ?? []).filter((r) => Math.abs(r.at - m.at) <= 300 && modeOk(m.mode, r.mode));
    if (!near.length) continue;
    const p = powerAt(m.at * 1000);
    if (!p) { power.none++; continue; }
    if (p.measured) power.measured++; else power.setOnly++;
    const best = new Map<string, number>(); // each neighbour once: its report nearest in time
    for (const r of near.sort((x, y) => Math.abs(x.at - m.at) - Math.abs(y.at - m.at))) if (!best.has(r.ref_call)) best.set(r.ref_call, r.snr);
    const g = geo(m.at * 1000, m.rx_grid);
    for (const [ref, snr] of best) rawTx.push({ v: adj100(m.snr, p.w) - snr, nbr: ref, far: m.rx_call, atMs: m.at * 1000, band: B, geo: g });
  }
  // WSPR: same receiver, same 2-minute slot, both declared powers
  const ws = (log.db.prepare(`SELECT w.rx_call, w.rx_grid, w.at, (w.snr - w.dbm) - (r.snr - r.dbm) AS d, r.ref_call FROM perf_wspr w JOIN perf_wspr_ref r
    ON r.at = w.at AND r.band = w.band AND r.rx_call = w.rx_call WHERE w.band = ? AND w.at >= ? AND w.at < ? AND w.dbm IS NOT NULL`).all(B, s.from, s.to) as { rx_call: string; rx_grid: string; at: number; d: number; ref_call: string }[])
    .filter((r) => inStation(r.at));
  const rawW = ws.map((r) => ({ v: r.d, nbr: r.ref_call, far: r.rx_call, atMs: r.at, band: B, geo: geo(r.at, r.rx_grid) }));
  // receive: the same sender decoded by us and by a neighbour receiver within 30 seconds, same mode
  const heard = (log.db.prepare('SELECT call, grid, snr, at, mode, freq FROM perf_rx WHERE band = ? AND at >= ? AND at < ?').all(B, s.from, s.to) as { call: string; grid: string; snr: number; at: number; mode: string; freq: number }[])
    .filter((m) => inStation(m.at));
  const gridOf = new Map<string, string>();
  for (const m of heard) if (m.grid) gridOf.set(m.call, m.grid);
  const rrefs = log.db.prepare('SELECT sender, rx_call, snr, at, mode, freq FROM psk_ref_rx WHERE band = ? AND at >= ? AND at < ?').all(B, fs - 60, ts + 60) as { sender: string; rx_call: string; snr: number; at: number; mode: string | null; freq: number | null }[];
  const bySender = new Map<string, typeof rrefs>();
  for (const r of rrefs) { const a = bySender.get(r.sender); if (a) a.push(r); else bySender.set(r.sender, [r]); }
  const rawRx: Parameters<typeof cellsOf>[0] = [];
  for (const m of heard) {
    const t = m.at / 1000;
    const g = gridOf.get(m.call) ? geo(m.at, gridOf.get(m.call)!) : null;
    for (const r of bySender.get(m.call) ?? []) if (Math.abs(r.at - t) <= 30 && modeOk(m.mode, r.mode)) rawRx.push({ v: m.snr - r.snr, nbr: r.rx_call, far: m.call, atMs: m.at, band: B, geo: g });
  }
  // decodes: in 10-minute windows we only listened (no transmission at all) and a neighbour query covered in full,
  // our distinct senders over the typical neighbour receiver's, same mode and within our receive passband
  const decodes: BandData['decodes'] = [];
  const cov = log.db.prepare("SELECT from_s, to_s FROM psk_ref_cov WHERE kind = 'rx' AND band = ? AND to_s >= ? AND from_s <= ?").all(B, fs, ts) as { from_s: number; to_s: number }[];
  if (cov.length) {
    const anyTx = log.db.prepare('SELECT 1 FROM perf_tx WHERE start < ? AND end > ? LIMIT 1');
    const slots = new Map<number, typeof heard>();
    for (const m of heard) { const k = Math.floor(m.at / 600_000); const a = slots.get(k); if (a) a.push(m); else slots.set(k, [m]); }
    for (const [k, ms] of slots) {
      const lo = k * 600, hi = lo + 600;
      if (!cov.some((c) => c.from_s <= lo && c.to_s >= hi)) continue;
      if (anyTx.get(hi * 1000, lo * 1000)) continue;
      const mode = ms[0]!.mode, f0 = median(ms.map((m) => m.freq))!;
      const me = new Set(ms.filter((m) => modeOk(m.mode, mode)).map((m) => m.call)).size;
      const per = new Map<string, Set<string>>();
      for (const r of rrefs) {
        if (r.at < lo || r.at >= hi || !r.mode || r.freq === null || r.mode.toUpperCase() !== mode.toUpperCase() || Math.abs(r.freq - f0) > 2500) continue;
        let x = per.get(r.rx_call); if (!x) per.set(r.rx_call, (x = new Set())); x.add(r.sender);
      }
      const counts = [...per.values()].map((x) => x.size);
      if (counts.length && me) decodes.push({ ratio: me / median(counts)!, slot: k });
    }
  }
  return { psk: cellsOf(rawTx), wspr: cellsOf(rawW), rx: cellsOf(rawRx), power, decodes };
}

/** Raw figures for one band in one span: context only, they move with propagation. */
function context(cfg: Config, log: Log, s: Span, band: string, call: string) {
  const B = band.toUpperCase();
  const geo = geoFor(cfg);
  const inStation = (ms: number) => !s.station || liveStation(cfg.stations, localDay(ms))?.id === s.station;
  const { tx, powerAt } = txOf(log, B, s.from, s.to, inStation);
  const fs = Math.floor(s.from / 1000), ts = Math.ceil(s.to / 1000);
  type H = { call: string; at: number; snr: number | null; adj: number | null; grid: string };
  const psk: H[] = (log.db.prepare('SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at < ?').all(call, B, fs, ts) as { rx_call: string; rx_grid: string; snr: number | null; at: number }[])
    .filter((r) => inStation(r.at * 1000))
    .map((r) => { const p = powerAt(r.at * 1000); return { call: r.rx_call, at: r.at * 1000, snr: r.snr, adj: r.snr === null || !p ? null : adj100(r.snr, p.w), grid: r.rx_grid }; });
  const rbn: H[] = (log.db.prepare('SELECT skimmer, snr, at FROM perf_rbn WHERE band = ? AND at >= ? AND at < ?').all(B, s.from, s.to) as { skimmer: string; snr: number | null; at: number }[])
    .filter((r) => inStation(r.at)).map((r) => ({ call: r.skimmer, at: r.at, snr: r.snr, adj: null, grid: '' }));
  const wspr: H[] = (log.db.prepare('SELECT rx_call, rx_grid, snr, dbm, at FROM perf_wspr WHERE band = ? AND at >= ? AND at < ?').all(B, s.from, s.to) as { rx_call: string; rx_grid: string; snr: number; dbm: number | null; at: number }[])
    .filter((r) => inStation(r.at)).map((r) => ({ call: r.rx_call, at: r.at, snr: r.snr, adj: r.dbm === null ? null : r.snr - (r.dbm - 50), grid: r.rx_grid }));
  const rx: H[] = (log.db.prepare('SELECT call, grid, snr, at FROM perf_rx WHERE band = ? AND at >= ? AND at < ?').all(B, s.from, s.to) as { call: string; grid: string; snr: number; at: number }[])
    .filter((r) => inStation(r.at)).map((r) => ({ call: r.call, at: r.at, snr: r.snr, adj: null, grid: r.grid }));
  const txBuckets = new Set(tx.map((t) => Math.floor(t.start / 600_000)));
  const rxBuckets = new Set(rx.map((h) => Math.floor(h.at / 600_000)));
  const summarize = (items: H[], buckets: number) => {
    const calls = new Map<string, H[]>();
    for (const h of items) { const a = calls.get(h.call); if (a) a.push(h); else calls.set(h.call, [h]); }
    const per10 = new Map<number, Set<string>>();
    for (const h of items) { const k = Math.floor(h.at / 600_000); let x = per10.get(k); if (!x) per10.set(k, (x = new Set())); x.add(h.call); }
    const dist = DIST.map(([lo, hi, label]) => ({ label, stations: 0, lo, hi }));
    let farthest: { call: string; km: number } | null = null;
    const kms: number[] = [];
    for (const [c, hs] of calls) {
      const g = hs.find((h) => h.grid)?.grid ?? '';
      const p = g ? geo(hs[0]!.at, g) : null;
      if (!p) continue;
      kms.push(p.km);
      dist.find((d) => p.km >= d.lo && p.km < d.hi)!.stations++;
      if (!farthest || p.km > farthest.km) farthest = { call: c, km: Math.round(p.km) };
    }
    return {
      reports: items.length, stations: calls.size, calls: [...calls.keys()],
      perActive10min: buckets ? r1([...per10.values()].reduce((n, x) => n + x.size, 0) / buckets) : null,
      medianSnr: r1(median(items.map((h) => h.snr).filter((x): x is number => x !== null))), medianSnr100W: r1(median(items.map((h) => h.adj).filter((x): x is number => x !== null))),
      medianKm: kms.length ? Math.round(median(kms)!) : null, farthest, distance: dist.map(({ label, stations }) => ({ label, stations })),
    };
  };
  const tune = (log.db.prepare('SELECT at, watts, points FROM perf_tune WHERE band = ? AND at >= ? AND at < ? ORDER BY at').all(B, s.from, s.to) as { at: number; watts: number; points: string }[])
    .map((t) => ({ at: new Date(t.at).toISOString(), watts: t.watts, points: (JSON.parse(t.points) as { freq: number; swr: number | null }[]).map((x) => ({ freq: x.freq, swr: x.swr })) }));
  const qsos = (log.db.prepare('SELECT COUNT(*) n FROM qsos WHERE upper(band) = ? AND ts >= ? AND ts < ?').get(B, new Date(s.from).toISOString(), new Date(s.to).toISOString()) as { n: number }).n;
  const hours = Array.from({ length: 24 }, () => 0);
  for (const b of new Set([...txBuckets, ...rxBuckets])) hours[new Date(b * 600_000).getUTCHours()]! += 10;
  const swrs = tx.map((t) => t.swr).filter((x): x is number => x !== null);
  const pw = tx.map((t) => feedPower(t));
  const out = {
    tx: {
      minutes: Math.round(tx.reduce((n, t) => n + (t.end - t.start), 0) / 60_000), transmissions: tx.length,
      watts: r1(median(tx.map((t) => t.watts).filter((x): x is number => x !== null))), fwd: r1(median(tx.map((t) => t.fwd).filter((x): x is number => x !== null))),
      measured: pw.filter((p) => p?.measured).length, setOnly: pw.filter((p) => p && !p.measured).length, noPower: pw.filter((p) => !p).length,
      swr: swrs.length ? Math.round(median(swrs)! * 100) / 100 : null, swrPeak: tx.some((t) => t.swr_peak !== null) ? Math.max(...tx.map((t) => t.swr_peak ?? 0)) : null,
      alc: r1(median(tx.map((t) => t.alc).filter((x): x is number => x !== null))),
    },
    psk: summarize(psk, new Set([...txBuckets, ...psk.map((h) => Math.floor(h.at / 600_000))]).size), rbn: summarize(rbn, 0), wspr: summarize(wspr, 0), rx: summarize(rx, rxBuckets.size),
    tune, qsos, activeMinutes: hours.reduce((n, h) => n + h, 0), hours,
  };
  return out;
}
const dropCalls = <T extends { calls: string[] }>(x: T) => { const { calls: _c, ...rest } = x; return rest; };

/** The span of a period on one band (a variant's own, per band), or null when the variant does not cover it. */
function spanOf(log: Log, p: Period, band: string, vs?: Variant[]): Span | null {
  if (p.bands?.length && !p.bands.includes(band.toUpperCase())) return null;
  if (!p.variant) return { from: p.from, to: p.to, station: p.station };
  const list = vs ?? listVariants(log), v = list.find((x) => x.id === p.variant);
  if (!v) return null;
  const s = variantSpan(list, v, band);
  return s ? { ...s, station: v.station || undefined } : null;
}

const bandsIn = (log: Log, from: number, to: number, call: string) => (log.db.prepare(`SELECT band FROM perf_tx WHERE start >= ? AND start < ? UNION SELECT band FROM perf_rx WHERE at >= ? AND at < ?
    UNION SELECT upper(band) FROM psk_reports WHERE call = ? AND at >= ? AND at < ? UNION SELECT band FROM perf_wspr WHERE at >= ? AND at < ?`)
  .all(from, to, from, to, call, Math.floor(from / 1000), Math.ceil(to / 1000), from, to) as { band: string }[]).map((r) => r.band).filter(Boolean);
const byFreq = (x: string, y: string) => parseFloat(y) - parseFloat(x);
const callOf = (cfg: Config) => liveStation(cfg.stations)?.callsign ?? cfg.stations[0]?.callsign ?? '';

/** The bands of a period: the ones asked for, else every band with activity in it (a variant's own bands only). */
function bandsOf(log: Log, p: Period, call: string, asked?: string[]): string[] {
  // a variant can run on past its listed end on bands the next variant does not cover, so look to now
  const list = asked?.length ? asked.map((x) => x.toUpperCase()) : [...new Set(bandsIn(log, p.from, p.variant ? Date.now() : p.to, call))];
  return list.filter((b) => !p.bands?.length || p.bands.includes(b)).sort(byFreq);
}

/** Transmit headline source: WSPR (both declared powers) when it has enough, else PSK Reporter. Never both pooled. */
const txSource = (psk: Judged, wspr: Judged): 'wspr' | 'psk' => (wspr.ok ? 'wspr' : psk.ok ? 'psk' : wspr.pairs > psk.pairs ? 'wspr' : 'psk');

function placed(cells: Cell[]) {
  return {
    near: judge(cells.filter((c) => c.geo && c.geo.km < NEAR_KM)), far: judge(cells.filter((c) => c.geo && c.geo.km >= NEAR_KM)),
    sectors: SECTORS.map((x) => ({ sector: x, j: judge(cells.filter((c) => c.geo && sector(c.geo.bearing) === x)) })),
    unplaced: cells.filter((c) => !c.geo).length,
  };
}

const decodesOf = (d: { ratio: number }[]) => (d.length >= 3 ? { pct: Math.round(median(d.map((x) => x.ratio))! * 100), windows: d.length } : { pct: null, windows: d.length });

export function compare(cfg: Config, log: Log, a: Period, b: Period, bands?: string[]) {
  const call = callOf(cfg), vs = listVariants(log);
  const list = bands?.length ? bands.map((x) => x.toUpperCase()).sort(byFreq) : [...new Set([...bandsOf(log, a, call), ...bandsOf(log, b, call)])].sort(byFreq);
  const out = list.map((band) => {
    const sa = spanOf(log, a, band, vs), sb = spanOf(log, b, band, vs);
    if (!sa || !sb) return null;
    const A = bandData(cfg, log, sa, band, call), B = bandData(cfg, log, sb, band, call);
    const ca = context(cfg, log, sa, band, call), cb = context(cfg, log, sb, band, call);
    const overlap = ca.hours.reduce((n, h, i) => n + Math.min(h, cb.hours[i]!), 0);
    const side = (d: BandData, c: typeof ca) => ({
      psk: judge(d.psk), wspr: judge(d.wspr), rx: judge(d.rx), decodes: decodesOf(d.decodes), power: d.power,
      tx: c.tx, psk_: dropCalls(c.psk), rbn: dropCalls(c.rbn), wspr_: dropCalls(c.wspr), rx_: dropCalls(c.rx), qsos: c.qsos, tune: c.tune, activeMinutes: c.activeMinutes,
    });
    return {
      band, a: side(A, ca), b: side(B, cb),
      change: { psk: pairedChange(A.psk, B.psk), wspr: pairedChange(A.wspr, B.wspr), rx: pairedChange(A.rx, B.rx) },
      sameHours: Math.min(ca.activeMinutes, cb.activeMinutes) ? Math.round((overlap / Math.min(ca.activeMinutes, cb.activeMinutes)) * 100) : null,
    };
  }).filter((x): x is NonNullable<typeof x> => x !== null);
  return { a: { ...a, solar: solarIn(log, a) }, b: { ...b, solar: solarIn(log, b) }, bands: out };
}

function solarIn(log: Log, p: { from: number; to: number }) {
  const rows = log.db.prepare('SELECT sfi, a, k FROM perf_solar WHERE at >= ? AND at < ?').all(Math.floor(p.from / 3600_000) * 3600_000, p.to) as { sfi: number | null; a: number | null; k: number | null }[];
  const num = (k: 'sfi' | 'a' | 'k') => rows.map((r) => r[k]).filter((x): x is number => x !== null);
  return { hours: rows.length, sfi: r1(median(num('sfi'))), a: r1(median(num('a'))), kMax: num('k').length ? Math.max(...num('k')) : null };
}

// ── Scorecard: one or two numbers ────────────────────────────────────────────────────────────────────────────
// "How good is the station next to the neighbours", as a percentage of their signal power: 100% = even, 50% = 3 dB
// behind, 200% = 3 dB ahead. Transmit is WSPR (declared powers both ways) when it has enough neighbours and hours,
// else PSK Reporter (our antenna as if 100 W reached the feed line, theirs as they run it); the other is a second line.

export function scorecard(cfg: Config, log: Log, p: Period, bands?: string[]) {
  const call = callOf(cfg), vs = listVariants(log);
  const all = { psk: [] as Cell[], wspr: [] as Cell[], rx: [] as Cell[], decodes: [] as { ratio: number }[], power: { measured: 0, setOnly: 0, none: 0 } };
  const per = bandsOf(log, p, call, bands).map((band) => {
    const s = spanOf(log, p, band, vs);
    if (!s) return null;
    const d = bandData(cfg, log, s, band, call);
    const c = context(cfg, log, s, band, call);
    all.psk.push(...d.psk); all.wspr.push(...d.wspr); all.rx.push(...d.rx); all.decodes.push(...d.decodes);
    for (const k of ['measured', 'setOnly', 'none'] as const) all.power[k] += d.power[k];
    const psk = judge(d.psk), wspr = judge(d.wspr), src = txSource(psk, wspr);
    return { band, span: s, data: d, row: { band, source: src, tx: src === 'wspr' ? wspr : psk, psk, wspr, rx: judge(d.rx), decodes: decodesOf(d.decodes), txMinutes: c.tx.minutes, watts: c.tx.fwd ?? c.tx.watts } };
  }).filter((x): x is NonNullable<typeof x> => x !== null && (x.row.psk.pairs > 0 || x.row.wspr.pairs > 0 || x.row.rx.pairs > 0 || x.row.txMinutes > 0));
  const psk = judge(all.psk), wspr = judge(all.wspr), source = txSource(psk, wspr);
  const txCells = source === 'wspr' ? all.wspr : all.psk;
  const ptx = placed(txCells), prx = placed(all.rx);
  // the variant before, per band (the latest earlier variant of the same station on that band), paired per neighbour
  let previous: null | { label: string; variants: number[]; source: 'wspr' | 'psk'; tx: Change; other: Change; rx: Change; near: Change; far: Change } = null;
  const cur = p.variant ? vs.find((v) => v.id === p.variant) : undefined;
  if (cur) {
    const before = { psk: [] as Cell[], wspr: [] as Cell[], rx: [] as Cell[] }, after = { psk: [] as Cell[], wspr: [] as Cell[], rx: [] as Cell[] };
    const used: Variant[] = [];
    for (const x of per) {
      const pv = variantBefore(vs, cur, x.band);
      const ps = pv && variantSpan(vs, pv, x.band);
      if (!pv || !ps) continue;
      if (!used.includes(pv)) used.push(pv);
      const d = bandData(cfg, log, { ...ps, station: pv.station || undefined }, x.band, call);
      before.psk.push(...d.psk); before.wspr.push(...d.wspr); before.rx.push(...d.rx);
      after.psk.push(...x.data.psk); after.wspr.push(...x.data.wspr); after.rx.push(...x.data.rx);
    }
    if (used.length) {
      const cw = pairedChange(before.wspr, after.wspr), cp = pairedChange(before.psk, after.psk);
      const src: 'wspr' | 'psk' = cw.lo !== null ? 'wspr' : 'psk';
      const near = (cs: Cell[]) => cs.filter((c) => c.geo && c.geo.km < NEAR_KM), far = (cs: Cell[]) => cs.filter((c) => c.geo && c.geo.km >= NEAR_KM);
      previous = {
        label: used.map((v) => v.name).join(' / '), variants: used.map((v) => v.id), source: src, tx: src === 'wspr' ? cw : cp, other: src === 'wspr' ? cp : cw, rx: pairedChange(before.rx, after.rx),
        near: pairedChange(near(before[src]), near(after[src])), far: pairedChange(far(before[src]), far(after[src])),
      };
    }
  }
  const rows = per.map((x) => x.row);
  return {
    period: p, source,
    tx: txCells === all.wspr ? wspr : psk, psk, wspr,
    rx: { ...judge(all.rx), decodes: decodesOf(all.decodes) },
    power: all.power,
    distance: [
      { key: 'near', label: `Near (under ${NEAR_KM.toLocaleString('en-US')} km)`, tx: ptx.near, rx: prx.near },
      { key: 'far', label: `Far (${NEAR_KM.toLocaleString('en-US')} km and more)`, tx: ptx.far, rx: prx.far },
    ],
    unplaced: { tx: ptx.unplaced, rx: prx.unplaced },
    sectors: SECTORS.map((x, i) => ({ sector: x, tx: ptx.sectors[i]!.j, rx: prx.sectors[i]!.j })),
    bands: rows,
    previous,
  };
}

/** Station day by station day (noon to noon) for one band: the trend, judged exactly like the scorecard. */
export function daily(cfg: Config, log: Log, band: string, days: number) {
  const call = callOf(cfg);
  const out = [];
  const today = stationDay();
  for (let i = days - 1; i >= 0; i--) {
    const day = shiftDay(today, -i);
    const s = { from: dayStart(day), to: dayStart(shiftDay(day, 1)) };
    const c = context(cfg, log, s, band, call);
    if (!c.tx.transmissions && !c.rx.reports && !c.psk.reports && !c.wspr.reports && !c.rbn.reports && day !== today) continue;
    const d = bandData(cfg, log, s, band, call);
    const psk = judge(d.psk), wspr = judge(d.wspr), src = txSource(psk, wspr), rx = judge(d.rx);
    const sol = solarIn(log, s);
    out.push({
      day, source: src, tx: src === 'wspr' ? wspr : psk, other: src === 'wspr' ? psk : wspr, rx, decodes: decodesOf(d.decodes),
      txMinutes: c.tx.minutes, watts: c.tx.fwd ?? c.tx.watts, swr: c.tx.swr, qsos: c.qsos,
      heardBy: new Set([...c.psk.calls, ...c.wspr.calls, ...c.rbn.calls]).size, heardPer10: c.psk.perActive10min, snr100W: c.psk.medianSnr100W ?? c.wspr.medianSnr100W,
      farthestKm: Math.max(c.psk.farthest?.km ?? 0, c.wspr.farthest?.km ?? 0) || null, heard: c.rx.stations, rxSnr: c.rx.medianSnr, sfi: sol.sfi, kMax: sol.kMax,
    });
  }
  return out;
}

/** "v:3", "d:2026-12-08" (a station day, noon to noon), or "r:<from ISO>,<to ISO>". */
export function parsePeriod(log: Log, s: string): Period {
  if (s.startsWith('v:')) {
    const v = listVariants(log).find((x) => x.id === Number(s.slice(2)));
    if (!v) throw new Bad(`no variant ${s.slice(2)}`);
    return { from: Date.parse(v.effective), to: v.until ? Date.parse(v.until) : Date.now(), label: v.name, variant: v.id, station: v.station || undefined, bands: v.bands.length ? v.bands : undefined };
  }
  if (s.startsWith('d:') && /^\d{4}-\d{2}-\d{2}$/.test(s.slice(2))) { const d = s.slice(2); return { from: dayStart(d), to: dayStart(shiftDay(d, 1)), label: d }; }
  if (s.startsWith('r:')) {
    const [f, t] = s.slice(2).split(',').map((x) => Date.parse(x));
    if (Number.isFinite(f) && Number.isFinite(t) && t! > f!) return { from: f!, to: t!, label: `${new Date(f!).toISOString().slice(0, 16)} to ${new Date(t!).toISOString().slice(0, 16)}` };
  }
  throw new Bad('a period is v:<variant id>, d:<YYYY-MM-DD> or r:<from>,<to>');
}

/** What has been collected, per source: rows, the latest, and since when. */
export function collectionStatus(log: Log, call: string) {
  ensureRefColumns(log);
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
    f('Neighbour queries (time covered)', q('SELECT COUNT(*) n, MIN(from_s) first, MAX(to_s) last FROM psk_ref_cov'), 1000),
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
        return { band: band.toUpperCase(), days: daily(cfg, log, band.toUpperCase(), Math.max(2, Math.min(366, Number(url.searchParams.get('days')) || 60))), variants: listVariants(log) };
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
