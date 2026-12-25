// Which part of a band the operator's license class may transmit a carrier or CW in (47 CFR 97.301). CW is allowed on
// every frequency a class may use (97.305(a)) but 60 m, which rules60.ts judges.
import { statSync } from 'node:fs';
import { join } from 'node:path';
import { bandFromFreq } from '../../qso.js';
import { licenseClass } from '../../privileges.js';
import { LicenseStore } from '../lookup.js';
import type { Config } from '../../config.js';

/** What each license class may use of the HF bands it has only part of, in kHz. */
const CLASS_KHZ: Record<string, Record<string, [number, number][]>> = {
  General: { '80M': [[3525, 3600], [3800, 4000]], '40M': [[7025, 7125], [7175, 7300]], '20M': [[14025, 14150], [14225, 14350]], '15M': [[21025, 21200], [21275, 21450]] },
  Advanced: { '80M': [[3525, 3600], [3700, 4000]], '40M': [[7025, 7300]], '20M': [[14025, 14150], [14175, 14350]], '15M': [[21025, 21200], [21225, 21450]] },
  Technician: { '2190M': [], '630M': [], '160M': [], '80M': [[3525, 3600]], '60M': [], '40M': [[7025, 7125]], '30M': [], '20M': [], '17M': [], '15M': [[21025, 21200]], '12M': [], '10M': [[28000, 28500]] },
};
CLASS_KHZ['Technician Plus'] = CLASS_KHZ.Technician!;
// a Novice has the Technician's part of HF, 222 to 225 MHz and 1270 to 1295 MHz, and nothing else (97.301(e), (f))
CLASS_KHZ.Novice = { ...CLASS_KHZ.Technician!, ...Object.fromEntries(['6M', '4M', '2M', '70CM', '33CM', '13CM', '9CM', '6CM', '3CM', '1.25CM', '6MM', '4MM', '2.5MM', '2MM', '1MM'].map((b) => [b, []])), '23CM': [[1270000, 1295000]] };
/** May a license class transmit here, `half` Hz each side? An unknown class is not judged. */
export function classAllows(cls: string | undefined, hz: number, half = 500): boolean {
  const r = CLASS_KHZ[cls ?? '']?.[bandFromFreq(String(hz / 1e6)) ?? ''];
  return !r || r.some(([lo, hi]) => hz - half >= lo * 1000 && hz + half <= hi * 1000);
}
export const outsideClass = (cls: string | undefined, hz: number): string => `${(hz / 1e6).toFixed(4)} MHz is outside a ${cls} license's part of the band (47 CFR 97.301)`;

/** Why nothing may be keyed: the FCC license data is there and cannot be read (the same words as the Rust server's). */
export const UNREADABLE_FCC = 'the license class cannot be read from the FCC license data or stations.yaml, so the server cannot check where you may transmit. Choose your class in Settings.';
export class ClassError extends Error {}

let fccStore: LicenseStore | null = null;
/**
 * The class set in Settings; without one, what the FCC license data on disk says. Ask `unreadableClass` first.
 * Undefined: no data installed, or the callsign is not in it. Throws ClassError when the data is there and cannot be
 * read: that is not the same as not having it, and whoever is about to key must refuse.
 */
export function operatorClass(cfg?: Config): string | undefined {
  const set = licenseClass();
  if (set) return ({ technician: 'Technician', general: 'General', advanced: 'Advanced', extra: 'Amateur Extra', other: undefined } as const)[set];
  const dir = process.env.W1GIV_LICENSES_DIR?.trim(), call = cfg?.stations[0]?.callsign.split('/')[0];
  if (!dir || !call) return undefined;
  try {
    statSync(join(dir, 'manifest.json'));
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return undefined; // no license data installed
    throw new ClassError(UNREADABLE_FCC);
  }
  try {
    if (fccStore?.dir !== dir) fccStore = new LicenseStore(dir);
    return fccStore.lookup(call)?.fields.licenseClass;
  } catch {
    throw new ClassError(UNREADABLE_FCC);
  }
}
