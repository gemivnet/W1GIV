// Live spots: DX cluster (telnet), POTA activators (api.pota.app) and, optionally, the Reverse Beacon Network.
// Everything is kept in memory: a deduplicated ring of the last ~500 spots. Each spot is marked "needed" against the
// log at read time: a new DXCC entity, a new band for that entity, or a new grid on 6 m and up. A call never
// worked is reported separately (newCall), since on HF nearly every spot is one. Beacons and WSPR are never needed.
//
// Env: W1GIV_DXCLUSTER=host:port[,host:port...] (nodes tried in turn; default dxc.ve7cc.net:23, "off" to disable), W1GIV_RBN=1 (telnet.reversebeacon.net:7000),
// W1GIV_POTA=0 to stop POTA polling. The cluster and RBN logins use the first live station's callsign.
// W1GIV_RBN_ADDR (host:port) and W1GIV_POTA_URL point the other two elsewhere (tests).
// With the Rust server's unit `spots` (W1GIV_RUST_OWNS) none of the three is opened here: see followRust.
import { recordRbn } from './perf.js';
import { liveStation } from '../stations.js';
import { rustInternal, rustOwns } from '../owns.js';
import { Socket } from 'node:net';
import { Reply, type Feature } from './types.js';
import type { Config } from '../config.js';
import type { Log } from '../db.js';
import { bandFromFreq, modeGroup } from '../qso.js';
import { inTx } from '../dbsafe.js';
import { ctyFor, resolveCall, usCqZone } from './dxcc.js';
import { gridToLatLon, pathTo } from '../geo.js';
import { awardBehind, awardContacts, awardMissing, awards, awardScope, clock, lookupKey, noArrlCredit, stateOf, US_ENTITIES, viaOf, VUCC_GOAL, type AwardKind } from '../extras.js';
import { AwardNeeds, isNeeded, type SpotNeed } from './spots/needs.js';
import { FEED, readText, safeFetch, secretFetch, TooLarge } from '../net.js';

export type SpotSource = 'cluster' | 'rbn' | 'pota';
export type Needed = 'entity' | 'grid' | 'call' | 'band' | 'mode' | null;

export interface Spot {
  source: SpotSource;
  call: string;
  /** kHz */
  freq: number;
  band: string;
  mode: string;
  spotter: string;
  /** ISO time of the (latest) spot. */
  time: string;
  comment: string;
  entity?: string;
  /** POTA: park reference, name and location ("US-CT"). */
  park?: string;
  parkName?: string;
  location?: string;
  snr?: number;
  wpm?: number;
  /** How many times this call was spotted on this band by this source (RBN: skimmer reports in the last 15 min). */
  count: number;
}

