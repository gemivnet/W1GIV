// Contest rules: what is sent and received, what counts as a dupe, how many points a QSO is worth and which
// multipliers it adds. Score = sum of points x number of distinct multipliers (or the points when there are none).
// Rules are the public ones from each sponsor, simplified where a log checker would sort out the edge cases
// (power multipliers, bonus points); the claimed score says so.

export type Fam = 'CW' | 'PH' | 'DG';
export type FieldKind = 'rst' | 'serial' | 'text' | 'section' | 'state' | 'loc' | 'cqzone' | 'ituzone' | 'grid' | 'class' | 'name' | 'power' | 'county' | 'check' | 'prec' | 'member';
export interface Field { key: string; label: string; kind: FieldKind }

/** What the rules need to know about the two stations (from the DXCC resolver and the session). */
export interface Station { call: string; dxcc?: number; cont?: string; cqz?: number; ituz?: number }
export interface Q { call: string; band: string; fam: Fam; rcvd: Record<string, string>; them: Station }

export interface ContestDef {
  id: string;
  name: string;
  /** Cabrillo CONTEST: value. */
  cabrillo: string;
  /** Matches the WA7BNM calendar title, to suggest this definition for a running contest. */
  match: RegExp;
  bands: string[];
  fams: Fam[];
  sent: Field[];
  rcvd: Field[];
  dupe: 'band' | 'band-mode' | 'mode' | 'once';
  points: (q: Q, me: Station) => number;
  /** Multiplier keys this QSO counts for ("20M:Z5"); the score counts distinct keys. */
  mults?: (q: Q, me: Station) => string[];
  /** Every possible multiplier, for "still needed" (only when the list is closed, like sections or states). */
  multList?: string[];
  multName?: string;
  note?: string;
}

export const HF = ['160M', '80M', '40M', '20M', '15M', '10M'];
const HF_ALL = ['160M', '80M', '40M', '20M', '15M', '10M', '6M', '2M'];
const VHF = ['6M', '2M', '1.25M', '70CM', '33CM', '23CM', '13CM', '9CM', '6CM', '3CM'];
const ALL_BANDS = [...HF, '60M', '30M', '17M', '12M', ...VHF];

export const US_STATES = ['AL', 'AK', 'AZ', 'AR', 'CA', 'CO', 'CT', 'DE', 'FL', 'GA', 'HI', 'ID', 'IL', 'IN', 'IA', 'KS', 'KY', 'LA', 'ME', 'MD',
  'MA', 'MI', 'MN', 'MS', 'MO', 'MT', 'NE', 'NV', 'NH', 'NJ', 'NM', 'NY', 'NC', 'ND', 'OH', 'OK', 'OR', 'PA', 'RI', 'SC', 'SD', 'TN', 'TX', 'UT',
  'VT', 'VA', 'WA', 'WV', 'WI', 'WY'];
export const VE_AREAS = ['AB', 'BC', 'MB', 'NB', 'NL', 'NS', 'NT', 'NU', 'ON', 'PE', 'QC', 'SK', 'YT'];
/** ARRL and RAC sections (85). */
export const SECTIONS = [
  'AK', 'AL', 'AR', 'AZ', 'CO', 'CT', 'DE', 'EB', 'EMA', 'ENY', 'EPA', 'EWA', 'GA', 'IA', 'ID', 'IL', 'IN', 'KS', 'KY', 'LA', 'LAX', 'MDC',
  'ME', 'MI', 'MN', 'MO', 'MS', 'MT', 'NC', 'ND', 'NE', 'NFL', 'NH', 'NLI', 'NM', 'NNJ', 'NNY', 'NTX', 'NV', 'OH', 'OK', 'OR', 'ORG', 'PAC',
  'PR', 'RI', 'SB', 'SC', 'SCV', 'SD', 'SDG', 'SF', 'SFL', 'SJV', 'SNJ', 'STX', 'SV', 'TN', 'UT', 'VA', 'VI', 'VT', 'WCF', 'WI', 'WMA', 'WNY',
  'WPA', 'WTX', 'WV', 'WWA', 'WY',
  'AB', 'BC', 'GH', 'MB', 'NB', 'NL', 'NS', 'ONE', 'ONN', 'ONS', 'PE', 'QC', 'SK', 'TER',
];
const W_VE = new Set([291, 1, 6, 110]); // USA, Canada, Alaska, Hawaii: not DX for W/VE stations in the ARRL DX contest

