// Band plan for the Operate radio panel: mode buttons, and each band button's ADIF band, edges and default (MHz).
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