// ─── Callsign regions ─────────────────────────────────────────────────────────────────────────────────────────────
// A compact prefix table: entity name and a rough centre, enough for the Entity column and RBN skimmer distance.
// Not a full cty.dat: odd prefixes and special-event calls fall back to the closest shorter match or nothing.
// Format: "regex prefixes|entity|lat|lon". Longest match wins; on a tie the earlier line wins.
const PREFIXES = `
[AKNW]H6 [AKNW]H7|Hawaii|20.8|-156.3
[AKNW]L7|Alaska|61.2|-149.9
[KNW]P4|Puerto Rico|18.2|-66.5
[KNW]P2|US Virgin Islands|18.3|-64.9
[AKNW]H2|Guam|13.4|144.8
[KNW][0-9] [KNW][A-Z][0-9] A[A-L][0-9]|United States|39|-98
V[AE][0-9] VO[12] VY[0-2]|Canada|50|-90
XE XF 4[A-C] 6[D-J]|Mexico|23|-102
T[IE]|Costa Rica|10|-84
YN H[67]|Nicaragua|12.9|-85.2
H[QR]|Honduras|15|-86.5
T[GD]|Guatemala|15.5|-90.3
YS HU|El Salvador|13.8|-88.9
H[OP] 3[EF] H[389]|Panama|8.5|-80
C[MO] T4|Cuba|21.5|-79
HI|Dominican Republic|19|-70.5
HH|Haiti|19|-72.4
6Y|Jamaica|18.1|-77.3
C6|Bahamas|24.5|-77.5
VP9|Bermuda|32.3|-64.8
J3|Grenada|12.1|-61.7
J6|Saint Lucia|13.9|-61
J7|Dominica|15.4|-61.4
J8|Saint Vincent|13.2|-61.2
8P|Barbados|13.2|-59.5
9[YZ]|Trinidad and Tobago|10.5|-61.3
PJ2|Curacao|12.2|-69
PJ4|Bonaire|12.2|-68.3
PJ7|Sint Maarten|18|-63.1
P4|Aruba|12.5|-70
FM|Martinique|14.6|-61
FG|Guadeloupe|16.2|-61.6
FS|Saint Martin|18.1|-63.1
V2|Antigua and Barbuda|17.1|-61.8
V4|Saint Kitts and Nevis|17.3|-62.7
VP2E|Anguilla|18.2|-63.1
VP2M|Montserrat|16.7|-62.2
VP2V|British Virgin Islands|18.4|-64.6
ZF|Cayman Islands|19.3|-81.3
V3|Belize|17.2|-88.7
H[JK] 5[JK]|Colombia|4.5|-74
Y[V-Y] 4M|Venezuela|7|-66
H[CD]|Ecuador|-1.5|-78
H[CD]8|Galapagos Islands|-0.7|-90.3
O[A-C] 4T|Peru|-10|-76
CP|Bolivia|-17|-65
C[A-E] X[QR] 3G|Chile|-33|-71
L[O-W] A[YZ] L[2-9]|Argentina|-34|-64
C[VX]|Uruguay|-33|-56
ZP|Paraguay|-23|-58
P[P-Y] Z[V-Z]|Brazil|-15|-48
8R|Guyana|6.8|-58.2
PZ|Suriname|5.8|-55.2
FY|French Guiana|4.9|-52.3
VP8|Falkland Islands|-51.7|-59
G M 2E|England|52|-1.5
G[MS] M[MS] 2[MS]|Scotland|56.5|-4
GW MW 2W|Wales|52.3|-3.6
GI MI 2I|Northern Ireland|54.6|-6.7
GD MD 2D|Isle of Man|54.2|-4.5
GJ MJ 2J|Jersey|49.2|-2.1
GU MU 2U|Guernsey|49.5|-2.6
E[IJ]|Ireland|53|-8
F|France|46.5|2.5
D[A-R]|Germany|51|10
O[N-T]|Belgium|50.8|4.5
P[A-I]|Netherlands|52.2|5.5
LX|Luxembourg|49.8|6.1
HB[1-9]|Switzerland|46.8|8.2
HB0|Liechtenstein|47.1|9.5
OE|Austria|47.5|14
I|Italy|42.5|12.5
I[SM]0|Sardinia|40|9
E[A-H]|Spain|40|-4
E[A-H]6|Balearic Islands|39.6|2.9
E[A-H]8|Canary Islands|28.3|-15.6
E[A-H]9|Ceuta and Melilla|35.9|-5.3
C[QST]|Portugal|39.5|-8
C[QST]3|Madeira|32.7|-16.9
CU|Azores|38.5|-28
S[A-M] [78]S|Sweden|62|15
L[A-N]|Norway|61|9
O[F-I]|Finland|62.5|26
OH0|Aland Islands|60.2|20
O[U-Z] 5[PQ]|Denmark|56|10
OY|Faroe Islands|62|-6.8
OX|Greenland|64|-51
TF|Iceland|65|-18
S[N-R] 3Z HF|Poland|52|19.5
O[KL]|Czech Republic|49.8|15.5
OM|Slovakia|48.7|19.5
H[AG]|Hungary|47|19.5
Y[O-R]|Romania|46|25
LZ|Bulgaria|42.7|25.5
S[V-Z] J4|Greece|39|22
S[V-Z]9 J49|Crete|35.2|24.9
Y[TU]|Serbia|44|20.9
9A|Croatia|45.2|15.5
S5|Slovenia|46|15
E7|Bosnia and Herzegovina|44|17.8
Z3|North Macedonia|41.6|21.7
ZA|Albania|41|20
4O|Montenegro|42.7|19.3
U[A-I] R|European Russia|55.7|37.6
U[A-I][089] R[089] R[A-Z][089]|Asiatic Russia|55|83
U[A-I]2 R[A-Z]2|Kaliningrad|54.7|20.5
U[R-Z] E[M-O]|Ukraine|49|32
E[U-W]|Belarus|53.7|28
ES|Estonia|58.6|25
YL|Latvia|56.9|24.6
LY|Lithuania|55.2|23.9
ER|Moldova|47|28.4
4L|Georgia|42.3|43.4
EK|Armenia|40.2|44.5
4[JK]|Azerbaijan|40.4|47.6
T[A-C] YM|Turkey|39|35
5B C4 H2 P3|Cyprus|35|33
9H|Malta|35.9|14.4
T7|San Marino|43.9|12.4
3A|Monaco|43.7|7.4
C3|Andorra|42.5|1.5
HV|Vatican|41.9|12.5
ZB2|Gibraltar|36.1|-5.4
J[A-S] 7[J-N] 8[J-N]|Japan|36|138
HL D[ST] 6[K-N]|South Korea|36.5|127.8
B[A-L] B[R-T] B[YZ]|China|35|105
B[M-Q] B[U-X]|Taiwan|23.7|121
VR2|Hong Kong|22.3|114.2
XX9|Macao|22.2|113.5
D[U-Z] 4[D-I]|Philippines|12|122
HS E2|Thailand|15|101
9M[24]|West Malaysia|3|102
9M[68]|East Malaysia|3|113
9V|Singapore|1.35|103.8
Y[B-H]|Indonesia|-2|118
XV 3W|Vietnam|16|106
VU A[T-W] 8[T-Y]|India|21|78
A[P-S] 6[P-S]|Pakistan|30|70
4[XZ]|Israel|31.5|35
A4|Oman|21|57
A6|United Arab Emirates|24|54
A7|Qatar|25.3|51.2
A9|Bahrain|26|50.5
HZ 7Z 8Z|Saudi Arabia|24|45
9K|Kuwait|29.3|47.9
E[PQ]|Iran|32|53
U[N-Q]|Kazakhstan|48|68
EX|Kyrgyzstan|41.5|74.5
EY|Tajikistan|38.8|71
EZ|Turkmenistan|39|59.5
UK|Uzbekistan|41.3|64.5
JT|Mongolia|47|104
4S|Sri Lanka|7.9|80.7
S2|Bangladesh|23.7|90.4
9N|Nepal|28|84
OD|Lebanon|33.9|35.8
JY|Jordan|31|36
YK|Syria|35|38
YI|Iraq|33|44
V[KH] AX|Australia|-25|134
Z[LM]|New Zealand|-41|174
FK|New Caledonia|-21.3|165.5
FO|French Polynesia|-17.6|-149.4
P2|Papua New Guinea|-6|147
YJ|Vanuatu|-16|167
3D2|Fiji|-17.8|178
5W|Samoa|-13.8|-172
A3|Tonga|-21.2|-175.2
E5|Cook Islands|-21.2|-159.8
T2|Tuvalu|-8.5|179.2
T3|Kiribati|1.4|173
V7|Marshall Islands|7.1|171.2
H4|Solomon Islands|-9.4|160
Z[R-U]|South Africa|-29|24
5H|Tanzania|-6.4|34.9
5Z|Kenya|0|37.9
5N|Nigeria|9|8.7
9J|Zambia|-13.1|27.8
Z2|Zimbabwe|-19|29.2
A2|Botswana|-22.3|24.7
V5|Namibia|-22.6|17.1
7Q|Malawi|-13.3|34.3
C9|Mozambique|-18.7|35.5
5R|Madagascar|-18.8|46.9
3B8|Mauritius|-20.3|57.6
FR|Reunion|-21.1|55.5
SU|Egypt|26.8|30.8
CN 5[C-G]|Morocco|32|-6
7X|Algeria|28|2.6
3V|Tunisia|34|9
5A|Libya|27|17
ST|Sudan|15.6|32.5
ET|Ethiopia|9|38.7
6W|Senegal|14.7|-17.4
9G|Ghana|7.9|-1
TU|Ivory Coast|7.5|-5.5
TZ|Mali|17.6|-4
5U|Niger|17.6|8.1
TJ|Cameroon|5.7|12.4
TR|Gabon|-0.8|11.6
TN|Republic of the Congo|-0.2|15.8
9Q|DR Congo|-4|21.8
D2|Angola|-11.2|17.9
5X|Uganda|1.4|32.3
9X|Rwanda|-1.9|29.9
J2|Djibouti|11.8|42.6
6O|Somalia|5.2|46.2
D4|Cape Verde|16|-24
S7|Seychelles|-4.7|55.5
ZD8|Ascension Island|-7.9|-14.4
ZD7|Saint Helena|-15.9|-5.7
3X|Guinea|9.9|-9.7
EL|Liberia|6.4|-9.4
9L|Sierra Leone|8.5|-11.8
C5|Gambia|13.4|-15.3
J5|Guinea-Bissau|11.8|-15.2
TY|Benin|9.3|2.3
5V|Togo|8.6|0.8
XT|Burkina Faso|12.2|-1.6
TT|Chad|15.5|18.7
TL|Central African Republic|6.6|20.9
3C|Equatorial Guinea|1.6|10.3
S9|Sao Tome and Principe|0.2|6.6
D6|Comoros|-11.9|43.9
TK|Corsica|42|9
FP|Saint Pierre and Miquelon|46.8|-56.2
FJ|Saint Barthelemy|17.9|-62.8
FH|Mayotte|-12.8|45.2
[AKNW]H8|American Samoa|-14.3|-170.7
[AKNW]H0|Mariana Islands|15.2|145.7
VP5|Turks and Caicos|21.7|-71.8
A5|Bhutan|27.5|90.4
XU|Cambodia|12.6|104.9
XW|Laos|18|102.6
XZ|Myanmar|19.7|96.1
8Q|Maldives|3.2|73.2
YA|Afghanistan|34.5|69.2
9U|Burundi|-3.4|29.9
7P|Lesotho|-29.6|28.2
3DA|Eswatini|-26.5|31.5
`;

// US and Canadian call areas: the digit says roughly where the licensee lives, which is good enough for 2000 km.
const US_AREAS: Record<string, [number, number]> = {
  0: [41, -98], 1: [43, -71.5], 2: [41.5, -74.5], 3: [40.5, -77], 4: [34, -83],
  5: [33, -97], 6: [37, -120], 7: [42, -114], 8: [40.5, -82.5], 9: [41.5, -88],
};
const VE_AREAS: Record<string, [number, number]> = {
  1: [45, -63], 2: [47, -72], 3: [45, -79], 4: [50, -98], 5: [52, -106], 6: [53, -114], 7: [50, -123], 8: [62, -114], 9: [46.5, -66], 0: [64, -90],
};

const TABLE = PREFIXES.trim().split('\n').flatMap((line) => {
  const [pre, entity, lat, lon] = line.split('|');
  return pre.split(' ').map((p) => ({ re: new RegExp(`^(?:${p})`), entity, lat: Number(lat), lon: Number(lon) }));
});

