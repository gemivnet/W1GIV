// Contest rules: what is sent and received, what counts as a dupe, how many points a QSO is worth and which
// multipliers it adds. Score = sum of points x number of distinct multipliers (or the points when there are none).
// Rules are the public ones from each sponsor, simplified where a log checker would sort out the edge cases
// (power multipliers, bonus points); the claimed score says so.

export type Fam = 'CW' | 'PH' | 'DG';
export type FieldKind = 'rst' | 'serial' | 'text' | 'section' | 'state' | 'loc' | 'cqzone' | 'ituzone' | 'grid' | 'class' | 'name' | 'power' | 'county' | 'check' | 'prec' | 'member';
export interface Field {
  key: string; label: string; kind: FieldKind;
  /** May be left empty (a DX station sends no state); Cabrillo writes `blank` for it. */
  optional?: boolean; blank?: string;
}

/** What the rules need to know about the two stations (from the DXCC resolver and the session). */
export interface Station { call: string; dxcc?: number; cont?: string; cqz?: number; ituz?: number }
export interface Q { call: string; band: string; fam: Fam; rcvd: Record<string, string>; them: Station; /** QSO time, ISO; now when absent. */ ts?: string }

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
  /** More of the exchange in the dupe key: a rover's grids, a mobile's county. Each part '' when unknown. */
  dupeExtra?: (sent: Record<string, string>, rcvd: Record<string, string>) => string[];
  /** Modes the rules exclude (Winter Field Day: no WSJT modes). */
  noModes?: string[];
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
/** ARRL Field Day and Winter Field Day: every band but 60, 30, 17 and 12 m. */
const FD_BANDS = [...HF, ...VHF];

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
/** USA and Canada. In the ARRL DX contest Hawaii (110) and Alaska (6) are DX: "Hawaii (KH6), Alaska (KL7), St. Paul
 * Is. (CY9), and Sable Is. (CYØ) stations participate as DX stations" (rule 2.3). */
const W_VE = new Set([291, 1]);
/** NAQP: the 50 states (Alaska and Hawaii included), DC and Canada are location multipliers, not DX entities. */
const NAQP_HOME = new Set([291, 1, 6, 110]);
/** CQ WW RTTY: the 48 continental states and DC, and the 14 Canadian call areas, as multipliers. */
const RTTY_STATES = [...US_STATES.filter((x) => x !== 'AK' && x !== 'HI'), 'DC'];
const RTTY_VE = ['NB', 'NS', 'QC', 'ON', 'MB', 'SK', 'AB', 'BC', 'NT', 'NL', 'LB', 'NU', 'YT', 'PE'];
/** Older spellings of the same Canadian areas, as some loggers and operators still send them. */
const VE_ALIAS: Record<string, string> = { NWT: 'NT', NF: 'NL', VO1: 'NL', VO2: 'LB', PEI: 'PE', NFL: 'NL', LAB: 'LB' };
const veArea = (l: string) => VE_ALIAS[l] ?? l;
const grid4 = (g: string | undefined) => up(g).slice(0, 4);

const f = (key: string, label: string, kind: FieldKind): Field => ({ key, label, kind });
const RST = f('rst', 'RST', 'rst');
const up = (s: string | undefined) => (s ?? '').trim().toUpperCase();
const byFam = (cw: number, ph: number, dg = cw) => (q: Q) => (q.fam === 'CW' ? cw : q.fam === 'PH' ? ph : dg);

/** CQ WPX prefix: the call (portable prefix first) up to and including its last digit; no digit adds 0. */
export function wpxPrefix(call: string): string {
  const parts = up(call).split('/').filter(Boolean);
  const drop = new Set(['P', 'M', 'MM', 'AM', 'QRP', 'A']);
  const rest = parts.filter((p) => !drop.has(p));
  // The home call has the shape of a callsign (prefix, digit, suffix letters); of two such parts the longer one.
  const callLike = (p: string) => /^[A-Z0-9]{1,3}\d[A-Z]+$/.test(p) && /[A-Z]$/.test(p);
  const homes = rest.filter(callLike);
  let base = (homes.length ? homes : rest).reduce((a, b) => (b.length > a.length ? b : a), '');
  // a two-part call where both look like calls (VP2E/W1XX): the part after the slash is the home call
  if (homes.length > 1 && rest.length === 2 && homes[0]!.length === homes[1]!.length) base = rest[1]!;
  const pre = rest.find((p) => p !== base && p.length <= 4 && !/^\d$/.test(p));
  const area = rest.find((p) => /^\d$/.test(p));
  if (pre) base = pre;
  const m = base.match(/^(.*\d)/);
  // a prefix ending in letters after its digit (4X, VP2E) counts as itself up to the digit, never a lone digit
  let px = m ? (/^\d+$/.test(m[1]!) ? `${base}0` : m[1]!) : `${base.slice(0, 2)}0`;
  if (area && !pre) px = px.replace(/\d+$/, area);
  return px;
}

