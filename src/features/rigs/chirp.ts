// CHIRP CSV in and out. CHIRP's columns: Location, Name, Frequency (MHz), Duplex ('', '+', '-', 'split', 'off'),
// Offset (MHz; the TX frequency when Duplex is 'split'), Tone ('', 'Tone', 'TSQL', 'DTCS', 'Cross'), rToneFreq,
// cToneFreq, DtcsCode, DtcsPolarity, RxDtcsCode, CrossMode, Mode, TStep, Skip, Power, Comment, URCALL, RPT1CALL,
// RPT2CALL, DVCODE. Every column is kept in a field of its own, so a channel comes back out as it went in.
//
// Duplex 'off' (transmit inhibited) is a receive-only entry, which the memory writer refuses to put in a radio as a
// normal channel. Power is a per-radio channel setting, not part of the entry. Older logs kept DTCS, Cross and Duplex
// off in the notes (RX_ONLY_NOTE, TONE_NOTE): the rigs schema moves them into the fields, and the reader still
// honours a note left behind.
//
// Written out, a channel the operator may not transmit on gets Duplex 'off', so a handheld that would key anywhere
// (most cheap ones) cannot: receive-only entries, entries outside that radio's transmit ranges, and every channel
// outside the amateur bands (police, air, rail, marine, GMRS) or whose transmit frequency is.
import { bandFromFreq } from '../../qso.js';

/** Notes prefix of a channel CHIRP had with Duplex 'off' (TX inhibited). */
export const RX_ONLY_NOTE = 'RX only (CHIRP Duplex off)';
/** Notes prefix of a channel whose CHIRP tone mode (DTCS, Cross) is not kept in the tone fields. */
export const TONE_NOTE = 'CHIRP tone mode';

export const isRxOnly = (notes: string | undefined, duplex?: string): boolean => duplex === 'off' || (notes ?? '').startsWith(RX_ONLY_NOTE);
/** The CHIRP tone mode named in the notes ("DTCS 023 NN", "Cross Tone->DTCS"), or null. */
export const chirpToneNote = (notes: string | undefined): string | null => (notes ?? '').match(new RegExp(`${TONE_NOTE} ([^;]+)`))?.[1]?.trim() ?? null;

/** ADIF names 8 m, 5 m and 4 m, but they are not US amateur bands (40 to 45 MHz is public safety low band). */
const NOT_US = new Set(['8M', '5M', '4M']);
const inBand = (hz: number) => { const b = bandFromFreq(String(hz / 1e6)); return !!b && !NOT_US.has(b); };

export const TONE_MODES = ['', 'Tone', 'TSQL', 'DTCS', 'Cross'] as const;
export const DUPLEXES = ['', '+', '-', 'split', 'off'] as const;
export const POLARITIES = ['NN', 'NR', 'RN', 'RR'] as const;
export const CROSS_MODES = ['Tone->Tone', 'Tone->DTCS', 'DTCS->Tone', '->Tone', '->DTCS', 'DTCS->', 'DTCS->DTCS'] as const;
export const SKIPS = ['', 'S', 'P'] as const;
/** The 104 standard DCS codes (octal, as radios show them). */
export const DTCS_CODES = [23, 25, 26, 31, 32, 36, 43, 47, 51, 53, 54, 65, 71, 72, 73, 74, 114, 115, 116, 122, 125, 131, 132, 134, 143,
  145, 152, 155, 156, 162, 165, 172, 174, 205, 212, 223, 225, 226, 243, 244, 245, 246, 251, 252, 255, 261, 263, 265, 266, 271, 274,
  306, 311, 315, 325, 331, 332, 343, 346, 351, 356, 364, 365, 371, 411, 412, 413, 423, 431, 432, 445, 446, 452, 454, 455, 462, 464,
  465, 466, 503, 506, 516, 523, 526, 532, 546, 565, 606, 612, 624, 627, 631, 632, 654, 662, 664, 703, 712, 723, 731, 732, 734, 743, 754];

