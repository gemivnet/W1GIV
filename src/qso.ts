// Normalising a QSO and deciding whether two records are the same contact.
//
// Two records match the way LoTW matches a QSL: same station worked, same band, same mode group, and start times
// within 30 minutes of each other.

import { adifTimestamp, type AdifRecord } from './adif.js';

export type ModeGroup = 'CW' | 'PHONE' | 'DATA' | 'IMAGE';

const PHONE = new Set(['SSB', 'USB', 'LSB', 'AM', 'FM', 'DIGITALVOICE', 'DV', 'C4FM', 'DMR', 'DSTAR', 'FREEDV', 'PHONE']);
const IMAGE = new Set(['SSTV', 'ATV', 'FAX', 'IMAGE']);

export function modeGroup(mode: string | undefined, submode?: string): ModeGroup {
  const m = (mode ?? '').trim().toUpperCase();
  const s = (submode ?? '').trim().toUpperCase();
  if (m === 'CW') return 'CW';
  if (PHONE.has(m) || PHONE.has(s)) return 'PHONE';
  if (IMAGE.has(m)) return 'IMAGE';
  return 'DATA';
}

export const MATCH_WINDOW_MS = 30 * 60 * 1000;

export interface QsoCore {
  call: string;
  band: string;
  mode: string;
  submode: string;
  modeGroup: ModeGroup;
  ts: string;
  qsoDate: string;
  timeOn: string;
}

export function core(rec: AdifRecord): QsoCore | null {
  const call = (rec.CALL ?? '').trim().toUpperCase();
  const ts = adifTimestamp(rec.QSO_DATE, rec.TIME_ON);
  const band = (rec.BAND ?? bandFromFreq(rec.FREQ) ?? '').trim().toUpperCase();
  if (!call || !ts || !band) return null;
  const mode = (rec.MODE ?? '').trim().toUpperCase();
  const submode = (rec.SUBMODE ?? '').trim().toUpperCase();
  return {
    call,
    band,
    mode,
    submode,
    modeGroup: (rec.APP_LOTW_MODEGROUP as ModeGroup | undefined) ?? modeGroup(mode, submode),
    ts,
    qsoDate: rec.QSO_DATE!.trim(),
    timeOn: (rec.TIME_ON ?? '').trim().padEnd(6, '0'),
  };
}

export function sameContact(a: QsoCore, b: QsoCore): boolean {
  return (
    a.call === b.call &&
    a.band === b.band &&
    a.modeGroup === b.modeGroup &&
    Math.abs(Date.parse(a.ts) - Date.parse(b.ts)) <= MATCH_WINDOW_MS
  );
}

/** Names people and radios use that ADIF files under another mode. */
const SUBMODES: Record<string, [string, string?]> = {
  USB: ['SSB', 'USB'], LSB: ['SSB', 'LSB'], PHONE: ['SSB'], FT4: ['MFSK', 'FT4'], JS8: ['MFSK', 'JS8'], Q65: ['MFSK', 'Q65'], FST4: ['MFSK', 'FST4'],
  PSK31: ['PSK', 'PSK31'], PSK63: ['PSK', 'PSK63'], C4FM: ['DIGITALVOICE', 'C4FM'], DMR: ['DIGITALVOICE', 'DMR'], DSTAR: ['DIGITALVOICE', 'DSTAR'],
  'D-STAR': ['DIGITALVOICE', 'DSTAR'], FREEDV: ['DIGITALVOICE', 'FREEDV'],
};
/** ADIF MODE and SUBMODE for a mode as typed or picked: FT4 is MFSK / FT4, USB is SSB / USB, FT8 stands alone. */
export function adifMode(mode: string, submode?: string): { MODE: string; SUBMODE?: string } {
  const m = mode.trim().toUpperCase(), s = (submode ?? '').trim().toUpperCase();
  if (s) return { MODE: m, SUBMODE: s };
  const hit = SUBMODES[m];
  return hit ? { MODE: hit[0], ...(hit[1] ? { SUBMODE: hit[1] } : {}) } : { MODE: m };
}

// ADIF band plan edges in MHz.
/** Band edges in MHz, e.g. bandEdges('40M') = [7.0, 7.3]. */
export function bandEdges(band: string): [number, number] | null { const b = BANDS.find(([, , l]) => l === band.toUpperCase()); return b ? [b[0], b[1]] : null; }

const BANDS: [number, number, string][] = [
  [0.1357, 0.1378, '2190M'], [0.472, 0.479, '630M'], [1.8, 2.0, '160M'], [3.5, 4.0, '80M'],
  [5.06, 5.45, '60M'], [7.0, 7.3, '40M'], [10.1, 10.15, '30M'], [14.0, 14.35, '20M'],
  [18.068, 18.168, '17M'], [21.0, 21.45, '15M'], [24.89, 24.99, '12M'], [28.0, 29.7, '10M'],
  [40, 45, '8M'], [50, 54, '6M'], [54.000001, 69.9, '5M'], [70, 71, '4M'], [144, 148, '2M'], [222, 225, '1.25M'],
  [420, 450, '70CM'], [902, 928, '33CM'], [1240, 1300, '23CM'], [2300, 2450, '13CM'], [3300, 3500, '9CM'],
  [5650, 5925, '6CM'], [10000, 10500, '3CM'], [24000, 24250, '1.25CM'], [47000, 47200, '6MM'], [75500, 81000, '4MM'],
];
// The ADIF 3.1 band table (8 m, 5 m and 4 m are not US amateur bands, but QSOs made abroad still need their band).

export function bandFromFreq(freq: string | undefined): string | undefined {
  const f = Number(freq);
  if (!freq || !Number.isFinite(f)) return undefined;
  return BANDS.find(([lo, hi]) => f >= lo && f <= hi)?.[2];
}
