// Scanner: steps channels over a fake rigctld, holds on a signal, logs the hit when it ends, lockouts.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { hamlibMode, hits, rangeChannels, startScan } from '../src/features/scanner.ts';
import { saveMemory, saveRig } from '../src/features/rigs/index.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** A rig whose signal per frequency comes from `level`; records the commands sent. */
function fakeRig(level: (hz: number) => number) {
  let f = 0;
  const sent: string[] = [];
  return {
    sent,
    link: async () => ({
      command: async (cmd: string) => {
        sent.push(cmd);
        if (cmd.startsWith('F ')) f = Number(cmd.slice(2));
        return { lines: cmd === 'l STRENGTH' ? [String(level(f))] : [], values: {} };
      },
    }),
  };
}

test('scanner: modes and ranges', () => {
  assert.equal(hamlibMode('nfm'), 'FM');
  assert.equal(hamlibMode('DMR'), null);
  const r = rangeChannels(146_520_000, 146_580_000, 15_000, 'FM');
  assert.deepEqual(r.map((c) => c.freq), [146_520_000, 146_535_000, 146_550_000, 146_565_000, 146_580_000]);
  assert.throws(() => rangeChannels(1e8, 2e8, 100, 'FM'), /too many/);
});

test('scanner: holds on a signal, logs it when it ends, skips locked-out channels', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1' });
  saveMemory(log, { name: 'Quiet', freq: 146_520_000, mode: 'FM', group: 'local' });
  saveMemory(log, { name: 'Busy', freq: 147_000_000, mode: 'FM', group: 'local' });
  saveMemory(log, { name: 'Tower', freq: 118_700_000, mode: 'AM', group: 'air' });
  saveMemory(log, { name: 'Digital', freq: 145_000_000, mode: 'DMR', group: 'local' });
  let busyUntil = Date.now() + 400;
  const fake = fakeRig((hz) => (hz === 147_000_000 && Date.now() < busyUntil ? 10 : -50));
  const s = startScan(log, { rig: rig.id, groups: ['local'], threshold: -20, dwellMs: 20, hangS: 0.2 } as Record<string, unknown>, fake.link);
  assert.deepEqual(s.channels.map((c) => c.name), ['Quiet', 'Busy'], 'the DMR channel and the other group are left out');
  await wait(150);
  assert.equal(s.status, 'holding');
  assert.equal(s.current?.name, 'Busy');
  await wait(800);
  assert.equal(s.status, 'scanning');
  const h = hits(log);
  assert.equal(h.length, 1);
  assert.equal(h[0]!.name, 'Busy');
  assert.equal(h[0]!.peak, 10);
  assert.ok(h[0]!.seconds >= 1);
  assert.ok(fake.sent.includes('M FM 0'));
  // lock the busy channel out: it is never tuned again
  busyUntil = Date.now() + 10_000;
  const { currentScan } = await import('../src/features/scanner.ts');
  const sc = currentScan(log)!;
  sc.lockout(147_000_000);
  await wait(100);
  const before = fake.sent.filter((c) => c === 'F 147000000').length;
  await wait(200);
  assert.equal(fake.sent.filter((c) => c === 'F 147000000').length, before);
  assert.throws(() => startScan(log, { rig: rig.id }, fake.link), /already running/);
  await sc.stop();
  assert.equal(sc.state.status, 'stopped');
});
