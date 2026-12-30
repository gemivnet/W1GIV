// DXCC resolver: callsign to DXCC entity, CQ and ITU zones and continent, from AD1C's country file (cty.csv from
// country-files.com, the same data contest loggers use). The file is downloaded weekly and kept in the database;
// until the first download succeeds a built-in copy (prefixes only) answers.
//
//   GET /api/dxcc         which country file is in use
//   GET /api/dxcc/:call   resolve one call (URL-encode the slash in W1AW/P)
//
// cty.csv rows: primary prefix (a leading * marks a WAE-only entity), name, ADIF DXCC number, continent, CQ zone,
// ITU zone, latitude, longitude (west positive), UTC offset (west positive), then the aliases separated by spaces
// and ended by ";". An alias is a prefix, or =CALL for one exact call, optionally followed by (CQ zone)
// [ITU zone] <lat/lon> {continent} ~UTC offset~ overrides.
import type { Log } from '../db.js';
import { Reply, type Feature } from './types.js';
import { CTY_FALLBACK } from './dxcc-fallback.js';
import { FEED, readText, safeFetch } from '../net.js';

export interface CtyEntity {
  prefix: string; name: string; dxcc: number; cont: string; cqz: number; ituz: number; lat: number; lon: number; tz: number;
  /** A WAE-only entity (Sicily, Shetland): counts as its parent DXCC entity. */
  wae: boolean;
}
interface Alias { e: CtyEntity; cqz?: number; ituz?: number; cont?: string; lat?: number; lon?: number; tz?: number }

export interface Resolved {
  call: string;
  dxcc: number;
  /** DXCC entity name (for a WAE-only area, its parent entity). */
  entity: string;
  /** WAE area name when the call is in one (Sicily for IT9), else absent. */
  area?: string;
  prefix: string;
  cqz: number;
  ituz: number;
  cont: string;
  /** Entity (or override) centre in degrees, east positive. */
  lat: number;
  lon: number;
  /** Hours from UTC, east positive. */
  tz: number;
  /** The cty alias that decided: "=K1ABC/P" for an exact call, "VP2E" for a prefix. */
  matched: string;
}

// Suffixes that say how or where a station operates, not which entity: /R rover, /T and /RV are US-style operating
// suffixes ("R" and "T" alone are also European Russia and Tajikistan prefixes, which once made a 2 m rover Russian).
const DROP_SUFFIX = new Set(['P', 'M', 'QRP', 'QRPP', 'A', 'B', 'LH', 'AE', 'AG', 'KT', 'J', 'R', 'RV', 'T']);
/** Maritime and aeronautical mobile are in no DXCC entity. */
const NO_ENTITY = new Set(['MM', 'AM']);

/** Canadian call areas whose CQ and ITU zones are not the country's own 5 and 9 (as in AD1C's big cty.csv); prefixes with letters of their own (VO2, VY1) are in every copy. */
const VE_ZONES: [string, number, number][] = [['2', 5, 4], ['3', 4, 4], ['4', 4, 3], ['5', 4, 3], ['6', 4, 2], ['7', 3, 2], ['8', 1, 3]];
const VE_PREFIXES = 'CF CG CJ CK VA VB VC VE VG VX XL XM'.split(' ');

export class Cty {
  readonly entities: CtyEntity[] = [];
  private exact = new Map<string, Alias>();
  private prefixes = new Map<string, Alias>();
  private names = new Map<number, string>();

