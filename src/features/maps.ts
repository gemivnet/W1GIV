// The Map page: contacts and heard stations placed by grid square, DXCC entity, CQ zone, ITU zone, or US state and
// Canadian province, over the outlines scripts/build-maps.ts writes to web/public/maps.
//
// Worked: the log's contacts that count for that map (awardContacts' rules: DXCC and states as ARRL counts them, zones as
// WAZ does), confirmed by LoTW or QRZ like the grid map. A region placed only from the grid or the callsign (no CQZ,
// ITUZ or STATE in the record) counts as worked, never confirmed.
//
// Heard (the operator, 2026-12-12: "show places i've HEARD so that I can see whats possible"): two layers kept apart:
// - rx, stations we decoded: perf_rx (every WSJT-X decode), with grids from the messages they sent (digital_messages);
// - tx, stations that heard us: PSK Reporter (psk_reports) and WSPRnet (perf_wspr).
// heard_daily sums them per UTC day, band and call, rebuilt for today and yesterday every few minutes (reports arrive
// late) and once for every older day. Nothing is ever deleted.
//
// Zones come from the record when it has them, else the way the Awards page counts a contact: the cty country file
// by callsign (it knows Canada's and Russia's zones by call area), except in the USA, where cty has one zone for all
// states: there the state's CQ zone, else the grid. A grid square's centre near a border can land across it (FN03,
// Toronto, has its centre on the US side of Lake Ontario), which is why the callsign comes first where it can say.
// States: a US state from the record or the callsign lookup cache, else (heard only) the grid; a Canadian province
// from the record or the call's prefix, else the grid.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Log } from '../db.js';
import { awardContacts, awardScope, cachedPlaces, US_ENTITIES, usState, viaOf, type AwardContact, type Via } from '../extras.js';
import { ctyFor, usCqZone, type Cty } from './dxcc.js';
import { gridToLatLon } from '../geo.js';
import { gridContacts } from './grids.js';
import { homeCall } from './lookup.js';
import { Reply, type Feature } from './types.js';

export type Kind = 'grid' | 'dxcc' | 'cq' | 'itu' | 'state';
export const KINDS: Kind[] = ['grid', 'dxcc', 'cq', 'itu', 'state'];
export type Src = 'rx' | 'tx';
/** Heard spans: the last day, week, 90 days, or everything kept. */
export const SPANS: Record<string, number> = { '1d': 86400_000, '7d': 7 * 86400_000, '90d': 90 * 86400_000, all: Infinity };

// ── outlines ─────────────────────────────────────────────────────────────────────────────────────────────────────

