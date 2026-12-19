// Runtime configuration: station profiles from stations.yaml, credentials and paths from the environment.
//
// Nothing personal lives in the repo. stations.yaml sits in the data directory (see stations.example.yaml);
// credentials come from environment variables that the deployment fills from its secret store.

import { hamqthLogin, type HamqthLogin } from './hamqth/client.js';
import { readFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import YAML from 'yaml';

/** fixed: a home station. portable: an outing at one place (Field Day, a park), usually dated. mobile: the grid
 * changes from QSO to QSO (driving, flying); each QSO carries its own MY_GRIDSQUARE. */
export type StationKind = 'fixed' | 'portable' | 'mobile';

export interface Station {
  /** Short stable id, used in the database and the API. */
  id: string;
  kind: StationKind;
  name: string;
  callsign: string;
  /** 4 or 6 character Maidenhead locator. QSOs whose MY_GRIDSQUARE matches it belong here. */
  grid: string;
  /** First and last day (YYYY-MM-DD, inclusive) this location was in use. Used when a QSO carries no grid. */
  from?: string;
  to?: string;
  dxcc: number;
  state?: string;
  county?: string;
  cqZone?: number;
  ituZone?: number;
  rig?: string;
  antenna?: string;
  /** Upload this station's QSOs to LoTW. Off for archive locations. */
  upload: boolean;
  /** History only: imports and LoTW downloads may fill it, but nothing new can be logged to it. QSOs it still had
   * queued for LoTW when it was archived, dated up to its `to`, keep their place in the queue and still upload. */
  archive: boolean;
  /** Name of the TQSL station location used to sign this station's QSOs. */
  tqslLocation?: string;
}

export interface Config {
  dataDir: string;
  dbPath: string;
  /** stations.yaml: the profiles page writes it. */
  stationsPath: string;
  /** Folder watched for ARRL's .tq6 (and .p12 backups); optional. */
  inboxDir?: string;
  p12Password?: string;
  tqslDir: string;
  stations: Station[];
  lotw: { username?: string; password?: string; baseUrl: string };
  tqsl: { keyPassword?: string; helper: string };
  syncAt: string;
  port: number;
  host: string;
  kumaPushUrl?: string;
  /** QRZ Logbook API keys by station id (QRZ_LOGBOOKS). Secrets: never logged, never served. */
  qrzLogbooks: Record<string, string>;
  /** Club Log REST API token (CLUBLOG_TOKEN, `cl_...`). A secret: never logged, never served. */
  clublogToken?: string;
  /** HamQTH: an API key (HAMQTH_API_KEY), else HAMQTH_USERNAME and HAMQTH_PASSWORD. Secrets: never logged, never served. */
  hamqth?: HamqthLogin;
  /** World Radio League API key (WRL_API_KEY). A secret: never logged, never served. */
  wrlKey?: string;
}

/** The data folder: W1GIV_DATA, else ./data. */
export const dataDirOf = (env: NodeJS.ProcessEnv = process.env) => env.W1GIV_DATA ?? join(process.cwd(), 'data');

/**
 * After a setting changed on the page (src/settings.ts): take the credentials and times from the environment again,
 * in place, so every part of the server holding this Config sees them. Station profiles are not touched here.
 */
export function refreshSecrets(cfg: Config, env: NodeJS.ProcessEnv = process.env): void {
  cfg.lotw = { username: env.LOTW_USERNAME, password: env.LOTW_PASSWORD, baseUrl: env.LOTW_BASE_URL ?? 'https://lotw.arrl.org' };
  cfg.tqsl = { ...cfg.tqsl, keyPassword: env.TQSL_KEY_PASSWORD };
  cfg.p12Password = env.P12_PASSWORD || undefined;
  cfg.syncAt = env.SYNC_AT ?? '03:30';
  cfg.kumaPushUrl = env.KUMA_PUSH_URL || undefined;
  cfg.qrzLogbooks = parseQrzLogbooks(env.QRZ_LOGBOOKS);
  cfg.clublogToken = env.CLUBLOG_TOKEN?.trim() || undefined;
  cfg.hamqth = hamqthLogin(env);
  cfg.wrlKey = env.WRL_API_KEY?.trim() || undefined;
}

export function loadConfig(env: NodeJS.ProcessEnv = process.env): Config {
  const dataDir = dataDirOf(env);
  const stationsPath = env.W1GIV_STATIONS ?? join(dataDir, 'stations.yaml');
  return {
    dataDir,
    stationsPath,
    dbPath: env.W1GIV_DB ?? join(dataDir, 'w1giv.sqlite'),
    inboxDir: env.W1GIV_INBOX || undefined,
    p12Password: env.P12_PASSWORD || undefined,
    tqslDir: env.TQSLDIR ?? join(dataDir, 'tqsl'),
    stations: existsSync(stationsPath) ? parseStations(readFileSync(stationsPath, 'utf8')) : [],
    lotw: {
      username: env.LOTW_USERNAME,
      password: env.LOTW_PASSWORD,
      baseUrl: env.LOTW_BASE_URL ?? 'https://lotw.arrl.org',
    },
    tqsl: {
      keyPassword: env.TQSL_KEY_PASSWORD,
      helper: env.TQSL_CRQ_BIN ?? 'tqsl-crq',
    },
    syncAt: env.SYNC_AT ?? '03:30',
    port: Number(env.PORT ?? 8080),
    host: env.HOST ?? '0.0.0.0',
    kumaPushUrl: env.KUMA_PUSH_URL || undefined,
    qrzLogbooks: parseQrzLogbooks(env.QRZ_LOGBOOKS),
    clublogToken: env.CLUBLOG_TOKEN?.trim() || undefined,
    hamqth: hamqthLogin(env),
    wrlKey: env.WRL_API_KEY?.trim() || undefined,
  };
}

/**
 * Why nothing may run that files QSOs by their station, or null. With no profiles at all (stations.yaml missing, empty
 * or on a drive that is not mounted) every QSO would lose its station, and its copy at QRZ would be deleted.
 */
export function noStations(cfg: Pick<Config, 'stations' | 'stationsPath'>, log: { db: { prepare(sql: string): { get(): unknown } } }): string | null {
  if (cfg.stations.length) return null;
  const n = (log.db.prepare('SELECT COUNT(*) n FROM qsos').get() as { n: number }).n;
  return n ? `no station profiles in ${cfg.stationsPath}, but the log has ${n} QSOs. They would all lose their station. Put the file back and start again.` : null;
}

/**
 * QRZ_LOGBOOKS: a comma list of `stationId=APIKEY`, one QRZ logbook per station profile. A key may hold dashes; only
 * the first `=` splits. A profile without an entry is not linked. Malformed entries are dropped (the key is never
 * echoed in an error).
 */
export function parseQrzLogbooks(text: string | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of (text ?? '').split(',')) {
    const i = part.indexOf('=');
    if (i <= 0) continue;
    const id = part.slice(0, i).trim();
    const key = part.slice(i + 1).trim();
    if (id && key) out[id] = key;
  }
  return out;
}

