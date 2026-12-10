// CHIRP CSV in and out. CHIRP's columns: Location, Name, Frequency (MHz), Duplex ('', '+', '-', 'split', 'off'),
// Offset (MHz; the TX frequency when Duplex is 'split'), Tone ('', 'Tone', 'TSQL', 'DTCS', 'Cross'), rToneFreq,
// cToneFreq, DtcsCode, DtcsPolarity, RxDtcsCode, CrossMode, Mode, TStep, Skip, Power, Comment, URCALL, RPT1CALL,
// RPT2CALL, DVCODE. We keep location, name, frequency, offset, CTCSS tone, mode and comment.
//
// Two CHIRP settings have no field here and must not be lost silently: Duplex 'off' (transmit inhibited) becomes a
// receive-only entry marked in its notes, which the memory writer refuses to put in a radio as a normal channel;
// DTCS and Cross tone modes are kept in the notes and the writer warns about them.
import { bandFromFreq } from '../../qso.js';

/** Notes prefix of a channel CHIRP had with Duplex 'off' (TX inhibited). */
export const RX_ONLY_NOTE = 'RX only (CHIRP Duplex off)';
/** Notes prefix of a channel whose CHIRP tone mode (DTCS, Cross) is not kept in the tone fields. */
export const TONE_NOTE = 'CHIRP tone mode';

export const isRxOnly = (notes: string | undefined): boolean => (notes ?? '').startsWith(RX_ONLY_NOTE);
/** The CHIRP tone mode named in the notes ("DTCS 023 NN", "Cross Tone->DTCS"), or null. */
export const chirpToneNote = (notes: string | undefined): string | null => (notes ?? '').match(new RegExp(`${TONE_NOTE} ([^;]+)`))?.[1]?.trim() ?? null;

const inBand = (hz: number) => !!bandFromFreq(String(hz / 1e6));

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
  const lines = text.replace(/^﻿/, '').split(/\r?\n/).filter((l) => l.trim());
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
    const rawMode = col('mode') || 'FM';
    const mode = rawMode === 'NFM' ? 'FM' : rawMode;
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

const HEAD = ['Location', 'Name', 'Frequency', 'Duplex', 'Offset', 'Tone', 'rToneFreq', 'cToneFreq', 'DtcsCode', 'DtcsPolarity',
  'RxDtcsCode', 'CrossMode', 'Mode', 'TStep', 'Skip', 'Power', 'Comment', 'URCALL', 'RPT1CALL', 'RPT2CALL', 'DVCODE'];

/** A CSV cell. One a spreadsheet would run as a formula ("=1+1") starts with an apostrophe, which reading takes off. */
const q = (t: string) => { const s = /^['=+\-@\t\r]/.test(t) ? `'${t}` : t; return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s; };
const unq = (s: string) => (/^'['=+\-@]/.test(s) ? s.slice(1) : s);

/** Write CHIRP CSV; `location` is the channel number to use for each row. */
export function writeChirp(rows: (MemoryInput & { location: number })[]): string {
  const lines = [HEAD.join(',')];
  for (const r of rows) {
    const duplex = isRxOnly(r.notes) ? 'off' : r.offset > 0 ? '+' : r.offset < 0 ? '-' : '';
    const tone = r.tone && r.toneMode ? r.toneMode : '';
    const toneStr = (r.tone ?? 88.5).toFixed(1);
    lines.push([
      String(r.location), q(r.name), (r.freq / 1e6).toFixed(6), duplex, (Math.abs(r.offset) / 1e6).toFixed(6), tone,
      toneStr, toneStr, '023', 'NN', '023', 'Tone->Tone', r.mode, '5.00', '', '', q(r.notes), '', '', '', '',
    ].join(','));
  }
  return lines.join('\r\n') + '\r\n';
}
