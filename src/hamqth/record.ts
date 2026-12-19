// What a QSO looks like on its way to HamQTH: the fields HamQTH says it stores and nothing else (its log is public, so
// comments, notes and email addresses stay home), with LoTW's confirmation and paper cards as Club Log gets them.
//
// HamQTH gives a QSO no id: it is named by call, date, time to the minute, band and mode. That key is kept with each
// QSO, since a later edit or delete has to name the copy as it is there.

import { createHash } from 'node:crypto';
import type { AdifRecord } from '../adif.js';
import { clublogFields, type Card, type ClublogRow } from '../clublog/record.js';

/** hamqth.com/developers.php, "Real-time QSO" (2026-12-19), without its eqsl_ fields (the log keeps none of its own). */
const STORED = new Set(['CALL', 'QSO_DATE', 'TIME_ON', 'TIME_OFF', 'BAND', 'FREQ', 'MODE', 'SUBMODE', 'RST_SENT', 'RST_RCVD', 'NAME', 'QTH',
  'QSL_SENT', 'QSL_RCVD', 'QSLSDATE', 'QSLRDATE', 'IOTA', 'TX_PWR', 'GRIDSQUARE', 'MY_GRIDSQUARE', 'CQZ', 'ITUZ', 'CONT', 'DXCC', 'STATE', 'CNTY',
  'LOTW_QSL_RCVD', 'LOTW_QSLRDATE']);

export function hamqthFields(row: ClublogRow, stationCall: string, card?: Card | null): AdifRecord {
  const out: AdifRecord = {};
  for (const [k, v] of Object.entries(clublogFields(row, stationCall, card))) if (STORED.has(k) && v) out[k] = v;
  if (out.CALL) out.CALL = out.CALL.toUpperCase();
  if (out.BAND) out.BAND = out.BAND.toUpperCase();
  if (out.MODE) out.MODE = out.MODE.toUpperCase();
  // to the minute, as HamQTH keeps it
  if (out.TIME_ON) out.TIME_ON = out.TIME_ON.slice(0, 4);
  return out;
}

/** How HamQTH names a QSO. */
export interface HamqthKey { call: string; qso_date: string; time_on: string; band: string; mode: string }

/** HamQTH files a QSO under its submode when it has one (PSK with PSK31 is PSK31), USB and LSB as SSB (tried 2026-12-19). */
export const keyOf = (f: AdifRecord): HamqthKey => {
  const m = (f.SUBMODE || f.MODE || '').toUpperCase();
  return { call: f.CALL ?? '', qso_date: f.QSO_DATE ?? '', time_on: f.TIME_ON ?? '', band: f.BAND ?? '', mode: m === 'USB' || m === 'LSB' ? 'SSB' : m };
};
export const keyText = (k: HamqthKey): string => [k.call, k.qso_date, k.time_on, k.band, k.mode].join('|');
export const keyFrom = (s: string): HamqthKey => {
  const [call = '', qso_date = '', time_on = '', band = '', mode = ''] = s.split('|');
  return { call, qso_date, time_on, band, mode };
};

/** The real-time endpoint's `qso`: lower-case ADIF names. */
export const asJson = (f: AdifRecord): Record<string, string> => Object.fromEntries(Object.entries(f).map(([k, v]) => [k.toLowerCase(), String(v)]));

export const hamqthHash = (f: AdifRecord): string => createHash('sha1').update(JSON.stringify(Object.entries(f).sort(([a], [b]) => a.localeCompare(b)))).digest('hex');
