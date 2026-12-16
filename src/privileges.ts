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

/** The class set for this station (W1GIV_LICENSE_CLASS, set in Settings), or null. */
export const licenseClass = (env: NodeJS.ProcessEnv = process.env) => parseLicenseClass(env.W1GIV_LICENSE_CLASS);
