// Amateur satellites: orbital elements from CelesTrak, transmitters from the SatNOGS DB, pass predictions (SGP4 via
// satellite.js) for the live station's grid, and Doppler-corrected frequencies from the range rate.
//
// Sources and how often they are fetched:
//   CelesTrak GP "amateur" group, TLE format: at most every 12 hours (SATS_TLE_URL overrides the address).
//   SatNOGS DB transmitters (no key needed): at most once a day (SATS_TX_URL overrides it; "off" skips it).
import { rollback } from '../dbsafe.js';
import * as satellite from 'satellite.js';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { clock } from '../extras.js';
import { satsEveryMs, satsRetryMs, satsTleEveryMs, satsTxEveryMs } from '../gap.js';
import { gridToLatLon } from '../geo.js';
import { rustOwns } from '../owns.js';
import { liveStation } from '../stations.js';
import { type Feature, Reply } from './types.js';
import { BIG, FEED, readJson, readText, safeFetch } from '../net.js';

const TLE_URL = () => process.env.SATS_TLE_URL || 'https://celestrak.org/NORAD/elements/gp.php?GROUP=amateur&FORMAT=tle';
const TX_URL = () => process.env.SATS_TX_URL || 'https://db.satnogs.org/api/transmitters/?format=json';
const UA = { 'User-Agent': 'w1giv-station-manager' };
/** Speed of light, km/s. */
const C = 299_792.458;

// ── Elements ────────────────────────────────────────────────────────────────────────────────────────────────

export interface Tle { norad: number; name: string; line1: string; line2: string }

/** How far from now the epoch of usable elements lies, at the most. */
const EPOCH_REACH_MS = 400 * 86_400_000;
/** The last column is the digits of the others, a minus counting one, modulo 10. */
const summed = (l: string) => l.length === 69 && /^[\x20-\x7e]+$/.test(l)
  && [...l.slice(0, 68)].reduce((a, c) => a + (c === '-' ? 1 : c >= '0' && c <= '9' ? Number(c) : 0), 0) % 10 === Number(l[68] === ' ' ? NaN : l[68]);

/** Whether two element lines are what they claim: 69 columns each, their checksums, fields that are numbers, and an
 *  epoch near `now`. Anything else is kept away from the propagator, which never returns from an absurd epoch. */
export function elementsOk(line1: string, line2: string, now: number): boolean {
  if (!summed(line1) || !summed(line2)) return false;
  const l1 = (a: number, b: number) => line1.slice(a, b), l2 = (a: number, b: number) => line2.slice(a, b);
  const fields = [l1(18, 20), l1(20, 32), `${l1(53, 54)}.${l1(54, 59)}E${l1(59, 61)}`, l2(8, 16), l2(17, 25), `.${l2(26, 33).replace(/\s/g, '0')}`, l2(34, 42), l2(43, 51), l2(52, 63)];
  if (!fields.every((x) => Number.isFinite(Number(x)))) return false;
  const yy = Number(l1(18, 20)), day = Number(l1(20, 32));
  return Math.abs(Date.UTC(yy < 57 ? 2000 + yy : 1900 + yy, 0, 1) + (day - 1) * 86_400_000 - now) <= EPOCH_REACH_MS;
}

/** Three-line TLE text (name, line 1, line 2) to records. Lines that do not form a valid set are skipped, and so are
 *  elements that elementsOk refuses. */
export function parseTle(text: string, now = clock().getTime()): Tle[] {
  const lines = text.split(/\r?\n/).map((l) => l.trimEnd()).filter((l) => l.trim());
  const out: Tle[] = [];
  for (let i = 0; i + 2 < lines.length; ) {
    const [name, l1, l2] = [lines[i]!, lines[i + 1]!, lines[i + 2]!];
    if (l1.startsWith('1 ') && l2.startsWith('2 ') && !/^[12] /.test(name)) {
      const norad = Number(l1.slice(2, 7));
      if (Number.isInteger(norad) && norad > 0 && elementsOk(l1, l2, now)) out.push({ norad, name: name.trim(), line1: l1, line2: l2 });
      i += 3;
    } else i += 1;
  }
  return out;
}

