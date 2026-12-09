// WSJT-X UDP link: the QDataStream codec, message parsing, the hub's state, logging, and a real UDP round trip
// (a fake WSJT-X on a random port sends a heartbeat and a decode, the server answers it with a Reply).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createSocket } from 'node:dgram';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { bandOf, encode, guardTiming, Hub, parse, parseMessage, Reader, T, wsjtx, type WDecode, type WStatus } from '../src/features/wsjtx.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const live = stations.find((s) => !s.archive)!;
const cfg = { stations } as Config;
const status: WStatus = {
  dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: true,
  rxDf: 1500, txDf: 1200, deCall: live.callsign, deGrid: live.grid.slice(0, 4), dxGrid: '', txWatchdog: false, subMode: '', fastMode: false,
  trPeriod: 15, config: 'Default', txMessage: '',
};
const dec = (message: string, df = 1000, snr = -10): WDecode => ({ isNew: true, timeMs: (12 * 3600 + 30 * 60 + 15) * 1000, snr, dt: 0.2, df, mode: '~', message, lowConfidence: false, offAir: false });

test('wsjtx: codec round trip and message parsing', () => {
  const s = parse(encode.status('WSJT-X', status));
  assert.equal(s?.type, 'status');
  assert.deepEqual(s?.type === 'status' && s.status, { ...status, specialOp: 0, freqTolerance: null });
  const d = parse(encode.decode('WSJT-X', dec('CQ DX K1ABC FN42')));
  assert.deepEqual(d?.type === 'decode' && d.decode, dec('CQ DX K1ABC FN42'));
  const h = parse(encode.heartbeat('JTDX', '2.2.159'));
  assert.deepEqual(h, { type: 'heartbeat', id: 'JTDX', maxSchema: 3, version: '2.2.159', revision: '' });
  assert.equal(parse(Buffer.from('not wsjtx at all, just some bytes')), null);
  assert.equal(parse(encode.decode('X', dec('CQ K1ABC')).subarray(0, 30)), null, 'truncated');

  assert.deepEqual(parseMessage('CQ DX K1ABC FN42', 'W9XX'), { cq: true, call: 'K1ABC', grid: 'FN42', toMe: false });
  assert.deepEqual(parseMessage('CQ POTA KI5ZZQ EM10', 'W9XX'), { cq: true, call: 'KI5ZZQ', grid: 'EM10', toMe: false });
  assert.deepEqual(parseMessage('W9XX K1ABC -12', 'W9XX'), { cq: false, call: 'K1ABC', grid: null, toMe: true });
  assert.deepEqual(parseMessage('K1ABC W9XX RR73', 'N0NE'), { cq: false, call: 'W9XX', grid: null, toMe: false });
  assert.deepEqual(parseMessage('K1ABC <PJ4/W9XX> R-07', ''), { cq: false, call: 'PJ4/W9XX', grid: null, toMe: false });
  assert.equal(parseMessage('TNX 73 GL', '').call, null);
  assert.equal(bandOf(14_074_000), '20M');
  assert.equal(bandOf(50_313_000), '6M');
});

