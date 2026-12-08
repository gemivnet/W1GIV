// What a QSO looks like on its way to a QRZ logbook: the log's standard ADIF fields, the station's call.
//
// Internal fields (APP_W1GIV_*, LoTW's APP_LOTW_* notes, any other APP_ field) and other services' QSL state
// (LoTW, eQSL, Club Log, the paper QSL_RCVD/QSL_SENT pair LoTW's report fills) stay home: QRZ would file a LoTW
// "QSL_RCVD=Y" as a received card. The hash of the record decides whether an uploaded QSO changed since.

import { createHash } from 'node:crypto';
import type { AdifRecord } from '../adif.js';

/** Fields never sent: services' own QSL state. Prefixes end with an underscore. */
const DROP = ['APP_', 'LOTW_', 'EQSL_', 'CLUBLOG_', 'QRZCOM_', 'HRDLOG_', 'HAMLOGEU_', 'HAMQTH_', 'DCL_'];
const DROP_EXACT = new Set(['QSL_RCVD', 'QSL_SENT', 'QSLRDATE', 'QSLSDATE', 'QSL_RCVD_VIA', 'QSL_SENT_VIA', 'STATION_CALLSIGN']);

export interface QrzRow { fields: string; defaults: string; band: string; mode: string; call: string }

/** The ADIF fields of one QSO for QRZ (keys sorted, so the same QSO always gives the same record). */
export function qrzFields(row: QrzRow, stationCall: string): AdifRecord {
  const full: AdifRecord = { ...(JSON.parse(row.defaults || '{}') as AdifRecord), ...(JSON.parse(row.fields) as AdifRecord) };
  const out: AdifRecord = {};
  for (const [k, v] of Object.entries(full)) {
    const key = k.toUpperCase();
    if (v === undefined || v === null || String(v) === '') continue;
    if (DROP_EXACT.has(key) || DROP.some((p) => key.startsWith(p))) continue;
    out[key] = String(v);
  }
  // A record read from FREQ alone still has its band in the row
  if (!out.BAND && row.band) out.BAND = row.band;
  if (!out.MODE && row.mode) out.MODE = row.mode;
  if (!out.CALL) out.CALL = row.call;
  out.STATION_CALLSIGN = stationCall.toUpperCase();
  return Object.fromEntries(Object.entries(out).sort(([a], [b]) => a.localeCompare(b)));
}

/** One ADIF record ending in <eor>, lengths in bytes. */
export function qrzAdif(fields: AdifRecord): string {
  return Object.entries(fields).map(([k, v]) => `<${k}:${Buffer.byteLength(v, 'utf8')}>${v}`).join(' ') + ' <eor>';
}

export function qrzHash(adif: string): string {
  return createHash('sha1').update(adif).digest('hex');
}