/** The name operators use: the OSCAR number in brackets when there is one ("SAUDISAT 1C (SO-50)" is SO-50), else the
 *  name before the brackets ("ISS (ZARYA)" is ISS). */
export function shortName(name: string): string {
  const m = /^(.*?)\s*\(([^)]*)\)\s*$/.exec(name.trim());
  // "RS-44 & BREEZE-KM R/B": the satellite and its rocket body share one catalogue entry.
  if (!m) return name.trim().replace(/\s*&\s*.*\bR\/B$/, '');
  if (/^[A-Z]{1,4}-?\d+[A-Z]?$/.test(m[2]!)) return m[2]!;
  return m[1]!.trim() || name.trim();
}

/**
 * The OSCAR names operators use where the CelesTrak name does not carry one ("DIWATA-2B" is PO-101,
 * "RADFXSAT (FOX-1B)" is AO-91).
 */
export const OSCAR: Record<number, string> = { 43678: 'PO-101', 43017: 'AO-91', 43700: 'QO-100', 36122: 'XW-1' };
export const satName = (t: Pick<Tle, 'norad' | 'name'>) => OSCAR[t.norad] ?? shortName(t.name);

/**
 * Voice satellites people actually work (FM repeaters and linear transponders), curated by hand: SatNOGS still marks
 * long-silent ones (XW-1, AO-27) and schedule-only ones (the TEVEL2 fleet) alive. Reviewed 2026-12: ISS, SO-50,
 * RS-44, FO-29, AO-7, PO-101, AO-91, AO-123. SATS_ACTIVE (comma separated NORAD numbers) replaces the list.
 */
export const ACTIVE_DEFAULT = [25544, 27607, 44909, 24278, 7530, 43678, 43017, 61781];
export function activeSet(): Set<number> {
  const env = process.env.SATS_ACTIVE?.trim();
  const list = env ? env.split(/[\s,]+/).map(Number).filter((n) => Number.isInteger(n) && n > 0) : ACTIVE_DEFAULT;
  return new Set(list);
}

// ── Transmitters ────────────────────────────────────────────────────────────────────────────────────────────

/** A SatNOGS DB transmitter row, the fields this module uses. Frequencies in Hz. */
export interface Transmitter {
  uuid: string; norad: number; description: string; type: string; service: string; mode: string | null;
  uplinkMode: string | null; uplinkLow: number | null; uplinkHigh: number | null;
  downlinkLow: number | null; downlinkHigh: number | null; invert: boolean;
}
export type SatKind = 'FM' | 'Linear' | 'Other';

/** SatNOGS JSON to the transmitters that are alive and active. */
export function parseTransmitters(json: unknown): Transmitter[] {
  if (!Array.isArray(json)) return [];
  const num = (v: unknown) => (typeof v === 'number' && v > 0 ? v : null);
  const str = (v: unknown) => (typeof v === 'string' && v ? v : null);
  return (json as Record<string, unknown>[]).flatMap((x) => {
    if (!x || x.alive !== true || x.status !== 'active' || typeof x.norad_cat_id !== 'number') return [];
    return [{
      uuid: String(x.uuid), norad: x.norad_cat_id, description: String(x.description ?? ''), type: String(x.type ?? ''),
      service: String(x.service ?? ''), mode: str(x.mode), uplinkMode: str(x.uplink_mode),
      uplinkLow: num(x.uplink_low), uplinkHigh: num(x.uplink_high), downlinkLow: num(x.downlink_low), downlinkHigh: num(x.downlink_high),
      invert: x.invert === true,
    }];
  });
}

const isFm = (m: string | null) => m === 'FM' || m === 'FMN';
const isLinear = (t: Transmitter) => t.type === 'Transponder' || (!!t.uplinkLow && !!t.uplinkHigh && t.uplinkHigh > t.uplinkLow);

/** The transmitter an operator would work: an amateur voice repeater or transponder first, then any two-way link,
 *  then an amateur downlink. Undefined when the satellite has nothing in the DB. */
