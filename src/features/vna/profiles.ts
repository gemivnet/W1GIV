// How each antenna is measured with the NanoVNA: its sweeps, the bands judged, the coax, the reference impedance.
// One profile per antenna, stored in vna_profiles as JSON (the owner's antennas live in the database, never here);
// the templates below are generic starting points.

export const MHZ = 1e6;
export const F_MIN = 10e3, F_MAX = 1500e6; // NanoVNA-H4 range (DiSlord firmware)
export type Kind = 'resonant' | 'multiband' | 'broadband';
export interface Band { name: string; lo: number; hi: number } // Hz

/** US (FCC) amateur band edges, plus broadcast TV and ADS-B for receive antennas. MHz. */
export const BANDS: Record<string, [number, number]> = {
  '160m': [1.8, 2.0], '80m': [3.5, 4.0], '60m': [5.3305, 5.4065], '40m': [7.0, 7.3], '30m': [10.1, 10.15], '20m': [14.0, 14.35],
  '17m': [18.068, 18.168], '15m': [21.0, 21.45], '12m': [24.89, 24.99], '10m': [28.0, 29.7], '6m': [50.0, 54.0],
  '2m': [144.0, 148.0], '1.25m': [222.0, 225.0], '70cm': [420.0, 450.0], '33cm': [902.0, 928.0], '23cm': [1240.0, 1300.0],
  'ADS-B': [1087.0, 1093.0], 'TV VHF-lo': [54.0, 88.0], 'TV VHF-hi': [174.0, 216.0], 'TV UHF': [470.0, 608.0],
};
export const band = (name: string): Band | null => { const b = BANDS[name]; return b ? { name, lo: b[0] * MHZ, hi: b[1] * MHZ } : null; };

export interface SweepSpec { name: string; start: number; stop: number; points: number; analyze?: string[] } // MHz
export interface Profile {
  kind: Kind;
  /** Bands judged, each with its own zoomed sweep. */
  bands: string[];
  /** Extra sweeps: the wide overview, a VHF/UHF look along the coax for distance to fault, named zooms. */
  sweeps: SweepSpec[];
  bandPoints: number;
  /** Each band zoom reaches this share of the band's width past both edges. */
  bandMargin: number;
  /** Reads per sweep: 2 are averaged, 3 or more give the median (throws out broadcast spikes on HF wires). */
  average: number;
  /** Which sweep the distance-to-fault chart uses, or none. */
  dtfSweep: string | null;
  markers: number[]; // MHz
  z0: number;
  /** The coax from the shack to the antenna: its loss turns the SWR seen in the shack into what reaches the antenna. */
  coax: { type: string; lengthFt: number | null; vf: number };
  /** Where it is normally measured from; scans compare only with scans from the same place. */
  location: string;
  connect: string;
  thresholds: { gammaWatch: number; gammaChange: number; dipShiftPct: number; dtfNewDb: number };
}
export interface Sweep { name: string; start: number; stop: number; points: number; bands: Band[] } // Hz

export const DEFAULT_THRESHOLDS = { gammaWatch: 0.05, gammaChange: 0.1, dipShiftPct: 2, dtfNewDb: 6 };
const base = { bandPoints: 101, bandMargin: 0.5, average: 1, markers: [], z0: 50, location: 'shack', thresholds: DEFAULT_THRESHOLDS };

