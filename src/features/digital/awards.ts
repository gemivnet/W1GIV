// What a contact would do for the live station's awards (DXCC, WAS, WAZ, VUCC), and what the log already has with a
// call. Read from awards() in extras.ts, again only when the log changes.
import type { Log } from '../../db.js';
import { awards, awardScope, cachedPlaces, lookupKey, noArrlCredit, stateOf, US_STATES, VUCC_GOAL } from '../../extras.js';
import { resolveCall, usCqZone } from '../dxcc.js';
import { splitCall } from '../spots.js';
import { gridContacts } from '../grids.js';
import { lotwOf, listLoaded } from './lotw.js';

export interface Why { kind: 'entity' | 'entity-band' | 'entity-confirm' | 'state' | 'state-confirm' | 'grid' | 'grid-confirm' | 'grid-band-confirm' | 'zone' | 'call'; text: string; big: boolean;
  /** The same in a few words, for a chip. */ short?: string;
  /** A confirmation that is not coming: they do not use LoTW, or have sent it nothing for a year. */ weak?: 'none' | 'idle' }
export interface Worked { n: number; last: string; bands: string[] }

const NAMES: Record<string, string> = Object.fromEntries(('AL Alabama,AK Alaska,AZ Arizona,AR Arkansas,CA California,CO Colorado,CT Connecticut,DE Delaware,FL Florida,GA Georgia,HI Hawaii,ID Idaho,IL Illinois,IN Indiana,IA Iowa,'
  + 'KS Kansas,KY Kentucky,LA Louisiana,ME Maine,MD Maryland,MA Massachusetts,MI Michigan,MN Minnesota,MS Mississippi,MO Missouri,MT Montana,NE Nebraska,NV Nevada,NH New Hampshire,NJ New Jersey,NM New Mexico,NY New York,'
  + 'NC North Carolina,ND North Dakota,OH Ohio,OK Oklahoma,OR Oregon,PA Pennsylvania,RI Rhode Island,SC South Carolina,SD South Dakota,TN Tennessee,TX Texas,UT Utah,VT Vermont,VA Virginia,WA Washington,WV West Virginia,WI Wisconsin,WY Wyoming')
  .split(',').map((x) => [x.slice(0, 2), x.slice(3)]));
export const isState = (s: string) => US_STATES.has(s);

/** W1AW/4, W1AW/7 and the rest are different operations under one call: each is worked on its own. */
const workedKey = (call: string) => { const b = splitCall(call).base; return b === 'W1AW' ? call.toUpperCase() : b; };

/** Who has confirmed something: on the Digital page it is confirmed only when both have (the owner, 2026-12-14). */
interface By { lotw: boolean; qrz: boolean }
interface Need {
  sig: string; checked: number;
  entities: Map<string, By & { bands: Set<string> }>; states: Map<string, By>; zones: Set<number>; grids: Map<string, Set<string>>;
  worked: Map<string, { n: number; last: string; bands: Set<string> }>;
  /** Every grid contacted, with each band and who confirmed it there. */ squares: Map<string, Map<string, By>>;
  memo: Map<string, Why[]>;
}
const needs = new WeakMap<Log, Need>();

