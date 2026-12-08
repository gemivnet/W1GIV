// Sample data for the Memories screen: one channel library pushed to every radio. No backend yet.
export interface MemEntry { id: string; n: string; f: string; mode: string; off: string; tone: string; group: string; radios: string[] }
export type SlotState = 'Synced' | 'Changed' | 'New' | 'Local' | 'Removed';
export interface Slot { ch: number; entry?: string; n: string; f: string; st: SlotState }
export interface Radio { key: string; name: string; capacity: number; lastRead: string }

export const RADIOS: Radio[] = [
  { key: 'IC-7100', name: 'IC-7100', capacity: 495, lastRead: '5 days ago' },
  { key: 'Quansheng', name: 'Quansheng UV-K5', capacity: 128, lastRead: '2 days ago' },
  { key: 'VX-5', name: 'Yaesu VX-5', capacity: 220, lastRead: '3 weeks ago' },
  { key: 'R7100', name: 'IC-R7100', capacity: 900, lastRead: 'yesterday' },
  { key: '275H', name: 'IC-275H', capacity: 99, lastRead: '6 days ago' },
];
export const RADIO_KEYS = RADIOS.map((r) => r.key);

export const GROUPS = ['Repeaters', 'Airports', 'Nets', 'Simplex', 'Satellites', 'Weather', 'Broadcast'];
export const MODES = ['FM', 'AM', 'USB', 'LSB', 'CW', 'DV'];

export const LIBRARY: MemEntry[] = [
  { id: 'm1', n: '2 m calling', f: '146.520', mode: 'FM', off: '', tone: '', group: 'Simplex', radios: [...RADIO_KEYS] },
  { id: 'm2', n: '70 cm calling', f: '446.000', mode: 'FM', off: '', tone: '', group: 'Simplex', radios: ['IC-7100', 'Quansheng', 'VX-5'] },
  { id: 'm3', n: 'Hilltop repeater', f: '146.730', mode: 'FM', off: '−0.6', tone: '100.0', group: 'Repeaters', radios: ['IC-7100', 'Quansheng'] },
  { id: 'm4', n: 'Club repeater 2 m', f: '147.090', mode: 'FM', off: '+0.6', tone: '107.2', group: 'Repeaters', radios: ['Quansheng', 'VX-5'] },
  { id: 'm5', n: 'City Tower', f: '118.700', mode: 'AM', off: '', tone: '', group: 'Airports', radios: ['R7100', 'Quansheng'] },
  { id: 'm6', n: 'City Ground', f: '121.700', mode: 'AM', off: '', tone: '', group: 'Airports', radios: ['R7100'] },
  { id: 'm7', n: 'NOAA WX', f: '162.550', mode: 'FM', off: '', tone: '', group: 'Weather', radios: ['Quansheng', 'VX-5', 'R7100'] },
  { id: 'm8', n: 'ISS voice down', f: '145.800', mode: 'FM', off: '', tone: '', group: 'Satellites', radios: ['Quansheng', '275H'] },
  { id: 'm9', n: 'SO-50 downlink', f: '436.795', mode: 'FM', off: '', tone: '', group: 'Satellites', radios: ['IC-475H'] },
  { id: 'm10', n: '6 m calling', f: '50.125', mode: 'USB', off: '', tone: '', group: 'Simplex', radios: ['IC-7100'] },
  { id: 'm11', n: '2 m SSB calling', f: '144.200', mode: 'USB', off: '', tone: '', group: 'Simplex', radios: ['275H', 'IC-7100'] },
  { id: 'm12', n: 'Club 2 m net', f: '147.090', mode: 'FM', off: '+0.6', tone: '107.2', group: 'Nets', radios: ['Quansheng'] },
  { id: 'm13', n: 'WWV 10 MHz', f: '10.000', mode: 'AM', off: '', tone: '', group: 'Broadcast', radios: ['R7100'] },
];

export const DEFAULT_RADIO = 'Quansheng';
export const DEFAULT_SELECTED = 'm4';

/** The Quansheng slots from the canvas (three pending changes); the other radios are built from the library. */
const QUANSHENG: Slot[] = [
  { ch: 1, entry: 'm1', n: '2 m calling', f: '146.520', st: 'Synced' },
  { ch: 2, entry: 'm2', n: '70 cm calling', f: '446.000', st: 'Synced' },
  { ch: 3, entry: 'm3', n: 'Hilltop repeater', f: '146.730', st: 'Synced' },
  { ch: 4, entry: 'm4', n: 'Club repeater 2 m', f: '147.090', st: 'Changed' },
  { ch: 5, entry: 'm5', n: 'City Tower', f: '118.700', st: 'Synced' },
  { ch: 6, entry: 'm7', n: 'NOAA WX', f: '162.550', st: 'Synced' },
  { ch: 7, entry: 'm8', n: 'ISS voice down', f: '145.800', st: 'New' },
  { ch: 8, entry: 'm12', n: 'Club 2 m net', f: '147.090', st: 'New' },
  { ch: 9, n: 'Radio-only entry', f: '147.555', st: 'Local' },
];

export function initialSlots(): Record<string, Slot[]> {
  const out: Record<string, Slot[]> = {};
  for (const r of RADIOS) {
    out[r.key] = r.key === 'Quansheng' ? QUANSHENG.map((s) => ({ ...s }))
      : LIBRARY.filter((e) => e.radios.includes(r.key)).map((e, i) => ({ ch: i + 1, entry: e.id, n: e.n, f: e.f, st: 'Synced' as const }));
  }
  return out;
}