const SUFFIX = /^(P|M|MM|AM|QRP|QRPP|A|R|B|LH|\d)$/;
/** The part of a call that is the station (W1AW/P -> W1AW, VP2E/K1ABC -> K1ABC) and the part that says where. */
export function splitCall(raw: string): { base: string; where: string } {
  const parts = raw.toUpperCase().replace(/-\S*$/, '').split('/').filter(Boolean);
  if (parts.length === 0) return { base: '', where: '' };
  const callish = (p: string) => /[A-Z]/.test(p) && /\d/.test(p) && p.length >= 3;
  const base = parts.filter(callish).sort((a, b) => b.length - a.length)[0] ?? parts[0];
  const prefix = parts.find((p) => p !== base && p.length <= 4 && !SUFFIX.test(p));
  return { base, where: prefix ?? base };
}

const regionCache = new Map<string, { entity: string; lat: number; lon: number } | null>();
/** Entity and an approximate position for a callsign, from its prefix. Null when the prefix is unknown. */
/** The DXCC resolver (cty.csv) once the server has a log; until then the compact table above. */
let resolver: ((call: string) => { entity: string; dxcc: number } | null) | null = null;
export function useResolver(log: Log | null): void { resolver = log ? (c) => resolveCall(log, c) : null; }
/** Entity name for a call: the DXCC resolver when there is one, else the compact prefix table. */
export function entityOf(call: string): { entity: string; dxcc?: number } | null {
  // the resolver's "none" (a ship, a plane) is an answer, not a reason to guess from the prefix
  if (resolver) { const r = resolver(call); return r ? { entity: r.entity, dxcc: r.dxcc } : null; }
  const c = callRegion(call);
  return c ? { entity: c.entity } : null;
}

/** The DX station's 4-character grid from a spot comment ("DM79<ES>FN20": the last one is the DX end). */
export function commentGrid(comment: string): string | undefined {
  const all = [...comment.toUpperCase().matchAll(/(?<![A-Z0-9])([A-R]{2}\d{2})(?:[A-X]{2})?(?![0-9])/g)].map((m) => m[1]!).filter((g) => g !== 'RR73');
  return all.at(-1);
}
const VHF = new Set(['6M', '4M', '2M', '1.25M', '70CM', '33CM', '23CM']);

export function callRegion(call: string): { entity: string; lat: number; lon: number } | null {
  const { where } = splitCall(call);
  if (!where) return null;
  const hit = regionCache.get(where);
  if (hit !== undefined) return hit;
  let best: (typeof TABLE)[number] | undefined, len = 0;
  for (const t of TABLE) {
    const m = t.re.exec(where);
    if (m && m[0].length > len) { best = t; len = m[0].length; }
  }
  let out: { entity: string; lat: number; lon: number } | null = null;
  if (best) {
    const digit = where.match(/\d/)?.[0];
    const area = digit === undefined ? undefined : best.entity === 'United States' ? US_AREAS[digit] : best.entity === 'Canada' ? VE_AREAS[digit] : undefined;
    out = { entity: best.entity, lat: area?.[0] ?? best.lat, lon: area?.[1] ?? best.lon };
  }
  if (regionCache.size > 20_000) regionCache.clear();
  regionCache.set(where, out);
  return out;
}

// ─── Parsing ──────────────────────────────────────────────────────────────────────────────────────────────────────
const FT8: Record<string, number> = { '160M': 1840, '80M': 3573, '60M': 5357, '40M': 7074, '30M': 10136, '20M': 14074, '17M': 18100, '15M': 21074, '12M': 24915, '10M': 28074, '6M': 50313, '2M': 144174 };
const FT4: Record<string, number> = { '80M': 3575, '40M': 7047.5, '30M': 10140, '20M': 14080, '17M': 18104, '15M': 21140, '12M': 24919, '10M': 28180, '6M': 50318 };
export const BAND_ORDER = ['2190M', '630M', '160M', '80M', '60M', '40M', '30M', '20M', '17M', '15M', '12M', '10M', '6M', '4M', '2M', '1.25M', '70CM', '33CM', '23CM'];
// [CW top, SSB bottom] in kHz: below the first is CW, above the second phone.
const SEGMENTS: Record<string, [number, number]> = {
  '160M': [1840, 1843], '80M': [3600, 3600], '40M': [7040, 7060], '30M': [10150, 99999], '20M': [14070, 14150], '17M': [18095, 18110],
  '15M': [21070, 21200], '12M': [24915, 24930], '10M': [28070, 28300], '6M': [50100, 50100],
};
// AM and FM are ordinary words ("I AM QRT", "FM18" is a grid): they count only as the first or last word of a comment.
const MODE_WORDS: [RegExp, string][] = [
  [/\bWSPR\b/, 'WSPR'], [/\bFT8\b/, 'FT8'], [/\bFT4\b/, 'FT4'], [/\bCW\b/, 'CW'], [/\b(SSB|USB|LSB)\b/, 'SSB'], [/\bRTTY\b/, 'RTTY'], [/\bPSK(31|63)?\b/, 'PSK'],
  [/\bJT65\b/, 'JT65'], [/\bJS8\b/, 'JS8'], [/\bQ65\b/, 'Q65'], [/\bMSK144\b/, 'MSK144'], [/\bSSTV\b/, 'SSTV'], [/^FM\b|\bFM$/, 'FM'], [/^AM\b|\bAM$/, 'AM'],
];

/** A beacon (W1AW/B, NCDXF, "BEACON") or a WSPR report: nobody to work, so never "needed". */
export function isBeacon(s: Pick<Spot, 'call' | 'comment' | 'mode'>): boolean {
  return /\/B$/i.test(s.call) || s.mode === 'WSPR' || /\b(NCDXF|BEACON|WSPR)\b/i.test(s.comment);
}

/** "QRT" in the comment: gone off the air ("QRT soon", "QRT at 1500", "not QRT" are still there). */
export const isQrt = (s: Pick<Spot, 'comment'>) => /(?<!\b(?:NOT|NO|BEFORE|UNTIL|TILL) )\bQRT\b(?!\s*(?:\?|SOON|IN\b|AT\b|BY\b|SHORTLY))/i.test(s.comment);

/** Mode from the spot comment, else from where it sits in the band. '' when unsure. */
export function guessMode(khz: number, comment = ''): string {
  const c = comment.toUpperCase().trim();
  for (const [re, mode] of MODE_WORDS) if (re.test(c)) return mode;
  const band = bandFromFreq(String(khz / 1000));
  if (!band) return '';
  if (FT8[band] !== undefined && khz >= FT8[band] && khz <= FT8[band] + 3) return 'FT8';
  if (FT4[band] !== undefined && khz >= FT4[band] && khz <= FT4[band] + 3) return 'FT4';
  if (band === '6M') {
    // 6 m: phone only in 50.100-50.300; MSK144 at 50.260, the DX FT8 window at 50.323, FM above 52 MHz
    if (khz >= 50260 && khz <= 50280) return 'MSK144';
    if (khz >= 50323 && khz <= 50326) return 'FT8';
    if (khz >= 52000) return 'FM';
    if (khz > 50300) return '';
  }
  const seg = SEGMENTS[band];
  if (seg && khz < seg[0]) return 'CW';
  if (seg && khz >= seg[1] && !(band === '10M' && khz >= 29000)) return 'SSB';
  return '';
}

/** The time on a "DX de" line (HHMM UTC), on the day that puts it closest to now. */
function lineTime(hhmm: string, now: Date): string {
  const t = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate(), Number(hhmm.slice(0, 2)), Number(hhmm.slice(2))));
  if (t.getTime() - now.getTime() > 30 * 60_000) t.setUTCDate(t.getUTCDate() - 1);
  return t.toISOString();
}

