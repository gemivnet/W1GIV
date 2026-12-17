// Virtual banks: named runs of channels kept by W1GIV, the same order on every radio, verified entries first, new
// entries at the end, a full bank refused (only an unverified entry may make room), a layout with free channels.
// Also radios that count channels from 0 and show the plain number (an IC-R7100-style receiver). Invented data only.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseStations } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { rigs } from '../src/features/rigs.ts';
import { saveRig, saveMemory, assignSlot, listMemories, setVerified, assignToVBank, vbankChoices } from '../src/features/rigs/index.ts';
import { listVBanks, saveVBank, deleteVBank, reorderVBank, seedVBanks, layoutVBanks } from '../src/features/rigs/vbanks.ts';
import { channelLabel, channelFromLabel, bankIndex, readProfile } from '../src/features/rigs/fit.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const logs: Log[] = [];
function freshLog(): Log {
  const log = new Log(':memory:', stations);
  log.db.exec(rigs.schema!);
  logs.push(log);
  return log;
}
after(() => { for (const l of logs) l.close(); });

const HT = { nameLen: 10, tx: '144-148, 420-450', memModes: ['FM', 'NFM', 'AM'], ctcss: true, dcs: true };
/** The channels of a radio in order, by entry name. */
const onRadio = (log: Log, rig: number) => listMemories(log).flatMap((m) => m.radios.filter((r) => r.rig === rig).map((r) => [r.channel, m.name] as const))
  .sort((a, b) => a[0] - b[0]).map(([ch, n]) => `${ch}:${n}`);

test('numbering: a radio counting from 0 that shows the plain number, and banks named in the label', () => {
  const r7 = readProfile({ banks: '0-8', bankSize: 100, numberFrom: 0, bankInLabel: false });
  assert.equal(channelLabel(r7, 1), '000');
  assert.equal(channelLabel(r7, 346), '345');
  assert.equal(channelLabel(r7, 900), '899');
  assert.equal(channelFromLabel(r7, '345'), 346);
  assert.equal(channelFromLabel(r7, '000'), 1);
  assert.equal(bankIndex(r7, 346), 3);
  assert.equal(bankIndex(r7, 100), 0);
  assert.equal(bankIndex(r7, 101), 1);
  // the usual radios are unchanged
  const ic = readProfile({ banks: 'A-E', bankSize: 99 });
  assert.equal(ic.numberFrom, 1);
  assert.equal(channelLabel(ic, 23), 'A23');
  assert.equal(channelLabel(ic, 100), 'B01');
  assert.equal(channelFromLabel(ic, 'B01'), 100);
  assert.equal(channelLabel(readProfile({}), 7), '007');
  assert.equal(channelFromLabel(readProfile({}), '7'), 7);
});

