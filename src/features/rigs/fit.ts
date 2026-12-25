// What a radio's memory channels can hold (its base profile), whether a library entry fits one, the short name it
// gets when its own name is too long for the display, and where home is for distances.
//
// A profile is what the radio itself supports, from its manual or CHIRP driver: how many characters a channel name
// holds, the transmit ranges, the modes a memory stores, CTCSS and DCS, the largest offset. Receive ranges and the
// channel count stay in the rig's own `coverage` and `channels`. A field left empty means "not known": nothing is
// refused for it, so a radio nobody filled in behaves as before.
import type { Log } from '../../db.js';
import { gridToLatLon, pathTo } from '../../geo.js';
import { noTransmit, chirpToneNote } from './chirp.js';

export interface RigProfile {
  /** Characters a channel name holds; 0 = the radio stores no names; null = not known. */
  nameLen: number | null;
  /** Transmit ranges in MHz as typed ("144-148, 420-450"); '' = not known. */
  tx: string;
  /** Modes a memory channel stores (FM, NFM, AM, WFM, USB, LSB, CW, DV, C4FM, DMR, P25, NXDN, DATA); [] = not known. */
  memModes: string[];
  /** CTCSS and DCS in memories; null = not known. */
  ctcss: boolean | null;
  dcs: boolean | null;
  /** The CTCSS tones it has, Hz, when not the standard 50 (the VX-5R has 39); [] = not known or all. */
  tones: number[];
  /** A memory with its own transmit frequency (CHIRP split); null = not known. */
  split: boolean | null;
  /** Largest repeater offset a memory holds, MHz; null = not known. */
  maxOffsetMhz: number | null;
  /** Tuning steps, kHz. */
  steps: number[];
  /** Scan lists or banks a channel can be put in; null = not known or none. */
  scanLists: number | null;
  /** Power levels in words ("High 5 W, Low 1 W"). */
  powers: string;
  /** How memories get into it: "CHIRP", "CI-V", "front panel only". */
  programming: string;
  /** Banks: fixed blocks of channels the radio numbers on its own. Names in order ("A-E" or "A,B,C"), channels in
   * each, and the maker's own word for them ("memory group"). No names = no banks: channels are plain numbers. */
  banks: string;
  bankSize: number | null;
  bankWord: string;
  /** The number the radio shows for its first channel: 1 (most radios) or 0 (the IC-R7100's memories 000-899). */
  numberFrom: 0 | 1;
  /** true: the radio shows the bank in the channel ("A23"); false: its banks are only blocks of channels it steps
   * through, and it shows the plain number (the IC-R7100 shows 345, bank 3). */
  bankInLabel: boolean;
  /** Channel settings this radio keeps per channel, with the values each may take ("power": ["High 5 W", "Low 1 W"]);
   * an empty list of values = free text. */
  settings: Record<string, string[]>;
}

export const EMPTY_PROFILE: RigProfile = { nameLen: null, tx: '', memModes: [], ctcss: null, dcs: null, tones: [], split: null, maxOffsetMhz: null, steps: [], scanLists: null, powers: '', programming: '', banks: '', bankSize: null, bankWord: '', numberFrom: 1, bankInLabel: true, settings: {} };

export class ProfileError extends Error {}

const ranges = (text: string, what: string): [number, number][] => {
  const out: [number, number][] = [];
  for (const part of text.split(/[,;]/).map((p) => p.trim()).filter(Boolean)) {
    const m = part.replace(/\s*mhz$/i, '').match(/^(\d+(?:\.\d+)?)\s*(?:-|to|–)\s*(\d+(?:\.\d+)?)$/i);
    const lo = m ? Number(m[1]) : NaN, hi = m ? Number(m[2]) : NaN;
    if (!(lo >= 0 && hi > lo && hi <= 100_000)) throw new ProfileError(`${what}: "${part}" is not a range in MHz like 144-148`);
    out.push([Math.round(lo * 1e6), Math.round(hi * 1e6)]);
  }
  return out;
};
/** `tx` of a stored profile that cannot be read: its limits are not known to be none. */
export const UNREADABLE_TX = 'unreadable';
/** No range at all means no known limit, so a text that cannot be read gives one that holds no frequency. */
export const txRanges = (p: RigProfile): [number, number][] => { try { return ranges(p.tx, 'transmit ranges'); } catch { return [[NaN, NaN]]; } };

