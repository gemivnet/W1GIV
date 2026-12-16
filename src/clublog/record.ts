// What a QSO looks like on its way to Club Log: the same ADIF as QRZ gets (the log's standard fields, the station's
// call, no other service's QSL state), plus the confirmations Club Log charts: LOTW_QSL_RCVD from LoTW's own match,
// and QSL_RCVD / QSL_SENT only from a paper card in the QSL table. The QSL_RCVD a LoTW report writes into the fields
// is LoTW's, not a card, so it never goes as one. Bands go lower case ("20m", "70cm"), the way Club Log names them.
// The hash of the record decides whether a QSO changed since it went up.

import { createHash } from 'node:crypto';
import type { AdifRecord } from '../adif.js';
import { qrzAdif, qrzFields, type QrzRow } from '../qrzlog/record.js';

export interface ClublogRow extends QrzRow { lotw_qsl: number; lotw_qsl_date: string | null }
export interface Card { sent_at: string | null; rcvd_at: string | null }

const ymd = (d: string | null | undefined) => { const v = (d ?? '').replace(/-/g, '').slice(0, 8); return /^\d{8}$/.test(v) ? v : ''; };

export function clublogFields(row: ClublogRow, stationCall: string, card?: Card | null): AdifRecord {
  const out: AdifRecord = { ...qrzFields(row, stationCall) };
  if (out.BAND) out.BAND = out.BAND.toLowerCase();
  if (out.BAND_RX) out.BAND_RX = out.BAND_RX.toLowerCase();
  if (row.lotw_qsl === 1) {
    out.LOTW_QSL_RCVD = 'Y';
    const d = ymd(row.lotw_qsl_date);
    if (d) out.LOTW_QSLRDATE = d;
  }
  if (card?.rcvd_at) { out.QSL_RCVD = 'Y'; const d = ymd(card.rcvd_at); if (d) out.QSLRDATE = d; }
  if (card?.sent_at) { out.QSL_SENT = 'Y'; const d = ymd(card.sent_at); if (d) out.QSLSDATE = d; }
  return Object.fromEntries(Object.entries(out).sort(([a], [b]) => a.localeCompare(b)));
}

export const clublogAdif = qrzAdif;

export function clublogHash(adif: string): string {
  return createHash('sha1').update(adif).digest('hex');
}