export function primaryTransmitter(list: Transmitter[]): Transmitter | undefined {
  const score = (t: Transmitter) =>
    (t.uplinkLow ? 100 : 0) + (t.service === 'Amateur' ? 40 : 0) + (isLinear(t) ? 20 : isFm(t.uplinkMode ?? t.mode) ? 25 : 0) +
    (/voice|repeater|transponder/i.test(t.description) ? 10 : 0);
  return list.filter((t) => t.downlinkLow).sort((a, b) => score(b) - score(a))[0];
}

export function kindOf(t: Transmitter | undefined): SatKind {
  if (!t?.uplinkLow) return 'Other';
  if (isLinear(t)) return 'Linear';
  return isFm(t.uplinkMode ?? t.mode) ? 'FM' : 'Other';
}

// ── Geometry ────────────────────────────────────────────────────────────────────────────────────────────────

export interface Observer { lat: number; lon: number; heightKm?: number }
export interface Look { az: number; el: number; rangeKm: number; /** km/s, positive = moving away. */ rangeRate: number }

/** Where the satellite is in the observer's sky at t, and how fast the range changes. Null if SGP4 fails (decayed). */
export function look(rec: satellite.SatRec, obs: Observer, t: Date): Look | null {
  const pv = satellite.propagate(rec, t);
  if (!pv || typeof pv.position !== 'object' || !Number.isFinite(pv.position.x)) return null;
  const gmst = satellite.gstime(t);
  const geo = { latitude: satellite.degreesToRadians(obs.lat), longitude: satellite.degreesToRadians(obs.lon), height: obs.heightKm ?? 0 };
  const pos = satellite.eciToEcf(pv.position, gmst);
  // True Earth-fixed velocity; the observer is at rest in that frame, so the range rate is a plain projection.
  const vel = satellite.eciToEcfVelocity(pv.position, pv.velocity, gmst);
  const o = satellite.geodeticToEcf(geo);
  const la = satellite.ecfToLookAngles(geo, pos);
  const [dx, dy, dz] = [pos.x - o.x, pos.y - o.y, pos.z - o.z];
  const r = Math.hypot(dx, dy, dz);
  return {
    az: (satellite.radiansToDegrees(la.azimuth) + 360) % 360,
    el: satellite.radiansToDegrees(la.elevation),
    rangeKm: r,
    rangeRate: (dx * vel.x + dy * vel.y + dz * vel.z) / r,
  };
}

/** Frequency heard on the ground for a downlink, or the one to transmit so the satellite hears the nominal uplink. */
export function doppler(nominalHz: number, rangeRate: number, dir: 'down' | 'up'): number {
  const k = rangeRate / C;
  return dir === 'down' ? nominalHz * (1 - k) : nominalHz / (1 - k);
}

// ── Passes ──────────────────────────────────────────────────────────────────────────────────────────────────

export interface TrackPoint { t: string; az: number; el: number; /** Range rate, km/s. */ rr: number }
export interface Pass {
  id: string; norad: number; sat: string; name: string; kind: SatKind; mode: string;
  /** On the curated list of voice satellites in use (activeSet). */
  active: boolean;
  aos: string; los: string; tca: string; maxEl: number; aosAz: number; losAz: number; maxAz: number;
  durationS: number; track: TrackPoint[];
}

const r1 = (n: number) => Math.round(n * 10) / 10;
const iso = (ms: number) => new Date(ms).toISOString().replace(/\.\d{3}Z$/, 'Z');

/** Passes of one satellite whose LOS falls after `from` and whose AOS is before `to` (ms). A pass already in progress
 *  at `from` is included with its real AOS. Satellites that never set (geostationary) have no passes. */
