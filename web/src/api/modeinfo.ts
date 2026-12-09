// What each WSJT-X mode is, in a few lines: shown on Digital next to the mode picker. Figures are from the WSJT-X
// user guide and the papers by K1JT and co-authors; sensitivities are the usual decode thresholds in 2500 Hz.

export interface ModeInfo {
  name: string; year: string; use: string; how: string; period: string; width: string; sensitivity: string;
  standard: string[]; dials: string;
}

export const MODE_INFO: Record<string, ModeInfo> = {
  FT8: {
    name: 'FT8 (Franke-Taylor 8-FSK)', year: '2017, K1JT and K9AN',
    use: 'Everyday weak-signal QSOs on HF and 6 m. The most used digital mode by far.',
    how: '8 tones 6.25 Hz apart carry a 77-bit message (calls, grid, report) protected by an LDPC code and a CRC. Everyone transmits in step: even and odd 15-second periods, so your computer clock must be within about a second.',
    period: '15 s (12.6 s of transmission)', width: '50 Hz', sensitivity: 'about -21 dB',
    standard: ['CQ, then answer with your grid', 'report (-12), then R plus report (R-08)', 'RR73, then a final 73', 'free text is 13 characters at most'],
    dials: '1.840, 3.573, 7.074, 10.136, 14.074, 18.100, 21.074, 24.915, 28.074, 50.313 MHz',
  },
  FT4: {
    name: 'FT4', year: '2019, K1JT, K9AN and G4WJS',
    use: 'Contests and fast QSOs (RTTY Roundup, WW Digi): about twice as fast as FT8.',
    how: 'Same 77-bit messages as FT8 on 4 tones 20.8 Hz apart, in 7.5-second periods. Less sensitive than FT8, so it suits stronger signals.',
    period: '7.5 s (5 s of transmission)', width: '83 Hz', sensitivity: 'about -17.5 dB',
    standard: ['same exchange as FT8, usually RR73 to finish', 'contest exchanges per the contest (report and state, or serial)'],
    dials: '3.575, 7.0475, 10.140, 14.080, 18.104, 21.140, 24.919, 28.180, 50.318 MHz',
  },
  WSPR: {
    name: 'WSPR (Weak Signal Propagation Reporter)', year: '2008, K1JT',
    use: 'Not for QSOs: a one-way beacon to see where your signal goes. Receivers upload every spot to WSPRnet.',
    how: 'Each transmission carries your call, a 4-character grid and your power in dBm on 4 tones about 1.5 Hz apart. Stations transmit in some 2-minute periods (about 20%) and listen in the rest.',
    period: '2 min (110.6 s of transmission)', width: '6 Hz, inside a 200 Hz window', sensitivity: 'about -28 dB',
    standard: ['message is CALL GRID dBm, nothing else', 'set the power in dBm honestly (37 = 5 W, 40 = 10 W)'],
    dials: '1.8366, 3.5686, 7.0386, 10.1387, 14.0956, 18.1046, 21.0946, 24.9246, 28.1246, 50.293 MHz',
  },
  JT65: {
    name: 'JT65', year: '2003, K1JT',
    use: 'Made for moonbounce (EME); once common on HF, now mostly replaced by FT8.',
    how: '65 tones and a strong Reed-Solomon code, one-minute periods. Submodes B and C widen the tone spacing for VHF and UHF Doppler.',
    period: '60 s (about 47 s of transmission)', width: '178 Hz (JT65A)', sensitivity: 'about -25 dB',
    standard: ['same order as FT8: CQ, grid, report, R-report, RRR or RR73, 73'],
    dials: '7.076, 14.076, 21.076, 28.076, 50.310 MHz',
  },
  JT9: {
    name: 'JT9', year: '2012, K1JT',
    use: 'Very narrow, for crowded and low bands (LF, MF, 160 m) where bandwidth matters.',
    how: '9 tones, one-minute periods and a convolutional code. Fast submodes (JT9E to H) are for scatter on VHF.',
    period: '60 s', width: '16 Hz (JT9A)', sensitivity: 'about -27 dB',
    standard: ['same exchange as JT65'],
    dials: '7.078, 14.078 MHz',
  },
  Q65: {
    name: 'Q65', year: '2021, K1JT and IV3NWV',
    use: 'VHF and up: moonbounce, ionospheric and rain scatter, tropo. Also used on 6 m.',
    how: '65 tones and a q-ary repeat-accumulate code. It can average several transmissions of the same message, and pick periods (15 to 300 s) and submodes (A to E, wider tones for higher bands).',
    period: '15, 30, 60, 120 or 300 s', width: '~50 Hz (15A) to several kHz (E)', sensitivity: 'about -22 to -30 dB, longer periods deeper',
    standard: ['FT8-style exchange; agree period and submode first (60A on 6 m, 60D on 10 GHz EME)'],
    dials: '50.275, 144.116 MHz and EME segments',
  },
  FST4: {
    name: 'FST4', year: '2020, K9AN and K1JT',
    use: 'LF and MF (2200 m and 630 m) and slow HF work, where long periods buy sensitivity.',
    how: '4 tones with smooth shaping; periods from 15 s to 30 minutes, the longer the deeper. FST4W is the beacon form, like WSPR.',
    period: '15 s to 30 min', width: 'from about 40 Hz down to under 1 Hz', sensitivity: 'about -20 dB at 15 s, near -45 dB at 30 min',
    standard: ['FT8-style exchange; agree the period first'],
    dials: '0.136, 0.474 MHz (and HF by schedule)',
  },
  MSK144: {
    name: 'MSK144', year: '2016, K9AN and K1JT',
    use: 'Meteor scatter on 6 m and 2 m: QSOs over 1000 to 2000 km on brief pings from meteor trails.',
    how: 'A 72 ms message repeats for the whole period at 2000 baud, so a ping lasting a tenth of a second is enough to decode it.',
    period: '15 s usually (5, 10, 30 s possible)', width: '2.4 kHz', sensitivity: 'needs a ping, not a weak steady signal',
    standard: ['short exchanges, reports like 26; RRR and 73 as usual', 'agree who transmits first (1st or 2nd period)'],
    dials: '50.260, 50.280, 144.150 MHz',
  },
};
