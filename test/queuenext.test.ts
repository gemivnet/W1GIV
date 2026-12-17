// Queue next (src/features/queuenext.ts and the hub's queueTick): a station clicked during our contact, or while it
// works someone else, is called once both are over; never while it is busy (2026-12-14). Invented calls only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createSocket } from 'node:dgram';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { encode, Hub, Reader, T, type Instance, type WDecode, type WStatus } from '../src/features/wsjtx.ts';
import { contactOn, exchangeWith, queueNext, sendingTo, workingWith } from '../src/features/queuenext.ts';
import { hubFor, wsjtx } from '../src/features/wsjtx.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const live = stations.find((s) => !s.archive)!;
const me = live.callsign;
const cfg = { stations } as Config;
const status: WStatus = {
  dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: true,
  rxDf: 1500, txDf: 1200, deCall: me, deGrid: live.grid.slice(0, 4), dxGrid: '', txWatchdog: false, subMode: '', fastMode: false,
  trPeriod: 15, config: 'Default', txMessage: '',
};
const at = (hms: string) => { const [h, m, s] = hms.split(':').map(Number); return ((h! * 60 + m!) * 60 + s!) * 1000; };
const dec = (message: string, hms = '12:30:15', df = 1000): WDecode => ({ isNew: true, timeMs: at(hms), snr: -10, dt: 0.2, df, mode: '~', message, lowConfidence: false, offAir: false });

/** A hub with one WSJT-X instance whose packets to WSJT-X are collected. */
async function rig(t: { after: (f: () => void) => void }) {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const hub = new Hub(log, cfg);
  await hub.listen(0, '127.0.0.1');
  const fake = createSocket('udp4');
  await new Promise<void>((r) => fake.bind(0, '127.0.0.1', () => r()));
  const got: number[] = [];
  fake.on('message', (b) => { const r = new Reader(b); r.u32(); r.u32(); got.push(r.u32()); });
  t.after(() => { fake.close(); hub.close(); });
  const send = async (b: Buffer) => { await new Promise<void>((r) => fake.send(b, hub.listening.port, '127.0.0.1', () => r())); };
  const settle = async (n = 15) => { for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 10)); };
  await send(encode.heartbeat('WSJT-X'));
  await send(encode.status('WSJT-X', status));
  await settle();
  const inst = () => [...hub.instances.values()][0] as Instance;
  const decode = async (m: string, hms?: string) => { await send(encode.decode('WSJT-X', dec(m, hms))); await settle(); return inst().decodes.at(-1)!; };
  return { hub, got, send, settle, inst, decode, replies: () => got.filter((x) => x === T.Reply).length };
}

test('queue next: who a station is working, from its newest message', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:31.000Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  const now = Date.parse(process.env.W1GIV_FAKE_NOW);
  await r.decode('CQ K1ABC FN42', '12:30:00');
  assert.equal(workingWith(r.inst(), 'K1ABC', '20M', me, now), null, 'a CQ: free');
  await r.decode('K2XYZ K1ABC -12', '12:30:15');
  assert.equal(workingWith(r.inst(), 'K1ABC', '20M', me, now), 'K2XYZ', 'a report to someone else: busy');
  assert.equal(workingWith(r.inst(), 'K1ABC', '40M', me, now), null, 'another band says nothing');
  await r.decode('K2XYZ K1ABC RR73', '12:30:15');
  assert.equal(workingWith(r.inst(), 'K1ABC', '20M', me, now), null, 'their RR73 ends it');
  await r.decode('K3QQ K1ABC FN42', '12:30:15');
  assert.equal(workingWith(r.inst(), 'K1ABC', '20M', me, now), 'K3QQ', 'answering someone else with a grid: busy');
  await r.decode(`${me} K1ABC -05`, '12:30:15');
  assert.equal(workingWith(r.inst(), 'K1ABC', '20M', me, now), null, 'calling us is not busy');
  assert.equal(workingWith(r.inst(), 'K1ABC', '20M', me, now + 180_000), null, 'two minutes of silence: nothing known');
});