const bool = (v: unknown): boolean | null => (v === true || v === 'true' || v === 1 ? true : v === false || v === 'false' || v === 0 ? false : null);
const n = (v: unknown, what: string, min = 0, max = 1e6): number | null => {
  if (v === undefined || v === null || v === '') return null;
  const x = Number(v);
  if (!Number.isFinite(x) || x < min || x > max) throw new ProfileError(`${what} must be a number from ${min} to ${max}`);
  return x;
};
const words = (v: unknown, max: number) => (v === undefined || v === null ? '' : String(v).trim().slice(0, max).trimEnd());

/** A profile from a request body, on top of what is stored. Throws ProfileError on a value it cannot use. */
export function readProfile(b: unknown, base: RigProfile = EMPTY_PROFILE): RigProfile {
  if (b === undefined || b === null) return base;
  if (typeof b !== 'object' || Array.isArray(b)) throw new ProfileError('profile must be an object');
  const o = b as Record<string, unknown>;
  const has = (k: string) => k in o;
  const tx = has('tx') ? words(o.tx, 300) : base.tx;
  const out: RigProfile = {
    nameLen: has('nameLen') ? n(o.nameLen, 'nameLen', 0, 64) : base.nameLen,
    tx: ranges(tx, 'transmit ranges').map(([lo, hi]) => `${lo / 1e6}-${hi / 1e6}`).join(', '),
    memModes: has('memModes') ? [...new Set((Array.isArray(o.memModes) ? o.memModes : String(o.memModes ?? '').split(/[,;\s]+/)).map((x) => String(x).trim().toUpperCase()).filter(Boolean))].slice(0, 30) : base.memModes,
    ctcss: has('ctcss') ? bool(o.ctcss) : base.ctcss,
    dcs: has('dcs') ? bool(o.dcs) : base.dcs,
    tones: has('tones') ? [...new Set((Array.isArray(o.tones) ? o.tones : String(o.tones ?? '').split(/[,;\s]+/)).filter((x) => x !== '' && x !== null).map((x) => n(x, 'tones', 33, 300)!))].sort((a, b) => a - b).slice(0, 60) : base.tones,
    split: has('split') ? bool(o.split) : base.split,
    maxOffsetMhz: has('maxOffsetMhz') ? n(o.maxOffsetMhz, 'maxOffsetMhz', 0, 10_000) : base.maxOffsetMhz,
    steps: has('steps') ? (Array.isArray(o.steps) ? o.steps : String(o.steps ?? '').split(/[,;\s]+/)).filter((x) => x !== '' && x !== null).map((x) => n(x, 'steps', 0.001, 10_000)!).slice(0, 40) : base.steps,
    scanLists: has('scanLists') ? n(o.scanLists, 'scanLists', 0, 1000) : base.scanLists,
    powers: has('powers') ? words(o.powers, 200) : base.powers,
    programming: has('programming') ? words(o.programming, 200) : base.programming,
    banks: has('banks') ? bankNames(words(o.banks, 200)).join(',') : base.banks,
    bankSize: has('bankSize') ? n(o.bankSize, 'bankSize', 1, 10_000) : base.bankSize,
    bankWord: has('bankWord') ? words(o.bankWord, 40) : base.bankWord,
    numberFrom: has('numberFrom') ? (Number(o.numberFrom) === 0 ? 0 : 1) : base.numberFrom,
    bankInLabel: has('bankInLabel') ? bool(o.bankInLabel) !== false : base.bankInLabel,
    settings: has('settings') ? readSettingsDef(o.settings) : base.settings,
  };
  if (out.bankSize !== null) out.bankSize = Math.trunc(out.bankSize);
  if (out.banks && !out.bankSize) throw new ProfileError('banks need bankSize: how many channels each bank holds');
  if (out.nameLen !== null) out.nameLen = Math.trunc(out.nameLen);
  if (out.scanLists !== null) out.scanLists = Math.trunc(out.scanLists);
  return out;
}
/** "A-E" or "A,B,C" or "1-9" into the bank names in order. */
export function bankNames(text: string): string[] {
  const t = text.trim();
  if (!t) return [];
  const r = t.match(/^([A-Z0-9])\s*-\s*([A-Z0-9])$/i);
  if (r) {
    const [a, b] = [r[1]!.toUpperCase().charCodeAt(0), r[2]!.toUpperCase().charCodeAt(0)];
    if (b < a || b - a > 40) throw new ProfileError(`banks: "${t}" is not a range like A-E`);
    return Array.from({ length: b - a + 1 }, (_, i) => String.fromCharCode(a + i));
  }
  const out = t.split(/[,;\s]+/).map((x) => x.trim()).filter(Boolean);
  if (out.length > 100 || out.some((x) => x.length > 6)) throw new ProfileError('banks: up to 100 names of at most 6 characters');
  return out;
}
function readSettingsDef(v: unknown): Record<string, string[]> {
  if (v === undefined || v === null || v === '') return {};
  if (typeof v !== 'object' || Array.isArray(v)) throw new ProfileError('settings must be an object: { "power": ["High", "Low"], ... }');
  const out: Record<string, string[]> = {};
  for (const [k, vals] of Object.entries(v as Record<string, unknown>).slice(0, 40)) {
    const key = k.trim().slice(0, 40).trimEnd();
    if (!key) continue;
    out[key] = (Array.isArray(vals) ? vals : []).map((x) => String(x).trim().slice(0, 60).trimEnd()).filter(Boolean).slice(0, 60);
  }
  return out;
}