const f = (key: string, label: string, kind: FieldKind): Field => ({ key, label, kind });
const RST = f('rst', 'RST', 'rst');
const up = (s: string | undefined) => (s ?? '').trim().toUpperCase();
const byFam = (cw: number, ph: number, dg = cw) => (q: Q) => (q.fam === 'CW' ? cw : q.fam === 'PH' ? ph : dg);

/** CQ WPX prefix: the call (portable prefix first) up to and including its last digit; no digit adds 0. */
export function wpxPrefix(call: string): string {
  const parts = up(call).split('/').filter(Boolean);
  const drop = new Set(['P', 'M', 'MM', 'AM', 'QRP', 'A']);
  const rest = parts.filter((p) => !drop.has(p));
  let base = rest.reduce((a, b) => (b.length > a.length ? b : a), '');
  const pre = rest.find((p) => p !== base && p.length <= 4 && !/^\d$/.test(p));
  const area = rest.find((p) => /^\d$/.test(p));
  if (pre) base = pre;
  const m = base.match(/^(.*\d)/);
  let px = m ? m[1]! : `${base.slice(0, 2)}0`;
  if (area && !pre) px = px.replace(/\d+$/, area);
  return px;
}

const sameCont = (q: Q, me: Station) => !!q.them.cont && q.them.cont === me.cont;
const sameCountry = (q: Q, me: Station) => q.them.dxcc !== undefined && q.them.dxcc === me.dxcc;

