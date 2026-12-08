// Which station location a QSO belongs to.
//
// The grid the QSO was logged from decides first (MY_GRIDSQUARE, compared on the 4-character square, an exact
// 6-character match winning). Only a QSO with no grid at all falls back to the date ranges. A QSO that names a
// grid no station has, or matches nothing, stays unassigned, and unassigned QSOs are never uploaded.
//
// Profile dates (from/to) are local days in the server's time zone (TZ, America/Chicago in production): a Field
// Day QSO at 19:30 CDT on Sunday is 00:30 UTC Monday, and still belongs to the outing that ends on Sunday.
//
// The callsign is STATION_CALLSIGN only (OPERATOR is the person at the key, a guest op, never the station). A
// profile of that exact call is tried first; failing that, one whose call is the same after dropping a portable
// suffix (W1GIV/M, W1GIV/P for a record stamped W1GIV, as WSJT-X always does), and the other way round.

import type { Station } from './config.js';
import { adifTimestamp, type AdifRecord } from './adif.js';

export const UNASSIGNED = 'unassigned';

const PORTABLE = new Set(['M', 'P', 'AM', 'QRP']);
/** The call without portable suffixes: W1GIV/M -> W1GIV. A prefix (VE3/W1GIV) or a /MM (no DXCC entity) stays. */
export function baseCall(call: string): string {
  const parts = call.trim().toUpperCase().split('/');
  while (parts.length > 1 && PORTABLE.has(parts[parts.length - 1]!)) parts.pop();
  return parts.join('/');
}

const DAY_FMT = new Map<string, Intl.DateTimeFormat>();
/** The local day (YYYY-MM-DD) of a moment in the server's time zone (the TZ environment variable). */
export function localDay(t: Date | string | number = new Date(), tz: string | undefined = process.env.TZ || undefined): string {
  const key = tz ?? '';
  let f = DAY_FMT.get(key);
  if (!f) {
    try { f = new Intl.DateTimeFormat('en-CA', { timeZone: tz, year: 'numeric', month: '2-digit', day: '2-digit' }); }
    catch { f = new Intl.DateTimeFormat('en-CA', { year: 'numeric', month: '2-digit', day: '2-digit' }); }
    DAY_FMT.set(key, f);
  }
  const p = Object.fromEntries(f.formatToParts(new Date(t)).map((x) => [x.type, x.value]));
  return `${p.year}-${p.month}-${p.day}`;
}

/** The local day a QSO was made on: QSO_DATE and TIME_ON are UTC. Without a time the UTC date is all there is. */
export function qsoDay(rec: AdifRecord): string | undefined {
  const d = rec.QSO_DATE?.trim();
  if (!d || !/^\d{8}$/.test(d)) return undefined;
  const ts = rec.TIME_ON?.trim() ? adifTimestamp(d, rec.TIME_ON) : null;
  return ts ? localDay(ts) : `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}`;
}

export function assignStation(rec: AdifRecord, stations: Station[]): string {
  const call = (rec.STATION_CALLSIGN ?? '').trim().toUpperCase();
  const day = qsoDay(rec);
  if (!call) return assignAmong(rec, stations, day);
  const exact = stations.filter((s) => s.callsign.toUpperCase() === call);
  const hit = exact.length ? assignAmong(rec, exact, day) : UNASSIGNED;
  if (hit !== UNASSIGNED) return hit;
  const base = baseCall(call);
  const kin = stations.filter((s) => s.callsign.toUpperCase() !== call && baseCall(s.callsign) === base);
  return kin.length ? assignAmong(rec, kin, day) : UNASSIGNED;
}

