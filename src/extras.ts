// Read-only views for the web app: award progress from the log, and the WA7BNM contest calendar.
import { readFileSync, existsSync, statSync } from 'node:fs';
import { join, extname, normalize } from 'node:path';
import type { ServerResponse } from 'node:http';
import type { Log } from './db.js';

export interface AwardProgress {
  station: string | null;
  dxcc: { worked: number; confirmed: number; byBand: Record<string, { worked: number; confirmed: number }>; entities: { dxcc: string; country: string; confirmed: boolean; bands: string[] }[] };
  was: { worked: number; confirmed: number; states: { state: string; confirmed: boolean }[] };
  totals: { qsos: number; confirmed: number; bands: number; modes: number };
}

/**
 * DXCC and WAS progress. Only QSOs whose DXCC entity is known count (LoTW sends it with every QSL; loggers often
 * do too); a QSO without one is in the log but not in these numbers.
 */
export function awards(log: Log, station?: string): AwardProgress {
  const where = station ? 'WHERE station = ?' : '';
  const args = station ? [station] : [];
  const rows = log.db.prepare(
    `SELECT band, mode_group, lotw_qsl, json_extract(fields, '$.DXCC') dxcc, json_extract(fields, '$.COUNTRY') country,
            json_extract(fields, '$.STATE') state FROM qsos ${where}`,
  ).all(...args) as { band: string; mode_group: string; lotw_qsl: number; dxcc: string | null; country: string | null; state: string | null }[];
  const ent = new Map<string, { country: string; confirmed: boolean; bands: Set<string> }>();
  const byBand: Record<string, { w: Set<string>; c: Set<string> }> = {};
  const states = new Map<string, boolean>();
  for (const r of rows) {
    const d = r.dxcc ? String(Number(r.dxcc)) : null;
    if (d && d !== '0' && d !== 'NaN') {
      const e = ent.get(d) ?? { country: r.country ?? '', confirmed: false, bands: new Set<string>() };
      if (!e.country && r.country) e.country = r.country;
      e.confirmed ||= r.lotw_qsl === 1;
      e.bands.add(r.band);
      ent.set(d, e);
      const b = (byBand[r.band] ??= { w: new Set(), c: new Set() });
      b.w.add(d);
      if (r.lotw_qsl === 1) b.c.add(d);
    }
    // WAS counts US states only (DXCC 291 USA, 6 Alaska, 110 Hawaii).
    if (r.state && /^[A-Z]{2}$/.test(r.state.trim()) && (!d || ['291', '6', '110'].includes(d))) {
      const s = r.state.trim();
      states.set(s, (states.get(s) ?? false) || r.lotw_qsl === 1);
    }
  }
  const entities = [...ent].map(([dxcc, e]) => ({ dxcc, country: titleCase(e.country), confirmed: e.confirmed, bands: [...e.bands] }))
    .sort((a, b) => a.country.localeCompare(b.country));
  return {
    station: station ?? null,
    dxcc: {
      worked: entities.length,
      confirmed: entities.filter((e) => e.confirmed).length,
      byBand: Object.fromEntries(Object.entries(byBand).map(([b, s]) => [b, { worked: s.w.size, confirmed: s.c.size }])),
      entities,
    },
    was: {
      worked: states.size,
      confirmed: [...states.values()].filter(Boolean).length,
      states: [...states].map(([state, confirmed]) => ({ state, confirmed })).sort((a, b) => a.state.localeCompare(b.state)),
    },
    totals: {
      qsos: rows.length,
      confirmed: rows.filter((r) => r.lotw_qsl === 1).length,
      bands: new Set(rows.map((r) => r.band)).size,
      modes: new Set(rows.map((r) => r.mode_group)).size,
    },
  };
}

function titleCase(s: string): string {
  return s.toLowerCase().replace(/\b([a-z])/g, (m) => m.toUpperCase());
}

/** Now, or W1GIV_FAKE_NOW (ISO) so screenshots made from a fixed demo date stay the same. */
export function clock(): Date {
  return process.env.W1GIV_FAKE_NOW ? new Date(process.env.W1GIV_FAKE_NOW) : new Date();
}

export interface Contest { title: string; link: string; when: string; start?: string; end?: string }

const FEED = 'https://www.contestcalendar.com/calendar.rss';
let cache: { at: number; items: Contest[] } | null = null;

/** WA7BNM's contest calendar (next 8 days), cached for 6 hours. */
export async function contests(fetchImpl: typeof fetch = fetch, now = clock()): Promise<Contest[]> {
  // W1GIV_CONTESTS_FILE: read the feed from a file instead (screenshots and tests stay offline and stable).
  if (process.env.W1GIV_CONTESTS_FILE) return parseContestRss(readFileSync(process.env.W1GIV_CONTESTS_FILE, 'utf8'), now);
  if (cache && now.getTime() - cache.at < 6 * 3600 * 1000) return cache.items;
  const res = await fetchImpl(FEED, { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(20_000) });
  if (!res.ok) throw new Error(`contest calendar HTTP ${res.status}`);
  const items = parseContestRss(await res.text(), now);
  cache = { at: now.getTime(), items };
  return items;
}

export function parseContestRss(xml: string, now = new Date()): Contest[] {
  const out: Contest[] = [];
  for (const m of xml.matchAll(/<item>([\s\S]*?)<\/item>/g)) {
    const tag = (t: string) => decodeXml(m[1]!.match(new RegExp(`<${t}>([\\s\\S]*?)</${t}>`))?.[1]?.trim() ?? '');
    const when = tag('description');
    out.push({ title: tag('title').replace(/\s+/g, ' '), link: tag('link'), when, ...contestTimes(when, now) });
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
