// Contract test support for the database half of the WSJT-X hub (tests/digital_hub.rs): the TypeScript functions are
// given the input of <dir>/hub.json on the log in <dir>, and one line of JSON is printed for each answer.
//
//   tsx rust/crates/server/tests/support/digital-hub-ts.ts <dir>

import { existsSync, readFileSync, writeSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const dir = resolve(process.argv[2]!);
const { Log } = await import(join(root, 'src/db.ts'));
const { parseStations } = await import(join(root, 'src/config.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const ws = await import(join(root, 'src/features/wsjtx.ts'));
const { recordMessage, flush } = await import(join(root, 'src/features/digital/messages.ts'));
const perf = await import(join(root, 'src/features/perf.ts'));
const un = await import(join(root, 'src/features/unlogged.ts'));

const stations = parseStations(readFileSync(join(dir, 'stations.yaml'), 'utf8'));
const cfg = { stations, dbPath: join(dir, 'w1giv.sqlite') } as never;
const log = new Log(join(dir, 'w1giv.sqlite'), stations);
applySchemas(log);
const out = (v: unknown) => writeSync(1, JSON.stringify(v) + '\n');
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
type Rec = Record<string, string>;
const inp = JSON.parse(readFileSync(join(dir, 'hub.json'), 'utf8'));

for (const m of inp.messages) recordMessage(log, m);
flush(log);
for (const r of inp.rx) perf.recordRx(log, r);
for (const t of inp.tx) perf.recordTx(log, t);
for (const t of inp.tune) perf.recordTune(log, { ...t, at: new Date(t.at).toISOString(), points: JSON.parse(t.points) });
const rows = () => (log.db.prepare('SELECT COUNT(*) AS n FROM perf_rx').get() as { n: number }).n;
while (rows() < inp.rxRows) await wait(20);

for (const c of inp.cases) {
  const rec = { ...c.rec } as Rec;
  const why = ws.unheard({ addressed: new Map(c.addressed.map((a: { call: string; band: string }) => [`${a.call}|${a.band}`, a])), watchSince: c.watchSince } as never, rec);
  ws.stampMobile(cfg, log, rec);
  ws.stampGrid(log, rec);
  const power = ws.txPowerUsed(log, rec);
  const held = ws.logOrHold(cfg, log, rec, c.instance, c.hold, c.why);
  out({ unheard: why, rec, power, id: held.id, error: held.error ?? null, pending: held.pending ?? null });
}
// damaged rows: shown without details, and no obstacle to the rest
for (const bad of ['x', 'null', '[]', '']) log.db.prepare("INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES ('2025-06-14T18:30:00Z', 'WSJT-X', 'K9BAD', ?, 'no profile', 'profile')").run(bad);
out(ws.pendingList(log));
out(ws.retryPending(cfg, log));
for (const id of inp.force) out(ws.retryPending(cfg, log, id, true));
out(ws.pendingList(log));

// the QSOs the log could not take: kept, then taken two at a time
un.unloggedTiming.retryMs = 10;
for (const u of inp.unlogged) un.keepUnlogged(log, u);
const file = join(dir, 'unlogged.adi');
const text = () => (existsSync(file) ? readFileSync(file, 'utf8') : null);
out({ count: un.unloggedCount(log), file: text() });
for (const take of [0, 2, 1, 100]) {
  let left = take;
  const seen: unknown[] = [];
  un.retryUnlogged(log, (u: unknown) => { if (left-- <= 0) throw new Error('still not'); seen.push(u); });
  const want = Math.max(0, un.unloggedCount(log) - take);
  while (un.unloggedCount(log) > want) await wait(5);
  await wait(30);
  un.stopUnlogged(log);
  out({ seen, count: un.unloggedCount(log), file: text() });
}
flush(log);
log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
log.close();
process.exit(0);
