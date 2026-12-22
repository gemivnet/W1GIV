// What the radio pages refuse at the door: numbers that are not radio frequencies (an integer past 2^53 stored once
// stopped the whole memory list from reading), a CHIRP import for a rig that is not there, a CHIRP row whose offset
// does not parse, and a name that is not text. Invented data only.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseStations, loadConfig } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { createApp } from '../src/server.ts';
import { rigs } from '../src/features/rigs.ts';
import { saveRig, saveAntenna, saveMemory, listMemories, assignSlot, exportChirp } from '../src/features/rigs/index.ts';
import { channelLabel } from '../src/features/rigs/fit.ts';
import { listVBanks, saveVBank } from '../src/features/rigs/vbanks.ts';
import type { AddressInfo } from 'node:net';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cleanup: (() => void)[] = [];
after(() => { for (const c of cleanup) c(); });

async function app() {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-input-'));
  const env = { ...process.env };
  Object.assign(process.env, { W1GIV_DATA: dir, W1GIV_STATIONS: new URL('./fixtures/stations.yaml', import.meta.url).pathname, TQSLDIR: join(dir, 'tqsl'), W1GIV_WSJTX_PORT: 'off', W1GIV_CTY_URL: 'off' });
  const cfg = loadConfig();
  process.env = env;
  const log = new Log(':memory:', stations);
  log.db.exec(rigs.schema!);
  const server = createApp(cfg, log);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  cleanup.push(() => { server.close(); log.close(); rmSync(dir, { recursive: true, force: true }); });
  const call = async (method: string, path: string, body?: unknown) => {
    const res = await fetch(`http://127.0.0.1:${(server.address() as AddressInfo).port}${path}`, {
      method, headers: { 'X-W1GIV': '1', 'Content-Type': typeof body === 'string' ? 'text/plain' : 'application/json' },
      ...(body === undefined ? {} : { body: typeof body === 'string' ? body : JSON.stringify(body) }),
    });
    return { status: res.status, body: await res.json() as Record<string, never> };
  };
  return { log, call };
}
const count = (log: Log, table = 'rigs_memories') => (log.db.prepare(`SELECT COUNT(*) n FROM ${table}`).get() as { n: number }).n;

test('a number that is no radio frequency is refused wherever a frequency or offset is stored', async () => {
  const { log, call } = await app();
  for (const body of [
    { name: 'Huge', freq: 1e16 }, { name: 'Huge', freq: 300e9 + 1 }, { name: 'Tiny', freq: 1e-9 },
    { name: 'Far', freq: 146.52, offset: 1e16 }, { name: 'Far', freq: 146.52, offset: -301e9 },
    { name: 'Far', freq: 146.52, duplex: 'split', txFreq: 1e19 },
  ]) {
    const r = await call('POST', '/api/rigs/memories', body);
    assert.equal(r.status, 400, JSON.stringify(body));
  }
  assert.equal(count(log), 0);
  // real ones at both ends are kept: time signals below 100 kHz, amateur bands up to 241 GHz
  // under 100000 is MHz, as ever
  for (const freq of [0.06, 137_000, 47.1e9, 122.5e9, 241e9, 300e9]) assert.equal((await call('POST', '/api/rigs/memories', { name: `F ${freq}`, freq })).status, 200, String(freq));
  const keep = saveMemory(log, { name: 'Keep', freq: 146.94, offset: -0.6 });
  assert.equal((await call('PUT', `/api/rigs/memories/${keep.id}`, { freq: 1e16 })).status, 400);
  assert.equal(listMemories(log).find((m) => m.id === keep.id)!.freq, 146_940_000);
  // the inventory import goes through the same checks, and keeps nothing of a refused file
  const before = count(log);
  assert.equal((await call('POST', '/api/rigs/import', { memories: [{ name: 'Good', freq: 146.55 }, { name: 'Bad', freq: 1e16 }] })).status, 400);
  assert.equal(count(log), before);
  // a CHIRP row is refused by itself, the good rows around it are kept
  const res = await call('POST', '/api/rigs/memories/import', 'Location,Name,Frequency,Duplex,Offset\n1,A,146.61,,\n2,B,10000000000,,\n3,C,146.64,+,10000000000\n4,D,146.67,split,1e999\n5,E,146.70,,\n');
  assert.equal(res.status, 200);
  assert.equal(res.body.added, 2);
  assert.deepEqual(res.body.rejected, ['B: its frequency is not a radio frequency (up to 300 GHz)', 'C: its offset is not a frequency in MHz', 'D: its offset is not a frequency in MHz']);
  assert.ok(listMemories(log).every((m) => m.freq <= 300e9 && Math.abs(m.offset) <= 300e9));
});

