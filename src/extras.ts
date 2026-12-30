// Read-only views for the web app: award progress from the log, and the WA7BNM contest calendar.
import { readFileSync } from 'node:fs';
import { contestsCacheMs } from './gap.js';
import type { Log } from './db.js';
import type { Station } from './config.js';
import { ctyFor, resolveCall, usCqZone } from './features/dxcc.js';
import { gridToLatLon, pathTo } from './geo.js';
import { liveStation } from './stations.js';
import { readText, safeFetch, SMALL } from './net.js';

/** Which station profiles an award counts from, and the rule that picked them. */
export interface AwardScope { stations: string[]; rule: string }

export interface AwardProgress {
  station: string | null;
  /**
   * Each award counts the contacts its own rules allow: DXCC and WAZ from every profile in the same DXCC entity,
   * WAS from profiles within 50 miles of the station, VUCC from profiles within 200 km (124 miles).
   */
  scope: { dxcc: AwardScope; was: AwardScope; waz: AwardScope; vucc: AwardScope };
  dxcc: {
    worked: number; confirmed: number; byBand: Record<string, { worked: number; confirmed: number }>;
    /** fromCall: every contact with the entity got it from the callsign alone (no DXCC field): check before chasing a card. */
    entities: { dxcc: string; country: string; confirmed: boolean; bands: string[]; confirmedBands: string[]; fromCall: boolean }[];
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
export const VUCC_GOAL: Record<string, number> = {
  '6M': 100, '2M': 100, '1.25M': 50, '70CM': 50, '33CM': 25, '23CM': 25, '13CM': 10, '9CM': 5, '6CM': 5, '3CM': 5,
};
export const US_STATES = new Set('AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY'.split(' '));
export const US_ENTITIES = ['291', '6', '110'];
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
  // itself when picked, never toward another station's awards, and nothing of the live stations goes into its own
  const pool = stations.filter((s) => s.id === home.id || !s.archive);
  const entity = pool.filter((s) => s.id === home.id || s.dxcc === home.dxcc).map((s) => s.id);
  if (home.archive) {
    const s = { stations: [home.id], rule: 'This archived station only' };
    return { home: home.id, scope: { dxcc: s, was: s, waz: s, vucc: s } };
  }
  const near = (r: number) => pool.filter((s) => s.id === home.id || km(home, s) <= r).map((s) => s.id);
  return {
    home: home.id,
    scope: {
      dxcc: { stations: entity, rule: 'Every profile in the same DXCC entity, archived ones left out' },
      waz: { stations: entity, rule: 'Every profile in the same DXCC entity, archived ones left out' },
      was: { stations: near(WAS_RADIUS_KM), rule: 'Profiles within 50 miles of this station' },
      vucc: { stations: near(VUCC_RADIUS_KM), rule: 'Profiles within 124 miles of this station' },
    },
  };
}

/** A state as ARRL counts it: DC counts for Maryland (WAS rule 3). Null for anything that is not a US state. */
export function usState(s: string | null | undefined): string | null {
  const x = (s ?? '').trim().toUpperCase();
  return x === 'DC' ? 'MD' : US_STATES.has(x) ? x : null;
}

/** Changes whenever the lookup cache does: part of the key of everything worked out from it. */
export function lookupKey(log: Log): string {
  // a scan of the whole cache, asked once for every call on the page: the answer may be a few seconds old
  const had = lookupKeys.get(log), now = performance.now();
  if (had && now - had.at < LOOKUP_KEY_MS) return had.key;
  const key = lookupKeyNow(log);
  lookupKeys.set(log, { at: now, key });
  return key;
}
const LOOKUP_KEY_MS = 5000;
const lookupKeys = new WeakMap<Log, { at: number; key: string }>();
/** The next question looks again (a lookup was just saved by hand, or a test wrote one). */
export const lookupChanged = (log: Log) => { lookupKeys.delete(log); };
function lookupKeyNow(log: Log): string {
  try {
    const k = log.db.prepare('SELECT COUNT(*) AS n, MAX(at) AS at, SUM(found) AS f FROM lookup_cache').get() as { n: number; at: string | null; f: number | null };
    return `${k.n}|${k.at}|${k.f}`;
  } catch { return ''; }
}

interface Place { state?: string; grid?: string }
const placeCache = new WeakMap<Log, { key: string; map: Map<string, Place> }>();
/** US state and 4-character grid per call from the lookup cache (any provider that found the call). */
export function cachedPlaces(log: Log): Map<string, Place> {
  const key = lookupKey(log);
  if (!key) return new Map();
  const hit = placeCache.get(log);
  if (hit?.key === key) return hit.map;
  const map = new Map<string, Place>();
  for (const r of log.db.prepare('SELECT call, data FROM lookup_cache WHERE found = 1 AND data IS NOT NULL').all() as { call: string; data: string }[]) {
    try {
      const f = (JSON.parse(r.data) as { fields?: { state?: string; grid?: string; dxcc?: number | string } }).fields;
      const call = r.call.toUpperCase(), p = map.get(call) ?? {};
      const st = f?.dxcc === undefined || US_ENTITIES.includes(String(Number(f.dxcc))) ? usState(f?.state) : null;
      if (st) p.state = st;
      if (f?.grid && /^[A-R]{2}\d{2}/i.test(f.grid)) p.grid ??= f.grid.slice(0, 4).toUpperCase();
      map.set(call, p);
    } catch { /* a bad cache row */ }
  }
  placeCache.set(log, { key, map });
  return map;
}

/** The US states a POTA location names ("US-OH", "US-NC,US-TN"), each once; DC is Maryland. */
export function parkStates(location: string | undefined): string[] {
  return [...new Set((location ?? '').toUpperCase().split(/[,;\s]+/).flatMap((x) => { const m = /^US-([A-Z]{2})$/.exec(x); const st = m && usState(m[1]); return st ? [st] : []; }))];
}

export interface WhereIs { state: string | null; from: 'park' | 'entity' | 'lookup' | null; /** DXCC number, or null. */ dxcc: number | null }
/**
 * The US state a station is in: the one answer Awards, Spots, Digital and the callsign panel share. The park it is in
 * says most; Alaska and Hawaii are entities of their own; else the state on its license, only for a call with nothing
 * after a slash (K3ABX/4 is not at home) and not when the grid it sends is far from the license's.
 */
export function stateOf(log: Log, call: string, hint: { dxcc?: string | number | null; location?: string; grid?: string | null } = {}): WhereIs {
  const c = call.trim().toUpperCase();
  const dxcc = Number(hint.dxcc) || resolveCall(log, c)?.dxcc || null;
  if (!dxcc || !US_ENTITIES.includes(String(dxcc))) return { state: null, from: null, dxcc };
  const entityOf = (st: string) => (st === 'AK' ? 6 : st === 'HI' ? 110 : 291);
  const park = parkStates(hint.location);
  if (park.length) {
    const ents = new Set(park.map(entityOf));
    return { state: park.length === 1 ? park[0]! : null, from: park.length === 1 ? 'park' : null, dxcc: ents.size === 1 ? [...ents][0]! : dxcc };
  }
  if (dxcc !== 291) return { state: dxcc === 6 ? 'AK' : 'HI', from: 'entity', dxcc };
  const none: WhereIs = { state: null, from: null, dxcc };
  const home = c.replace(/\/(QRPP?|AE|AG|KT)$/, '');
  if (hint.location?.trim() || home.includes('/')) return none;
  const p = cachedPlaces(log).get(home);
  if (!p?.state) return none;
  const a = hint.grid ? gridToLatLon(hint.grid.slice(0, 4)) : null, b = p.grid ? gridToLatLon(p.grid) : null;
  return a && b && pathTo(a, b).km > 300 ? none : { state: p.state, from: 'lookup', dxcc };
}

/** One contact as the awards see it: which awards it may count for, and what it counts as in each. */
export interface AwardContact {
  id: number; station: string; call: string; band: string; mode: string; modeGroup: string; ts: string;
  /** Confirmed where it was asked: LoTW unless told otherwise. */
  qsl: boolean;
  /** Who confirmed it. */
  lotw: boolean; qrz: boolean;
  /** Made from the station itself (not only from a profile its awards may also count). */
  own: boolean;
  use: { dxcc: boolean; was: boolean; waz: boolean; vucc: boolean };
  dxcc: string | null;
  /** The entity came from the callsign: no DXCC field. */
  fromCall: boolean;
  country: string | null;
  /** Entity name by the resolver, when it agrees with `dxcc`. */
  ctyName: string | null;
  /** US state; derived: from the callsign lookup, so worked only. */
  state: string | null; derived: boolean;
  zone: number | null; zoneQsl: boolean;
  /** ITU zone from the record (ITUZ), else null: the Map page places the rest by grid or callsign. */
  ituz: number | null;
  /** The record's STATE field as written (a Canadian contact's province is in it too). */
  subdiv: string | null;
  /** 4-character grid. */
  grid: string | null;
  rig: string | null;
}

/** Relayed by someone else's station or the internet (ADIF PROP_MODE): a contact no award here counts. */
const RELAYED = new Set(['RPT', 'ECH', 'IRL', 'INTERNET']);
/** No DXCC or WAS credit on 60 m (ARRL DXCC rule 6, WAS rule 3). CQ's WAZ rules do not leave it out. */
export const noArrlCredit = (band: string) => band.toUpperCase() === '60M';
/**
 * Which awards a contact may count for by the sponsors' rules (arrl.org DXCC, WAS and VUCC rules, cq-amateur-radio.com
 * WAZ rules, read 2026-12): satellites are awards of their own and stay out of all four; repeaters, EchoLink, IRLP and
 * the internet never count; a ship or a plane is in no entity, state or zone, and VUCC leaves out planes; WAZ and VUCC
 * leave out crossband, and VUCC starts in 1983.
 */
function eligible(c: { call: string; band: string; bandRx?: string; prop: string | null; sat: string | null; ts: string }): AwardContact['use'] {
  const prop = (c.prop ?? '').trim().toUpperCase();
  const direct = !(prop === 'SAT' || c.sat || RELAYED.has(prop));
  const land = !/\/(MM|AM)$/i.test(c.call), cross = !!c.bandRx?.trim() && c.bandRx.trim().toUpperCase() !== c.band.toUpperCase();
  const arrl = direct && land && !noArrlCredit(c.band);
  return { dxcc: arrl, was: arrl, waz: direct && land && !cross, vucc: direct && !cross && !/\/AM$/i.test(c.call) && c.ts >= '1983' };
}

/**
 * Every contact with what it counts as, for one station (the live one when none is given). The entity is the
 * record's DXCC field when it has one (LoTW sends it with every QSL), else the callsign resolved with the cty
 * country file (src/features/dxcc.ts). On a confirmed QSO the confirming LoTW record's DXCC, STATE, CQZ and grid
 * win over what a logger wrote first. The CQ zone is the record's CQZ, else the US state's zone, else the resolver's
 * (never the resolver's for the USA, where cty has one zone for all states). A US QSO with no STATE takes the state
 * from the callsign lookup cache, worked only. Confirmed means confirmed in LoTW, unless `via` says QRZ's
 * logbook or either of them (the Awards page's choice; nothing else in the app uses it). Busted calls never count.
 */
export type Via = 'lotw' | 'qrz' | 'both';
export const viaOf = (v: string | null | undefined): Via => (v === 'qrz' || v === 'both' ? v : 'lotw');
export function awardContacts(log: Log, station?: string, via: Via = 'lotw'): { home: string | null; scope: AwardProgress['scope']; contacts: AwardContact[]; busted: number } {
  const { home, scope } = awardScope(log.stationList, station);
  const inScope = {
    dxcc: new Set(scope.dxcc.stations), was: new Set(scope.was.stations), waz: new Set(scope.waz.stations), vucc: new Set(scope.vucc.stations),
  };
  const everything = home === null;
  const rows = log.db.prepare(
    `SELECT q.id, q.station, q.call, q.band, q.mode, q.mode_group, q.ts, q.lotw_qsl, (q.qrz_confirmed_at IS NOT NULL OR q.qrz_status = 'confirmed') qrz_qsl, q.fields, q.defaults,
       CASE WHEN q.lotw_qsl = 1 THEN (SELECT l.fields FROM lotw_records l WHERE l.qso_id = q.id AND l.qsl_rcvd = 'Y' ORDER BY l.seen_at DESC LIMIT 1) END qslf
     FROM qsos q`,
  ).all() as { id: number; station: string; call: string; band: string; mode: string; mode_group: string; ts: string; lotw_qsl: number; qrz_qsl: number; fields: string; defaults: string; qslf: string | null }[];
  const cty = ctyFor(log);
  const contacts: AwardContact[] = [];
  let busted = 0;
  for (const row of rows) {
    const own = everything || row.station === home;
    const f = JSON.parse(row.fields) as Record<string, string>;
    if (f.APP_W1GIV_BUSTED === 'Y') { if (own) busted++; continue; }
    const near = { dxcc: everything || inScope.dxcc.has(row.station), was: everything || inScope.was.has(row.station),
      waz: everything || inScope.waz.has(row.station), vucc: everything || inScope.vucc.has(row.station) };
    if (!own && !near.dxcc && !near.was && !near.waz && !near.vucc) continue;
    const q = row.qslf ? JSON.parse(row.qslf) as Record<string, string> : {};
    const lotw = row.lotw_qsl === 1, qrz = row.qrz_qsl === 1;
    const qsl = via === 'qrz' ? qrz : via === 'both' ? lotw || qrz : lotw;
    const pick = (k: string) => (q[k] && String(q[k]).trim()) || f[k] || null;
    const ok = eligible({ call: row.call, band: row.band, bandRx: f.BAND_RX, prop: pick('PROP_MODE'), sat: pick('SAT_NAME'), ts: row.ts });
    const use = { dxcc: near.dxcc && ok.dxcc, was: near.was && ok.was, waz: near.waz && ok.waz, vucc: near.vucc && ok.vucc };
    const dxccRaw = pick('DXCC');
    const adif = dxccRaw ? String(Number(dxccRaw)) : null;
    const adifD = adif && adif !== '0' && adif !== 'NaN' ? adif : null;
    const cqz = pick('CQZ');
    const res = cty && (!adifD || !cqz) ? cty.resolve(row.call) : null;
    const d = adifD ?? (res ? String(res.dxcc) : null);
    const us = !d || US_ENTITIES.includes(d);
    const entityState = d === '6' ? 'AK' : d === '110' ? 'HI' : null; // Alaska and Hawaii are the entity itself
    let state = us ? usState(pick('STATE')) : null;
    let derived = false;
    if (entityState && (adifD || !state)) { state = entityState; derived = !adifD; }
    else if (!state && d === '291') { state = stateOf(log, row.call, { dxcc: d, grid: f.GRIDSQUARE }).state; derived = !!state; }
    // A state from the lookup is worked, never confirmed; a zone taken from it neither
    let zone = entityState && adifD ? usCqZone(entityState)! : cqz ? Number(cqz) : NaN;
    let zoneQsl = qsl;
    if (!(zone >= 1 && zone <= 40) && d === '291' && state) { zone = usCqZone(state) ?? NaN; zoneQsl = qsl && !derived; }
    if (!(zone >= 1 && zone <= 40) && res && d === String(res.dxcc) && d !== '291') zone = res.cqz;
    // the confirming record's grid when it names another square than the log does
    const lg = f.GRIDSQUARE?.trim(), qg = q.GRIDSQUARE?.trim();
    const grid = qg && (!lg || qg.slice(0, 4).toUpperCase() !== lg.slice(0, 4).toUpperCase()) ? qg : lg;
    contacts.push({
      id: row.id, station: row.station, call: row.call, band: row.band, mode: row.mode, modeGroup: row.mode_group, ts: row.ts, qsl, lotw, qrz, own, use,
      dxcc: d, fromCall: !adifD, country: pick('COUNTRY'), ctyName: res && d === String(res.dxcc) ? res.entity : null,
      state, derived,
      zone: zone >= 1 && zone <= 40 ? zone : null, zoneQsl,
      ituz: (() => { const n = Number(pick('ITUZ')); return n >= 1 && n <= 90 ? n : null; })(),
      subdiv: pick('STATE')?.trim().toUpperCase() || null,
      grid: grid && /^[A-R]{2}\d{2}/i.test(grid) ? grid.slice(0, 4).toUpperCase() : null,
      rig: (f.MY_RIG ?? (JSON.parse(row.defaults || '{}') as Record<string, string>).MY_RIG)?.trim() || null,
    });
  }
  return { home, scope, contacts, busted };
}

/** DXCC, WAS, WAZ, VUCC and rig counts for one station (the live one when none is given), from awardContacts. */
export function awards(log: Log, station?: string, via: Via = 'lotw'): AwardProgress {
  const { home, scope, contacts, busted: bustedN } = awardContacts(log, station, via);
  const cty = ctyFor(log);
  const ent = new Map<string, { country: string; fromAdif: boolean; confirmed: boolean; bands: Map<string, boolean>; fromCall: boolean }>();
  const byBand: Record<string, { w: Set<string>; c: Set<string> }> = {};
  const states = new Map<string, { confirmed: boolean; derived: boolean }>();
  const combos = new Map<string, Map<string, boolean>>();
  const zones = new Map<number, boolean>();
  const vucc = new Map<string, Map<string, boolean>>();
  const rigs = new Map<string | null, number>();
  const own: AwardContact[] = [];
  let resolvedN = 0, unknownN = 0;
  for (const c of contacts) {
    if (c.own) { own.push(c); rigs.set(c.rig, (rigs.get(c.rig) ?? 0) + 1); }
    if (c.use.dxcc && c.dxcc && c.fromCall) resolvedN++;
    if (c.own && !c.dxcc) unknownN++;
    if (c.dxcc && c.use.dxcc) {
      const e = ent.get(c.dxcc) ?? { country: '', fromAdif: false, confirmed: false, bands: new Map<string, boolean>(), fromCall: true };
      if (c.country && !e.fromAdif) { e.country = c.country; e.fromAdif = true; }
      else if (!e.country && c.ctyName) e.country = c.ctyName;
      e.confirmed ||= c.qsl;
      if (!c.fromCall) e.fromCall = false;
      e.bands.set(c.band, (e.bands.get(c.band) ?? false) || c.qsl);
      ent.set(c.dxcc, e);
      const b = (byBand[c.band] ??= { w: new Set(), c: new Set() });
      b.w.add(c.dxcc);
      if (c.qsl) b.c.add(c.dxcc);
    }
    const stQsl = c.qsl && !c.derived;
    const band = c.band.toUpperCase();
    if (c.use.was && c.state) {
      const cur = states.get(c.state);
      states.set(c.state, { confirmed: (cur?.confirmed ?? false) || stQsl, derived: cur ? cur.derived && c.derived : c.derived });
      const keys = [`${band}|${c.modeGroup}`, ...(c.mode.toUpperCase() === 'FT8' ? [`${band}|FT8`] : [])];
      for (const k of keys) { const m = combos.get(k) ?? new Map<string, boolean>(); m.set(c.state, (m.get(c.state) ?? false) || stQsl); combos.set(k, m); }
    }
    if (c.use.waz && c.zone) zones.set(c.zone, (zones.get(c.zone) ?? false) || c.zoneQsl);
    if (c.use.vucc && VUCC_GOAL[band] && c.grid) {
      const m = vucc.get(band) ?? new Map<string, boolean>();
      m.set(c.grid, (m.get(c.grid) ?? false) || c.qsl);
      vucc.set(band, m);
    }
  }
  // An entity known only by its DXCC number (no COUNTRY field, call not resolved to it) takes its name from cty.
  const ctyName = new Map<number, string>();
  for (const e of cty?.entities ?? []) if (!e.wae && !ctyName.has(e.dxcc)) ctyName.set(e.dxcc, e.name);
  const entities = [...ent].map(([dxcc, e]) => ({ dxcc, country: titleCase(e.country || ctyName.get(Number(dxcc)) || ''), confirmed: e.confirmed, bands: [...e.bands.keys()], confirmedBands: [...e.bands].filter(([, c]) => c).map(([b]) => b), fromCall: e.fromCall }))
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
      confirmed: own.filter((r) => r.qsl).length,
      bands: new Set(own.map((r) => r.band)).size,
      modes: new Set(own.map((r) => r.modeGroup)).size,
    },
    busted: bustedN,
  };
}

