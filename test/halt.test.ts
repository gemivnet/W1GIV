// What a Halt has to do whatever else goes wrong, and what must not go out after it (review, 2026-12-22). WSJT-X is
// played by calls to the hub; the clock is set by hand.
import './fakes/own-tmp.ts';
import { createServer } from 'node:net';
import type { AddressInfo, Socket } from 'node:net';
import { chmodSync, existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, test } from 'node:test';
import assert from 'node:assert/strict';
import { parseStations, type Config } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';

import { acquireRig, saveRig, stopWatchers } from '../src/features/rigs/index.ts';
import { sendRefusal } from '../src/features/sstv/index.ts';
import { keepUnlogged, retryUnlogged, stopUnlogged, unloggedCount, unloggedTiming } from '../src/features/unlogged.ts';
import { cqTiming, encode, hubFor, logOrHold, pendingList, wsjtx, type Hub, type Instance, type WStatus } from '../src/features/wsjtx.ts';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    name: Home\n    grid: DM79wa\n    from: 2024-01-01\n    dxcc: 291\n    upload: true\n    tqsl_location: Home\n');
let T = Date.parse('2026-06-15T18:00:00Z');
const at = (ms: number) => { T = ms; process.env.W1GIV_FAKE_NOW = new Date(T).toISOString(); };
const nap = (ms: number) => new Promise((r) => setTimeout(r, ms));
afterEach(() => { delete process.env.W1GIV_LICENSE_CLASS; at(Date.parse('2026-06-15T18:00:00Z')); });
at(T);

const base: WStatus = { dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: false, rxDf: 1500, txDf: 1500, deCall: 'N0CALL', deGrid: 'DM79', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, specialOp: 0, freqTol: null, trPeriod: null, config: '', txMessage: '' } as WStatus;
function world(path = ':memory:') {
  const log = new Log(path, stations); applySchemas(log);
  const cfg = { stations, dbPath: path } as unknown as Config, hub = hubFor(log, cfg);
  const sent: string[] = []; let fail: (id: string) => boolean = () => false;
  hub.send = async (i: Instance, b: Buffer) => {
    if (fail(i.id)) throw new Error('send ENETUNREACH');
    sent.push(`${i.id} ${({ 4: 'reply', 8: 'halt', 9: 'freetext' } as Record<number, string>)[b.readUInt32BE(8)] ?? b.readUInt32BE(8)}`);
  };
  const says = (id: string, o: Partial<WStatus> = {}) => hub.handle(encode.status(id, { ...base, ...o }), { address: '127.0.0.1', port: 9 });
  const post = (p: string, body: unknown, broken = false) => wsjtx.routes!.find((r) => r.path === p)!.handle({ log, cfg, body: async () => { if (broken) throw new Error('not JSON'); return body; }, params: {}, url: new URL('http://x/') } as never) as Promise<{ status?: number; body?: { error?: string } }>;
  const page = () => wsjtx.routes!.find((r) => r.path === '/api/wsjtx/watching')!.handle({ log, cfg } as never);
  return { log, cfg, hub, sent, says, post, page, failing: (f: typeof fail) => { fail = f; } };
}
const inside = (h: Hub) => h as unknown as Record<string, unknown> & { cqTick(i: Instance): void; startRun(i: Instance, t: string): void };
const on = { transmitting: true, txEnabled: true };
const halts = (s: string[], id = 'A') => s.filter((x) => x === `${id} halt`).length;

/** WSJT-X being restarted for lost audio while it called CQ, the program closed at this moment. */
function restarting(w: ReturnType<typeof world>) {
  w.says('A');
  Object.assign(inside(w.hub), { restartWsjtxAt: T, resumeCq: 'CQ N0CALL DM79', resumeBand: '20M' });
  assert.equal(w.hub.audioReport(50, true).restartWsjtx, true);
  w.hub.instances.clear();
  at(T + 5_000);
}
const back = (w: ReturnType<typeof world>) => { at(T + 25_000); w.says('A'); w.sent.length = 0; at(T + 500); return [w.hub.audioReport(50, true), w.hub.audioReport(50, true)]; };

test('Halt while WSJT-X restarts: told that none is linked, and the planned CQ does not go out when it is back', async () => {
  const w = world(); w.page(); restarting(w);
  const r = await w.post('/api/wsjtx/halt', { id: 'A' });
  assert.equal(r.status, 422); assert.match(r.body!.error!, /no WSJT-X is linked/);
  w.page();
  assert.ok(!back(w).some((x) => x.enableTx)); assert.deepEqual(w.sent, []);
});

