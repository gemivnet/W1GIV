// Read-only views for the web app: award progress from the log, and the WA7BNM contest calendar.
import { readFileSync, existsSync, statSync } from 'node:fs';
import { join, extname, normalize } from 'node:path';
import type { ServerResponse } from 'node:http';
import type { Log } from './db.js';
import type { Station } from './config.js';
import { ctyFor, usCqZone } from './features/dxcc.js';
import { gridToLatLon, pathTo } from './geo.js';
import { baseCall, liveStation } from './stations.js';

/** Which station profiles an award counts from, and the rule that picked them. */
export interface AwardScope { stations: string[]; rule: string }

export interface AwardProgress {
  station: string | null;
  /**
   * Each award counts the contacts its own rules allow: DXCC and WAZ from every profile in the same DXCC entity,
   * WAS from profiles within 50 miles of the station, VUCC from profiles within 200 km.
   */
  scope: { dxcc: AwardScope; was: AwardScope; waz: AwardScope; vucc: AwardScope };
  dxcc: {
    worked: number; confirmed: number; byBand: Record<string, { worked: number; confirmed: number }>;
    /** fromCall: every contact with the entity got it from the callsign alone (no DXCC field): check before chasing a card. */
    entities: { dxcc: string; country: string; confirmed: boolean; bands: string[]; fromCall: boolean }[];
    /** QSOs whose entity came from the callsign (cty resolver) because the record had no DXCC field. */
    resolved: number;
    /** QSOs with no entity at all (no DXCC field and the call resolves to none, e.g. /MM). */
    unknown: number;
  };
  was: { worked: number; confirmed: number;
    /** derived: the state came from the callsign lookup (the QSO has no STATE field), so it counts as worked only. */
    states: { state: string; confirmed: boolean; derived?: boolean }[];
    /** The same per band and mode group ("20M|DATA": states), for band and mode endorsements; FT8 also gets "20M|FT8". */
    combos: Record<string, { state: string; confirmed: boolean }[]> };
  waz: { worked: number; confirmed: number; zones: { zone: number; confirmed: boolean }[] };
  /** VUCC per band (6 m and up): distinct 4-character grids from GRIDSQUARE. */
  vucc: Record<string, { worked: number; confirmed: number; goal: number; grids: { grid: string; confirmed: boolean }[] }>;
  /** Contacts per MY_RIG (the record's, else the station default); rig null = not recorded. */
  rigs: { rig: string | null; qsos: number }[];
  /** The station's own contacts (busted calls left out). */
  totals: { qsos: number; confirmed: number; bands: number; modes: number };
  /** Contacts left out everywhere because they were marked busted (APP_W1GIV_BUSTED). */
  busted: number;
}

/** VUCC bands and the grids each award needs. */
const VUCC_GOAL: Record<string, number> = {
  '6M': 100, '2M': 100, '1.25M': 50, '70CM': 50, '33CM': 25, '23CM': 25, '13CM': 10, '9CM': 10, '6CM': 10, '3CM': 10,
};
const US_STATES = new Set('AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY'.split(' '));
const US_ENTITIES = ['291', '6', '110'];
/** ARRL WAS: every contact from one location, or locations no more than 50 miles apart. */
export const WAS_RADIUS_KM = 80.47;
/** ARRL VUCC: every contact from locations no more than 200 km apart. */
export const VUCC_RADIUS_KM = 200;

function km(a: Station, b: Station): number {
  const p = gridToLatLon(a.grid), q = gridToLatLon(b.grid);
  return p && q ? pathTo(p, q).km : Infinity;
}

/**
 * The profiles each award may count from, for `station` (the live station when none is given). A station id that
 * is no profile (unassigned) counts only its own rows.
 */
export function awardScope(stations: Station[], station?: string): { home: string | null; scope: AwardProgress['scope'] } {
  const home = station ? stations.find((s) => s.id === station) : liveStation(stations);
  if (!home) {
    const only = station ? [station] : [];
    const s = { stations: only, rule: station ? 'This station only' : 'Every contact' };
    return { home: station ?? null, scope: { dxcc: s, was: s, waz: s, vucc: s } };
  }
  // An archived profile is a station the owner has left (2026-12-09: "I don't want to count CT stuff"): it counts for
  // itself when picked, never toward another station's awards
  const pool = stations.filter((s) => s.id === home.id || !s.archive);
  const entity = pool.filter((s) => s.id === home.id || s.dxcc === home.dxcc).map((s) => s.id);
  const near = (r: number) => pool.filter((s) => s.id === home.id || km(home, s) <= r).map((s) => s.id);
  return {
    home: home.id,
    scope: {
      dxcc: { stations: entity, rule: 'Every profile in the same DXCC entity, archived ones left out' },
      waz: { stations: entity, rule: 'Every profile in the same DXCC entity, archived ones left out' },
      was: { stations: near(WAS_RADIUS_KM), rule: 'Profiles within 50 miles of this station' },
      vucc: { stations: near(VUCC_RADIUS_KM), rule: 'Profiles within 200 km of this station' },
    },
  };
}

