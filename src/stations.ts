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
  const grid = (rec.MY_GRIDSQUARE ?? '').trim().toUpperCase();
  if (grid.length >= 4) {
    const exact = ofCall.filter((s) => grid.length >= 6 && s.grid.toUpperCase() === grid.slice(0, 6));
    if (exact.length === 1) return exact[0]!.id;
    const square = ofCall.filter((s) => s.grid.slice(0, 4).toUpperCase() === grid.slice(0, 4));
    if (square.length === 1) return square[0]!.id;
    return UNASSIGNED;
  }
  const d = rec.QSO_DATE?.trim();
  if (!d || !/^\d{8}$/.test(d)) return UNASSIGNED;
  const iso = `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}`;
  const byDate = ofCall.filter((s) => (!s.from || iso >= s.from) && (!s.to || iso <= s.to));
  return byDate.length === 1 ? byDate[0]!.id : UNASSIGNED;
}

/** Fields a QSO inherits from its station when the logger left them out. */
export function stationDefaults(s: Station): AdifRecord {
  const out: AdifRecord = { STATION_CALLSIGN: s.callsign, MY_GRIDSQUARE: s.grid, MY_DXCC: String(s.dxcc) };
  if (s.state) out.MY_STATE = s.state;
  if (s.county) out.MY_CNTY = s.state ? `${s.state},${s.county}` : s.county;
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