test('wsjtx: the hub keeps status and decodes, clears, and logs WSJT-X QSOs', () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const hub = new Hub(log, cfg);
  const from = { address: '127.0.0.1', port: 50000 };
  hub.handle(encode.heartbeat('WSJT-X'), from);
  hub.handle(encode.status('WSJT-X', status), from);
  hub.handle(encode.decode('WSJT-X', dec('CQ K1ABC FN42', 800)), from);
  hub.handle(encode.decode('WSJT-X', dec(`${live.callsign} K1ABC -05`, 1200)), from);
  let j = hub.json();
  assert.equal(j.instances.length, 1);
  const i = j.instances[0]!;
  assert.equal(i.version, '2.7.0');
  assert.equal(i.band, '20M');
  assert.equal(i.online, true);
  assert.deepEqual(i.decodes.map((d) => [d.utc, d.call, d.cq, d.toMe, d.needed]), [['123015', 'K1ABC', true, false, 'entity'], ['123015', 'K1ABC', false, true, 'entity']]);
  assert.equal(hub.json(i.lastSeq).instances[0]!.decodes.length, 0, 'since');
  hub.handle(encode.adif('WSJT-X', `<CALL:5>K1ABC <QSO_DATE:8>20261208 <TIME_ON:6>123100 <BAND:3>20m <MODE:3>FT8 <FREQ:9>14.075200 <RST_SENT:3>-05 <RST_RCVD:3>-12 <STATION_CALLSIGN:${live.callsign.length}>${live.callsign} <MY_GRIDSQUARE:${live.grid.length}>${live.grid} <EOR>`), from);
  j = hub.json();
  const lg = j.instances[0]!.logged[0]!;
  assert.equal(lg.call, 'K1ABC');
  assert.equal(lg.error, undefined);
  assert.ok(lg.id);
  assert.equal(log.qso(lg.id!)?.call, 'K1ABC');
  // a QSO from a grid no profile has is refused, with the reason
  hub.handle(encode.adif('WSJT-X', '<CALL:5>K2XYZ <QSO_DATE:8>20261208 <TIME_ON:6>123300 <BAND:3>20m <MODE:3>FT8 <STATION_CALLSIGN:4>N0NE <MY_GRIDSQUARE:6>AA00aa <EOR>'), from);
  assert.match(hub.json().instances[0]!.logged[0]!.error ?? '', /no station profile/);
  // worked now: K1ABC no longer needed on 20m FT8
  hub.handle(encode.decode('WSJT-X', dec('CQ K1ABC FN42', 800)), from);
  assert.equal(hub.json().instances[0]!.decodes.at(-1)!.needed, null);
  hub.handle(Buffer.concat([new Uint8Array([0xad, 0xbc, 0xcb, 0xda]), new Uint8Array([0, 0, 0, 2, 0, 0, 0, T.Clear]), new Uint8Array([0, 0, 0, 6]), Buffer.from('WSJT-X')]), from);
  assert.equal(hub.json().instances[0]!.decodes.length, 0, 'cleared');
});

test('wsjtx: a reply goes back over UDP to the instance, echoing the decode', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const hub = new Hub(log, cfg);
  await hub.listen(0, '127.0.0.1');
  const port = hub.listening.port;
  const fake = createSocket('udp4');
  await new Promise<void>((r) => fake.bind(0, '127.0.0.1', () => r()));
  const got: Buffer[] = [];
  fake.on('message', (b) => got.push(b));
  const sendTo = (b: Buffer) => new Promise<void>((r) => fake.send(b, port, '127.0.0.1', () => r()));
  try {
    await sendTo(encode.heartbeat('WSJT-X'));
    await sendTo(encode.status('WSJT-X', status));
    await sendTo(encode.decode('WSJT-X', dec('CQ K1ABC FN42', 812, -14)));
    for (let n = 0; n < 100 && !hub.json().instances[0]?.decodes.length; n++) await new Promise((r) => setTimeout(r, 10));
    const d = hub.json().instances[0]!.decodes[0]!;
    // through the route, as the page calls it (hubFor needs the same log, so register this hub)
    const route = (p: string) => wsjtx.routes!.find((x) => x.path === p)!;
    const { hubFor } = await import('../src/features/wsjtx.ts');
    const h2 = hubFor(log, cfg);
    h2.sock = hub.sock; h2.instances = hub.instances;
    const res = await route('/api/wsjtx/reply').handle({ log, cfg, body: async () => ({ seq: d.seq }) } as never);
    assert.deepEqual(res, { ok: true });
    await route('/api/wsjtx/halt').handle({ log, cfg, body: async () => ({}) } as never);
    for (let n = 0; n < 100 && got.length < 2; n++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(got.length, 2);
    const r = new Reader(got[0]!);
    assert.equal(r.u32(), 0xadbccbda); r.u32();
    assert.equal(r.u32(), T.Reply);
    assert.equal(r.str(), 'WSJT-X');
    assert.deepEqual([r.time(), r.i32(), r.f64(), r.u32(), r.str(), r.str(), r.bool(), r.u8()], [d.timeMs, -14, 0.2, 812, '~', 'CQ K1ABC FN42', false, 0]);
    const h = new Reader(got[1]!); h.u32(); h.u32();
    assert.equal(h.u32(), T.HaltTx);
    const bad = await route('/api/wsjtx/reply').handle({ log, cfg, body: async () => ({ seq: 99999 }) } as never) as { status: number };
    assert.equal(bad.status, 422);
  } finally {
    fake.close();
    hub.close();
  }
});