test('virtual banks: ranges in the radio, no overlap, one name per radio, inside one of its own banks', () => {
  const log = freshLog();
  const ht = saveRig(log, { name: 'Test HT', model: 'HT-1', channels: 50, profile: HT });
  const base = saveRig(log, { name: 'Test base', model: 'BASE-1', channels: 495, profile: { banks: 'A-E', bankSize: 99 } });
  const a = saveVBank(log, { name: '2 m repeaters', first: 1, last: 10 }, { rig: ht.id });
  assert.equal(a.firstLabel, '001');
  assert.equal(a.size, 10);
  assert.throws(() => saveVBank(log, { name: 'Other', first: 10, last: 12 }, { rig: ht.id }), /overlaps 2 m repeaters/);
  assert.throws(() => saveVBank(log, { name: '2 M Repeaters', first: 20, last: 22 }, { rig: ht.id }), /already has a virtual bank/);
  assert.throws(() => saveVBank(log, { name: 'Late', first: 45, last: 51 }, { rig: ht.id }), /past the radio's 50 channels/);
  assert.throws(() => saveVBank(log, { name: 'Back', first: 9 + 20, last: 20 }, { rig: ht.id }), /comes before/);
  assert.throws(() => saveVBank(log, { name: '', first: 30, last: 31 }, { rig: ht.id }), /needs a name/);
  // labels work for the radio's own banks, and a virtual bank stays inside one of them
  const b = saveVBank(log, { name: '2 m repeaters', first: 'A01', last: 'A40' }, { rig: base.id });
  assert.equal(b.lastLabel, 'A40');
  assert.throws(() => saveVBank(log, { name: 'Across', first: 'A90', last: 'B05' }, { rig: base.id }), /stays inside one of the radio's banks/);
  const moved = saveVBank(log, { first: 2, last: 12 }, { id: a.id });
  assert.equal(moved.name, '2 m repeaters');
  assert.equal(moved.first, 2);
  assert.deepEqual(deleteVBank(log, a.id), { ok: true });
  assert.equal(listVBanks(log, ht.id).length, 0);
});

test('first virtual banks come from what is on the radio, by Category and band, and nothing moves', () => {
  const log = freshLog();
  const ht = saveRig(log, { name: 'Test HT', model: 'HT-1', channels: 50, profile: HT });
  const put = (name: string, freq: number, group: string, ch: number) => assignSlot(log, saveMemory(log, { name, freq, group }).id, ht.id, ch);
  put('K1ABC rpt', 146.94, 'Repeaters', 1); put('K1ABD rpt', 147.12, 'Repeaters', 2);
  put('N0CALL rpt', 444.5, 'Repeaters', 3); put('N0CALM rpt', 442.1, 'Repeaters', 5);
  put('WX 1', 162.55, 'Weather', 6); put('WX 2', 162.4, 'Weather', 7);
  const before = onRadio(log, ht.id);
  const made = seedVBanks(log, ht.id);
  assert.deepEqual(made.map((b) => [b.name, b.first, b.last]), [['Repeaters 2 m', 1, 2], ['Repeaters 70 cm', 3, 5], ['Weather', 6, 7]]);
  assert.deepEqual(onRadio(log, ht.id), before);
  assert.equal(listMemories(log).find((m) => m.name === 'WX 1')!.radios[0]!.vbank, 'Weather');
  assert.throws(() => seedVBanks(log, ht.id), /has virtual banks already/);
});

/** Two HTs with a 2 m repeaters virtual bank of 4 channels each, sharing three entries. */
function twoRadios() {
  const log = freshLog();
  const a = saveRig(log, { name: 'HT A', model: 'HT-A', channels: 20, profile: HT });
  const b = saveRig(log, { name: 'HT B', model: 'HT-B', channels: 20, profile: HT });
  const mk = (name: string, freq: number) => saveMemory(log, { name, freq, group: 'Repeaters' }).id;
  const [r1, r2, r3, own] = [mk('R1', 146.61), mk('R2', 146.79), mk('R3', 147.03), mk('Own B', 147.27)];
  const va = saveVBank(log, { name: '2 m repeaters', first: 1, last: 4 }, { rig: a.id });
  const vb = saveVBank(log, { name: '2 m repeaters', first: 5, last: 8 }, { rig: b.id });
  for (const [m, ch] of [[r1, 1], [r2, 2], [r3, 3]] as const) assignSlot(log, m, a.id, ch);
  for (const [m, ch] of [[r1, 5], [own, 6], [r2, 7], [r3, 8]] as const) assignSlot(log, m, b.id, ch);
  return { log, a, b, va, vb, r1, r2, r3, own };
}

test('moving entries in a virtual bank moves them on every radio with the same bank; their own entries stay put', () => {
  const { log, a, b, va, r1, r2, r3 } = twoRadios();
  const changed = reorderVBank(log, va.id, [r3, r1, r2]);
  assert.equal(changed.length, 2);
  assert.deepEqual(onRadio(log, a.id), ['1:R3', '2:R1', '3:R2']);
  assert.deepEqual(onRadio(log, b.id), ['5:R3', '6:Own B', '7:R1', '8:R2']);
  assert.throws(() => reorderVBank(log, va.id, [r1, r2]), /each of the 3 entries/);
});

test('verified entries come first in every virtual bank, on every radio, and go back when the mark is cleared', () => {
  const { log, a, b, r3 } = twoRadios();
  setVerified(log, r3, { state: 'rx' });
  assert.deepEqual(onRadio(log, a.id), ['1:R3', '2:R1', '3:R2']);
  assert.deepEqual(onRadio(log, b.id), ['5:R3', '6:R1', '7:Own B', '8:R2']);
  setVerified(log, r3, { state: '' });
  assert.deepEqual(onRadio(log, a.id), ['1:R3', '2:R1', '3:R2'], 'clearing keeps the order it has, at the head of the unverified');
});

test('a new entry goes at the end of its virtual bank; a full bank names the unverified entry that could make room', () => {
  const { log, a, b, r1 } = twoRadios();
  const nu = saveMemory(log, { name: 'New rpt', freq: 145.39, group: 'Repeaters' }).id;
  const choices = vbankChoices(log, nu, '2 m repeaters');
  assert.deepEqual(choices.map((c) => [c.rigName, c.bank.free, c.on]), [['HT-A', 1, null], ['HT-B', 0, null]]);
  assert.equal(choices[1]!.bank.dropCandidate!.name, 'R3');
  const s = assignToVBank(log, nu, a.id, '2 m repeaters');
  assert.equal(s.channel, 4);
  assert.equal(s.vbank, '2 m repeaters');
  assert.throws(() => assignToVBank(log, nu, b.id, '2 m repeaters'), /full \(4 channels\): taking out R3, which is not verified, would make room/);
  // with every entry verified nothing may go
  for (const id of listMemories(log).filter((m) => m.radios.some((r) => r.rig === b.id)).map((m) => m.id)) setVerified(log, id, { state: 'rx' });
  assert.throws(() => assignToVBank(log, nu, b.id, '2 m repeaters', { makeRoom: true }), /every entry in it is verified/);
  setVerified(log, r1, { state: '' });
  const made = assignToVBank(log, nu, b.id, '2 m repeaters', { makeRoom: true });
  assert.equal(made.tookOut!.name, 'R1');
  assert.equal(onRadio(log, b.id).includes('8:New rpt'), true);
  assert.throws(() => assignToVBank(log, nu, b.id, '2 m repeaters'), /already on HT B, channel 008/);
  assert.throws(() => assignToVBank(log, nu, a.id, 'Nothing'), /no virtual bank called Nothing/);
});

test('a refused entry puts back the one taken out to make room', () => {
  const { log, b } = twoRadios();
  const air = saveMemory(log, { name: 'Tower', freq: 118.3, mode: 'AM', group: 'Airports' }).id;
  saveRig(log, { profile: { memModes: ['FM'] } }, b.id);
  const before = onRadio(log, b.id);
  assert.throws(() => assignToVBank(log, air, b.id, '2 m repeaters', { makeRoom: true }), /does not fit/);
  assert.deepEqual(onRadio(log, b.id), before);
});

test('layout: banks repacked with free channels, unverified entries taken out only when it does not fit', () => {
  const log = freshLog();
  const ht = saveRig(log, { name: 'Small HT', model: 'HT-S', channels: 10, profile: HT });
  const ids: number[] = [];
  for (let i = 0; i < 8; i++) ids.push(saveMemory(log, { name: `E${i}`, freq: 146.4 + i * 0.03, group: 'Simplex' }).id);
  ids.forEach((id, i) => assignSlot(log, id, ht.id, i + 1));
  saveVBank(log, { name: 'One', first: 1, last: 5 }, { rig: ht.id });
  saveVBank(log, { name: 'Two', first: 6, last: 8 }, { rig: ht.id });
  setVerified(log, ids[4]!, { state: 'rx' });
  const before = onRadio(log, ht.id);
  // 8 entries + 2 free in each of 2 banks = 12 > 10: two unverified go, each from the bank with the most of them
  // (One has 4, then both have 3 and the later bank gives)
  const plan = layoutVBanks(log, ht.id);
  assert.equal(plan.applied, false);
  assert.deepEqual(onRadio(log, ht.id), before, 'shown only');
  assert.deepEqual(plan.tookOut.map((x) => x.name), ['E3', 'E7']);
  assert.deepEqual(plan.banks.map((b) => [b.name, b.to, b.entries]), [['One', '001-006', 4], ['Two', '007-010', 2]]);
  const done = layoutVBanks(log, ht.id, { apply: true });
  assert.equal(done.applied, true);
  assert.deepEqual(onRadio(log, ht.id), ['1:E4', '2:E0', '3:E1', '4:E2', '7:E5', '8:E6']);
  assert.deepEqual(listVBanks(log, ht.id).map((b) => [b.name, b.first, b.last, b.free]), [['One', 1, 6, 2], ['Two', 7, 10, 2]]);
  // all verified and still short: refused
  for (const id of ids) setVerified(log, id, { state: 'rx' });
  assert.throws(() => layoutVBanks(log, ht.id, { spare: 3 }), /short .* every entry left is verified/);
  // a channel outside every virtual bank stops a layout
  saveVBank(log, { first: 1, last: 3 }, { id: listVBanks(log, ht.id)[0]!.id });
  assert.throws(() => layoutVBanks(log, ht.id), /not in any virtual bank/);
});

test('layout on a radio with its own banks keeps each virtual bank in its bank', () => {
  const log = freshLog();
  const base = saveRig(log, { name: 'Base', model: 'BASE-1', channels: 30, profile: { banks: 'A-C', bankSize: 10 } });
  for (let i = 0; i < 4; i++) assignSlot(log, saveMemory(log, { name: `B${i}`, freq: 446 + i * 0.1, group: 'Simplex' }).id, base.id, 11 + i);
  saveVBank(log, { name: 'UHF', first: 'B01', last: 'B04' }, { rig: base.id });
  const plan = layoutVBanks(log, base.id);
  assert.deepEqual(plan.banks.map((b) => b.to), ['B01-B06']);
  assert.equal(plan.moved, 0);
});