export function findPasses(tle: Tle, obs: Observer, from: number, to: number, opts: { minEl?: number; kind?: SatKind; mode?: string; active?: boolean } = {}): Pass[] {
  let rec: satellite.SatRec;
  try { rec = satellite.twoline2satrec(tle.line1, tle.line2); } catch { return []; }
  if (rec.error) return [];
  // 30 s catches every pass of a minute or more; slow deep-space orbits (period over 225 min) need far fewer samples.
  const periodMin = (2 * Math.PI) / rec.no;
  const step = (periodMin > 225 ? 120 : 30) * 1000;
  const el = (t: number) => look(rec, obs, new Date(t))?.el ?? Number.NaN;
  /** The second at which elevation crosses 0 between a and b (on opposite sides of the horizon). */
  const cross = (a: number, b: number) => {
    const below = el(a) <= 0;
    while (b - a > 1000) { const m = (a + b) / 2; if ((el(m) <= 0) === below) a = m; else b = m; }
    return Math.round(b / 1000) * 1000;
  };
  let t = from;
  let prev = el(t);
  if (Number.isNaN(prev)) return [];
  // Already up: walk back to the real AOS (give up after a day: it never sets).
  while (prev > 0) {
    if (from - t > 24 * 3600_000) return [];
    t -= step;
    prev = el(t);
    if (Number.isNaN(prev)) return [];
  }
  const passes: Pass[] = [];
  let aos: number | null = null;
  for (; ; t += step) {
    if (aos === null && t > to) break;
    if (aos !== null && t - aos > 24 * 3600_000) break;
    const cur = el(t + step);
    if (Number.isNaN(cur)) break;
    if (prev <= 0 && cur > 0) aos = cross(t, t + step);
    else if (prev > 0 && cur <= 0 && aos !== null) {
      const los = cross(t, t + step);
      if (los > from && aos <= to) {
        const p = describe(rec, tle, obs, aos, los, opts);
        if (p && p.maxEl >= (opts.minEl ?? 0)) passes.push(p);
      }
      aos = null;
    }
    prev = cur;
  }
  return passes;
}

function describe(rec: satellite.SatRec, tle: Tle, obs: Observer, aos: number, los: number, opts: { kind?: SatKind; mode?: string; active?: boolean }): Pass | null {
  const dur = los - aos;
  // Track samples every 15 s (spread out on long passes so a track stays under ~150 points), both ends included.
  const dt = Math.max(15_000, Math.ceil(dur / 150 / 5000) * 5000);
  const track: TrackPoint[] = [];
  let best = { t: aos, el: -90, az: 0 };
  for (let t = aos; ; t = Math.min(los, t + dt)) {
    const l = look(rec, obs, new Date(t));
    if (!l) return null;
    track.push({ t: iso(t), az: r1(l.az), el: r1(Math.max(0, l.el)), rr: Math.round(l.rangeRate * 10000) / 10000 });
    if (l.el > best.el) best = { t, el: l.el, az: l.az };
    if (t >= los) break;
  }
  // Refine the peak to about a second around the best sample.
  let [a, b] = [Math.max(aos, best.t - dt), Math.min(los, best.t + dt)];
  while (b - a > 1000) {
    const m1 = a + (b - a) / 3, m2 = b - (b - a) / 3;
    if ((look(rec, obs, new Date(m1))?.el ?? -90) < (look(rec, obs, new Date(m2))?.el ?? -90)) a = m1; else b = m2;
  }
  const tca = Math.round((a + b) / 2000) * 1000;
  const peak = look(rec, obs, new Date(tca));
  if (peak && peak.el > best.el) best = { t: tca, el: peak.el, az: peak.az };
  const first = track[0]!, last = track[track.length - 1]!;
  return {
    id: `${tle.norad}-${iso(aos)}`, norad: tle.norad, sat: satName(tle), name: tle.name,
    kind: opts.kind ?? 'Other', mode: opts.mode ?? '', active: opts.active ?? activeSet().has(tle.norad),
    aos: iso(aos), los: iso(los), tca: iso(best.t), maxEl: r1(best.el), aosAz: Math.round(first.az) % 360, losAz: Math.round(last.az) % 360,
    maxAz: Math.round(best.az) % 360, durationS: Math.round(dur / 1000), track,
  };
}

// ── Storage and fetching ────────────────────────────────────────────────────────────────────────────────────

const meta = (log: Log, key: string): string | undefined =>
  (log.db.prepare('SELECT value FROM sats_meta WHERE key = ?').get(key) as { value: string } | undefined)?.value || undefined;