test('wsjtx: a QSO no profile takes is held, not lost, and logs on retry once a profile fits', async () => {
  const { retryPending, pendingList } = await import('../src/features/wsjtx.ts');
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const c = { stations: [...stations] } as Config;
  const hub = new Hub(log, c);
  const from = { address: '127.0.0.1', port: 50000 };
  hub.handle(encode.heartbeat('WSJT-X'), from);
  hub.handle(encode.adif('WSJT-X', '<CALL:5>K2XYZ <QSO_DATE:8>20261208 <TIME_ON:6>123300 <BAND:3>20m <MODE:3>FT8 <STATION_CALLSIGN:6>N0CALL <MY_GRIDSQUARE:6>DM79lr <EOR>'), from);
  const held = pendingList(log);
  assert.equal(held.length, 1);
  assert.equal(held[0]!.call, 'K2XYZ');
  assert.equal(retryPending(c, log).logged, 0, 'still no profile');
  // a profile for that square appears (as Station Profiles would add it)
  c.stations.push({ ...live, id: 'trip', grid: 'DM79lr', archive: false, from: undefined, to: undefined } as never);
  assert.deepEqual(retryPending(c, log), { logged: 1, still: 0 });
  assert.equal(pendingList(log).length, 0);
});

test('wsjtx: a mobile station stamps its reported state and county on WSJT-X QSOs from the same square', async () => {
  const { stampMobile } = await import('../src/features/wsjtx.ts');
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const mobile = { ...live, id: 'mobile', kind: 'mobile', archive: false } as never as typeof live;
  const c = { stations: [mobile] } as Config;
  log.setState('station.mobile.position', JSON.stringify({ grid: 'EN52xb', state: 'IL', county: 'Lake' }));
  const a: Record<string, string> = { CALL: 'K1ABC', MY_GRIDSQUARE: 'EN52' };
  stampMobile(c, log, a);
  assert.deepEqual([a.MY_GRIDSQUARE, a.MY_STATE, a.MY_CNTY], ['EN52xb', 'IL', 'IL,Lake']);
  const b: Record<string, string> = { CALL: 'K1ABC', MY_GRIDSQUARE: 'EM48aa' };
  stampMobile(c, log, b);
  assert.equal(b.MY_STATE, undefined, 'WSJT-X says somewhere else: left alone');
});