test('a CQ goes on after a restart only while somebody is at a page', () => {
  const w = world(); restarting(w);
  assert.ok(!back(w).some((x) => x.enableTx)); assert.deepEqual(w.sent, []);
  const v = world(); restarting(v); v.page();
  assert.ok(back(v).some((x) => x.enableTx)); assert.deepEqual(v.sent, ['A freetext']);
});

test('Halt for a WSJT-X that is gone, or with a body that cannot be read, stops the ones that are there', async () => {
  for (const broken of [false, true]) {
    const w = world(); w.says('A', on); w.sent.length = 0;
    await w.post('/api/wsjtx/halt', { id: 'GONE' }, broken);
    assert.equal(halts(w.sent), 1);
  }
});

test('one WSJT-X that cannot be reached: the Halt says so, and the others still get theirs and both repeats', async () => {
  const w = world(); w.says('B', on); w.says('A', on); w.sent.length = 0;
  w.failing((id) => id === 'B');
  await assert.rejects(w.post('/api/wsjtx/halt', {}), /ENETUNREACH/);
  await nap(1400);
  assert.equal(halts(w.sent), 3);
});

test('Halt just after a click is repeated; a click after the Halt ends the repeats', async () => {
  const w = world(); w.says('A', on); w.hub.clicked(w.hub.instances.get('A')!);
  at(T + 50); w.sent.length = 0;
  await w.post('/api/wsjtx/halt', {});
  await nap(600); assert.equal(halts(w.sent), 2);
  at(T + 600); w.hub.clicked(w.hub.instances.get('A')!);
  await nap(800); assert.equal(halts(w.sent), 2);
});

test('Queue next right after Halt leaves the repeats alone', async () => {
  const w = world(); w.says('A', on); w.sent.length = 0;
  await w.post('/api/wsjtx/halt', {}); at(T + 20);
  const d = { seq: 1, utc: '18:00:00', message: 'CQ K2DEF EM29', call: 'K2DEF', band: '20M', toMe: false } as never;
  await w.hub.answerClick(w.hub.instances.get('A')!, d, { queue: true });
  await nap(1400); assert.equal(halts(w.sent), 3);
});

test('outside the license class in the middle of a transmission: halted on every status, said once', () => {
  process.env.W1GIV_LICENSE_CLASS = 'general';
  const w = world(); w.says('A', { dialHz: 0 }); w.says('A', { ...on, dialHz: 0 }); w.sent.length = 0;
  w.says('A', { ...on, dialHz: 14_020_000 }); w.says('A', { ...on, dialHz: 14_020_000 });
  assert.equal(halts(w.sent), 2);
  assert.equal(w.hub.instances.get('A')!.notices.filter((n) => /Transmit stopped/.test(n.text)).length, 1);
  const ok = world(); ok.says('A', on); ok.sent.length = 0; ok.says('A', on);
  assert.deepEqual(ok.sent, []);
});

test('60 m in the middle of a transmission: outside the segment, or found there with the power unknown, is halted', () => {
  const read = (w: ReturnType<typeof world>) => { w.hub.readPower = (async () => ({ rid: null, watts: null })) as never; };
  const w = world(); read(w); w.says('A', { dialHz: 0 }); w.says('A', { ...on, dialHz: 0 }); w.sent.length = 0;
  w.says('A', { ...on, dialHz: 5_357_000, txDf: 1500 });
  assert.equal(halts(w.sent), 1, 'the power is not known');
  const v = world(); read(v); v.says('A', { dialHz: 5_357_000 });
  const i = v.hub.instances.get('A')!; i.power60 = { rid: null, watts: 9, at: Date.now() } as never;
  v.says('A', { ...on, dialHz: 5_357_000 }); v.sent.length = 0;
  i.power60 = undefined; v.says('A', { ...on, dialHz: 5_357_000 });
  assert.equal(halts(v.sent), 0, 'one lost reading later on stops nothing');
  v.says('A', { ...on, dialHz: 5_300_000 });
  assert.equal(halts(v.sent), 1, 'moved off the segment');
});