const setMeta = (log: Log, key: string, value: string) =>
  log.db.prepare('INSERT INTO sats_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value').run(key, value);

/** Bumped whenever elements or transmitters are replaced: caches of derived data compare it. */
export let dataVersion = 0;

function replaceAll(log: Log, fill: () => void): void {
  log.db.exec('BEGIN');
  try { fill(); log.db.exec('COMMIT'); } catch (e) { rollback(log.db); throw e; }
  passCache = null;
  dataVersion++;
}

export function storeTle(log: Log, list: Tle[], at = new Date()): void {
  replaceAll(log, () => {
    log.db.exec('DELETE FROM sats_tle');
    const ins = log.db.prepare('INSERT OR REPLACE INTO sats_tle (norad, name, line1, line2, fetched_at) VALUES (?, ?, ?, ?, ?)');
    for (const t of list) ins.run(t.norad, t.name, t.line1, t.line2, at.toISOString());
    setMeta(log, 'tle_fetched', at.toISOString());
  });
}

export function storeTransmitters(log: Log, list: Transmitter[], at = new Date()): void {
  replaceAll(log, () => {
    log.db.exec('DELETE FROM sats_tx');
    const ins = log.db.prepare('INSERT OR REPLACE INTO sats_tx (uuid, norad, data) VALUES (?, ?, ?)');
    for (const t of list) ins.run(t.uuid, t.norad, JSON.stringify(t));
    setMeta(log, 'tx_fetched', at.toISOString());
  });
}

/** The stored elements that still pass elementsOk: a bad or long stale row is left out, not the page. */
export const loadTle = (log: Log): Tle[] => {
  const now = clock().getTime();
  return (log.db.prepare('SELECT norad, name, line1, line2 FROM sats_tle ORDER BY name').all() as unknown as Tle[])
    .filter((t) => elementsOk(t.line1, t.line2, now));
};

export function loadTransmitters(log: Log): Map<number, Transmitter[]> {
  const m = new Map<number, Transmitter[]>();
  for (const r of log.db.prepare('SELECT data FROM sats_tx').all() as { data: string }[]) {
    const t = JSON.parse(r.data) as Transmitter;
    m.set(t.norad, [...(m.get(t.norad) ?? []), t]);
  }
  return m;
}

/** Fetch whatever is due (elements every 12 h, transmitters daily; a failed source is retried after an hour). */
export async function refresh(log: Log, fetchImpl: typeof fetch = fetch, now = Date.now()): Promise<{ tle?: number; tx?: number; errors: string[] }> {
  const out: { tle?: number; tx?: number; errors: string[] } = { errors: [] };
  const due = (key: string, every: number) => { const last = meta(log, key); return !last || now - Date.parse(last) >= every; };
  const job = async <T>(name: string, every: number, url: string, parse: (r: Response) => Promise<T[]>, store: (l: T[]) => void) => {
    if (!due(`${name}_fetched`, every) || !due(`${name}_tried`, satsRetryMs())) return undefined;
    setMeta(log, `${name}_tried`, new Date(now).toISOString());
    try {
      const res = await safeFetch(url, { headers: UA, signal: AbortSignal.timeout(60_000) }, fetchImpl);
      if (!res.ok) throw new Error(`${new URL(url).host} HTTP ${res.status}`);
      const list = await parse(res);
      if (!list.length) throw new Error(`${new URL(url).host} returned nothing usable`);
      store(list);
      setMeta(log, `${name}_error`, '');
      return list.length;
    } catch (e) {
      out.errors.push((e as Error).message);
      setMeta(log, `${name}_error`, (e as Error).message);
      return undefined;
    }
  };
  out.tle = await job('tle', satsTleEveryMs(), TLE_URL(), async (r) => parseTle(await readText(r, FEED)), (l) => storeTle(log, l, new Date(now)));
  if (TX_URL() !== 'off') out.tx = await job('tx', satsTxEveryMs(), TX_URL(), async (r) => parseTransmitters(await readJson(r, BIG)), (l) => storeTransmitters(log, l, new Date(now)));
  return out;
}

