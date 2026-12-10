// What a contact would do for the live station's awards (DXCC, WAS, WAZ, VUCC), and what the log already has with a
// call. Read from awards() in extras.ts, again only when the log changes.
import type { Log } from '../../db.js';
import { awards, awardScope, cachedPlaces, lookupKey, noArrlCredit, stateOf, US_STATES, VUCC_GOAL } from '../../extras.js';
import { resolveCall, usCqZone } from '../dxcc.js';
import { splitCall } from '../spots.js';
import { lotwOf, listLoaded } from './lotw.js';

export interface Why { kind: 'entity' | 'entity-band' | 'entity-confirm' | 'state' | 'state-confirm' | 'grid' | 'zone' | 'call'; text: string; big: boolean }
export interface Worked { n: number; last: string; bands: string[] }

const NAMES: Record<string, string> = Object.fromEntries(('AL Alabama,AK Alaska,AZ Arizona,AR Arkansas,CA California,CO Colorado,CT Connecticut,DE Delaware,FL Florida,GA Georgia,HI Hawaii,ID Idaho,IL Illinois,IN Indiana,IA Iowa,'
  + 'KS Kansas,KY Kentucky,LA Louisiana,ME Maine,MD Maryland,MA Massachusetts,MI Michigan,MN Minnesota,MS Mississippi,MO Missouri,MT Montana,NE Nebraska,NV Nevada,NH New Hampshire,NJ New Jersey,NM New Mexico,NY New York,'
  + 'NC North Carolina,ND North Dakota,OH Ohio,OK Oklahoma,OR Oregon,PA Pennsylvania,RI Rhode Island,SC South Carolina,SD South Dakota,TN Tennessee,TX Texas,UT Utah,VT Vermont,VA Virginia,WA Washington,WV West Virginia,WI Wisconsin,WY Wyoming')
  .split(',').map((x) => [x.slice(0, 2), x.slice(3)]));
export const isState = (s: string) => US_STATES.has(s);

/** W1AW/4, W1AW/7 and the rest are different operations under one call: each is worked on its own. */
const workedKey = (call: string) => { const b = splitCall(call).base; return b === 'W1AW' ? call.toUpperCase() : b; };

interface Need {
  sig: string; checked: number;
  entities: Map<string, { confirmed: boolean; bands: Set<string> }>; states: Map<string, boolean>; zones: Set<number>; grids: Map<string, Set<string>>;
  worked: Map<string, { n: number; last: string; bands: Set<string> }>;
  memo: Map<string, Why[]>;
}
const needs = new WeakMap<Log, Need>();

function need(log: Log): Need {
  const old = needs.get(log);
  const t = Date.now();
  if (old && t - old.checked < 2000) return old;
  const s = log.db.prepare('SELECT COUNT(*) AS n, MAX(updated_at) AS u, SUM(lotw_qsl) AS q FROM qsos').get() as { n: number; u: string | null; q: number | null };
  const { home, scope } = awardScope(log.stationList);
  const ids = home === null ? null : scope.dxcc.stations;
  const sig = `${s.n}|${s.u}|${s.q}|${home}|${ids?.join()}|${lookupKey(log)}`;
  if (old?.sig === sig) { old.checked = t; return old; }
  const a = awards(log);
  const worked: Need['worked'] = new Map();
  for (const r of log.db.prepare(`SELECT call, band, ts FROM qsos WHERE coalesce(json_extract(fields, '$.APP_W1GIV_BUSTED'), '') != 'Y'${ids ? ` AND station IN (${ids.map(() => '?').join()})` : ''} ORDER BY ts`).all(...(ids ?? [])) as { call: string; band: string; ts: string }[]) {
    const k = workedKey(r.call);
    const w = worked.get(k) ?? { n: 0, last: '', bands: new Set<string>() };
    w.n++; w.last = r.ts; w.bands.add(r.band.toUpperCase());
    worked.set(k, w);
  }
  const n: Need = {
    sig, checked: t, worked, memo: new Map(),
    entities: new Map(a.dxcc.entities.map((e) => [String(e.dxcc), { confirmed: e.confirmed, bands: new Set(e.bands.map((b) => b.toUpperCase())) }])),
    states: new Map(a.was.states.map((x) => [x.state, x.confirmed])),
    zones: new Set(a.waz.zones.map((z) => z.zone)),
    grids: new Map(Object.entries(a.vucc).map(([b, v]) => [b.toUpperCase(), new Set(v.grids.map((g) => g.grid))])),
  };
  needs.set(log, n);
  return n;
}

export function workedOf(log: Log, call: string): Worked | null {
  const w = need(log).worked.get(workedKey(call));
  return w ? { n: w.n, last: w.last, bands: [...w.bands] } : null;
}
export const workedOnBand = (log: Log, call: string, band: string) => !!need(log).worked.get(workedKey(call))?.bands.has(band.toUpperCase());

/** State and grid of a call from the lookup cache; nothing is asked over the net. A call with a slash is not at home. */
export function lookedUp(log: Log, call: string): { state: string | null; grid: string | null } {
  const c = call.toUpperCase();
  return { state: stateOf(log, c).state, grid: splitCall(c).base === c ? cachedPlaces(log).get(c)?.grid ?? null : null };
}

/** What the contact would move, best first. */
export function whyFor(log: Log, call: string, band: string, grid: string | null): Why[] {
  const n = need(log), B = band.toUpperCase();
  const key = `${call}|${B}|${grid ?? ''}|${listLoaded(log) ?? ''}`;
  const hit = n.memo.get(key);
  if (hit) return hit;
  const out: Why[] = [];
  const add = (kind: Why['kind'], text: string, big = false) => out.push({ kind, text, big });
  const r = resolveCall(log, call);
  const us = !!r && [291, 6, 110].includes(r.dxcc);
  const state = stateOf(log, call, { grid }).state;
  const arrl = !noArrlCredit(B); // 60 m counts for no DXCC or WAS
  const e = r ? n.entities.get(String(r.dxcc)) : undefined;
  // a confirmation only comes from a new contact on LoTW: not with a station known not to use it, nor one already
  // worked on this band
  const l = lotwOf(log, call);
  const canConfirm = l !== null && !(l && Date.parse(l.last) < Date.now() - 365 * 86400_000) && !n.worked.get(workedKey(call))?.bands.has(B);
  if (r && !e && arrl) add('entity', `New country: ${r.entity}`, true);
  if (state && arrl && !n.states.has(state)) add('state', `New state: ${NAMES[state]}`, true);
  const zone = r ? (us ? (state ? usCqZone(state) : undefined) : r.cqz) : undefined;
  if (zone && !n.zones.has(zone)) add('zone', `New CQ zone: ${zone}`, true);
  const g = grid?.slice(0, 4).toUpperCase();
  if (g && VUCC_GOAL[B] && !n.grids.get(B)?.has(g)) add('grid', `New grid on ${B.toLowerCase()}: ${g}`, true);
  if (r && e && arrl && !e.confirmed && canConfirm) add('entity-confirm', `Could confirm ${r.entity}`);
  if (state && arrl && n.states.get(state) === false && canConfirm) add('state-confirm', `Could confirm ${NAMES[state]}`);
  if (r && e && B && arrl && !e.bands.has(B)) add('entity-band', `${r.entity}: new on ${B.toLowerCase()}`);
  if (!n.worked.has(workedKey(call))) add('call', 'New call');
  if (n.memo.size > 4000) n.memo.clear();
  n.memo.set(key, out);
  return out;
}