test('queue next: our contact is on while Tx is on, and after our RR73 until their turn has gone by', () => {
  const now = Date.parse('2026-12-09T12:31:00Z');
  const inst = { status: { ...status }, addressed: new Map(), decodes: [], lastSeen: new Date(now).toISOString() } as unknown as Instance;
  assert.equal(contactOn(inst, now), false);
  inst.status = { ...status, txEnabled: true };
  assert.equal(contactOn(inst, now), true);
  inst.status = { ...status };
  inst.wait = { dx: 'K1ABC', since: now - 5000, until: now + 28_000, last: `K1ABC ${me} -05`, replied: false };
  assert.equal(contactOn(inst, now), true, 'Tx off after the last try: they still get two slots to answer');
  assert.equal(contactOn(inst, now + 29_000), false, 'then it is over');
  inst.wait = undefined;
  inst.lastTx = { start: Date.parse('2026-12-09T12:30:45.4Z'), end: Date.parse('2026-12-09T12:30:59Z'), message: `K1ABC ${me} RR73` };
  assert.equal(contactOn(inst, now + 2000), true, 'their turn after our RR73');
  assert.equal(contactOn(inst, Date.parse('2026-12-09T12:31:16Z')), false, 'it went by');
  inst.addressed.set('K1ABC|20M', { call: 'K1ABC', band: '20M', at: Date.parse('2026-12-09T12:31:13Z'), utc: '123100', snr: -5, message: `${me} K1ABC 73` });
  assert.equal(contactOn(inst, Date.parse('2026-12-09T12:31:14Z')), false, 'their 73 ends it at once');
  inst.lastTx = { ...inst.lastTx, message: `K1ABC ${me} 73` };
  assert.equal(contactOn(inst, now), false, 'our 73 ends it');
  const q = { d: {} as never, call: 'K2XYZ', band: '40M', at: now };
  assert.deepEqual(queueNext(inst, q, me, now), { do: 'drop', why: 'the radio went to another band' });
});

test('queue next: a click during a contact waits for it to end, then answers once', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:31.000Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, dxCall: 'K9AAA', txMessage: `K9AAA ${me} R-05` }));
  const cq = await r.decode('CQ K1ABC FN42');
  const res = await r.hub.answerClick(r.inst(), cq, { queue: true });
  assert.deepEqual(res, { next: false, queued: { with: null } });
  assert.equal(r.inst().queued?.call, 'K1ABC');
  r.hub.queueTick(r.inst());
  await r.settle();
  assert.equal(r.replies(), 0, 'nothing while our contact is on');
  await r.send(encode.status('WSJT-X', { ...status, dxCall: 'K9AAA', txMessage: `K9AAA ${me} 73` }));
  await r.settle();
  r.hub.queueTick(r.inst());
  await r.settle(30);
  assert.equal(r.replies(), 1, 'answered once the contact is over');
  assert.equal(r.inst().queued, undefined);
  r.hub.queueTick(r.inst());
  await r.settle();
  assert.equal(r.replies(), 1, 'only once');
});

test('queue next: a station busy with someone else is not called until it is free', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:31.000Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  const cq = await r.decode('CQ K1ABC FN42', '12:30:00');
  await r.decode('K2XYZ K1ABC -12', '12:30:15');
  const res = await r.hub.answerClick(r.inst(), cq);
  assert.deepEqual(res, { next: false, queued: { with: 'K2XYZ' } }, 'a click on a busy station waits');
  r.hub.queueTick(r.inst());
  await r.settle();
  assert.equal(r.replies(), 0);
  assert.match(r.inst().notices[0]!.text, /K1ABC is working K2XYZ/);
  await r.decode('K2XYZ K1ABC RR73', '12:30:15');
  r.hub.queueTick(r.inst());
  await r.settle(30);
  assert.equal(r.replies(), 1, 'free after their RR73: called');
});

test('queue next: another click, a Halt or the busy limit drops it', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:31.000Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, dxCall: 'K9AAA' }));
  const cq = await r.decode('CQ K1ABC FN42');
  await r.hub.answerClick(r.inst(), cq, { queue: true });
  await r.hub.haltAll(false);
  assert.equal(r.inst().queued, undefined, 'Halt clears it at once');
  // a stop by the server (SWR, a retune) ends it on the next tick, with a word why
  await r.hub.answerClick(r.inst(), cq, { queue: true });
  r.hub.dropPlans(r.inst());
  r.hub.queueTick(r.inst());
  assert.equal(r.inst().queued, undefined, 'a server stop');
  assert.match(r.inst().notices[0]!.text, /queued call to K1ABC was dropped: transmitting was stopped/);

  const other = await r.decode('CQ K5ZZQ EM10');
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:32.000Z';
  await r.hub.answerClick(r.inst(), cq, { queue: true });
  await r.hub.answerClick(r.inst(), other, { queue: true });
  assert.equal(r.inst().queued?.call, 'K5ZZQ', 'the newest click wins');

  await r.decode('K2XYZ K5ZZQ -12', '12:30:15');
  await r.send(encode.status('WSJT-X', { ...status }));
  await r.settle();
  r.hub.queueTick(r.inst());
  assert.ok(r.inst().queued?.busySince, 'waiting on a busy station');
  r.inst().queued!.busySince! -= 181_000;
  r.hub.queueTick(r.inst());
  assert.equal(r.inst().queued, undefined, 'busy for over 3 minutes');
  assert.match(r.inst().notices[0]!.text, /K5ZZQ was still working K2XYZ after 3 minutes/);
});