/** US state per call from the lookup cache (any provider that found the call), for QSOs logged without STATE. */
function cachedStates(log: Log): Map<string, string> {
  const out = new Map<string, string>();
  let rows: { call: string; data: string }[] = [];
  try { rows = log.db.prepare('SELECT call, data FROM lookup_cache WHERE found = 1 AND data IS NOT NULL').all() as typeof rows; } catch { return out; }
  for (const r of rows) {
    try {
      const f = (JSON.parse(r.data) as { fields?: { state?: string; dxcc?: number | string } }).fields;
      const st = f?.state?.trim().toUpperCase();
      if (!st || !US_STATES.has(st)) continue;
      if (f?.dxcc !== undefined && !US_ENTITIES.includes(String(Number(f.dxcc)))) continue;
      out.set(r.call.toUpperCase(), st);
    } catch { /* a bad cache row */ }
  }
  return out;
}

/**
 * DXCC, WAS, WAZ, VUCC and rig counts for one station (the live one when none is given), each award over the
 * profiles its rules allow (awardScope). The entity is the record's DXCC field when it has one (LoTW sends it with
 * every QSL), else the callsign resolved with the cty country file (src/features/dxcc.ts). On a confirmed QSO the
 * confirming LoTW record's DXCC, STATE, CQZ and grid win over what a logger wrote first. The CQ zone is the
 * record's CQZ, else the US state's zone, else the resolver's (never the resolver's for the USA, where cty has one
 * zone for all states). A US QSO with no STATE takes the state from the callsign lookup cache, worked only.
 * Confirmed always means confirmed in LoTW. Busted calls never count.
 */