// ── API shapes ──────────────────────────────────────────────────────────────────────────────────────────────

/** One side of a link. `hz` is the centre (the passband middle for a linear transponder). */
export interface LinkInfo { hz: number; lowHz?: number; highHz?: number; mode: string | null }
export interface SatLink { description: string; uplink?: LinkInfo; downlink?: LinkInfo; invert: boolean }
export interface SatInfo {
  norad: number; sat: string; name: string; epoch: string; kind: SatKind; mode: string;
  /** On the curated list of voice satellites in use. */
  active: boolean;
  /** The transmitter shown on the screen (SatNOGS description), with its uplink and downlink. */
  primary?: SatLink;
  /** Its other voice links (AO-7 runs mode A or mode B, never both). */
  also?: SatLink[];
  transmitters: number;
}

function epochOf(line1: string): string {
  const yy = Number(line1.slice(18, 20)), day = Number(line1.slice(20, 32));
  return iso(Date.UTC(yy < 57 ? 2000 + yy : 1900 + yy, 0, 1) + (day - 1) * 86400_000);
}

const pair = (t: Transmitter) => `${t.uplinkLow}|${t.downlinkLow}`;
/** Uplink tones SatNOGS leaves out of the description, which is where the Doppler tracker reads them: PO-101 (FM voice, 141.3 Hz). */
const TONES: Record<number, number> = { 43678: 141.3 };
const describeTx = (t: Transmitter) => (TONES[t.norad] && t.uplinkLow && isFm(t.uplinkMode ?? t.mode) && !/CTCSS/i.test(t.description) ? `${t.description} CTCSS ${TONES[t.norad]!.toFixed(1)} Hz` : t.description);

export function satInfo(t: Tle, txs: Transmitter[]): SatInfo {
  const p = primaryTransmitter(txs);
  const kind = kindOf(p);
  const link = (lo: number | null, hi: number | null, mode: string | null): LinkInfo | undefined =>
    !lo ? undefined : hi && hi > lo ? { hz: (lo + hi) / 2, lowHz: lo, highHz: hi, mode } : { hz: lo, mode };
  const links = (x: Transmitter): SatLink => ({
    description: describeTx(x), invert: x.invert,
    uplink: link(x.uplinkLow, x.uplinkHigh, x.uplinkMode ?? x.mode), downlink: link(x.downlinkLow, x.downlinkHigh, x.mode),
  });
  // one per pair of passbands: SatNOGS lists the same transponder once for SSB and once for CW
  const seen = new Set(p ? [pair(p)] : []);
  const also = kind === 'Other' ? [] : txs.filter((x) => x.downlinkLow && kindOf(x) !== 'Other' && !seen.has(pair(x)) && !!seen.add(pair(x)));
  const mode = !p ? '' : kind === 'Linear' ? (p.invert ? 'Linear, inverting' : 'Linear') : kind === 'FM' ? 'FM' : (p.mode ?? '');
  return {
    norad: t.norad, sat: satName(t), name: t.name, epoch: epochOf(t.line1), kind, mode, transmitters: txs.length, active: activeSet().has(t.norad),
    ...(p ? { primary: links(p) } : {}),
    ...(also.length ? { also: also.map(links) } : {}),
  };
}

/** The live station's position: the profile new QSOs go to today (stations.ts rules). */
export function observerFor(cfg: Config): { grid: string; obs: Observer } | null {
  const st = liveStation(cfg.stations);
  const ll = st ? gridToLatLon(st.grid) : null;
  return st && ll ? { grid: st.grid, obs: ll } : null;
}

/** How far ahead one computation reaches; it is reused until a request needs more than that. */
export const PASS_SPAN_H = 96;
let passCache: { key: string; from: number; to: number; passes: Pass[] } | null = null;
/** For tests: how many times the passes were computed. */
export let passComputations = 0;

let seenData: string | undefined;
/**
 * W1GIV_RUST_OWNS names sats: the Rust server replaces the elements and transmitters, so what this process derived from
 * them (the passes, the Doppler tracker's copy) is dropped when the log's stamps change.
 */