export const TEMPLATES: Record<string, { label: string; profile: Profile }> = {
  hfWire: {
    label: 'HF wire, tuner-fed (G5RV, doublet, random wire)',
    profile: {
      ...base, kind: 'multiband', bands: ['80m', '40m', '30m', '20m', '17m', '15m', '12m', '10m', '6m'], average: 3,
      sweeps: [{ name: 'wide', start: 1.8, stop: 55, points: 801 }, { name: 'coax', start: 50, stop: 900, points: 851 }],
      dtfSweep: 'coax', coax: { type: 'RG-8X', lengthFt: null, vf: 0.8 },
      connect: 'Disconnect the coax from the radio or tuner, touch its centre pin to the shield to bleed off static, then connect it to PORT 1 (S11).',
    },
  },
  hfResonant: {
    label: 'HF resonant (dipole, vertical, trap or parallel dipole)',
    profile: {
      ...base, kind: 'resonant', bands: ['80m', '40m', '20m', '10m'], average: 3,
      sweeps: [{ name: 'wide', start: 1.8, stop: 55, points: 801 }, { name: 'coax', start: 50, stop: 900, points: 851 }],
      dtfSweep: 'coax', coax: { type: 'RG-8X', lengthFt: null, vf: 0.8 },
      connect: 'Disconnect the coax from the radio, touch its centre pin to the shield to bleed off static, then connect it to PORT 1 (S11).',
    },
  },
  vhfUhf: {
    label: 'VHF/UHF resonant (2 m / 70 cm)',
    profile: {
      ...base, kind: 'resonant', bands: ['2m', '70cm'], bandMargin: 1, markers: [146.52, 446.0],
      sweeps: [{ name: 'wide', start: 50, stop: 900, points: 851 }], dtfSweep: 'wide', coax: { type: 'RG-8X', lengthFt: null, vf: 0.8 },
      connect: 'Disconnect the coax from the radio and connect it to PORT 1 (S11).',
    },
  },
  receive: {
    label: 'Receive antenna (ADS-B, scanner)',
    profile: {
      ...base, kind: 'resonant', bands: [], average: 2, markers: [1090],
      sweeps: [{ name: 'wide', start: 50, stop: 1500, points: 1451 }, { name: 'ADS-B zoom', start: 900, stop: 1200, points: 401, analyze: ['ADS-B'] }],
      dtfSweep: 'wide', coax: { type: 'LMR-240', lengthFt: null, vf: 0.84 },
      connect: 'Unplug the coax from the receiver and connect it to PORT 1 (S11). Never connect the NanoVNA to a line carrying bias-tee DC.',
    },
  },
  tv: {
    label: 'TV antenna (75 ohm)',
    profile: {
      ...base, kind: 'broadband', bands: [], average: 2, z0: 75, location: 'ground block',
      sweeps: [
        { name: 'wide', start: 50, stop: 900, points: 851 },
        { name: 'VHF-lo ch2-6', start: 54, stop: 88, points: 137, analyze: ['TV VHF-lo'] },
        { name: 'VHF-hi ch7-13', start: 174, stop: 216, points: 169, analyze: ['TV VHF-hi'] },
        { name: 'UHF ch14-36', start: 470, stop: 700, points: 461, analyze: ['TV UHF'] },
      ],
      dtfSweep: 'wide', coax: { type: 'RG-6', lengthFt: null, vf: 0.85 },
      connect: 'Connect the RG6 from the antenna side of the ground block to PORT 1 (S11) with an F-to-SMA adapter.',
    },
  },
};

export class ProfileError extends Error {}