  constructor(text: string) {
    for (const raw of text.split(/\r?\n/)) {
      const line = raw.trim();
      if (!line) continue;
      const p = line.split(',');
      if (p.length < 10) continue;
      const wae = p[0]!.startsWith('*');
      const e: CtyEntity = {
        prefix: p[0]!.replace(/^\*/, ''), name: p[1]!.trim(), dxcc: Number(p[2]), cont: p[3]!, cqz: Number(p[4]), ituz: Number(p[5]),
        lat: Number(p[6]), lon: -Number(p[7]), tz: -Number(p[8]), wae,
      };
      if (!Number.isFinite(e.dxcc) || !e.dxcc) continue;
      this.entities.push(e);
      if (!wae && !this.names.has(e.dxcc)) this.names.set(e.dxcc, e.name);
      for (const tok of p.slice(9).join(',').replace(/;\s*$/, '').split(/\s+/)) {
        const m = tok.match(/^(=?)([A-Z0-9/]+)(.*)$/);
        if (!m) continue;
        const a: Alias = { e };
        for (const o of m[3]!.matchAll(/\((\d+)\)|\[(\d+)\]|<([-\d.]+)\/([-\d.]+)>|\{(\w+)\}|~([-\d.]+)~/g)) {
          if (o[1]) a.cqz = Number(o[1]);
          else if (o[2]) a.ituz = Number(o[2]);
          else if (o[3]) { a.lat = Number(o[3]); a.lon = -Number(o[4]); }
          else if (o[5]) a.cont = o[5];
          else if (o[6]) a.tz = -Number(o[6]);
        }
        (m[1] ? this.exact : this.prefixes).set(m[2]!, a);
      }
    }
    // The small cty.csv has no prefixes for Lord Howe and Macquarie, and gives nearly all of Canada one zone
    for (const e of this.entities) if (/^VK(9L|0M)$/.test(e.prefix) && !this.prefixes.has(e.prefix)) this.prefixes.set(e.prefix, { e });
    const ve = this.entities.find((e) => e.dxcc === 1);
    if (ve) for (const [digit, cqz, ituz] of VE_ZONES) for (const p of VE_PREFIXES) if (!this.prefixes.has(p + digit)) this.prefixes.set(p + digit, { e: ve, cqz, ituz });
    // A WAE-only area whose number has no DXCC row of its own keeps its own name.
    for (const e of this.entities) if (!this.names.has(e.dxcc)) this.names.set(e.dxcc, e.name);
  }

  get size(): number { return this.entities.length; }

  /** The DXCC entity of a callsign, or null (maritime/aeronautical mobile, or nothing matches). */
  resolve(input: string): Resolved | null {
    const call = String(input ?? '').toUpperCase().replace(/\s+/g, '');
    if (!/^[A-Z0-9/]+$/.test(call) || !/[A-Z]/.test(call)) return null;
    const ex = this.exact.get(call);
    if (ex) return this.out(call, ex, `=${call}`);
    let parts = call.split('/').filter(Boolean);
    if (parts.length > 1 && NO_ENTITY.has(parts.at(-1)!)) return null;
    let area: string | undefined;
    while (parts.length > 1) {
      const last = parts.at(-1)!;
      if (DROP_SUFFIX.has(last)) parts = parts.slice(0, -1);
      else if (/^\d$/.test(last)) { area = last; parts = parts.slice(0, -1); }
      else break;
    }
    if (parts.length === 1) {
      const base = parts[0]!;
      const bex = this.exact.get(base);
      if (bex && !area) return this.out(call, bex, `=${base}`);
      // W1AW/4: the call as if issued in call area 4.
      const m = area ? base.match(/^(.*?)(\d)([A-Z]+)$/) : null;
      return this.byPrefix(call, m ? `${m[1]}${area}${m[3]}` : base);
    }
    // VP2E/W1AW or W1AW/VP2E: the operating prefix is the part that is a listed prefix as a whole, or ends in a
    // digit (KH6, VE3); otherwise the shorter part, and on a tie the first one.
    const [a, b] = parts as [string, string];
    const isPfx = (s: string) => this.prefixes.has(s) || /^[A-Z0-9]*\d$/.test(s);
    const pfx = isPfx(a) !== isPfx(b) ? (isPfx(a) ? a : b) : b.length < a.length ? b : a;
    return this.byPrefix(call, pfx);
  }