test('a license class that cannot be read: nothing goes out; none set: nothing is checked', () => {
  process.env.W1GIV_LICENSE_CLASS = 'genral';
  const w = world(); w.says('A'); w.sent.length = 0; w.says('A', { txEnabled: true });
  assert.equal(halts(w.sent), 1); w.says('A', on); assert.equal(halts(w.sent), 2);
  assert.match(w.hub.instances.get('A')!.notices.map((n) => n.text).join(), /cannot be read/);
  assert.match(sendRefusal(14_230_000, 'USB')!, /cannot be read/);
  process.env.W1GIV_LICENSE_CLASS = ' ';
  const v = world(); v.says('A'); v.sent.length = 0; v.says('A', on); assert.deepEqual(v.sent, []);
});

test('the CQ run ends without a page, also when the clock was set back', () => {
  for (const step of [0, -3600_000]) {
    const w = world(); w.says('A', { txEnabled: true, txMessage: 'CQ N0CALL DM79' }); w.page();
    const i = w.hub.instances.get('A')!; inside(w.hub).startRun(i, 'CQ N0CALL DM79');
    at(T + step + 200_000); w.sent.length = 0; inside(w.hub).cqTick(i);
    assert.equal(i.run, undefined); assert.equal(halts(w.sent), 1);
    at(Date.parse('2026-06-15T18:00:00Z'));
  }
});

test('a click while the server is about to answer a caller by itself: the click wins; one that only queues a station does not stop the answer', async () => {
  for (const click of ['call', 'queue', 'none', 'halt']) {
    const w = world(); at(Date.parse('2026-06-15T18:00:15.400Z'));
    const day = Math.floor(T / 86_400_000) * 86_400_000;
    w.says('A', { txEnabled: true, txMessage: 'CQ N0CALL DM79' }); w.sent.length = 0;
    w.hub.handle(encode.decode('A', { isNew: true, timeMs: T - 15_400 - day, snr: -5, dt: 0.1, df: 900, mode: '~', message: 'N0CALL K1AUT DM65', lowConfidence: false, offAir: false }), { address: '127.0.0.1', port: 9 });
    at(T + 100);
    const inst = w.hub.instances.get('A')!;
    if (click === 'call') w.hub.clicked(inst);
    if (click === 'halt') await w.hub.haltAll(false);
    if (click === 'queue') await w.hub.answerClick(inst, { ...inst.decodes.at(-1)!, call: 'K2DEF', message: 'CQ K2DEF EM29', toMe: false }, { queue: true });
    await nap(cqTiming.waitMs + 100);
    assert.equal(w.sent.filter((x) => x === 'A reply').length, click === 'call' || click === 'halt' ? 0 : 1, click);
  }
});