/**
 * Everything a radio memory holds that does not depend on which radio it is in (CHIRP's columns plus what Icoms keep):
 * tones both ways, DCS both ways with polarity, cross modes, duplex with split and off, data mode, filter, step, skip,
 * and D-STAR routing. Per-radio things (power, scan lists, compander...) live on the radio's slot, not here.
 */
export interface MemoryInput {
  name: string;
  /** Hz */
  freq: number;
  mode: string;
  /** Hz, signed: TX = freq + offset. 0 = simplex. With duplex 'split' it is the TX frequency minus freq. */
  offset: number;
  /** '' | 'Tone' (encode) | 'TSQL' (encode and decode) | 'DTCS' | 'Cross' */
  toneMode: string;
  /** CTCSS Hz sent (CHIRP rToneFreq), null when none */
  tone: number | null;
  group: string;
  notes: string;
  /** CTCSS Hz decoded (CHIRP cToneFreq); null = the same as tone */
  ctone?: number | null;
  /** DCS code sent and decoded (octal digits read as a number: 23 is D023) */
  dtcs?: number | null;
  rxDtcs?: number | null;
  /** NN, NR, RN, RR ('' = NN) */
  dtcsPolarity?: string;
  /** CHIRP cross mode, used with toneMode Cross */
  crossMode?: string;
  /** '' | '+' | '-' | 'split' | 'off' (off = never transmits). '' with an offset reads as + or -. */
  duplex?: string;
  /** Icom data mode (USB-D and the like) */
  dataMode?: boolean;
  /** Receive filter 1 to 3 (Icom FIL1-3), null = the radio's default */
  filter?: number | null;
  /** Tuning step, kHz */
  tstep?: number | null;
  /** '' | 'S' (skip in scans) | 'P' (priority) */
  skip?: string;
  /** D-STAR digital code (0-99) and routing */
  dvCode?: number | null;
  urcall?: string;
  rpt1call?: string;
  rpt2call?: string;
  /** The CHIRP Location (channel) the row came from, when the CSV had one. */
  location?: number;
  /** The CHIRP Power column, when the CSV had one (kept on the radio's slot). */
  power?: string;
}

/** The DCS code as radios print it: 23 -> "023". */
export const dcs3 = (n: number | null | undefined) => String(n ?? 23).padStart(3, '0');

/** Split one CSV line, honouring double quotes ("a, b" and "" escapes). */
export function csvSplit(line: string): string[] {
  const out: string[] = [];
  let cur = '', q = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i]!;
    if (q) {
      if (ch === '"' && line[i + 1] === '"') { cur += '"'; i++; } else if (ch === '"') q = false; else cur += ch;
    } else if (ch === '"') q = true;
    else if (ch === ',') { out.push(cur); cur = ''; } else cur += ch;
  }
  out.push(cur);
  return out.map((c) => c.trim());
}

const MHZ = (s: string) => Math.round(Number(s) * 1e6);
/** The highest frequency kept, Hz: the radio spectrum ends here, and the contest log takes no higher either. */
export const MAX_HZ = 300e9;

/**
 * Parse a CHIRP CSV export. Rows without a usable frequency are skipped; rows that cannot be kept safely (a split
 * whose TX frequency is outside the amateur bands) are skipped with a reason pushed onto `rejected`.
 */
