// Sample data for the Operate screen: panels whose backend (rig control, DX cluster, propagation, satellites, nets)
// does not exist yet. The screen marks each of these with <Sample />.

export const SPOTS = [
  { f: '14.025.0', call: '3B8FA', mode: 'CW', tag: 'New one', cls: 'chip info' },
  { f: '21.074.0', call: 'VK6DW', mode: 'FT8', tag: 'Band', cls: 'chip' },
  { f: '7.165.0', call: 'TI2CC', mode: 'SSB', tag: 'Mode', cls: 'chip' },
  { f: '28.480.0', call: 'ZS6CCY', mode: 'SSB', tag: 'New one', cls: 'chip info' },
  { f: '10.136.0', call: 'JA7QVI', mode: 'FT8', tag: 'Band', cls: 'chip' },
];

export const CONDITIONS = {
  sfi: 148, a: 6, k: 2,
  bands: [
    { b: '80–40 m', day: ['Fair', 'chip warn'], night: ['Good', 'chip ok'] },
    { b: '30–20 m', day: ['Good', 'chip ok'], night: ['Good', 'chip ok'] },
    { b: '17–15 m', day: ['Good', 'chip ok'], night: ['Fair', 'chip warn'] },
    { b: '12–10 m', day: ['Good', 'chip ok'], night: ['Poor', 'chip'] },
  ],
};

export const RADIO = { power: '100 W', swr: '1.3', filter: '2.4 kHz', agc: 'Mid', s: 'S7', meter: 9 };

export const UP_NEXT = [
  { t: '05:36', title: 'SO-50 pass', sub: 'Max 62° · IC-275H up / IC-475H down', to: '/satellites' },
  { t: 'Tue', title: 'Club 2 m net', sub: '20:00 local · check-in reminder on', to: '/nets' },
];

export type ModeKey = 'LSB' | 'USB' | 'CW' | 'AM' | 'FM' | 'DATA';
export const MODES: ModeKey[] = ['LSB', 'USB', 'CW', 'AM', 'FM', 'DATA'];

/** Segment label, ADIF band, edges and a default frequency (MHz) for each band button. */
export const BANDS = [
  { label: '160', adif: '160M', lo: 1.8, hi: 2.0, def: 1.9 },
  { label: '80', adif: '80M', lo: 3.5, hi: 4.0, def: 3.85 },
  { label: '40', adif: '40M', lo: 7.0, hi: 7.3, def: 7.2 },
  { label: '30', adif: '30M', lo: 10.1, hi: 10.15, def: 10.136 },
  { label: '20 m', adif: '20M', lo: 14.0, hi: 14.35, def: 14.205 },
  { label: '17', adif: '17M', lo: 18.068, hi: 18.168, def: 18.13 },
  { label: '15', adif: '15M', lo: 21.0, hi: 21.45, def: 21.3 },
  { label: '12', adif: '12M', lo: 24.89, hi: 24.99, def: 24.95 },
  { label: '10', adif: '10M', lo: 28.0, hi: 29.7, def: 28.4 },
  { label: '6', adif: '6M', lo: 50, hi: 54, def: 50.125 },
  { label: '2', adif: '2M', lo: 144, hi: 148, def: 146.52 },
  { label: '70 cm', adif: '70CM', lo: 420, hi: 450, def: 446 },
];
