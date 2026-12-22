// The nightly sync sets the next night's timer whatever happens: another program holding the log just as a run ends
// (it takes the write lock while the monitor is told) must cost neither the next night nor the retry after a failure.
import { mkdtempSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Config } from '../src/config.ts';
import { parseStations } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { shortWaits } from '../src/dbsafe.ts';
import { msUntil, schedule } from '../src/server.ts';

const HOUR = 3_600_000;

/** Run one nightly sync with the log held for `holdMs` from the moment the monitor is told; the long timers set after it. */
async function night(lotw: 'down' | 'empty', holdMs: number, more?: (long: { ms: number; fn: () => unknown }[], told: () => number) => Promise<void>) {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-night-')), path = join(dir, 'w1giv.sqlite');
  const log = new Log(path);
  shortWaits(log);
  log.setState('sync.last', JSON.stringify({ started: new Date().toISOString(), ok: true })); // nothing to catch up on
  let told = 0, freed: Promise<void> = Promise.resolve();
  const monitor = createServer((_q, a) => {
    told++;
    const other = new DatabaseSync(path);
    if (holdMs) {
      other.exec('PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE');
      freed = new Promise((done) => { real(() => { other.exec('ROLLBACK'); other.close(); done(); }, holdMs); });
    } else other.close();
    a.end('ok');
  }).listen(0, '127.0.0.1');
  const report = createServer((_q, a) => a.end('ARRL Logbook of the World Status Report\n<PROGRAMID:4>LoTW\n<APP_LoTW_NUMREC:1>0\n<EOH>\n<APP_LoTW_EOF>\n')).listen(0, '127.0.0.1');
  const real = globalThis.setTimeout, long: { ms: number; fn: () => unknown }[] = [], unhandled: unknown[] = [];
  const caught = (e: unknown) => { unhandled.push(e); };
  process.on('unhandledRejection', caught);
  try {
    await new Promise((r) => real(r, 50));
    const at = (s: typeof monitor) => `http://127.0.0.1:${(s.address() as AddressInfo).port}`;
    const cfg = {
      stations: parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    upload: true\n'), dataDir: dir, tqslDir: join(dir, 'tqsl'),
      syncAt: `${String((new Date().getHours() + 12) % 24).padStart(2, '0')}:00`, kumaPushUrl: `${at(monitor)}/push`,
      lotw: { username: 'n0call', password: 'invented', baseUrl: lotw === 'down' ? 'http://127.0.0.1:1' : at(report) },
    } as unknown as Config;
    globalThis.setTimeout = ((fn: () => unknown, ms?: number, ...a: unknown[]) => {
      if ((ms ?? 0) < HOUR / 2) return real(fn as () => void, ms, ...a);
      long.push({ ms: ms!, fn });
      return { unref() { return this; }, ref() { return this; } };
    }) as typeof setTimeout;
    schedule(cfg, log);
    assert.equal(long.length, 1, 'tonight is armed');
    const run = long.shift()!.fn() as Promise<void>;
    await run.catch(caught);
    await freed;
    await new Promise((r) => real(r, 100));
    if (more) await more(long, () => told);
    return { told, long: long.map((t) => t.ms), tomorrow: msUntil(cfg.syncAt), unhandled, retry: log.getState('sync.retry') ?? null };
  } finally {
    globalThis.setTimeout = real;
    process.off('unhandledRejection', caught);
    monitor.close(); report.close(); log.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

for (const hold of [0, 1500]) {
  const how = hold ? 'with the log held as it ends' : 'undisturbed';
  test(`a failed nightly run ${how}: the retry and the next night are both set`, async () => {
    const r = await night('down', hold);
    assert.equal(r.told, 1);
    assert.deepEqual(r.unhandled, []);
    assert.equal(r.long.length, 2, JSON.stringify(r.long));
    assert.ok(r.long.includes(HOUR), 'the retry an hour later');
    assert.ok(r.long.some((ms) => Math.abs(ms - r.tomorrow) < 60_000), 'the next night');
    assert.ok(r.retry, 'the retry is written down');
  });
  test(`a good nightly run ${how}: the next night is set`, async () => {
    const r = await night('empty', hold);
    assert.equal(r.told, 1);
    assert.deepEqual(r.unhandled, []);
    assert.equal(r.long.length, 1, JSON.stringify(r.long));
    assert.equal(r.retry, null);
  });
}

test('a retry that a later run replaced neither syncs nor sets a timer of its own', async () => {
  await night('down', 0, async (long, told) => {
    const old = long.find((t) => t.ms === HOUR)!, next = long.find((t) => t.ms !== HOUR)!;
    long.length = 0;
    await next.fn(); // the next night fails as well: its retry replaces the old one
    const [set, runs] = [long.length, told()];
    assert.equal(set, 2);
    await old.fn(); // it had fired already when it was replaced
    assert.equal(long.length, set, 'no second chain of retries');
    assert.equal(told(), runs, 'no run of its own');
  });
});