export function awards(log: Log, station?: string): AwardProgress {
  const { home, scope } = awardScope(log.stationList, station);
  const inScope = {
    dxcc: new Set(scope.dxcc.stations), was: new Set(scope.was.stations), waz: new Set(scope.waz.stations), vucc: new Set(scope.vucc.stations),
  };
  const everything = home === null;
  const rows = log.db.prepare(
    `SELECT q.station, q.call, q.band, q.mode, q.mode_group, q.lotw_qsl, q.fields, q.defaults,
       CASE WHEN q.lotw_qsl = 1 THEN (SELECT l.fields FROM lotw_records l WHERE l.qso_id = q.id AND l.qsl_rcvd = 'Y' ORDER BY l.seen_at DESC LIMIT 1) END qslf
     FROM qsos q`,
  ).all() as { station: string; call: string; band: string; mode: string; mode_group: string; lotw_qsl: number; fields: string; defaults: string; qslf: string | null }[];
  const cty = ctyFor(log);
  const looked = cachedStates(log);
  const ent = new Map<string, { country: string; fromAdif: boolean; confirmed: boolean; bands: Set<string>; fromCall: boolean }>();
  const byBand: Record<string, { w: Set<string>; c: Set<string> }> = {};
  const states = new Map<string, { confirmed: boolean; derived: boolean }>();
  const combos = new Map<string, Map<string, boolean>>();
  const zones = new Map<number, boolean>();
  const vucc = new Map<string, Map<string, boolean>>();
  const rigs = new Map<string | null, number>();
  const own: typeof rows = [];
  let resolvedN = 0, unknownN = 0, bustedN = 0;
  for (const row of rows) {
    const f = JSON.parse(row.fields) as Record<string, string>;
    if (f.APP_W1GIV_BUSTED === 'Y') { if (everything || row.station === home) bustedN++; continue; }
    const q = row.qslf ? JSON.parse(row.qslf) as Record<string, string> : {};
    const use = { dxcc: everything || inScope.dxcc.has(row.station), was: everything || inScope.was.has(row.station),
      waz: everything || inScope.waz.has(row.station), vucc: everything || inScope.vucc.has(row.station) };
    if (everything || row.station === home) {
      own.push(row);
      const rig = (f.MY_RIG ?? (JSON.parse(row.defaults || '{}') as Record<string, string>).MY_RIG)?.trim() || null;
      rigs.set(rig, (rigs.get(rig) ?? 0) + 1);
    }
    if (!use.dxcc && !use.was && !use.waz && !use.vucc) continue;
    const qsl = row.lotw_qsl === 1;
    const pick = (k: string) => (q[k] && String(q[k]).trim()) || f[k] || null;
    const dxccRaw = pick('DXCC');
    const adif = dxccRaw ? String(Number(dxccRaw)) : null;
    const adifD = adif && adif !== '0' && adif !== 'NaN' ? adif : null;
    const cqz = pick('CQZ');
    const res = cty && (!adifD || !cqz) ? cty.resolve(row.call) : null;
    const d = adifD ?? (res ? String(res.dxcc) : null);
    if (use.dxcc) { if (!adifD && res) resolvedN++; if (!d) unknownN++; }
    let state = (pick('STATE') ?? '').trim().toUpperCase();
    let derived = false;
    const us = !d || US_ENTITIES.includes(d);
    if (!state && d && US_ENTITIES.includes(d)) {
      const s = looked.get(row.call.toUpperCase()) ?? looked.get(baseCall(row.call));
      if (s) { state = s; derived = true; }
    }
    if (d && use.dxcc) {
      const e = ent.get(d) ?? { country: '', fromAdif: false, confirmed: false, bands: new Set<string>(), fromCall: true };
      const country = pick('COUNTRY');
      if (country && !e.fromAdif) { e.country = country; e.fromAdif = true; }
      else if (!e.country && res && String(res.dxcc) === d) e.country = res.entity;
      e.confirmed ||= qsl;
      if (adifD) e.fromCall = false;
      e.bands.add(row.band);
      ent.set(d, e);
      const b = (byBand[row.band] ??= { w: new Set(), c: new Set() });
      b.w.add(d);
      if (qsl) b.c.add(d);
    }
    // WAS counts US states only (DXCC 291 USA, 6 Alaska, 110 Hawaii). A state from the lookup is worked, never confirmed.
    const stQsl = qsl && !derived;
    if (use.was && /^[A-Z]{2}$/.test(state) && us && (!derived || US_STATES.has(state))) {
      const cur = states.get(state);
      states.set(state, { confirmed: (cur?.confirmed ?? false) || stQsl, derived: cur ? cur.derived && derived : derived });
      const keys = [`${row.band.toUpperCase()}|${row.mode_group}`, ...(row.mode.toUpperCase() === 'FT8' ? [`${row.band.toUpperCase()}|FT8`] : [])];
      for (const k of keys) { const m = combos.get(k) ?? new Map<string, boolean>(); m.set(state, (m.get(state) ?? false) || stQsl); combos.set(k, m); }
    }
    // WAZ
    if (use.waz) {
      let zone = cqz ? Number(cqz) : NaN;
      let zQsl = qsl;
      if (!(zone >= 1 && zone <= 40) && d === '291' && state) { zone = usCqZone(state) ?? NaN; zQsl = stQsl; }
      if (!(zone >= 1 && zone <= 40) && res && d === String(res.dxcc) && d !== '291') zone = res.cqz;
      if (zone >= 1 && zone <= 40) zones.set(zone, (zones.get(zone) ?? false) || zQsl);
    }
    // VUCC: the confirming record's grid when it names another square than the log does
    const band = row.band.toUpperCase();
    const lg = f.GRIDSQUARE?.trim(), qg = q.GRIDSQUARE?.trim();
    const grid = qg && (!lg || qg.slice(0, 4).toUpperCase() !== lg.slice(0, 4).toUpperCase()) ? qg : lg;
    if (use.vucc && VUCC_GOAL[band] && grid && /^[A-R]{2}\d{2}/i.test(grid)) {
      const g = grid.slice(0, 4).toUpperCase();
      const m = vucc.get(band) ?? new Map<string, boolean>();
      m.set(g, (m.get(g) ?? false) || qsl);
      vucc.set(band, m);
    }
  }
  // An entity known only by its DXCC number (no COUNTRY field, call not resolved to it) takes its name from cty.
  const ctyName = new Map<number, string>();
  for (const e of cty?.entities ?? []) if (!e.wae && !ctyName.has(e.dxcc)) ctyName.set(e.dxcc, e.name);
  const entities = [...ent].map(([dxcc, e]) => ({ dxcc, country: titleCase(e.country || ctyName.get(Number(dxcc)) || ''), confirmed: e.confirmed, bands: [...e.bands], fromCall: e.fromCall }))
    .sort((a, b) => a.country.localeCompare(b.country));
  return {
    station: home,
    scope,
    dxcc: {
      worked: entities.length,
      confirmed: entities.filter((e) => e.confirmed).length,
      byBand: Object.fromEntries(Object.entries(byBand).map(([b, s]) => [b, { worked: s.w.size, confirmed: s.c.size }])),
      entities,
      resolved: resolvedN,
      unknown: unknownN,
    },
    was: {
      worked: states.size,
      confirmed: [...states.values()].filter((s) => s.confirmed).length,
      states: [...states].map(([state, s]) => ({ state, confirmed: s.confirmed, ...(s.derived && !s.confirmed ? { derived: true } : {}) }))
        .sort((a, b) => a.state.localeCompare(b.state)),
      combos: Object.fromEntries([...combos].map(([k, m]) => [k, [...m].map(([state, confirmed]) => ({ state, confirmed }))])),
    },
    waz: {
      worked: zones.size,
      confirmed: [...zones.values()].filter(Boolean).length,
      zones: [...zones].map(([zone, confirmed]) => ({ zone, confirmed })).sort((a, b) => a.zone - b.zone),
    },
    vucc: Object.fromEntries([...vucc].map(([band, m]) => [band, {
      worked: m.size, confirmed: [...m.values()].filter(Boolean).length, goal: VUCC_GOAL[band]!,
      grids: [...m].map(([grid, confirmed]) => ({ grid, confirmed })).sort((a, b) => a.grid.localeCompare(b.grid)),
    }])),
    rigs: [...rigs].map(([rig, qsos]) => ({ rig, qsos })).sort((a, b) => b.qsos - a.qsos || (a.rig ?? '~').localeCompare(b.rig ?? '~')),
    totals: {
      qsos: own.length,
      confirmed: own.filter((r) => r.lotw_qsl === 1).length,
      bands: new Set(own.map((r) => r.band)).size,
      modes: new Set(own.map((r) => r.mode_group)).size,
    },
    busted: bustedN,
  };
}

