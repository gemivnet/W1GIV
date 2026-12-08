// ═══ MOCK DATA ═══ Invented: not from the log, a feed or a radio. Every screen that renders it shows <Mock />.
// Delete what a real API replaces; web/src/sources.ts lists what is real and what is mock, panel by panel.
// Sample data for the Digital screen until a WSJT-X / JS8Call / fldigi link exists. The screen shows <Mock />.

export const MODES = ['FT8', 'FT4', 'JS8', 'PSK31', 'RTTY', 'Olivia', 'WSPR', 'CW'] as const;
export type DigiMode = (typeof MODES)[number];

export const ENGINES: Record<DigiMode, { engine: string; dial: string }> = {
  FT8: { engine: 'WSJT-X · headless', dial: '14.074.000' },
  FT4: { engine: 'WSJT-X · headless', dial: '14.080.000' },
  JS8: { engine: 'JS8Call · headless', dial: '14.078.000' },
  PSK31: { engine: 'fldigi · headless', dial: '14.070.000' },
  RTTY: { engine: 'fldigi · headless', dial: '14.085.000' },
  Olivia: { engine: 'fldigi · headless', dial: '14.072.000' },
  WSPR: { engine: 'WSJT-X · WSPR', dial: '14.095.600' },
  CW: { engine: 'CW Skimmer · decode', dial: '14.025.000' },
};

const SIG = [[6, 8], [11, 40], [17, 8], [22, 72], [29, 40], [33, 104], [38, 8], [44, 72], [47, 8], [52, 40], [61, 104], [66, 8], [72, 72], [79, 40], [84, 104], [90, 8]];
export const SIGNALS = SIG.map(([x, y], i) => ({ x: x!, y: y!, c: ['#9CC3F5', '#4C93EA', '#0B5FC7', '#7FB2F0'][i % 4]! }));

export interface Decode { t: string; db: string; dt: string; hz: number; msg: string; tag: string; cls: string; needed: boolean; you: boolean }

/** Band activity; `me` is the operator's call so the "You" rows read right. */
export function decodes(me: string): Decode[] {
  const d = (t: string, db: string, dt: string, hz: number, msg: string, tag = '', cls = ''): Decode =>
    ({ t, db, dt, hz, msg, tag, cls, needed: cls === 'chip info', you: tag === 'You' });
  return [
    d('050100', '-14', '0.2', 1412, 'CQ CT1EHX IM58', 'New DXCC', 'chip info'),
    d('050100', '-03', '0.1', 612, 'CQ K9JM EN52'),
    d('050100', '-19', '0.4', 1890, 'JA1QOW VK2DX R-11'),
    d('050100', '-08', '0.0', 2240, 'CQ DX EA7HG IM76', 'Band', 'chip'),
    d('050100', '-21', '0.3', 330, 'CQ ZL1BYZ RF73', 'New one', 'chip info'),
    d('050115', '-12', '0.2', 1690, `${me} CT1EHX -14`, 'You', 'chip warn'),
    d('050115', '-06', '0.1', 980, 'N0AX W4GJ EM73'),
    d('050115', '-17', '0.5', 2510, 'CQ PJ4MM FK52', 'Mode', 'chip'),
    d('050115', '-10', '0.2', 1130, 'KD8RTL VE7CC RR73'),
    d('050130', '-02', '0.1', 612, 'CQ K9JM EN52'),
    d('050130', '-15', '0.3', 2780, 'CQ OH8X KP34', 'New one', 'chip info'),
    d('050130', '-09', '0.1', 1505, 'W5KFT HK3W -07'),
    d('050130', '-13', '0.2', 420, 'CQ POTA KI5ZZQ EM10', 'POTA', 'chip ok'),
    d('050145', '-11', '0.2', 1690, `${me} CT1EHX RR73`, 'You', 'chip warn'),
  ];
}

/** The exchange so far with the station in QSO. */
export function exchange(me: string, grid4: string, dx: string, dxGrid: string) {
  return [
    { t: '05:01:15', msg: `CQ ${dx} ${dxGrid}`, mine: false },
    { t: '05:01:30', msg: `${dx} ${me} ${grid4}`, mine: true },
    { t: '05:01:45', msg: `${me} ${dx} -14`, mine: false },
    { t: '05:02:00', msg: `${dx} ${me} R-09`, mine: true },
  ];
}

export const txMessages = (me: string, grid4: string, dx: string) =>
  [`${dx} ${me} ${grid4}`, `${dx} ${me} -14`, `${dx} ${me} R-09`, `${dx} ${me} RRR`, `${dx} ${me} 73`, `CQ ${me} ${grid4}`];