function assignAmong(rec: AdifRecord, ofCall: Station[], day: string | undefined): string {
  const covers = (s: Station) => !!day && (!s.from || day >= s.from) && (!s.to || day <= s.to);
  // Several profiles share a grid (a portable outing in the home square): among those whose dates cover the QSO,
  // a dated outing first, then a fixed station, and an undated portable or mobile one only when nothing else is
  // left (so adding one never takes history away from the home station).
  const one = (list: Station[]): Station | undefined => {
    if (list.length <= 1) return list[0];
    const dated = list.filter(covers);
    if (dated.length === 1) return dated[0];
    const pick = (xs: Station[]) => (xs.length === 1 ? xs[0] : undefined);
    const outing = dated.filter((s) => s.kind !== 'fixed' && (s.from || s.to));
    if (outing.length) return pick(outing);
    const fixed = dated.filter((s) => s.kind === 'fixed');
    if (fixed.length) return pick(fixed);
    return pick(dated);
  };
  const placed = ofCall.filter((s) => s.kind !== 'mobile');
  const grid = (rec.MY_GRIDSQUARE ?? '').trim().toUpperCase();
  if (grid.length >= 4) {
    const exact = grid.length >= 6 ? placed.filter((s) => s.grid.toUpperCase() === grid.slice(0, 6)) : [];
    const square = placed.filter((s) => s.grid.slice(0, 4).toUpperCase() === grid.slice(0, 4));
    const hit = (exact.length ? one(exact) : undefined) ?? one(square);
    if (hit) return hit.id;
    // A grid no placed profile has: a mobile profile of this call whose dates cover the QSO
    const mob = ofCall.filter((s) => s.kind === 'mobile' && (covers(s) || !day));
    return mob.length === 1 ? mob[0]!.id : UNASSIGNED;
  }
  if (!day) return UNASSIGNED;
  // No grid: the dates decide, among placed profiles only (a mobile QSO without its grid cannot be placed).
  return one(placed.filter(covers))?.id ?? UNASSIGNED;
}

/** The station new QSOs go to today (a local day): not an archive, dates cover today; a dated outing wins. */
export function liveStation<T extends Pick<Station, 'archive' | 'from' | 'to' | 'kind'>>(stations: T[], today = localDay()): T | undefined {
  const on = stations.filter((s) => !s.archive && (!s.from || s.from <= today) && (!s.to || s.to >= today));
  return on.find((s) => s.kind !== 'fixed' && (s.from || s.to)) ?? on[0] ?? stations.find((s) => !s.archive);
}

/** Fields a QSO inherits from its station when the logger left them out. */
export function stationDefaults(s: Station): AdifRecord {
  // A mobile QSO's grid and county are where it was made, so the profile does not stamp its own
  const mobile = s.kind === 'mobile';
  const out: AdifRecord = { STATION_CALLSIGN: s.callsign, MY_DXCC: String(s.dxcc) };
  if (!mobile) out.MY_GRIDSQUARE = s.grid;
  if (s.state && !mobile) out.MY_STATE = s.state;
  if (s.county && !mobile) out.MY_CNTY = s.state ? `${s.state},${s.county}` : s.county;
  // A mobile crosses zone lines; its zones come from the position at upload (sync.ts mobile groups), not the profile
  if (s.cqZone && !mobile) out.MY_CQ_ZONE = String(s.cqZone);
  if (s.ituZone && !mobile) out.MY_ITU_ZONE = String(s.ituZone);
  if (s.rig) out.MY_RIG = s.rig;
  if (s.antenna) out.MY_ANTENNA = s.antenna;
  return out;
}

/** New contacts must land on a live station: never an archive, never unassigned. */
export function newQsoProblems(cfg: { stations: Station[] }, records: AdifRecord[]): { index: number; call?: string; reason: string }[] {
  const out: { index: number; call?: string; reason: string }[] = [];
  records.forEach((r, index) => {
    const id = assignStation(r, cfg.stations);
    const st = cfg.stations.find((s) => s.id === id);
    if (id === UNASSIGNED || !st) out.push({ index, call: r.CALL, reason: 'matches no station profile (check MY_GRIDSQUARE / STATION_CALLSIGN)' });
    else if (st.archive) out.push({ index, call: r.CALL, reason: `station ${st.id} is an archive; nothing new can be logged to it` });
  });
  return out;
}
