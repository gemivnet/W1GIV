// CHIRP CSV in and out. CHIRP's columns: Location, Name, Frequency (MHz), Duplex ('', '+', '-', 'split', 'off'),
// Offset (MHz; the TX frequency when Duplex is 'split'), Tone ('', 'Tone', 'TSQL', 'DTCS', 'Cross'), rToneFreq,
// cToneFreq, DtcsCode, DtcsPolarity, RxDtcsCode, CrossMode, Mode, TStep, Skip, Power, Comment, URCALL, RPT1CALL,
// RPT2CALL, DVCODE. We keep name, frequency, offset, CTCSS tone, mode and comment.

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

/** Parse a CHIRP CSV export. Rows without a usable frequency are skipped. */
export function parseChirp(text: string): MemoryInput[] {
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
    const toneCol = col('tone');
    const toneMode = toneCol === 'Tone' || toneCol === 'TSQL' ? toneCol : '';
    const toneHz = Number(toneMode === 'TSQL' ? col('ctonefreq') || col('rtonefreq') : col('rtonefreq'));
    const rawMode = col('mode') || 'FM';
    const mode = rawMode === 'NFM' ? 'FM' : rawMode;
    out.push({
      name: col('name') || (freq / 1e6).toFixed(3), freq, mode, offset, toneMode,
      tone: toneMode && toneHz > 0 ? toneHz : null,
      group: offset ? 'Repeaters' : 'Simplex', notes: col('comment'),
    });
  }
  return out;
}

const HEAD = ['Location', 'Name', 'Frequency', 'Duplex', 'Offset', 'Tone', 'rToneFreq', 'cToneFreq', 'DtcsCode', 'DtcsPolarity',
  'RxDtcsCode', 'CrossMode', 'Mode', 'TStep', 'Skip', 'Power', 'Comment', 'URCALL', 'RPT1CALL', 'RPT2CALL', 'DVCODE'];

const q = (s: string) => (/[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);

/** Write CHIRP CSV; `location` is the channel number to use for each row. */
export function writeChirp(rows: (MemoryInput & { location: number })[]): string {
  const lines = [HEAD.join(',')];
  for (const r of rows) {
    const duplex = r.offset > 0 ? '+' : r.offset < 0 ? '-' : '';
    const tone = r.tone && r.toneMode ? r.toneMode : '';
    const toneStr = (r.tone ?? 88.5).toFixed(1);
    lines.push([
      String(r.location), q(r.name), (r.freq / 1e6).toFixed(6), duplex, (Math.abs(r.offset) / 1e6).toFixed(6), tone,
      toneStr, toneStr, '023', 'NN', '023', 'Tone->Tone', r.mode, '5.00', '', '', q(r.notes), '', '', '', '',
    ].join(','));
  }
  return lines.join('\r\n') + '\r\n';
}
