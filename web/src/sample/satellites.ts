// Example satellite passes and transponder data from the design canvas. No orbital elements or rig control yet.
export type SatKind = 'FM' | 'Linear' | 'Other';
export interface Pass {
  id: string; t: string; sat: string; mode: string; kind: SatKind; dur: number; el: number;
  /** Azimuths in degrees: where it rises and sets, and roughly which side of the sky the peak is on. */
  riseAz: number; peakAz: number; setAz: number;
}
export interface Link { nominal: string; now: string; doppler: string; step: string; rig: string }
export interface SatInfo { chip: string; up?: Link; down?: Link }

/** The sample's "current time" in UTC, used for the AOS countdown. */
export const SAMPLE_NOW = '04:57:48';

const p = (t: string, sat: string, mode: string, kind: SatKind, dur: number, el: number, riseAz: number, peakAz: number, setAz: number): Pass =>
  ({ id: `${t}-${sat}`, t, sat, mode, kind, dur, el, riseAz, peakAz, setAz });

export const PASSES: Pass[] = [
  p('05:36', 'SO-50', 'FM', 'FM', 12, 62, 218, 130, 30),
  p('06:02', 'ISS', 'FM voice / APRS', 'FM', 10, 34, 240, 320, 40),
  p('06:48', 'RS-44', 'Linear', 'Linear', 17, 48, 160, 90, 10),
  p('07:15', 'AO-91', 'FM', 'FM', 13, 21, 200, 270, 340),
  p('08:21', 'IO-117', 'Digipeater', 'Other', 11, 29, 150, 220, 290),
  p('09:40', 'PO-101', 'FM', 'FM', 12, 55, 10, 280, 190),
  p('11:12', 'SO-50', 'FM', 'FM', 9, 18, 300, 350, 40),
  p('13:05', 'RS-44', 'Linear', 'Linear', 16, 71, 20, 100, 170),
];

const UP_RIG = 'IC-275H · CI-V 10h', DOWN_RIG = 'IC-475H · CI-V 14h';
export const SATS: Record<string, SatInfo> = {
  'SO-50': { chip: 'FM · 67.0 Hz tone',
    up: { nominal: '145.850', now: '145.846.5', doppler: '−3.5 kHz', step: '1 kHz', rig: UP_RIG },
    down: { nominal: '436.795', now: '436.805.0', doppler: '+10.0 kHz', step: '2.5 kHz', rig: DOWN_RIG } },
  ISS: { chip: 'FM voice · APRS 145.825',
    up: { nominal: '145.990', now: '145.986.5', doppler: '−3.5 kHz', step: '1 kHz', rig: UP_RIG },
    down: { nominal: '437.800', now: '437.809.5', doppler: '+9.5 kHz', step: '2.5 kHz', rig: DOWN_RIG } },
  'RS-44': { chip: 'Linear · inverting',
    up: { nominal: '145.965', now: '145.962.1', doppler: '−2.9 kHz', step: '100 Hz', rig: UP_RIG },
    down: { nominal: '435.640', now: '435.648.6', doppler: '+8.6 kHz', step: '100 Hz', rig: DOWN_RIG } },
  'AO-91': { chip: 'FM · 67.0 Hz tone',
    up: { nominal: '435.250', now: '435.259.0', doppler: '+9.0 kHz', step: '2.5 kHz', rig: DOWN_RIG },
    down: { nominal: '145.960', now: '145.957.0', doppler: '−3.0 kHz', step: '1 kHz', rig: UP_RIG } },
  'IO-117': { chip: 'GMSK digipeater',
    up: { nominal: '435.310', now: '435.318.5', doppler: '+8.5 kHz', step: '2.5 kHz', rig: DOWN_RIG },
    down: { nominal: '435.310', now: '435.301.5', doppler: '−8.5 kHz', step: '2.5 kHz', rig: DOWN_RIG } },
  'PO-101': { chip: 'FM · 141.3 Hz tone',
    up: { nominal: '437.500', now: '437.509.5', doppler: '+9.5 kHz', step: '2.5 kHz', rig: DOWN_RIG },
    down: { nominal: '145.900', now: '145.896.8', doppler: '−3.2 kHz', step: '1 kHz', rig: UP_RIG } },
};