  private byPrefix(call: string, s: string): Resolved | null {
    for (let i = s.length; i >= 1; i--) {
      const hit = this.prefixes.get(s.slice(0, i));
      // KG4 + two letters is Guantanamo Bay; KG4 with a one- or three-letter suffix is an ordinary US call.
      if (hit && s.slice(0, i) === 'KG4' && hit.e.dxcc === 105 && /^KG4([A-Z]|[A-Z]{3})$/.test(s)) continue;
      if (hit) return this.out(call, hit, s.slice(0, i));
    }
    return null;
  }

  private out(call: string, a: Alias, matched: string): Resolved {
    const e = a.e;
    return {
      call, dxcc: e.dxcc, entity: e.wae ? this.names.get(e.dxcc)! : e.name, ...(e.wae ? { area: e.name } : {}), prefix: e.prefix,
      cqz: a.cqz ?? e.cqz, ituz: a.ituz ?? e.ituz, cont: a.cont ?? e.cont, lat: a.lat ?? e.lat, lon: a.lon ?? e.lon, tz: a.tz ?? e.tz,
      matched,
    };
  }
}

// ── persistence and refresh ────────────────────────────────────────────

const SCHEMA = `
CREATE TABLE IF NOT EXISTS dxcc_cty (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  text TEXT NOT NULL,
  url TEXT NOT NULL,
  fetched_at TEXT NOT NULL,
  checked_at TEXT NOT NULL,
  last_modified TEXT
);`;

const DEFAULT_URL = 'https://www.country-files.com/cty/cty.csv';
const WEEK = 7 * 86400_000;
const UA = 'w1giv-station-manager';

/** W1GIV_CTY_URL: where the country file comes from; "off" never downloads (the built-in copy answers). */
function ctyUrl(): string | null {
  const v = process.env.W1GIV_CTY_URL?.trim();
  if (v === 'off' || v === 'none') return null;
  return v || DEFAULT_URL;
}

interface CtyRow { text: string; url: string; fetched_at: string; checked_at: string; last_modified: string | null }

function hasTable(log: Log): boolean {
  return !!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'dxcc_cty'").get();
}

function row(log: Log): CtyRow | undefined {
  return log.db.prepare('SELECT text, url, fetched_at, checked_at, last_modified FROM dxcc_cty WHERE id = 1').get() as CtyRow | undefined;
}

const cache = new WeakMap<Log, { key: string; cty: Cty }>();
let fallback: Cty | null = null;

/** Where the resolver's data came from: the downloaded file (and when), or the built-in copy. */
export interface CtyInfo { source: 'cty.csv' | 'built-in'; url?: string; fetchedAt?: string; checkedAt?: string; entities: number }

/**
 * The resolver for this log: the downloaded country file, or the built-in copy until there is one (also for a bare
 * Log without the feature tables, so tests and tools resolve like production).
 */
export function ctyFor(log: Log): Cty | null {
  const r = hasTable(log) ? row(log) : undefined;
  if (!r) return (fallback ??= new Cty(CTY_FALLBACK));
  const hit = cache.get(log);
  if (hit && hit.key === r.fetched_at) return hit.cty;
  const cty = new Cty(r.text);
  cache.set(log, { key: r.fetched_at, cty });
  return cty;
}

export function ctyInfo(log: Log): CtyInfo {
  const cty = ctyFor(log);
  const r = cty && hasTable(log) ? row(log) : undefined;
  return r ? { source: 'cty.csv', url: r.url, fetchedAt: r.fetched_at, checkedAt: r.checked_at, entities: cty?.size ?? 0 }
    : { source: 'built-in', entities: cty?.size ?? 0 };
}

/** Resolve a call with this log's resolver (null if unknown or no resolver). */
export function resolveCall(log: Log, call: string): Resolved | null {
  return ctyFor(log)?.resolve(call) ?? null;
}

/**
 * Download the country file if the last check is a week old (or `force`). Sends If-Modified-Since; a 304 only
 * moves checked_at. A body that does not parse into a plausible file (fewer than 300 entities, W1AW not in the
 * USA) is refused and the old copy stays.
 */
