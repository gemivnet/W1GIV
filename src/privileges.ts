// US amateur privileges for a data emission (FT8, FT4, WSPR...) by the control operator's license class, from
// 47 CFR 97.301 (the bands of each class, ITU Region 2) and 97.305(c) (where RTTY and data may go out). Checked
// against the eCFR text on 2026-12-16. 97.305(f)(9) keeps Novice and Technician to CW on 80, 40 and 15 m, so their
// only HF data privileges are 28.0 to 28.3 MHz. 60 m is General and up (91 FR 1405); its channels, segment and power
// are src/rules60.ts. Above 50 MHz every class from Technician up has the bands of 97.301(a), 23 cm included (the
// 1270 to 1295 MHz of (e) is the Novice limit; (a) gives Technicians 1240 to 1300).
//
// The class is a setting (W1GIV_LICENSE_CLASS). Unset, or 'other' (not a US license), nothing here is checked: the
// operator's own license and country's rules apply (the setup wizard says so).

export type LicenseClass = 'technician' | 'general' | 'advanced' | 'extra' | 'other';
export const LICENSE_CLASSES: { value: LicenseClass; label: string }[] = [
  { value: 'technician', label: 'US Technician' },
  { value: 'general', label: 'US General' },
  { value: 'advanced', label: 'US Advanced' },
  { value: 'extra', label: 'US Amateur Extra' },
  { value: 'other', label: 'Not a US license' },
];

type Seg = [number, number]; // Hz, inclusive
const M = 1e6;
const seg = (lo: number, hi: number): Seg => [Math.round(lo * M), Math.round(hi * M)];

/** Data segments above 50 MHz (97.305(c)(4)-(7), Region 2 bands of 97.301(a)) up to 13 cm. Above that: not checked. */
const VHF: Seg[] = [seg(50.1, 54), seg(144.1, 148), seg(219, 220), seg(222, 225), seg(420, 450), seg(902, 928), seg(1240, 1300), seg(2300, 2310), seg(2390, 2450)];
const UNCHECKED_ABOVE = 2450 * M;

/** HF and MF data segments, and the lower edges that differ by class. */
const HF_EXTRA: Seg[] = [seg(1.8, 2.0), seg(3.5, 3.6), seg(7.0, 7.125), seg(10.1, 10.15), seg(14.0, 14.15), seg(18.068, 18.11), seg(21.0, 21.2), seg(24.89, 24.93), seg(28.0, 28.3)];
const HF_GENERAL: Seg[] = [seg(1.8, 2.0), seg(3.525, 3.6), seg(7.025, 7.125), seg(10.1, 10.15), seg(14.025, 14.15), seg(18.068, 18.11), seg(21.025, 21.2), seg(24.89, 24.93), seg(28.0, 28.3)];
const HF_TECH: Seg[] = [seg(28.0, 28.3)];
const SIXTY: Seg = seg(5.3305, 5.4065); // the 60 m channels and segment, checked in detail by rules60.ts

const LABEL: Record<LicenseClass, string> = Object.fromEntries(LICENSE_CLASSES.map((c) => [c.value, c.label])) as Record<LicenseClass, string>;

export function parseLicenseClass(v: string | undefined): LicenseClass | null {
  const s = (v ?? '').trim().toLowerCase();
  return (LICENSE_CLASSES.map((c) => c.value) as string[]).includes(s) ? (s as LicenseClass) : null;
}

function segmentsFor(c: LicenseClass): Seg[] {
  if (c === 'technician') return [...HF_TECH, ...VHF];
  const hf = c === 'extra' ? HF_EXTRA : HF_GENERAL;
  return [...hf, SIXTY, ...VHF];
}

const mhz = (hz: number) => (hz / M).toFixed(4).replace(/0+$/, '').replace(/\.$/, '');

/**
 * Why a data signal from `lo` to `hi` Hz would be outside the class's privileges, or null when it is inside (or the
 * class is not set, not US, or the frequency is above what is checked).
 */