type Numbering = Pick<RigProfile, 'banks' | 'bankSize'> & Partial<Pick<RigProfile, 'numberFrom' | 'bankInLabel'>>;
/** How a radio shows a channel: "A23" with banks it names in the channel (A-E of 99), else the plain number, counted
 * from 0 on a radio that starts there. Channel numbers in W1GIV always start at 1. */
export function channelLabel(p: Numbering, ch: number): string {
  const from = p.numberFrom ?? 1;
  const names = p.banks ? p.banks.split(',') : [];
  if (!names.length || !p.bankSize || p.bankInLabel === false) return String(ch - 1 + from).padStart(3, '0');
  const b = Math.floor((ch - 1) / p.bankSize), i = ((ch - 1) % p.bankSize) + from;
  const w = String(p.bankSize - 1 + from).length;
  return b >= 0 && b < names.length ? `${names[b]}${String(i).padStart(w, '0')}` : String(ch);
}
/** "A23" (or the plain number the radio shows) back into the channel number, or null when it is not one of the
 * radio's channels. */
export function channelFromLabel(p: Numbering, label: string): number | null {
  const from = p.numberFrom ?? 1;
  const t = label.trim().toUpperCase();
  if (/^\d+$/.test(t)) return Number(t) + 1 - from >= 1 ? Number(t) + 1 - from : null;
  const names = p.banks ? p.banks.split(',').map((x) => x.toUpperCase()) : [];
  if (!p.bankSize || p.bankInLabel === false) return null;
  for (let b = 0; b < names.length; b++) {
    if (t.startsWith(names[b]!) && /^\d+$/.test(t.slice(names[b]!.length))) {
      const i = Number(t.slice(names[b]!.length)) + 1 - from;
      return i >= 1 && i <= p.bankSize ? b * p.bankSize + i : null;
    }
  }
  return null;
}
/** Which of the radio's own banks a channel is in (0 = the first), or null on a radio without banks. */
export function bankIndex(p: Pick<RigProfile, 'banks' | 'bankSize'>, ch: number): number | null {
  if (!p.banks || !p.bankSize) return null;
  return Math.floor((ch - 1) / p.bankSize);
}