export async function refreshCty(log: Log, opts: { fetch?: typeof fetch; now?: Date; force?: boolean } = {}): Promise<'fresh' | 'not-modified' | 'updated' | 'off'> {
  const url = ctyUrl();
  if (!url) return 'off';
  const now = opts.now ?? new Date();
  const r = row(log);
  if (!opts.force && r && now.getTime() - Date.parse(r.checked_at) < WEEK) return 'fresh';
  const headers: Record<string, string> = { 'User-Agent': UA };
  if (r?.last_modified && r.url === url) headers['If-Modified-Since'] = r.last_modified;
  const res = await safeFetch(url, { headers, signal: AbortSignal.timeout(60_000) }, opts.fetch);
  const at = now.toISOString();
  if (res.status === 304 && r) {
    log.db.prepare('UPDATE dxcc_cty SET checked_at = ? WHERE id = 1').run(at);
    return 'not-modified';
  }
  if (!res.ok) throw new Error(`cty.csv HTTP ${res.status}`);
  const text = await readText(res, FEED);
  const cty = new Cty(text);
  if (cty.size < 300 || cty.resolve('W1AW')?.dxcc !== 291) throw new Error(`cty.csv from ${url} does not look like a country file`);
  log.db.prepare(
    `INSERT INTO dxcc_cty (id, text, url, fetched_at, checked_at, last_modified) VALUES (1, ?, ?, ?, ?, ?)
     ON CONFLICT(id) DO UPDATE SET text = excluded.text, url = excluded.url, fetched_at = excluded.fetched_at,
       checked_at = excluded.checked_at, last_modified = excluded.last_modified`,
  ).run(text, url, at, at, res.headers.get('last-modified'));
  return 'updated';
}

export const dxcc: Feature = {
  name: 'dxcc',
  schema: SCHEMA,
  routes: [
    { method: 'GET', path: '/api/dxcc', handle: ({ log }) => ctyInfo(log) },
    {
      method: 'GET',
      path: /^\/api\/dxcc\/(?<call>.+)$/,
      handle: ({ log, params }) => {
        let call: string;
        try { call = decodeURIComponent(params.call!).toUpperCase().trim(); } catch { return new Reply(400, { error: 'bad callsign' }); }
        if (!/^[A-Z0-9/]{1,20}$/.test(call)) return new Reply(400, { error: 'bad callsign' });
        const r = resolveCall(log, call);
        if (!r) {
          const why = /\/(MM|AM)$/.test(call) ? 'maritime and aeronautical mobile are in no DXCC entity' : 'no DXCC entity matches';
          return new Reply(404, { error: `${call}: ${why}` });
        }
        return { ...r, source: ctyInfo(log) };
      },
    },
  ],
  start(_cfg, log) {
    const tick = () => { refreshCty(log).catch((e: Error) => console.error(`dxcc: ${e.message}`)); };
    const first = setTimeout(tick, 5_000);
    const every = setInterval(tick, 6 * 3600_000);
    return () => { clearTimeout(first); clearInterval(every); };
  },
};

// cty.csv gives the whole USA one CQ zone (5); the real zone follows the state.
const US_CQ: Record<string, number> = {};
for (const [z, states] of [
  [3, 'WA OR CA NV ID UT AZ'],
  [4, 'MT WY CO NM ND SD NE KS OK TX MN IA MO AR LA WI IL MI IN OH KY TN MS AL'],
  [5, 'ME NH VT MA RI CT NY NJ PA DE MD DC VA WV NC SC GA FL'],
  [1, 'AK'], [31, 'HI'],
] as const) for (const s of states.split(' ')) US_CQ[s] = z;

/** CQ zone of a US state (two-letter code), or undefined. */
export function usCqZone(state: string): number | undefined {
  return US_CQ[state.trim().toUpperCase()];
}