const sameCont = (q: Q, me: Station) => !!q.them.cont && q.them.cont === me.cont;
const sameCountry = (q: Q, me: Station) => q.them.dxcc !== undefined && q.them.dxcc === me.dxcc;

export const CONTESTS: ContestDef[] = [
  {
    // https://www.arrl.org/field-day: "No Field Day activity is permitted on the 60-, 30-, 17- or 12- Meter HF Bands."
    id: 'ARRL-FD', name: 'ARRL Field Day', cabrillo: 'ARRL-FD', match: /^ARRL Field Day/i, bands: [...FD_BANDS], fams: ['CW', 'PH', 'DG'],
    sent: [f('class', 'Class', 'class'), f('section', 'Section', 'section')], rcvd: [f('class', 'Class', 'class'), f('section', 'Section', 'section')],
    dupe: 'band-mode', points: byFam(2, 1), note: 'Power multiplier and bonus points are added on the sponsor\'s summary sheet.',
  },
  {
    // https://winterfieldday.org/downloads/2026-rules-v3.pdf: "All Amateur bands may be used except 12, 17, 30, and
    // 60 meters." "All modes, except WSJT modes, may be used." "Phone contacts count as one point each, and all CW
    // and digital modes count as two points each."
    id: 'WFD', name: 'Winter Field Day', cabrillo: 'WFD', match: /Winter Field Day/i, bands: [...FD_BANDS], fams: ['CW', 'PH', 'DG'],
    sent: [f('class', 'Class', 'class'), f('section', 'Section', 'section')], rcvd: [f('class', 'Class', 'class'), f('section', 'Section', 'section')],
    dupe: 'band-mode', points: byFam(2, 1), noModes: ['FT8', 'FT4'], note: 'Objectives and power multiplier go on the summary sheet. No WSJT modes (FT8, FT4).',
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
    id: 'ARRL-DX', name: 'ARRL International DX (W/VE side)', cabrillo: 'ARRL-DX-CW', match: /^ARRL Inter(national|\.)? DX\b/i, bands: HF, fams: ['CW', 'PH'],
    sent: [RST, f('loc', 'State', 'state')], rcvd: [RST, f('power', 'Power', 'power')],
    // https://contests.arrl.org/ContestRules/DX-Rules.pdf 5.1 "Each contact counts for three (3) points." 5.2.2 "W/VE
    // stations count DXCC entities (except USA and Canada)", per band; 2.3 KH6 and KL7 participate as DX stations.
    dupe: 'band', points: (q) => (q.them.dxcc !== undefined && W_VE.has(q.them.dxcc) ? 0 : 3),
    mults: (q) => (q.them.dxcc !== undefined && !W_VE.has(q.them.dxcc) ? [`${q.band}:${q.them.dxcc}`] : []), multName: 'DXCC per band',
    note: 'W/VE stations work DX only (KH6 and KL7 are DX).',
  },
  {
    // https://www.cqwwrtty.com/rules.htm: "Stations in the continental USA and Canada also send QTH (e.g., 599 05 MA)."
    // Points 3 different continents, 2 same continent different countries, 1 same country. Multipliers per band:
    // CQ zones, countries, "each continental US state (48), The District of Columbia and each Canadian call area
    // (14)"; KL7 and KH6 count as countries only. Five bands, 80 to 10 m. Cabrillo CONTEST: CQ-WW-RTTY.
    id: 'CQ-WW-RTTY', name: 'CQ WW RTTY DX', cabrillo: 'CQ-WW-RTTY', match: /^CQ (WW|World[- ]?Wide) (DX Contest, )?RTTY(?! WPX)/i, bands: ['80M', '40M', '20M', '15M', '10M'], fams: ['DG'],
    sent: [RST, f('zone', 'CQ zone', 'cqzone'), { ...f('loc', 'State / prov (W/VE)', 'loc'), optional: true, blank: 'DX' }],
    rcvd: [RST, f('zone', 'CQ zone', 'cqzone'), { ...f('loc', 'State / prov (W/VE)', 'loc'), optional: true, blank: 'DX' }],
    dupe: 'band',
    points: (q, me) => (sameCountry(q, me) ? 1 : sameCont(q, me) ? 2 : 3),
    mults: (q) => {
      const l = q.them.dxcc === 1 ? veArea(up(q.rcvd.loc)) : up(q.rcvd.loc);
      const qth = (q.them.dxcc === 291 && RTTY_STATES.includes(l)) || (q.them.dxcc === 1 && RTTY_VE.includes(l)) ? `${q.band}:S${l}` : '';
      return [q.rcvd.zone || q.them.cqz ? `${q.band}:Z${Number(q.rcvd.zone || q.them.cqz)}` : '', q.them.dxcc !== undefined ? `${q.band}:C${q.them.dxcc}` : '', qth].filter(Boolean);
    },
    multName: 'Zones, countries, W/VE areas per band',
  },
  {
    id: 'CQ-WW', name: 'CQ World Wide DX', cabrillo: 'CQ-WW-CW', match: /^CQ (WW|World[- ]?Wide)\b(?!.*(VHF|RTTY|WPX))/i, bands: HF, fams: ['CW', 'PH'],
    sent: [RST, f('zone', 'CQ zone', 'cqzone')], rcvd: [RST, f('zone', 'CQ zone', 'cqzone')],
    dupe: 'band',
    points: (q, me) => (sameCountry(q, me) ? 0 : !sameCont(q, me) ? 3 : me.cont === 'NA' ? 2 : 1),
    mults: (q) => [q.rcvd.zone || q.them.cqz ? `${q.band}:Z${Number(q.rcvd.zone || q.them.cqz)}` : '', q.them.dxcc !== undefined ? `${q.band}:C${q.them.dxcc}` : ''].filter(Boolean),
    multName: 'Zones and countries per band',
  },
  {
    id: 'CQ-WPX', name: 'CQ WPX', cabrillo: 'CQ-WPX-CW', match: /^CQ (WW )?(RTTY )?WPX/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('nr', 'Nr', 'serial')], rcvd: [RST, f('nr', 'Nr', 'serial')],
    dupe: 'band',
    // CQ WPX RTTY (cqwpxrtty.com) has no North American exception and doubles same-country QSOs on 80 and 40 m too.
    points: (q, me) => {
      const low = ['160M', '80M', '40M'].includes(q.band) ? 2 : 1;
      if (q.fam === 'DG') return (sameCont(q, me) ? 1 : 3) * low;
      if (!sameCont(q, me)) return 3 * low;
      if (!sameCountry(q, me)) return (me.cont === 'NA' ? 2 : 1) * low;
      return 1;
    },
    mults: (q) => [`P:${wpxPrefix(q.call)}`], multName: 'Prefixes',
  },
  {
    id: 'NAQP', name: 'North American QSO Party', cabrillo: 'NAQP-CW', match: /^(North American QSO Party|NAQP)/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [f('name', 'Name', 'name'), f('loc', 'State', 'loc')], rcvd: [f('name', 'Name', 'name'), f('loc', 'State / prov / DX', 'loc')],
    // https://ncjweb.com/NAQP-Rules.pdf 11: "Multipliers are all 50 US states, including Alaska and Hawaii, the District
    // of Columbia (DC), the 13 Canadian provinces/territories ... and other North American entities" per band, and
    // "Non-North American countries ... do not count as multipliers but may be worked for QSO credit". Rule 3: North
    // America is the DXCC list "with the addition of Hawaii".
    dupe: 'band', points: () => 1,
    mults: (q) => {
      const na = q.them.cont === 'NA' || q.them.dxcc === 110;
      if (!na) return [];
      const l = up(q.rcvd.loc);
      if (l && l !== 'DX') return [`${q.band}:${l}`];
      if (q.them.dxcc === 6) return [`${q.band}:AK`];
      if (q.them.dxcc === 110) return [`${q.band}:HI`];
      return q.them.dxcc !== undefined && !NAQP_HOME.has(q.them.dxcc) ? [`${q.band}:DX${q.them.dxcc}`] : [];
    },
    multName: 'States, provinces, NA countries per band',
  },
  {
    // https://contests.arrl.org/ContestRules/JanJunSep-VHF-Rules.pdf 2.2 "Stations may be contacted for contest credit
    // once per band from any specific grid square." 2.2.1 rovers "may be contacted from more than one grid square".
    // The Cabrillo name follows the month (ARRL-VHF-JAN, -JUN, -SEP; see cabrilloName).
    id: 'ARRL-VHF', name: 'ARRL VHF (January, June, September)', cabrillo: 'ARRL-VHF-JUN', match: /^ARRL (January|June|September) VHF/i, bands: VHF, fams: ['CW', 'PH', 'DG'],
    sent: [f('grid', 'Grid', 'grid')], rcvd: [f('grid', 'Grid', 'grid')],
    dupe: 'band', dupeExtra: (sent, rcvd) => [grid4(sent.grid), grid4(rcvd.grid)], // Rules 5.1/5.2: 902 and 1296 MHz count 4 in January and 3 in June/September; 2.3 GHz and up 8 and 4.
    points: (q) => {
      const jan = new Date(q.ts ?? Date.now()).getUTCMonth() === 0;
      return ['6M', '2M'].includes(q.band) ? 1 : ['1.25M', '70CM'].includes(q.band) ? 2 : ['33CM', '23CM'].includes(q.band) ? (jan ? 4 : 3) : (jan ? 8 : 4);
    },
    mults: (q) => { const g = up(q.rcvd.grid).slice(0, 4); return /^[A-R]{2}\d{2}$/.test(g) ? [`${q.band}:${g}`] : []; }, multName: 'Grids per band',
  },
  {
    id: 'CQ-VHF', name: 'CQ World Wide VHF', cabrillo: 'CQ-VHF', match: /^CQ (WW|World[- ]?Wide) VHF/i, bands: ['6M', '2M'], fams: ['CW', 'PH', 'DG'],
    sent: [f('grid', 'Grid', 'grid')], rcvd: [f('grid', 'Grid', 'grid')],
    // https://cqww-vhf.com/rules/2026_cq_ww_vhf_rules.pdf: one point on 50 MHz, two on 144 MHz; a rover "becomes a new
    // QSO to the stations working him or her when that rover changes grid locator" (2012 wording), so either end's
    // grid is in the dupe key.
    dupe: 'band', dupeExtra: (sent, rcvd) => [grid4(sent.grid), grid4(rcvd.grid)], points: (q) => (q.band === '2M' ? 2 : 1),
    mults: (q) => { const g = up(q.rcvd.grid).slice(0, 4); return /^[A-R]{2}\d{2}$/.test(g) ? [`${q.band}:${g}`] : []; }, multName: 'Grids per band',
  },
  {
    id: 'QSO-PARTY', name: 'State QSO party (outside the state)', cabrillo: 'QSO-PARTY', match: /QSO Party/i, bands: [...HF_ALL, '30M', '17M', '12M'], fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('loc', 'State', 'loc')], rcvd: [RST, f('county', 'County', 'county')],
    // a mobile in the party state that moves to a new county is a new QSO
    dupe: 'band-mode', dupeExtra: (_sent, rcvd) => [up(rcvd.county)], points: byFam(2, 1), mults: (q) => (q.rcvd.county ? [up(q.rcvd.county)] : []), multName: 'Counties',
    note: 'Set the Cabrillo contest name to the sponsor\'s (a state abbreviation plus QSO-PARTY, like OH-QSO-PARTY; the main log then writes CNTY as "OH,County").',
  },
  {
    id: 'IARU-HF', name: 'IARU HF Championship', cabrillo: 'IARU-HF', match: /^IARU HF/i, bands: HF, fams: ['CW', 'PH'],
    sent: [RST, f('zone', 'ITU zone', 'ituzone')], rcvd: [RST, f('zone', 'ITU zone / HQ', 'ituzone')],
    dupe: 'band-mode',
    // https://contests.arrl.org/ContestRules/IARU-HF-Rules.pdf 5.1: own ITU zone 1 point; "Contacts with an IARU HQ or
    // IARU official station count one (1) point"; same zone other continent 1; same continent other zone 3; else 5.
    // HQ stations send their society (ARRL, DARC), officials AC, R1, R2, R3: anything not a number.
    points: (q, me) => {
      const raw = up(q.rcvd.zone);
      if (raw && !/^\d+$/.test(raw)) return 1;
      const z = Number(raw || q.them.ituz);
      return z && z === me.ituz ? 1 : sameCont(q, me) ? 3 : 5;
    },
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
export function cabrilloName(d: ContestDef, fam: Fam | 'MIXED', custom?: string, when: Date = new Date()): string {
  if (custom) return custom;
  if (d.id === 'ARRL-VHF') { const m = when.getUTCMonth(); return `ARRL-VHF-${m <= 2 ? 'JAN' : m <= 7 ? 'JUN' : 'SEP'}`; }
  const m = fam === 'PH' ? 'SSB' : fam === 'DG' ? 'RTTY' : 'CW';
  if (d.id === 'ARRL-SS') return `ARRL-SS-${fam === 'PH' ? 'SSB' : 'CW'}`;
  if (d.id === 'ARRL-DX') return `ARRL-DX-${fam === 'PH' ? 'SSB' : 'CW'}`;
  if (d.id === 'CQ-WW' || d.id === 'CQ-WPX') return `${d.cabrillo.replace(/-CW$/, '')}-${m}`;
  if (d.id === 'NAQP') return `NAQP-${m}`;
  return d.cabrillo;
}

/** The mode a calendar title names ("..., SSB", "RTTY", "Digital"), or undefined when it names none or several. */
export function famForTitle(title: string): Fam | undefined {
  const t = title.toUpperCase();
  const hits = new Set<Fam>();
  if (/\bCW\b/.test(t)) hits.add('CW');
  if (/\b(SSB|PHONE)\b/.test(t)) hits.add('PH');
  if (/\b(RTTY|DIGITAL|DIGI|FT8|FT4)\b/.test(t)) hits.add('DG');
  return hits.size === 1 ? [...hits][0] : undefined;
}

/** Every CONTEST name cabrilloName can give a definition: a session whose name is one of these follows its QSOs. */
export function autoNames(d: ContestDef): Set<string> {
  const out = new Set<string>([d.cabrillo]);
  for (const fam of ['CW', 'PH', 'DG', 'MIXED'] as const) for (const m of [0, 5, 8]) out.add(cabrilloName(d, fam, undefined, new Date(Date.UTC(2026, m, 15))));
  return out;
}

/** A Cabrillo CONTEST value: A-Z, 0-9 and hyphen, at most 32 characters (WWROF Cabrillo v3 header). */
export const CABRILLO_NAME = /^[A-Z0-9-]{1,32}$/;

/** ARRL sections for states that are one section each (the others, CA, FL, MA, NJ, NY, PA, TX, WA, need the operator's). */
export function sectionOfState(state: string | undefined): string | undefined {
  const s = (state ?? '').trim().toUpperCase();
  return SECTIONS.includes(s) && US_STATES.includes(s) ? s : undefined;
}

/**
 * A rough CQ and ITU zone for a US or Canadian call from its call area, shown as a hint only: the real zone follows
 * the state or province, which the call does not tell (a W6 may live in Ohio).
 */
export function zoneHint(call: string, dxcc: number | undefined): { cqz: number; ituz: number } | undefined {
  const c = up(call).split('/').find((p) => /\d/.test(p) && /[A-Z]/.test(p)) ?? up(call);
  const digit = c.match(/\d/)?.[0];
  if (dxcc === 291 && digit) {
    const t: Record<string, [number, number]> = { '1': [5, 8], '2': [5, 8], '3': [5, 8], '4': [5, 8], '5': [4, 7], '6': [3, 6], '7': [3, 6], '8': [4, 8], '9': [4, 8], '0': [4, 7] };
    const z = t[digit]; return z && { cqz: z[0], ituz: z[1] };
  }
  if (dxcc === 1) {
    const p = c.slice(0, 3);
    const t: Record<string, [number, number]> = { VE1: [5, 9], VA1: [5, 9], VE9: [5, 9], VY2: [5, 9], VO1: [5, 9], VO2: [2, 9], VE2: [2, 4], VA2: [2, 4], VE3: [4, 4], VA3: [4, 4],
      VE4: [4, 3], VA4: [4, 3], VE5: [4, 3], VA5: [4, 3], VE6: [4, 2], VA6: [4, 2], VE7: [3, 2], VA7: [3, 2], VE8: [1, 4], VY1: [1, 2], VY0: [2, 4] };
    const z = t[p]; return z && { cqz: z[0], ituz: z[1] };
  }
  return undefined;
}