test('wsjtx: one call, then TX halted as the repeat begins unless they answered', () => {
  const run = (answer: boolean) => {
    const log = new Log(':memory:', stations); applySchemas(log);
    const hub = new Hub(log, cfg);
    const sent: number[] = [];
    (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { sent.push(b.readUInt32BE(8)); };
    const from = { address: '127.0.0.1', port: 50000 };
    const me = live.callsign;
    const st = (o: Partial<WStatus>) => hub.handle(encode.status('WSJT-X', { ...status, dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58`, ...o }), from);
    st({ transmitting: true }); st({ transmitting: false });
    if (answer) st({ transmitting: false, txMessage: `K1ABC ${me} R-05` }); // their reply, even decoded at the last moment
    st({ transmitting: true }); // the next slot begins
    return { sent: sent.filter((x) => x !== T.Replay), j: hub.json() };
  };
  const a = run(false);
  assert.deepEqual(a.sent, [T.HaltTx], 'the repeat is halted');
  assert.match(a.j.instances[0]!.notice!.text, /No answer from K1ABC after 1 call/);
  assert.equal(a.j.triesLimit, 1, 'one call by default');
  assert.deepEqual(run(true).sent, [], 'an answer keeps the exchange going');
});

test('wsjtx: one call, then auto TX off when their period is fully decoded, before our slot keys', (t) => {
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  guardTiming.answerWaitMs = 0; t.after(() => { guardTiming.answerWaitMs = 150; });
  const at = (s: string) => { process.env.W1GIV_FAKE_NOW = `2026-12-08T12:00:${s}Z`; };
  const run = (answer: boolean) => {
    const log = new Log(':memory:', stations); applySchemas(log);
    const hub = new Hub(log, cfg);
    const sent: [number, boolean][] = [];
    (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { sent.push([b.readUInt32BE(8), b.at(-1) === 1]); };
    const from = { address: '127.0.0.1', port: 50000 };
    const me = live.callsign;
    let msg = `K1ABC ${me} EM58`;
    const st = (o: Partial<WStatus>) => hub.handle(encode.status('WSJT-X', { ...status, dxCall: 'K1ABC', txEnabled: true, txMessage: msg, mode: 'FT8', trPeriod: 15, ...o }), from);
    at('00.300'); st({ transmitting: true });
    at('13.000'); st({ transmitting: false });
    at('26.900'); st({ decoding: true }); at('27.160'); st({ decoding: false }); // early pass: nothing yet
    const early = sent.filter(([x]) => x !== T.Replay).length;
    at('29.420'); st({ decoding: true });
    if (answer) msg = `K1ABC ${me} R-05`; // their answer turns up in the last pass
    at('29.830'); st({ decoding: false });
    return { early, sent: sent.filter(([x]) => x !== T.Replay), j: hub.json() };
  };
  const a = run(false);
  assert.equal(a.early, 0, 'the early pass does not stop anything');
  assert.deepEqual(a.sent, [[T.HaltTx, true]], 'auto only, before 12:00:30');
  assert.match(a.j.instances[0]!.notice!.text, /after their period was decoded/);
  assert.deepEqual(run(true).sent, [], 'an answer in the last pass keeps the exchange going');
  // KE2UK, 2026-12-09: the answer arrives as a decode, WSJT-X says the pass is done before it moves its message on
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg);
  const sent: number[] = [];
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { sent.push(b.readUInt32BE(8)); };
  const from = { address: '127.0.0.1', port: 50000 };
  const me = live.callsign;
  const st = (o: Partial<WStatus>) => hub.handle(encode.status('WSJT-X', { ...status, dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58`, mode: 'FT8', trPeriod: 15, ...o }), from);
  at('00.300'); st({ transmitting: true });
  at('13.000'); st({ transmitting: false });
  at('29.420'); st({ decoding: true });
  at('29.700'); hub.handle(encode.decode('WSJT-X', dec(`${me} K1ABC -25`, 605, -24)), from);
  at('29.830'); st({ decoding: false }); // message not moved on yet
  assert.deepEqual(sent.filter((x) => x !== T.Replay), [], 'their decode counts: not stopped');
});

test('wsjtx: calling CQ, the first caller in a period is answered', () => {
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg);
  const sent: number[] = [];
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { sent.push(b.readUInt32BE(8)); };
  const from = { address: '127.0.0.1', port: 50000 };
  const me = live.callsign;
  hub.handle(encode.status('WSJT-X', { ...status, deCall: me, dxCall: '', txEnabled: true, txMessage: `CQ ${me} EM58` }), from);
  hub.handle(encode.decode('WSJT-X', dec(`${me} K1ABC FN42`, 900)), from);
  hub.handle(encode.decode('WSJT-X', dec(`${me} W2XYZ FN20`, 1500)), from);
  assert.deepEqual(sent.filter((x) => x !== T.Replay), [T.Reply], 'one reply, to the first caller');
});

test('wsjtx: no decode pass for three periods reads as stalled audio', () => {
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg);
  const from = { address: '127.0.0.1', port: 50000 };
  hub.handle(encode.heartbeat('WSJT-X'), from);
  hub.handle(encode.status('WSJT-X', { ...status, mode: 'FT8', trPeriod: 15, decoding: true }), from);
  assert.equal(hub.json().instances[0]!.stalledS, null, 'decoding now');
  const inst = (hub as unknown as { instances: Map<string, { lastDecodeAt?: number }> }).instances.get('WSJT-X')!;
  inst.lastDecodeAt = Date.now() - 50_000;
  hub.handle(encode.status('WSJT-X', { ...status, mode: 'FT8', trPeriod: 15, decoding: false }), from);
  assert.ok((hub.json().instances[0]!.stalledS ?? 0) >= 50);
});

