// Contest rules: what is sent and received, what counts as a dupe, how many points a QSO is worth and which
// multipliers it adds. Score = sum of points x number of distinct multipliers (or the points when there are none).
// Rules are the public ones from each sponsor, simplified where a log checker would sort out the edge cases
// (power multipliers, bonus points); the claimed score says so.

import { gridToLatLon, pathTo } from '../../geo.js';

export type Fam = 'CW' | 'PH' | 'DG';
export type FieldKind = 'rst' | 'serial' | 'text' | 'section' | 'state' | 'loc' | 'cqzone' | 'ituzone' | 'grid' | 'class' | 'name' | 'power' | 'county' | 'check' | 'prec' | 'member';
export interface Field {
  key: string; label: string; kind: FieldKind;
  /** May be left empty (a DX station sends no state); Cabrillo writes `blank` for it. */
  optional?: boolean; blank?: string;
}

/** What the rules need to know about the two stations (from the DXCC resolver and the session). */
export interface Station { call: string; dxcc?: number; cont?: string; cqz?: number; ituz?: number; /** For contests scored by distance. */ grid?: string }
export interface Q { call: string; band: string; fam: Fam; rcvd: Record<string, string>; them: Station; /** QSO time, ISO; now when absent. */ ts?: string; /** kHz */ freq?: number | null }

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
  /** The only digital modes that count, when not all of them do (CQ WPX: RTTY). */
  digital?: string[];
  /** What is wrong with the exchange under these rules, beyond its shape (a state that is not one). Warned about, never refused. */
  check?: (q: Q) => string[];
  /** An optional field this station should have sent after all (a US station its state), as its label. */
  need?: (q: Q) => string | undefined;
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
/** State or province tables as sent: the 50 states and DC, and the Canadian areas with Labrador apart (ARRL's list). */
const US_LOC = new Set([...US_STATES, 'DC']);
/** The 32 Mexican multipliers of the ARRL 10-Meter Contest (https://contests.arrl.org/contestmultipliers.php?a=xe). */
export const XE_STATES = ['AGS', 'BAC', 'BCS', 'CAM', 'CHI', 'CHH', 'CMX', 'COA', 'COL', 'DGO', 'EMX', 'GTO', 'GRO', 'HGO', 'JAL', 'MIC', 'MOR', 'NAY', 'NLE', 'OAX', 'PUE',
  'QRO', 'QUI', 'SLP', 'SIN', 'SON', 'TAB', 'TAM', 'TLX', 'VER', 'YUC', 'ZAC'];
const SECTION_SET = new Set(SECTIONS);
/** Section names operators still send that the current list spells otherwise. */
const SECTION_ALIAS: Record<string, string> = { NT: 'TER', PQ: 'QC', GTA: 'GH' };
const section = (x: string | undefined) => { const v = up(x); return SECTION_ALIAS[v] || v; };
const isMM = (call: string) => /\/MM$/.test(up(call));

/** US state (DC too) or Canadian area of a W or VE station, spelled the sponsors' way; undefined when it is neither. */
function wveLoc(them: Station, l: string): string | undefined {
  if (them.dxcc === 1) return RTTY_VE.includes(veArea(l)) ? veArea(l) : undefined;
  return (them.dxcc === 291 || them.dxcc === 6 || them.dxcc === 110) && US_LOC.has(l) ? l : undefined;
}
const wveWrong = (q: Q, l: string) => (l && (q.them.dxcc === 291 || q.them.dxcc === 1) && !wveLoc(q.them, l)
  ? [`${l} is not a ${q.them.dxcc === 1 ? 'Canadian province' : 'US state'}`] : []);