test('queue next: the 2026-12-14 case: answered, then heard working someone before our first call, is stopped and called when free', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:59.800Z'; // 14.8 s into our slot: goes to WSJT-X at once, for 12:31:15
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  r.inst().lastTx = { start: Date.parse('2026-12-09T12:30:45.4Z'), end: Date.parse('2026-12-09T12:30:59Z'), message: `K9AAA ${me} 73` };
  const cq = await r.decode('CQ K1ABC FN42', '12:30:30');
  await r.hub.answerClick(r.inst(), cq);
  await r.settle(20);
  assert.equal(r.replies(), 1, 'answered: nothing said they were busy yet');
  // WSJT-X: Tx on for K1ABC, and its Tx message is still the last one sent
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, dxCall: 'K1ABC', txMessage: `K9AAA ${me} 73` }));
  await r.settle();
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:31:13.500Z';
  await r.decode('K2XYZ K1ABC -12', '12:31:00');
  assert.ok(r.got.includes(T.HaltTx), 'our first call is stopped');
  assert.equal(r.inst().queued?.call, 'K1ABC', 'and they are called once free');
  await r.send(encode.status('WSJT-X', { ...status, dxCall: 'K1ABC', txMessage: `K9AAA ${me} 73` }));
  await r.settle();
  r.hub.queueTick(r.inst());
  await r.settle();
  assert.equal(r.replies(), 1, 'not while they are busy');
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:31:28.500Z';
  await r.decode('K2XYZ K1ABC RR73', '12:31:15');
  r.hub.queueTick(r.inst());
  await r.settle(30);
  assert.equal(r.replies(), 2, 'free: called');
});

// 2026-12-15: our tries to a caller ran out, the operator called CQ, and in the next slot both that caller's late
// R-report and a fresh answer to the CQ came in. The server switched to the late one (Enable Tx on, DX Call box set,
// WSJT-X's Tx message still the CQ), the page saw no contact and sent his click on the CQ caller 0.1 s into our RR73,
// and WSJT-X restarted that transmission as a report to the CQ caller. Invented calls; the order is the real one.
test('queue next: an answer never replaces the rest of a contact under way (2026-12-15)', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:28.500Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, txMessage: `CQ ${me} DM79` }));
  await r.settle();
  const late = await r.decode(`${me} K9AAA R-09`, '12:30:15');
  const cqCaller = await r.decode(`${me} K1ABC FN42`, '12:30:15');
  // the server's switch to the late one: Enable Tx on for it, WSJT-X's last message still the CQ
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, dxCall: 'K9AAA', txMessage: `CQ ${me} DM79` }));
  await r.settle();
  const now = Date.parse(process.env.W1GIV_FAKE_NOW!);
  assert.equal(exchangeWith(r.inst(), now), 'K9AAA', 'their R-report is in: our RR73 goes out next');
  assert.equal(sendingTo(r.inst()), null, 'nothing is going out yet');
  const before = r.replies();
  const res = await r.hub.answerClick(r.inst(), cqCaller);
  assert.deepEqual(res, { next: false, queued: { with: null } }, 'queued, though the page did not ask for it');
  assert.equal(r.inst().queued?.call, 'K1ABC');
  await r.settle();
  assert.equal(r.replies(), before, 'no Reply: it would have replaced our RR73');

  // our RR73 is going out, and a click comes 0.1 s into it
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:30.100Z';
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, transmitting: true, dxCall: 'K9AAA', txMessage: `K9AAA ${me} RR73` }));
  await r.settle();
  assert.equal(sendingTo(r.inst()), 'K9AAA');
  await r.hub.answerClick(r.inst(), cqCaller);
  await r.settle();
  assert.equal(r.replies(), before, 'still no Reply during our RR73');
  await r.hub.answer(r.inst(), cqCaller);
  await r.settle();
  assert.equal(r.replies(), before, 'nor from the server itself');
  assert.match(r.inst().notice!.text, /Not sent to K1ABC: it would have cut off your contact with K9AAA/);
  await r.hub.answer(r.inst(), late);
  await r.settle();
  assert.ok(r.replies() > before, 'the station of the contact itself can still be answered');

  // Call CQ (free text sent) would replace it too
  const route = wsjtx.routes!.find((x) => x.path === '/api/wsjtx/freetext')!;
  const log2 = (r.hub as unknown as { log: Log }).log;
  const shared = hubFor(log2, cfg); shared.sock = r.hub.sock; shared.instances = r.hub.instances;
  const bad = await route.handle({ log: log2, cfg, body: async () => ({ text: `CQ ${me} DM79`, send: true }) } as never) as { status: number; error?: string };
  assert.equal(bad.status, 422);

  // a restart WSJT-X does anyway (a click in WSJT-X itself): the record follows what went out
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, transmitting: true, dxCall: 'K1ABC', txMessage: `K1ABC ${me} -01` }));
  await r.settle();
  assert.equal(r.inst().sent?.at(-1)?.message, `K1ABC ${me} -01`);
  assert.equal(r.inst().txAcc?.msg, `K1ABC ${me} -01`);
  assert.match(r.inst().notices.map((n) => n.text).join('|'), /WSJT-X changed the message going out from "K9AAA .* RR73" to "K1ABC .* -01"/);
});

