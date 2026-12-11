import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.js';
import { applySchemas } from '../src/features/index.js';
import { importInventory } from '../src/features/rigs/index.js';
import type { RigState } from '../src/features/rigs/rigctld.js';
import { keepWide, tooNarrow } from '../src/features/rxwidth.js';
import type { Hub, WStatus } from '../src/features/wsjtx.js';

const st = { mode: 'FT8', dialHz: 14_074_000, transmitting: false } as WStatus;
const rig = { id: 1, status: 'online', freq: 14_074_000, mode: 'PKTUSB', passband: 1200, ptt: false, at: '' } as RigState;

test('receive filter: too narrow only for FT8 and FT4, on a radio that is listening there', () => {
  assert.equal(tooNarrow(st, rig), 1200);
  assert.equal(tooNarrow({ ...st, mode: 'FT4' }, rig), 1200);
  for (const s of [{ passband: 3000 }, { passband: 2800 }, { passband: undefined }, { ptt: true }, { mode: 'USB' }, { freq: 7_200_000 }, { status: 'offline' }]) assert.equal(tooNarrow(st, { ...rig, ...s } as RigState), null, JSON.stringify(s));
  for (const s of [{ mode: 'MSK144' }, { transmitting: true }, { dialHz: 0 }]) assert.equal(tooNarrow({ ...st, ...s }, rig), null, JSON.stringify(s));
  assert.equal(tooNarrow({ ...st, dialHz: 5_357_000 }, { ...rig, freq: 5_357_000 }), null, '60 m has its own rules');
  assert.equal(tooNarrow(null, rig), null);
});

test('receive filter: set to 3 kHz, and not over and over', async () => {
  const log = new Log(':memory:', []); applySchemas(log);
  importInventory(log, [{ name: 'Test radio', model: 'X', kind: 'transceiver', active: true }]);
  log.db.exec('UPDATE rigs_rigs SET active = 1');
  const inst = { id: 'X', status: st, lastSeen: new Date().toISOString() }, notes: string[] = [], sets: object[] = [];
  const hub = { instances: new Map([['X', inst]]), noteAnswer: (_: unknown, t: string) => notes.push(t) } as unknown as Hub;
  const go = keepWide(log, hub, async (_l, _i, b) => { sets.push(b); return rig; }, async () => rig);
  await go(); await go();
  assert.deepEqual(sets, [{ mode: 'PKTUSB', passband: 3000 }]);
  assert.match(notes[0]!, /1200 Hz: set to 3000 Hz for FT8/);
  // the radio refuses: no note, no crash
  const n = notes.length;
  await keepWide(log, hub, async () => { throw new Error('busy'); }, async () => rig)();
  assert.equal(notes.length, n);
});
