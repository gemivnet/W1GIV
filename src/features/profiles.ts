// Station profiles from the UI: create, edit, archive and delete profiles in stations.yaml (comments kept, the
// previous file saved as stations.yaml.prev), reload them in place and re-sort the log onto them. A mobile profile
// also has a current position (grid, state, county) that logging stamps on each QSO; it changes as you move.
import { copyFileSync, existsSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import YAML, { isMap, isSeq, YAMLMap, YAMLSeq } from 'yaml';
import { parseStations, realDay, type Config, type Station, type StationKind } from '../config.js';
import { profileWarnings } from '../stations.js';
import type { Log } from '../db.js';
import { gridToLatLon } from '../geo.js';
import { clock } from '../extras.js';
import { usCqZone } from './dxcc.js';
import { Reply, type Ctx, type Feature } from './types.js';

class Bad extends Error {}

export interface Position { grid: string; state?: string; county?: string; at?: string; source?: string }

/** Where a station is now: a mobile profile's last reported position, any other profile's own grid. */
export function positionOf(log: Log, s: Station): Position {
  if (s.kind === 'mobile') {
    const raw = log.getState(`station.${s.id}.position`);
    if (raw) { try { return JSON.parse(raw) as Position; } catch { /* fall through */ } }
  }
  return { grid: s.grid, state: s.state, county: s.county };
}

export const stationsJson = (cfg: Config, log: Log) => cfg.stations.map((s) => ({ ...s, here: positionOf(log, s) }));

const GRID = /^[A-R]{2}\d{2}([A-X]{2})?$/i;
const fmtGrid = (g: string) => g.slice(0, 4).toUpperCase() + g.slice(4).toLowerCase();

/** ITU zone for the 48 states by longitude (zones 6, 7, 8 split at 110 W and 90 W). */
export function usItuZone(grid: string): number | undefined {
  const ll = gridToLatLon(grid);
  if (!ll) return undefined;
  return ll.lon < -110 ? 6 : ll.lon < -90 ? 7 : 8;
}


/** The YAML fields for a profile from a request body, checked; `old` fills what the body leaves out. */
function fieldsFrom(b: Record<string, unknown>, old: Station | undefined, defaultCall: string): Record<string, unknown> {
  const str = (k: string, max = 60) => (b[k] === undefined ? undefined : String(b[k] ?? '').trim().slice(0, max));
  const kind = (str('kind') ?? old?.kind ?? 'fixed').toLowerCase() as StationKind;
  if (!['fixed', 'portable', 'mobile'].includes(kind)) throw new Bad('kind is fixed, portable or mobile');
  const grid = str('grid', 6) ?? old?.grid ?? '';
  if (!GRID.test(grid)) throw new Bad(kind === 'mobile' ? 'give a starting grid (it changes as you move)' : 'grid must be a 4 or 6 character locator');
  const callsign = (str('callsign', 20) ?? old?.callsign ?? defaultCall).toUpperCase();
  if (!/^[A-Z0-9]{3,}(\/[A-Z0-9]{1,4})?$/.test(callsign) || !/\d/.test(callsign)) throw new Bad('callsign looks wrong');
  const from = str('from') ?? old?.from ?? '';
  const to = str('to') ?? old?.to ?? '';
  for (const d of [from, to]) if (d && !realDay(d)) throw new Bad(`${d} is not a real day; dates are YYYY-MM-DD`);
  if (from && to && to < from) throw new Bad('the last day is before the first');
  // An undated outing would claim QSOs from its square for ever; a portable profile says when it started.
  if (kind === 'portable' && !from) throw new Bad('a portable outing needs its first day (from)');
  const dxcc = Number(b.dxcc ?? old?.dxcc ?? 291);
  if (!Number.isInteger(dxcc) || dxcc < 1 || dxcc > 600) throw new Bad('dxcc is an entity number (291 is the USA)');
  const state = (str('state', 2) ?? old?.state ?? '').toUpperCase();
  const us = dxcc === 291;
  // A zone follows the state and grid unless it was typed: '' means derive it; a value equal to the stored one that
  // was itself derived (the form sends the stored zone back) is re-derived, so moving a profile moves its zones.
  const zone = (k: string, oldV: number | undefined, oldDerived: number | undefined, derived: number | undefined) => {
    if (b[k] === '') return derived;
    const v = b[k] === undefined ? oldV : Number(b[k]);
    if (!v || !Number.isInteger(v)) return derived;
    return v === oldV && oldV === oldDerived ? derived : v;
  };
  const archive = b.archive !== undefined ? b.archive === true : old?.archive ?? false;
  const name = str('name', 60) ?? old?.name ?? '';
  const out: Record<string, unknown> = {
    kind: kind === 'fixed' ? undefined : kind,
    name: name || undefined,
    callsign,
    grid: fmtGrid(grid),
    from: from || undefined, to: to || undefined,
    dxcc,
    state: state || undefined,
    county: (str('county', 40) ?? old?.county) || undefined,
    // a mobile profile's zones change with it; only what is typed is kept
    cq_zone: zone('cqZone', old?.cqZone, old && us && old.state ? usCqZone(old.state) : undefined, us && state && kind !== 'mobile' ? usCqZone(state) : undefined),
    itu_zone: zone('ituZone', old?.ituZone, old && us ? usItuZone(old.grid) : undefined, us && kind !== 'mobile' ? usItuZone(grid) : undefined),
    rig: (str('rig', 60) ?? old?.rig) || undefined,
    antenna: (str('antenna', 60) ?? old?.antenna) || undefined,
    upload: archive ? undefined : b.upload !== undefined ? b.upload === true : old ? old.upload : true,
    archive: archive || undefined,
    tqsl_location: (str('tqslLocation', 60) ?? old?.tqslLocation) || undefined,
  };
  if (out.upload && !out.tqsl_location) out.tqsl_location = `${callsign} ${kind === 'mobile' ? 'mobile' : fmtGrid(grid)}${kind === 'portable' && from ? ` ${from}` : ''}`;
  return out;
}

const slug = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 30);