export function parseChirp(text: string, rejected: string[] = []): MemoryInput[] {
  const lines = text.replace(/^\uFEFF/, '').split(/\r?\n/).filter((l) => l.trim());
  if (lines.length < 2) return [];
  const head = csvSplit(lines[0]!).map((h) => h.toLowerCase());
  if (!head.includes('frequency')) return [];
  const out: MemoryInput[] = [];
  for (const line of lines.slice(1)) {
    const row = csvSplit(line);
    const col = (name: string) => row[head.indexOf(name)] ?? '';
    const freq = MHZ(col('frequency'));
    if (!(freq > 0)) continue;
    const dup = col('duplex');
    const off = MHZ(col('offset') || '0');
    let offset = 0;
    if (dup === '+') offset = off;
    else if (dup === '-') offset = -off;
    else if (dup === 'split' && off > 0) offset = off - freq;
    const name = unq(col('name')) || (freq / 1e6).toFixed(3);
    if (freq > MAX_HZ) { rejected.push(`${name}: its frequency is not a radio frequency (up to 300 GHz)`); continue; }
    // only a row that uses its offset: CHIRP writes something in the column of a simplex one too
    if ((dup === '+' || dup === '-' || dup === 'split') && !(Math.abs(off) <= MAX_HZ)) { rejected.push(`${name}: its offset is not a frequency in MHz`); continue; }
    if (dup === 'split' && off > 0 && !inBand(off)) {
      rejected.push(`${name}: its split TX frequency ${(off / 1e6).toFixed(4)} MHz is outside the amateur bands`);
      continue;
    }
    const toneCol = col('tone');
    const toneMode = (TONE_MODES as readonly string[]).includes(toneCol) ? toneCol : '';
    const rt = Number(col('rtonefreq')), ct = Number(col('ctonefreq'));
    // CHIRP sends rToneFreq with Tone and cToneFreq with TSQL; keep both when both mean something
    const tone = toneMode === 'TSQL' ? (ct > 0 ? ct : rt > 0 ? rt : null) : toneMode === 'Tone' || toneMode === 'Cross' ? (rt > 0 ? rt : null) : null;
    const ctone = toneMode === 'Cross' && ct > 0 ? ct : null;
    const code = (v: string) => (/^\d{1,3}$/.test(v) && DTCS_CODES.includes(Number(v)) ? Number(v) : null);
    const usesDcs = toneMode === 'DTCS' || (toneMode === 'Cross' && /DTCS/.test(col('crossmode')));
    const rawMode = (col('mode') || 'FM').toUpperCase();
    const mode = FROM_CHIRP[rawMode] ?? rawMode;
    const notes = unq(col('comment'));
    const loc = col('location');
    const location = /^\d+$/.test(loc) ? Number(loc) : undefined;
    const step = Number(col('tstep'));
    const dv = col('dvcode');
    const pol = col('dtcspolarity').toUpperCase();
    const cross = col('crossmode');
    const skip = col('skip').toUpperCase();
    const power = col('power');
    out.push({
      name, freq, mode, offset, toneMode, tone, ctone, group: offset ? 'Repeaters' : 'Simplex', notes,
      dtcs: usesDcs ? code(col('dtcscode')) : null,
      rxDtcs: usesDcs ? code(col('rxdtcscode')) : null,
      dtcsPolarity: usesDcs && (POLARITIES as readonly string[]).includes(pol) ? pol : '',
      crossMode: toneMode === 'Cross' && (CROSS_MODES as readonly string[]).includes(cross) ? cross : '',
      duplex: dup === 'off' ? 'off' : dup === 'split' && off > 0 ? 'split' : offset > 0 ? '+' : offset < 0 ? '-' : '',
      tstep: step > 0 ? step : null,
      skip: (SKIPS as readonly string[]).includes(skip) ? skip : '',
      dvCode: /^\d{1,2}$/.test(dv) ? Number(dv) : null,
      urcall: col('urcall').toUpperCase().slice(0, 8), rpt1call: col('rpt1call').toUpperCase().slice(0, 8), rpt2call: col('rpt2call').toUpperCase().slice(0, 8),
      ...(location !== undefined ? { location } : {}),
      ...(power ? { power } : {}),
    });
  }
  return out;
}


