// Solar and propagation data from N0NBH (hamqsl.com/solarxml.php): fetched hourly, kept in memory and in the
// solar_cache table so a restart shows the last value at once. N0NBH updates every few hours; once an hour is plenty.
import { recordSolar } from './perf.js';
import type { Feature } from './types.js';
import { Reply } from './types.js';
import type { Log } from '../db.js';
import { solarEveryMs, solarRetryMs } from '../gap.js';
import { rustOwns } from '../owns.js';
import { readText, safeFetch, SMALL } from '../net.js';

/** N0NBH's feed; W1GIV_SOLAR_URL points tests at a stand-in. */
const feedUrl = () => process.env.W1GIV_SOLAR_URL?.trim() || 'https://www.hamqsl.com/solarxml.php';
const UA = 'w1giv-station-manager';

export interface SolarBand { band: string; day?: string; night?: string }
export interface SolarVhf { name: string; location: string; value: string }
export interface Solar {
  /** N0NBH's own timestamp as ISO, when it parses (the feed writes "08 Dec 2026 1222 GMT"). */
  updated: string | null;
  updatedText: string;
  sfi: number | null;
  a: number | null;
  k: number | null;
  xray: string;
  sunspots: number | null;
  solarWind: number | null;
  bz: number | null;
  protonFlux: number | null;
  electronFlux: number | null;
  aurora: number | null;
  geomagField: string;
  signalNoise: string;
  muf: string;
  bands: SolarBand[];
  vhf: SolarVhf[];
  source: string;
}

const tag = (xml: string, name: string) => {
  const m = xml.match(new RegExp(`<${name}>([\\s\\S]*?)</${name}>`));
  return m ? m[1].trim() : '';
};
const num = (s: string) => (s !== '' && Number.isFinite(Number(s)) ? Number(s) : null);

const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec'];
function n0nbhTime(s: string): string | null {
  const m = s.match(/^(\d{1,2}) (\w{3}) (\d{4}) (\d{2})(\d{2}) GMT$/);
  const mon = m ? MONTHS.indexOf(m[2].toLowerCase()) : -1;
  if (!m || mon < 0) return null;
  return new Date(Date.UTC(Number(m[3]), mon, Number(m[1]), Number(m[4]), Number(m[5]))).toISOString();
}

/** Parse N0NBH's solarxml. Throws when the text is not that feed. */
export function parseSolarXml(xml: string): Solar {
  if (!/<solardata>/.test(xml)) throw new Error('not an N0NBH solar feed');
  const bands = new Map<string, SolarBand>();
  for (const m of xml.matchAll(/<band name="([^"]+)" time="(day|night)">([^<]*)<\/band>/g)) {
    const b = bands.get(m[1]) ?? { band: m[1] };
    b[m[2] as 'day' | 'night'] = m[3].trim();
    bands.set(m[1], b);
  }
  const vhf = [...xml.matchAll(/<phenomenon name="([^"]+)" location="([^"]+)">([^<]*)<\/phenomenon>/g)]
    .map((m) => ({ name: m[1], location: m[2], value: m[3].trim() }));
  const updatedText = tag(xml, 'updated');
  return {
    updated: n0nbhTime(updatedText),
    updatedText,
    sfi: num(tag(xml, 'solarflux')),
    a: num(tag(xml, 'aindex')),
    k: num(tag(xml, 'kindex')),
    xray: tag(xml, 'xray'),
    sunspots: num(tag(xml, 'sunspots')),
    solarWind: num(tag(xml, 'solarwind')),
    bz: num(tag(xml, 'magneticfield')),
    protonFlux: num(tag(xml, 'protonflux')),
    electronFlux: num(tag(xml, 'electonflux')), // sic: N0NBH's tag name
    aurora: num(tag(xml, 'aurora')),
    geomagField: tag(xml, 'geomagfield'),
    signalNoise: tag(xml, 'signalnoise'),
    muf: tag(xml, 'muf'),
    bands: [...bands.values()],
    vhf,
    source: 'N0NBH, hamqsl.com',
  };
}

let current: { data: Solar; fetchedAt: string } | null = null;
let lastError: string | null = null;