export function noticeData(log: Log): void {
  if (!rustOwns('sats')) return;
  const stamps = `${meta(log, 'tle_fetched')} ${meta(log, 'tx_fetched')}`;
  if (stamps === seenData) return;
  seenData = stamps;
  passCache = null;
  dataVersion++;
}

/**
 * Every pass (any elevation) whose LOS is after `now` and whose AOS is within `hours`, all satellites, sorted by AOS.
 * SGP4 for every satellite takes about a second and blocks the server, so it runs once per element or transmitter
 * refresh (storeTle and storeTransmitters drop the cache) for PASS_SPAN_H hours, and every request slices that.
 */
export function allPasses(log: Log, obs: Observer, hours: number, now: number): Pass[] {
  noticeData(log);
  const key = `${obs.lat},${obs.lon},${activeSet().size}`;
  const want = now + hours * 3600_000;
  if (!passCache || passCache.key !== key || now < passCache.from || want > passCache.to) {
    const from = now, to = now + Math.max(hours, PASS_SPAN_H) * 3600_000;
    const txs = loadTransmitters(log);
    const active = activeSet();
    const passes = loadTle(log).flatMap((t) => {
      const info = satInfo(t, txs.get(t.norad) ?? []);
      return findPasses(t, obs, from, to, { kind: info.kind, mode: info.mode, active: active.has(t.norad) });
    }).sort((a, b) => a.aos.localeCompare(b.aos));
    passComputations++;
    passCache = { key, from, to, passes };
  }
  return passCache.passes.filter((p) => Date.parse(p.los) > now && Date.parse(p.aos) <= want);
}

/** A pass without its path points, which are most of its size: a list draws none of them. */
export const bare = ({ track: _, ...p }: Pass): Omit<Pass, 'track'> => p;

export function satsStatus(log: Log) {
  return {
    tleUpdated: meta(log, 'tle_fetched') ?? null, txUpdated: meta(log, 'tx_fetched') ?? null,
    error: [meta(log, 'tle_error'), meta(log, 'tx_error')].filter(Boolean).join('; ') || null,
    tleError: meta(log, 'tle_error') ?? null, txError: meta(log, 'tx_error') ?? null,
  };
}

