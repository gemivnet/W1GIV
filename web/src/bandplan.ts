// Band plan for the Operate radio panel: mode buttons, and each band button's ADIF band, edges and the frequency it
// goes to for each kind of operating (MHz). A band button keeps the operator's kind of operating (CW stays CW, data
// goes to the FT8 dial, phone gets the band's usual sideband), so it never lands FM on 20 m or data in a phone segment.
export type ModeKey = 'LSB' | 'USB' | 'CW' | 'AM' | 'FM' | 'DATA';
export const MODES: ModeKey[] = ['LSB', 'USB', 'CW', 'AM', 'FM', 'DATA'];

export interface BandDef {
  label: string; adif: string; lo: number; hi: number;
  /** the frequency shown for the band when nothing else is known */
  def: number;
  /** phone (SSB); null on 30 m, where phone is not allowed */
  ssb: number | null; cw: number; data: number | null; fm?: number; am?: number;
}

/** Segment label, ADIF band, edges and frequencies (MHz) for each band button. */
export const BANDS: BandDef[] = [
  { label: '160', adif: '160M', lo: 1.8, hi: 2.0, def: 1.9, ssb: 1.9, cw: 1.81, data: 1.84, am: 1.885 },
  { label: '80', adif: '80M', lo: 3.5, hi: 4.0, def: 3.85, ssb: 3.85, cw: 3.53, data: 3.573, am: 3.885 },
  // US 60 m: the edges of the first and last channel; phone on channel 1 (USB dial 5330.5), CW on its centre, FT8 in the segment
  { label: '60', adif: '60M', lo: 5.3305, hi: 5.4064, def: 5.3305, ssb: 5.3305, cw: 5.332, data: 5.357 },
  { label: '40', adif: '40M', lo: 7.0, hi: 7.3, def: 7.2, ssb: 7.2, cw: 7.03, data: 7.074, am: 7.29 },
  { label: '30', adif: '30M', lo: 10.1, hi: 10.15, def: 10.136, ssb: null, cw: 10.11, data: 10.136 },
  { label: '20 m', adif: '20M', lo: 14.0, hi: 14.35, def: 14.205, ssb: 14.205, cw: 14.03, data: 14.074 },
  { label: '17', adif: '17M', lo: 18.068, hi: 18.168, def: 18.13, ssb: 18.13, cw: 18.08, data: 18.1 },
  { label: '15', adif: '15M', lo: 21.0, hi: 21.45, def: 21.3, ssb: 21.3, cw: 21.03, data: 21.074 },
  { label: '12', adif: '12M', lo: 24.89, hi: 24.99, def: 24.95, ssb: 24.95, cw: 24.9, data: 24.915 },
  { label: '10', adif: '10M', lo: 28.0, hi: 29.7, def: 28.4, ssb: 28.4, cw: 28.03, data: 28.074, fm: 29.6, am: 29.0 },
  { label: '6', adif: '6M', lo: 50, hi: 54, def: 50.125, ssb: 50.125, cw: 50.09, data: 50.313, fm: 52.525, am: 50.4 },
  { label: '2', adif: '2M', lo: 144, hi: 148, def: 146.52, ssb: 144.2, cw: 144.05, data: 144.174, fm: 146.52 },
  { label: '70 cm', adif: '70CM', lo: 420, hi: 450, def: 446, ssb: 432.1, cw: 432.05, data: null, fm: 446 },
];

/** US 60 m: the four channels (USB dial 1.5 kHz below each centre) and FT8, as Operate's 60 m buttons. */
export const CHANNELS_60: { label: string; mhz: number; mode: ModeKey }[] = [
  { label: '5332', mhz: 5.3305, mode: 'USB' }, { label: '5348', mhz: 5.3465, mode: 'USB' },
  { label: '5373', mhz: 5.3715, mode: 'USB' }, { label: '5405', mhz: 5.4035, mode: 'USB' },
  { label: 'FT8 5357', mhz: 5.357, mode: 'DATA' },
];

/** The usual sideband for phone at a frequency (MHz): LSB below 10 MHz, except on 60 m (USB by rule). */
export const sideband = (mhz: number): 'USB' | 'LSB' => (mhz >= 10 || (mhz >= 5.25 && mhz <= 5.45) ? 'USB' : 'LSB');

/** Where a band button goes for the current kind of operating: the frequency (MHz) and the panel mode. */
export function bandTarget(b: BandDef, md: ModeKey): { mhz: number; mode: ModeKey } {
  const phone = (f: number | null | undefined) => (f ? { mhz: f, mode: sideband(f) as ModeKey } : null);
  const data = b.data ? { mhz: b.data, mode: 'DATA' as ModeKey } : null;
  const cw = { mhz: b.cw, mode: 'CW' as ModeKey };
  if (md === 'CW') return cw;
  if (md === 'DATA') return data ?? phone(b.ssb) ?? cw;
  if (md === 'FM') return b.fm ? { mhz: b.fm, mode: 'FM' } : phone(b.ssb) ?? data ?? cw;
  if (md === 'AM') return b.am ? { mhz: b.am, mode: 'AM' } : phone(b.ssb) ?? data ?? cw;
  // LSB / USB: the band's own sideband; on 2 m and 70 cm voice is usually FM simplex
  return b.fm && b.lo >= 144 ? { mhz: b.fm, mode: 'FM' } : phone(b.ssb) ?? data ?? cw;
}