/** Library modes CHIRP names otherwise; NFM (12.5 kHz) stays NFM: most public safety and rail channels are narrow. */
const TO_CHIRP: Record<string, string> = { DSTAR: 'DV', 'D-STAR': 'DV', C4FM: 'DN', YSF: 'DN', NXDN: 'DIG' };
const FROM_CHIRP: Record<string, string> = { DN: 'C4FM' };

/** True when the operator may not transmit on this channel: marked receive only, or outside the amateur bands. */
export function noTransmit(m: { freq: number; offset: number; notes: string; duplex?: string }): boolean {
  return isRxOnly(m.notes, m.duplex) || !inBand(m.freq) || (m.offset !== 0 && !inBand(m.freq + m.offset));
}

const HEAD = ['Location', 'Name', 'Frequency', 'Duplex', 'Offset', 'Tone', 'rToneFreq', 'cToneFreq', 'DtcsCode', 'DtcsPolarity',
  'RxDtcsCode', 'CrossMode', 'Mode', 'TStep', 'Skip', 'Power', 'Comment', 'URCALL', 'RPT1CALL', 'RPT2CALL', 'DVCODE'];

/** A CSV cell. One a spreadsheet would run as a formula ("=1+1") starts with an apostrophe, which reading takes off. */
const q = (t: string) => { const s = /^['=+\-@\t\r]/.test(t) ? `'${t}` : t; return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s; };
const unq = (s: string) => (/^'['=+\-@]/.test(s) ? s.slice(1) : s);

/**
 * Write CHIRP CSV; `location` is the channel number to use for each row. `watts` fills the Power column (the radio's
 * maximum when known): CHIRP refuses a row whose Power is empty ("Invalid power specification"), so without one it gets
 * CHIRP's own default, 50 W, which an importing radio maps to its nearest level.
 */
export function writeChirp(rows: (MemoryInput & { location: number; rxOnly?: boolean; noTone?: boolean; power?: string })[], watts?: number | null): string {
  const lines = [HEAD.join(',')];
  const dflt = `${watts && watts > 0 ? +watts.toFixed(1) : 50}W`;
  for (const r of rows) {
    const off = r.rxOnly || noTransmit(r);
    const split = !off && r.duplex === 'split' && r.offset !== 0;
    const duplex = off ? 'off' : split ? 'split' : r.offset > 0 ? '+' : r.offset < 0 ? '-' : '';
    const offCol = off ? 0 : split ? (r.freq + r.offset) / 1e6 : Math.abs(r.offset) / 1e6;
    // entries from before the DCS fields kept the code in their notes ("CHIRP tone mode DTCS 432 NN")
    const legacy = !r.toneMode && !r.noTone ? chirpToneNote(r.notes)?.match(/^DTCS (\d{3}) ?([NR]{2})?$/) : null;
    const tone = legacy ? 'DTCS' : r.toneMode === 'DTCS' || r.toneMode === 'Cross' ? r.toneMode : r.tone && r.toneMode ? r.toneMode : '';
    const rt = (r.tone ?? 88.5).toFixed(1);
    const ct = (r.ctone ?? r.tone ?? 88.5).toFixed(1);
    const code = legacy?.[1] ?? dcs3(r.dtcs);
    lines.push([
      String(r.location), q(r.name), (r.freq / 1e6).toFixed(6), duplex, offCol.toFixed(6), tone,
      rt, ct, code, legacy?.[2] ?? (r.dtcsPolarity || 'NN'), legacy?.[1] ?? dcs3(r.rxDtcs ?? r.dtcs), r.crossMode || 'Tone->Tone',
      TO_CHIRP[r.mode.toUpperCase()] ?? r.mode, (r.tstep ?? 5).toFixed(2), r.skip ?? '', q(r.power || dflt), q(r.notes),
      q(r.urcall ?? ''), q(r.rpt1call ?? ''), q(r.rpt2call ?? ''), r.dvCode === null || r.dvCode === undefined ? '' : String(r.dvCode),
    ].join(','));
  }
  return lines.join('\r\n') + '\r\n';
}