test('wsjtx: a 73 to a leftover DX call is stopped at once and its auto-log held', (t) => {
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const at = (s: string) => { process.env.W1GIV_FAKE_NOW = `2026-12-09T06:${s}Z`; };
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg);
  const sent: [number, boolean][] = [];
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { sent.push([b.readUInt32BE(8), b.at(-1) === 1]); };
  const from = { address: '127.0.0.1', port: 50000 };
  const me = live.callsign;
  const st = (o: Partial<WStatus>) => hub.handle(encode.status('WSJT-X', { ...status, dialHz: 14_074_000, dxCall: 'KG6PH', txEnabled: true, ...o }), from);
  at('10:00'); hub.handle(encode.decode('WSJT-X', dec('CQ XQ3SK FF46', 1650)), from); // watching 20 m for a while
  at('13:00'); st({ transmitting: true, txMessage: `CQ ${me} EM58` });
  at('13:14'); st({ transmitting: false, txMessage: `CQ ${me} EM58` });
  at('14:30'); st({ transmitting: true, txMessage: `KG6PH ${me} 73` });
  assert.deepEqual(sent.filter(([x]) => x !== T.Replay), [[T.HaltTx, false]], 'halted now');
  assert.match(hub.json().instances[0]!.notice!.text, /KG6PH has not called you on 20m/);
  // and if WSJT-X logs it anyway, it waits for review instead of going into the log and to QRZ
  hub.handle(encode.adif('WSJT-X', `<CALL:5>KG6PH <QSO_DATE:8>20261209 <TIME_ON:6>061330 <BAND:3>20m <MODE:3>FT8 <FREQ:9>14.075310 <RST_SENT:3>-01 <RST_RCVD:3>-16 <STATION_CALLSIGN:${me.length}>${me} <MY_GRIDSQUARE:${live.grid.length}>${live.grid} <EOR>`), from);
  const l = hub.json().instances[0]!.logged[0]!;
  assert.equal(l.id, null);
  assert.match(l.error!, /Never decoded KG6PH calling you on 20m/);
  // a station that did call is answered and logged as usual
  at('16:00'); hub.handle(encode.decode('WSJT-X', dec(`${me} XQ3SK -09`, 1650)), from);
  sent.length = 0;
  at('16:15'); st({ transmitting: true, dxCall: 'XQ3SK', txMessage: `XQ3SK ${me} R-18` });
  assert.deepEqual(sent, []);
});

test('wsjtx 60 m: a Tx offset past the segment edge turns Enable Tx off; a transmission there is halted', () => {
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg);
  const sent: [number, boolean][] = [];
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { sent.push([b.readUInt32BE(8), b.at(-1) === 1]); };
  const from = { address: '127.0.0.1', port: 50000 };
  const st = (o: Partial<WStatus>) => hub.handle(encode.status('WSJT-X', { ...status, mode: 'FT8', dialHz: 5_357_000, txEnabled: true, ...o }), from);
  st({ txDf: 1500 });
  assert.deepEqual(sent.filter(([x]) => x !== T.Replay), [], 'FT8 at 5358.5 kHz: fine');
  st({ txDf: 9_480 });
  assert.deepEqual(sent.filter(([x]) => x !== T.Replay), [[T.HaltTx, true]], 'top edge at 5366.5 kHz: Enable Tx off');
  assert.match(hub.json().instances[0]!.notice!.text, /outside the 60 m allocation/);
  sent.length = 0;
  st({ txDf: 9_480, transmitting: true });
  assert.deepEqual(sent, [[T.HaltTx, false]], 'and halted at once if it keys anyway');
});