test('queue next: a click while the server waits for a late answer mid-contact is queued, and the contact finishes first (2026-12-16)', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:31:07.000Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  const now = Date.parse(process.env.W1GIV_FAKE_NOW!);
  const other = await r.decode(`${me} K1ABC -07`, '12:30:45');
  // our R-report went out three times: Enable Tx is off and the server waits two slots for their answer
  await r.send(encode.status('WSJT-X', { ...status, dxCall: 'K9AAA' }));
  await r.settle();
  r.inst().wait = { dx: 'K9AAA', since: now - 8000, until: now + 25_000, last: `K9AAA ${me} R-14`, replied: false };
  assert.equal(exchangeWith(r.inst(), now), 'K9AAA');
  const before = r.replies();
  const res = await r.hub.answerClick(r.inst(), other);
  assert.deepEqual(res, { next: false, queued: { with: null } }, 'queued: the contact with K9AAA is not over');
  await r.settle();
  assert.equal(r.replies(), before, 'nothing sent to K1ABC');
  assert.equal(queueNext(r.inst(), r.inst().queued!, me, now).do, 'wait');
  // their RR73 comes in: it is answered (our 73, which WSJT-X logs), and K1ABC still waits
  await r.decode(`${me} K9AAA RR73`, '12:31:00');
  assert.ok(r.replies() > before, 'the RR73 is answered');
  assert.equal(r.inst().queued?.call, 'K1ABC');
  // a first call nobody answered is no contact: a click then goes at once, as before
  r.inst().wait = { dx: 'K9AAB', since: now, until: now + 25_000, last: `K9AAB ${me} DM79`, replied: false };
  assert.equal(exchangeWith(r.inst(), now), null);
  r.inst().wait = { dx: 'K9AAB', since: now, until: now + 25_000, last: `K9AAB ${me} -14`, replied: false };
  assert.equal(exchangeWith(r.inst(), now), null, 'nor a plain report they never answered');
  r.inst().wait = { dx: 'K9AAA', since: now, until: now - 1, last: `K9AAA ${me} R-14`, replied: false };
  assert.equal(exchangeWith(r.inst(), now), null, 'the wait is over');
});

test('queue next: a click on the station our transmission is already going to restarts nothing (2026-12-16)', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:31:19.000Z';
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const r = await rig(t);
  const theirs = await r.decode(`${me} K1ABC -07`, '12:30:45');
  await r.send(encode.status('WSJT-X', { ...status, txEnabled: true, transmitting: true, dxCall: 'K1ABC', txMessage: `K1ABC ${me} R-13` }));
  await r.settle();
  const before = r.replies();
  await r.hub.answerClick(r.inst(), theirs);
  await r.settle(30);
  assert.equal(r.replies(), before, 'no Reply: it would restart our R-13, shorter');
  assert.match(r.inst().notice!.text, /Already sending to K1ABC/);
});
