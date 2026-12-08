// Sample data for the Antenna Lab: WSPR A/B tests and NanoVNA sweeps. No backend yet.
export type AntState = 'Up' | 'Retired' | 'Planned' | 'Stored';
export interface Antenna { id: string; n: string; sub: string; st: AntState }
/** One NanoVNA sweep: [MHz, SWR] points. */
export interface Sweep { id: string; ant: string; date: string; label: string; points: [number, number][] }
export interface AbTest {
  a: string; b: string; band: string; day: number; days: number;
  spots: [number, number]; snrDelta: number; reporters: [number, number]; bestDx: number;
  /** Hourly median SNR difference A - B in dB, 00Z to 23Z, common reporters only. */
  delta: number[];
}

export const STATE_CLS: Record<AntState, string> = { Up: 'chip ok', Retired: 'chip', Planned: 'chip info', Stored: 'chip' };

/** cornerV is the station antenna: its base name ("G5RV Jr") is replaced by the live station's antenna when set. */
export const STATION_ANT = 'cornerV';
export const STATION_ANT_BASE = 'G5RV Jr';

export const ANTENNAS: Antenna[] = [
  { id: 'cornerV', n: 'G5RV Jr · corner V', sub: '40–10 m · legs to NW and NE corners', st: 'Up' },
  { id: 'ew', n: 'G5RV Jr · E–W', sub: 'Original layout, apex ~25 ft', st: 'Retired' },
  { id: 'doublet', n: 'Ladder line doublet', sub: '65 ft, open-wire fed', st: 'Planned' },
  { id: 'r8', n: 'Cushcraft R8', sub: 'Multiband vertical', st: 'Planned' },
  { id: 'v2m70', n: '2m/70 vertical', sub: 'VHF/UHF FM + sat', st: 'Up' },
  { id: 'yagi23', n: '23cm loop yagi', sub: 'Portable', st: 'Stored' },
];

export const METHODS: { key: string; note: string }[] = [
  { key: 'Sequential', note: 'One antenna up at a time. Each run is normalized against reference stations heard on both, so different days compare fairly.' },
  { key: 'Alternating', note: 'Both antennas up, switched every 10 minutes by a relay on the server. Most accurate.' },
];

export const TEST: AbTest = {
  a: 'cornerV', b: 'ew', band: '20 M', day: 3, days: 7,
  spots: [538, 412], snrDelta: 2.6, reporters: [96, 71], bestDx: 14880,
  delta: [1.5, 2.2, 3.1, 2.8, 1.9, 0.6, -0.8, -1.4, -0.5, 0.9, 2.4, 3.4, 4.1, 3.6, 2.9, 2.2, 1.1, -0.3, -1.1, 0.4, 1.8, 2.6, 2.9, 2.0],
};

export const BANDS = ['160 M', '80 M', '40 M', '30 M', '20 M', '17 M', '15 M', '12 M', '10 M', '6 M'];

export const SWEEPS: Sweep[] = [
  {
    id: 's2', ant: 'cornerV', date: 'Dec 06', label: 'Dec 06',
    points: [[14.0, 1.65], [14.035, 1.55], [14.07, 1.46], [14.105, 1.38], [14.14, 1.32], [14.17, 1.3], [14.21, 1.33], [14.245, 1.41], [14.28, 1.53], [14.315, 1.74], [14.35, 2.05]],
  },
  {
    id: 's1', ant: 'ew', date: 'Nov 20', label: 'Nov 20 (E–W)',
    points: [[14.0, 1.92], [14.025, 1.83], [14.05, 1.8], [14.075, 1.83], [14.105, 1.93], [14.14, 2.08], [14.175, 2.25], [14.21, 2.45], [14.245, 2.62], [14.28, 2.78], [14.315, 2.9], [14.35, 3.0]],
  },
  {
    id: 's3', ant: 'v2m70', date: 'Oct 02', label: 'Oct 02',
    points: [[144.0, 1.45], [144.5, 1.32], [145.0, 1.22], [145.5, 1.18], [146.0, 1.2], [146.5, 1.28], [147.0, 1.38], [147.5, 1.5], [148.0, 1.66]],
  },
];
