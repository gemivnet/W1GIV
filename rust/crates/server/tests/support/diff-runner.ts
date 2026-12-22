// Differential test support: runs the TypeScript Log (src/db.ts and what it calls) on one copy of an invented log,
// one operation per input line, and answers with the result and a hash of every table after it.
//
//   tsx diff-runner.ts <empty work dir>      (the Rust test starts it; see tests/writes_diff.rs)
//
// The clock is a fake one the operation sets, so every timestamp the log writes is the same on both sides.

import { copyFileSync, mkdirSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { createInterface } from 'node:readline';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const work = resolve(process.argv[2] ?? '');
if (!process.argv[2]) throw new Error('usage: diff-runner.ts <work dir>');
mkdirSync(work, { recursive: true });

const clockMs = { v: Date.parse('2024-07-15T12:00:00Z') };
const RealDate = Date;
class FakeDate extends RealDate {
  constructor(...a: unknown[]) { if (a.length === 0) super(clockMs.v); else super(...(a as [number])); }
  static now(): number { return clockMs.v; }
}
(globalThis as { Date: unknown }).Date = FakeDate;

// the time zone the run is in: W1GIV_DIFF_TZ is the TZ value as written ("UNSET": none, so the machine's own)
const tzSpec = process.env.W1GIV_DIFF_TZ ?? 'America/Denver';
for (const k of Object.keys(process.env)) if (/^(QRZ_|LOTW_|TQSL_|W1GIV_|CLUBLOG_|HAMQTH_|WRL_)/.test(k)) delete process.env[k];
if (tzSpec === 'UNSET') delete process.env.TZ; else process.env.TZ = tzSpec;
Object.assign(process.env, {
  QRZ_FROM: '2024-06-01', W1GIV_DATA: work, W1GIV_STATIONS: join(root, 'rust/crates/server/tests/support/diff-stations.yaml'),
  W1GIV_DB: join(work, 'a.sqlite'),
});

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log, Conflict, LosesConfirmation } = await import(join(root, 'src/db.ts'));
const { importAdif, undoImport, UndoBusy } = await import(join(root, 'src/importer.ts'));
const { applyLotwRecord } = await import(join(root, 'src/sync.ts'));
const { checkEntry } = await import(join(root, 'src/features/logentry.ts'));
const { qrzFields, qrzAdif, qrzHash } = await import(join(root, 'src/qrzlog/record.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));

const cfg = loadConfig();
{
  const seed = new Log(cfg.dbPath, cfg.stations);
  applySchemas(seed);
  const ant = seed.db.prepare("INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES (?, '', ?, ?, '', ?, '2024-01-01T00:00:00.000Z', '2024-01-01T00:00:00.000Z')");
  ant.run('Dipole', '["80M","40M","20M"]', 'up', 1);
  ant.run('Long Wire', '[]', 'up', 2);
  ant.run('Vertical 2m', '["2M","70CM"]', 'up', 3);
  ant.run('Beam', '["20m","15M","10M"]', 'up', 4);
  ant.run('Loop', '["10M","15M"]', 'up', 5);
  ant.run('Stored Yagi', '["17M"]', 'stored', 6);
  markSchema(seed.db);
  seed.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
  seed.close();
}
copyFileSync(join(work, 'a.sqlite'), join(work, 'b.sqlite'));
const log = new Log(cfg.dbPath, cfg.stations);

const tables = (log.db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").all() as { name: string }[]).map((r) => r.name);

function canon(t: string, k: string, v: unknown): string {
  if (t === 'qrz_deletes' && k === 'at') return 'M';
  if (v === null) return 'N';
  if (typeof v === 'number' || typeof v === 'bigint') return `i${v}`;
  return `s${Buffer.byteLength(String(v))}:${v}`;
}
function rowsOf(t: string): string[] {
  const order = (log.db.prepare(`PRAGMA table_info("${t}")`).all() as { pk: number; name: string }[]).filter((c) => c.pk > 0).map((c) => `"${c.name}"`).join(', ');
  const has = !!log.db.prepare("SELECT 1 FROM sqlite_master WHERE name = ? AND sql LIKE '%WITHOUT ROWID%'").get(t);
  return (log.db.prepare(`SELECT * FROM "${t}" ORDER BY ${has && order ? order : 'rowid'}`).all() as Record<string, unknown>[]).map((r) => Object.entries(r).map(([k, v]) => canon(t, k, v)).join('|'));
}
function summary(): Record<string, [number, string]> {
  const out: Record<string, [number, string]> = {};
  for (const t of tables) { const r = rowsOf(t); out[t] = [r.length, createHash('sha1').update(r.join('\n')).digest('hex')]; }
  return out;
}

const kindOf = (e: unknown) => (e instanceof LosesConfirmation ? 'loses' : e instanceof Conflict ? 'conflict' : e instanceof UndoBusy ? 'busy' : 'other');
const fail = (e: unknown) => ({ err: (e as Error).message, kind: kindOf(e) });
const exp = (id: number, e: unknown) => log.expect(id, e as { call?: string; updated?: string } | undefined);

async function run(op: Record<string, any>): Promise<unknown> {
  switch (op.t) {
    case 'import': return importAdif(log, Buffer.from(op.adif, 'utf8'), op.source);
    case 'add': {
      const a = log.addQso(op.rec, op.source, { lotwStatus: op.lotwStatus, noMerge: op.noMerge });
      return a ? { id: a.id, created: a.created, ...(a.filled === undefined ? {} : { filled: a.filled }), station: a.station } : null;
    }
    case 'lotw': return applyLotwRecord(log, op.rec);
    case 'edit': {
      exp(op.id, op.expect);
      const r = log.editQso(op.id, op.edit);
      return r;
    }
    case 'delete': exp(op.id, op.expect); return log.deleteQso(op.id);
    case 'unbust': log.unbust(op.id); return { ok: true };
    case 'restore': return { id: log.restoreQso(op.event) };
    case 'undo': return undoImport(log, op.id);
    case 'refresh': return { changed: log.qrzRefresh() };
    case 'reassign': return { changed: log.reassign(), last: log.lastReassign };
    case 'lotwwins': return { n: log.lotwWins() };
    case 'setqrz': log.setQrz(op.id, op.patch); return { ok: true };
    case 'attempted': log.markAttempted(op.ids); return { ok: true };
    case 'requeue': return { n: log.requeueStuck(op.hours) };
    case 'sql': for (const [sql, args] of op.stmts) log.db.prepare(sql).run(...args); return { ok: true };
    case 'qrzsent': {
      const r = log.qso(op.id);
      const st = r && log.station(r.station);
      if (!r || !st) return { ok: false };
      const hash = qrzHash(qrzAdif(qrzFields(r, log.qrzCall(st))));
      log.db.prepare("UPDATE qsos SET qrz_status = 'uploaded', qrz_logid = ?, qrz_hash = ?, qrz_uploaded_at = '2024-07-15T00:00:00.000Z' WHERE id = ?").run(op.logid, hash, op.id);
      return { ok: true, hash };
    }
    case 'entry': {
      const r = checkEntry(cfg, log, op.e);
      const res: Record<string, unknown> = {
        problems: r.problems, warnings: r.warnings, rec: r.rec, station: r.station?.id ?? null, choices: r.choices.map((s: { id: string }) => s.id), duplicates: r.duplicates.map((d: { id: number }) => d.id),
      };
      if (op.save && !r.problems.length && r.station && (!op.e.station || op.e.station === r.station.id) && (!r.duplicates.length || op.e.duplicateOk === true)) {
        const a = log.addQso(r.rec, String(op.e.when ?? '').trim().toLowerCase() === 'now' ? 'operate' : 'manual', { noMerge: true });
        res.saved = a ? { id: a.id, station: a.station } : null;
      }
      return res;
    }
    case 'dump': return rowsOf(op.table);
    default: throw new Error(`unknown op ${op.t}`);
  }
}

console.log(JSON.stringify({ ready: true, tables, a: join(work, 'a.sqlite'), b: join(work, 'b.sqlite') }));
for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const op = JSON.parse(line) as Record<string, any>;
  clockMs.v = op.now ?? clockMs.v;
  let res: unknown;
  try { res = await run(op); } catch (e) { res = fail(e); }
  console.log(JSON.stringify({ res: res ?? null, sum: op.t === 'dump' ? undefined : summary() }));
}