test('sweeps and antennas refuse numbers that cannot be read back', async () => {
  const { log, call } = await app();
  const a = saveAntenna(log, { name: 'Example Vertical' });
  assert.equal((await call('POST', `/api/rigs/antennas/${a.id}/sweeps`, '# GHZ S MA R 50\n14 0.4 1\n1e300 0.2 1\n')).status, 400);
  assert.equal(count(log, 'rigs_sweeps'), 0);
  assert.equal((await call('POST', '/api/rigs/antennas', { name: 'Far', sort: 1e16 })).status, 400);
  assert.equal((await call('PUT', `/api/rigs/antennas/${a.id}`, { sort: -1e16 })).status, 400);
  assert.equal((await call('GET', '/api/rigs/antennas')).status, 200);
});

test('a channel number past what can be read back is refused, also from a CHIRP Location', async () => {
  const { log, call } = await app();
  const r = saveRig(log, { name: 'No channel count' });
  const m = saveMemory(log, { name: 'One', freq: 146.52 });
  assert.equal((await call('POST', `/api/rigs/memories/${m.id}/radios`, { rig: r.id, channel: 1e16 })).status, 400);
  const res = await call('POST', `/api/rigs/memories/import?rig=${r.id}`, 'Location,Name,Frequency\n99999999999999999999,Two,146.55\n');
  assert.equal(res.status, 200);
  assert.equal(listMemories(log).find((x) => x.name === 'Two')!.radios[0]!.channel, 1);
});

test('a row an older version let in does not stop the list, and can be deleted', async () => {
  const { log, call } = await app();
  const good = saveMemory(log, { name: 'Good', freq: 146.52 });
  const bad = saveMemory(log, { name: 'Bad', freq: 146.55 });
  log.db.exec(`UPDATE rigs_memories SET freq_hz = 10000000000000000, offset_hz = 10000000000000000 WHERE id = ${bad.id}`);
  const list = await call('GET', '/api/rigs/memories');
  assert.equal(list.status, 200);
  assert.deepEqual((list.body as unknown as { id: number; freq: number }[]).map((m) => [m.id, m.freq]), [[good.id, 146_520_000], [bad.id, 1e16]]);
  assert.match(exportChirp(log), /Good/);
  const r = saveRig(log, { name: 'Any' });
  assignSlot(log, good.id, r.id);
  assert.equal((await call('PUT', `/api/rigs/memories/${bad.id}`, { name: 'Still bad' })).status, 400);
  assert.equal((await call('PUT', `/api/rigs/memories/${bad.id}`, { freq: 146.55, offset: 0 })).status, 200);
  assert.equal((await call('DELETE', `/api/rigs/memories/${bad.id}`)).status, 200);
});

test('a CHIRP import for a rig that is not there keeps nothing', async () => {
  const { log, call } = await app();
  for (const rig of ['99', 'abc', '-1', '0']) {
    const r = await call('POST', `/api/rigs/memories/import?rig=${rig}`, 'Location,Name,Frequency\n1,Kept,146.52\n');
    assert.equal(r.status, 400, rig);
    assert.deepEqual(r.body, { error: `no rig ${rig}` });
    assert.equal(count(log), 0, rig);
  }
  assert.equal((await call('POST', '/api/rigs/memories/import?rig=', 'Location,Name,Frequency\n1,Kept,146.52\n')).status, 200);
});

test('a CHIRP row whose offset does not parse is that row\'s error', async () => {
  const { log, call } = await app();
  // in a band, out of every band, and a split; an offset nothing uses (simplex) is still ignored
  const res = await call('POST', '/api/rigs/memories/import', 'Location,Name,Frequency,Duplex,Offset\n1,In,146.61,+,oops\n2,Out,162.55,-,oops\n3,Split,146.64,split,oops\n4,Unused,146.67,,oops\n5,Good,146.70,-,0.6\n');
  assert.equal(res.status, 200);
  assert.deepEqual(res.body.rejected, ['In', 'Out', 'Split'].map((n) => `${n}: its offset is not a frequency in MHz`));
  assert.equal(res.body.added, 2);
  assert.deepEqual(listMemories(log).map((m) => m.name).sort(), ['Good', 'Unused']);
});