/** A profile from untrusted JSON, filled from the template for anything missing, and checked. */
export function normalize(raw: unknown, fallback: Profile = TEMPLATES.hfWire!.profile): Profile {
  const o = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const num = (v: unknown, d: number, lo: number, hi: number) => { const n = Number(v); return Number.isFinite(n) && v !== null && v !== '' ? Math.min(hi, Math.max(lo, n)) : d; };
  const kind = (['resonant', 'multiband', 'broadband'] as const).find((k) => k === o.kind) ?? fallback.kind;
  const bands = Array.isArray(o.bands) ? o.bands.map(String) : fallback.bands;
  for (const b of bands) if (!BANDS[b]) throw new ProfileError(`unknown band ${b}`);
  const sweeps = (Array.isArray(o.sweeps) ? o.sweeps : fallback.sweeps).map((s: unknown) => {
    const x = (s ?? {}) as Record<string, unknown>;
    const sw: SweepSpec = { name: String(x.name ?? '').trim().slice(0, 40), start: Number(x.start), stop: Number(x.stop), points: Math.round(Number(x.points)) };
    if (Array.isArray(x.analyze) && x.analyze.length) sw.analyze = x.analyze.map(String);
    if (!sw.name) throw new ProfileError('every sweep needs a name');
    if (!(sw.start * MHZ >= F_MIN && sw.start < sw.stop && sw.stop * MHZ <= F_MAX)) throw new ProfileError(`sweep ${sw.name}: need 0.01 <= start < stop <= 1500 MHz`);
    if (!(sw.points >= 11 && sw.points <= 3201)) throw new ProfileError(`sweep ${sw.name}: 11 to 3201 points`);
    for (const b of sw.analyze ?? []) if (!BANDS[b]) throw new ProfileError(`sweep ${sw.name}: unknown band ${b}`);
    return sw;
  });
  const names = [...sweeps.map((s) => s.name), ...bands];
  if (new Set(names).size !== names.length) throw new ProfileError('two sweeps have the same name');
  const dtf = o.dtfSweep === null ? null : typeof o.dtfSweep === 'string' ? o.dtfSweep : fallback.dtfSweep;
  if (dtf && !sweeps.some((s) => s.name === dtf)) throw new ProfileError(`distance-to-fault sweep ${dtf} is not one of the sweeps`);
  const cx = (o.coax && typeof o.coax === 'object' ? o.coax : {}) as Record<string, unknown>;
  const th = (o.thresholds && typeof o.thresholds === 'object' ? o.thresholds : {}) as Record<string, unknown>;
  const markers = (Array.isArray(o.markers) ? o.markers : fallback.markers).map(Number).filter((m) => m * MHZ >= F_MIN && m * MHZ <= F_MAX);
  return {
    kind, bands, sweeps, markers,
    bandPoints: Math.round(num(o.bandPoints, fallback.bandPoints, 11, 401)),
    bandMargin: num(o.bandMargin, fallback.bandMargin, 0, 5),
    average: Math.round(num(o.average, fallback.average, 1, 7)),
    dtfSweep: dtf,
    z0: num(o.z0, fallback.z0, 1, 600),
    coax: {
      type: typeof cx.type === 'string' ? cx.type.slice(0, 20) : fallback.coax.type,
      lengthFt: cx.lengthFt === null || cx.lengthFt === '' ? null : cx.lengthFt === undefined ? fallback.coax.lengthFt : num(cx.lengthFt, 0, 0, 2000),
      vf: num(cx.vf, fallback.coax.vf, 0.3, 1),
    },
    location: typeof o.location === 'string' && o.location.trim() ? o.location.trim().toLowerCase().slice(0, 30) : fallback.location,
    connect: typeof o.connect === 'string' ? o.connect.slice(0, 400) : fallback.connect,
    thresholds: {
      gammaWatch: num(th.gammaWatch, fallback.thresholds.gammaWatch, 0.001, 1),
      gammaChange: num(th.gammaChange, fallback.thresholds.gammaChange, 0.001, 1),
      dipShiftPct: num(th.dipShiftPct, fallback.thresholds.dipShiftPct, 0.1, 50),
      dtfNewDb: num(th.dtfNewDb, fallback.thresholds.dtfNewDb, 0.5, 40),
    },
  };
}

/** Every sweep a measurement runs, in Hz: the profile's own sweeps, then one zoom per band. */
export function sweepsOf(p: Profile): Sweep[] {
  const out: Sweep[] = p.sweeps.map((s) => ({ name: s.name, start: s.start * MHZ, stop: s.stop * MHZ, points: s.points, bands: (s.analyze ?? []).map((n) => band(n)!) }));
  for (const name of p.bands) {
    const b = band(name)!;
    const m = Math.max((b.hi - b.lo) * p.bandMargin, 50e3);
    out.push({ name, start: Math.max(F_MIN, Math.round((b.lo - m) / 1e3) * 1e3), stop: Math.min(F_MAX, Math.round((b.hi + m) / 1e3) * 1e3), points: p.bandPoints, bands: [b] });
  }
  return out;
}
/** Calibration is stored per frequency grid. */
export const gridKey = (s: { start: number; stop: number; points: number }): string => `${Math.round(s.start)}-${Math.round(s.stop)}-${s.points}`;
/** Bands a profile judges, wherever they come from. */
export const bandsOf = (p: Profile): Band[] => sweepsOf(p).flatMap((s) => s.bands);
