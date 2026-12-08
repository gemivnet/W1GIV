// Example nets, skeds and calendar events from the design canvas (December 2026, Central time). No calendar backend yet.
export type Kind = 'net' | 'sked' | 'contest' | 'sat';
export interface NetInfo { freq: string; rig: string; ncs: string; checkins: string; reminder: string; about: string }
export interface Ev { id: string; day: number; t: string; n: string; f: string; kind: Kind; when: string; net?: NetInfo }

export const KIND_BG: Record<Kind, string> = { net: '#E8F1FC', sked: '#E6F4EA', contest: '#FFF0E0', sat: '#F2F2F4' };
export const YEAR = 2026, MONTH = 11; // December
export const TODAY = 7;
export const WEEK = { from: 7, to: 13 };

const CLUB: NetInfo = { freq: '146.940 FM · 103.5 Hz', rig: 'IC-275H · 25 W', ncs: 'KD9QRT', checkins: '14 of last 16', reminder: '10 min before',
  about: 'At net time the IC-275H tunes itself, and Check in opens a quick log: NCS, your report and any traffic. Each check-in is saved as a QSO with NCS, tagged with the net.' };
const ARES: NetInfo = { freq: '147.315 FM · 107.2 Hz', rig: 'IC-275H · 25 W', ncs: 'N9EMC', checkins: '9 of last 12', reminder: '10 min before',
  about: 'County ARES training net. Check in opens the same quick log, with a traffic field for formal messages.' };
const CLUBNET: NetInfo = { freq: '146.730 via AllStar', rig: 'AllStar node', ncs: 'W1CLB', checkins: '6 of last 10', reminder: '15 min before',
  about: 'Heard over an AllStar link to the club repeater. Check-ins are logged as QSOs with NCS, tagged with the net.' };

const DOW = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const dow = (d: number) => DOW[new Date(YEAR, MONTH, d).getDay()]!;
const when = (d: number, t: string, extra = '') => `${dow(d).toUpperCase()} ${d >= WEEK.from && d <= WEEK.to ? '' : `DEC ${d} `}· ${t}${/^\d/.test(t) ? ' CST' : ''}${extra}`;

function build(): Ev[] {
  const out: Ev[] = [];
  const add = (day: number, t: string, n: string, f: string, kind: Kind, net?: NetInfo, extra = '') =>
    out.push({ id: `${day}-${t}-${n}`, day, t, n, f, kind, net, when: when(day, t, extra) });
  for (let d = 1; d <= 31; d++) {
    const w = new Date(YEAR, MONTH, d).getDay();
    if (w === 2) add(d, '20:00', 'Club 2 m net', 'IC-275H', 'net', CLUB, d === 8 ? ' · IN 21 H' : '');
    if (w === 3) add(d, '19:30', 'County ARES net', '2 m FM', 'net', ARES);
    if (w === 4) add(d, '20:00', 'Club repeater net', '146.730 via AllStar', 'net', CLUBNET);
  }
  add(7, '23:36', 'SO-50 pass', '62° · FM', 'sat');
  add(9, '21:00', 'Sked · old friend', '40 m SSB', 'sked');
  add(11, '18:00', 'ARRL 10 m starts', '00:00 UTC Sat', 'contest');
  add(12, 'All day', 'ARRL 10 m contest', 'Contest mode', 'contest');
  add(13, 'Until 18:00', 'ARRL 10 m contest', 'Ends 00:00 UTC', 'contest');
  add(13, '19:00', 'Sked · W9NAA alumni', '20 m CW', 'sked');
  add(20, '10:00', 'Sked · KB9VHF', '432.100 USB', 'sked');
  add(27, '15:00', 'Sked · N9UHF', '1296.100 USB', 'sked');
  const order = (t: string) => (/^\d/.test(t) ? t : t === 'All day' ? '00:00' : '00:01');
  return out.sort((a, b) => a.day - b.day || order(a.t).localeCompare(order(b.t)));
}
export const EVENTS = build();

export const SKEDS = [
  { d: 'Wed 9', t: '21:00', call: 'K1OLD', f: '7.230 SSB · try 7.185 if busy', st: 'Confirmed', cls: 'chip ok' },
  { d: 'Sun 13', t: '19:00', call: 'W9NAA alumni', f: '14.040 CW · IC-735', st: 'Confirmed', cls: 'chip ok' },
  { d: 'Dec 20', t: '10:00', call: 'KB9VHF', f: '432.100 USB · IC-475H', st: 'Proposed', cls: 'chip warn' },
  { d: 'Dec 27', t: '15:00', call: 'N9UHF', f: '1296.100 USB · IC-1275A', st: 'Proposed', cls: 'chip warn' },
];