/** Channel settings as sent: only keys the profile names (any key when it names none), values from its list. */
export function readChannelSettings(v: unknown, p: RigProfile): Record<string, string> {
  if (v === undefined || v === null || v === '') return {};
  if (typeof v !== 'object' || Array.isArray(v)) throw new ProfileError('channel settings must be an object');
  const out: Record<string, string> = {};
  const known = Object.keys(p.settings);
  for (const [k, raw] of Object.entries(v as Record<string, unknown>).slice(0, 40)) {
    const val = String(raw ?? '').trim().slice(0, 60);
    if (!val) continue;
    if (known.length && !known.includes(k)) throw new ProfileError(`this radio has no channel setting "${k}" (it has ${known.join(', ')})`);
    const allowed = p.settings[k] ?? [];
    if (allowed.length && !allowed.includes(val)) throw new ProfileError(`${k} must be one of ${allowed.join(', ')}`);
    out[k.slice(0, 40)] = val;
  }
  return out;
}

/** The levels a profile's power text names with their watts: "LOW 1 <20 mW, MID 2 W, HIGH 5 W" gives LOW1 0.02, MID 2,
 * HIGH 5 (the key is the level without spaces or punctuation, upper case). A level without a figure ("USER") is left out. */
export function powerLevels(powers: string): Map<string, number> {
  const out = new Map<string, number>();
  for (const part of powers.split(',')) {
    const m = part.trim().match(/^(.*?)\s*<?\s*(\d+(?:\.\d+)?)\s*(mW|W)$/i);
    if (m && m[1]) out.set(levelKey(m[1]), m[3].toLowerCase() === 'mw' ? +m[2] / 1000 : +m[2]);
  }
  return out;
}
const levelKey = (s: string) => s.toUpperCase().replace(/[^A-Z0-9]/g, '');

/** A channel's power level as CHIRP's Power column takes it, in watts ("5W", "0.125W"): CHIRP refuses a row whose Power
 * is a level name such as "HIGH". Watts as given pass through; a level the profile cannot place gives undefined. */
export function levelWatts(level: string | undefined, powers: string): string | undefined {
  if (!level) return undefined;
  const w = level.trim().match(/^(\d+(?:\.\d+)?)\s*(mW|W)?$/i);
  const watts = w ? (w[2]?.toLowerCase() === 'mw' ? +w[1] / 1000 : +w[1]) : powerLevels(powers).get(levelKey(level));
  return watts === undefined || !(watts > 0) ? undefined : `${+watts.toFixed(3)}W`;
}

/** The reverse, for a CHIRP CSV read into a radio: watts ("5W", "5.0W", "0.125W") to the nearest level this radio's
 * profile lists in its power setting; a level name it already lists stays as it is. */
export function wattsLevel(power: string | undefined, p: Pick<RigProfile, 'powers' | 'settings'>): string | undefined {
  if (!power) return undefined;
  const allowed = p.settings.power ?? [];
  if (allowed.includes(power)) return power;
  const w = power.trim().match(/^(\d+(?:\.\d+)?)\s*(mW|W)?$/i);
  if (!w) return undefined;
  const watts = w[2]?.toLowerCase() === 'mw' ? +w[1] / 1000 : +w[1];
  const levels = powerLevels(p.powers);
  let best: string | undefined; let gap = Infinity;
  for (const name of allowed) {
    const lw = levels.get(levelKey(name));
    if (lw === undefined) continue;
    const d = Math.abs(Math.log(lw / watts));
    if (d < gap) { gap = d; best = name; }
  }
  return best;
}

/** Empty or absent: not known, no limits. Text that is there and does not read: the radio transmits nowhere. */
export function parseStoredProfile(json: string | null | undefined): RigProfile {
  if (!json) return { ...EMPTY_PROFILE };
  try { return readProfile(JSON.parse(json)); } catch { return { ...EMPTY_PROFILE, tx: UNREADABLE_TX }; }
}

// ---------- short names ----------

const VOWELS = /(?<=\w)[aeiou]/g;
/**
 * A name cut to `len` characters for a radio's display, keeping what tells channels apart: a trailing channel number
 * stays whole, words lose their inner vowels before anything is cut, then spaces go. Unique among `taken` (a digit
 * replaces the last character when it would repeat one). Never longer than `len`.
 */
