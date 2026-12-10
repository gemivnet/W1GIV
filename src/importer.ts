// Importing ADIF logs (logger exports, WSJT-X, old eQSL/QRZ dumps) into the local log, and undoing an import.
//
// Every import of a file is remembered (log_imports) with the rows it added. Undo takes those out again, but only
// the ones that are still the import's alone: never a QSO LoTW has been sent, and never one another log, a paper
// card or the operator has touched since. A QSO that was in the log before the import is never removed, and details
// the file filled in on one stay (undo says how many).

import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { parseAdif } from './adif.js';
import { isSent, Log, type QsoRow } from './db.js';

export interface ImportSummary {
  file: string;
  records: number;
  added: number;
  merged: number;
  skipped: number;
  byStation: Record<string, number>;
  /** The import's number, for undo. Only a file import has one. */
  importId?: number;
  /** Of the merged ones: QSOs this file filled in a missing detail on. */
  filled?: number;
}

/** What an added row looked like right after its import. */
const stateOf = (r: Pick<QsoRow, 'fields' | 'created_at'>) => createHash('sha1').update(`${r.created_at}\n${r.fields}`).digest('hex');

export function importAdifText(log: Log, text: string | Buffer, source: string): ImportSummary {
  const { records } = parseAdif(text);
  const sum: ImportSummary = { file: source, records: records.length, added: 0, merged: 0, skipped: 0, byStation: {} };
  const rows = new Map<number, 'added' | 'filled' | 'same'>();
  log.db.exec('BEGIN');
  try {
    for (const rec of records) {
      const r = log.addQso(rec, source);
      if (!r) { sum.skipped++; continue; }
      if (r.created) sum.added++; else sum.merged++;
      sum.byStation[r.station] = (sum.byStation[r.station] ?? 0) + 1;
      if (r.created) rows.set(r.id, 'added');
      else if (rows.get(r.id) !== 'added' && (r.filled || !rows.has(r.id))) rows.set(r.id, r.filled ? 'filled' : 'same');
    }
    if (source.startsWith('import:')) {
      sum.importId = Number(log.db.prepare('INSERT INTO log_imports (at, source, records, added, merged, skipped, by_station) VALUES (?, ?, ?, ?, ?, ?, ?)')
        .run(new Date().toISOString(), source, sum.records, sum.added, sum.merged, sum.skipped, JSON.stringify(sum.byStation)).lastInsertRowid);
      sum.filled = [...rows.values()].filter((k) => k === 'filled').length;
      const ins = log.db.prepare('INSERT INTO log_import_rows (import_id, qso_id, kind, state) VALUES (?, ?, ?, ?)');
      for (const [id, kind] of rows) ins.run(sum.importId, id, kind, kind === 'added' ? stateOf(log.qso(id)!) : '');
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
  return importAdifText(log, readFileSync(path), `import:${basename(path)}`);
}

/** Why undo leaves a QSO the import added in the log. */
export type KeptReason = 'lotw' | 'source' | 'changed' | 'card' | 'contest';
export interface ImportRecord {
  id: number; at: string; file: string; records: number; added: number; merged: number; skipped: number;
  /** QSOs already in the log that got missing details from the file. */
  filled: number;
  byStation: Record<string, number>;
  undoneAt?: string;
  /** Before undo: what it would take out now. After: what it did. */
  undo: UndoPlan;
}
export interface UndoPlan {
  remove: number;
  /** Added by the import, but they stay. */
  kept: { id: number; call: string; reason: KeptReason }[];
  /** Added by the import, and deleted some other way since. */
  gone: number;
}

interface ImportRow { id: number; at: string; source: string; records: number; added: number; merged: number; skipped: number; by_station: string; undone_at: string | null; result: string | null }

function plan(log: Log, imp: ImportRow): { remove: QsoRow[]; undo: UndoPlan } {
  const has = (t: string) => !!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?").get(t);
  const ids = (sql: string) => new Set((log.db.prepare(sql).all() as { id: number }[]).map((r) => r.id));
  const inLotw = ids('SELECT DISTINCT qso_id id FROM lotw_records');
  const cards = has('qsl_cards') ? ids('SELECT DISTINCT qso_id id FROM qsl_cards') : new Set<number>();
  const contest = has('contest_qsos') ? ids('SELECT DISTINCT qso_id id FROM contest_qsos WHERE qso_id IS NOT NULL') : new Set<number>();
  // a later file that holds the same contact, unless that import was undone too
  const later = new Set((log.db.prepare(`SELECT DISTINCT r.qso_id id FROM log_import_rows r JOIN log_imports i ON i.id = r.import_id
    WHERE r.import_id != ? AND r.kind != 'added' AND i.undone_at IS NULL`).all(imp.id) as { id: number }[]).map((r) => r.id));
  const remove: QsoRow[] = [], kept: UndoPlan['kept'] = [];
  const list = log.db.prepare(`SELECT q.*, r.state state FROM log_import_rows r JOIN qsos q ON q.id = r.qso_id
    WHERE r.import_id = ? AND r.kind = 'added' ORDER BY q.ts`).all(imp.id) as unknown as (QsoRow & { state: string })[];
  for (const r of list) {
    const reason: KeptReason | null = isSent(r) || inLotw.has(r.id) ? 'lotw'
      : contest.has(r.id) ? 'contest' : cards.has(r.id) ? 'card'
      : Log.sourcesOf(r).some((x) => x !== imp.source) || later.has(r.id) ? 'source'
      : stateOf(r) !== r.state ? 'changed' : null;
    if (reason) kept.push({ id: r.id, call: r.call, reason }); else remove.push(r);
  }
  return { remove, undo: { remove: remove.length, kept, gone: imp.added - list.length } };
}

function toRecord(log: Log, imp: ImportRow): ImportRecord {
  const filled = (log.db.prepare("SELECT COUNT(*) n FROM log_import_rows WHERE import_id = ? AND kind = 'filled'").get(imp.id) as { n: number }).n;
  return {
    id: imp.id, at: imp.at, file: imp.source.replace(/^import:/, ''), records: imp.records, added: imp.added, merged: imp.merged, skipped: imp.skipped,
    filled, byStation: JSON.parse(imp.by_station) as Record<string, number>, undoneAt: imp.undone_at ?? undefined,
    undo: imp.undone_at && imp.result ? JSON.parse(imp.result) as UndoPlan : plan(log, imp).undo,
  };
}

const COLS = 'id, at, source, records, added, merged, skipped, by_station, undone_at, result';

/** The latest file imports, newest first, each with what undoing it would do. */
export function imports(log: Log, limit = 10): ImportRecord[] {
  return (log.db.prepare(`SELECT ${COLS} FROM log_imports ORDER BY id DESC LIMIT ?`).all(limit) as unknown as ImportRow[]).map((r) => toRecord(log, r));
}

/** A LoTW or QRZ run is reading the rows undo would take out: try again when it is done. */
export class UndoBusy extends Error {}

/** Take out what an import added and still owns alone. Once per import. */
export function undoImport(log: Log, id: number): ImportRecord {
  const get = () => log.db.prepare(`SELECT ${COLS} FROM log_imports WHERE id = ?`).get(id) as unknown as ImportRow | undefined;
  if (!get()) throw new Error('no such import');
  const held: string[] = [];
  try {
    // An upload in progress has these rows in hand: what it sends cannot be taken back, so nothing is removed under it.
    for (const lock of ['sync', 'qrz']) {
      if (!log.tryLock(lock)) throw new UndoBusy(`A ${lock === 'sync' ? 'LoTW' : 'QRZ'} sync is running. Try again when it has finished.`);
      held.push(lock);
    }
    log.db.exec('BEGIN IMMEDIATE');
    let undo: UndoPlan;
    const imp = get()!;
    try {
      if (imp.undone_at) throw new Error('that import was already undone');
      const p = plan(log, imp);
      undo = p.undo;
      for (const r of p.remove) log.drop(r.id);
      log.db.prepare('UPDATE log_imports SET undone_at = ?, result = ?, removed = ? WHERE id = ?')
        .run(new Date().toISOString(), JSON.stringify(undo), JSON.stringify(p.remove.map((r) => ({ station: r.station, fields: JSON.parse(r.fields) as unknown }))), id);
      log.db.exec('COMMIT');
    } catch (e) {
      log.db.exec('ROLLBACK');
      throw e;
    }
    log.event('import', true, `${imp.source}: import undone, ${undo.remove} QSOs removed, ${undo.kept.length} kept`, { import: id, removed: undo.remove, kept: undo.kept.length });
  } finally { for (const lock of held) log.unlock(lock); }
  return toRecord(log, get()!);
}
