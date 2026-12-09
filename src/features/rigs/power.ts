// A radio's maximum power on each band. Hamlib's power setting (RFPOWER, 0..1) and the IC-7100's power meter
// (RFPOWER_METER_WATTS) are both scaled to the HF maximum, but the radio's own maximum is lower on VHF/UHF: on the
// IC-7100, 50 W on 2 m and 35 W on 70 cm. Seen 2026-12-09: 70 cm logged as 50 W set, 43.7 W measured, over the
// 35 W the radio can make. Figures are the makers' specifications.
import { bandFromFreq } from '../../qso.js';

const MAX: Record<string, Record<string, number>> = {
  'IC-7100': { '2M': 50, '70CM': 35 }, // HF and 6 m: 100 W (the rig's max power)
  'IC-275H': { '2M': 100 },
  'IC-275A': { '2M': 25 },
  'IC-475H': { '70CM': 75 },
  'IC-475A': { '70CM': 25 },
  'IC-375A': { '1.25M': 25 },
  'IC-1275A': { '23CM': 10 },
  'IC-575H': { '10M': 100, '6M': 100 },
  'IC-575A': { '10M': 10, '6M': 10 },
};

const norm = (m: string) => m.toUpperCase().replace(/\s+/g, '').replace(/^ICOM/, '');

/** The rig's maximum on the band of `freqHz`: its own max power unless its model lowers it there. */
export function bandMaxPower(model: string, maxPower: number | null, freqHz: number | undefined): number | null {
  if (!maxPower) return null;
  const band = freqHz ? bandFromFreq(String(freqHz / 1e6)) : undefined;
  const table = MAX[norm(model)];
  return band && table?.[band] !== undefined ? Math.min(table[band]!, maxPower) : maxPower;
}

/** The middle of a list of readings, or null. */
export function median(xs: number[]): number | null {
  const v = xs.filter((x) => Number.isFinite(x)).sort((a, b) => a - b);
  if (!v.length) return null;
  const m = Math.floor(v.length / 2);
  return v.length % 2 ? v[m]! : (v[m - 1]! + v[m]!) / 2;
}

/** Watts for TX_PWR: whole watts from 10 W up, one decimal below. */
export const wattsText = (w: number) => (w >= 10 ? String(Math.round(w)) : String(Math.round(w * 10) / 10));