export function checkPrivileges(cls: LicenseClass | null, lo: number, hi: number): string | null {
  if (!cls || cls === 'other' || lo >= UNCHECKED_ABOVE) return null;
  const ok = segmentsFor(cls).some(([a, b]) => lo >= a && hi <= b);
  if (ok) return null;
  const extraOnly = cls !== 'extra' && HF_EXTRA.some(([a, b]) => lo >= a && hi <= b);
  const why = extraOnly && cls !== 'technician'
    ? 'that part of the band is Amateur Extra only'
    : cls === 'technician' && lo < 50 * M
      ? 'on HF a Technician may send data only on 28.0 to 28.3 MHz (97.305(f)(9))'
      : 'it is outside the data segments of 97.305(c) for this class';
  return `${mhz(lo)} to ${mhz(hi)} MHz is not a ${LABEL[cls]} data frequency: ${why} (47 CFR 97.301, 97.305).`;
}

/**
 * Image segments (SSTV, fax) above 50 MHz, the same for every class from Technician up: 97.305(c)(4)-(5) allow image
 * on 6 m from 50.1 MHz, 2 m from 144.1 MHz, 1.25 m 222 to 225, and all of 70, 33, 23 and 13 cm (Region 2 bands of
 * 97.301(a)).
 */
const IMAGE_VHF: Seg[] = [seg(50.1, 54), seg(144.1, 148), seg(222, 225), seg(420, 450), seg(902, 928), seg(1240, 1300), seg(2300, 2310), seg(2390, 2450)];
/**
 * HF image segments by class: 97.305(c)(2)-(3) "Phone, image", cut to the class's bands in 97.301(b)-(d). 40 m image
 * starts at 7.125 MHz here: 7.075 to 7.100 is phone and image only west of 130 W or south of 20 N (97.307(f)(11)).
 * 60 m and 30 m have no image at all.
 */
const IMAGE_HF: Record<'extra' | 'advanced' | 'general', Seg[]> = {
  extra: [seg(1.8, 2.0), seg(3.6, 4.0), seg(7.125, 7.3), seg(14.15, 14.35), seg(18.11, 18.168), seg(21.2, 21.45), seg(24.93, 24.99), seg(28.3, 29.7)],
  advanced: [seg(1.8, 2.0), seg(3.7, 4.0), seg(7.125, 7.3), seg(14.175, 14.35), seg(18.11, 18.168), seg(21.225, 21.45), seg(24.93, 24.99), seg(28.3, 29.7)],
  general: [seg(1.8, 2.0), seg(3.8, 4.0), seg(7.175, 7.3), seg(14.225, 14.35), seg(18.11, 18.168), seg(21.275, 21.45), seg(24.93, 24.99), seg(28.3, 29.7)],
};

/**
 * Why an image signal (SSTV) from `lo` to `hi` Hz would be outside the class's privileges, or null when it is inside
 * (or the class is not set, not US, or the frequency is above what is checked). A Technician has no HF image at all:
 * 97.307(f)(10) keeps Novice and Technician on 28.3 to 28.5 MHz to CW and SSB voice (J3E, R3E).
 */
export function checkImagePrivileges(cls: LicenseClass | null, lo: number, hi: number): string | null {
  if (!cls || cls === 'other' || lo >= UNCHECKED_ABOVE) return null;
  const segs = cls === 'technician' ? IMAGE_VHF : [...IMAGE_HF[cls], ...IMAGE_VHF];
  if (segs.some(([a, b]) => lo >= a && hi <= b)) return null;
  const why = cls === 'technician' && lo < 50 * M
    ? 'a Technician may send image (SSTV) only from 50.1 MHz up (97.307(f)(10))'
    : cls !== 'extra' && IMAGE_HF.extra.some(([a, b]) => lo >= a && hi <= b)
      ? `that part of the phone and image segment is not open to ${LABEL[cls]}`
      : 'it is outside the phone and image segments of 97.305(c)';
  return `${mhz(lo)} to ${mhz(hi)} MHz is not a ${LABEL[cls]} image frequency: ${why} (47 CFR 97.301, 97.305).`;
}

/** The class set for this station (W1GIV_LICENSE_CLASS, set in Settings), or null. */
export const licenseClass = (env: NodeJS.ProcessEnv = process.env) => parseLicenseClass(env.W1GIV_LICENSE_CLASS);
/** Why nothing may go out when a class is set that is none of the list (a typing error in the environment); null otherwise. */
export const unreadableClass = (env: NodeJS.ProcessEnv = process.env): string | null => (env.W1GIV_LICENSE_CLASS?.trim() && !licenseClass(env)
  ? 'the license class that is set cannot be read, so the server cannot check where you may transmit. Choose it again in Settings, or where W1GIV_LICENSE_CLASS is set: technician, general, advanced, extra or other.' : null);
