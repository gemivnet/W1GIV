// Example spots, "who hears me" and propagation from the design canvas. No live cluster feed yet.
export type SpotSource = 'cluster' | 'rbn' | 'pota';
export type Why = 'New one' | 'New band' | 'New mode' | 'POTA' | 'Grid';
export interface Spot { t: string; f: string; call: string; ent: string; mode: string; by: string; why: string; kind: Why; src: SpotSource; rig: boolean }

const s = (t: string, f: string, call: string, ent: string, mode: string, by: string, why: string, kind: Why, src: SpotSource, rig = true): Spot => ({ t, f, call, ent, mode, by, why, kind, src, rig });

export const SPOTS: Spot[] = [
  s('0503', '14.025.0', '3B8FA', 'Mauritius', 'CW', 'K1TTT', 'New one', 'New one', 'cluster'),
  s('0502', '28.480.0', 'ZS6CCY', 'South Africa', 'SSB', 'W3LPL', 'New one', 'New one', 'cluster'),
  s('0502', '21.074.0', 'VK6DW', 'Australia', 'FT8', 'PSKR', 'New band', 'New band', 'cluster'),
  s('0501', '7.165.0', 'TI2CC', 'Costa Rica', 'SSB', 'N4ZR', 'New mode', 'New mode', 'cluster'),
  s('0501', '14.243.0', 'KI5ZZQ', 'United States', 'SSB', 'POTA', 'POTA', 'POTA', 'pota'),
  s('0500', '10.136.0', 'JA7QVI', 'Japan', 'FT8', 'PSKR', 'New band', 'New band', 'cluster'),
  s('0459', '18.080.0', 'OH8X', 'Finland', 'CW', 'RBN', 'New band', 'New band', 'rbn'),
  s('0458', '24.950.0', 'PJ4MM', 'Bonaire', 'SSB', 'KM3T', 'New one', 'New one', 'cluster'),
  s('0457', '3.795.0', 'VE1RGB', 'Canada', 'SSB', 'VE3EJ', 'New band', 'New band', 'cluster', false),
  s('0456', '50.313.0', 'CO8LY', 'Cuba', 'FT8', 'PSKR', 'New band', 'New band', 'cluster'),
  s('0455', '144.174', 'K9JM', 'United States', 'FT8', 'PSKR', 'Grid EN52', 'Grid', 'cluster'),
  s('0454', '7.023.0', 'ZL1BYZ', 'New Zealand', 'CW', 'RBN', 'New one', 'New one', 'rbn'),
  s('0452', '14.074.0', 'CT1EHX', 'Portugal', 'FT8', 'PSKR', 'New mode', 'New mode', 'cluster'),
];

export const HEARD = [
  { b: '40 m', n: 22, far: '7,410 km', snr: '+4' },
  { b: '30 m', n: 14, far: '6,120 km', snr: '-2' },
  { b: '20 m', n: 61, far: '14,880 km', snr: '+11' },
  { b: '17 m', n: 9, far: '9,230 km', snr: '-6' },
];

export const SOLAR = [
  { k: 'SFI', v: '148' }, { k: 'SSN', v: '112' }, { k: 'A / K', v: '6 / 2' }, { k: 'X-RAY', v: 'B7.1' },
];

export const PATHS = [
  { to: 'Western Europe', muf: '17.2', best: '20 m', good: true },
  { to: 'Japan', muf: '22.8', best: '15 m', good: true },
  { to: 'South America', muf: '29.1', best: '10 m', good: true },
  { to: 'Southern Africa', muf: '15.4', best: '20 m', good: false },
  { to: 'Oceania', muf: '19.6', best: '17 m', good: true },
];
