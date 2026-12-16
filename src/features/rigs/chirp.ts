// CHIRP CSV in and out. CHIRP's columns: Location, Name, Frequency (MHz), Duplex ('', '+', '-', 'split', 'off'),
// Offset (MHz; the TX frequency when Duplex is 'split'), Tone ('', 'Tone', 'TSQL', 'DTCS', 'Cross'), rToneFreq,
// cToneFreq, DtcsCode, DtcsPolarity, RxDtcsCode, CrossMode, Mode, TStep, Skip, Power, Comment, URCALL, RPT1CALL,
// RPT2CALL, DVCODE. We keep location, name, frequency, offset, CTCSS tone, mode and comment.
//
// Two CHIRP settings have no field here and must not be lost silently: Duplex 'off' (transmit inhibited) becomes a
// receive-only entry marked in its notes, which the memory writer refuses to put in a radio as a normal channel;
// DTCS and Cross tone modes are kept in the notes and the writer warns about them.
//
// Written out, a channel the operator may not transmit on gets Duplex 'off', so a handheld that would key anywhere
// (most cheap ones) cannot: receive-only entries, and every channel outside the amateur bands (police, air, rail,
// marine, GMRS) or whose transmit frequency is. A DTCS code kept in the notes is written back as CHIRP's DTCS.
import { bandFromFreq } from '../../qso.js';

/** Notes prefix of a channel CHIRP had with Duplex 'off' (TX inhibited). */
export const RX_ONLY_NOTE = 'RX only (CHIRP Duplex off)';
/** Notes prefix of a channel whose CHIRP tone mode (DTCS, Cross) is not kept in the tone fields. */
export const TONE_NOTE = 'CHIRP tone mode';

export const isRxOnly = (notes: string | undefined): boolean => (notes ?? '').startsWith(RX_ONLY_NOTE);
/** The CHIRP tone mode named in the notes ("DTCS 023 NN", "Cross Tone->DTCS"), or null. */
export const chirpToneNote = (notes: string | undefined): string | null => (notes ?? '').match(new RegExp(`${TONE_NOTE} ([^;]+)`))?.[1]?.trim() ?? null;

/** ADIF names 8 m, 5 m and 4 m, but they are not US amateur bands (40 to 45 MHz is public safety low band). */
const NOT_US = new Set(['8M', '5M', '4M']);
const inBand = (hz: number) => { const b = bandFromFreq(String(hz / 1e6)); return !!b && !NOT_US.has(b); };

export interface MemoryInput {
  name: string;
  /** Hz */
  freq: number;
  mode: string;
  /** Hz, signed: TX = freq + offset. 0 = simplex. */
  offset: number;
  /** '' | 'Tone' (encode only) | 'TSQL' (encode and decode) */
  toneMode: string;
  /** CTCSS Hz, null when none */
  tone: number | null;
  group: string;
  notes: string;
  /** The CHIRP Location (channel) the row came from, when the CSV had one. */
  location?: number;
}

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
    if (dup === 'split' && off > 0 && !inBand(off)) {
      rejected.push(`${name}: its split TX frequency ${(off / 1e6).toFixed(4)} MHz is outside the amateur bands`);
      continue;
    }
    const toneCol = col('tone');
    const toneMode = toneCol === 'Tone' || toneCol === 'TSQL' ? toneCol : '';
    const toneHz = Number(toneMode === 'TSQL' ? col('ctonefreq') || col('rtonefreq') : col('rtonefreq'));
    const rawMode = (col('mode') || 'FM').toUpperCase();
    const mode = FROM_CHIRP[rawMode] ?? rawMode;
    let notes = unq(col('comment'));
    if (toneCol === 'DTCS' && !chirpToneNote(notes)) notes = join(`${TONE_NOTE} DTCS ${col('dtcscode') || '?'} ${col('dtcspolarity')}`.trim(), notes);
    if (toneCol === 'Cross' && !chirpToneNote(notes)) notes = join(`${TONE_NOTE} Cross ${col('crossmode') || '?'}`.trim(), notes);
    if (dup === 'off' && !isRxOnly(notes)) notes = join(RX_ONLY_NOTE, notes);
    const loc = col('location');
    const location = /^\d+$/.test(loc) ? Number(loc) : undefined;
    out.push({
      name, freq, mode, offset, toneMode,
      tone: toneMode && toneHz > 0 ? toneHz : null,
      group: offset ? 'Repeaters' : 'Simplex', notes,
      ...(location !== undefined ? { location } : {}),
    });
  }
  return out;
}

const join = (a: string, b: string) => (b ? `${a}; ${b}` : a);

/** Library modes CHIRP names otherwise; NFM (12.5 kHz) stays NFM: most public safety and rail channels are narrow. */
const TO_CHIRP: Record<string, string> = { DSTAR: 'DV', 'D-STAR': 'DV', C4FM: 'DN', YSF: 'DN', NXDN: 'DIG' };
const FROM_CHIRP: Record<string, string> = { DN: 'C4FM' };

/** True when the operator may not transmit on this channel: marked receive only, or outside the amateur bands. */
export function noTransmit(m: { freq: number; offset: number; notes: string }): boolean {
  return isRxOnly(m.notes) || !inBand(m.freq) || (m.offset !== 0 && !inBand(m.freq + m.offset));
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
export function writeChirp(rows: (MemoryInput & { location: number })[], watts?: number | null): string {
  const lines = [HEAD.join(',')];
  const power = `${watts && watts > 0 ? +watts.toFixed(1) : 50}W`;
  for (const r of rows) {
    const off = noTransmit(r);
    const duplex = off ? 'off' : r.offset > 0 ? '+' : r.offset < 0 ? '-' : '';
    const dtcs = chirpToneNote(r.notes)?.match(/^DTCS (\d{3}) ?([NR]{2})?$/);
    const tone = dtcs ? 'DTCS' : r.tone && r.toneMode ? r.toneMode : '';
    const toneStr = (r.tone ?? 88.5).toFixed(1);
    const code = dtcs?.[1] ?? '023';
    lines.push([
      String(r.location), q(r.name), (r.freq / 1e6).toFixed(6), duplex, (off ? 0 : Math.abs(r.offset) / 1e6).toFixed(6), tone,
      toneStr, toneStr, code, dtcs?.[2] ?? 'NN', code, 'Tone->Tone', TO_CHIRP[r.mode.toUpperCase()] ?? r.mode, '5.00', '', power, q(r.notes), '', '', '', '',
    ].join(','));
  }
  return lines.join('\r\n') + '\r\n';
}