/** A real line is about 80 characters. */
const MAX_LINE = 1000;
/** No call is longer, prefix and suffix included. Working out a call's country takes time that grows with its square. */
const MAX_CALL = 20;
/** The POTA answer is about 100 KB. */
const MAX_POTA = 5_000_000;
/** A busy day has a few hundred activators on the air at once. */
const MAX_POTA_SPOTS = 2000;

/** One "DX de" line (DX cluster or RBN). Null for anything else (announcements, WWV, prompts). */
export function parseDxLine(line: string, source: 'cluster' | 'rbn', now = new Date()): Spot | null {
  // Strangers write these. Head and tail are matched apart: one pattern for the whole line took seconds on a long run
  // of spaces, and nothing else in the server runs meanwhile, Halt included.
  if (line.length > MAX_LINE) return null;
  const head = line.match(/^DX de ([A-Z0-9/#-]+?):?\s+(\d+(?:\.\d+)?)\s+([A-Z0-9/]+)\s+/i);
  if (!head) return null;
  const rest = line.slice(head[0].length).trimEnd();
  const tail = rest.match(/(\d{4})Z(?:\s+[A-R]{2}\d{2})?$/i);
  if (!tail) return null;
  const m = [head[0], head[1], head[2], head[3], rest.slice(0, tail.index), tail[1]];
  if (m[1].length > MAX_CALL || m[3].length > MAX_CALL || Number(m[5].slice(0, 2)) > 23 || Number(m[5].slice(2)) > 59) return null;
  const freq = Number(m[2]);
  const band = bandFromFreq(String(freq / 1000));
  if (!band) return null;
  const comment = m[4].replace(/\s+/g, ' ').trim();
  const spot: Spot = {
    source, call: m[3].toUpperCase(), freq, band, mode: guessMode(freq, comment), spotter: m[1].toUpperCase(),
    time: lineTime(m[5], now), comment, entity: entityOf(m[3])?.entity, count: 1,
  };
  if (source === 'rbn') {
    const snr = comment.match(/(-?\d+) dB/), wpm = comment.match(/(\d+) WPM/);
    if (snr) spot.snr = Number(snr[1]);
    if (wpm) spot.wpm = Number(wpm[1]);
  }
  return spot;
}

interface PotaSpot {
  activator?: string; frequency?: string; mode?: string; reference?: string; spotTime?: string; spotter?: string;
  comments?: string; name?: string; locationDesc?: string; count?: number;
}

/** api.pota.app/spot/activator JSON. Spot times there are UTC without a zone. */
export function parsePotaSpots(json: unknown): Spot[] {
  if (!Array.isArray(json)) return [];
  // one entry that is not what it should be costs that entry, never the poll
  const str = (v: unknown) => (typeof v === 'string' ? v.slice(0, 500) : '');
  return (json as (PotaSpot | null)[]).slice(0, MAX_POTA_SPOTS).flatMap((p) => {
    if (!p || typeof p !== 'object') return [];
    const freq = Number(p.frequency);
    const band = bandFromFreq(String(freq / 1000));
    const call = str(p.activator), at = str(p.spotTime);
    if (!call || call.length > MAX_CALL || !band || !at) return [];
    const time = new Date(at.endsWith('Z') ? at : at + 'Z');
    if (Number.isNaN(time.getTime())) return [];
    const comment = str(p.comments);
    return [{
      source: 'pota' as const, call: call.toUpperCase(), freq, band, mode: (str(p.mode) || guessMode(freq, comment)).toUpperCase(),
      spotter: str(p.spotter).slice(0, MAX_CALL).toUpperCase(), time: time.toISOString(), comment, entity: entityOf(call)?.entity,
      park: str(p.reference) || undefined, parkName: str(p.name) || undefined, location: str(p.locationDesc) || undefined, count: Number(p.count ?? 1) || 1,
    }];
  });
}

// ─── The buffer ───────────────────────────────────────────────────────────────────────────────────────────────────
const MAX_AGE: Record<SpotSource, number> = { cluster: 60 * 60_000, pota: 60 * 60_000, rbn: 15 * 60_000 };

/** Newest-last map of source|call|band, capped at `max`; a repeat moves the spot to the front and counts it. */
export class SpotBuffer {
  private map = new Map<string, Spot>();
  constructor(private max = 500) {}

  add(s: Spot): void {
    if (isQrt(s)) { // off the air: whatever said it was on goes too, unless it is newer
      for (const [k, o] of this.map) if (o.call === s.call && o.band === s.band && o.time <= s.time) this.map.delete(k);
      return;
    }
    const key = `${s.source}|${s.call}|${s.band}`;
    const old = this.map.get(key);
    if (old) {
      this.map.delete(key);
      if (s.source === 'rbn') s = { ...s, count: old.count + 1, snr: Math.max(old.snr ?? -99, s.snr ?? -99) };
      else if (s.source === 'cluster') s = { ...s, count: old.count + 1 };
      if (old.time > s.time) s = { ...s, time: old.time };
    }
    this.map.set(key, s);
    while (this.map.size > this.max) this.map.delete(this.map.keys().next().value!);
  }

  /** Replace every spot of one source with the given list (POTA: the API returns the whole current list). */
  replace(source: SpotSource, list: Spot[]): void {
    for (const [k, s] of this.map) if (s.source === source) this.map.delete(k);
    for (const s of [...list].sort((a, b) => a.time.localeCompare(b.time))) this.add(s);
  }

  prune(now = clock().getTime()): void {
    for (const [k, s] of this.map) if (now - Date.parse(s.time) > MAX_AGE[s.source]) this.map.delete(k);
  }

  /** Newest first. */
  list(): Spot[] {
    return [...this.map.values()].sort((a, b) => b.time.localeCompare(a.time));
  }

  get size(): number { return this.map.size; }

  /** Take over another buffer's spots, in its own order (the Rust server's, followRust). */
  load(list: Spot[]): void {
    this.map = new Map(list.map((s) => [`${s.source}|${s.call}|${s.band}`, s]));
  }
}

// ─── Needed ───────────────────────────────────────────────────────────────────────────────────────────────────────
/** What the log has worked: calls, call|band and entities. Rebuilt only when the qsos table changes. */
export class Worked {
  calls = new Set<string>();
  callBand = new Set<string>();
  callBandMode = new Set<string>();
  /** Entity names and, when known, DXCC numbers. */
  entities = new Set<string>();
  /** band|grid4 worked on 6 m and up. */
  grids = new Set<string>();
  /** entity|band (entity as "#291" and as its name). */
  entityBand = new Set<string>();
  /** CALL|BAND (the call as logged, suffix and all) to the mode group and 4-character grid of each contact. */
  qth = new Map<string, { group: string; grid: string | null }[]>();
  private sig = '';
  private checked = 0;
  private log: Log | null = null;
  private needs: AwardNeeds | null = null;

  refresh(log: Log, force = false): void {
    if (!force && this.log === log && Date.now() - this.checked < 30_000) return;
    this.checked = Date.now();
    const s = log.db.prepare('SELECT COUNT(*) AS n, MAX(updated_at) AS u FROM qsos').get() as { n: number; u: string | null };
    // Only what counts for the live station's own awards: never an archived profile's contacts, never a busted call
    const { home, scope } = awardScope(log.stationList);
    const sig = `${s.n}|${s.u}|${home}|${[...scope.dxcc.stations, '', ...scope.vucc.stations].join(',')}|${lookupKey(log)}`;
    if (sig === this.sig && this.log === log) return;
    this.sig = sig;
    this.log = log;
    this.needs = null;
    this.calls.clear(); this.callBand.clear(); this.callBandMode.clear(); this.entities.clear(); this.grids.clear();
    this.entityBand.clear(); this.qth.clear();
    for (const c of awardContacts(log).contacts) {
      const base = splitCall(c.call).base, band = c.band.toUpperCase();
      const k = `${c.call.toUpperCase()}|${band}`;
      this.qth.set(k, [...this.qth.get(k) ?? [], { group: c.modeGroup, grid: c.grid }]);
      this.calls.add(base);
      this.callBand.add(`${base}|${band}`);
      this.callBandMode.add(`${base}|${band}|${c.modeGroup}`);
      // what the sponsors do not count (60 m, satellites, repeaters) leaves the entity and the grid still needed
      const e = c.use.dxcc ? entityOf(c.call)?.entity : undefined;
      for (const k of c.use.dxcc ? [c.dxcc && `#${c.dxcc}`, e] : []) if (k) { this.entities.add(k); this.entityBand.add(`${k}|${band}`); }
      if (c.use.vucc && c.grid && VHF.has(band)) this.grids.add(`${band}|${c.grid}`);
    }
  }

  /** Needed for an award: a new entity, a new band for that entity, or a new grid on VHF. Null otherwise. */
  needed(s: Spot): Needed {
    if (isBeacon(s)) return null;
    let e = entityOf(s.call);
    // a KL7 call in a Tennessee park is in the USA
    const at = s.location && e?.dxcc && this.log ? stateOf(this.log, s.call, { location: s.location }).dxcc : null;
    if (e && at && at !== e.dxcc) e = { entity: '', dxcc: at };
    const k = !e || noArrlCredit(s.band) ? null : e.dxcc ? `#${e.dxcc}` : e.entity;
    if (k && !this.entities.has(k)) return 'entity';
    const g = VHF.has(s.band) ? commentGrid(s.comment) : undefined;
    if (g && !this.grids.has(`${s.band}|${g}`)) return 'grid';
    return k && !this.entityBand.has(`${k}|${s.band}`) ? 'band' : null;
  }

  /** What the spot would add to each award, worked and confirmed kept apart (worked out on first use after the log changed). */
  awards(s: Spot): { state?: string; stateFrom?: 'park' | 'lookup'; awards: SpotNeed[]; entityKnown: boolean } {
    if (!this.log || isBeacon(s)) return { awards: [], entityKnown: false };
    this.needs ??= new AwardNeeds(awards(this.log));
    const r = resolveCall(this.log, s.call);
    const grid = VHF.has(s.band) ? commentGrid(s.comment) ?? null : null;
    const { state, from, dxcc } = stateOf(this.log, s.call, { location: s.location, grid });
    const us = dxcc !== null && US_ENTITIES.includes(String(dxcc));
    const entity = !r || r.dxcc === dxcc ? r?.entity ?? null : ctyFor(this.log)?.entities.find((e) => e.dxcc === dxcc && !e.wae)?.name ?? null;
    const zone = us ? (state ? usCqZone(state) ?? null : null) : r?.cqz ?? null;
    const needs = this.needs.of({ dxcc, entity, state, zone, grid, band: s.band });
    return { state: state ?? undefined, stateFrom: from === 'entity' || !from ? undefined : from, awards: needs, entityKnown: !!r && !noArrlCredit(s.band) };
  }

  /**
   * Worked from where they are now (the operator, 2026-12-17: "this ONLY applies to a QTH"): the same call, suffix and
   * all, on this band, and its logged grid the one they send now. Either grid unknown counts as the same place.
   */
  workedFrom(call: string, band: string, grid: string | null, group?: string): boolean {
    const g = grid && /^[A-R]{2}\d{2}/i.test(grid) ? grid.slice(0, 4).toUpperCase() : null;
    return (this.qth.get(`${call.toUpperCase().replace(/[<>]/g, '')}|${band.toUpperCase()}`) ?? [])
      .some((q) => (!group || q.group === group) && (!g || !q.grid || q.grid === g));
  }

  /** A call never worked (any band). Beacons and WSPR never count. */
  newCall(s: Pick<Spot, 'call' | 'comment' | 'mode'>): boolean {
    return !isBeacon(s) && !this.calls.has(splitCall(s.call).base);
  }

  /** Per call: a new entity or grid, then a new call, call on a band, or call on a mode (WSJT-X decodes). */
  neededCall(s: Spot): Needed {
    const base = splitCall(s.call).base;
    const e = entityOf(s.call);
    if (e && !noArrlCredit(s.band) && !(e.dxcc ? this.entities.has(`#${e.dxcc}`) : this.entities.has(e.entity))) return 'entity';
    const g = VHF.has(s.band) ? commentGrid(s.comment) : undefined;
    if (g && !this.grids.has(`${s.band}|${g}`)) return 'grid';
    if (!this.calls.has(base)) return 'call';
    if (!this.callBand.has(`${base}|${s.band}`)) return 'band';
    if (s.mode && !this.callBandMode.has(`${base}|${s.band}|${modeGroup(s.mode)}`)) return 'mode';
    return null;
  }
}

// ─── Feeds ────────────────────────────────────────────────────────────────────────────────────────────────────────
interface SourceStatus {
  enabled: boolean; connected: boolean; target?: string; lastSpot: string | null; lastError: string | null; since: string | null;
  /** Last time the feed demonstrably worked: a parsed spot line (cluster, RBN, kept or not) or a successful poll (POTA). */
  okAt?: string | null;
}
const status: Record<SpotSource, SourceStatus> = {
  cluster: { enabled: false, connected: false, lastSpot: null, lastError: null, since: null },
  rbn: { enabled: false, connected: false, lastSpot: null, lastError: null, since: null },
  pota: { enabled: false, connected: false, lastSpot: null, lastError: null, since: null },
};

/** For /api/health. */
export const spotSources = () => status;

const buffer = new SpotBuffer(500);
const worked = new Worked();

/** Whether the log still needs this call on this band and mode (for WSJT-X decodes); the grid counts on VHF. */
export function neededFor(log: Log, call: string, band: string, mode: string, grid: string | null, fresh = false): Needed {
  worked.refresh(log, fresh);
  return worked.neededCall({ source: 'cluster', call, freq: 0, band: band.toUpperCase(), mode, spotter: '', time: '', comment: grid ?? '' } as Spot);
}
/** Worked from the place they are now, on this band (in this mode group when given): see Worked.workedFrom. */
export function workedFromHere(log: Log, call: string, band: string, grid: string | null, group?: string, fresh = false): boolean {
  worked.refresh(log, fresh);
  return worked.workedFrom(call, band, grid, group);
}
/** Spotted on POTA as an activator now (the call with or without a suffix). */
export function potaActive(call: string): boolean {
  const base = splitCall(call.replace(/[<>]/g, '')).base;
  return buffer.list().some((s) => s.source === 'pota' && splitCall(s.call).base === base);
}
/** RBN spots of our own call: who hears us (any distance), last 30 minutes. */
const heardMe: Spot[] = [];

/** The cluster connection, for a self-spot: write a line once logged in (false: the connection is gone), and hear the lines that come back (null: it closed). */
const clusterIo: { write: ((line: string) => boolean) | null; listeners: Set<(line: string | null) => void> } = { write: null, listeners: new Set() };

/**
 * The cluster command for a spot of our own signal: "DX 144175.6 K1ABC FT8 CQ FN42". The frequency is the dial plus the
 * audio offset (where the signal actually is), in kHz to 0.1; the comment is the mode, CQ and the 4-character grid.
 */
export function selfSpotLine(freqHz: number, call: string, mode: string, grid: string): string {
  const khz = (Math.round(freqHz / 100) / 10).toFixed(1);
  const g = /^[A-R]{2}\d{2}/i.test(grid) ? grid.slice(0, 2).toUpperCase() + grid.slice(2, 4) : '';
  return `DX ${khz} ${call.toUpperCase()} ${[mode.toUpperCase(), 'CQ', g].filter(Boolean).join(' ')}`.slice(0, 80);
}
const notConnected = () => `the DX cluster is not connected${status.cluster.lastError ? `: ${status.cluster.lastError}` : ''}`;
export const SELF_SPOT_GAP_MS = 15 * 60_000;

/** What one chunk from a node gives: telnet negotiation out, whole lines without control bytes, the unfinished rest. */
export function telnetChunk(partial: string, chunk: string): { prompt: boolean; lines: string[]; partial: string } {
  const text = partial + chunk.replace(/\xff[\xfb-\xfe][\s\S]|\xff[\s\S]/g, '');
  const lines = text.split(/\r?\n/);
  const rest = lines.pop() ?? '';
  return {
    prompt: /(call|login)\s*:?\s*$/i.test(text.slice(-200).trimEnd()),
    lines: lines.map((l) => l.replace(/[\x00-\x08\x0b-\x1f\x7f]/g, '')),
    partial: rest.length > 4096 ? '' : rest,
  };
}

/** A telnet line feed that logs in with a callsign and reconnects with backoff. */
function telnetFeed(name: SpotSource, targets: Array<[string, number]>, call: string, onLine: (line: string) => void): () => void {
  const st = status[name];
  let node = 0; // index into targets: the next connection goes to the next node when one fails or stays silent
  st.enabled = true;
  let sock: Socket | undefined, retry: NodeJS.Timeout | undefined, idle: NodeJS.Timeout | undefined;
  let delay = 5_000, stopped = false;

  const connect = () => {
    if (stopped) return;
    let partial = '', loggedIn = false, openedAt = 0, gotData = false, noPrompt: NodeJS.Timeout | undefined, silent: NodeJS.Timeout | undefined;
    const [host, port] = targets[node % targets.length];
    st.target = `${host}:${port}`;
    const s = sock = new Socket();
    s.setEncoding('latin1');
    const login = () => {
      if (loggedIn || s.destroyed) return;
      loggedIn = true; gotData = false; s.write(`${call}\r\n`);
      // A node that takes the login and then says nothing (not even the welcome) is dead to us: with other nodes listed, move on.
      if (targets.length > 1) silent = setTimeout(() => { if (!gotData) s.destroy(new Error('silent after login')); }, 90_000);
      if (name === 'cluster') clusterIo.write = (line) => { if (s.destroyed) return false; s.write(`${line}\r\n`); return true; };
    };
    const bump = () => { clearTimeout(idle); idle = setTimeout(() => s.destroy(new Error('no data for 10 minutes')), 10 * 60_000); };
    s.connect(port, host, () => {
      openedAt = Date.now(); st.connected = true; st.since = new Date().toISOString(); st.lastError = null;
      noPrompt = setTimeout(login, 5_000); // some nodes print no prompt
      bump();
    });
    s.on('data', (chunk: string) => {
      bump(); gotData = true;
      // a node that never stops sending gets its turn between the rest of the server's work, not instead of it
      if (chunk.length > 8192) { s.pause(); setTimeout(() => s.resume(), 25); }
      const c = telnetChunk(partial, chunk);
      partial = c.partial;
      if (!loggedIn && c.prompt) login();
      for (const clean of c.lines) {
        onLine(clean);
        if (name === 'cluster') for (const f of clusterIo.listeners) f(clean);
      }
    });
    s.on('error', (e) => { st.lastError = e.message; });
    s.on('close', () => {
      st.connected = false; clearTimeout(idle); clearTimeout(noPrompt); clearTimeout(silent);
      if (name === 'cluster') { clusterIo.write = null; for (const f of clusterIo.listeners) f(null); }
      if (stopped) return;
      // A connection that lasted a while was fine: start the backoff over. Otherwise double it, up to 10 minutes.
      node++; // every reconnect tries the next node; with one node that is the same one
      const lasted = openedAt && Date.now() - openedAt > 5 * 60_000;
      delay = lasted || targets.length > 1 ? 5_000 : Math.min(delay * 2, 10 * 60_000); // a different node next: no need to back off
      retry = setTimeout(connect, delay);
    });
  };
  connect();
  return () => { stopped = true; clearTimeout(retry); clearTimeout(idle); sock?.destroy(); st.connected = false; };
}

function hostPort(v: string, fallbackPort: number): [string, number] {
  const i = v.lastIndexOf(':');
  return i > 0 ? [v.slice(0, i), Number(v.slice(i + 1)) || fallbackPort] : [v, fallbackPort];
}

function addSpot(s: Spot): void {
  buffer.add(s);
  status[s.source].lastSpot = new Date().toISOString();
}

/** Keep an RBN spot only if the skimmer is within 2000 km of the station; our own call is kept for "who hears me". */
export function rbnFilter(spot: Spot, home: { lat: number; lon: number } | null, myBase: string): 'near' | 'me' | null {
  if (splitCall(spot.call).base === myBase) return 'me';
  const sk = callRegion(spot.spotter);
  if (!home || !sk) return null;
  return pathTo(home, sk).km <= 2000 ? 'near' : null;
}

const UNANSWERED = 'the Rust server, which holds the spot feeds, does not answer';

/** The parsers' caps, on the copy too: whatever the other server sends is held to them. */
export function capped(list: Spot[]): Spot[] {
  return list.slice(-20_000).flatMap((s) => {
    if (s.call.length > MAX_CALL || (s.source !== 'pota' && s.spotter.length > MAX_CALL)) return [];
    const out: Spot = { ...s, spotter: s.spotter.slice(0, MAX_CALL) };
    for (const k of ['mode', 'comment', 'park', 'parkName', 'location'] as const) {
      const v = out[k];
      if (typeof v === 'string') out[k] = v.slice(0, 500);
    }
    return [out];
  });
}

/**
 * The unit `spots`: the feeds are the Rust server's. Its buffer, status and "who hears me" are copied here every few
 * seconds for what this server still does with them (POTA activators among the WSJT-X decodes, /api/health). Nothing
 * waits for the answer. While none comes, the copy ages out as spots do and every feed shows as not connected.
 */
function followRust(): () => void {
  let asking = false;
  const poll = async () => {
    const r = rustInternal();
    if (!r || asking) return;
    asking = true;
    try {
      const res = await secretFetch(`${r.url}/api/internal/spots`, { headers: { 'x-w1giv-internal': r.token }, signal: AbortSignal.timeout(3000) });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const got = JSON.parse(await readText(res, FEED)) as { spots: Spot[]; status: Record<SpotSource, SourceStatus>; heard: Spot[] };
      buffer.load(capped(got.spots));
      heardMe.length = 0;
      for (const s of capped(got.heard)) heardMe.push(s);
      for (const k of Object.keys(status) as SpotSource[]) status[k] = got.status[k];
    } catch {
      for (const k of Object.keys(status) as SpotSource[]) status[k] = { ...status[k], connected: false, lastError: UNANSWERED };
    } finally { asking = false; }
  };
  void poll();
  const every = setInterval(() => void poll(), Number(process.env.W1GIV_SPOTS_POLL_MS) || 3_000);
  const pruner = setInterval(() => buffer.prune(), 60_000);
  return () => { clearInterval(every); clearInterval(pruner); };
}

function startFeeds(cfg: Config, log: Log): () => void {
  const station = liveStation(cfg.stations);
  const stops: (() => void)[] = [];
  worked.refresh(log, true);
  if (rustOwns('spots')) return followRust();
  if (!station) {
    status.cluster.lastError = status.rbn.lastError = 'no live station in stations.yaml';
  }
  const call = station?.callsign ?? '';
  const home = station ? gridToLatLon(station.grid) : null;
  const myBase = splitCall(call).base;

  const cl = process.env.W1GIV_DXCLUSTER ?? 'dxc.ve7cc.net:23';
  if (call && cl && cl !== 'off' && cl !== '0') {
    const nodes = cl.split(',').map((x) => x.trim()).filter(Boolean).map((x) => hostPort(x, 23));
    if (nodes.length) stops.push(telnetFeed('cluster', nodes, call, (line) => { const s = parseDxLine(line, 'cluster'); if (s) { status.cluster.okAt = new Date().toISOString(); addSpot(s); } }));
  }

  if (call && process.env.W1GIV_RBN === '1') {
    const [rh, rp] = hostPort(process.env.W1GIV_RBN_ADDR || 'telnet.reversebeacon.net:7000', 7000);
    stops.push(telnetFeed('rbn', [[rh, rp]], call, (line) => {
      const s = parseDxLine(line, 'rbn');
      if (!s) return;
      status.rbn.okAt = new Date().toISOString();
      const keep = rbnFilter(s, home, myBase);
      if (keep === 'near') addSpot(s);
      else if (keep === 'me') { heardMe.push(s); status.rbn.lastSpot = new Date().toISOString(); try { recordRbn(log, s); } catch { /* never stop the feed */ } }
    }));
  }

  if (process.env.W1GIV_POTA !== '0') {
    status.pota.enabled = true; status.pota.target = 'api.pota.app';
    const poll = async () => {
      try {
        const res = await safeFetch(process.env.W1GIV_POTA_URL || 'https://api.pota.app/spot/activator', { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(20_000) });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const list = parsePotaSpots(JSON.parse(await readText(res, MAX_POTA).catch((e: unknown) => { throw e instanceof TooLarge ? new Error('the answer is too large') : e; })));
        buffer.replace('pota', list);
        status.pota.connected = true; status.pota.lastError = null; status.pota.okAt = new Date().toISOString();
        if (list.length) status.pota.lastSpot = list.map((s) => s.time).sort().at(-1)!;
      } catch (e) {
        status.pota.connected = false; status.pota.lastError = (e as Error).message;
      }
    };
    void poll();
    const t = setInterval(poll, 90_000);
    stops.push(() => clearInterval(t));
  }

  const pruner = setInterval(() => {
    buffer.prune();
    const cut = Date.now() - 30 * 60_000;
    while (heardMe.length && Date.parse(heardMe[0].time) < cut) heardMe.shift();
    if (heardMe.length > 5000) heardMe.splice(0, heardMe.length - 5000);
  }, 60_000);
  stops.push(() => clearInterval(pruner));
  return () => stops.forEach((s) => s());
}

// ─── API ──────────────────────────────────────────────────────────────────────────────────────────────────────────
export interface SpotOut extends Spot {
  needed: Needed;
  /** A call never worked on any band (shown only when asked for: on HF nearly every spot is one). */
  newCall: boolean;
  /** Every source that has this station on this band (cluster, POTA, RBN), newest first. */
  sources: SpotSource[];
  /** US state: from the park, or from the callsign lookup cache. */
  state?: string; stateFrom?: 'park' | 'lookup';
  /** What it would add to the live station's awards (new, or worked but not confirmed), strongest first. Empty: all confirmed. */
  awards?: SpotNeed[];
  /** The DXCC entity is known: an empty awards list then means everything is confirmed. */
  entityKnown?: boolean;
}

type Marks = Pick<Worked, 'needed' | 'newCall'> & Partial<Pick<Worked, 'awards'>>;

/**
 * The spots that pass the filters, newest first, one row per station and band: a station spotted by the cluster,
 * POTA and RBN at once is one row, carrying the park from the POTA spot. needed=true keeps what is needed;
 * newcalls=true also keeps calls never worked. award=DXCC,WAS keeps what moves one of those awards; status=new or
 * unconfirmed only what is that for one. band is left out by bandCounts.
 */
function filtered(list: Spot[], w: Marks, q: URLSearchParams, useBand: boolean): SpotOut[] {
  const set = (k: string) => { const v = q.get(k); return v ? new Set(v.toUpperCase().split(',').map((x) => x.trim()).filter(Boolean)) : null; };
  const bands = useBand ? set('band') : null, modes = set('mode'), sources = set('source'), award = set('award');
  const status = ['new', 'unconfirmed'].includes(q.get('status') ?? '') ? q.get('status') : null;
  const onlyNeeded = q.get('needed') === 'true', calls = q.get('newcalls') === 'true';
  const out: SpotOut[] = [];
  const seen = new Map<string, SpotOut>();
  for (const s of list) {
    if (bands && !bands.has(s.band)) continue;
    if (modes && !modes.has(s.mode)) continue;
    if (sources && !sources.has(s.source.toUpperCase())) continue;
    const key = `${splitCall(s.call).base}|${s.band}`;
    const kept = seen.get(key);
    if (kept) {
      if (!kept.sources.includes(s.source)) kept.sources.push(s.source);
      if (!kept.park && s.park) {
        Object.assign(kept, { park: s.park, parkName: s.parkName, location: s.location });
        // the park also says the state, and with it the entity
        kept.needed = w.needed(kept);
        if (w.awards) Object.assign(kept, w.awards(kept));
      }
      continue;
    }
    const needed = w.needed(s), newCall = w.newCall(s);
    const o: SpotOut = { ...s, needed, newCall, sources: [s.source], ...w.awards?.(s) };
    seen.set(key, o);
    out.push(o);
  }
  // filtered after the sources are folded together: a park spot can tell the state of a cluster one
  return out.filter((o) => {
    const a = o.awards ?? [];
    if (onlyNeeded && !o.needed && !(calls && o.newCall) && !a.some(isNeeded)) return false;
    if (award && !a.some((n) => award.has(n.award) && (!status || n.status === status))) return false;
    if (status && !award && !a.some((n) => n.status === status)) return false;
    return true;
  });
}

export function querySpots(list: Spot[], w: Marks, q: URLSearchParams): SpotOut[] {
  const limit = Math.min(Math.max(Number(q.get('limit')) || 200, 1), 500);
  return filtered(list, w, q, true).slice(0, limit);
}

/** Rows per band for the same filters as querySpots (without the band one), so the band chips match the list. */
export function bandCounts(list: Spot[], w: Marks, q: URLSearchParams): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const s of filtered(list, w, q, false)) counts[s.band] = (counts[s.band] ?? 0) + 1;
  return counts;
}

/** The current spots (pruned), newest first: for other features such as the contest band map. */
export function currentSpots(): Spot[] { buffer.prune(); return buffer.list(); }

/** Put spots straight into the buffer (the screenshot script's invented demo feed; never called by the server). */
export function seedSpots(list: { call: string; freq: number; mode: string; source: SpotSource; time: string }[]): void {
  for (const x of list) {
    buffer.add({ ...x, band: bandFromFreq(String(x.freq / 1000)) ?? '', spotter: 'N0CALL', comment: '', count: 1, entity: entityOf(x.call)?.entity });
  }
  for (const src of new Set(list.map((x) => x.source))) {
    const last = list.filter((x) => x.source === src).map((x) => x.time).sort().at(-1) ?? null;
    status[src] = { ...status[src], enabled: true, connected: true, lastSpot: last, since: last };
  }
}

/** Current spots that would fill one entity, state, CQ zone or grid for the live station, one row per station and band. */
export function spotsFilling(log: Log, kind: AwardKind, key: string, band?: string): SpotOut[] {
  useResolver(log);
  worked.refresh(log);
  const K = key.toUpperCase(), B = band?.toUpperCase();
  return filtered(currentSpots(), worked, new URLSearchParams(), false).filter((s) => {
    if (B && s.band !== B) return false;
    if (noArrlCredit(s.band) && kind !== 'zone') return false;
    if (isBeacon(s)) return false;
    if (kind === 'state') return s.state === K;
    const at = kind === 'dxcc' ? stateOf(log, s.call, { location: s.location }).dxcc : null;
    if (kind === 'grid') return !!VUCC_GOAL[s.band] && commentGrid(s.comment) === K;
    const r = resolveCall(log, s.call);
    if (!r) return false;
    if (kind === 'dxcc') return String(at ?? r.dxcc) === K;
    return (US_ENTITIES.includes(String(r.dxcc)) ? (s.state ? String(usCqZone(s.state)) : '') : String(r.cqz)) === K;
  });
}

export const spots: Feature = {
  name: 'spots',
  routes: [
    {
      method: 'GET', path: '/api/spots',
      handle: ({ log, url }) => {
        buffer.prune();
        useResolver(log);
        worked.refresh(log);
        return querySpots(buffer.list(), worked, url.searchParams);
      },
    },
    {
      // Behind one square of an award: ?kind=dxcc|state|zone|grid &key= &band= &station= &via=. The contacts that count (by the
      // station's own award rules) and, for the live station, who is on the air now that would fill it.
      method: 'GET', path: '/api/awards/detail',
      handle: ({ log, url }) => {
        const q = url.searchParams, kind = q.get('kind') as AwardKind, key = q.get('key') ?? '';
        if (!['dxcc', 'state', 'zone', 'grid'].includes(kind) || !key) return new Reply(400, { error: 'send kind (dxcc, state, zone or grid) and key' });
        const band = q.get('band') || undefined;
        const live = awardScope(log.stationList).home;
        const b = awardBehind(log, kind, key, { band, station: q.get('station') || undefined, via: viaOf(q.get('via')) });
        const isLive = b.station === live;
        return { kind, key, ...b, live: isLive, spots: isLive ? spotsFilling(log, kind, key, band).slice(0, 40) : [] };
      },
    },
    {
      // Where a call is, for the awards: its US state by the rule Awards, Spots and Digital share. ?call= &grid=
      method: 'GET', path: '/api/awards/place',
      handle: ({ log, url }) => {
        const call = url.searchParams.get('call')?.trim().toUpperCase() ?? '';
        if (!call) return new Reply(400, { error: 'send call' });
        return stateOf(log, call, { grid: url.searchParams.get('grid') });
      },
    },
    { method: 'GET', path: '/api/awards/missing', handle: ({ log, url }) => awardMissing(log, url.searchParams.get('station') || undefined) },
    {
      // Spot our own signal on the DX cluster (the owner's "Spot me" button): once per band per 15 minutes, only on an
      // amateur band, through the cluster login the feed already holds. The cluster's echo of the spot is the proof.
      method: 'POST', path: '/api/spots/self',
      handle: async ({ log, cfg, body }) => {
        const raw = await body();
        const b = (raw && typeof raw === 'object' ? raw : {}) as { freq?: unknown; mode?: unknown };
        const freq = Number(b.freq);
        const band = Number.isFinite(freq) ? bandFromFreq(String(freq / 1e6)) : null;
        if (!band) return new Reply(400, { error: 'freq: not on an amateur band' });
        const mode = String(b.mode ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '').slice(0, 8) || 'FT8';
        const st = liveStation(cfg.stations);
        if (!st) return new Reply(400, { error: 'no live station' });
        if (!clusterIo.write) return new Reply(503, { error: notConnected() });
        const key = `spots.self.${band}`;
        const now = clock().getTime();
        // Read and noted in one go, before it goes out: a second press during the wait, one to another server on this
        // log, or a restart must not send it again.
        const last = inTx(log.db, () => {
          const was = Number(log.getState(key) ?? 0);
          if (now - was >= SELF_SPOT_GAP_MS) log.setState(key, String(now));
          return was;
        });
        if (now - last < SELF_SPOT_GAP_MS) {
          const min = Math.ceil((SELF_SPOT_GAP_MS - (now - last)) / 60_000);
          return new Reply(429, { error: `already sent a spot on ${band.toLowerCase()}: again in ${min} min` });
        }
        const line = selfSpotLine(freq, st.callsign, mode, st.grid);
        const me = splitCall(st.callsign).base;
        const heard: string[] = [];
        const result = await new Promise<'echo' | 'refused' | 'quiet' | 'gone' | 'closed'>((res) => {
          let refused = false;
          const f = (l: string | null) => {
            if (l === null) { done('closed'); return; }
            const sp = parseDxLine(l, 'cluster');
            if (sp && splitCall(sp.call).base === me) { done('echo'); return; }
            if (/^(?:To )?\S+ de [A-Z0-9]/i.test(l)) return; // somebody's spot or announcement, not the cluster answering us
            if (l.trim()) heard.push(l.trim());
            // a welcome text can hold these words too: our own spot coming back still settles it
            if (!refused && /sorry|not allowed|denied|invalid|error|self.?spot|cannot/i.test(l)) { refused = true; clearTimeout(timer); timer = setTimeout(() => done('refused'), 3_000); }
          };
          let timer = setTimeout(() => done('quiet'), 8_000);
          const done = (r: 'echo' | 'refused' | 'quiet' | 'gone' | 'closed') => { clearTimeout(timer); clusterIo.listeners.delete(f); res(r); };
          clusterIo.listeners.add(f);
          if (!clusterIo.write?.(line)) done('gone');
        });
        // Only a line that never left gives the 15 minutes back. What reads like a refusal may not be one, and a spot
        // cannot be taken back, so it is never sent again on a guess.
        if (result === 'gone') { log.setState(key, String(last)); return new Reply(503, { error: notConnected() }); }
        if (result === 'closed') return new Reply(503, { error: 'the DX cluster closed the connection: the spot may not have gone out' });
        return { sent: line, result, reply: heard.slice(-3) };
      },
    },
    {
      method: 'GET', path: '/api/spots/status',
      handle: () => {
        const last = Object.values(status).map((s) => s.lastSpot).filter((x): x is string => !!x).sort().at(-1) ?? null;
        return { sources: status, spots: buffer.size, lastSpot: last };
      },
    },
    {
      method: 'GET', path: '/api/spots/bands',
      handle: ({ log, url }) => {
        buffer.prune();
        useResolver(log);
        worked.refresh(log);
        return bandCounts(buffer.list(), worked, url.searchParams);
      },
    },
    {
      method: 'GET', path: '/api/spots/heard',
      handle: ({ cfg }) => {
        const home = (() => { const st = liveStation(cfg.stations); return st ? gridToLatLon(st.grid) : null; })();
        const cut = Date.now() - 30 * 60_000;
        const by = new Map<string, { band: string; reporters: Set<string>; farthestKm: number | null; bestSnr: number | null }>();
        for (const s of heardMe) {
          if (Date.parse(s.time) < cut) continue;
          const b = by.get(s.band) ?? { band: s.band, reporters: new Set<string>(), farthestKm: null, bestSnr: null };
          b.reporters.add(s.spotter);
          const sk = callRegion(s.spotter);
          if (home && sk) b.farthestKm = Math.max(b.farthestKm ?? 0, Math.round(pathTo(home, sk).km));
          if (s.snr !== undefined) b.bestSnr = Math.max(b.bestSnr ?? -99, s.snr);
          by.set(s.band, b);
        }
        const bands = [...by.values()].map((b) => ({ band: b.band, reporters: b.reporters.size, farthestKm: b.farthestKm, bestSnr: b.bestSnr }))
          .sort((a, b) => BAND_ORDER.indexOf(a.band) - BAND_ORDER.indexOf(b.band));
        return { enabled: status.rbn.enabled, connected: status.rbn.connected, minutes: 30, bands };
      },
    },
  ],
  start: (cfg, log) => { useResolver(log); return startFeeds(cfg, log); },
};