function readDoc(cfg: Config): YAML.Document {
  const text = existsSync(cfg.stationsPath) ? readFileSync(cfg.stationsPath, 'utf8') : 'stations: []\n';
  const doc = YAML.parseDocument(text);
  if (doc.errors.length) throw new Bad(`stations.yaml does not parse: ${doc.errors[0]!.message}`);
  if (!isSeq(doc.get('stations'))) doc.set('stations', new YAMLSeq());
  // an empty list is written [] ; the profiles added to it are written one per block, like a hand-made file
  (doc.get('stations') as YAMLSeq).flow = false;
  return doc;
}

/** Write the document after checking it parses into profiles, then load those in place and re-sort the log. */
function save(cfg: Config, log: Log, doc: YAML.Document): Station[] {
  const text = doc.toString();
  const next = parseStations(text); // throws on anything the loader would refuse
  const had = existsSync(cfg.stationsPath);
  const previous = had ? readFileSync(cfg.stationsPath, 'utf8') : undefined;
  if (had) copyFileSync(cfg.stationsPath, `${cfg.stationsPath}.prev`);
  // A unique name, so two saves at once never write each other's half-done file.
  const tmp = `${cfg.stationsPath}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 8)}.tmp`;
  writeFileSync(tmp, text, { mode: 0o600 });
  renameSync(tmp, cfg.stationsPath);
  // The Log and every feature hold this same array, so replacing its contents switches everyone at once.
  const before = [...cfg.stations];
  cfg.stations.splice(0, cfg.stations.length, ...next);
  try {
    log.reassign();
  } catch (e) {
    // Re-sorting the log failed (it rolled back): put the old profiles back, on disk and in memory.
    cfg.stations.splice(0, cfg.stations.length, ...before);
    if (previous !== undefined) {
      const back = `${tmp}.restore`;
      writeFileSync(back, previous, { mode: 0o600 });
      renameSync(back, cfg.stationsPath);
    } else rmSync(cfg.stationsPath, { force: true });
    throw new Bad(`profiles not saved: re-sorting the log failed (${(e as Error).message}); the previous stations.yaml is back`);
  }
  return next;
}

function setFields(map: YAMLMap, fields: Record<string, unknown>) {
  for (const [k, v] of Object.entries(fields)) {
    if (v === undefined) map.delete(k);
    else map.set(k, v);
  }
}