export const sats: Feature = {
  name: 'sats',
  schema: `
    CREATE TABLE IF NOT EXISTS sats_tle (norad INTEGER PRIMARY KEY, name TEXT NOT NULL, line1 TEXT NOT NULL, line2 TEXT NOT NULL, fetched_at TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS sats_tx (uuid TEXT PRIMARY KEY, norad INTEGER NOT NULL, data TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS sats_tx_norad ON sats_tx (norad);
    CREATE TABLE IF NOT EXISTS sats_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
  `,
  routes: [
    {
      method: 'GET', path: '/api/sats',
      handle: ({ log, cfg }) => {
        const txs = loadTransmitters(log);
        return { ...satsStatus(log), grid: observerFor(cfg)?.grid ?? null, sats: loadTle(log).map((t) => satInfo(t, txs.get(t.norad) ?? [])) };
      },
    },
    {
      method: 'GET', path: '/api/sats/passes',
      handle: ({ log, cfg, url }) => {
        const q = url.searchParams;
        const hours = Math.min(48, Math.max(1, Number(q.get('hours') ?? 24) || 24));
        const minEl = Math.min(90, Math.max(0, Number(q.get('minEl') ?? 0) || 0));
        const norad = q.get('norad');
        const now = clock().getTime();
        const o = observerFor(cfg);
        if (!o) return { ...satsStatus(log), grid: null, now: iso(now), passes: [] };
        const kinds = q.get('kinds')?.split(','), active = q.get('active') === '1';
        const passes = allPasses(log, o.obs, hours, now).filter((p) => p.maxEl >= minEl && (!norad || String(p.norad) === norad) && (!kinds || kinds.includes(p.kind)) && (!active || p.active));
        return { ...satsStatus(log), grid: o.grid, now: iso(now), passes: q.get('track') === '0' ? passes.map(bare) : passes };
      },
    },
    {
      // The next pass, on its own (Operate's "Up next"): ?minEl=15&kinds=FM,Linear; active=0 for every satellite.
      method: 'GET', path: '/api/sats/next',
      handle: ({ log, cfg, url }) => {
        const q = url.searchParams, kinds = q.get('kinds')?.split(','), minEl = Number(q.get('minEl') ?? 15) || 0;
        const o = observerFor(cfg);
        const p = o && allPasses(log, o.obs, 24, clock().getTime()).find((x) => x.maxEl >= minEl && (!kinds || kinds.includes(x.kind)) && (q.get('active') === '0' || x.active));
        return { pass: p ? bare(p) : null };
      },
    },
    {
      // The path of one pass across the sky: ?norad=25544&aos=<the pass's own aos>. A pass recomputed from newer elements may have moved a little.
      method: 'GET', path: '/api/sats/passes/track',
      handle: ({ log, cfg, url }) => {
        const o = observerFor(cfg), norad = url.searchParams.get('norad'), at = Date.parse(url.searchParams.get('aos') ?? '');
        if (Number.isNaN(at)) return new Reply(400, { error: 'send norad and aos' });
        const now = clock().getTime();
        const p = o && allPasses(log, o.obs, 48, now).find((x) => String(x.norad) === norad && Math.abs(Date.parse(x.aos) - at) < 120_000);
        return p ? { id: p.id, track: p.track } : new Reply(404, { error: 'no such pass' });
      },
    },
    {
      // Live position and Doppler for one satellite: what a rig controller polls during a pass.
      method: 'GET', path: /^\/api\/sats\/(?<norad>\d+)\/doppler$/,
      handle: ({ log, cfg, url, params }) => {
        const o = observerFor(cfg);
        if (!o) return new Reply(409, { error: 'No live (non-archive) station with a grid in stations.yaml' });
        const t = loadTle(log).find((x) => String(x.norad) === params.norad);
        if (!t) return new Reply(404, { error: `No elements for NORAD ${params.norad}` });
        const at = url.searchParams.get('at') ? new Date(url.searchParams.get('at')!) : clock();
        if (Number.isNaN(at.getTime())) return new Reply(400, { error: 'at must be an ISO time' });
        const l = look(satellite.twoline2satrec(t.line1, t.line2), o.obs, at);
        if (!l) return new Reply(422, { error: 'SGP4 could not propagate these elements (decayed?)' });
        const info = satInfo(t, loadTransmitters(log).get(t.norad) ?? []);
        const up = info.primary?.uplink, down = info.primary?.downlink;
        return {
          norad: t.norad, sat: info.sat, at: iso(at.getTime()), az: r1(l.az), el: r1(l.el), rangeKm: Math.round(l.rangeKm), rangeRate: l.rangeRate,
          uplink: up ? { nominalHz: up.hz, hz: Math.round(doppler(up.hz, l.rangeRate, 'up')), mode: up.mode } : null,
          downlink: down ? { nominalHz: down.hz, hz: Math.round(doppler(down.hz, l.rangeRate, 'down')), mode: down.mode } : null,
        };
      },
    },
  ],
  start: (cfg: Config, log: Log) => {
    if (rustOwns('sats')) return; // W1GIV_RUST_OWNS: the Rust server fetches and keeps the passes
    let busy = false;
    const tick = async () => {
      if (busy) return;
      busy = true;
      try {
        const r = await refresh(log);
        if (r.tle) console.log(`sats: ${r.tle} element sets from CelesTrak`);
        if (r.tx) console.log(`sats: ${r.tx} transmitters from SatNOGS`);
        for (const e of r.errors) console.error(`sats: ${e}`);
        // compute the passes now, not in the first request that needs them
        const o = observerFor(cfg);
        if (o && loadTle(log).length) allPasses(log, o.obs, 72, clock().getTime());
      } catch (e) { console.error(`sats: ${(e as Error).message}`); } finally { busy = false; }
    };
    void tick();
    const timer = setInterval(() => void tick(), satsEveryMs());
    return () => clearInterval(timer);
  },
};