export type AwardKind = 'dxcc' | 'state' | 'zone' | 'grid';

/** The contacts behind one entity (ADIF number), state, CQ zone or grid on a band, newest first, by the award's own rules. */
export function awardBehind(log: Log, kind: AwardKind, key: string, opts: { band?: string; station?: string; via?: Via } = {}) {
  const { home, contacts } = awardContacts(log, opts.station, opts.via);
  const K = kind === 'state' ? usState(key) ?? key.trim().toUpperCase() : key.trim().toUpperCase(), B = opts.band?.toUpperCase();
  const list = contacts.filter((c) => (!B || c.band.toUpperCase() === B) && (kind === 'dxcc' ? c.use.dxcc && c.dxcc === K
    : kind === 'state' ? c.use.was && c.state === K : kind === 'zone' ? c.use.waz && String(c.zone) === K : c.use.vucc && c.grid === K && !!VUCC_GOAL[c.band.toUpperCase()]))
    .map((c) => ({ id: c.id, call: c.call, band: c.band, mode: c.mode, time: c.ts, station: c.station, lotw: c.lotw, qrz: c.qrz,
      confirmed: kind === 'state' ? c.qsl && !c.derived : kind === 'zone' ? c.zoneQsl : c.qsl, derived: kind === 'state' && c.derived }))
    .sort((a, b) => b.time.localeCompare(a.time));
  return { station: home, worked: list.length > 0, confirmed: list.some((c) => c.confirmed), total: list.length, contacts: list.slice(0, 40) };
}

