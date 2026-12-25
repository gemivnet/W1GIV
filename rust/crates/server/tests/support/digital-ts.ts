// Contract test support: asks the TypeScript code the questions of <dir>/ops.json (digital-seed.ts) on the log in
// <dir>, and prints one line of JSON per question. The clock is each question's own.
//
//   tsx rust/crates/server/tests/support/digital-ts.ts <dir>

import { readFileSync, writeFileSync, writeSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const dir = resolve(process.argv[2]!);
let NOW = 0;
Date.now = () => NOW;
const { Log } = await import(join(root, 'src/db.ts'));
const { parseStations } = await import(join(root, 'src/config.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { hubFor } = await import(join(root, 'src/features/wsjtx.ts'));
const { advice, logFinished, DIGITAL_JOBS } = await import(join(root, 'src/features/digital/index.ts'));
const { logByHand, Refused } = await import(join(root, 'src/features/digital/strip.ts'));
const { quietSpots } = await import(join(root, 'src/features/digital/bands.ts'));
const { flush, search } = await import(join(root, 'src/features/digital/messages.ts'));
const { watcher } = await import(join(root, 'src/features/rigs/index.ts'));
const { liveStation } = await import(join(root, 'src/stations.ts'));

const stations = parseStations(readFileSync(join(dir, 'stations.yaml'), 'utf8'));
const cfg = { stations, dbPath: join(dir, 'w1giv.sqlite') } as never;
const log = new Log(join(dir, 'w1giv.sqlite'), stations);
applySchemas(log);
// one rig, whose watcher each question sets
log.db.exec("DELETE FROM rigs_rigs");
const rid = Number(log.db.prepare("INSERT INTO rigs_rigs (name, active, created_at, updated_at) VALUES ('Sample', 1, '2026-01-01', '2026-01-01')").run().lastInsertRowid);
const hub = hubFor(log, cfg);
let captured: string[] = [];
hub.logAdif = (_: unknown, adif: string) => { captured.push(adif); return [{ id: 4242 }]; };
let notes: string[] = [];
hub.noteAnswer = (_: unknown, text: string) => { notes.push(text); };

interface Op { op: string; now: number; instance: Record<string, unknown> | null; need?: string; days?: string; call?: string; rig?: object | null; held?: boolean; boost?: boolean }
const { ops } = JSON.parse(readFileSync(join(dir, 'ops.json'), 'utf8')) as { ops: Op[] };
const out = (v: unknown) => writeSync(1, JSON.stringify(v) + '\n');

// how long each question took, for the speed test
const took: number[] = [];
for (const o of ops) {
  const t0 = performance.now();
  NOW = o.now;
  process.env.W1GIV_FAKE_NOW = new Date(NOW).toISOString();
  hub.instances.clear();
  const i = o.instance ? { ...o.instance, addressed: new Map((o.instance.addressed as { call: string; band: string }[]).map((c) => [`${c.call}|${c.band}`, c])) } : null;
  if (i) hub.instances.set(i.id as string, i as never);
  watcher(log, rid).state = (o.rig ? { status: (o.rig as { online: boolean }).online ? 'online' : 'offline', power: (o.rig as { power: number }).power, freq: (o.rig as { freq: number }).freq } : { status: 'offline' }) as never;
  hub.heldReason = () => (o.held ? 'held' : null);
  hub.boost = o.boost ? ({ active: true } as never) : undefined;
  if (o.op === 'advice') {
    const only = (o.need ?? '').split(',').filter((x) => ['award', 'grid', 'gridband', 'gridconfirm'].includes(x));
    const quiet = i && i.status ? quietSpots(i as never, NOW) : [];
    out({ quiet, answer: advice(cfg, log, undefined, only as never) });
  } else if (o.op === 'review') {
    const days = Math.min(30, Math.max(1, Number(o.days) || 1));
    const me = ((i?.status as { deCall?: string } | null)?.deCall || liveStation(stations)?.callsign || '').toUpperCase();
    flush(log);
    out({ answer: DIGITAL_JOBS.review(cfg, log, { me, days }) });
  } else if (o.op === 'search') {
    flush(log);
    out(search(log, (o as { q?: string }).q ?? '', 100, NOW, 8000));
  } else if (o.op === 'log') {
    captured = [];
    try { out({ answer: logByHand(cfg, log, hub, o.call!, NOW), adif: captured }); }
    catch (e) { if (!(e instanceof Refused)) throw e; out({ refused: e.status, error: e.message, adif: captured }); }
  } else {
    captured = []; notes = [];
    out({ answer: logFinished(cfg, log, NOW), notes, adif: captured });
  }
  took.push(performance.now() - t0);
}
if (process.env.W1GIV_TIMES) writeFileSync(join(dir, 'times.json'), JSON.stringify(took));
flush(log);
log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
log.close();
process.exit(0);