/** "UNITED STATES OF AMERICA" to "United States of America"; mixed case (cty names) is kept. */
export function titleCase(s: string): string {
  if (s !== s.toUpperCase()) return s;
  return s.toLowerCase().replace(/\b([a-z])/g, (m) => m.toUpperCase()).replace(/(?!^)\b(Of|And|The)\b/g, (w) => w.toLowerCase());
}

/** Now, or W1GIV_FAKE_NOW (ISO) so screenshots made from a fixed demo date stay the same. */
export function clock(): Date {
  return process.env.W1GIV_FAKE_NOW ? new Date(process.env.W1GIV_FAKE_NOW) : new Date();
}

export interface Contest {
  title: string; link: string; when: string; start?: string; end?: string;
  /** A major contest: hundreds to thousands of entrants (see MAJOR). The rest are weekly tests and small sprints. */
  major: boolean;
}

/**
 * Contests with hundreds to thousands of entrants: the big DX and domestic HF contests, Field Day, state and
 * national QSO parties, the ARRL/CQ VHF contests, and the busiest weekly test (CWT). Matched on the WA7BNM title.
 */
const MAJOR: RegExp[] = [
  /^CQ (WW|World[- ]?Wide)\b/i, /^CQ (WW )?(RTTY )?WPX\b/i, /^CQ 160\b/i, /^CQ WW VHF\b/i, /^CQ World-Wide/i,
  /^ARRL Inter(national|\.)? DX\b/i, /^ARRL (November )?Sweepstakes/i, /^ARRL 10-Meter/i, /^ARRL 160-Meter/i, /^ARRL RTTY Roundup/i,
  /^ARRL (January|June|September) VHF/i, /^ARRL 222 MHz/i, /^ARRL 10 GHz/i, /^ARRL Field Day/i, /^ARRL EME/i, /^ARRL Inter.*Digital/i,
  /Winter Field Day/i, /^FT ?Roundup/i, /^WW Digi/i, /^IARU HF/i, /^IARU Region/i,
  /^North American QSO Party/i, /^NAQP/i, /^North American Sprint/i, /QSO Party/i,
  /^WAE DX/i, /^Worked All Europe/i, /^All Asian DX/i, /^Russian DX/i, /^Oceania DX/i, /^JIDX/i, /^Stew Perry/i,
  /^RAC (Canada Day|Winter)/i, /^UBA DX/i, /^EU ?HF Championship/i, /^OK ?DX/i, /^SP DX/i, /^YO DX/i, /^Helvetia/i,
  /^LZ DX/i, /^DARC (WAG|Weihnachtswettbewerb)/i, /^Worked All Germany/i, /^King of Spain/i, /^ARI International/i,
  /^Makrothen/i, /^CWops Test/i, /^SKCC Weekend Sprintathon/i, /^Spring Sprint/i, /^EME/i,
];
export const isMajorContest = (title: string) => MAJOR.some((r) => r.test(title));