function need(log: Log): Need {
  const old = needs.get(log);
  const t = Date.now();
  if (old && t - old.checked < 2000) return old;
  const s = log.db.prepare("SELECT COUNT(*) AS n, MAX(updated_at) AS u, SUM(lotw_qsl) AS q, SUM(qrz_confirmed_at IS NOT NULL OR qrz_status = 'confirmed') AS z FROM qsos").get() as { n: number; u: string | null; q: number | null; z: number | null };
  const { home, scope } = awardScope(log.stationList);
  const ids = home === null ? null : scope.dxcc.stations;
  const sig = `${s.n}|${s.u}|${s.q}|${s.z}|${home}|${ids?.join()}|${lookupKey(log)}`;
  if (old?.sig === sig) { old.checked = t; return old; }
  const a = awards(log), q = awards(log, undefined, 'qrz');
  const qEnt = new Set(q.dxcc.entities.filter((e) => e.confirmed).map((e) => e.dxcc)), qSt = new Set(q.was.states.filter((x) => x.confirmed).map((x) => x.state));
  const worked: Need['worked'] = new Map();
  for (const r of log.db.prepare(`SELECT call, band, ts FROM qsos WHERE coalesce(json_extract(fields, '$.APP_W1GIV_BUSTED'), '') != 'Y'${ids ? ` AND station IN (${ids.map(() => '?').join()})` : ''} ORDER BY ts`).all(...(ids ?? [])) as { call: string; band: string; ts: string }[]) {
    const k = workedKey(r.call);
    const w = worked.get(k) ?? { n: 0, last: '', bands: new Set<string>() };
    w.n++; w.last = r.ts; w.bands.add(r.band.toUpperCase());
    worked.set(k, w);
  }
  const squares: Need['squares'] = new Map();
  for (const c of gridContacts(log)) {
    if (!c.grid) continue;
    const m = squares.get(c.grid) ?? new Map<string, By>(), B = c.band.toUpperCase(), b = m.get(B) ?? { lotw: false, qrz: false };
    b.lotw ||= c.lotw; b.qrz ||= c.qrz;
    squares.set(c.grid, m.set(B, b));
  }
  const n: Need = {
    squares, sig, checked: t, worked, memo: new Map(),
    entities: new Map(a.dxcc.entities.map((e) => [String(e.dxcc), { lotw: e.confirmed, qrz: qEnt.has(e.dxcc), bands: new Set(e.bands.map((b) => b.toUpperCase())) }])),
    states: new Map(a.was.states.map((x) => [x.state, { lotw: x.confirmed, qrz: qSt.has(x.state) }])),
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

export interface GridHave { g: string; have: 'no' | 'other-band' | 'yes' }
/** Whether a grid has been contacted: never, only on other bands, or on this one. */
export function gridHave(log: Log, grid: string | null, band: string): GridHave | null {
  const g = grid?.slice(0, 4).toUpperCase();
  if (!g || !/^[A-R]{2}\d{2}$/.test(g)) return null;
  const s = need(log).squares.get(g);
  return { g, have: !s ? 'no' : s.has(band.toUpperCase()) ? 'yes' : 'other-band' };
}

/** State and grid of a call from the lookup cache; nothing is asked over the net. A call with a slash is not at home. */
export function lookedUp(log: Log, call: string): { state: string | null; grid: string | null } {
  const c = call.toUpperCase();
  return { state: stateOf(log, c).state, grid: splitCall(c).base === c ? cachedPlaces(log).get(c)?.grid ?? null : null };
}

/** Which confirmations are missing, for a label: "LoTW", "QRZ", "LoTW, QRZ"; null when both are there. */
const missing = (b: By | undefined) => (b && (!b.lotw || !b.qrz) ? [!b.lotw && 'LoTW', !b.qrz && 'QRZ'].filter(Boolean).join(', ') : null);
const noneFrom = (m: string) => `no ${m.replace(', ', ' or ')} confirmation yet`;

/**
 * What the contact would move, in the owner's order (2026-12-10): DXCC, CQ zone, state, grid; then what is only
 * unconfirmed. Unconfirmed means LoTW or QRZ has no confirmation yet (2026-12-14: "unconfirmed if it's unconfirmed on
 * one or the other"). A grid is unconfirmed when no band has it confirmed ('grid-confirm', what "New or unconfirmed"
 * looks for); confirmed on another band but not this one is 'grid-band-confirm', looked for only by the last step of
 * Looking for (the owner, 2026-12-16: "New or unconfirmed should only do unconfirmed grids in general").
 */
export function whyFor(log: Log, call: string, band: string, grid: string | null): Why[] {
  const n = need(log), B = band.toUpperCase();
  const key = `${call}|${B}|${grid ?? ''}|${listLoaded(log) ?? ''}`;
  const hit = n.memo.get(key);
  if (hit) return hit;
  const out: Why[] = [];
  const add = (kind: Why['kind'], text: string, short: string, big = false, weak?: Why['weak']) => out.push({ kind, text, short, big, ...(weak ? { weak } : {}) });
  const r = resolveCall(log, call);
  const us = !!r && [291, 6, 110].includes(r.dxcc);
  const state = stateOf(log, call, { grid }).state;
  const arrl = !noArrlCredit(B); // 60 m counts for no DXCC or WAS
  const e = r ? n.entities.get(String(r.dxcc)) : undefined;
  // a confirmation only comes from a new contact on LoTW: not with one already worked on this band, and hardly with a
  // station that does not use it (said, but not counted as a reason to call)
  // the station's LoTW habits matter only where LoTW is what is missing; nothing says who uses QRZ's logbook
  const l = lotwOf(log, call);
  const lotwWeak = l === null ? 'none' as const : l && Date.parse(l.last) < Date.now() - 365 * 86400_000 ? 'idle' as const : undefined;
  const canConfirm = !n.worked.get(workedKey(call))?.bands.has(B);
  const unconfirmed = (kind: Why['kind'], what: string, short: string, m: string) => {
    const weak = m.includes('LoTW') ? lotwWeak : undefined;
    const unsure = weak === 'none' ? ', but they do not use LoTW' : weak ? `, but they have sent LoTW nothing since ${l!.last.slice(0, 7)}` : '';
    add(kind, `${what}, ${noneFrom(m)}${unsure}`, `${short} (${m})`, false, weak);
  };
  if (r && !e && arrl) add('entity', `New DXCC: ${r.entity}`, `New DXCC: ${r.entity}`, true);
  const zone = r ? (us ? (state ? usCqZone(state) : undefined) : r.cqz) : undefined;
  if (zone && !n.zones.has(zone)) add('zone', `New CQ zone: ${zone}`, `New CQ zone: ${zone}`, true);
  if (state && arrl && !n.states.has(state)) add('state', `New state: ${NAMES[state]}`, `New state: ${state}`, true);
  const g = grid?.slice(0, 4).toUpperCase();
  if (g && VUCC_GOAL[B] && !n.grids.get(B)?.has(g)) add('grid', `New grid ${B.toLowerCase()}: ${g}`, `New grid ${B.toLowerCase()}: ${g}`, true);
  const me = missing(e), ms = state ? missing(n.states.get(state)) : null;
  if (r && e && arrl && me && canConfirm) unconfirmed('entity-confirm', `Unconfirmed DXCC: ${r.entity}`, 'Unconfirmed DXCC', me);
  if (state && arrl && ms && canConfirm) unconfirmed('state-confirm', `Unconfirmed state: ${NAMES[state]}`, `Unconfirmed state: ${state}`, ms);
  const sq = g && /^[A-R]{2}\d{2}$/.test(g) ? n.squares.get(g) : undefined;
  // in general: each of LoTW and QRZ has it confirmed on some band
  const anyBand = sq ? [...sq.values()].reduce((a, b) => ({ lotw: a.lotw || b.lotw, qrz: a.qrz || b.qrz }), { lotw: false, qrz: false }) : undefined;
  const mg = missing(anyBand), mb = missing(sq?.get(B));
  if (g && mg && canConfirm) unconfirmed('grid-confirm', `Unconfirmed grid: ${g}`, `Unconfirmed grid: ${g}`, mg);
  else if (g && mb && canConfirm) unconfirmed('grid-band-confirm', `Unconfirmed grid ${B.toLowerCase()}: ${g}`, `Unconfirmed grid ${B.toLowerCase()}: ${g}`, mb);
  if (r && e && B && arrl && !e.bands.has(B)) add('entity-band', `New DXCC on ${B.toLowerCase()}: ${r.entity}`, `New DXCC on ${B.toLowerCase()}`);
  if (!n.worked.has(workedKey(call))) add('call', 'Never contacted', 'Never contacted');
  out.sort((a, b) => Number(!!a.weak) - Number(!!b.weak) || 0);
  if (n.memo.size > 4000) n.memo.clear();
  n.memo.set(key, out);
  return out;
}