export function shortName(name: string, len: number, taken: Set<string> = new Set()): string {
  const clean = name.replace(/\s+/g, ' ').trim();
  if (len <= 0) return '';
  const fit = (s: string) => {
    if (s.length <= len) return s;
    // a frequency in the name ("N0CALL Springfield 447.125") repeats what the radio shows anyway: it goes first
    const noMhz = s.split(' ').filter((w) => !/^\d+\.\d+$/.test(w)).join(' ');
    if (noMhz && noMhz !== s) s = noMhz;
    if (s.length <= len) return s;
    // a trailing channel number ("Fire Main 12") stays whole
    const m = s.match(/^(.*\S)\s(\d{1,3}[A-Z]?)$/i);
    const tail = m && m[2]!.length < len - 1 ? m[2]! : '';
    const head = tail ? m![1]! : s;
    const room = len - tail.length - (tail ? 1 : 0);
    let h = head;
    if (h.length > room) h = h.split(' ').map((w, i) => (i === 0 ? w : w.replace(VOWELS, ''))).join(' ');
    // keep the spaces when the first word leaves room for a few letters of the next, else run the words together
    const first = h.split(' ')[0]!;
    if (h.length > room && first.length + 4 > room) h = h.replace(/ /g, '');
    h = h.slice(0, room).trimEnd();
    return tail ? `${h} ${tail}` : h;
  };
  const s = fit(clean);
  if (!taken.has(s.toUpperCase())) return s;
  for (let i = 2; i < 100; i++) {
    const suffix = String(i);
    const t = s.slice(0, Math.max(0, len - suffix.length)) + suffix;
    if (!taken.has(t.toUpperCase())) return t;
  }
  return s;
}

// ---------- does an entry fit a radio ----------

export interface FitEntry { name: string; freq: number; mode: string; offset: number; tone: number | null; ctone?: number | null; notes: string; toneMode?: string; crossMode?: string; duplex?: string }
export interface FitRig { modes: string[]; coverage: [number, number][]; profile: RigProfile; kind: string }
export interface Fit {
  /** Why the radio cannot hold it, or null. */
  refuse: string | null;
  /** The radio receives it but must not transmit there (outside its transmit ranges, a receiver, or the channel
   * cannot carry what transmitting needs: the tone, the split, the offset). */
  rxOnly: boolean;
  /** The radio's channel carries no tone or DCS: it hears everything on the frequency and is written without one. */
  noTone: boolean;
  /** Things that hold but are worth knowing (stored as wide FM, for instance). */
  warnings: string[];
}

/** The rig mode a memory needs when the radio's memory modes are not known: USB/LSB need SSB, NFM and WFM need FM. */
const NEEDS: Record<string, string> = { USB: 'SSB', LSB: 'SSB', NFM: 'FM', WFM: 'FM', DSTAR: 'DV', 'D-STAR': 'DV', YSF: 'C4FM' };
const ALIAS: Record<string, string> = { DSTAR: 'DV', 'D-STAR': 'DV', YSF: 'C4FM' };
const covers = (rs: [number, number][], hz: number) => !rs.length || rs.some(([lo, hi]) => hz >= lo && hz <= hi);
const mhz = (hz: number) => (hz / 1e6).toFixed(4).replace(/0+$/, '').replace(/\.$/, '');