/** The ARRL 10-Meter multiplier of a QSO (rules 4 and 5.2): state, province, Mexican state, ITU region or DXCC entity. */
function tenMult(q: Q): { key?: string; problem?: string } {
  const l = up(q.rcvd.loc), d = q.them.dxcc;
  if (isMM(q.call)) {
    const r = /^(?:ITU|REGION|R)?([123])$/.exec(l.replace(/\s/g, ''))?.[1];
    return r ? { key: `ITU${r}` } : { problem: l ? `a maritime mobile station sends its ITU region (1, 2 or 3), not ${l}` : undefined };
  }
  if (d === 6 || d === 110) { const st = d === 6 ? 'AK' : 'HI'; return { key: US_LOC.has(l) ? l : st, problem: l && l !== st ? `this call is in ${st}, but the exchange is ${l}` : undefined }; }
  if (d === 291 || d === 1) return { key: wveLoc(q.them, l), problem: wveWrong(q, l)[0] };
  if (d === 50) { const x = l === 'DF' ? 'CMX' : l; return XE_STATES.includes(x) ? { key: x } : { problem: l ? `${l} is not a Mexican state on the ARRL list (JAL, CMX, NLE ...)` : undefined }; }
  return { key: d ? `DX${d}` : undefined, problem: !d ? 'the country of this call is not known, so it adds no multiplier' : l && !/^\d+$/.test(l) ? `a DX station sends a serial number, not ${l}` : undefined };
}
/** ARRL 160 m: every US possession is W/VE (rule 2.1.1), by DXCC entity. */
const US_AREA_DXCC = new Set([291, 1, 6, 110, 202, 285, 43, 103, 9, 20, 123, 134, 138, 166, 174, 182, 197, 297, 515]);
/** Kilometres between the centres of two 4-character squares; null without both. */
function gridKm(a: string | undefined, b: string | undefined): number | null {
  const x = gridToLatLon(grid4(a)), y = gridToLatLon(grid4(b));
  return x && y ? pathTo(x, y).km : null;
}
const grid4 = (g: string | undefined) => up(g).slice(0, 4);

const up = (s: string | undefined) => (s ?? '').trim().toUpperCase();
const f = (key: string, label: string, kind: FieldKind): Field => ({ key, label, kind });
const RST = f('rst', 'RST', 'rst');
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

