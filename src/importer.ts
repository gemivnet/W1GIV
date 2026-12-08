// Importing ADIF logs (logger exports, WSJT-X, old eQSL/QRZ dumps) into the local log.

import { readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { parseAdif } from './adif.js';
import type { Log } from './db.js';

export interface ImportSummary {
  file: string;
  records: number;
  added: number;
  merged: number;
  skipped: number;
  byStation: Record<string, number>;
}

export function importAdifText(log: Log, text: string, source: string): ImportSummary {
  const { records } = parseAdif(text);
  const sum: ImportSummary = { file: source, records: records.length, added: 0, merged: 0, skipped: 0, byStation: {} };
  log.db.exec('BEGIN');
  try {
    for (const rec of records) {
      const r = log.addQso(rec, source);
      if (!r) { sum.skipped++; continue; }
      if (r.created) sum.added++; else sum.merged++;
      sum.byStation[r.station] = (sum.byStation[r.station] ?? 0) + 1;
    }
    log.db.exec('COMMIT');
  } catch (e) {
    log.db.exec('ROLLBACK');
    throw e;
  }
  log.event('import', true, `${source}: ${sum.added} added, ${sum.merged} already in the log, ${sum.skipped} unusable`, sum);
  return sum;
}

export function importAdifFile(log: Log, path: string): ImportSummary {
  return importAdifText(log, readFileSync(path, 'latin1'), `import:${basename(path)}`);
}