const FEED = 'https://www.contestcalendar.com/calendar.rss';
let cache: { at: number; items: Contest[] } | null = null;
/** For /api/health: the calendar is fetched when a page asks for it, so only its last result counts. */
export const contestsHealth = { okAt: null as string | null, error: null as string | null };

/** WA7BNM's contest calendar (next 8 days), cached for 6 hours. */
export async function contests(fetchImpl: typeof fetch = fetch, now = clock()): Promise<Contest[]> {
  // W1GIV_CONTESTS_FILE: read the feed from a file instead (screenshots and tests stay offline and stable).
  if (process.env.W1GIV_CONTESTS_FILE) return parseContestRss(readFileSync(process.env.W1GIV_CONTESTS_FILE, 'utf8'), now);
  if (cache && now.getTime() - cache.at < 6 * 3600 * 1000) return cache.items;
  try {
    const res = await fetchImpl(FEED, { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(20_000) });
    if (!res.ok) throw new Error(`contest calendar HTTP ${res.status}`);
    const items = parseContestRss(await res.text(), now);
    cache = { at: now.getTime(), items };
    contestsHealth.okAt = now.toISOString(); contestsHealth.error = null;
    return items;
  } catch (e) {
    contestsHealth.error = (e as Error).message;
    // The last good copy beats nothing for up to two days: the feed covers a week ahead, and the page shows what it has
    if (cache && now.getTime() - cache.at < 48 * 3600 * 1000) return cache.items;
    throw e;
  }
}

export function parseContestRss(xml: string, now = new Date()): Contest[] {
  const out: Contest[] = [];
  for (const m of xml.matchAll(/<item>([\s\S]*?)<\/item>/g)) {
    const tag = (t: string) => decodeXml(m[1]!.match(new RegExp(`<${t}>([\\s\\S]*?)</${t}>`))?.[1]?.trim() ?? '');
    const when = tag('description');
    const title = tag('title').replace(/\s+/g, ' ');
    out.push({ title, link: tag('link'), when, ...contestTimes(when, now), major: isMajorContest(title) });
  }
  return out;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** "0100Z-0300Z, Dec 8" or "1200Z, Dec 12 to 1200Z, Dec 13" to ISO start and end (UTC). */
export function contestTimes(when: string, now = new Date()): { start?: string; end?: string } {
  const at = (hhmm: string, mon: string, day: string) => {
    const mi = MONTHS.indexOf(mon);
    if (mi < 0) return undefined;
    let y = now.getUTCFullYear();
    // The feed covers about a week ahead, so a January date seen in December is next year.
    if (mi < now.getUTCMonth() - 6) y++;
    return new Date(Date.UTC(y, mi, Number(day), Number(hhmm.slice(0, 2)), Number(hhmm.slice(2, 4)))).toISOString();
  };
  let m = when.match(/^(\d{4})Z-(\d{4})Z, (\w{3}) (\d{1,2})$/);
  if (m) {
    const start = at(m[1]!, m[3]!, m[4]!);
    let end = at(m[2]!, m[3]!, m[4]!);
    if (start && end && end <= start) end = new Date(Date.parse(end) + 86400000).toISOString();
    return { start, end };
  }
  m = when.match(/^(\d{4})Z, (\w{3}) (\d{1,2}) to (\d{4})Z, (\w{3}) (\d{1,2})$/);
  if (m) return { start: at(m[1]!, m[2]!, m[3]!), end: at(m[4]!, m[5]!, m[6]!) };
  return {};
}

function decodeXml(s: string): string {
  return s.replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, '$1').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'").replace(/&amp;/g, '&');
}

const TYPES: Record<string, string> = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon', '.json': 'application/json', '.woff2': 'font/woff2',
};

/** Serve the built web app; unknown paths get index.html so client-side routes work on reload. */
export function serveStatic(root: string, path: string, res: ServerResponse): boolean {
  if (!existsSync(join(root, 'index.html'))) return false;
  const rel = normalize(decodeURIComponent(path)).replace(/^(\.\.[/\\])+/, '').replace(/^[/\\]+/, '');
  let file = join(root, rel);
  if (!file.startsWith(root) || !existsSync(file) || statSync(file).isDirectory()) file = join(root, 'index.html');
  const type = TYPES[extname(file)] ?? 'application/octet-stream';
  res.writeHead(200, { 'Content-Type': type, 'Cache-Control': file.endsWith('index.html') ? 'no-cache' : 'public, max-age=300' });
  res.end(readFileSync(file));
  return true;
}