/** YYYY-MM-DD and a day that exists (no 2026-02-30). */
export function realDay(s: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(s)) return false;
  const d = new Date(`${s}T00:00:00Z`);
  return !Number.isNaN(d.getTime()) && d.toISOString().slice(0, 10) === s;
}

export function parseStations(text: string): Station[] {
  const doc = YAML.parse(text) as { callsign?: string; stations?: Record<string, unknown>[] } | null;
  const defaultCall = doc?.callsign;
  const list = doc?.stations ?? [];
  const seen = new Set<string>();
  const locations = new Map<string, string>();
  return list.map((s, i) => {
    const get = (k: string) => s[k] as string | number | boolean | undefined;
    const id = String(get('id') ?? '').trim();
    const grid = String(get('grid') ?? '').trim();
    const callsign = String(get('callsign') ?? defaultCall ?? '').trim().toUpperCase();
    if (!id || !grid || !callsign) throw new Error(`stations[${i}] needs id, grid and callsign`);
    if (!/^[A-R]{2}\d{2}([A-X]{2})?$/i.test(grid)) throw new Error(`stations[${i}] grid "${grid}" is not a locator`);
    if (seen.has(id)) throw new Error(`duplicate station id ${id}`);
    seen.add(id);
    const date = (k: string) => {
      const v = get(k);
      if (v === undefined || v === null || v === '') return undefined;
      const str = (v as unknown) instanceof Date ? (v as unknown as Date).toISOString().slice(0, 10) : String(v);
      if (!realDay(str)) throw new Error(`stations[${i}].${k} must be a real day, YYYY-MM-DD (not "${str}")`);
      return str;
    };
    // YAML 1.2 reads yes/no as strings; take them, and true/false written either way.
    const bool = (k: string): boolean => {
      const v = get(k);
      if (v === undefined || v === null || v === '') return false;
      if (typeof v === 'boolean') return v;
      const t = String(v).trim().toLowerCase();
      if (['true', 'yes', 'y', 'on'].includes(t)) return true;
      if (['false', 'no', 'n', 'off'].includes(t)) return false;
      throw new Error(`stations[${i}].${k} must be yes/no or true/false, not "${String(v)}"`);
    };
    const num = (k: string) => (get(k) === undefined ? undefined : Number(get(k)));
    const opt = (k: string) => { const v = get(k); return v === undefined || v === null || v === '' ? undefined : String(v).trim(); };
    const kind = String(get('kind') ?? 'fixed').trim().toLowerCase();
    if (!['fixed', 'portable', 'mobile'].includes(kind)) throw new Error(`stations[${i}].kind must be fixed, portable or mobile`);
    const from = date('from');
    // An undated outing would claim every QSO in its square; a portable profile says when it started.
    if (kind === 'portable' && !from) throw new Error(`stations[${i}] is portable and needs from (its first day, YYYY-MM-DD)`);
    if (from && date('to') && date('to')! < from) throw new Error(`stations[${i}] ends (to ${date('to')}) before it starts (from ${from})`);
    const archive = bool('archive');
    const tqslLocation = opt('tqsl_location');
    if (tqslLocation) {
      const other = locations.get(tqslLocation);
      if (other) throw new Error(`stations[${i}].tqsl_location "${tqslLocation}" is already used by ${other}; each profile needs its own TQSL location name`);
      locations.set(tqslLocation, id);
    }
    return {
      id,
      kind: kind as StationKind,
      name: String(get('name') ?? id),
      callsign,
      grid: grid.slice(0, 4).toUpperCase() + grid.slice(4).toLowerCase(),
      from,
      to: date('to'),
      dxcc: Number(get('dxcc') ?? 291),
      state: opt('state')?.toUpperCase(),
      county: opt('county'),
      cqZone: num('cq_zone'),
      ituZone: num('itu_zone'),
      rig: opt('rig'),
      antenna: opt('antenna'),
      upload: bool('upload') && !archive,
      archive,
      tqslLocation,
    };
  });
}
