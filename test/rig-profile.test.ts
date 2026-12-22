// A radio's stored profile holds its transmit limits: one that cannot be read allows nothing, and none that would read
// back differently is saved. Invented gear.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { assignSlot, exportChirp, listMemories, saveMemory, saveRig } from '../src/features/rigs/index.ts';
import { parseStoredProfile, txRanges } from '../src/features/rigs/fit.ts';
import { layoutVBanks, listVBanks, saveVBank, seedVBanks } from '../src/features/rigs/vbanks.ts';
import { planFor, writePlan } from '../src/features/radio-memories.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cleanup: (() => void)[] = [];
after(() => cleanup.reverse().forEach((f) => f()));
function open() {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-prof-'));
  const log = new Log(join(dir, 'w1giv.sqlite'), stations);
  applySchemas(log);
  cleanup.push(() => { log.close(); rmSync(dir, { recursive: true, force: true }); });
  return log;
}
const stored = (log: Log, id: number) => (log.db.prepare('SELECT profile FROM rigs_rigs WHERE id = ?').get(id) as { profile: string }).profile;

const LONG = Array.from({ length: 36 }, (_, i) => `${i * 10 + 10}-${i * 10 + 11}`).join(',');

test('a profile that would not read back the same is refused and nothing is stored', () => {
  const log = open();
  const r = saveRig(log, { name: 'Radio', profile: { nameLen: 8, tx: '144-148', dcs: false } });
  const was = stored(log, r.id);
  for (const tx of [LONG, '144-144.0000001']) {
    assert.throws(() => saveRig(log, { profile: { tx } }, r.id), /would not read back/);
    assert.equal(stored(log, r.id), was);
  }
  // long text cut at a space is still the same text the next time
  saveRig(log, { profile: { programming: `${'x'.repeat(199)} yz` } }, r.id);
  assert.equal(parseStoredProfile(stored(log, r.id)).programming, 'x'.repeat(199));
});

test('a stored profile that cannot be read allows no transmitting, and only a new profile replaces it', () => {
  const log = open();
  const r = saveRig(log, { name: 'Radio', channels: 50 });
  const m = saveMemory(log, { name: 'Simplex', freq: 146.52 });
  assignSlot(log, m.id, r.id, 1);
  assert.equal(listMemories(log)[0]!.radios[0]!.rxOnly, false);
  for (const bad of ['{not json', '{"tx":"144-144"}', '5']) {
    log.db.prepare('UPDATE rigs_rigs SET profile = ? WHERE id = ?').run(bad, r.id);
    assert.equal(listMemories(log)[0]!.radios[0]!.rxOnly, true, bad);
    assert.equal(exportChirp(log, { rig: r.id }).split('\r\n')[1]!.split(',')[3], 'off', bad);
    // an empty list would mean no limit
    assert.ok(txRanges(parseStoredProfile(bad)).length > 0, bad);
    assert.ok(!txRanges(parseStoredProfile(bad)).some(([lo, hi]) => 146_520_000 >= lo && 146_520_000 <= hi), bad);
    saveRig(log, { notes: 'only a note' }, r.id);
    saveRig(log, { profile: null }, r.id);
    assert.equal(stored(log, r.id), bad);
  }
  saveRig(log, { profile: { tx: '144-148' } }, r.id);
  assert.equal(listMemories(log)[0]!.radios[0]!.rxOnly, false);
  // absent and empty still mean that no limit is known
  for (const none of ['', '{}', 'null']) {
    log.db.prepare('UPDATE rigs_rigs SET profile = ? WHERE id = ?').run(none, r.id);
    assert.equal(listMemories(log)[0]!.radios[0]!.rxOnly, false, none);
  }
});

test('writing a channel that is receive only on this radio warns that the radio can still transmit there', async () => {
  const log = open();
  const r = saveRig(log, { name: 'Radio', control: 'rigctld', rigctld: '127.0.0.1:1', profile: { tx: '144-148' } });
  const inside = saveMemory(log, { name: 'In', freq: 146.52 }), outside = saveMemory(log, { name: 'Out', freq: 446.0 });
  assignSlot(log, inside.id, r.id, 1);
  assignSlot(log, outside.id, r.id, 2);
  assert.deepEqual(planFor(log, r.id).map((p) => p.rxOnly), [false, true]);
  let vfo = 0;
  const link = {
    command: async (c: string) => {
      if (c.startsWith('F ')) vfo = Number(c.slice(2));
      const v = c === 'f' ? String(vfo) : c === 't' ? '0' : 'FM';
      return { lines: [v], values: { Mode: 'FM', PTT: '0', Frequency: v } as Record<string, string> };
    },
  };
  const job = { results: [] as { warnings: string[]; ok: boolean }[] };
  await writePlan(job as never, link as never, planFor(log, r.id), async () => {});
  const said = job.results.map((x) => x.warnings.some((w) => /can still transmit here/.test(w)));
  assert.deepEqual(said, [false, true]);
});

test('a radio whose stored profile cannot be read gets no virtual bank made or moved', () => {
  const log = open();
  const profile = { bankSize: 20, bankNames: ['A', 'B', 'C'] };
  const r = saveRig(log, { name: 'Radio', channels: 60, profile });
  const m = saveMemory(log, { name: 'Simplex', freq: 146.52 });
  assignSlot(log, m.id, r.id, 25);
  const bank = saveVBank(log, { name: 'Local', first: 25, last: 30 }, { rig: r.id });
  const good = stored(log, r.id), before = () => JSON.stringify(log.db.prepare('SELECT * FROM rigs_vbanks').all()) + JSON.stringify(log.db.prepare('SELECT * FROM rigs_memory_slots').all());
  const was = before();
  log.db.prepare('UPDATE rigs_rigs SET profile = ? WHERE id = ?').run('{not json', r.id);
  for (const f of [() => layoutVBanks(log, r.id, { apply: true }), () => layoutVBanks(log, r.id), () => saveVBank(log, { first: 1, last: 9 }, { id: bank.id }), () => seedVBanks(log, r.id)]) {
    assert.throws(f, /stored profile cannot be read/);
    assert.equal(before(), was);
  }
  assert.equal(listVBanks(log, r.id).length, 1, 'the list still shows');
  log.db.prepare('UPDATE rigs_rigs SET profile = ? WHERE id = ?').run(good, r.id);
  layoutVBanks(log, r.id, { apply: true });
  assert.notEqual(before(), was, 'with the profile back it lays out');
});
