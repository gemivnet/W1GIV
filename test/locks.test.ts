// The sync locks (`src/locks.ts`): a heartbeat says who is alive, not a process number; and what a server does about
// units that run nowhere. Invented data only, nothing leaves this machine.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { loadConfig, parseStations } from '../src/config.ts';
import { clearDead, releaseOwn } from '../src/locks.ts';
import * as owns from '../src/owns.ts';
import { feeds } from '../src/features/health.ts';
import { applySchemas } from '../src/features/index.ts';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    from: 2024-01-01\n    dxcc: 291\n');
const ago = (ms: number) => new Date(Date.now() - ms).toISOString();
const row = (beatAgo: number, more: object = {}) => JSON.stringify({ at: ago(beatAgo), pid: 1, host: 'another-container', id: 'invented', beat: ago(beatAgo), ...more });
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

test('a live lock of another container survives a start; a silent one does not', () => {
  const log = new Log(':memory:', stations);
  log.setState('lock.sync', row(10_000));
  log.setState('lock.qrz', row(3 * 60_000));
  assert.deepEqual(clearDead(log, () => false), ['qrz']);
  assert.ok(log.getState('lock.sync'));
});

test('the beat decides, not the time the lock was taken or the process number', () => {
  const log = new Log(':memory:', stations);
  // three hours at work and still beating
  log.setState('lock.sync', row(5_000, { at: ago(3 * 3600_000) }));
  assert.equal(log.tryLock('sync'), false);
  // silent for two minutes, whatever its age says
  log.setState('lock.sync', row(2 * 60_000 + 1000, { at: ago(1000) }));
  assert.equal(log.tryLock('sync'), true);
  releaseOwn(log);
  assert.equal(log.getState('lock.sync'), undefined);
  // a row from 1.14.5 has no beat: held for its two hours, as before
  log.setState('lock.sync', JSON.stringify({ at: ago(3600_000), pid: 1, host: 'x' }));
  assert.equal(log.tryLock('sync'), false);
  log.setState('lock.sync', JSON.stringify({ at: ago(3 * 3600_000), pid: 1, host: 'x' }));
  assert.equal(log.tryLock('sync'), true);
  releaseOwn(log);
});

test('a holder renews its beat, and neither unlock nor release takes a row that is another\'s by then', async (t) => {
  process.env.W1GIV_LOCK_BEAT_MS = '20';
  t.after(() => { delete process.env.W1GIV_LOCK_BEAT_MS; });
  const log = new Log(':memory:', stations);
  assert.ok(log.tryLock('sync'));
  const first = JSON.parse(log.getState('lock.sync')!).beat as string;
  await sleep(100);
  assert.notEqual(JSON.parse(log.getState('lock.sync')!).beat, first);
  const theirs = row(0);
  log.setState('lock.sync', theirs);
  await sleep(60);
  log.unlock('sync');
  releaseOwn(log);
  assert.equal(log.getState('lock.sync'), theirs);
});

test('what the other server says about its units is put in words', () => {
  const v = (mine: string[], theirs: string[] | number | null) => owns.ownsVerdict(mine, theirs);
  assert.equal(v(['sync'], ['sync']), null);
  assert.match(v(['solar', 'sync'], ['sync'])!, /solar run nowhere/);
  assert.match(v(['sync'], ['solar', 'sync'])!, /solar are named for the Rust server but run here too/);
  assert.match(v(['sync'], 403)!, /refuses this server's token \(HTTP 403\)/);
  assert.match(v(['sync'], null)!, /does not answer: sync run nowhere/);
});

test('units left to the Rust server are asked about again, and shown in health until it is right', async (t) => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const env = { W1GIV_RUST_OWNS: 'sync', W1GIV_RUST_URL: 'http://127.0.0.1:9', W1GIV_INTERNAL_TOKEN: 'invented', W1GIV_OWNS_CHECK_MS: '20' };
  let answer: () => Response = () => new Response('{}', { status: 403 });
  const stop = owns.watchOwns(env, (async () => answer()) as typeof fetch);
  t.after(stop);
  const units = () => feeds(loadConfig({}), log).find((f) => f.id === 'units');
  await sleep(100);
  assert.match(units()!.error!, /token/);
  assert.equal(units()!.stale, true);
  answer = () => Response.json({ owns: ['sync'] });
  await sleep(100);
  assert.equal(units(), undefined);
  // the Rust server's own notice, while it is fresh
  log.setState('owns.rust', JSON.stringify({ at: ago(1000), error: 'invented trouble', alert: false }));
  assert.equal(units()!.error, 'invented trouble');
  assert.equal(units()!.alert, false);
  log.setState('owns.rust', JSON.stringify({ at: ago(10 * 60_000), error: 'old', alert: true }));
  assert.equal(units(), undefined);
  // a server alone asks nobody
  let asked = 0;
  owns.watchOwns({ W1GIV_OWNS_CHECK_MS: '10' }, (async () => { asked++; return Response.json({ owns: [] }); }) as typeof fetch)();
  await sleep(50);
  assert.equal(asked, 0);
});

test('a catch-up that meets a live lock is tried again, not left for the next night', { timeout: 30_000 }, async (t) => {
  let asked = 0;
  const lotw = createServer((_, res) => { asked++; res.end('<HTML>not a report</HTML>'); }).listen(0, '127.0.0.1');
  await new Promise((r) => lotw.once('listening', r));
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-locks-'));
  t.after(() => { lotw.close(); rmSync(dir, { recursive: true, force: true }); });
  const db = join(dir, 'w1giv.sqlite');
  const log = new Log(db, stations);
  applySchemas(log);
  log.setState('lock.sync', row(0));
  writeFileSync(join(dir, 'run.mjs'), `
    const [src, db] = process.argv.slice(2);
    const { Log } = await import(src + '/db.ts');
    const { loadConfig } = await import(src + '/config.ts');
    const { schedule } = await import(src + '/server.ts');
    schedule(loadConfig(), new Log(db, []));
  `);
  const child = spawn(process.execPath, ['--import', 'tsx', join(dir, 'run.mjs'), join(process.cwd(), 'src'), db], {
    env: { PATH: process.env.PATH, W1GIV_DATA: dir, W1GIV_DB: db, W1GIV_CATCH_UP_MS: '200', LOTW_USERNAME: 'invented-user', LOTW_PASSWORD: 'invented-password', LOTW_BASE_URL: `http://127.0.0.1:${(lotw.address() as AddressInfo).port}`, SYNC_AT: '00:00' },
    stdio: 'ignore',
  });
  t.after(() => { child.kill(); });
  await sleep(3000);
  assert.equal(asked, 0, 'ran under another\'s lock');
  log.db.prepare("DELETE FROM state WHERE k = 'lock.sync'").run();
  for (let i = 0; i < 100 && !log.getState('sync.last'); i++) await sleep(100);
  assert.ok(log.getState('sync.last'), 'the catch-up never ran');
});