export function createProfile(cfg: Config, log: Log, b: Record<string, unknown>): Station {
  const doc = readDoc(cfg);
  const defaultCall = String(doc.get('callsign') ?? cfg.stations[0]?.callsign ?? '');
  const f = fieldsFrom(b, undefined, defaultCall);
  let id = slug(String(b.id ?? '') || String(f.name ?? '') || `${f.kind ?? 'home'}-${f.grid}`);
  if (!id) throw new Bad('give the profile a name');
  const taken = new Set(cfg.stations.map((s) => s.id));
  for (let n = 2; taken.has(id); n++) id = `${id.replace(/-\d+$/, '')}-${n}`;
  const map = doc.createNode({ id }) as YAMLMap;
  setFields(map, f);
  if (f.callsign === defaultCall) map.delete('callsign');
  (doc.get('stations') as YAMLSeq).add(map);
  return save(cfg, log, doc).find((s) => s.id === id)!;
}

function findMap(doc: YAML.Document, id: string): YAMLMap {
  const seq = doc.get('stations') as YAMLSeq;
  const m = seq.items.find((x) => isMap(x) && String((x as YAMLMap).get('id')) === id) as YAMLMap | undefined;
  if (!m) throw new Bad(`no profile ${id}`);
  return m;
}

export function updateProfile(cfg: Config, log: Log, id: string, b: Record<string, unknown>): Station {
  const old = cfg.stations.find((s) => s.id === id);
  if (!old) throw new Bad(`no profile ${id}`);
  const doc = readDoc(cfg);
  const defaultCall = String(doc.get('callsign') ?? '');
  const f = fieldsFrom(b, old, defaultCall);
  const map = findMap(doc, id);
  setFields(map, f);
  if (f.callsign === defaultCall && defaultCall) map.delete('callsign');
  return save(cfg, log, doc).find((s) => s.id === id)!;
}

export function deleteProfile(cfg: Config, log: Log, id: string): { deleted: string } {
  if (!cfg.stations.some((s) => s.id === id)) throw new Bad(`no profile ${id}`);
  const n = (log.db.prepare('SELECT COUNT(*) n FROM qsos WHERE station = ?').get(id) as { n: number }).n;
  if (n > 0) throw new Bad(`${n} QSOs belong to ${id}; archive it instead`);
  const doc = readDoc(cfg);
  const seq = doc.get('stations') as YAMLSeq;
  seq.items = seq.items.filter((x) => !(isMap(x) && String((x as YAMLMap).get('id')) === id));
  save(cfg, log, doc);
  return { deleted: id };
}

export function setPosition(cfg: Config, log: Log, id: string, b: Record<string, unknown>): Position {
  const s = cfg.stations.find((x) => x.id === id);
  if (!s) throw new Bad(`no profile ${id}`);
  if (s.kind !== 'mobile') throw new Bad('only a mobile profile moves; edit the grid of this one instead');
  const grid = String(b.grid ?? '').trim();
  if (!GRID.test(grid)) throw new Bad('grid must be a 4 or 6 character locator');
  const p: Position = {
    grid: fmtGrid(grid), state: String(b.state ?? '').trim().toUpperCase().slice(0, 2) || undefined,
    county: String(b.county ?? '').trim().slice(0, 40) || undefined, at: clock().toISOString(), source: b.source === 'gps' ? 'gps' : 'typed',
  };
  log.setState(`station.${id}.position`, JSON.stringify(p));
  return p;
}

const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad || (e instanceof Error && /^stations\[|duplicate station/.test(e.message))) return new Reply(422, { error: e.message }); throw e; }
};
const P = (rest = '') => new RegExp(`^/api/stations/(?<id>[a-z0-9-]+)${rest}$`);

export const profiles: Feature = {
  name: 'profiles',
  routes: [
    // Pairs of profiles that would leave QSOs unassigned (overlapping dates the assignment rules cannot settle)
    { method: 'GET', path: '/api/stations/warnings', handle: ({ cfg }) => ({ warnings: profileWarnings(cfg.stations) }) },
    { method: 'POST', path: '/api/stations', handle: wrap(async (c) => createProfile(c.cfg, c.log, await obj(c))) },
    { method: 'PUT', path: P(), handle: wrap(async (c) => updateProfile(c.cfg, c.log, c.params.id!, await obj(c))) },
    { method: 'DELETE', path: P(), handle: wrap((c) => deleteProfile(c.cfg, c.log, c.params.id!)) },
    { method: 'PUT', path: P('/position'), handle: wrap(async (c) => setPosition(c.cfg, c.log, c.params.id!, await obj(c))) },
  ],
};