test('a name that is not text is a 400', async () => {
  const { log, call } = await app();
  const r = saveRig(log, { name: 'Radio' });
  const a = saveAntenna(log, { name: 'Wire' });
  const m = saveMemory(log, { name: 'One', freq: 146.52 });
  for (const name of [{ toString: 1 }, 5, true, ['x'], {}]) {
    for (const [method, path, body] of [
      ['POST', '/api/rigs/memories', { name, freq: 146.52 }],
      ['PUT', `/api/rigs/memories/${m.id}`, { name }],
      ['POST', `/api/rigs/memories/${m.id}/radios`, { rig: r.id, name }],
      ['POST', '/api/rigs/antennas', { name }],
      ['PUT', `/api/rigs/antennas/${a.id}`, { name }],
      ['POST', `/api/rigs/${r.id}/vbanks`, { name, first: 1, last: 2 }],
      ['POST', '/api/rigs', { name }],
      ['POST', '/api/rigs/import', { antennas: [{ name }] }],
      ['POST', '/api/rigs/import', { rigs: [{ name }] }],
      ['POST', '/api/rigs/import', { memories: [{ name, freq: 146.52 }] }],
    ] as const) {
      const out = await call(method, path, body);
      assert.equal(out.status, 400, `${method} ${path} ${JSON.stringify(body)} -> ${JSON.stringify(out.body)}`);
    }
  }
});

test('a channel below 1 is shown as its number', () => {
  const banks = { banks: 'A,B', bankSize: 99, numberFrom: 1, bankInLabel: true };
  assert.equal(channelLabel(banks, 0), '0');
  assert.equal(channelLabel(banks, -3), '-3');
  assert.equal(channelLabel(banks, 100), 'B01');
});

test('a DCS code kept in the notes, on a radio with no DCS, keeps the channel receive only', async () => {
  const { log } = await app();
  const r = saveRig(log, { name: 'No DCS', profile: { dcs: false, tx: '420-450' } });
  const m = saveMemory(log, { name: 'Old', freq: 444.5, offset: 5, notes: 'CHIRP tone mode DTCS 432 NR' });
  assignSlot(log, m.id, r.id, 1);
  const slot = listMemories(log).find((x) => x.id === m.id)!.radios[0]!;
  assert.deepEqual([slot.noTone, slot.rxOnly], [true, true]);
  const row = exportChirp(log, { rig: r.id }).split('\r\n')[1]!.split(',');
  assert.deepEqual([row[3], row[5], row[10]], ['off', '', '023']);
});

/** Run `write` on a second connection just before this one first prepares a statement matching `when`. */
function interleave(log: Log, when: RegExp, write: () => void) {
  const prepare = log.db.prepare.bind(log.db);
  let done = false;
  log.db.prepare = ((sql: string) => {
    if (!done && when.test(sql)) { done = true; write(); }
    return prepare(sql);
  }) as typeof log.db.prepare;
  return () => { log.db.prepare = prepare; assert.ok(done, `nothing matched ${when}`); };
}

test('the bank list and the memory list are read at one moment', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-snap-'));
  cleanup.push(() => rmSync(dir, { recursive: true, force: true }));
  const log = new Log(join(dir, 'w1giv.sqlite'), stations);
  log.db.exec(rigs.schema!);
  const r = saveRig(log, { name: 'Radio', channels: 100 });
  const m = saveMemory(log, { name: 'One', freq: 146.52 });
  assignSlot(log, m.id, r.id, 1);
  saveVBank(log, { name: 'Bank', first: 1, last: 10 }, { rig: r.id });
  const other = new Log(join(dir, 'w1giv.sqlite'), stations);
  cleanup.push(() => { other.close(); log.close(); });
  const move = (to: number) => () => {
    other.db.exec(`BEGIN IMMEDIATE; UPDATE rigs_vbanks SET first_ch = ${to}, last_ch = ${to + 9}; UPDATE rigs_memory_slots SET channel = ${to}; UPDATE rigs_memories SET name = 'At ${to}'; COMMIT`);
  };
  let undo = interleave(log, /FROM rigs_memory_slots s\s+JOIN rigs_memories/, move(21));
  const banks = listVBanks(log);
  undo();
  assert.deepEqual([banks[0]!.first, banks[0]!.members], [1, [m.id]]);
  assert.deepEqual([listVBanks(log)[0]!.first, listVBanks(log)[0]!.members], [21, [m.id]]);
  undo = interleave(log, /FROM rigs_memories ORDER BY/, move(41));
  const list = listMemories(log);
  undo();
  assert.deepEqual([list[0]!.name, list[0]!.radios[0]!.channel, list[0]!.radios[0]!.vbank], ['At 21', 21, 'Bank']);
  assert.equal(log.db.isTransaction, false);
});
