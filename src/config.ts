// Runtime configuration: station profiles from stations.yaml, credentials and paths from the environment.
//
// Nothing personal lives in the repo. stations.yaml sits in the data directory (see stations.example.yaml);
// credentials come from environment variables that the deployment fills from its secret store.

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
  /** History only: imports and LoTW downloads may fill it, but nothing new can be logged to it. */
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
  tqsl: { keyPassword?: string; binary: string; helper: string; xvfb: boolean };
  syncAt: string;
  port: number;
  host: string;
  kumaPushUrl?: string;
}

export function loadConfig(env: NodeJS.ProcessEnv = process.env): Config {
  const dataDir = env.W1GIV_DATA ?? join(process.cwd(), 'data');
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
      binary: env.TQSL_BIN ?? 'tqsl',
      helper: env.TQSL_CRQ_BIN ?? 'tqsl-crq',
      xvfb: (env.TQSL_XVFB ?? 'true') !== 'false',
    },
    syncAt: env.SYNC_AT ?? '03:30',
    port: Number(env.PORT ?? 8080),
    host: env.HOST ?? '0.0.0.0',
    kumaPushUrl: env.KUMA_PUSH_URL || undefined,
  };
}

export function parseStations(text: string): Station[] {
  const doc = YAML.parse(text) as { callsign?: string; stations?: Record<string, unknown>[] } | null;
  const defaultCall = doc?.callsign;
  const list = doc?.stations ?? [];
  const seen = new Set<string>();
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
      if (!/^\d{4}-\d{2}-\d{2}$/.test(str)) throw new Error(`stations[${i}].${k} must be YYYY-MM-DD`);
      return str;
    };
    const num = (k: string) => (get(k) === undefined ? undefined : Number(get(k)));
    const kind = String(get('kind') ?? 'fixed').trim().toLowerCase();
    if (!['fixed', 'portable', 'mobile'].includes(kind)) throw new Error(`stations[${i}].kind must be fixed, portable or mobile`);
    return {
      id,
      kind: kind as StationKind,
      name: String(get('name') ?? id),
      callsign,
      grid: grid.slice(0, 4).toUpperCase() + grid.slice(4).toLowerCase(),
      from: date('from'),
      to: date('to'),
      dxcc: Number(get('dxcc') ?? 291),
      state: get('state') as string | undefined,
      county: get('county') as string | undefined,
      cqZone: num('cq_zone'),
      ituZone: num('itu_zone'),
      rig: get('rig') as string | undefined,
      antenna: get('antenna') as string | undefined,
      upload: get('upload') === true && get('archive') !== true,
      archive: get('archive') === true,
      tqslLocation: (get('tqsl_location') as string | undefined) ?? undefined,
    };
  });
}
