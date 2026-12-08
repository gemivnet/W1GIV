// ═══ MOCK DATA ═══ Invented: not from the log, a feed or a radio. Every screen that renders it shows <Mock />.
// Delete what a real API replaces; web/src/sources.ts lists what is real and what is mock, panel by panel.
// Sample data for the Scanner screen. No SDR or rig control backend yet.
export const SOURCES: { key: string; note: string }[] = [
  { key: 'RTL-SDR', note: 'Wideband, 2.4 MHz window, rigs stay free' },
  { key: 'IC-R7100', note: 'Rig-driven: list written to scan bank' },
  { key: 'Quansheng', note: 'Rig-driven: pushes channels to the HT' },
];

/** Spectrum window shown under "Now hearing": 90 bars of 0.2 MHz from 118.0 MHz. */
export const SPEC_START = 118.0, SPEC_STEP = 0.2, SPEC_BARS = 90;
export const SPEC_TICKS = ['118.0', '121.0', '124.0', '127.0', '130.0', '133.0', '136.0 MHz'];
/** Bar heights (percent) where there is a carrier; the rest is a noise floor. */
export const PEAKS: Record<number, number> = { 3: 92, 18: 55, 31: 40, 47: 62, 60: 35, 74: 48 };
export const spectrum = () => Array.from({ length: SPEC_BARS }, (_, i) => ({ h: PEAKS[i] ?? 6 + ((i * 37) % 11), peak: i in PEAKS }));

/** A channel the scan stops on; list is the id of the scan list it belongs to. */
export interface Channel { ch: string; f: string; mode: string; list: string }
/** In scan order. Skip moves to the next one in an enabled list that is not locked out. */
export const CHANNELS: Channel[] = [
  { ch: 'City Tower', f: '118.700', mode: 'AM', list: 'city' },
  { ch: 'City Ground', f: '121.700', mode: 'AM', list: 'city' },
  { ch: 'City Approach', f: '124.300', mode: 'AM', list: 'city' },
  { ch: 'City ATIS', f: '127.400', mode: 'AM', list: 'city' },
  { ch: 'Center sector 32', f: '132.800', mode: 'AM', list: 'center' },
  { ch: 'Club repeater 2 m', f: '147.090', mode: 'FM', list: 'rpt' },
];

export interface Hit { id: number; t: string; ch: string; f: string; d: string; src: string }
export const HITS: Hit[] = [
  { id: 1, t: '22:58:41', ch: 'City Tower', f: '118.700', d: '0:12', src: 'RTL-SDR' },
  { id: 2, t: '22:57:03', ch: 'City Approach', f: '124.300', d: '0:21', src: 'RTL-SDR' },
  { id: 3, t: '22:55:48', ch: 'City Ground', f: '121.700', d: '0:06', src: 'RTL-SDR' },
  { id: 4, t: '22:51:19', ch: 'City Tower', f: '118.700', d: '0:09', src: 'RTL-SDR' },
  { id: 5, t: '22:44:02', ch: 'Club repeater 2 m', f: '147.090', d: '1:44', src: 'IC-R7100' },
  { id: 6, t: '22:39:30', ch: 'NOAA WX', f: '162.550', d: '0:30', src: 'IC-R7100' },
  { id: 7, t: '22:31:12', ch: 'City ATIS', f: '127.400', d: '0:48', src: 'RTL-SDR' },
];

export interface ScanList { id: string; n: string; sub: string; c: number; on: boolean }
export const LISTS: ScanList[] = [
  { id: 'city', n: 'City airport', sub: 'Tower, ground, ATIS, approach', c: 6, on: true },
  { id: 'intl', n: 'International airport', sub: 'Towers, ground, clearance', c: 9, on: false },
  { id: 'reliever', n: 'Reliever field', sub: 'CTAF, ground', c: 3, on: false },
  { id: 'center', n: 'ARTCC center', sub: 'Sectors overhead', c: 4, on: true },
  { id: 'rpt', n: '2 m repeaters', sub: 'Local + club', c: 12, on: true },
  { id: 'wx', n: 'Weather', sub: 'NOAA', c: 7, on: false },
  { id: 'sat', n: 'Satellites', sub: 'ISS + FM birds', c: 11, on: false },
];