export const CONTESTS: ContestDef[] = [
  {
    id: 'ARRL-FD', name: 'ARRL Field Day', cabrillo: 'ARRL-FD', match: /^ARRL Field Day/i, bands: [...ALL_BANDS], fams: ['CW', 'PH', 'DG'],
    sent: [f('class', 'Class', 'class'), f('section', 'Section', 'section')], rcvd: [f('class', 'Class', 'class'), f('section', 'Section', 'section')],
    dupe: 'band-mode', points: byFam(2, 1), note: 'Power multiplier and bonus points are added on the sponsor\'s summary sheet.',
  },
  {
    id: 'WFD', name: 'Winter Field Day', cabrillo: 'WFD', match: /Winter Field Day/i, bands: [...ALL_BANDS], fams: ['CW', 'PH', 'DG'],
    sent: [f('class', 'Class', 'class'), f('section', 'Section', 'section')], rcvd: [f('class', 'Class', 'class'), f('section', 'Section', 'section')],
    dupe: 'band-mode', points: byFam(2, 1), note: 'Objectives and power multiplier go on the summary sheet.',
  },
  {
    id: 'ARRL-SS', name: 'ARRL Sweepstakes', cabrillo: 'ARRL-SS-CW', match: /^ARRL (November )?Sweepstakes/i, bands: HF, fams: ['CW', 'PH'],
    sent: [f('nr', 'Nr', 'serial'), f('prec', 'Prec', 'prec'), f('check', 'Check', 'check'), f('section', 'Section', 'section')],
    rcvd: [f('nr', 'Nr', 'serial'), f('prec', 'Prec', 'prec'), f('check', 'Check', 'check'), f('section', 'Section', 'section')],
    dupe: 'once', points: () => 2, mults: (q) => (q.rcvd.section ? [up(q.rcvd.section)] : []), multList: SECTIONS, multName: 'Sections',
  },
  {
    id: 'ARRL-10', name: 'ARRL 10-Meter', cabrillo: 'ARRL-10', match: /^ARRL 10-Meter/i, bands: ['10M'], fams: ['CW', 'PH'],
    sent: [RST, f('loc', 'State', 'loc')], rcvd: [RST, f('loc', 'State / serial', 'loc')],
    dupe: 'mode', points: byFam(4, 2),
    mults: (q) => { const l = up(q.rcvd.loc); return /^\d+$/.test(l) || !l ? (q.them.dxcc ? [`${q.fam}:DX${q.them.dxcc}`] : []) : [`${q.fam}:${l}`]; },
    multName: 'States, provinces, DXCC per mode',
  },
  {
    id: 'ARRL-DX', name: 'ARRL International DX (W/VE side)', cabrillo: 'ARRL-DX-CW', match: /^ARRL (International )?DX/i, bands: HF, fams: ['CW', 'PH'],
    sent: [RST, f('loc', 'State', 'state')], rcvd: [RST, f('power', 'Power', 'power')],
    dupe: 'band', points: (q) => (q.them.dxcc !== undefined && W_VE.has(q.them.dxcc) ? 0 : 3),
    mults: (q) => (q.them.dxcc !== undefined && !W_VE.has(q.them.dxcc) ? [`${q.band}:${q.them.dxcc}`] : []), multName: 'DXCC per band',
    note: 'W/VE stations work DX only.',
  },
  {
    id: 'CQ-WW', name: 'CQ World Wide DX', cabrillo: 'CQ-WW-CW', match: /^CQ (WW|World ?Wide)\b(?!.*VHF)/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('zone', 'CQ zone', 'cqzone')], rcvd: [RST, f('zone', 'CQ zone', 'cqzone')],
    dupe: 'band',
    points: (q, me) => (sameCountry(q, me) ? 0 : !sameCont(q, me) ? 3 : me.cont === 'NA' ? 2 : 1),
    mults: (q) => [q.rcvd.zone || q.them.cqz ? `${q.band}:Z${Number(q.rcvd.zone || q.them.cqz)}` : '', q.them.dxcc !== undefined ? `${q.band}:C${q.them.dxcc}` : ''].filter(Boolean),
    multName: 'Zones and countries per band',
  },
  {
    id: 'CQ-WPX', name: 'CQ WPX', cabrillo: 'CQ-WPX-CW', match: /^CQ WPX/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('nr', 'Nr', 'serial')], rcvd: [RST, f('nr', 'Nr', 'serial')],
    dupe: 'band',
    points: (q, me) => {
      const low = ['160M', '80M', '40M'].includes(q.band) ? 2 : 1;
      if (!sameCont(q, me)) return 3 * low;
      if (!sameCountry(q, me)) return (me.cont === 'NA' ? 2 : 1) * low;
      return 1;
    },
    mults: (q) => [`P:${wpxPrefix(q.call)}`], multName: 'Prefixes',
  },
  {
    id: 'NAQP', name: 'North American QSO Party', cabrillo: 'NAQP-CW', match: /^(North American QSO Party|NAQP)/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [f('name', 'Name', 'name'), f('loc', 'State', 'loc')], rcvd: [f('name', 'Name', 'name'), f('loc', 'State / prov / DX', 'loc')],
    dupe: 'band', points: (q) => (q.them.cont && q.them.cont !== 'NA' ? 0 : 1),
    mults: (q) => { const l = up(q.rcvd.loc); return q.them.cont === 'NA' && l && l !== 'DX' ? [`${q.band}:${l}`] : q.them.cont === 'NA' && q.them.dxcc !== undefined && !W_VE.has(q.them.dxcc) ? [`${q.band}:DX${q.them.dxcc}`] : []; },
    multName: 'States, provinces, NA countries per band',
  },
  {
    id: 'ARRL-VHF', name: 'ARRL VHF (January, June, September)', cabrillo: 'ARRL-VHF-JUN', match: /^ARRL (January|June|September) VHF/i, bands: VHF, fams: ['CW', 'PH', 'DG'],
    sent: [f('grid', 'Grid', 'grid')], rcvd: [f('grid', 'Grid', 'grid')],
    dupe: 'band', points: (q) => (['6M', '2M'].includes(q.band) ? 1 : ['1.25M', '70CM'].includes(q.band) ? 2 : ['33CM', '23CM'].includes(q.band) ? 3 : 4),
    mults: (q) => { const g = up(q.rcvd.grid).slice(0, 4); return /^[A-R]{2}\d{2}$/.test(g) ? [`${q.band}:${g}`] : []; }, multName: 'Grids per band',
  },
  {
    id: 'CQ-VHF', name: 'CQ World Wide VHF', cabrillo: 'CQ-VHF', match: /^CQ (WW|World ?Wide) VHF/i, bands: ['6M', '2M'], fams: ['CW', 'PH', 'DG'],
    sent: [f('grid', 'Grid', 'grid')], rcvd: [f('grid', 'Grid', 'grid')],
    dupe: 'band', points: (q) => (q.band === '2M' ? 2 : 1),
    mults: (q) => { const g = up(q.rcvd.grid).slice(0, 4); return /^[A-R]{2}\d{2}$/.test(g) ? [`${q.band}:${g}`] : []; }, multName: 'Grids per band',
  },
  {
    id: 'QSO-PARTY', name: 'State QSO party (outside the state)', cabrillo: 'QSO-PARTY', match: /QSO Party/i, bands: [...HF_ALL, '30M', '17M', '12M'], fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('loc', 'State', 'loc')], rcvd: [RST, f('county', 'County', 'county')],
    dupe: 'band-mode', points: byFam(2, 1), mults: (q) => (q.rcvd.county ? [up(q.rcvd.county)] : []), multName: 'Counties',
    note: 'Set the Cabrillo contest name to the sponsor\'s (for example a state abbreviation plus QSO-PARTY).',
  },
  {
    id: 'IARU-HF', name: 'IARU HF Championship', cabrillo: 'IARU-HF', match: /^IARU HF/i, bands: HF, fams: ['CW', 'PH'],
    sent: [RST, f('zone', 'ITU zone', 'ituzone')], rcvd: [RST, f('zone', 'ITU zone / HQ', 'ituzone')],
    dupe: 'band-mode',
    points: (q, me) => { const z = Number(q.rcvd.zone || q.them.ituz); return z && z === me.ituz ? 1 : sameCont(q, me) ? 3 : 5; },
    mults: (q) => { const z = up(q.rcvd.zone) || (q.them.ituz ? String(q.them.ituz) : ''); return z ? [`${q.band}:${/^\d+$/.test(z) ? Number(z) : z}`] : []; },
    multName: 'ITU zones and HQ stations per band',
  },
  {
    id: 'CWT', name: 'CWops Test (CWT)', cabrillo: 'CWOPS-CWT', match: /^CWops Test/i, bands: HF, fams: ['CW'],
    sent: [f('name', 'Name', 'name'), f('member', 'Nr / state', 'member')], rcvd: [f('name', 'Name', 'name'), f('member', 'Nr / state', 'member')],
    dupe: 'band', points: () => 1, mults: (q) => [`C:${up(q.call)}`], multName: 'Calls',
  },
  {
    id: 'GENERIC', name: 'Any other contest', cabrillo: 'GENERIC', match: /$^/, bands: [...ALL_BANDS], fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('exch', 'Exchange', 'text')], rcvd: [RST, f('exch', 'Exchange', 'text')],
    dupe: 'band-mode', points: () => 1,
  },
];

export const contestDef = (id: string) => CONTESTS.find((c) => c.id === id);
/** The definition for a calendar title, or undefined. */
export const defForTitle = (title: string) => CONTESTS.find((c) => c.match.test(title));

/** Cabrillo CONTEST name for a session: SS, CQ WW, WPX and NAQP carry the mode in the name. */
export function cabrilloName(d: ContestDef, fam: Fam | 'MIXED', custom?: string): string {
  if (custom) return custom;
  const m = fam === 'PH' ? 'SSB' : fam === 'DG' ? 'RTTY' : 'CW';
  if (d.id === 'ARRL-SS') return `ARRL-SS-${fam === 'PH' ? 'SSB' : 'CW'}`;
  if (d.id === 'ARRL-DX') return `ARRL-DX-${fam === 'PH' ? 'SSB' : 'CW'}`;
  if (d.id === 'CQ-WW' || d.id === 'CQ-WPX') return `${d.cabrillo.replace(/-CW$/, '')}-${m}`;
  if (d.id === 'NAQP') return `NAQP-${m}`;
  return d.cabrillo;
}
