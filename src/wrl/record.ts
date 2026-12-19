// What a QSO looks like on its way to World Radio League: the fields its API takes and nothing else. Comments, notes and
// email addresses stay home. Your own grid always goes along: left out, World Radio League fills in the one of your
// profile, which is wrong for a QSO made somewhere else (seen 2026-12-19).

import type { AdifRecord } from '../adif.js';
import { qrzFields, type QrzRow } from '../qrzlog/record.js';

export interface WrlContact {
  call: string; timestamp: string; freq?: number; band: string; mode: string; stationCallsign: string;
  rstSent?: string; rstRcvd?: string; txPwr?: string; myGridsquare?: string; name?: string; gridsquare?: string; qth?: string; state?: string; operator?: string;
}

const grid = (g?: string) => /^[A-R]{2}(\d\d([A-X]{2}(\d\d)?)?)?/i.exec(g ?? '')?.[0];

export function wrlContact(row: QrzRow, stationCall: string): WrlContact {
  const f = qrzFields(row, stationCall), d = f.QSO_DATE ?? '', t = (f.TIME_ON ?? '').padEnd(6, '0'), mhz = Number(f.FREQ);
  const cut = (v: string | undefined, n: number) => v?.trim().slice(0, n) || undefined;
  const c: WrlContact = {
    call: (f.CALL ?? '').toUpperCase(), timestamp: `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6, 8)}T${t.slice(0, 2)}:${t.slice(2, 4)}:${t.slice(4, 6)}Z`,
    freq: mhz > 0 ? mhz : undefined, band: (f.BAND ?? '').toLowerCase(), mode: (f.SUBMODE || f.MODE || '').toUpperCase(), stationCallsign: stationCall.toUpperCase(),
    rstSent: cut(f.RST_SENT, 10), rstRcvd: cut(f.RST_RCVD, 10), txPwr: cut(f.TX_PWR, 20), myGridsquare: grid(f.MY_GRIDSQUARE), name: cut(f.NAME, 255),
    gridsquare: grid(f.GRIDSQUARE), qth: cut(f.QTH, 100), state: cut(f.STATE, 50), operator: cut(f.OPERATOR?.toUpperCase(), 100),
  };
  return JSON.parse(JSON.stringify(c)) as WrlContact;
}

/** The same contact for the ADIF file of an import. */
export function wrlAdif(c: WrlContact): AdifRecord {
  const t = c.timestamp.replace(/[-:TZ]/g, '');
  const out: Record<string, string | undefined> = {
    CALL: c.call, QSO_DATE: t.slice(0, 8), TIME_ON: t.slice(8, 14), BAND: c.band, FREQ: c.freq === undefined ? undefined : String(c.freq), MODE: c.mode, STATION_CALLSIGN: c.stationCallsign,
    RST_SENT: c.rstSent, RST_RCVD: c.rstRcvd, TX_PWR: c.txPwr, MY_GRIDSQUARE: c.myGridsquare, NAME: c.name, GRIDSQUARE: c.gridsquare, QTH: c.qth, STATE: c.state, OPERATOR: c.operator,
  };
  return Object.fromEntries(Object.entries(out).filter(([, v]) => v)) as AdifRecord;
}

/** An edit: the fields that differ from what was sent, null for one that was emptied here. What World Radio League filled in itself is left alone. */
export function wrlChanges(was: Partial<WrlContact>, c: WrlContact): Record<string, unknown> {
  const out: Record<string, unknown> = {}, a = was as Record<string, unknown>, b = c as unknown as Record<string, unknown>;
  for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) if (a[k] !== b[k]) out[k] = b[k] ?? null;
  return out;
}

/** "20m" and "70cm" as World Radio League lists them: 20, 0.7. */
export const metres = (band: string): number => { const m = /^([\d.]+)\s*(cm|mm|m)$/i.exec(band); return m ? Number((Number(m[1]) / ({ m: 1, cm: 100, mm: 1000 }[m[2].toLowerCase()] ?? 1)).toFixed(4)) : 0; };
