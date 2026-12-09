// Read-only views for the web app: award progress from the log, and the WA7BNM contest calendar.
import { readFileSync, existsSync, statSync } from 'node:fs';
import { join, extname, normalize } from 'node:path';
import type { ServerResponse } from 'node:http';
import type { Log } from './db.js';
import { ctyFor, usCqZone } from './features/dxcc.js';

export interface AwardProgress {
  station: string | null;
  dxcc: {
    worked: number; confirmed: number; byBand: Record<string, { worked: number; confirmed: number }>;
    entities: { dxcc: string; country: string; confirmed: boolean; bands: string[] }[];
    /** QSOs whose entity came from the callsign (cty resolver) because the record had no DXCC field. */
    resolved: number;
    /** QSOs with no entity at all (no DXCC field and the call resolves to none, e.g. /MM). */
    unknown: number;
  };
  was: { worked: number; confirmed: number; states: { state: string; confirmed: boolean }[];
    /** The same per band and mode group ("20M|DATA": states), for band and mode endorsements; FT8 also gets "20M|FT8". */
    combos: Record<string, { state: string; confirmed: boolean }[]> };
  waz: { worked: number; confirmed: number; zones: { zone: number; confirmed: boolean }[] };
  /** VUCC per band (6 m and up): distinct 4-character grids from GRIDSQUARE. */
  vucc: Record<string, { worked: number; confirmed: number; goal: number; grids: { grid: string; confirmed: boolean }[] }>;
  /** Contacts per MY_RIG (the record's, else the station default); rig null = not recorded. */
  rigs: { rig: string | null; qsos: number }[];
  totals: { qsos: number; confirmed: number; bands: number; modes: number };
}

/** VUCC bands and the grids each award needs. */
const VUCC_GOAL: Record<string, number> = {
  '6M': 100, '2M': 100, '1.25M': 50, '70CM': 50, '33CM': 25, '23CM': 25, '13CM': 10, '9CM': 10, '6CM': 10, '3CM': 10,
};

/**
 * DXCC, WAS, WAZ, VUCC and rig counts. The entity is the record's DXCC field when it has one (LoTW sends it with
 * every QSL), else the callsign resolved with the cty country file (src/features/dxcc.ts). The CQ zone is the
 * record's CQZ, else the US state's zone, else the resolver's (never the resolver's for the USA, where cty has one
 * zone for all states). Confirmed always means confirmed in LoTW.
 */
