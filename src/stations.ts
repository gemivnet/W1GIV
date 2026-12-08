// Which station location a QSO belongs to.
//
// The grid the QSO was logged from decides first (MY_GRIDSQUARE, compared on the 4-character square, an exact
// 6-character match winning). Only a QSO with no grid at all falls back to the date ranges. A QSO that names a
// grid no station has, or matches nothing, stays unassigned, and unassigned QSOs are never uploaded.

import type { Station } from './config.js';
import type { AdifRecord } from './adif.js';

export const UNASSIGNED = 'unassigned';

export function assignStation(rec: AdifRecord, stations: Station[]): string {
  const call = (rec.STATION_CALLSIGN ?? rec.OPERATOR ?? '').trim().toUpperCase();
  const ofCall = stations.filter((s) => !call || s.callsign === call);
  const d = rec.QSO_DATE?.trim();
  const day = d && /^\d{8}$/.test(d) ? `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}` : undefined;
  const covers = (s: Station) => !!day && (!s.from || day >= s.from) && (!s.to || day <= s.to);
  // Several profiles share a grid (a portable outing in the home square): the one whose dates cover the QSO, and
  // among those the dated outing over the open-ended home.
  const one = (list: Station[]): Station | undefined => {
    if (list.length <= 1) return list[0];
    const dated = list.filter(covers);
    if (dated.length === 1) return dated[0];
    const outing = dated.filter((s) => s.kind !== 'fixed' && (s.from || s.to));
    return outing.length === 1 ? outing[0] : undefined;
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
  return one(ofCall.filter(covers))?.id ?? UNASSIGNED;
}

/** The station new QSOs go to today: not an archive, dates cover today; a dated outing wins over the home station. */
export function liveStation<T extends Pick<Station, 'archive' | 'from' | 'to' | 'kind'>>(stations: T[], today = new Date().toISOString().slice(0, 10)): T | undefined {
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
  if (s.cqZone) out.MY_CQ_ZONE = String(s.cqZone);
  if (s.ituZone) out.MY_ITU_ZONE = String(s.ituZone);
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