interface ShapeFile { labels: Record<string, [number, number]>; regions: Record<string, number[][]> }
interface Shape { file: ShapeFile; boxes: { id: string; rings: number[][]; x0: number; y0: number; x1: number; y1: number }[] }
const shapes = new Map<string, Shape>();
/** web/dist/maps in the image (copied from web/public by the web build), web/public/maps in a checkout. */
function shapePath(name: string): string {
  const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
  for (const d of ['web/dist/maps', 'web/public/maps']) { const p = join(root, d, `${name}.json`); if (existsSync(p)) return p; }
  throw new Error(`map outlines ${name}.json not found (run scripts/build-maps.ts)`);
}
export function shape(name: 'dxcc' | 'cq' | 'itu' | 'states'): Shape {
  let s = shapes.get(name);
  if (!s) {
    const file = JSON.parse(readFileSync(shapePath(name), 'utf8')) as ShapeFile;
    const boxes = Object.entries(file.regions).map(([id, rings]) => {
      let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
      for (const r of rings) for (let i = 0; i < r.length; i += 2) { x0 = Math.min(x0, r[i]!); x1 = Math.max(x1, r[i]!); y0 = Math.min(y0, r[i + 1]!); y1 = Math.max(y1, r[i + 1]!); }
      return { id, rings, x0, y0, x1, y1 };
    });
    shapes.set(name, s = { file, boxes });
  }
  return s;
}
/** Inside an odd number of a region's rings (its holes are rings too). Coordinates in hundredths of a degree. */
function inside(rings: number[][], x: number, y: number): boolean {
  let n = false;
  for (const r of rings) for (let i = 0, j = r.length - 2; i < r.length; j = i, i += 2) {
    const xi = r[i]!, yi = r[i + 1]!, xj = r[j]!, yj = r[j + 1]!;
    if ((yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) n = !n;
  }
  return n;
}
/** The region a point lies in, or null. Zones run past 180 degrees, so the point is tried a turn either side too. */
export function regionAt(s: Shape, lat: number, lon: number): string | null {
  const y = Math.round(lat * 100);
  for (const turn of [0, 36000, -36000]) {
    const x = Math.round(lon * 100) + turn;
    for (const b of s.boxes) if (x >= b.x0 && x <= b.x1 && y >= b.y0 && y <= b.y1 && inside(b.rings, x, y)) return b.id;
  }
  return null;
}
const SHAPE_OF: Record<Exclude<Kind, 'grid' | 'dxcc'>, 'cq' | 'itu' | 'states'> = { cq: 'cq', itu: 'itu', state: 'states' };
const byGrid = new Map<string, string | null>();
/** The zone or state a grid square's centre is in. */
export function gridRegion(kind: 'cq' | 'itu' | 'state', grid: string): string | null {
  const g = grid.slice(0, 6).toUpperCase(), k = `${kind}|${g}`;
  if (byGrid.has(k)) return byGrid.get(k)!;
  const p = gridToLatLon(g), id = p ? regionAt(shape(SHAPE_OF[kind]), p.lat, p.lon) : null;
  if (byGrid.size > 200_000) byGrid.clear();
  byGrid.set(k, id);
  return id;
}

// ── states and provinces ─────────────────────────────────────────────────────────────────────────────────────────

export const PROVINCES: Record<string, string> = {
  AB: 'Alberta', BC: 'British Columbia', MB: 'Manitoba', NB: 'New Brunswick', NL: 'Newfoundland and Labrador', NS: 'Nova Scotia',
  NT: 'Northwest Territories', NU: 'Nunavut', ON: 'Ontario', PE: 'Prince Edward Island', QC: 'Quebec', SK: 'Saskatchewan', YT: 'Yukon',
};
export const STATES: Record<string, string> = Object.fromEntries(('AL Alabama,AK Alaska,AZ Arizona,AR Arkansas,CA California,CO Colorado,CT Connecticut,DE Delaware,FL Florida,GA Georgia,HI Hawaii,ID Idaho,IL Illinois,IN Indiana,IA Iowa,'
  + 'KS Kansas,KY Kentucky,LA Louisiana,ME Maine,MD Maryland,MA Massachusetts,MI Michigan,MN Minnesota,MS Mississippi,MO Missouri,MT Montana,NE Nebraska,NV Nevada,NH New Hampshire,NJ New Jersey,NM New Mexico,NY New York,'
  + 'NC North Carolina,ND North Dakota,OH Ohio,OK Oklahoma,OR Oregon,PA Pennsylvania,RI Rhode Island,SC South Carolina,SD South Dakota,TN Tennessee,TX Texas,UT Utah,VT Vermont,VA Virginia,WA Washington,WV West Virginia,WI Wisconsin,WY Wyoming')
  .split(',').map((x) => [x.slice(0, 2), x.slice(3)]));
/** Region ids on the State map: "US-OH", "CA-ON". */
export const stateNames = (): Record<string, string> => ({
  ...Object.fromEntries(Object.entries(STATES).map(([k, v]) => [`US-${k}`, v])),
  ...Object.fromEntries(Object.entries(PROVINCES).map(([k, v]) => [`CA-${k}`, v])),
});

/**
 * A Canadian call's province from its prefix (ISED: VE1/VA1 Nova Scotia, 2 Quebec, 3 Ontario, 4 Manitoba,
 * 5 Saskatchewan, 6 Alberta, 7 British Columbia, VE8 Northwest Territories, VE9 New Brunswick, VO1 and VO2
 * Newfoundland and Labrador, VY0 Nunavut, VY1 Yukon, VY2 Prince Edward Island); special prefixes (CF, CG, XM...)
 * follow the same digits. Null when the prefix does not say.
 */
export function veProvince(call: string): string | null {
  const c = call.toUpperCase().trim();
  // VE3/W1ABC operates from Ontario: a bare Canadian prefix in a portable call wins over the home call
  const lead = c.split('/').find((p) => /^(VE|VA|VO|VY|CF|CG|CJ|CK|VB|VC|VG|VX|XL|XM)\d$/.test(p)) ?? homeCall(c);
  const m = /^(VE|VA|VO|VY|CF|CG|CJ|CK|VB|VC|VG|VX|XL|XM)(\d)/.exec(lead);
  if (!m) return null;
  const [, p, d] = m;
  if (p === 'VO') return d === '1' || d === '2' ? 'NL' : null;
  if (p === 'VY') return ({ 0: 'NU', 1: 'YT', 2: 'PE' } as Record<string, string>)[d!] ?? null;
  return ({ 1: 'NS', 2: 'QC', 3: 'ON', 4: 'MB', 5: 'SK', 6: 'AB', 7: 'BC', 8: 'NT', 9: 'NB' } as Record<string, string>)[d!] ?? null;
}

// ── where a contact or a heard station is ────────────────────────────────────────────────────────────────────────

interface Placed { id: string; confirmed: boolean }
/**
 * A contact's region on a map, and whether it is confirmed there; null when it is not on that map. Placed from the
 * record's own field it is confirmed when the contact is; placed from the grid or the callsign it is worked only.
 */
export function placeContact(kind: Kind, c: AwardContact, cty: Cty | null): Placed | null {
  const worked = (id: string | null | undefined): Placed | null => (id ? { id, confirmed: false } : null);
  if (kind === 'grid') return c.grid ? { id: c.grid, confirmed: c.qsl } : null;
  if (kind === 'dxcc') return c.use.dxcc && c.dxcc ? { id: c.dxcc, confirmed: c.qsl } : null;
  if (kind === 'cq') {
    if (!c.use.waz) return null;
    if (c.zone) return { id: String(c.zone), confirmed: c.zoneQsl };
    return worked(c.grid && gridRegion('cq', c.grid));
  }
  if (kind === 'itu') {
    if (!c.use.waz) return null;
    if (c.ituz) return { id: String(c.ituz), confirmed: c.qsl };
    const r = cty?.resolve(c.call);
    if (r && c.dxcc && String(r.dxcc) === c.dxcc && c.dxcc !== '291') return worked(String(r.ituz));
    return worked(c.grid && gridRegion('itu', c.grid));
  }
  if (!c.use.was) return null;
  if (c.state) return { id: `US-${c.state}`, confirmed: c.qsl && !c.derived };
  if (c.dxcc !== '1') return null;
  if (c.subdiv && PROVINCES[c.subdiv]) return { id: `CA-${c.subdiv}`, confirmed: c.qsl };
  const p = veProvince(c.call);
  if (p) return worked(`CA-${p}`);
  const g = c.grid ? gridRegion('state', c.grid) : null;
  return worked(g?.startsWith('CA-') ? g : null);
}

/** A heard station's region on a map, from its grid when it has one, else its callsign; null when neither says. */
export function placeHeard(kind: Kind, call: string, grid: string, cty: Cty | null, places: Map<string, { state?: string; grid?: string }>): string | null {
  const g = /^[A-R]{2}\d{2}/i.test(grid) ? grid.toUpperCase() : '';
  if (kind === 'grid') return g ? g.slice(0, 4) : null;
  const r = cty?.resolve(call) ?? null;
  if (kind === 'dxcc') return r ? String(r.dxcc) : null;
  const us = !!r && US_ENTITIES.includes(String(r.dxcc));
  if (kind === 'cq' || kind === 'itu') {
    if (r && r.dxcc !== 291) return String(kind === 'cq' ? r.cqz : r.ituz);
    if (r && kind === 'cq') { const st = usState(places.get(homeCall(call.toUpperCase()))?.state); const z = st ? usCqZone(st) : undefined; if (z) return String(z); }
    return g ? gridRegion(kind, g) : null;
  }
  if (!r) return null;
  if (us) {
    if (r.dxcc === 6) return 'US-AK';
    if (r.dxcc === 110) return 'US-HI';
    const st = usState(places.get(homeCall(call.toUpperCase()))?.state);
    if (st) return `US-${st}`;
    const id = g ? gridRegion('state', g) : null;
    return id?.startsWith('US-') && id !== 'US-AK' && id !== 'US-HI' ? id : null;
  }
  if (r.dxcc === 1) {
    const p = veProvince(call);
    if (p) return `CA-${p}`;
    const id = g ? gridRegion('state', g) : null;
    return id?.startsWith('CA-') ? id : null;
  }
  return null;
}

// ── heard, per day ───────────────────────────────────────────────────────────────────────────────────────────────

export const SCHEMA = `
CREATE TABLE IF NOT EXISTS heard_daily (
  src TEXT NOT NULL, day TEXT NOT NULL, band TEXT NOT NULL, call TEXT NOT NULL, grid TEXT NOT NULL DEFAULT '',
  n INTEGER NOT NULL, best INTEGER, last INTEGER NOT NULL, PRIMARY KEY (day, src, band, call)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS heard_daily_last ON heard_daily(src, last);
CREATE INDEX IF NOT EXISTS heard_daily_call ON heard_daily(call, last);
`;
const DAY = 86400_000;
const dayOf = (ms: number) => new Date(ms).toISOString().slice(0, 10);
/** A call worth placing: letters and a digit, no hashed <...> call. */
const CALL_OK = `length(call) BETWEEN 3 AND 13 AND call GLOB '*[0-9]*' AND call GLOB '*[A-Z]*' AND call NOT GLOB '*[<>]*'`;
const exists = (log: Log, t: string) => !!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?").get(t);

/** Sum one UTC day of every source into heard_daily (replacing what was there for that day). */
export function rebuildDay(log: Log, day: string): void {
  const a = Date.parse(`${day}T00:00:00Z`), b = a + DAY, db = log.db;
  db.exec('BEGIN');
  try {
    db.prepare('DELETE FROM heard_daily WHERE day = ?').run(day);
    const up = `ON CONFLICT (day, src, band, call) DO UPDATE SET n = n + excluded.n, best = max(coalesce(best, excluded.best), coalesce(excluded.best, best)),
      last = max(last, excluded.last), grid = CASE WHEN grid = '' THEN excluded.grid ELSE grid END`;
    // decoded by us: every decode in perf_rx; digital_messages only for a day perf_rx has nothing (both hold every decode)
    const rxFrom = exists(log, 'perf_rx') && db.prepare('SELECT 1 FROM perf_rx WHERE at >= ? AND at < ? LIMIT 1').get(a, b) ? 'perf_rx' : exists(log, 'digital_messages') ? 'digital_messages' : null;
    if (rxFrom === 'perf_rx') db.prepare(`INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'rx', ?, upper(band), upper(call), coalesce(substr(upper(max(NULLIF(grid, ''))), 1, 6), ''), count(*), max(snr), max(at) FROM perf_rx
      WHERE at >= ? AND at < ? AND call IS NOT NULL AND ${CALL_OK} GROUP BY upper(band), upper(call) ${up}`).run(day, a, b);
    else if (rxFrom) db.prepare(`INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'rx', ?, upper(band), upper(call), '', count(*), max(snr), max(at) FROM digital_messages
      WHERE at >= ? AND at < ? AND call IS NOT NULL AND ${CALL_OK} GROUP BY upper(band), upper(call) ${up}`).run(day, a, b);
    // the grid each station sent that day (its latest), from the messages: "CQ K1ABC FN42", "W9XYZ K1ABC FN42"
    if (exists(log, 'digital_messages')) {
      const set = db.prepare("UPDATE heard_daily SET grid = ? WHERE src = 'rx' AND day = ? AND call = ? AND grid = ''");
      for (const r of db.prepare(`SELECT upper(call) AS call, upper(substr(message, -4)) AS g, max(at) FROM digital_messages
        WHERE at >= ? AND at < ? AND call IS NOT NULL AND upper(message) GLOB '* [A-R][A-R][0-9][0-9]' AND upper(substr(message, -4)) <> 'RR73'
        GROUP BY upper(call)`).iterate(a, b) as Iterable<{ call: string; g: string }>) set.run(r.g, day, r.call);
    }
    // heard us: PSK Reporter (seconds) and WSPRnet
    if (exists(log, 'psk_reports')) db.prepare(`INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'tx', ?, upper(band), upper(rx_call) AS call, substr(upper(max(rx_grid)), 1, 6), count(*), max(snr), max(at) * 1000 FROM psk_reports
      WHERE at >= ? AND at < ? AND band <> '' AND ${CALL_OK.replaceAll('call', 'rx_call')} GROUP BY upper(band), upper(rx_call) ${up}`).run(day, a / 1000, b / 1000);
    if (exists(log, 'perf_wspr')) db.prepare(`INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'tx', ?, upper(band), upper(rx_call) AS call, substr(upper(max(rx_grid)), 1, 6), count(*), max(snr), max(at) FROM perf_wspr
      WHERE at >= ? AND at < ? AND ${CALL_OK.replaceAll('call', 'rx_call')} GROUP BY upper(band), upper(rx_call) ${up}`).run(day, a, b);
    db.exec('COMMIT');
  } catch (e) { db.exec('ROLLBACK'); throw e; }
}

/** The first day any source has, or null. */
function firstDay(log: Log): string | null {
  const q = (sql: string) => { try { return (log.db.prepare(sql).get() as { t: number | null }).t; } catch { return null; } };
  const ts = [q('SELECT MIN(at) AS t FROM perf_rx'), q('SELECT MIN(at) AS t FROM digital_messages'), q('SELECT MIN(at) * 1000 AS t FROM psk_reports'), q('SELECT MIN(at) AS t FROM perf_wspr')]
    .filter((t): t is number => typeof t === 'number' && t > 0);
  return ts.length ? dayOf(Math.min(...ts)) : null;
}

/** Bring heard_daily up to date: every day from the last one finished (done again, for late reports) to today. */
export function refreshHeard(log: Log, now = Date.now()): number {
  const today = dayOf(now), done = log.getState('heard.done') || null;
  let d = done ?? firstDay(log);
  if (!d) return 0;
  let n = 0;
  for (; d <= today; d = dayOf(Date.parse(`${d}T00:00:00Z`) + DAY)) { rebuildDay(log, d); n++; }
  // yesterday is done again next time too: PSK Reporter and WSPRnet reports come in late
  log.setState('heard.done', dayOf(now - DAY));
  return n;
}
const refreshed = new WeakMap<Log, number>();
function fresh(log: Log): void {
  const t = Date.now();
  if (t - (refreshed.get(log) ?? 0) < 60_000) return;
  refreshed.set(log, t);
  refreshHeard(log, t);
}

export interface HeardCall { call: string; bands: string[]; last: number; best: number | null; n: number }
interface HeardOf { n: number; calls: HeardCall[] }
/** Calls shown per region (the most recently heard); `n` counts them all. */
const CALLS_SHOWN = 12;

/** Every call heard in the span, per source, with what it is known by. */
function heardCalls(log: Log, srcs: Src[], since: number, band?: string): Map<Src, Map<string, HeardCall & { grid: string }>> {
  const out = new Map<Src, Map<string, HeardCall & { grid: string }>>();
  for (const src of srcs) {
    const m = new Map<string, HeardCall & { grid: string; gridAt: number }>();
    const rows = log.db.prepare(`SELECT band, call, grid, n, best, last FROM heard_daily WHERE src = ? AND last >= ?${band ? ' AND band = ?' : ''}`)
      .iterate(...[src, Number.isFinite(since) ? since : 0, ...(band ? [band] : [])]) as Iterable<{ band: string; call: string; grid: string; n: number; best: number | null; last: number }>;
    for (const r of rows) {
      const h = m.get(r.call) ?? { call: r.call, bands: [], last: 0, best: null, n: 0, grid: '', gridAt: 0 };
      if (!h.bands.includes(r.band)) h.bands.push(r.band);
      h.n += r.n; h.last = Math.max(h.last, r.last);
      if (r.best !== null) h.best = h.best === null ? r.best : Math.max(h.best, r.best);
      if (r.grid && r.last >= h.gridAt) { h.grid = r.grid; h.gridAt = r.last; }
      m.set(r.call, h);
    }
    out.set(src, m);
  }
  return out;
}

// ── the map ──────────────────────────────────────────────────────────────────────────────────────────────────────

/**
 * Whose confirmations count on the map: LoTW, QRZ, either ('both', the Awards page's word) or 'all': a region counts
 * as confirmed only when LoTW and QRZ have each confirmed it, by one contact or two (the Digital page's rule, 2026-12-14).
 * 'clublog': a contact Club Log matched against the other station's log (2026-12-16, the owner: "why doesnt map page have
 * clublog confirmation"). Shown on the map only: Awards and Digital never count Club Log.
 */
export type MapVia = Via | 'all' | 'clublog';
export const mapViaOf = (v: string | null | undefined): MapVia => (v === 'all' || v === 'clublog' ? v : viaOf(v ?? 'both'));
/** `confirmed` by the map's choice ('all': this one contact has both); `lotw` and `qrz`: placed and confirmed by each. */
export interface MapContact { id: number; call: string; band: string; mode: string; at: string; confirmed: boolean; lotw: boolean; qrz: boolean; clublog: boolean }
export interface MapRegion { id: string; contacts: MapContact[]; heard: Partial<Record<Src, HeardOf>>; at?: [number, number] }
export interface MapReply {
  kind: Kind; home: string | null; regions: MapRegion[]; names: Record<string, string>;
  /** Contacts that count for this map but could not be placed on it. */
  unplaced: number; total: number;
  /** Heard layers asked for and given (only for the live station: what was heard is heard from there). */
  heard: Src[]; span: string;
}

function contactsFor(log: Log, kind: Kind, station?: string, via: Via = 'both'): AwardContact[] {
  if (kind === 'grid') return gridContacts(log, station, via);
  if (station !== 'all') return awardContacts(log, station, via).contacts;
  const seen = new Map<number, AwardContact>();
  for (const s of [undefined, ...log.stationList.map((x) => x.id)]) for (const c of awardContacts(log, s, via).contacts) if (c.own) seen.set(c.id, c);
  return [...seen.values()];
}
/** Counts toward this kind of map at all (the contacts the "unplaced" note is about). */
const counts = (kind: Kind, c: AwardContact) => (kind === 'grid' ? true : kind === 'dxcc' ? c.use.dxcc : kind === 'state' ? c.use.was && (US_ENTITIES.includes(c.dxcc ?? '') || c.dxcc === '1') : c.use.waz);

export function mapOf(log: Log, kind: Kind, opts: { station?: string; band?: string; span?: string; heard?: Src[]; via?: MapVia } = {}): MapReply {
  const cty = ctyFor(log), regions = new Map<string, MapRegion>(), via = opts.via ?? 'both';
  const reg = (id: string) => { let r = regions.get(id); if (!r) regions.set(id, r = { id, contacts: [], heard: {} }); return r; };
  // read with either one counting, so each one's own answer can be had from it: confirmed by LoTW = confirmed and lotw
  const contacts = contactsFor(log, kind, opts.station, 'both');
  const by = (c: AwardContact, who: 'lotw' | 'qrz') => !!placeContact(kind, { ...c, qsl: c[who], zoneQsl: c.zoneQsl && c[who] }, cty)?.confirmed;
  const matched = new Set((log.db.prepare('SELECT qso_id FROM clublog_qsos WHERE matched_at IS NOT NULL').all() as { qso_id: number }[]).map((r) => r.qso_id));
  // Club Log confirms what our own log says: the region placed from it, as a confirmation would (a state from a lookup stays worked)
  const byClublog = (c: AwardContact) => matched.has(c.id) && !!placeContact(kind, { ...c, qsl: true, zoneQsl: true }, cty)?.confirmed;
  let unplaced = 0, total = 0;
  for (const c of [...contacts].sort((a, b) => b.ts.localeCompare(a.ts))) {
    if (!counts(kind, c)) continue;
    total++;
    const p = placeContact(kind, c, cty);
    if (!p) { unplaced++; continue; }
    const lotw = p.confirmed && by(c, 'lotw'), qrz = p.confirmed && by(c, 'qrz'), clublog = byClublog(c);
    const confirmed = via === 'lotw' ? lotw : via === 'qrz' ? qrz : via === 'all' ? lotw && qrz : via === 'clublog' ? clublog : p.confirmed;
    reg(p.id).contacts.push({ id: c.id, call: c.call, band: c.band.toUpperCase(), mode: c.mode, at: c.ts, confirmed, lotw, qrz, clublog });
  }
  // what was heard is heard from where the station is now: only on the live station's map
  const span = opts.span && opts.span in SPANS ? opts.span : '7d';
  const srcs = !opts.station ? (opts.heard ?? []).filter((s): s is Src => s === 'rx' || s === 'tx') : [];
  if (srcs.length) {
    fresh(log);
    const places = cachedPlaces(log);
    const heard = heardCalls(log, srcs, Date.now() - SPANS[span]!, opts.band?.toUpperCase());
    // a call heard without a grid that day: the grid it sent on another day, else the lookup's
    const gridOf = (call: string) => {
      const r = log.db.prepare("SELECT grid FROM heard_daily WHERE call = ? AND grid <> '' ORDER BY last DESC LIMIT 1").get(call) as { grid: string } | undefined;
      return r?.grid ?? places.get(homeCall(call))?.grid ?? '';
    };
    for (const [src, calls] of heard) {
      const per = new Map<string, HeardCall[]>();
      for (const h of calls.values()) {
        const id = placeHeard(kind, h.call, h.grid || (kind === 'dxcc' ? '' : gridOf(h.call)), cty, places);
        if (!id) continue;
        const list = per.get(id) ?? []; list.push({ call: h.call, bands: h.bands, last: h.last, best: h.best, n: h.n }); per.set(id, list);
      }
      for (const [id, list] of per) reg(id).heard[src] = { n: list.length, calls: list.sort((a, b) => b.last - a.last).slice(0, CALLS_SHOWN) };
    }
  }
  // names, and where a DXCC entity too small for an outline is drawn as a dot
  let names: Record<string, string> = {};
  if (kind === 'dxcc' && cty) {
    for (const e of cty.entities) if (!e.wae && !names[String(e.dxcc)]) names[String(e.dxcc)] = e.name;
    const at = new Map<string, [number, number]>();
    for (const e of cty.entities) if (!e.wae && !at.has(String(e.dxcc))) at.set(String(e.dxcc), [e.lon, e.lat]);
    for (const r of regions.values()) { const p = at.get(r.id); if (p) r.at = p; }
  }
  if (kind === 'state') names = stateNames();
  return { kind, home: homeOf(log, kind, opts.station), regions: [...regions.values()], names, unplaced, total, heard: srcs, span };
}

/** The station's own region on this map: from its profile, else its grid. */
function homeOf(log: Log, kind: Kind, station?: string): string | null {
  const live = log.stationList.find((s) => s.id === (station && station !== 'all' ? station : awardScope(log.stationList).home));
  if (!live) return null;
  const g = live.grid?.toUpperCase() ?? '';
  if (kind === 'grid') return g.slice(0, 4) || null;
  if (kind === 'dxcc') return live.dxcc ? String(live.dxcc) : null;
  if (kind === 'cq') return live.cqZone ? String(live.cqZone) : g ? gridRegion('cq', g) : null;
  if (kind === 'itu') return live.ituZone ? String(live.ituZone) : g ? gridRegion('itu', g) : null;
  const st = usState(live.state);
  return st ? `US-${st}` : g ? gridRegion('state', g) : null;
}

export const maps: Feature = {
  name: 'maps',
  schema: SCHEMA,
  routes: [{
    method: 'GET', path: '/api/maps', handle: ({ log, url }) => {
      const q = (k: string) => url.searchParams.get(k) || undefined;
      const kind = (q('kind') ?? 'grid') as Kind;
      if (!KINDS.includes(kind)) return new Reply(400, { error: `kind is one of ${KINDS.join(', ')}` });
      return mapOf(log, kind, { station: q('station'), band: q('band'), span: q('span'), heard: (q('heard') ?? '').split(',').filter(Boolean) as Src[], via: mapViaOf(q('via')) });
    },
  }],
  start: (_cfg, log) => {
    const go = () => { try { refreshed.set(log, Date.now()); refreshHeard(log); } catch (e) { console.error('maps:', (e as Error).message); } };
    const t0 = setTimeout(go, 45_000), t = setInterval(go, 5 * 60_000); t0.unref(); t.unref();
    return () => { clearTimeout(t0); clearInterval(t); };
  },
};