/** N0NBH updates every hour or so; its own timestamp this old means the feed itself has stopped (we still fetch it). */
export const STALE_MS = 6 * 3600_000;
/** Why the data is old, or null: N0NBH's own timestamp is over STALE_MS old (or unreadable). */
export function staleness(d: Pick<Solar, 'updated' | 'updatedText'>, now = Date.now()): string | null {
  if (!d.updated) return `N0NBH gives no readable update time ("${d.updatedText}")`;
  const h = Math.floor((now - Date.parse(d.updated)) / 3600_000);
  return now - Date.parse(d.updated) > STALE_MS ? `N0NBH has not updated its data for ${h} hours (last ${d.updatedText})` : null;
}

/** For /api/health: when the last fetch worked (N0NBH's own time once that is stale), and the error if any. */
export const solarHealth = (log?: Log) => {
  if (log && rustOwns('solar')) return ownedHealth(log);
  if (!current) return { okAt: null, error: lastError };
  const stale = staleness(current.data);
  // Fetching works but N0NBH itself froze: report its own (old) time, so the health check goes stale too.
  return { okAt: stale && current.data.updated ? current.data.updated : current.fetchedAt, error: lastError ?? stale };
};

/** The Rust server owns the fetch: its copy is in the log, and the error of its last attempt in state `solar.error`. */
function ownedHealth(log: Log) {
  const row = log.db.prepare('SELECT fetched_at, xml FROM solar_cache WHERE id = 1').get() as { fetched_at: string; xml: string } | undefined;
  const lastErr = log.getState('solar.error') ?? null;
  let data: Solar | null = null;
  try { if (row) data = parseSolarXml(row.xml); } catch { /* replaced on the next fetch */ }
  if (!data || !row) return { okAt: null, error: lastErr };
  const stale = staleness(data);
  return { okAt: stale && data.updated ? data.updated : row.fetched_at, error: lastErr ?? stale };
}

function load(log: Log): void {
  const row = log.db.prepare('SELECT fetched_at, xml FROM solar_cache WHERE id = 1').get() as { fetched_at: string; xml: string } | undefined;
  if (!row) return;
  try { current = { data: parseSolarXml(row.xml), fetchedAt: row.fetched_at }; recordSolar(log, current.data, Date.parse(row.fetched_at)); } catch { /* replaced on the next fetch */ }
}

async function refresh(log: Log): Promise<void> {
  try {
    const res = await safeFetch(feedUrl(), { headers: { 'User-Agent': UA }, signal: AbortSignal.timeout(30_000) });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const xml = await readText(res, SMALL);
    const data = parseSolarXml(xml);
    const fetchedAt = new Date().toISOString();
    log.db.prepare(`INSERT INTO solar_cache (id, fetched_at, xml) VALUES (1, ?, ?)
      ON CONFLICT(id) DO UPDATE SET fetched_at = excluded.fetched_at, xml = excluded.xml`).run(fetchedAt, xml);
    current = { data, fetchedAt };
    lastError = null;
    recordSolar(log, data);
  } catch (e) {
    lastError = (e as Error).message;
  }
}

export const solar: Feature = {
  name: 'solar',
  schema: 'CREATE TABLE IF NOT EXISTS solar_cache (id INTEGER PRIMARY KEY CHECK (id = 1), fetched_at TEXT NOT NULL, xml TEXT NOT NULL);',
  routes: [{
    method: 'GET', path: '/api/solar',
    handle: ({ log }) => {
      if (!current) load(log);
      if (!current) return new Reply(503, { error: lastError ? `no solar data yet (${lastError})` : 'no solar data yet' });
      return { ...current.data, fetchedAt: current.fetchedAt, error: lastError, stale: staleness(current.data) };
    },
  }],
  start: (_cfg, log) => {
    if (rustOwns('solar')) return; // W1GIV_RUST_OWNS: the Rust server fetches and answers
    load(log);
    // Fetch when the stored copy is an hour old (at once after a long stop), then hourly; retry in 10 min on errors.
    const EVERY_MS = solarEveryMs();
    let timer: NodeJS.Timeout;
    const tick = async () => {
      await refresh(log);
      timer = setTimeout(tick, lastError ? solarRetryMs() : EVERY_MS);
    };
    const age = current ? Date.now() - Date.parse(current.fetchedAt) : Infinity;
    timer = setTimeout(tick, Math.max(0, EVERY_MS - age));
    return () => clearTimeout(timer);
  },
};