export function fitFor(rig: FitRig, m: FitEntry): Fit {
  const warnings: string[] = [];
  const p = rig.profile;
  const no = (refuse: string): Fit => ({ refuse, rxOnly: false, noTone: false, warnings });
  if (!covers(rig.coverage, m.freq)) return no(`it does not receive ${mhz(m.freq)} MHz`);
  const mode = ALIAS[m.mode.toUpperCase()] ?? m.mode.toUpperCase();
  if (p.memModes.length) {
    if (!p.memModes.includes(mode)) {
      if (mode === 'NFM' && p.memModes.includes('FM')) warnings.push('stored as FM (wide): narrow FM sounds quieter on it');
      else return no(`its memories do not store ${mode}`);
    }
  } else if (rig.modes.length) {
    const need = NEEDS[mode] ?? mode;
    if (!rig.modes.map((x) => x.toUpperCase()).includes(need)) return no(`it has no ${need}`);
  }
  // What the channel cannot carry does not stop it listening: a tone or DCS only opens the squelch (without it the
  // channel hears everything there) and opens a repeater; a split or a long offset only matters to transmit. Such a
  // channel is kept receive only on that radio, so it never keys into a repeater it cannot open or on a wrong frequency.
  let rxOnly = false;
  let noTone = false;
  const txOff = (why: string) => { rxOnly = true; warnings.push(why); };
  const dcs = m.toneMode === 'DTCS' || (m.toneMode === 'Cross' && /DTCS/.test(m.crossMode ?? '')) || /^DTCS/.test(chirpToneNote(m.notes) ?? '');
  const ctcss = (m.tone && (m.toneMode === 'Tone' || m.toneMode === 'TSQL')) || (m.toneMode === 'Cross' && /Tone/.test(m.crossMode ?? ''));
  const transmits = !noTransmit(m);
  const missing = [m.tone, m.toneMode === 'TSQL' || m.toneMode === 'Cross' ? m.ctone ?? null : null].filter((t): t is number => !!t && p.tones.length > 0 && !p.tones.includes(t));
  if (ctcss && p.ctcss === false) { noTone = true; warnings.push('stored without its CTCSS tone (its memories hold none): it hears everything there'); }
  else if (ctcss && missing.length) { noTone = true; warnings.push(`stored without its tone: it has no ${missing[0]!.toFixed(1)} Hz`); }
  if (dcs && p.dcs === false) { noTone = true; warnings.push('stored without its DCS code (its memories hold none): it hears everything there'); }
  // the code may also come from an old entry's notes, with no tone mode set
  if (noTone && transmits) rxOnly = true;
  if (transmits && m.duplex === 'split' && p.split === false) txOff('receive only on it: its memories hold no split (odd) transmit frequency');
  if (transmits && m.offset && p.maxOffsetMhz !== null && Math.abs(m.offset) > p.maxOffsetMhz * 1e6) txOff(`receive only on it: its largest offset is ${p.maxOffsetMhz} MHz`);
  if (transmits) {
    const tx = txRanges(p);
    if (rig.kind === 'receiver') rxOnly = true;
    else if (p.tx === UNREADABLE_TX) txOff('receive only on it: its stored profile cannot be read, save its profile again');
    else if (tx.length && !covers(tx, m.freq + m.offset)) txOff(`receive only on it: it does not transmit on ${mhz(m.freq + m.offset)} MHz`);
  }
  if (noTone && rxOnly && rig.kind !== 'receiver' && !warnings.some((w) => w.startsWith('receive only'))) warnings.push('receive only on it: without the tone it cannot open that repeater');
  if (p.nameLen === 0) warnings.push('it stores no names');
  return { refuse: null, rxOnly, noTone, warnings };
}

// ---------- home, distance, bearing ----------

export interface Point { lat: number; lon: number }

/** "41.78, -87.73" into a point, or null. */
export function parseLatLon(v: string | undefined): Point | null {
  const m = (v ?? '').trim().match(/^(-?\d+(?:\.\d+)?)\s*[, ]\s*(-?\d+(?:\.\d+)?)$/);
  if (!m) return null;
  const lat = Number(m[1]), lon = Number(m[2]);
  return Math.abs(lat) <= 90 && Math.abs(lon) <= 180 ? { lat, lon } : null;
}

/**
 * Where distances on the Memories page are measured from: W1GIV_HOME_LATLON when set, else the centre of the grid of
 * the current home station (fixed, not an archive, no end date). Null when neither is known.
 */
export function homePoint(log: Log, env: NodeJS.ProcessEnv = process.env): (Point & { from: 'setting' | 'grid' }) | null {
  const set = parseLatLon(env.W1GIV_HOME_LATLON);
  if (set) return { ...set, from: 'setting' };
  const st = log.stationList.find((s) => s.kind === 'fixed' && !s.archive && !s.to) ?? log.stationList.find((s) => !s.archive) ?? log.stationList[0];
  const g = st ? gridToLatLon(st.grid) : null;
  return g ? { ...g, from: 'grid' } : null;
}

/** Statute miles (one decimal) and bearing (whole degrees) from home. */
export function fromHome(home: Point | null, at: Point | null): { miles: number; bearing: number } | null {
  if (!home || !at) return null;
  const p = pathTo(home, at);
  return { miles: Math.round((p.km / 1.609344) * 10) / 10, bearing: Math.round(p.bearing) % 360 };
}