const rec = { CALL: 'K1HLD', QSO_DATE: '20260615', TIME_ON: '170000', BAND: '20m', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa' };
test('a kept contact that is already on the review list is not put there twice, also with an empty field', async () => {
  unloggedTiming.retryMs = 20;
  const path = join(mkdtempSync(join(tmpdir(), 'w1giv-')), 'w.sqlite'), w = world(path), r = { ...rec, COMMENT: '' };
  logOrHold(w.cfg, w.log, r, 'A', 'waiting', 'await73');
  keepUnlogged(w.log, { rec: r, instance: 'A', hold: 'waiting', kind: 'await73' }); stopUnlogged(w.log);
  const again = world(path); again.hub.retryKept(); await nap(100);
  assert.equal(pendingList(again.log).length, 1); assert.equal(unloggedCount(again.log), 0);
  keepUnlogged(again.log, { rec: { ...rec, CALL: 'K1TWO' }, instance: 'A', hold: 'waiting', kind: 'await73' }); stopUnlogged(again.log);
  const third = world(path); third.hub.retryKept(); await nap(100);
  assert.equal(pendingList(third.log).find((x) => x.call === 'K1TWO')?.kind, 'await73', 'it still waits for their 73');
  stopUnlogged(third.log);
});

test('a file of kept contacts that cannot be read is never removed, and goes in once it can be', { skip: process.getuid?.() === 0 }, async () => {
  unloggedTiming.retryMs = 20;
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-')), path = join(dir, 'w.sqlite'), f = join(dir, 'unlogged.adi'), w = world(path);
  keepUnlogged(w.log, { rec, instance: 'A', hold: null }); stopUnlogged(w.log); chmodSync(f, 0);
  const again = world(path), seen: string[] = [];
  keepUnlogged(again.log, { rec: { ...rec, CALL: 'K1NEW' }, instance: 'A', hold: null });
  retryUnlogged(again.log, (u) => { seen.push(u.rec.CALL!); });
  await nap(100); assert.deepEqual(seen, ['K1NEW']); assert.ok(existsSync(f));
  chmodSync(f, 0o600); assert.match(readFileSync(f, 'utf8'), /K1HLD/);
  await nap(100); assert.deepEqual(seen, ['K1NEW', 'K1HLD']); assert.ok(!existsSync(f));
  stopUnlogged(again.log);
});

test('a contact waiting for 73 that the log refuses to replace: the older one stays, the new one is kept as waiting', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-')), w = world(join(dir, 'w.sqlite')); w.says('A');
  const i = w.hub.instances.get('A')!; i.watchSince = T - 3600_000;
  Object.assign(w.hub, { wants73: () => true }); i.addressed.set('x', { call: 'K1HLD', band: '20M', at: T - 30_000, message: 'N0CALL K1HLD R-05' } as never);
  const adif = (t: string) => `<CALL:5>K1HLD<QSO_DATE:8>20260615<TIME_ON:6>${t}<BAND:3>20m<MODE:3>FT8<STATION_CALLSIGN:6>N0CALL<MY_GRIDSQUARE:6>DM79wa<EOR>`;
  const logAdif = (a: string) => (w.hub as unknown as { logAdif(i: Instance, a: string): unknown }).logAdif(i, a);
  logAdif(adif('175900')); assert.equal(pendingList(w.log).length, 1);
  w.log.db.exec("CREATE TRIGGER full BEFORE INSERT ON wsjtx_pending BEGIN SELECT RAISE(ABORT, 'full'); END");
  logAdif(adif('175930'));
  assert.equal(pendingList(w.log).length, 1); assert.equal(unloggedCount(w.log), 1);
  assert.match(readFileSync(join(dir, 'unlogged.adi'), 'utf8'), /APP_W1GIV_KIND:7>await73/i, 'still waiting for their 73, not logged without it');
  w.log.db.exec('DROP TRIGGER full'); logAdif(adif('175945'));
  assert.deepEqual(pendingList(w.log).map((x) => x.time), ['175945']);
  w.log.db.exec("UPDATE wsjtx_pending SET adif = '{'"); logAdif(adif('175950'));
  assert.ok(pendingList(w.log).some((x) => x.time === '175950'), 'a damaged row stops nothing');
  stopUnlogged(w.log);
});

test('their 73 comes while the contact is kept because the log cannot be written: it is logged, not put on the waiting list', async () => {
  unloggedTiming.retryMs = 20;
  const w = world(join(mkdtempSync(join(tmpdir(), 'w1giv-')), 'w.sqlite')); w.says('A');
  const i = w.hub.instances.get('A')!, theirs = (message: string) => i.addressed.set('x', { call: 'K1HLD', band: '20M', at: T, message } as never);
  theirs('N0CALL K1HLD R-05');
  keepUnlogged(w.log, { rec, instance: 'A', hold: 'K1HLD has not sent 73 yet.', kind: 'await73' });
  logOrHold(w.cfg, w.log, { ...rec, TIME_ON: '165930' }, 'A', 'K1HLD has not sent 73 yet.', 'await73'); // an older copy
  theirs('N0CALL K1HLD 73');
  w.hub.retryKept(); await nap(100);
  assert.equal(pendingList(w.log).length, 0); assert.equal(w.log.qsos().length, 1);
  stopUnlogged(w.log);
});

test('WSJT-X crashed while transmitting: unkeyed while satellite tracking has the rig, left alone while a picture is sent', async (t) => {
  let ptt = '1'; const socks: Socket[] = [], srv = createServer((s) => { socks.push(s); s.on('error', () => {}); s.on('data', (d) => { for (const l of String(d).split('\n').filter(Boolean)) { if (l === '+T 0') ptt = '0'; s.write(`x:\n${l === '+t' ? `PTT: ${ptt}` : '0'}\nRPRT 0\n`); } }); });
  await new Promise<void>((f) => srv.listen(0, '127.0.0.1', f)); const w = world(); t.after(() => { stopWatchers(w.log); for (const s of socks) s.destroy(); srv.close(); });
  const rig = saveRig(w.log, { name: 'R', control: 'rigctld', rigctld: `127.0.0.1:${(srv.address() as AddressInfo).port}`, active: true });
  w.says('A', on); at(T + 45_000);
  let free = acquireRig(w.log, rig.id, 'the SSTV sender');
  await w.hub.unkeyOrphan(); assert.equal(ptt, '1');
  free(); free = acquireRig(w.log, rig.id, 'the Doppler tracker');
  await w.hub.unkeyOrphan(); assert.equal(ptt, '0');
  free();
});