/** Current DXCC entities and US states the station has never worked (its own rules: an archived profile's contacts do not count). */
export function awardMissing(log: Log, station?: string) {
  const a = awards(log, station);
  const had = new Set(a.dxcc.entities.map((e) => e.dxcc)), st = new Set(a.was.states.map((s) => s.state));
  const out = new Map<number, { dxcc: string; country: string; prefix: string; cont: string; cqz: number }>();
  for (const e of ctyFor(log)?.entities ?? []) {
    if (e.wae || had.has(String(e.dxcc)) || out.has(e.dxcc)) continue;
    out.set(e.dxcc, { dxcc: String(e.dxcc), country: e.name, prefix: e.prefix, cont: e.cont, cqz: e.cqz });
  }
  return { station: a.station, entities: [...out.values()].sort((x, y) => x.country.localeCompare(y.country)), states: [...US_STATES].filter((x) => !st.has(x)).sort() };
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

/** WA7BNM's calendar; W1GIV_CONTESTS_URL points tests at a stand-in. */
const feedUrl = () => process.env.W1GIV_CONTESTS_URL?.trim() || 'https://www.contestcalendar.com/calendar.rss';
let cache: { at: number; items: Contest[] } | null = null;
/** For /api/health: the calendar is fetched when a page asks for it, so only its last result counts. */
export const contestsHealth = { okAt: null as string | null, error: null as string | null };

/** WA7BNM's contest calendar (next 8 days), cached for 6 hours. */
export async function contests(fetchImpl: typeof fetch = fetch, now = clock()): Promise<Contest[]> {
  // W1GIV_CONTESTS_FILE: read the feed from a file instead (screenshots and tests stay offline and stable).
  if (process.env.W1GIV_CONTESTS_FILE) return parseContestRss(readFileSync(process.env.W1GIV_CONTESTS_FILE, 'utf8'), now);
  if (cache && now.getTime() - cache.at < contestsCacheMs()) return cache.items;
  try {
    const res = await safeFetch(feedUrl(), { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(20_000) }, fetchImpl);
    if (!res.ok) throw new Error(`contest calendar HTTP ${res.status}`);
    const items = parseContestRss(await readText(res, SMALL), now);
    cache = { at: now.getTime(), items };
    contestsHealth.okAt = now.toISOString(); contestsHealth.error = null;
    return items;
  } catch (e) {
    contestsHealth.error = (e as Error).message;
    // The last good copy beats nothing for up to two days: the feed covers a week ahead, and the page shows what it has
    if (cache && now.getTime() - cache.at < 8 * contestsCacheMs()) return cache.items;
    throw e;
  }
}

export function parseContestRss(xml: string, now = new Date()): Contest[] {
  const out: Contest[] = [];
  for (let from = xml.indexOf('<item>'); from >= 0;) {
    const to = xml.indexOf('</item>', from + 6);
    if (to < 0) break;
    const body = xml.slice(from + 6, to);
    from = xml.indexOf('<item>', to + 7);
    const tag = (t: string) => {
      const a = body.indexOf(`<${t}>`), b = a < 0 ? -1 : body.indexOf(`</${t}>`, a + t.length + 2);
      return decodeXml(b < 0 ? '' : body.slice(a + t.length + 2, b).trim());
    };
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

/** CDATA sections opened up; one that never closes is left, and ends the search (a pattern searched on for each). */
export function openCdata(s: string): string {
  let out = '', from = 0;
  for (;;) {
    const i = s.indexOf('<![CDATA[', from), j = i < 0 ? -1 : s.indexOf(']]>', i + 9);
    if (j < 0) return out + s.slice(from);
    out += s.slice(from, i) + s.slice(i + 9, j);
    from = j + 3;
  }
}

function decodeXml(s: string): string {
  return openCdata(s).replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'").replace(/&amp;/g, '&');
}