export function awards(log: Log, station?: string): AwardProgress {
  const where = station ? 'WHERE station = ?' : '';
  const args = station ? [station] : [];
  const rows = log.db.prepare(
    `SELECT call, band, mode, mode_group, lotw_qsl, json_extract(fields, '$.DXCC') dxcc, json_extract(fields, '$.COUNTRY') country,
            json_extract(fields, '$.STATE') state, json_extract(fields, '$.CQZ') cqz, json_extract(fields, '$.GRIDSQUARE') grid,
            COALESCE(json_extract(fields, '$.MY_RIG'), json_extract(defaults, '$.MY_RIG')) rig FROM qsos ${where}`,
  ).all(...args) as {
    call: string; band: string; mode: string; mode_group: string; lotw_qsl: number; dxcc: string | null; country: string | null; state: string | null;
    cqz: string | null; grid: string | null; rig: string | null;
  }[];
  const cty = ctyFor(log);
  const ent = new Map<string, { country: string; fromAdif: boolean; confirmed: boolean; bands: Set<string> }>();
  const byBand: Record<string, { w: Set<string>; c: Set<string> }> = {};
  const states = new Map<string, boolean>();
  const combos = new Map<string, Map<string, boolean>>();
  const zones = new Map<number, boolean>();
  const vucc = new Map<string, Map<string, boolean>>();
  const rigs = new Map<string | null, number>();
  let resolvedN = 0, unknownN = 0;
  for (const r of rows) {
    const qsl = r.lotw_qsl === 1;
    const adif = r.dxcc ? String(Number(r.dxcc)) : null;
    const adifD = adif && adif !== '0' && adif !== 'NaN' ? adif : null;
    const res = cty && (!adifD || !r.cqz) ? cty.resolve(r.call) : null;
    const d = adifD ?? (res ? String(res.dxcc) : null);
    if (!adifD && res) resolvedN++;
    if (!d) unknownN++;
    const state = r.state?.trim().toUpperCase() ?? '';
    if (d) {
      const e = ent.get(d) ?? { country: '', fromAdif: false, confirmed: false, bands: new Set<string>() };
      if (r.country && !e.fromAdif) { e.country = r.country; e.fromAdif = true; }
      else if (!e.country && res && String(res.dxcc) === d) e.country = res.entity;
      e.confirmed ||= qsl;
      e.bands.add(r.band);
      ent.set(d, e);
      const b = (byBand[r.band] ??= { w: new Set(), c: new Set() });
      b.w.add(d);
      if (qsl) b.c.add(d);
    }
    // WAS counts US states only (DXCC 291 USA, 6 Alaska, 110 Hawaii).
    if (/^[A-Z]{2}$/.test(state) && (!d || ['291', '6', '110'].includes(d))) {
      states.set(state, (states.get(state) ?? false) || qsl);
      const keys = [`${r.band.toUpperCase()}|${r.mode_group}`, ...(r.mode.toUpperCase() === 'FT8' ? [`${r.band.toUpperCase()}|FT8`] : [])];
      for (const k of keys) { const m = combos.get(k) ?? new Map<string, boolean>(); m.set(state, (m.get(state) ?? false) || qsl); combos.set(k, m); }
    }
    // WAZ
    let zone = r.cqz ? Number(r.cqz) : NaN;
    if (!(zone >= 1 && zone <= 40) && d === '291' && state) zone = usCqZone(state) ?? NaN;
    if (!(zone >= 1 && zone <= 40) && res && d === String(res.dxcc) && d !== '291') zone = res.cqz;
    if (zone >= 1 && zone <= 40) zones.set(zone, (zones.get(zone) ?? false) || qsl);
    // VUCC
    const band = r.band.toUpperCase();
    if (VUCC_GOAL[band] && r.grid && /^[A-R]{2}\d{2}/i.test(r.grid.trim())) {
      const g = r.grid.trim().slice(0, 4).toUpperCase();
      const m = vucc.get(band) ?? new Map<string, boolean>();
      m.set(g, (m.get(g) ?? false) || qsl);
      vucc.set(band, m);
    }
    const rig = r.rig?.trim() || null;
    rigs.set(rig, (rigs.get(rig) ?? 0) + 1);
  }
  // An entity known only by its DXCC number (no COUNTRY field, call not resolved to it) takes its name from cty.
  const ctyName = new Map<number, string>();
  for (const e of cty?.entities ?? []) if (!e.wae && !ctyName.has(e.dxcc)) ctyName.set(e.dxcc, e.name);
  const entities = [...ent].map(([dxcc, e]) => ({ dxcc, country: titleCase(e.country || ctyName.get(Number(dxcc)) || ''), confirmed: e.confirmed, bands: [...e.bands] }))
    .sort((a, b) => a.country.localeCompare(b.country));
  return {
    station: station ?? null,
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
      confirmed: [...states.values()].filter(Boolean).length,
      states: [...states].map(([state, confirmed]) => ({ state, confirmed })).sort((a, b) => a.state.localeCompare(b.state)),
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
      qsos: rows.length,
      confirmed: rows.filter((r) => r.lotw_qsl === 1).length,
      bands: new Set(rows.map((r) => r.band)).size,
      modes: new Set(rows.map((r) => r.mode_group)).size,
    },
  };
}

/** "UNITED STATES OF AMERICA" to "United States Of America"; mixed case (cty names) is kept. */
function titleCase(s: string): string {
  if (s !== s.toUpperCase()) return s;
  return s.toLowerCase().replace(/\b([a-z])/g, (m) => m.toUpperCase());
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
  /^CQ (WW|World ?Wide)\b/i, /^CQ WPX\b/i, /^CQ 160\b/i, /^CQ WW VHF\b/i, /^CQ World-Wide/i,
  /^ARRL (International )?DX\b/i, /^ARRL (November )?Sweepstakes/i, /^ARRL 10-Meter/i, /^ARRL 160-Meter/i, /^ARRL RTTY Roundup/i,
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