const zoneOf = (z: string | number | undefined, max: number) => Number.isInteger(Number(z)) && Number(z) >= 1 && Number(z) <= max;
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
    dupe: 'once', points: () => 2, mults: (q) => (SECTION_SET.has(section(q.rcvd.section)) ? [section(q.rcvd.section)] : []), multList: SECTIONS, multName: 'Sections',
  },
  {
    id: 'ARRL-10', name: 'ARRL 10-Meter', cabrillo: 'ARRL-10', match: /^ARRL 10-Meter/i, bands: ['10M'], fams: ['CW', 'PH'],
    sent: [RST, f('loc', 'State', 'loc')], rcvd: [RST, f('loc', 'State / serial', 'loc')],
    dupe: 'mode', points: byFam(4, 2),
    // https://contests.arrl.org/ContestRules/10M-Rules.pdf 5.2 (version 1.3b): per mode, the 50 states and DC, Canadian
    // provinces and Labrador, Mexican states, DXCC entities, and ITU regions (maritime mobile). 6.2: CW below 28.3 MHz.
    mults: (q) => { const k = tenMult(q).key; return k ? [`${q.fam}:${k}`] : []; },
    check: (q) => [tenMult(q).problem, q.fam === 'CW' && (q.freq ?? 0) >= 28_300 ? 'CW counts only below 28.3 MHz (rule 6.2)' : undefined].filter((x): x is string => !!x),
    multName: 'States, provinces, Mexican states, DXCC per mode',
    note: 'Operate at most 36 of the 48 hours; breaks of 30 minutes or more count as off. The log is due 7 days after the contest.',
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
      return [zoneOf(q.rcvd.zone || q.them.cqz, 40) ? `${q.band}:Z${Number(q.rcvd.zone || q.them.cqz)}` : '', q.them.dxcc !== undefined ? `${q.band}:C${q.them.dxcc}` : '', qth].filter(Boolean);
    },
    digital: ['RTTY'], check: (q) => wveWrong(q, up(q.rcvd.loc)), need: (q) => ((q.them.dxcc === 291 || q.them.dxcc === 1) && !up(q.rcvd.loc) ? 'State / prov' : undefined),
    multName: 'Zones, countries, W/VE areas per band',
  },
  {
    id: 'CQ-WW', name: 'CQ World Wide DX', cabrillo: 'CQ-WW-CW', match: /^CQ (WW|World[- ]?Wide)\b(?!.*(VHF|RTTY|WPX))/i, bands: HF, fams: ['CW', 'PH'],
    sent: [RST, f('zone', 'CQ zone', 'cqzone')], rcvd: [RST, f('zone', 'CQ zone', 'cqzone')],
    dupe: 'band',
    points: (q, me) => (sameCountry(q, me) ? 0 : !sameCont(q, me) ? 3 : me.cont === 'NA' ? 2 : 1),
    mults: (q) => [zoneOf(q.rcvd.zone || q.them.cqz, 40) ? `${q.band}:Z${Number(q.rcvd.zone || q.them.cqz)}` : '', q.them.dxcc !== undefined ? `${q.band}:C${q.them.dxcc}` : ''].filter(Boolean),
    multName: 'Zones and countries per band',
  },
  {
    id: 'CQ-WPX', name: 'CQ WPX', cabrillo: 'CQ-WPX-CW', match: /^CQ (WW )?(RTTY )?WPX/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('nr', 'Nr', 'serial')], rcvd: [RST, f('nr', 'Nr', 'serial')],
    dupe: 'band',
    // https://cqwpxrtty.com/rules.htm V.B: other continent 3 (6 on 7 and 3.5 MHz), same continent other country 2 (4),
    // same country 1 (2); five bands, no 160 m. CW and SSB (https://cqwpx.com/rules.htm V.B): 3 / 1 (2 inside North America) / 1.
    points: (q, me) => {
      const low = ['160M', '80M', '40M'].includes(q.band) ? 2 : 1;
      if (q.fam === 'DG') return q.band === '160M' ? 0 : (sameCountry(q, me) ? 1 : sameCont(q, me) ? 2 : 3) * low;
      if (!sameCont(q, me)) return 3 * low;
      if (!sameCountry(q, me)) return (me.cont === 'NA' ? 2 : 1) * low;
      return 1;
    },
    mults: (q) => [`P:${wpxPrefix(q.call)}`], multName: 'Prefixes', digital: ['RTTY'],
  },
  {
    id: 'NAQP', name: 'North American QSO Party', cabrillo: 'NAQP-CW', match: /^(North American QSO Party|NAQP)/i, bands: HF, fams: ['CW', 'PH', 'DG'],
    sent: [f('name', 'Name', 'name'), f('loc', 'State', 'loc')], rcvd: [f('name', 'Name', 'name'), f('loc', 'State / prov / DX', 'loc')],
    // https://ncjweb.com/NAQP-Rules.pdf 11: "Multipliers are all 50 US states, including Alaska and Hawaii, the District
    // of Columbia (DC), the 13 Canadian provinces/territories ... and other North American entities" per band, and
    // "Non-North American countries ... do not count as multipliers but may be worked for QSO credit". Rule 3: North
    // America is the DXCC list "with the addition of Hawaii".
    // rule 8: no 160 m in the RTTY party
    dupe: 'band', points: (q) => (q.fam === 'DG' && q.band === '160M' ? 0 : 1),
    mults: (q) => {
      if (q.fam === 'DG' && q.band === '160M') return [];
      const na = q.them.cont === 'NA' || q.them.dxcc === 110;
      if (!na) return [];
      const l = up(q.rcvd.loc);
      if (NAQP_HOME.has(q.them.dxcc ?? 0)) { const x = wveLoc(q.them, l); if (x) return [`${q.band}:${x === 'LB' ? 'NL' : x}`]; }
      if (q.them.dxcc === 6) return [`${q.band}:AK`];
      if (q.them.dxcc === 110) return [`${q.band}:HI`];
      return q.them.dxcc !== undefined && !NAQP_HOME.has(q.them.dxcc) ? [`${q.band}:DX${q.them.dxcc}`] : [];
    },
    digital: ['RTTY'], check: (q) => wveWrong(q, up(q.rcvd.loc)),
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
    mults: (q) => { const z = up(q.rcvd.zone) || (q.them.ituz ? String(q.them.ituz) : ''); return !z ? [] : /^\d+$/.test(z) ? (zoneOf(z, 90) ? [`${q.band}:${Number(z)}`] : []) : [`${q.band}:${z}`]; },
    multName: 'ITU zones and HQ stations per band',
  },
  {
    id: 'CWT', name: 'CWops Test (CWT)', cabrillo: 'CWOPS-CWT', match: /^CWops Test/i, bands: HF, fams: ['CW'],
    sent: [f('name', 'Name', 'name'), f('member', 'Nr / state', 'member')], rcvd: [f('name', 'Name', 'name'), f('member', 'Nr / state', 'member')],
    dupe: 'band', points: () => 1, mults: (q) => [`C:${up(q.call)}`], multName: 'Calls',
  },
  {
    // https://contests.arrl.org/ContestRules/160M-Rules.pdf: CW only; W/VE (every US possession too, rule 2.1.1) 2
    // points, DX 5; multipliers ARRL/RAC sections and DXCC entities. DX stations send a report only.
    id: 'ARRL-160', name: 'ARRL 160-Meter (W/VE side)', cabrillo: 'ARRL-160', match: /^ARRL 160-Meter/i, bands: ['160M'], fams: ['CW'],
    sent: [RST, f('section', 'Section', 'section')], rcvd: [RST, { ...f('section', 'Section (W/VE)', 'section'), optional: true, blank: 'DX' }],
    dupe: 'once', points: (q) => (US_AREA_DXCC.has(q.them.dxcc ?? 0) ? 2 : 5),
    mults: (q) => { const x = section(q.rcvd.section); return isMM(q.call) ? [] : US_AREA_DXCC.has(q.them.dxcc ?? 0) ? (SECTION_SET.has(x) ? [`S:${x}`] : []) : q.them.dxcc ? [`C:DX${q.them.dxcc}`] : []; },
    need: (q) => (US_AREA_DXCC.has(q.them.dxcc ?? 0) && !up(q.rcvd.section) ? 'Section' : undefined), multName: 'Sections and DXCC',
  },
  {
    // https://contests.arrl.org/ContestRules/RTTY-RU-Rules.pdf: RTTY only, 80 to 10 m, 1 point, once per band;
    // multipliers once: states and DC, provinces and Labrador, DXCC except USA and Canada (KH6 and KL7 are DXCC).
    id: 'ARRL-RTTY', name: 'ARRL RTTY Roundup', cabrillo: 'ARRL-RTTY', match: /^ARRL RTTY Roundup/i, bands: ['80M', '40M', '20M', '15M', '10M'], fams: ['DG'], digital: ['RTTY'],
    sent: [RST, f('loc', 'State', 'loc')], rcvd: [RST, f('loc', 'State / serial', 'loc')],
    dupe: 'band', points: () => 1,
    mults: (q) => { const d = q.them.dxcc; if (d !== 291 && d !== 1) return d ? [`C:DX${d}`] : []; const x = wveLoc(q.them, up(q.rcvd.loc)); return x ? [x === 'AK' ? 'C:DX6' : x === 'HI' ? 'C:DX110' : `S:${x}`] : []; },
    check: (q) => wveWrong(q, up(q.rcvd.loc)), multName: 'States, provinces, DXCC',
  },
  {
    // https://contests.arrl.org/ContestRules/Digital-Rules.pdf: any digital mode but RTTY, 160 to 6 m, once per band;
    // 1 point plus 1 for each 500 km between the 4-character squares, rounded up (at least 1). No multipliers.
    id: 'ARRL-DIGI', name: 'ARRL International Digital', cabrillo: 'ARRL-DIGI', match: /^ARRL Inter(national|\.)? Digital/i, bands: [...HF, '6M'], fams: ['DG'], noModes: ['RTTY'],
    sent: [f('grid', 'Grid', 'grid')], rcvd: [f('grid', 'Grid', 'grid')],
    dupe: 'band', points: (q, me) => { const km = gridKm(me.grid, q.rcvd.grid); return km === null ? 0 : 1 + Math.max(1, Math.ceil(km / 500)); },
    note: 'Points come from the distance between the 4-character squares.',
  },
  {
    // https://www.cq160.com/rules.htm IV to VI: own country 2, same continent 5, other continent 10, maritime mobile 5
    // with no multiplier; multipliers the 48 states and DC, 14 Canadian areas, DXCC and WAE countries.
    id: 'CQ-160', name: 'CQ 160-Meter', cabrillo: 'CQ-160-CW', match: /^CQ 160-?Meter/i, bands: ['160M'], fams: ['CW', 'PH'],
    sent: [RST, f('loc', 'State', 'loc')], rcvd: [RST, f('loc', 'State / CQ zone', 'loc')],
    dupe: 'once', points: (q, me) => (isMM(q.call) ? 5 : sameCountry(q, me) ? 2 : sameCont(q, me) ? 5 : 10),
    mults: (q) => { const d = q.them.dxcc; if (isMM(q.call)) return []; if (d !== 291 && d !== 1) return d ? [`C:DX${d}`] : []; const x = wveLoc(q.them, up(q.rcvd.loc)); return x && x !== 'AK' && x !== 'HI' ? [`S:${x}`] : []; },
    check: (q) => { const l = up(q.rcvd.loc), d = q.them.dxcc; return d === 291 || d === 1 || isMM(q.call) ? wveWrong(q, l) : l && !zoneOf(l, 40) && d !== 6 && d !== 110 ? [`a DX station sends its CQ zone (1 to 40), not ${l}`] : []; },
    multName: 'States, provinces, countries', note: 'The WAE countries that are not DXCC entities (Sicily, Shetland and so on) are not counted apart here; the sponsor does.',
  },
  {
    // https://www.kkn.net/stew/stew_rules.html: 160 m CW, one point plus one per 500 km between the squares ("1750
    // kilometers away will count for 4 QSO points"), no multipliers; the sponsor multiplies for low power and QRP.
    id: 'STEW-PERRY', name: 'Stew Perry Topband', cabrillo: 'STEW-PERRY', match: /^Stew Perry/i, bands: ['160M'], fams: ['CW'],
    sent: [f('grid', 'Grid', 'grid')], rcvd: [f('grid', 'Grid', 'grid')],
    dupe: 'once', points: (q, me) => { const km = gridKm(me.grid, q.rcvd.grid); return km === null ? 0 : 1 + Math.floor(km / 500); },
    note: 'Points come from the distance between the squares. The sponsor adds the low power and QRP bonuses (yours and theirs), which this score leaves out.',
  },
  {
    id: 'GENERIC', name: 'Any other contest', cabrillo: 'GENERIC', match: /$^/, bands: [...ALL_BANDS], fams: ['CW', 'PH', 'DG'],
    sent: [RST, f('exch', 'Exchange', 'text')], rcvd: [RST, f('exch', 'Exchange', 'text')],
    dupe: 'band-mode', points: () => 1,
    note: 'These rules are generic: one point a contact, no multipliers, and no check of the exchange, so the score shown is not this contest\'s score. Dupes are by band and mode. The log and the Cabrillo file hold what you type; set the Cabrillo contest name to the sponsor\'s.',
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
  if (d.id === 'CQ-160') return `CQ-160-${fam === 'PH' ? 'SSB' : 'CW'}`;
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

// ── What an entry checks ───────────────────────────────────────────────────────────────────────────────────────

const MODES: Record<Fam, string[]> = { CW: ['CW'], PH: ['USB', 'LSB', 'SSB', 'FM', 'AM'], DG: ['RTTY', 'FT8', 'FT4', 'PSK31', 'JS8', 'MFSK'] };
/** The modes that count in a contest. */
export const modesOf = (d: ContestDef): string[] => d.fams.flatMap((x) => MODES[x]).filter((m) => !d.noModes?.includes(m) && (!MODES.DG.includes(m) || !d.digital || d.digital.includes(m)));
const famName = (x: Fam) => (x === 'CW' ? 'CW' : x === 'PH' ? 'phone' : 'digital');
/** Why a mode does not count, or null when it does. */
export function modeProblem(d: ContestDef, mode: string, fam: Fam): string | null {
  if (!d.fams.includes(fam)) return `${mode} does not count in ${d.name}: ${d.fams.map(famName).join(' and ')} only`;
  if (d.noModes?.includes(mode)) return `${mode} does not count in ${d.name}`;
  if (fam === 'DG' && d.digital && !d.digital.includes(mode)) return `${mode} does not count in ${d.name}: ${d.digital.join(' and ')} only`;
  return null;
}

/** What looks wrong in a received exchange (what is filled in so far). Empty when all of it can be right. */
export function exchangeProblems(d: ContestDef, q: Q): string[] {
  const out: string[] = [];
  for (const fl of d.rcvd) {
    const v = up(q.rcvd[fl.key]);
    if (!v) continue;
    const bad = (ok: boolean, what: string) => { if (!ok) out.push(`${v} is not ${what}`); };
    if (fl.kind === 'serial') bad(/^\d+$/.test(v), 'a serial number');
    if (fl.kind === 'section') bad(SECTION_SET.has(section(v)) || (/FD$/.test(d.id) && /^(DX|MX)$/.test(v)), 'an ARRL or RAC section');
    if (fl.kind === 'cqzone') bad(zoneOf(v, 40), 'a CQ zone (1 to 40)');
    if (fl.kind === 'ituzone') bad(/^\d+$/.test(v) ? zoneOf(v, 90) : /^[A-Z][A-Z0-9]+$/.test(v), 'an ITU zone (1 to 90) or a headquarters station');
    if (fl.kind === 'grid') bad(/^[A-R]{2}\d{2}([A-X]{2})?$/.test(v), 'a grid square');
    if (fl.kind === 'prec') bad(/^[QABUMS]$/.test(v), 'a precedence (Q, A, B, U, M or S)');
    if (fl.kind === 'check') bad(/^\d{2}$/.test(v), 'a check (two digits, the year first licensed)');
    if (fl.kind === 'class') bad(d.id === 'WFD' ? /^\d{1,2}[HIOM]$/.test(v) : /^\d{1,3}[A-F]$/.test(v), `a class (${d.id === 'WFD' ? '1H, 2O' : '1D, 3A'})`);
  }
  return [...out, ...(d.check?.(q) ?? [])];
}
