// ═══ MOCK DATA ═══ Invented: not from the log, a feed or a radio. Every screen that renders it shows <Mock />.
// Delete what a real API replaces; web/src/sources.ts lists what is real and what is mock, panel by panel.
// Sample data for contest logging on the Contest screen: there is no contest logging backend yet.
export interface ContestQso { n: number; t: string; call: string; f: string; mode: string; rx: string; mult: string; pts: number }

export const MOCK_CONTEST = { name: 'ARRL 10 Meter', category: 'Single op · High power · Mixed', left: '31 h 12 m left', rig: 'IC-7100 · 28.025.40 · CW', tag: 'ARRL-10', sent: '599 IL' };

export const MOCK_STATS = { qsos: 412, mults: 96, score: 118272, rate10: 84, rate60: 61 };

export const KEYS: [string, string][] = [['F1', 'CQ'], ['F2', 'Exchange'], ['F3', 'TU'], ['F4', 'My call'], ['F5', 'His call'], ['F6', 'Repeat'], ['F7', 'AGN?'], ['F8', 'QRZ?']];

export const MOCK_LOG: ContestQso[] = [
  { n: 412, t: '19:21', call: 'W9RE', f: '28.025.4', mode: 'CW', rx: '599 IN', mult: '', pts: 4 },
  { n: 411, t: '19:20', call: 'XE1H', f: '28.025.4', mode: 'CW', rx: '599 DF', mult: 'XE', pts: 4 },
  { n: 410, t: '19:19', call: 'N4AF', f: '28.025.4', mode: 'CW', rx: '599 NC', mult: '', pts: 4 },
  { n: 409, t: '19:18', call: 'VE3EJ', f: '28.025.4', mode: 'CW', rx: '599 ON', mult: '', pts: 4 },
  { n: 408, t: '19:17', call: 'KL7RA', f: '28.025.4', mode: 'CW', rx: '599 AK', mult: 'AK', pts: 4 },
  { n: 407, t: '19:15', call: 'K0RF', f: '28.025.4', mode: 'CW', rx: '599 CO', mult: '', pts: 4 },
  { n: 406, t: '19:14', call: 'LU1FAM', f: '28.025.4', mode: 'CW', rx: '599 001', mult: 'LU', pts: 4 },
  { n: 405, t: '19:12', call: 'W2GD', f: '28.025.4', mode: 'CW', rx: '599 NJ', mult: '', pts: 4 },
];

/** Earlier contacts not in the visible log, for the dupe check. */
export const EARLIER: Record<string, string> = { K5ZD: '28.031 CW at 18:42 UTC', K3LR: '28.021 CW at 17:05 UTC' };

export const RATE = [22, 38, 51, 64, 58, 71, 80, 66, 54, 61, 74, 84];

export const BANDMAP = [
  { f: '28.018.2', call: 'PY2NY', tag: 'Mult', cls: 'chip info', op: 1 },
  { f: '28.021.0', call: 'K3LR', tag: 'Worked', cls: 'chip', op: 0.7 },
  { f: '28.025.4', call: 'W1GIV', tag: 'You', cls: 'chip warn', op: 1 },
  { f: '28.028.7', call: 'AA3B', tag: 'New', cls: 'chip ok', op: 1 },
  { f: '28.031.0', call: 'K5ZD', tag: 'Dupe', cls: 'chip', op: 0.7 },
  { f: '28.036.5', call: 'CE3CT', tag: 'Mult', cls: 'chip info', op: 1 },
  { f: '28.040.1', call: 'WD5K', tag: 'New', cls: 'chip ok', op: 1 },
  { f: '28.044.9', call: 'VY2TT', tag: 'Mult', cls: 'chip info', op: 1 },
];

export const NEEDED = ['VT', 'ND', 'WY', 'AK', 'HI', 'NL', 'PE', 'YT', '+ 214 DXCC'];
