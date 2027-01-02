// WSJT-X UDP link: the QDataStream codec, message parsing, the hub's state, logging, and a real UDP round trip
// (a fake WSJT-X on a random port sends a heartbeat and a decode, the server answers it with a Reply).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createSocket } from 'node:dgram';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { rigHooks } from '../src/features/rigs/index.ts';
import { bandOf, canSendGrid, cqTiming, encode, Hub, hubFor, intoSlot, logOrHold, opensQso, parse, parseMessage, pendingList, periodS, Reader, retryPending, signalHz, T, txSpan, unheard, wsjtx, type WDecode, type WStatus } from '../src/features/wsjtx.ts';
import { flush } from '../src/features/digital/messages.ts';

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

test('wsjtx: the hub keeps status and decodes, clears, and logs WSJT-X QSOs', (t) => {
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  process.env.W1GIV_FAKE_NOW = '2026-12-08T12:28:00Z'; // watching from before the QSO, so its autolog can be checked
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const hub = new Hub(log, cfg);
  const from = { address: '127.0.0.1', port: 50000 };
  hub.handle(encode.heartbeat('WSJT-X'), from);
  assert.equal(hub.instances.size, 0, 'nothing but a Status starts an instance');
  hub.handle(encode.status('WSJT-X', status), from);
  hub.handle(encode.heartbeat('WSJT-X'), from);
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
  hub.handle(encode.decode('WSJT-X', dec(`${live.callsign} K2XYZ FN20`, 1300)), from);
  hub.handle(encode.adif('WSJT-X', '<CALL:5>K2XYZ <QSO_DATE:8>20261208 <TIME_ON:6>123300 <BAND:3>20m <MODE:3>FT8 <STATION_CALLSIGN:4>N0NE <MY_GRIDSQUARE:6>AA00aa <EOR>'), from);
  assert.match(hub.json().instances[0]!.logged[0]!.error ?? '', /no station profile/);
  // worked now: K1ABC no longer needed on 20m FT8
  hub.handle(encode.decode('WSJT-X', dec('CQ K1ABC FN42', 800)), from);
  assert.equal(hub.json().instances[0]!.decodes.at(-1)!.needed, null);
  hub.handle(Buffer.concat([new Uint8Array([0xad, 0xbc, 0xcb, 0xda]), new Uint8Array([0, 0, 0, 2, 0, 0, 0, T.Clear]), new Uint8Array([0, 0, 0, 6]), Buffer.from('WSJT-X')]), from);
  assert.equal(hub.json().instances[0]!.decodes.length, 0, 'cleared');
});

test('wsjtx: a reply goes back over UDP to the instance, echoing the decode', async (t) => {
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:30:31.000Z'; // just after their 12:30:15 period, in time to answer
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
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
    const h2 = hubFor(log, cfg);
    h2.sock = hub.sock; h2.instances = hub.instances;
    const res = await route('/api/wsjtx/reply').handle({ log, cfg, body: async () => ({ seq: d.seq }) } as never);
    assert.deepEqual(res, { ok: true, next: false }, "1 s into our slot: still goes out now");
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
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const c = { stations: [...stations] } as Config;
  logOrHold(c, log, { CALL: 'K2XYZ', QSO_DATE: '20261208', TIME_ON: '123300', BAND: '20m', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DN70lr' }, 'WSJT-X');
  const held = pendingList(log);
  assert.equal(held.length, 1);
  assert.equal(held[0]!.call, 'K2XYZ');
  assert.equal(held[0]!.kind, 'profile');
  assert.equal(retryPending(c, log).logged, 0, 'still no profile');
  // a profile for that square appears (as Station Profiles would add it)
  c.stations.push({ ...live, id: 'trip', grid: 'DN70lr', archive: false, from: undefined, to: undefined } as never);
  assert.deepEqual(retryPending(c, log), { logged: 1, still: 0 });
  assert.equal(pendingList(log).length, 0);
});

test('wsjtx: a mobile station stamps its reported state and county on WSJT-X QSOs from the same square', async () => {
  const { stampMobile } = await import('../src/features/wsjtx.ts');
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const mobile = { ...live, id: 'mobile', kind: 'mobile', archive: false } as never as typeof live;
  const c = { stations: [mobile] } as Config;
  log.setState('station.mobile.position', JSON.stringify({ grid: 'DM79xb', state: 'IL', county: 'Lake' }));
  const a: Record<string, string> = { CALL: 'K1ABC', MY_GRIDSQUARE: 'DM79' };
  stampMobile(c, log, a);
  assert.deepEqual([a.MY_GRIDSQUARE, a.MY_STATE, a.MY_CNTY], ['DM79xb', 'IL', 'IL,Lake']);
  const b: Record<string, string> = { CALL: 'K1ABC', MY_GRIDSQUARE: 'EM48aa' };
  stampMobile(c, log, b);
  assert.equal(b.MY_STATE, undefined, 'WSJT-X says somewhere else: left alone');
});

// ── Timeline tests: a fake clock, WSJT-X's status and decodes in the order they arrive, and what the server sends ──
// All calls and grids below are invented.
const at = (s: string) => { process.env.W1GIV_FAKE_NOW = `2026-12-08T12:${s}Z`; };
const tick = () => new Promise((r) => setImmediate(r));
type Sent = 'halt(auto-only)' | 'HALT(now)' | 'REPLY' | string;
function rig(extra: Partial<WStatus> = {}, c: Config = cfg) {
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, c);
  const sent: Sent[] = [];
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => {
    const t = b.readUInt32BE(8);
    if (t !== T.Replay) sent.push(t === T.HaltTx ? (b.at(-1) === 1 ? 'halt(auto-only)' : 'HALT(now)') : t === T.Reply ? 'REPLY' : String(t));
  };
  const from = { address: '127.0.0.1', port: 50000 };
  const st = (o: Partial<WStatus> = {}) => hub.handle(encode.status('WSJT-X', { ...status, decoding: false, ...extra, ...o }), from);
  /** A decode from the period before the fake clock's current one. */
  const dec = (message: string, o: Partial<WDecode> = {}) => {
    if (!hub.json().instances.length) st(); // an instance begins with a Status
    const ms = Date.parse(process.env.W1GIV_FAKE_NOW!) % 86400_000;
    hub.handle(encode.decode('WSJT-X', { isNew: true, timeMs: Math.floor(ms / 15000) * 15000 - 15000, snr: -12, dt: 0.1, df: 900, mode: '~', message, lowConfidence: false, offAir: false, ...o }), from);
  };
  const inst = () => (hub as unknown as { instances: Map<string, Parameters<Hub['markSiteCq']>[0]> }).instances.get('WSJT-X')!;
  return { log, hub, sent, st, dec, inst, from };
}
const me = live.callsign;
const clean = (t: { after: (f: () => void) => void }) => t.after(() => { delete process.env.W1GIV_FAKE_NOW; });

test('wsjtx one call: Enable Tx goes off the moment our call ends; no answer, nothing keys', (t) => {
  clean(t);
  const { sent, st, hub } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58` });
  at('00:00.100'); st({ transmitting: true });
  assert.deepEqual(sent, [], 'the one call goes out');
  at('00:12.740'); st({ transmitting: false });
  assert.deepEqual(sent, ['halt(auto-only)'], 'off at once, long before the next slot');
  assert.match(hub.json().instances[0]!.notice!.text, /Called K1ABC once: Enable Tx is off until K1ABC answers/);
  at('00:29.880'); st({ decoding: true }); st({ decoding: false }); // their period decoded, nothing for us
  assert.deepEqual(sent, ['halt(auto-only)'], 'no race with the boundary: nothing more to send');
  // backstop: WSJT-X keys the repeat anyway (it never showed Enable Tx off)
  at('00:30.085'); st({ transmitting: true });
  assert.deepEqual(sent, ['halt(auto-only)', 'HALT(now)']);
  assert.equal(hub.json().triesLimit, 1, 'one call by default');
});

test('wsjtx tries: the opening call has its own number, the rest of the contact keeps its own', (t) => {
  clean(t);
  const run = (msg: string) => {
    const { sent, st, log } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: msg });
    log.setState('wsjtx.tries.first', '3');
    let n = 0;
    for (const s of ['00:00', '00:30', '01:00', '01:30']) {
      at(`${s}.100`); st({ transmitting: true }); n++;
      at(`${s.slice(0, 3)}${s.endsWith('00') ? '12' : '42'}.740`); st({ transmitting: false });
      if (sent.length) break;
    }
    return [n, sent.join()];
  };
  assert.deepEqual(run(`K1ABC ${me} EM58`), [3, 'halt(auto-only)']);
  assert.deepEqual(run(`<K1ABC> ${me}`), [3, 'halt(auto-only)']);
  assert.deepEqual(run(`K1ABC ${me} -12`), [1, 'halt(auto-only)'], 'a report');
  assert.deepEqual(run(`K1ABC ${me} RR73`), [1, 'halt(auto-only)'], 'RR73 looks like a grid and is not one');
});

test('wsjtx one call: their answer, even from a pass that ends after the boundary, is answered with a Reply', (t) => {
  clean(t);
  const { sent, st, dec, hub } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58` });
  at('00:00.100'); st({ transmitting: true });
  at('00:12.740'); st({ transmitting: false });
  st({ txEnabled: false }); // WSJT-X shows Enable Tx off
  at('00:29.400'); st({ txEnabled: false, decoding: true });
  hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!);
  at('00:30.250'); dec(`${me} K1ABC -24`, { snr: -24 }); // the last pass runs past 15 s
  assert.deepEqual(sent, ['halt(auto-only)', 'REPLY'], 'the Reply turns Enable Tx back on with the next message');
  assert.match(hub.json().instances[0]!.notice!.text, /K1ABC answered/);
  at('00:30.300'); st({ txEnabled: true, txMessage: `K1ABC ${me} R-24` });
  at('00:31.000'); st({ txEnabled: true, transmitting: true, txMessage: `K1ABC ${me} R-24` }); // a late start
  assert.deepEqual(sent, ['halt(auto-only)', 'REPLY'], 'the exchange goes on');
});

test('wsjtx one call: Enable Tx on again by hand is one more try, stopped the same way', (t) => {
  clean(t);
  const { sent, st } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58` });
  at('00:00.100'); st({ transmitting: true }); at('00:12.740'); st({ transmitting: false });
  st({ txEnabled: false });
  at('00:40.000'); st({ txEnabled: true }); // the operator's own retry
  at('01:00.090'); st({ transmitting: true });
  assert.deepEqual(sent, ['halt(auto-only)'], 'his try goes out');
  at('01:12.730'); st({ transmitting: false });
  assert.deepEqual(sent, ['halt(auto-only)', 'halt(auto-only)'], 'and is the only one');
  at('01:30.090'); st({ transmitting: true });
  assert.deepEqual(sent, ['halt(auto-only)', 'halt(auto-only)', 'HALT(now)'], 'never a third');
});

test('wsjtx one call: after our RR73 their 73 needs nothing; their R-report again gets our RR73 once more, and only once (2027-01-01)', (t) => {
  clean(t);
  const a = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} RR73` });
  at('00:00.100'); a.st({ transmitting: true }); at('00:12.740'); a.st({ transmitting: false });
  at('00:29.800'); a.dec(`${me} K1ABC 73`);
  assert.deepEqual(a.sent, ['halt(auto-only)']);
  assert.match(a.hub.json().instances[0]!.notice!.text, /QSO is complete/);
  const b = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} RR73` });
  at('00:00.100'); b.st({ transmitting: true }); at('00:12.740'); b.st({ transmitting: false });
  at('00:29.800'); b.hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); b.dec(`${me} K1ABC R-09`);
  assert.deepEqual(b.sent, ['halt(auto-only)'], 'not while Enable Tx is still on');
  const again = (edit?: (r: ReturnType<typeof rig>) => unknown) => {
    const r = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} RR73` });
    at('00:00.100'); r.st({ transmitting: true }); at('00:12.740'); r.st({ transmitting: false }); r.st({ txEnabled: false });
    at('00:29.800'); r.hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); edit?.(r); r.sent.length = 0;
    r.dec(`${me} K1ABC R-09`);
    return r;
  };
  const c = again();
  assert.deepEqual(c.sent, ['REPLY']);
  assert.match(c.hub.json().instances[0]!.notice!.text, /K1ABC sent R-09 again: sending RR73 once more/);
  c.dec(`${me} K1ABC R-09`);
  assert.deepEqual(c.sent, ['REPLY'], 'the same period decoded twice');
  at('00:30.100'); c.st({ txEnabled: true, transmitting: true }); at('00:42.740'); c.st({ txEnabled: true, transmitting: false }); c.st({ txEnabled: false });
  at('00:59.800'); c.sent.length = 0; c.dec(`${me} K1ABC R-09`, { timeMs: (12 * 3600 + 45) * 1000 });
  assert.deepEqual(c.sent, [], 'never a third');
  assert.match(c.hub.json().instances[0]!.notice!.text, /still need your RR73.*pick them up/);
  assert.deepEqual(again((r) => r.hub.haltAll(false)).sent, [], 'a Halt since');
  assert.deepEqual(again((r) => { r.hub.pageAt = -Infinity; }).sent, [], 'nobody at a page');
  assert.deepEqual(again((r) => r.hub.clicked(r.inst())).sent, [], 'a click since, still on its way');
  assert.deepEqual(again((r) => { r.inst().releasedAt = Date.parse(process.env.W1GIV_FAKE_NOW!); }).sent, [], 'the queued station was just let go');
  assert.deepEqual(again((r) => r.st({ dialHz: 14_090_000, txEnabled: false })).sent, [], 'the dial moved since');
});

test('wsjtx one call: after our R-report Enable Tx stays on, so WSJT-X sends 73 to their RR73; a second unanswered R-report stops', (t) => {
  clean(t);
  const { sent, st } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} R-06` });
  at('00:00.100'); st({ transmitting: true }); at('00:12.740'); st({ transmitting: false });
  assert.deepEqual(sent, [], 'nothing turned off: a Reply to RR73 would not turn Enable Tx back on');
  at('00:30.100'); st({ transmitting: true }); at('00:42.740'); st({ transmitting: false });
  assert.deepEqual(sent, ['halt(auto-only)'], 'the repeat with no answer is the last');
});

test('wsjtx one call: a non-standard call in brackets is guarded too', (t) => {
  clean(t);
  const { sent, st } = rig({ dxCall: 'PJ4/K1ABC', txEnabled: true, txMessage: `<PJ4/K1ABC> ${me} -12` });
  at('00:00.100'); st({ transmitting: true }); at('00:12.740'); st({ transmitting: false });
  assert.deepEqual(sent, ['halt(auto-only)']);
  assert.equal(parseMessage(`${me} <PJ4/K1ABC> R-05`, me).call, 'PJ4/K1ABC');
});

test('wsjtx: a replayed decode (isNew false) answers nothing and is no evidence of a call', (t) => {
  clean(t);
  const { sent, st, dec, hub, inst } = rig();
  at('10:00.000'); dec('CQ N0AAA EN10');
  st({ txEnabled: true, txMessage: `CQ ${me} EM58` });
  hub.markSiteCq(inst(), `CQ ${me} EM58`);
  at('13:00.000'); dec(`${me} K1ABC FN42`, { isNew: false, timeMs: 9 * 3600_000 }); // from hours ago, maybe 40 m
  assert.deepEqual(sent, [], 'no reply to an old caller');
  assert.equal(hub.json().instances[0]!.callers.length, 0);
  at('14:30.000'); st({ txEnabled: true, transmitting: true, dxCall: 'K1ABC', txMessage: `K1ABC ${me} 73` });
  assert.deepEqual(sent, ['HALT(now)'], 'a 73 to them is still a leftover');
  assert.match(unheard(inst(), { CALL: 'K1ABC', QSO_DATE: '20261208', TIME_ON: '121430', BAND: '20m' }) ?? '', /Never decoded K1ABC/);
});

test('wsjtx: calling CQ (WSJT-X\'s own or the site\'s), the first station that opens a QSO is answered; never a 73 or a station just logged', (t) => {
  clean(t);
  cqTiming.waitMs = 0; t.after(() => { cqTiming.waitMs = 400; });
  const { sent, st, dec, inst } = rig();
  at('00:00.000'); st({ txEnabled: true, txMessage: `CQ ${me} EM58` });
  at('00:15.000'); dec(`${me} K1ABC 73`); dec(`${me} K2XYZ RR73`); dec(`${me} N0AAA R-05`); dec(`${me} K7ABC RRR`);
  assert.deepEqual(sent, [], 'not a late 73, RR73, RRR or R-report');
  dec(`${me} W9XYZ FN20`, { df: 1500 }); dec(`${me} K3ABC FM18`, { df: 1700 });
  assert.deepEqual(sent, ['REPLY'], 'one reply, to the first caller');
  inst().logged.unshift({ at: '2026-12-08T12:00:40.000Z', call: 'K4ABC', band: '20m', mode: 'FT8', id: 1 });
  at('00:45.000'); dec(`${me} K4ABC -10`);
  assert.deepEqual(sent, ['REPLY'], 'not a station logged on this band in the last 10 minutes');
  at('01:15.000'); dec('K9ZZT K5ABC EM12'); dec(`${me} K5ABC -08`);
  assert.deepEqual(sent, ['REPLY', 'REPLY'], 'a plain report opens a QSO too (from a station whose grid was heard)');
  at('01:45.000'); dec(`${me} K6ABC FN42`, { isNew: false });
  assert.deepEqual(sent, ['REPLY', 'REPLY'], 'a replayed caller is not answered');
  st({ txEnabled: false, txMessage: `CQ ${me} EM58` }); at('02:15.000'); dec(`${me} K8ABC FN42`);
  assert.deepEqual(sent, ['REPLY', 'REPLY'], 'Enable Tx off: nothing');
  assert.ok(opensQso(`${me} K1ABC`) && opensQso(`${me} K1ABC FN42`) && opensQso(`${me} K1ABC +03`));
  assert.ok(!opensQso(`${me} K1ABC R+03`) && !opensQso(`${me} K1ABC RR73`) && !opensQso(`${me} K1ABC 73`) && !opensQso('CQ K1ABC FN42'));
});

const worked = (log: Log, call: string, grid?: string, mode = 'FT8') => log.addQso({ CALL: call, QSO_DATE: '20260601', TIME_ON: '120000', BAND: '20M', MODE: mode, FREQ: '14.075',
  MY_GRIDSQUARE: live.grid, STATION_CALLSIGN: live.callsign, ...(grid ? { GRIDSQUARE: grid } : {}) }, 'test');

test('wsjtx: a station worked from where it is now on this band is a dupe; a new grid, POTA or a mobile elsewhere is not', (t) => {
  clean(t);
  const { log, st, dec, inst, hub } = rig();
  worked(log, 'K1ABC', 'FN42'); worked(log, 'K2ZZB'); worked(log, 'K3ZZC', 'EM12', 'CW'); worked(log, 'K4ZZD/M', 'EM12'); worked(log, 'K5ZZE', 'EM12', 'FT4');
  at('00:00.100'); st();
  const last = () => { const d = inst().decodes.at(-1)!; return d.dupe ? 'dupe' : d.moved ? 'moved' : 'plain'; };
  const of = (m: string) => { dec(m); return last(); };
  assert.equal(of('CQ K1ABC FN42'), 'dupe', 'the grid it was logged from');
  assert.equal(of(`${me} K1ABC -05`), 'dupe', 'no grid in the message: the one it sent last');
  assert.equal(of('CQ K2ZZB DM79'), 'dupe', 'logged without a grid: the same QTH');
  assert.equal(of('CQ K5ZZE EM12'), 'dupe', 'FT4 and FT8 count together');
  assert.equal(of('CQ K3ZZC EM12'), 'plain', 'worked in CW only: not a dupe, still worked on the band');
  assert.equal(of('CQ K4ZZD/M EM12'), 'dupe', 'a mobile from the grid it was worked in');
  assert.equal(of('CQ K4ZZD/M EM13'), 'moved', 'the mobile somewhere else');
  assert.equal(of('CQ K4ZZD EM12'), 'moved', 'the home call was never worked: only the mobile was');
  assert.equal(of('CQ K6ZZF EM12'), 'plain', 'never worked');
  assert.equal(of('CQ K1ABC EM12'), 'moved', 'another grid');
  assert.equal(of('CQ POTA K1ABC FN42'), 'moved', 'activating POTA');
  dec(`${me} K2ZZB DM79`); dec(`${me} K6ZZF EM12`);
  const callers = hub.json().instances[0]!.callers.map((c) => c.call).sort();
  assert.deepEqual(callers, ['K1ABC', 'K6ZZF'], 'a dupe calling is no caller (no sound, no title); K1ABC counts again now it activates POTA');
});

test('wsjtx: a random (a call that could send a grid, with none known for 3 hours) is marked; special calls and known grids are not', (t) => {
  clean(t);
  for (const c of ['K1ABC', '5P6MJ', 'JA1ZZC', 'W1AW', 'K1ABC/P', '3DA0XX']) assert.ok(canSendGrid(c), c);
  for (const c of ['W1AW/3', 'K4ZZD/M', 'EN35UARL', '<K1ABC>', 'VE3/K1ABC']) assert.ok(!canSendGrid(c), c);
  const { log, st, dec, inst, hub } = rig();
  at('00:00.100'); st();
  const now = Date.parse(process.env.W1GIV_FAKE_NOW!);
  const heard = (call: string, msAgo: number) => log.db.prepare('INSERT INTO digital_messages (at, band, dial, df, mode, snr, message, call) VALUES (?, ?, ?, ?, ?, ?, ?, ?)')
    .run(now - msAgo, '40M', 7074000, 1000, 'FT8', -10, `CQ ${call} EM12`, call);
  heard('K2ZZB', 2 * 3600_000); heard('K3ZZC', 4 * 3600_000);
  const marked = (m: string) => { dec(m); return !!inst().decodes.at(-1)!.noGrid; };
  assert.equal(marked(`${me} K7ZZQ -07`), true, 'a tailer with no grid anywhere');
  assert.equal(marked(`${me} K2ZZB -07`), false, 'its grid was heard 2 hours ago, on another band');
  assert.equal(marked(`${me} K3ZZC -07`), true, 'its grid is 4 hours old');
  assert.equal(marked(`${me} W1AW/3 -07`), false, 'a special call cannot send a grid');
  assert.equal(marked('CQ K8ZZH EM14'), false, 'a CQ with its grid');
  assert.equal(marked(`${me} K8ZZH -07`), false, 'and from then on');
  assert.deepEqual(hub.json().instances[0]!.callers.map((c) => c.call).sort(), ['K2ZZB', 'K8ZZH', 'W1AW/3'], 'randoms are no callers');
  st({ dxCall: 'K7ZZQ' });
  assert.equal(marked(`${me} K7ZZQ -07`), false, 'the station being worked');
});

test('wsjtx: a random calling us cold, or answering our CQ, is not answered by itself', async (t) => {
  clean(t);
  cqTiming.waitMs = 0; t.after(() => { cqTiming.waitMs = 400; });
  const cq = rig();
  at('00:00.000'); cq.st({ txEnabled: true, txMessage: `CQ ${me} EM58` });
  at('00:15.000'); cq.dec(`${me} K1ABC -07`);
  assert.deepEqual(cq.sent, [], 'a report from a station whose grid nobody heard');
  cq.dec(`${me} K3ABC FM18`, { df: 1700 });
  assert.deepEqual(cq.sent, ['REPLY'], 'a caller with its grid is');
  const { hub, st, dec, sent, inst } = rig({ dxCall: 'W8ZZM', txMessage: `W8ZZM ${me} 73` });
  at('00:00.100'); st(); hub.clicked(inst());
  sent.length = 0;
  at('00:59.000'); st(); dec(`${me} K4ZZQ -05`);
  await tick(); await tick();
  assert.equal(sent.filter((x) => x === 'REPLY').length, 0, 'a cold call with a report and no known grid');
});

test('wsjtx: a dupe answering our CQ, or calling us cold, is not answered by itself', async (t) => {
  clean(t);
  cqTiming.waitMs = 0; t.after(() => { cqTiming.waitMs = 400; });
  const cq = rig();
  worked(cq.log, 'K1ABC', 'FN42');
  at('00:00.000'); cq.st({ txEnabled: true, txMessage: `CQ ${me} EM58` });
  at('00:15.000'); cq.dec(`${me} K1ABC FN42`);
  assert.deepEqual(cq.sent, [], 'a dupe answering the CQ');
  cq.dec(`${me} K3ABC FM18`, { df: 1700 });
  assert.deepEqual(cq.sent, ['REPLY'], 'the next caller is');
  const cold = async (grid: string) => {
    const { log, hub, st, dec, sent, inst } = rig({ dxCall: 'W8ZZM', txMessage: `W8ZZM ${me} 73` });
    worked(log, 'K4ZZQ', 'FN20');
    at('00:00.100'); st(); hub.clicked(inst());
    sent.length = 0;
    at('00:59.000'); st(); dec(`${me} K4ZZQ ${grid}`);
    await tick(); await tick();
    return sent.filter((x) => x === 'REPLY').length;
  };
  assert.equal(await cold('FN20'), 0, 'worked from that grid: left alone');
  assert.equal(await cold('EM12'), 1, 'from somewhere new: answered as before');
});

test('wsjtx: with "Call 1st" on, WSJT-X answers by itself and the server sends nothing more', async (t) => {
  clean(t);
  cqTiming.waitMs = 60; t.after(() => { cqTiming.waitMs = 400; });
  const a = rig();
  at('00:00.000'); a.st({ txEnabled: true, txMessage: `CQ ${me} EM58` });
  at('00:14.800'); a.dec(`${me} K1ABC FN42`);
  a.st({ txEnabled: true, dxCall: 'K1ABC', txMessage: `K1ABC ${me} -12` }); // WSJT-X's own answer, within the wait
  await new Promise((r) => setTimeout(r, 120));
  assert.deepEqual(a.sent, [], 'no second answer');
  const b = rig(); // "Call 1st" off: the server answers after the wait
  at('00:00.000'); b.st({ txEnabled: true, txMessage: `CQ ${me} EM58` });
  at('00:14.800'); b.dec(`${me} K1ABC FN42`);
  assert.deepEqual(b.sent, []);
  await new Promise((r) => setTimeout(r, 120));
  assert.deepEqual(b.sent, ['REPLY']);
});

test('wsjtx: our own CQ repeats are never stopped by the one-call rule, even with a DX call left over', (t) => {
  clean(t);
  const { sent, st } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `CQ ${me} EM58` });
  for (const m of ['00', '01', '02']) for (const p of ['00', '30']) {
    at(`${m}:${p}.100`); st({ transmitting: true }); at(`${m}:${p === '00' ? '12' : '42'}.740`); st({ transmitting: false });
  }
  assert.deepEqual(sent, [], 'six CQs, nothing halted');
});

test('wsjtx: a 73 to a leftover DX call is stopped at once and its auto-log held', (t) => {
  clean(t);
  const { sent, st, dec, hub } = rig({ dialHz: 14_074_000, dxCall: 'K7XYZ', txEnabled: true });
  at('10:00.000'); dec('CQ W8ABC EN81'); // watching 20 m for a while
  at('13:00.000'); st({ transmitting: true, txMessage: `CQ ${me} EM58` });
  at('13:14.000'); st({ transmitting: false, txMessage: `CQ ${me} EM58` });
  at('14:30.000'); st({ transmitting: true, txMessage: `K7XYZ ${me} 73` });
  assert.deepEqual(sent, ['HALT(now)'], 'halted now');
  assert.match(hub.json().instances[0]!.notice!.text, /K7XYZ has not called you on 20m/);
  hub.handle(encode.adif('WSJT-X', `<CALL:5>K7XYZ <QSO_DATE:8>20261208 <TIME_ON:6>121330 <BAND:3>20m <MODE:3>FT8 <FREQ:9>14.075310 <RST_SENT:3>-01 <RST_RCVD:3>-16 <STATION_CALLSIGN:${me.length}>${me} <MY_GRIDSQUARE:${live.grid.length}>${live.grid} <EOR>`), { address: '127.0.0.1', port: 50000 });
  const l = hub.json().instances[0]!.logged[0]!;
  assert.equal(l.id, null);
  assert.match(l.error!, /Never decoded K7XYZ calling you on 20m/);
  // a station that did call is answered as usual
  at('16:00.000'); dec(`${me} W8ABC -09`);
  sent.length = 0;
  at('16:15.000'); st({ transmitting: true, dxCall: 'W8ABC', txMessage: `W8ABC ${me} R-18` });
  assert.deepEqual(sent, []);
});

test('wsjtx: a first call with a report (Skip Tx1) to a station heard calling CQ is fine; an RR73 to it is not', (t) => {
  clean(t);
  const a = rig({ dxCall: 'K1ABC', txEnabled: true });
  at('00:00.000'); a.st(); a.dec('CQ N0AAA EN10');
  at('03:00.000'); a.dec('CQ K1ABC FN42');
  at('03:15.090'); a.st({ transmitting: true, txMessage: `K1ABC ${me} -12` });
  assert.deepEqual(a.sent, []);
  const b = rig({ dxCall: 'K1ABC', txEnabled: true });
  at('00:00.000'); b.st(); b.dec('CQ N0AAA EN10');
  at('03:00.000'); b.dec('CQ K1ABC FN42');
  at('03:15.090'); b.st({ transmitting: true, txMessage: `K1ABC ${me} RR73` });
  assert.deepEqual(b.sent, ['HALT(now)']);
  const c = rig({ dxCall: 'K1ABC', txEnabled: true });
  at('00:00.000'); c.st(); c.dec('CQ N0AAA EN10');
  at('03:15.090'); c.st({ transmitting: true, txMessage: `K1ABC ${me} -12` });
  assert.deepEqual(c.sent, ['HALT(now)'], 'never decoded at all');
});

test('wsjtx: who called us is kept apart from the 400-decode list', (t) => {
  clean(t);
  const { sent, st, dec, hub } = rig({ dxCall: 'K1ABC' });
  at('00:00.000'); st(); dec('CQ N0AAA EN10');
  at('06:00.000'); dec(`${me} K1ABC -10`);
  for (let i = 0; i < 450; i++) { const sec = 420 + Math.floor(i / 3); at(`${String(Math.floor(sec / 60)).padStart(2, '0')}:${String(sec % 60).padStart(2, '0')}.000`); dec(`CQ W${i % 10}X${String.fromCharCode(65 + (i % 26))}${String.fromCharCode(65 + (Math.floor(i / 26) % 26))} EN10`); }
  at('10:00.090'); st({ txEnabled: true, transmitting: true, txMessage: `K1ABC ${me} RR73` });
  assert.deepEqual(sent, []);
  const j = hub.json().instances[0]!;
  assert.equal(j.decodes.length, 400);
  assert.deepEqual(j.callers.map((x) => x.call), ['K1ABC'], 'the calling-you strip');
});

test('wsjtx: an auto-logged QSO the server did not watch is held; an id stays with its first address', (t) => {
  clean(t);
  const { hub, st, from, dec } = rig();
  at('00:00.000'); st();
  hub.handle(encode.adif('WSJT-X', `<CALL:5>K1ABC <QSO_DATE:8>20261208 <TIME_ON:6>115900 <BAND:3>20m <MODE:3>FT8 <STATION_CALLSIGN:${me.length}>${me} <MY_GRIDSQUARE:${live.grid.length}>${live.grid} <EOR>`), from);
  const l = hub.json().instances[0]!.logged[0]!;
  assert.equal(l.id, null);
  assert.match(l.error!, /not receiving WSJT-X's decodes/);
  // a packet with the same id from another address is ignored, even long after
  at('20:00.000');
  hub.handle(encode.decode('WSJT-X', { isNew: true, timeMs: 0, snr: 0, dt: 0, df: 1000, mode: '~', message: `${me} K9ZZZ FN42`, lowConfidence: false, offAir: false }), { address: '127.0.0.2', port: 50001 });
  assert.equal(hub.json().instances.length, 0, 'forgotten after ten minutes, and not started by another address');
  dec('CQ N0AAA EN10');
  assert.equal(hub.json().instances[0]!.decodes.length, 1);
});

test('wsjtx: held QSOs: Try again takes only profile holds, Log anyway one unheard, a refused row stays', () => {
  const log = new Log(':memory:', stations); applySchemas(log);
  const q = { QSO_DATE: '20261208', TIME_ON: '121430', BAND: '20m', MODE: 'FT8', STATION_CALLSIGN: me, MY_GRIDSQUARE: live.grid };
  logOrHold(cfg, log, { CALL: 'K1ABC', ...q }, 'WSJT-X', 'Never decoded K1ABC calling you');
  logOrHold(cfg, log, { CALL: 'K2XYZ', STATION_CALLSIGN: me, MY_GRIDSQUARE: live.grid }, 'WSJT-X', 'Never decoded K2XYZ calling you');
  assert.deepEqual(pendingList(log).map((p) => p.kind), ['unheard', 'unheard']);
  assert.deepEqual(retryPending(cfg, log), { logged: 0, still: 2 }, 'Try again leaves them for review');
  const [k2, k1] = pendingList(log);
  assert.deepEqual(retryPending(cfg, log, k1!.id, true), { logged: 1, still: 1 }, 'Log anyway');
  assert.deepEqual(retryPending(cfg, log, k2!.id, true), { logged: 0, still: 1 }, 'the log refuses a record without date or band: kept');
  // a table from before the kind column gets it, and old unheard holds are recognised by their reason
  const old = new Log(':memory:', stations);
  old.db.exec('CREATE TABLE wsjtx_pending (id INTEGER PRIMARY KEY, at TEXT NOT NULL, instance TEXT NOT NULL, call TEXT NOT NULL, adif TEXT NOT NULL, reason TEXT NOT NULL)');
  old.db.prepare('INSERT INTO wsjtx_pending (at, instance, call, adif, reason) VALUES (?, ?, ?, ?, ?)').run('x', 'WSJT-X', 'K1ABC', '{}', 'Never decoded K1ABC calling you on 20m');
  assert.equal(pendingList(old)[0]!.kind, 'unheard');
});

test('wsjtx 60 m: placement, unknown power and power over the limit turn Enable Tx off; a transmission against them is halted', async () => {
  const fine = rig({ mode: 'FT8', dialHz: 5_357_000, txEnabled: true });
  fine.hub.readPower = async () => ({ rid: null, watts: 5 });
  fine.st({ txDf: 1500 }); await tick(); fine.st({ txDf: 1500 });
  assert.deepEqual(fine.sent, [], 'FT8 at 5358.5 kHz, 5 W: fine');
  fine.st({ txDf: 1500, transmitting: true });
  assert.deepEqual(fine.sent, []);

  const edge = rig({ mode: 'FT8', dialHz: 5_357_000, txEnabled: true });
  edge.hub.readPower = async () => ({ rid: null, watts: 5 });
  edge.st({ txDf: 9_480 });
  assert.deepEqual(edge.sent, ['halt(auto-only)'], 'top edge at 5366.5 kHz: Enable Tx off');
  assert.match(edge.hub.json().instances[0]!.notice!.text, /outside the 60 m allocation/);
  edge.st({ txDf: 9_480, transmitting: true });
  assert.deepEqual(edge.sent, ['halt(auto-only)', 'HALT(now)'], 'and halted at once if it keys anyway');

  const blind = rig({ mode: 'FT8', dialHz: 5_357_000, txEnabled: true });
  blind.hub.readPower = async () => ({ rid: null, watts: null });
  blind.st({ txDf: 1500 }); await tick();
  assert.deepEqual(blind.sent, ['halt(auto-only)'], 'power unknown: Enable Tx off');
  assert.match(blind.hub.json().instances[0]!.notice!.text, /cannot read the radio's power/);
  blind.st({ txDf: 1500, transmitting: true });
  assert.deepEqual(blind.sent, ['halt(auto-only)', 'HALT(now)']);

  const hot = rig({ mode: 'FT8', dialHz: 5_357_000, txEnabled: true });
  hot.hub.readPower = async () => ({ rid: null, watts: 50 });
  hot.st({ txDf: 1500 }); await tick();
  assert.deepEqual(hot.sent, ['halt(auto-only)'], '50 W and no rig to turn down: Enable Tx off');
  assert.match(hot.hub.json().instances[0]!.notice!.text, /over the 60 m segment limit/);

  // a channel: watch60 hands rules60 the real span, so the signal centre is dial + Tx offset + half the width
  const ch = rig({ mode: 'FT8', dialHz: 5_330_500, txEnabled: true });
  ch.hub.readPower = async () => ({ rid: null, watts: 50 });
  ch.st({ txDf: 1475 }); await tick(); ch.st({ txDf: 1475 });
  assert.deepEqual(ch.sent, [], 'FT8 centred on 5332 kHz at 50 W: fine');
  const off = rig({ mode: 'FT8', dialHz: 5_330_500, txEnabled: true });
  off.hub.readPower = async () => ({ rid: null, watts: 50 });
  off.st({ txDf: 300 });
  assert.deepEqual(off.sent, ['halt(auto-only)'], 'off centre in the channel: Enable Tx off');
  assert.match(off.hub.json().instances[0]!.notice!.text, /centred on the channel centre/);
});

test('wsjtx: a repeater shift left on the radio turns Enable Tx off and is cleared; a transmission starting with it is halted', async () => {
  // a repeater or memory channel left DUP+ on: FT8 on 20 m would go out 600 kHz up
  const dup = rig({ mode: 'FT8', dialHz: 14_074_000, txEnabled: true });
  let cleared = 0;
  dup.hub.readShift = async () => ({ rid: 1, shift: '+' });
  dup.hub.clearShift = async () => { cleared++; };
  dup.st({ txDf: 1500 }); await tick();
  assert.deepEqual(dup.sent, ['halt(auto-only)'], 'Enable Tx off');
  assert.match(dup.hub.json().instances[0]!.notice!.text, /repeater shift \(DUP\+\) set.*simplex/);
  assert.equal(cleared, 1, 'and the radio set to simplex');

  const simplex = rig({ mode: 'FT8', dialHz: 14_074_000, txEnabled: true });
  simplex.hub.readShift = async () => ({ rid: 1, shift: 'None' });
  simplex.st({ txDf: 1500 }); await tick(); simplex.st({ txDf: 1500, transmitting: true });
  assert.deepEqual(simplex.sent, [], 'simplex: nothing happens');

  const unknown = rig({ mode: 'FT8', dialHz: 14_074_000, txEnabled: true });
  unknown.hub.readShift = async () => ({ rid: null, shift: null });
  unknown.st({ txDf: 1500 }); await tick();
  assert.deepEqual(unknown.sent, [], 'no rig to ask: nothing is stopped');

  // the shift could not be cleared yet and WSJT-X keys anyway: halted at once
  const keyed = rig({ mode: 'FT8', dialHz: 14_074_000, txEnabled: true });
  keyed.hub.readShift = async () => ({ rid: 1, shift: '-' });
  keyed.hub.clearShift = () => new Promise<void>(() => {});
  keyed.st({ txDf: 1500 }); await tick();
  keyed.st({ txDf: 1500, transmitting: true });
  assert.deepEqual(keyed.sent, ['halt(auto-only)', 'HALT(now)']);
  assert.match(keyed.hub.json().instances[0]!.notice!.text, /Transmit stopped: the radio has a repeater shift \(DUP-\)/);
});

test('wsjtx: signal widths by submode, the MSK144 span, and FT4 periods from the mode', () => {
  assert.equal(signalHz('JT65', 'C'), 712);
  assert.equal(signalHz('Q65', 'C', 30), 868);
  assert.equal(signalHz('Q65', 'A', 60), 108);
  assert.equal(signalHz('FT8'), 50);
  assert.deepEqual(txSpan({ dialHz: 5_357_000, txDf: 1500, mode: 'MSK144', subMode: '', trPeriod: 15 }), [5_357_300, 5_359_700]);
  assert.deepEqual(txSpan({ dialHz: 5_357_000, txDf: 1500, mode: 'FT8', subMode: '', trPeriod: 15 }), [5_358_500, 5_358_550]);
  assert.equal(periodS({ mode: 'FT4', trPeriod: 7 }), 7.5, 'WSJT-X sends whole seconds');
  assert.equal(periodS({ mode: 'Q65', trPeriod: 30 }), 30);
});

test('wsjtx: the page polls with since; firstSeq, boot, notices and the last time WSJT-X was heard', (t) => {
  clean(t);
  const { hub, dec, st } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58` });
  assert.equal(hub.json().lastHeard, null);
  at('00:00.000'); st(); dec('CQ N0AAA EN10'); dec('CQ K1ABC FN42');
  const full = hub.json();
  assert.equal(full.instances[0]!.decodes.length, 2);
  assert.ok(full.boot && full.awards);
  const part = hub.json(full.instances[0]!.lastSeq);
  assert.equal(part.instances[0]!.decodes.length, 0);
  assert.equal(part.instances[0]!.firstSeq, full.instances[0]!.decodes[0]!.seq);
  st({ transmitting: true }); st({ transmitting: false });
  assert.equal(hub.json().instances[0]!.notices.length, 1);
  hub.instances.clear();
  assert.equal(hub.json().lastHeard, '2026-12-08T12:00:00.000Z', 'kept after the instance is forgotten');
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


test('wsjtx: a page answer goes out now until 1.5 s into our FT8 slot (0.75 s for FT4), later ones wait a slot', async () => {
  const { answerDeadline } = await import('../src/features/wsjtx.ts');
  const day = Date.UTC(2026, 11, 9);
  const at = (hms: string) => day + (Number(hms.slice(0, 2)) * 3600 + Number(hms.slice(2, 4)) * 60 + Number(hms.slice(4))) * 1000;
  // decoded in 21:19:15 (their slot), we answer in 21:19:30, still now until 21:19:31.5
  assert.equal(answerDeadline('211915', 15, at('211925')), at('211930') + 1500);
  assert.equal(answerDeadline('211915', 7.5, at('211920')), at('211915') + 7_500 + 750);
  // just after midnight a decode from 23:59:45 is yesterday's
  assert.equal(answerDeadline('235945', 15, day + 2000), day - 15_000 + 15_000 + 1500);
});

test('wsjtx: our transmissions are kept per period for the page, and a band change is noted', (t) => {
  clean(t);
  const { st, hub } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} R-06` });
  at('00:30.100'); st({ transmitting: true });
  const i = hub.json().instances[0]!;
  assert.equal(i.sent.length, 1);
  assert.equal(i.sent[0]!.message, `K1ABC ${me} R-06`);
  assert.match(i.sent[0]!.utc, /^\d{4}30$/, 'the period start, as decodes carry it');
  assert.equal(i.bandSince, null);
  at('00:50.000'); st({ transmitting: false, dialHz: 7_074_000 });
  assert.ok(hub.json().instances[0]!.bandSince, 'moving to 40 m starts the list afresh');
});

test('wsjtx: the desktop helper gets a lower level only on a fresh reading with PTT on, one step at a time', (t) => {
  clean(t);
  const { st, hub, inst } = rig({ txEnabled: false });
  at('00:00.000'); st({});
  assert.deepEqual(hub.audioReport(0.8), { volume: null, pollMs: 5000 }, 'idle: nothing, poll slowly');
  at('00:01.000'); st({ txEnabled: true, transmitting: true });
  type Sample = { t: number; alc?: number; fwd?: number };
  const i = inst() as unknown as { meter: { at: string; alc: number; fwd: number; setW: number; swr: null; peakSwr: null; band: string; samples: Sample[] } };
  const t0 = Date.parse(process.env.W1GIV_FAKE_NOW!);
  const read = (sec: number, alc: number, fwd: number) => { at(`00:${String(sec).padStart(2, '0')}.000`); i.meter.samples.push({ t: Date.parse(process.env.W1GIV_FAKE_NOW!), alc, fwd }); i.meter.at = new Date(Date.parse(process.env.W1GIV_FAKE_NOW!)).toISOString(); };
  i.meter = { at: new Date(t0).toISOString(), alc: 0.77, fwd: 24, setW: 25, swr: null, peakSwr: null, band: '20M', samples: [] };
  read(2, 0.9, 10); read(3, 0.9, 12);
  assert.equal(hub.audioReport(0.8).volume, null, 'the first 4 s (power ramping up) are not judged');
  read(5, 0.77, 24); read(6, 0.78, 24);
  assert.equal(hub.audioReport(0.8).volume, null, 'two readings are not enough');
  read(7, 0.76, 24);
  assert.deepEqual(hub.audioReport(0.8), { volume: 0.56, pollMs: 1000 }, 'ALC 77% over three readings: down hard');
  assert.deepEqual(hub.audioReport(0.56), { volume: null, pollMs: 1000 }, 'the next step waits for readings at the new level');
  read(9, 0.7, 24); read(10, 0.7, 24); read(11, 0.7, 24);
  assert.equal(hub.audioReport(0.56).volume, null, 'one change per transmission: the level stays put until the next');
  at('00:16.000');
  assert.equal(hub.audioReport(0.56).volume, null, 'a reading 4 s old is not used');
  assert.match(hub.json().audio.reason!, /ALC 77%: drive down/);

  // one ALC spike in a quiet transmission with the output short: the drive goes up, not down (W6ACT, 2026-12-17)
  at('00:30.000'); st({ txEnabled: true, transmitting: false });
  at('00:31.000'); st({ txEnabled: true, transmitting: true });
  i.meter = { at: new Date(Date.parse(process.env.W1GIV_FAKE_NOW!)).toISOString(), alc: 0, fwd: 0, setW: 29, swr: null, peakSwr: null, band: '40M', samples: [] };
  read(35, 0.06, 17.2); read(36, 0.31, 17.2);
  assert.equal(hub.audioReport(0.27).volume, null);
  read(37, 0.08, 17.2);
  assert.equal(hub.audioReport(0.27).volume, 0.29, 'median ALC 8% and 17 W of 29 W: up');
  assert.match(hub.json().audio.reason!, /ALC 8%, 17.2 W of 29 W: drive up/);
  assert.equal(hub.json().audio.helper, true);
});

test('wsjtx: each band gets the drive it was left at, also after a restart', (t) => {
  clean(t);
  const { st, hub, inst, log, from } = rig({ txEnabled: false });
  at('00:00.000'); st({ dialHz: 14_074_000, txEnabled: true, transmitting: true });
  const now = () => Date.parse(process.env.W1GIV_FAKE_NOW!);
  const i = inst() as unknown as { meter: unknown };
  const samples = [5, 6, 7].map((s) => ({ t: now() + s * 1000, alc: 0.11, fwd: 24 }));
  at('00:07.000');
  i.meter = { at: new Date(now()).toISOString(), alc: 0.11, fwd: 24, setW: 40, swr: null, peakSwr: null, band: '20M', samples };
  assert.equal(hub.audioReport(0.3).volume, 0.32);
  assert.equal(log.getState('wsjtx.drive'), '20M=0.32');
  log.setState('wsjtx.drive', '20M=0.41,40M=0.3,15M=x');
  const next = new Hub(log, cfg);
  const say = (dialHz: number) => next.handle(encode.status('WSJT-X', { ...status, decoding: false, dialHz }), from);
  at('01:00.000'); say(14_074_000);
  assert.equal(next.audioReport(0.41).volume, null, 'already there');
  say(7_074_000);
  assert.equal(next.audioReport(0.41).volume, 0.3);
  assert.equal(next.audioReport(0.41).volume, null, 'once');
  say(21_074_000);
  assert.equal(next.audioReport(0.3).volume, null, 'not known yet: left alone');
});

test('wsjtx: directed CQs not meant for us are marked; POTA, our continent and DX from abroad are fine', async () => {
  const { cqNotForMe } = await import('../src/features/wsjtx.ts');
  const who = (c: string) => (c.startsWith('JA') ? { dxcc: 339, cont: 'AS' } : c.startsWith('G') ? { dxcc: 223, cont: 'EU' } : { dxcc: 291, cont: 'NA' });
  assert.equal(cqNotForMe('CQ AS JA1XYZ PM95', 'N0ZZZ', who), 'CQ AS: only AS stations');
  assert.equal(cqNotForMe('CQ NA K1ABC FN42', 'N0ZZZ', who), null);
  assert.equal(cqNotForMe('CQ DX K1ABC FN42', 'N0ZZZ', who), 'CQ DX: same country as you');
  assert.equal(cqNotForMe('CQ DX G4ABC IO91', 'N0ZZZ', who), null, 'we are DX to them');
  assert.equal(cqNotForMe('CQ POTA K1ABC FN42', 'N0ZZZ', who), null, 'an activator calling hunters');
  assert.equal(cqNotForMe('CQ TEST K1ABC FN42', 'N0ZZZ', who), 'CQ TEST: a contest');
  assert.equal(cqNotForMe('CQ JA K1ABC FN42', 'N0ZZZ', who), 'CQ JA: calling JA only');
  assert.equal(cqNotForMe('CQ N0 K1ABC FN42', 'N0ZZZ', who), null, 'our own prefix');
  assert.equal(cqNotForMe('CQ K1ABC FN42', 'N0ZZZ', who), null, 'a plain CQ');
  assert.equal(cqNotForMe('CQ 290 K1ABC FN42', 'N0ZZZ', who), null, 'a frequency, not a direction');
});

test('wsjtx: Call CQ with Enable Tx off asks the helper once to tick it, and only for the site CQ', (t) => {
  clean(t);
  const { st, hub, inst } = rig({ txEnabled: false });
  at('00:00.000'); st({});
  hub.requestEnableTx();
  assert.equal(hub.audioReport(0.5).enableTx, undefined, 'no site CQ marked: nothing');
  hub.markSiteCq(inst(), 'CQ K1ABC FN42');
  assert.equal(hub.audioReport(0.5).enableTx, true);
  assert.equal(hub.audioReport(0.5).enableTx, undefined, 'asked once');
  hub.requestEnableTx();
  at('00:11.000'); st({});
  assert.equal(hub.audioReport(0.5).enableTx, undefined, 'a request over 10 s old is dropped');
});

test('wsjtx: the helper\'s idle poll is held open, so Enable Tx is pressed at once after a click', async (t) => {
  clean(t);
  const { st, hub, inst } = rig({ txEnabled: false });
  at('00:00.000'); st({ txEnabled: false });
  let t0 = Date.now();
  const idle = await hub.audioPoll(0.5, 300);
  assert.ok(Date.now() - t0 >= 300); assert.equal(idle.enableTx, undefined); assert.ok(idle.pollMs < 500, 'and asks again at once');
  t0 = Date.now();
  const p = hub.audioPoll(0.5, 3000);
  hub.markSiteCq(inst(), 'CQ K1ABC FN42'); hub.requestEnableTx();
  assert.equal((await p).enableTx, true); assert.ok(Date.now() - t0 < 1000);
  // a Halt drops the press while the poll is held
  const q = hub.audioPoll(0.5, 300);
  hub.markSiteCq(inst(), 'CQ K1ABC FN42'); hub.requestEnableTx(); await hub.haltAll(false);
  assert.equal((await q).enableTx, undefined);
  st({ txEnabled: true });
  t0 = Date.now(); assert.equal((await hub.audioPoll(0.5, 3000)).pollMs, 1000); assert.ok(Date.now() - t0 < 500, 'transmit on: answered at once');
});

test('wsjtx: a CQ first has the helper move our signal, never mid-transmission, and a Halt drops it', async (t) => {
  clean(t);
  const { st, hub, inst } = rig({ txEnabled: false, txDf: 900 });
  at('00:00.000'); st();
  const move = hub.moveTxTo(inst(), 1730, 1000);
  assert.equal((await hub.audioPoll(0.5, 1000)).txDf, 1730);
  assert.equal(hub.audioReport(0.5).txDf, undefined, 'asked once');
  st({ txDf: 1730 }); assert.equal(await move, true);
  // an old helper does nothing: the CQ goes out all the same
  assert.equal(await hub.moveTxTo(inst(), 1000, 100), true);
  st({ transmitting: true });
  const tx = hub.moveTxTo(inst(), 1000, 150); assert.equal(hub.audioReport(0.5).txDf, undefined); await tx;
  st(); const halt = hub.moveTxTo(inst(), 1000, 1000); at('00:01.000'); await hub.haltAll(false);
  assert.equal(await halt, false); assert.equal(hub.audioReport(0.5).txDf, undefined);
});

test('wsjtx: Restart radio from the site reaches the helper once, and only within a minute', (t) => {
  clean(t);
  const { st, hub } = rig({ txEnabled: false });
  at('00:00.000'); st({});
  assert.equal(hub.audioReport(0.5).restartRig, undefined);
  hub.requestRestartRig();
  assert.equal(hub.audioReport(0.5).restartRig, true);
  assert.ok(hub.restartRig.takenAt, 'the page can see the helper took it');
  assert.equal(hub.audioReport(0.5).restartRig, undefined, 'once');
  hub.requestRestartRig();
  at('01:10.000');
  assert.equal(hub.audioReport(0.5).restartRig, undefined, 'a request over a minute old is dropped');
});

test('wsjtx: Start WSJT-X from the site reaches the station app once, and only within a minute', (t) => {
  clean(t);
  const { st, hub } = rig({ txEnabled: false });
  at('00:00.000'); st({});
  assert.equal(hub.audioReport(0.5).startWsjtx, undefined);
  hub.requestStartWsjtx();
  assert.equal(hub.audioReport(0.5).startWsjtx, true);
  assert.ok(hub.startWsjtx.takenAt, 'the page can see the app took it');
  assert.equal(hub.audioReport(0.5).startWsjtx, undefined, 'once');
  hub.requestStartWsjtx();
  at('01:10.000');
  assert.equal(hub.audioReport(0.5).startWsjtx, undefined, 'a request over a minute old is dropped');
});

test('wsjtx: a server restarted mid-QSO still logs it when the station was decoded calling us since', (t) => {
  clean(t);
  const { st, dec, inst } = rig();
  at('03:50.000'); st({}); // the server comes up after the QSO began at 12:03:45
  at('04:00.000'); dec(`${me} K1ABC -01`);
  const i = inst() as unknown as { watchSince: number };
  i.watchSince = Date.parse(process.env.W1GIV_FAKE_NOW!) - 10_000;
  assert.equal(unheard(inst(), { CALL: 'K1ABC', QSO_DATE: '20261208', TIME_ON: '120345', BAND: '20m' }), null);
  assert.match(unheard(inst(), { CALL: 'N0NE', QSO_DATE: '20261208', TIME_ON: '120345', BAND: '20m' }) ?? '', /not receiving/);
});

test('wsjtx: the station we call starts working someone else: Tx off once, with a note; their RR73 to another, or our own QSO, stops nothing', (t) => {
  clean(t);
  const { sent, st, dec, hub } = rig();
  at('00:00.000'); st({ txEnabled: true, dxCall: 'K9ABC', txMessage: `K9ABC ${me} EM58` });
  at('00:15.000'); dec(`K1XYZ K9ABC RR73`);
  assert.deepEqual(sent, [], 'finishing with someone else: they are about to be free');
  at('00:45.000'); dec(`K1XYZ K9ABC -05`);
  assert.deepEqual(sent, ['halt(auto-only)']);
  const notes = hub.json().instances[0]!.notices.map((n) => n.text);
  assert.ok(notes.some((x) => /K9ABC is working K1XYZ/.test(x)));
  dec(`K1XYZ K9ABC -05`);
  assert.equal(hub.json().instances[0]!.notices.filter((n) => /is working/.test(n.text)).length, 1, 'noted once');
});

test('wsjtx: mid-QSO with us, their message to another call stops nothing', (t) => {
  clean(t);
  const { sent, st, dec } = rig();
  at('00:00.000'); st({ txEnabled: true, dxCall: 'K9ABC', txMessage: `K9ABC ${me} R-14` });
  at('00:15.000'); dec(`${me} K9ABC -01`);
  const before = sent.length;
  at('00:45.000'); dec(`K1XYZ K9ABC FM19`);
  assert.equal(sent.filter((x) => x === 'halt(auto-only)').length, sent.slice(0, before).filter((x) => x === 'halt(auto-only)').length);
});

test('wsjtx: a band change tells the band listeners (auto-tune), once per change', (t) => {
  clean(t);
  const { st, hub } = rig();
  const got: string[] = [];
  hub.bandListeners.push((_i, band, mode) => got.push(`${band} ${mode}`));
  at('00:00.000'); st({ dialHz: 7_074_000 });
  st({ dialHz: 7_074_000 });
  at('01:10.000'); st({ dialHz: 3_573_000 });
  st({ dialHz: 3_573_000 });
  assert.deepEqual(got, ['80M FT8']);
});

test('tune: auto-tune only on HF and 6 m, never 60 m, VHF or WSPR, and only when on', async () => {
  const { autoTuneWanted } = await import('../src/features/tune.ts');
  assert.equal(autoTuneWanted('80M', 'FT8', true), true);
  assert.equal(autoTuneWanted('6M', 'FT4', true), true);
  assert.equal(autoTuneWanted('60M', 'FT8', true), false);
  assert.equal(autoTuneWanted('2M', 'FT8', true), false);
  assert.equal(autoTuneWanted('20M', 'WSPR', true), false);
  assert.equal(autoTuneWanted('80M', 'FT8', false), false);
});

test('wsjtx: keyed with 0 W twice running: Tx off, the helper restarts WSJT-X once, then the CQ is called again', (t) => {
  clean(t);
  const { sent, st, hub, inst } = rig();
  const dead = (s: string) => {
    at(s); st({ txEnabled: true, transmitting: true, txMessage: `CQ ${me} EM58` });
    (inst() as unknown as { txAcc: { fwd: number[] } }).txAcc.fwd.push(0, 0, 0);
    st({ txEnabled: true, transmitting: false, txMessage: `CQ ${me} EM58` });
  };
  dead('00:00.000');
  assert.equal(hub.audioReport(0.5).restartWsjtx, undefined, 'one dead transmission is not enough');
  dead('00:30.000');
  assert.ok(sent.includes('halt(auto-only)'));
  assert.match(hub.json().instances[0]!.notices.map((n) => n.text).join('\n'), /audio to the radio has stopped/);
  assert.equal(hub.audioReport(0.5).restartWsjtx, true);
  assert.equal(hub.audioReport(0.5).restartWsjtx, undefined, 'asked once');
  at('01:00.000'); st({ txEnabled: false, transmitting: false, txMessage: '' });
  hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); // somebody is at a page
  const r = hub.audioReport(0.5);
  assert.equal(r.enableTx, true, 'CQ resumed with Enable Tx pressed');
  assert.match(hub.json().instances[0]!.notices.at(-1)!.text, /calling CQ again/);
});

test('wsjtx: the 0 W warning waits for 4 s of transmitting and the median, not the ramp-up readings', (t) => {
  clean(t);
  const { st, hub, inst } = rig();
  const I = () => inst() as unknown as { meter: object; txAcc: { fwd: number[] } };
  const meter = (fwd: number) => { I().meter = { at: new Date(Date.parse(process.env.W1GIV_FAKE_NOW!)).toISOString(), alc: 0.12, fwd, setW: 50, swr: null, peakSwr: null, band: '2M' }; };
  at('00:00.000'); st({ txEnabled: true, transmitting: true, dialHz: 144_174_000 });
  at('00:01.000'); I().txAcc.fwd.push(0); meter(0); hub.audioReport(0.5);
  at('00:02.000'); I().txAcc.fwd.push(0, 35, 44, 44); meter(44); hub.audioReport(0.5);
  at('00:05.000'); I().txAcc.fwd.push(45); meter(45); hub.audioReport(0.5);
  assert.ok(!hub.json().instances[0]!.notices.some((n) => /0 W out/.test(n.text)), 'a ramp-up 0 is no warning');
  at('00:30.000'); st({ transmitting: false }); st({ txEnabled: true, transmitting: true, dialHz: 144_174_000 });
  at('00:35.000'); I().txAcc.fwd.push(0, 0, 0, 0); meter(0); hub.audioReport(0.5);
  assert.ok(hub.json().instances[0]!.notices.some((n) => /0 W out/.test(n.text)));
});

const twoDeadCqs = (r: ReturnType<typeof rig>) => {
  at('00:00.000'); r.st();
  const I = r.inst() as unknown as { txAcc: { fwd: number[] } };
  for (const [a, b] of [['00:00.000', '00:13.000'], ['00:30.000', '00:43.000']]) {
    at(a!); r.st({ txEnabled: true, transmitting: true, txMessage: `CQ ${me} EM58` }); I.txAcc.fwd.push(0, 0, 0, 0, 0, 0);
    at(b!); r.st({ transmitting: false });
  }
};

test('halt: a CQ waiting for WSJT-X to restart is dropped, and so is one that has waited 3 minutes', async (t) => {
  clean(t);
  const r = rig(); twoDeadCqs(r);
  r.hub.resumeCq ??= `CQ ${me} EM58`; r.hub.restartWsjtxAt ??= Date.parse(process.env.W1GIV_FAKE_NOW!); r.hub.restartWsjtxSent = true;
  await r.hub.haltAll(false);
  at('01:30.000'); r.st({ txEnabled: false, transmitting: false, txMessage: '' });
  assert.equal(r.hub.audioReport(0.5).enableTx, undefined); assert.ok(!r.sent.includes(String(T.FreeText)), r.sent.join());
  r.hub.resumeCq = `CQ ${me} EM58`; r.hub.restartWsjtxAt = Date.parse('2026-12-08T09:00:00Z'); r.hub.restartWsjtxSent = true;
  assert.equal(r.hub.audioReport(0.5).enableTx, undefined, 'hours old');
  assert.equal(r.hub.resumeCq, null);
});

test('a radio switched on (dial 0, then a band) is not a band change: nothing keys', (t) => {
  clean(t);
  const { hub, st } = rig(); const seen: string[] = [];
  hub.bandListeners.push((_, b) => seen.push(b));
  at('00:00.000'); st({ dialHz: 14_074_000 }); seen.length = 0;
  st({ dialHz: 0 }); st({ dialHz: 14_074_000 }); st({ dialHz: 0 }); st({ dialHz: 7_074_000 });
  assert.deepEqual(seen, []);
  at('01:10.000'); st({ dialHz: 14_074_000 });
  assert.deepEqual(seen, ['20M']);
});

test('one click is answered by itself at most four times, however often they repeat', (t) => {
  clean(t);
  const { hub, st, dec, sent, inst } = rig();
  at('00:00.000'); st();
  const i = inst() as unknown as { wait: object };
  for (let n = 0; n < 9; n++) {
    at(`0${n}:00.000`); st({ txEnabled: false, dxCall: 'K9ABC', txMessage: `K9ABC ${me} R-14` });
    hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!);
    i.wait = { dx: 'K9ABC', since: 0, until: Date.parse(process.env.W1GIV_FAKE_NOW!) + 60_000, last: `K9ABC ${me} R-14`, replied: false };
    dec(`${me} K9ABC -15`);
  }
  assert.equal(sent.filter((x) => x === 'REPLY').length, 4, sent.join());
  assert.ok(hub.json().instances[0]!.notices.some((n) => /keeps sending/.test(n.text)));
});

test('WSJT-X dies while transmitting: the radio is told to receive, once; a live or silent-but-receiving WSJT-X is left alone', async (t) => {
  clean(t);
  const { log, hub, st } = rig();
  log.db.prepare("INSERT INTO rigs_rigs (name, control, active, created_at, updated_at) VALUES ('R', 'rigctld', 1, '', '')").run();
  const cmds: string[] = [];
  let ptt = '1', deaf = 1; // the first unkey does nothing
  const link = { command: async (c: string) => { cmds.push(c); if (c === 'T 0' && deaf-- <= 0) ptt = '0'; if (c === 't' && ptt === '?') throw new Error('timeout'); return { values: { PTT: ptt }, lines: [ptt] } as never; } };
  at('00:00.000'); st({ txEnabled: true, transmitting: true });
  at('00:20.000'); await hub.unkeyOrphan(link);
  assert.ok(!cmds.includes('T 0'));
  // PTT cannot be read: not done, asked again
  ptt = '?'; at('00:45.000'); await hub.unkeyOrphan(link); ptt = '1';
  assert.ok(!cmds.includes('T 0'));
  // told again until the radio says it receives, then never again; the operator is told once
  at('00:50.000'); for (let n = 0; n < 5; n++) await hub.unkeyOrphan(link);
  assert.equal(cmds.filter((c) => c === 'T 0').length, 2);
  assert.equal(hub.json().instances[0]!.notices.filter((n) => /told to receive/.test(n.text)).length, 1);
  at('01:00.000'); st({ transmitting: false }); cmds.length = 0;
  at('03:00.000'); await hub.unkeyOrphan(link);
  assert.deepEqual(cmds, []);
});

test('a 73 sent again does not log the contact twice', (t) => {
  clean(t);
  const { hub, st, dec, log } = rig();
  const adif = (band: string, freq: string) => `<CALL:5>K1ABC <QSO_DATE:8>20261208 <TIME_ON:6>120015 <BAND:${band.length}>${band} <MODE:3>FT8 <FREQ:${freq.length}>${freq} <RST_SENT:3>-05 <RST_RCVD:3>-12 <STATION_CALLSIGN:${me.length}>${me} <MY_GRIDSQUARE:${live.grid.length}>${live.grid} <EOR>`;
  const count = () => (log.db.prepare('SELECT COUNT(*) n FROM qsos').get() as { n: number }).n;
  at('00:15.000'); st(); dec(`${me} K1ABC -05`);
  at('01:00.000'); hub.handle(encode.adif('WSJT-X', adif('20m', '14.075200')), { address: '127.0.0.1', port: 50000 });
  assert.equal(count(), 1);
  at('01:45.000'); hub.handle(encode.adif('WSJT-X', adif('20m', '14.075200')), { address: '127.0.0.1', port: 50000 });
  assert.equal(count(), 1);
  assert.equal(hub.json().instances[0]!.logged.length, 1);
});

test('after our RR73 a contact is logged only when they send 73 back', (t) => {
  clean(t);
  const run = (o: { mine?: string; theirs: string[] }) => {
    const { hub, st, dec, log, inst } = rig({ dxCall: 'K1ABC', txMessage: `K1ABC ${me} ${o.mine ?? 'RR73'}` });
    at('00:15.000'); st({ txMessage: `CQ ${me} EM58` }); dec(`${me} K1ABC FN42`);
    at('00:45.000'); dec(o.mine ? `${me} K1ABC RR73` : `${me} K1ABC R-05`);
    at('00:45.200'); st({ txEnabled: true, transmitting: true });
    const adif = `<CALL:5>K1ABC <QSO_DATE:8>20261208 <TIME_ON:6>120030 <BAND:3>20m <MODE:3>FT8 <FREQ:9>14.075200 <RST_SENT:3>-05 <RST_RCVD:3>-12 <STATION_CALLSIGN:${me.length}>${me} <MY_GRIDSQUARE:${live.grid.length}>${live.grid} <EOR>`;
    hub.handle(encode.adif('WSJT-X', adif), { address: '127.0.0.1', port: 50000 });
    at('01:15.000'); st(); for (const m of o.theirs) dec(m);
    const n = (q: string) => (log.db.prepare(q).get() as { n: number }).n;
    return [n('SELECT COUNT(*) n FROM qsos'), n("SELECT COUNT(*) n FROM wsjtx_pending WHERE kind = 'await73'"), inst().logged.filter((l) => l.id).length];
  };
  assert.deepEqual(run({ theirs: [] }), [0, 1, 0], 'nothing back: kept for review');
  assert.deepEqual(run({ theirs: [`${me} K1ABC R-05`] }), [0, 1, 0], 'they still ask');
  assert.deepEqual(run({ theirs: [`${me} K1ABC 73`] }), [1, 0, 1]);
  assert.deepEqual(run({ theirs: ['W9XYZ K1ABC 73'] }), [0, 1, 0], 'a 73 to somebody else');
  assert.deepEqual(run({ mine: '73', theirs: [] }), [1, 0, 1], 'they sent RR73 first: logged at once');
});

test('a station called earlier that answers late is switched to, but never out of a contact', async (t) => {
  clean(t);
  const run = async (then: Partial<WStatus>, o: { halt?: boolean; job?: boolean; y?: string; msg?: string; key?: boolean } = {}) => {
    const { hub, st, dec, sent, inst } = rig();
    at('00:00.100'); st(); hub.clicked(inst()); st({ dxCall: 'VE3ZZK', txEnabled: true, transmitting: true, txMessage: `VE3ZZK ${me} EM58` });
    at('00:13.000'); st({ dxCall: 'VE3ZZK', txEnabled: true, txMessage: `VE3ZZK ${me} EM58` });
    if (then.txEnabled === false) { at('00:13.200'); st({ dxCall: 'VE3ZZK', txMessage: `VE3ZZK ${me} EM58` }); } // the server's one call
    if (o.halt) void hub.haltAll(false);
    if (o.job) hub.jobTookRadio();
    at('00:30.100'); if (o.key !== false) st({ dxCall: 'W8ZZM', txEnabled: true, transmitting: true, ...then });
    at('00:43.000'); st({ dxCall: 'W8ZZM', txEnabled: true, ...then });
    sent.length = 0;
    at('00:59.000'); if (o.y) dec(o.y); dec(o.msg ?? `${me} VE3ZZK -12`);
    await tick(); await tick();
    return { sent: sent.filter((x) => x === 'REPLY').length, note: hub.json().instances[0]!.notice?.text ?? '' };
  };
  const call = { txMessage: `W8ZZM ${me} EM58` };
  const a = await run(call);
  assert.equal(a.sent, 1);
  assert.match(a.note, /VE3ZZK answered your earlier call \(-12\): switched from W8ZZM/);
  assert.equal((await run({ ...call, txEnabled: false }, {})).sent, 1, 'transmit off again: it is answered');
  assert.equal((await run({ txMessage: `W8ZZM ${me} R-09` })).sent, 0, 'in a contact');
  assert.equal((await run({ txMessage: `W8ZZM ${me} RR73` })).sent, 0, 'W8ZZM may not have our RR73');
  assert.doesNotMatch((await run(call, { y: `${me} W8ZZM -03` })).note, /earlier call/, 'the one being called has just answered');
  assert.equal((await run(call, { halt: true })).sent, 0, 'Halt was pressed');
  assert.equal((await run(call, { job: true })).sent, 0, 'a scan took the radio meanwhile');
  assert.equal((await run(call, { msg: `${me} VE3ZZK 73` })).sent, 0);
  assert.equal((await run(call, { msg: `${me} K4ZZQ -12` })).sent, 0, 'never called, and W8ZZM is being called');
  const cold = async (o: { click?: boolean; halt?: boolean; job?: boolean; late?: boolean; second?: boolean } = {}) => {
    const { hub, st, dec, sent, inst } = rig({ dxCall: 'W8ZZM', txMessage: `W8ZZM ${me} 73` });
    at('00:00.100'); st(); if (o.click !== false) hub.clicked(inst());
    if (o.halt) { at('00:02.000'); await hub.haltAll(false); }
    if (o.job) { at('00:02.000'); hub.jobTookRadio(); }
    sent.length = 0;
    at(o.late ? '06:00.000' : '00:59.000'); st(); dec(`${me} K4ZZQ FN20`); if (o.second) dec(`${me} K5ZZR EM12`);
    await tick(); await tick();
    return sent.filter((x) => x === 'REPLY').length;
  };
  assert.equal(await cold(), 1, 'free: a station that calls is answered');
  assert.equal(await cold({ second: true }), 1, 'the first of two');
  assert.deepEqual([await cold({ click: false }), await cold({ halt: true }), await cold({ job: true }), await cold({ late: true })], [0, 0, 0, 0], 'nobody is operating');
});

test('the station we called goes first when somebody else is decoded before it in the same period', async (t) => {
  clean(t);
  // 2026-12-30: one call to W8ZZM, then a stranger and W8ZZM's report in one period, the stranger decoded first
  const run = async (o: { halt?: boolean; keyed?: boolean; only?: boolean; ends?: boolean; then?: (s: (x: Partial<WStatus>) => void, h: Hub) => void } = {}) => {
    const { hub, st, dec, sent, inst } = rig();
    at('00:00.100'); st(); hub.clicked(inst());
    const mine = { dxCall: 'W8ZZM', txMessage: `W8ZZM ${me} EM58` };
    at('00:15.100'); st({ ...mine, txEnabled: true, transmitting: true });
    at('00:27.800'); st({ ...mine, txEnabled: true }); st(mine);
    sent.length = 0;
    at('00:41.900'); dec(`${me} K4ZZQ FN20`); await tick(); await tick();
    const first = sent.filter((x) => x === 'REPLY').length;
    if (o.halt) await hub.haltAll(false);
    st({ ...mine, dxCall: 'K4ZZQ', txEnabled: true, transmitting: !!o.keyed });
    o.then?.((x) => st({ ...mine, dxCall: 'K4ZZQ', txEnabled: true, ...x }), hub);
    await tick(); sent.length = 0;
    at('00:42.300'); if (!o.only) dec(`${me} W8ZZM ${o.ends ? 73 : -15}`); await tick(); await tick();
    return { first, then: sent.filter((x) => x === 'REPLY').length > 0, to: inst().answered?.call };
  };
  assert.deepEqual(await run(), { first: 1, then: true, to: 'W8ZZM' });
  assert.deepEqual(await run({ only: true }), { first: 1, then: false, to: 'K4ZZQ' }, 'W8ZZM did not answer');
  assert.equal((await run({ keyed: true })).then, false, 'a transmission under way is not restarted');
  assert.equal((await run({ halt: true })).then, false, 'Halt since');
  assert.equal((await run({ ends: true })).to, 'K4ZZQ', 'W8ZZM has signed');
  assert.equal((await run({ then: (s) => s({ txEnabled: false }) })).then, false, 'Enable Tx off by hand');
  assert.equal((await run({ then: (s) => s({ dxCall: 'K9ZZX' }) })).then, false, 'another picked in WSJT-X');
  assert.equal((await run({ then: (s) => s({ dialHz: 7_074_000 }) })).then, false, 'another band');
  assert.equal((await run({ then: (_s, h) => { h.holdTx('x', 1000); h.releaseTx(); } })).then, false, 'held in between');
});

test('answer: an R-report from a station that is not in the DX Call box puts it there first, without Generate Std Msgs', async (t) => {
  clean(t);
  const { hub, st, dec, inst } = rig({ dxCall: 'N0ZZD', txEnabled: true, txMessage: `N0ZZD ${me} -17` });
  const out: string[] = [];
  // the last byte of a Configure is "generate messages": it must stay off, or WSJT-X 3.0 clicks Tx1 after our Reply
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { const k = b.readUInt32BE(8); out.push(k === T.Configure ? `box ${b.toString('latin1').includes('K6ZZY')}${b.at(-1) ? ' generate' : ''}` : k === T.Reply ? 'reply' : String(k)); };
  const go = async (m: string) => { out.length = 0; dec(m); await hub.answer(inst(), inst().decodes.at(-1)!); return [...out]; };
  at('00:45.600');
  assert.deepEqual(await go(`${me} K6ZZY R-03`), ['box true', 'reply']);
  assert.deepEqual(await go(`${me} K6ZZY RR73`), ['box true', 'reply', 'reply']);
  assert.deepEqual(await go(`${me} K6ZZY -10`), ['box true', 'reply']);
  assert.deepEqual(await go(`${me} K6ZZY CM99`), ['reply'], 'a first call needs no help');
  st({ dxCall: 'K6ZZY', txEnabled: false });
  assert.deepEqual(await go(`${me} K6ZZY R-03`), ['reply'], 'already in the box');
  await hub.haltAll(false);
});

test('answer: a message that is not a CQ turns transmit on through the station\'s own CQ first; else the helper presses the button', async (t) => {
  clean(t);
  const { hub, st, dec, inst } = rig({ dxCall: 'D2XYZ', txEnabled: false });
  const out: string[] = [];
  (hub as unknown as { send: (i: unknown, b: Buffer) => Promise<void> }).send = async (_i, b) => { if (b.readUInt32BE(8) === T.Reply) out.push(/(CQ|[A-Z0-9]+) [A-Z0-9]+ [A-Z0-9+-]+ ?(?=\0)/.exec(b.toString('latin1'))?.[0] ?? '?'); };
  const last = () => inst().decodes.at(-1)!;
  at('00:30.000'); dec('CQ CO8ZZ FL20');
  at('01:00.500'); dec('CQ K9ZZB DM79');
  at('01:00.600'); dec(`${me} CO8ZZ -20`);
  await hub.answer(inst(), last());
  assert.deepEqual(out, ['CQ CO8ZZ FL20', `${me} CO8ZZ -20`], 'its own CQ, never another station\'s');
  // already calling them: one Reply, as before
  out.length = 0; st({ txEnabled: true, dxCall: 'CO8ZZ' });
  await hub.answer(inst(), last());
  assert.deepEqual(out, [`${me} CO8ZZ -20`]);
  // no CQ of theirs: still off half a second later, so the helper is asked, once, and only for that station
  out.length = 0; st({ txEnabled: false, dxCall: 'D2XYZ' });
  dec('N0ZZD W5ZZC 73');
  await hub.answer(inst(), last());
  assert.deepEqual(out, ['N0ZZD W5ZZC 73', 'N0ZZD W5ZZC 73 ']);
  st({ txEnabled: false, dxCall: 'W5ZZC' });
  await new Promise((r) => setTimeout(r, 600));
  assert.equal(hub.audioReport(0.3).enableTx, true);
  assert.equal(hub.audioReport(0.3).enableTx, undefined);
  // a Halt in between drops it
  await hub.answer(inst(), last()); await new Promise((r) => setTimeout(r, 600)); await hub.haltAll(false);
  assert.equal(hub.audioReport(0.3).enableTx, undefined);
});

const nap = (ms: number) => new Promise((r) => setTimeout(r, ms));
test('wsjtx: how far into our slot a click comes', () => {
  const day = Date.parse('2026-12-08T00:00:00Z'), on = (s: number) => day + 43200_000 + s * 1000;
  // heard at 12:00:15: our slots are 12:00:30, 12:01:00...
  assert.deepEqual([28, 30, 36, 44, 45, 59, 60, 66].map((s) => intoSlot('120015', 15, on(s))), [-2, 0, 6, 14, -15, -1, 0, 6]);
  assert.equal(intoSlot('120000', 7.5, on(10)), 2.5);
  assert.equal(intoSlot('120007', 7.5, on(15)), 0, 'FT4: 07 is 7.5');
});

test('wsjtx: a click 5 s or more into our slot waits for the next one; a Halt, another click or a band change drops it', async (t) => {
  clean(t);
  const run = async (click: string, then?: (r: ReturnType<typeof rig>) => unknown, o: Partial<WStatus> = {}) => {
    const r = rig({ txEnabled: false, ...o });
    at('00:31.000'); r.st(); r.dec('CQ K9ZZB DM79'); r.dec('CQ K9ZZC EN53');
    const ds = r.inst().decodes;
    at(click); r.st();
    const { next } = await r.hub.answerClick(r.inst(), ds.at(-2)!);
    const early = [...r.sent];
    await nap(250); assert.deepEqual(r.sent, early, 'nothing more yet');
    await then?.(r);
    at('00:41.600'); await nap(350);
    return { next, early, sent: [...r.sent], r };
  };
  assert.deepEqual((({ next, early }) => ({ next, early }))(await run('00:34.900')), { next: false, early: ['REPLY'] }, '4.9 s: at once');
  const held = await run('00:36.000');
  assert.deepEqual([held.next, held.early, held.sent], [true, [], ['REPLY']], '6 s: held, then sent once');
  assert.deepEqual((({ next, early }) => ({ next, early }))(await run('00:43.000')), { next: true, early: ['REPLY'] }, 'WSJT-X waits by itself by now');
  assert.deepEqual((({ next, early }) => ({ next, early }))(await run('00:50.000')), { next: false, early: ['REPLY'] }, 'their turn: ready for our next slot');
  const halted = await run('00:36.000', async ({ hub }) => { at('00:37.000'); await hub.haltAll(false); });
  assert.ok(!halted.sent.includes('REPLY'), 'Halt wins');
  const twice = await run('00:36.000', async ({ hub, inst }) => { at('00:38.000'); await hub.answerClick(inst(), inst().decodes.at(-1)!); });
  assert.equal(twice.sent.filter((x) => x === 'REPLY').length, 1, 'only the last click');
  const moved = await run('00:36.000', ({ st }) => st({ dialHz: 7_074_000 }));
  assert.deepEqual(moved.sent, []);
  assert.deepEqual((await run('00:36.000', ({ st }) => st({ dialHz: 14_285_000 }))).sent, [], 'a retune on the same band');
  assert.deepEqual((await run('00:36.000', ({ st }) => st({ mode: 'FT4', trPeriod: 7 }))).sent, [], 'another mode');
  const blip = await run('00:36.000', async ({ st }) => { st({ dialHz: 0 }); await nap(150); st(); });
  assert.deepEqual(blip.sent, ['REPLY'], 'the radio not answering for a moment drops nothing');
  // stopped meanwhile: by the server (SWR, 60 m, a retune), or by hand in WSJT-X
  const calling = { transmitting: true, txEnabled: true, dxCall: 'W5ZZC', txMessage: `W5ZZC ${me} EM58` };
  const swr = await run('00:36.000', ({ hub, inst }) => hub.stop(inst()));
  assert.ok(!swr.sent.includes('REPLY')); assert.match(swr.r.hub.json().instances[0]!.notices[0]!.text, /K9ZZB was dropped: transmitting was stopped/);
  const quiet = await run('00:36.000', async ({ log, hub }) => { const h = hubFor(log, cfg); h.instances = hub.instances; await rigHooks.quiet(log, undefined as never); });
  assert.ok(!quiet.sent.includes('REPLY'), 'the site moving the radio');
  const hand = await run('00:36.000', ({ st }) => { at('00:38.000'); st({ transmitting: false, txEnabled: false }); }, calling);
  assert.ok(!hand.sent.includes('REPLY'), 'Halt pressed in WSJT-X');
  const lock = await run('00:36.000', ({ hub }) => hub.holdTx('the NanoVNA', 60_000));
  assert.ok(!lock.sent.includes('REPLY'), 'the transmit lock');
  // our own transmission under way is not cut off: it goes once that ends
  const busy = await run('00:36.000', ({ st }) => st({ transmitting: true, txEnabled: true, dxCall: 'W5ZZC', txMessage: `W5ZZC ${me} EM58` }));
  assert.ok(!busy.sent.includes('REPLY'));
  at('00:42.600'); busy.r.st({ dxCall: 'W5ZZC' }); await nap(250);
  assert.ok(busy.r.sent.includes('REPLY'));
});

test('wsjtx: an answer goes out on a clear spot, when Hold Tx Freq keeps it there', async (t) => {
  clean(t);
  const go = async (hold: boolean | null, o: { tx?: number; first?: string; halt?: boolean; when?: string; on?: boolean } = {}) => {
    const r = rig({ txEnabled: false, txDf: o.tx ?? 620 });
    at('00:31.000'); r.st();
    for (let k = 0; k < 10; k++) r.dec(`CQ K9ZZ${'ABCDEFGHIJ'[k]} DM79`, { df: 600 + k * 60 });
    r.hub.audioReport(0.5, hold); r.hub.audioReport(0.5, hold);
    if (o.first) { r.st({ transmitting: true, txEnabled: true, dxCall: 'K9ZZA', txMessage: o.first }); r.st(); }
    if (o.when) at(o.when);
    if (o.when || o.on) r.st({ txEnabled: !!o.on, dxCall: 'W5ZZC' });
    r.hub.audioReport(0.5, hold); r.sent.length = 0;
    const p = r.hub.answerClick(r.inst(), r.inst().decodes[0]!);
    await nap(80);
    const before = [...r.sent], df = r.hub.audioReport(0.5, hold).txDf;
    if (o.halt) { at('00:31.500'); await r.hub.haltAll(false); } else if (df) r.st({ txDf: df });
    await p;
    return { before, df, sent: r.sent.filter((x) => x === 'REPLY').length };
  };
  const x = await go(true);
  assert.ok(x.df! > 1200 && x.df! <= 2600, `a clear spot (${x.df})`);
  assert.deepEqual([x.before, x.sent], [[], 1], 'moved first, then answered');
  assert.deepEqual(await go(true, { tx: 1900 }), { before: ['REPLY'], df: undefined, sent: 1 }, 'clear already: at once');
  for (const h of [false, null]) assert.deepEqual(await go(h), { before: ['REPLY'], df: undefined, sent: 1 }, 'the answer would take it back: at once');
  assert.deepEqual(await go(true, { first: `K9ZZA ${me} EM58` }), { before: ['REPLY'], df: undefined, sent: 1 }, 'under way: stays where they hear us');
  assert.equal((await go(true, { halt: true })).sent, 0);
  assert.deepEqual(await go(true, { when: '00:34.500' }), { before: ['REPLY'], df: undefined, sent: 1 }, 'no time for it: at once');
  assert.deepEqual(await go(true, { when: '00:59.700', on: true }), { before: ['REPLY'], df: undefined, sent: 1 }, 'WSJT-X is about to key');
  assert.deepEqual((await go(true, { when: '00:59.700' })).before, [], 'it is not: moved first');
  // a helper that does nothing holds it up for under a second
  const r = rig({ txEnabled: false, txDf: 620 });
  at('00:31.000'); r.st(); for (let k = 0; k < 10; k++) r.dec(`CQ K9ZZ${'ABCDEFGHIJ'[k]} DM79`, { df: 600 + k * 60 });
  r.hub.audioReport(0.5, true);
  const t0 = Date.now(); await r.hub.answerClick(r.inst(), r.inst().decodes[0]!);
  assert.ok(Date.now() - t0 < 1000); assert.ok(r.sent.includes('REPLY')); assert.equal(r.hub.audioReport(0.5, true).txDf, undefined, 'and it never moves mid-transmission');
});

test('wsjtx: the helper is asked to tick Hold Tx Freq, once a minute at most, never while transmitting', (t) => {
  clean(t);
  const { hub, st } = rig({ txEnabled: false });
  at('00:00.000'); st({ transmitting: true });
  assert.equal(hub.audioReport(0.5, false).tickHold, undefined);
  st();
  assert.equal(hub.audioReport(0.5, null).tickHold, undefined, 'an old helper, or no WSJT-X');
  assert.equal(hub.audioReport(0.5, true).tickHold, undefined);
  assert.deepEqual([hub.audioReport(0.5, false).tickHold, hub.audioReport(0.5, false).tickHold], [true, undefined]);
  at('01:01.000'); st(); assert.equal(hub.audioReport(0.5, false).tickHold, true);
  const other = rig({ mode: 'Q65' }); other.st(); assert.equal(other.hub.audioReport(0.5, false).tickHold, undefined);
});

test('answer: a 73 that ends our contact is never answered, with Tx on or off', async (t) => {
  clean(t);
  const { hub, st, dec, inst, sent } = rig({ dxCall: 'K9ZZB' });
  at('00:45.600');
  for (const txEnabled of [true, false]) { st({ txEnabled }); dec(`${me} K9ZZB 73`); sent.length = 0; await hub.answer(inst(), inst().decodes.at(-1)!); assert.deepEqual(sent, []); }
});

test('wsjtx one call: a station clicked during our transmission to another is not called twice', (t) => {
  clean(t);
  const { st, sent, log } = rig({ txEnabled: true });
  log.setState('wsjtx.tries', '1');
  const b = { dxCall: 'K9ZZB', txMessage: `K9ZZB ${me} EM58` };
  at('00:29.000'); st({ dxCall: 'W5ZZC', txMessage: `W5ZZC ${me} EM58` });
  at('00:30.050'); st({ dxCall: 'W5ZZC', txMessage: `W5ZZC ${me} EM58`, transmitting: true });
  at('00:32.000'); st({ ...b, transmitting: true });
  at('00:43.100'); st(b);
  assert.deepEqual(sent, ['halt(auto-only)']);
});

test('CQ run: after the contact it calls CQ again, until it is stopped', async (t) => {
  clean(t);
  const r = rig({ txEnabled: false }), { hub, st, sent, inst, log } = r;
  const cq = `CQ ${me} EM58`, k9 = { dxCall: 'K9ZZB', txMessage: `K9ZZB ${me} RR73` };
  const FT = String(T.FreeText), count = () => sent.filter((x) => x === FT).length;
  const go = async () => { hub.cqTick(inst()); await nap(30); };
  const post = (path: string, b: object) => { const h = hubFor(log, cfg); h.instances = hub.instances; Object.assign(h, { send: (hub as unknown as { send: unknown }).send, audio: hub.audio }); return wsjtx.routes!.find((x) => x.path === path)!.handle({ log, cfg, body: async () => b } as never); };
  const up = () => { hub.audioReport(0.5, true); hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); };
  /** A CQ goes out, K9ZZB answers and gets RR73: all that is left is their 73. */
  const worked = async (text = cq) => {
    at('00:00.000'); inst()?.logged.splice(0); st(); if (inst()) { inst().addressed.clear(); inst().lastTx = undefined; inst().stops = 0; inst().stoppedAt = inst().haltSent = inst().noColdAt = undefined; } up(); sent.length = 0;
    hub.startRun(inst(), text);
    at('00:15.200'); st({ transmitting: true, txEnabled: true, txMessage: cq }); at('00:28.100'); st({ txEnabled: true, txMessage: cq });
    at('00:43.500'); r.dec(`${me} K9ZZB DM79`, { timeMs: (12 * 3600 + 30) * 1000 }); await nap(500);
    for (const [s, m] of [['00:45', '-10'], ['01:15', 'RR73']] as const) {
      at(`${s}.200`); st({ dxCall: 'K9ZZB', transmitting: true, txEnabled: m !== 'RR73', txMessage: `K9ZZB ${me} ${m}` });
      at(s === '00:45' ? '00:58.100' : '01:28.100'); st({ dxCall: 'K9ZZB', txEnabled: m !== 'RR73', txMessage: `K9ZZB ${me} ${m}` });
    }
    up(); await go();
    assert.equal(count(), 0, 'not before their turn has gone by');
    sent.length = 0;
  };
  const theirs = (m: string, s = '01:43.600') => { at(s); st(k9); up(); r.dec(m, { timeMs: (12 * 3600 + 90) * 1000 }); };

  await worked(); theirs(`${me} K9ZZB 73`); await go();
  assert.equal(count(), 1, 'their 73: CQ again'); assert.equal(hub.audioReport(0.5, true).enableTx, true, 'and the helper presses Enable Tx');
  await go(); assert.equal(count(), 1, 'once');
  // the CQ is under way: turned off by hand, or by WSJT-X\'s watchdog, it ends
  at('01:45.500'); st({ transmitting: true, txEnabled: true, txMessage: cq }); at('01:58.100'); st({ txEnabled: true, txMessage: cq }); at('02:02.000'); st({ txMessage: cq }); await go();
  assert.equal(inst().run, undefined); assert.equal(count(), 1);

  await worked(); at('01:45.100'); st(k9); up(); await go(); assert.equal(count(), 0); at('01:45.400'); up(); await go(); assert.equal(count(), 1, 'no 73 heard: CQ after their turn');
  await worked(); at('01:47.500'); st(k9); up(); await go(); assert.equal(count(), 0, 'never in the middle of our slot'); at('02:01.000'); up(); await go(); assert.equal(count(), 1);
  await worked(); theirs(`${me} K9ZZB R-07`); await nap(30); await go(); assert.equal(count(), 0, 'they ask for RR73 again: it goes out once more before the next CQ');
  assert.ok(sent.includes('REPLY'));
  at('01:45.200'); st({ ...k9, transmitting: true, txEnabled: true }); at('01:58.100'); st(k9); up(); sent.length = 0; at('02:13.600'); up(); r.dec(`${me} K9ZZB R-07`, { timeMs: (12 * 3600 + 120) * 1000 }); await nap(30); await go(); at('02:15.400'); up(); await go();
  assert.deepEqual([count(), sent.includes('REPLY')], [1, false], 'then the CQ goes on');
  // a station that called as we finished comes before the next CQ
  await worked(); theirs(`${me} N0ZZD EN10`, '01:43.500'); r.dec(`${me} K9ZZB 73`, { timeMs: (12 * 3600 + 90) * 1000 }); await nap(30); await go();
  assert.deepEqual([count(), sent.filter((x) => x === 'REPLY').length], [0, 1], 'answered at once, and only once');

  // what ends it
  for (const [what, f] of Object.entries({
    halt: () => hub.haltAll(false),
    retune: () => st({ ...k9, dialHz: 14_285_000 }),
    swr: () => hub.stop(inst()),
    lock: () => hub.holdTx('the NanoVNA', 1000),
    'someone else clicked': () => hub.answerClick(inst(), { ...inst().decodes.at(-1)!, cq: true, toMe: false, message: 'CQ W5ZZC EM10', call: 'W5ZZC' }),
    'no page': () => { hub.pageAt = -Infinity; },
    'no helper': () => { hub.audio.at = null; },
    'stop cq': () => post('/api/wsjtx/stop-cq', {}),
  })) { await worked(); theirs(`${me} K9ZZB 73`); await f(); await go(); assert.equal(count(), 0, what); assert.equal(inst().run, undefined, what); hub.releaseTx(); }

  // given up: no answer to our report
  await worked(); inst().lastTx = { start: Date.parse('2026-12-08T12:00:45.200Z'), end: Date.parse('2026-12-08T12:00:58.100Z'), message: `K9ZZB ${me} -10` }; inst().wait = { dx: 'K9ZZB', since: 0, until: Date.parse('2026-12-08T12:01:31.000Z'), last: '', replied: false };
  at('01:30.000'); st(k9); up(); await go(); assert.equal(count(), 0); at('01:31.500'); up(); await go(); assert.equal(count(), 1);
  // transmit off in the middle of a contact for no reason of ours: somebody stopped it
  await worked(); inst().lastTx = { start: Date.parse('2026-12-08T12:00:45.200Z'), end: Date.parse('2026-12-08T12:00:58.100Z'), message: `K9ZZB ${me} -10` }; inst().wait = undefined;
  at('02:40.000'); st(k9); up(); await go(); assert.equal(count(), 0); assert.equal(inst().run, undefined);
  await worked(); at('01:45.200'); st({ ...k9, transmitting: true }); at('01:53.000'); st(k9); assert.equal(inst().run, undefined, 'Halt in WSJT-X');

  // the site: Call CQ starts it, other free text ends it, Stop CQ leaves a contact under way alone
  at('00:00.000'); st(); up(); await post('/api/wsjtx/freetext', { text: 'CQ N0C EN58', send: true }); assert.equal(inst().run?.text, 'CQ N0C EN58'); assert.ok(hub.json().instances[0]!.run);
  await post('/api/wsjtx/freetext', { text: 'TNX 73 GL', send: true }); assert.equal(inst().run, undefined);
  await worked(); hub.startRun(inst(), cq); inst().run!.asked = 'answer'; st({ ...k9, txEnabled: true }); sent.length = 0;
  assert.deepEqual(await post('/api/wsjtx/stop-cq', {}), { ok: true, contact: 'K9ZZB' }); assert.deepEqual(sent, []); assert.equal(inst().run, undefined);
  // asked for, but WSJT-X still shows the old message: that is a CQ to stop
  hub.startRun(inst(), cq); st({ ...k9, txEnabled: true }); await post('/api/wsjtx/stop-cq', {}); assert.ok(sent.includes('HALT(now)'));
});

// 2026-12-15: two stations answered his CQ in turn; our report to the second went unheard while a third called us, and
// the report went out again. His rule: pick the newest caller, and do not go back to the one left. 2027-01-02: only after
// two unheard reports, and the one left is answered when its R-report comes after all.
test('CQ run: a second report that went unheard gives way to the newest caller, and a new call of the one left is not gone back to', async (t) => {
  clean(t);
  const r = rig({ txEnabled: false }), { hub, st, sent, inst } = r;
  const cq = `CQ ${me} EM58`;
  const up = () => { hub.audioReport(0.5, true); hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); };
  const go = async () => { hub.cqTick(inst()); await nap(30); };
  /** CQ, K9ZZB answers with its grid, our report to it goes out and ends. */
  const reported = async () => {
    at('00:00.000'); st(); inst().addressed.clear(); inst().lastTx = undefined; inst().logged.splice(0); inst().answeredUtc = undefined; up();
    hub.startRun(inst(), cq);
    at('00:15.200'); st({ transmitting: true, txEnabled: true, txMessage: cq }); at('00:28.100'); st({ txEnabled: true, txMessage: cq });
    at('00:43.500'); r.dec(`${me} K9ZZB DM79`); await nap(500);
    at('00:45.200'); st({ dxCall: 'K9ZZB', transmitting: true, txEnabled: true, txMessage: `K9ZZB ${me} -10` });
    at('00:58.100'); st({ dxCall: 'K9ZZB', txEnabled: true, txMessage: `K9ZZB ${me} -10` });
    assert.equal(inst().run?.asked, 'answer');
    sent.length = 0;
  };
  const replies = () => sent.filter((x) => x === 'REPLY').length;

  /** One unheard report before: an earlier one in our turn before. */
  const second = () => { inst().sent!.splice(0, inst().sent!.length - 1, { ...inst().sent!.at(-1)!, at: '2026-12-08T12:00:15.200Z' }); for (const c of inst().addressed.values()) if (c.call === 'K9ZZB') c.at -= 30_000; };

  await reported();
  at('01:13.000'); r.dec(`${me} N0ZZD EN10`); at('01:13.400'); up(); await go();
  assert.equal(replies(), 0, 'the first report is sent again');
  assert.equal(inst().run?.dropped, undefined);

  await reported(); second();
  at('01:13.000'); r.dec(`${me} N0ZZD EN10`); up();
  at('01:11.000'); await go(); assert.equal(replies(), 0, 'not before their slot is decoded');
  at('01:13.400'); up(); await go();
  assert.ok(replies() >= 1, 'answered the newest caller before our slot');
  assert.match(inst().notice!.text, /K9ZZB did not answer your 2 reports and N0ZZD called you: switched to N0ZZD/);
  assert.deepEqual(inst().run?.dropped, ['K9ZZB']);
  // K9ZZB comes back during the contact with N0ZZD, or after it: not gone back to
  sent.length = 0; at('01:28.000'); r.dec(`${me} K9ZZB DM79`); await nap(500);
  assert.equal(replies(), 0, 'the station left behind is not answered again');

  // they did answer: the contact goes on
  await reported(); second();
  at('01:13.000'); r.dec(`${me} K9ZZB R-05`); r.dec(`${me} N0ZZD EN10`); await nap(500); sent.length = 0;
  at('01:13.400'); up(); await go();
  assert.doesNotMatch(inst().notice?.text ?? '', /switched to N0ZZD/);
  assert.equal(inst().run?.dropped, undefined);

  // nobody else called: the report goes again, as before
  await reported();
  at('01:13.400'); up(); await go();
  assert.equal(replies(), 0);
  // too late: our slot has begun
  await reported(); second();
  at('01:13.000'); r.dec(`${me} N0ZZD EN10`);
  at('01:15.100'); up(); await go();
  assert.equal(inst().run?.dropped, undefined, 'never once our transmission is due');
});

test('CQ run: transmit turned off by hand, a retune or a click ends it, whatever it was doing', async (t) => {
  clean(t);
  const cq = `CQ ${me} EM58`, rep = { dxCall: 'K9ZZB', txMessage: `K9ZZB ${me} -10` }, rr = { dxCall: 'K9ZZB', txMessage: `K9ZZB ${me} RR73` };
  const ms = (s: string) => (12 * 3600 + Number(s.slice(0, 2)) * 60 + Number(s.slice(3))) * 1000;
  const mk = async () => {
    const r = rig({ txEnabled: false }), { hub, st, sent, inst } = r;
    const up = () => { hub.audioReport(0.5, true); hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); };
    const go = async () => { hub.cqTick(inst()); await nap(30); };
    const hear = (s: string, m: string, period: string) => { at(s); up(); r.dec(m, { timeMs: ms(period) }); };
    at('00:00.000'); st(); up(); hub.startRun(inst(), cq);
    at('00:15.200'); st({ transmitting: true, txEnabled: true, txMessage: cq }); at('00:28.100'); st({ txEnabled: true, txMessage: cq }); sent.length = 0;
    /** K9ZZB answers and our report begins. */
    const report = async () => { hear('00:43.500', `${me} K9ZZB DM79`, '00:30'); await nap(450); at('00:45.200'); st({ ...rep, transmitting: true, txEnabled: true }); };
    /** And our RR73 is done. */
    const rr73 = async () => { await report(); at('00:58.100'); st({ ...rep, txEnabled: true }); hear('01:13.500', `${me} K9ZZB R-05`, '01:00'); await nap(30); at('01:15.200'); st({ ...rr, transmitting: true, txEnabled: true }); at('01:15.250'); st({ ...rr, transmitting: true }); };
    const did = () => [sent.filter((x) => x === 'REPLY').length, sent.filter((x) => x === String(T.FreeText)).length];
    return { ...r, up, go, hear, report, rr73, did };
  };

  // unticked while our report goes out: a caller later on is not answered, and no CQ comes
  let x = await mk(); await x.report(); at('00:50.000'); x.st({ ...rep, transmitting: true }); assert.equal(x.inst().run, undefined);
  at('00:58.100'); x.st(rep); x.sent.length = 0; x.hear('01:43.500', `${me} N0ZZD EN10`, '01:30'); await nap(450); await x.go(); assert.deepEqual(x.did(), [0, 0]);
  // the watchdog does the same
  x = await mk(); await x.report(); at('00:50.000'); x.st({ ...rep, transmitting: true, txWatchdog: true }); assert.equal(x.inst().run, undefined);
  // the server stopping after its one call does not; nor does WSJT-X as RR73 begins
  x = await mk(); await x.report(); at('00:58.100'); x.st({ ...rep, txEnabled: true }); at('00:58.300'); x.st(rep); assert.ok(x.inst().run);
  x = await mk(); await x.rr73(); assert.ok(x.inst().run);
  // unticked between the resume and the CQ, with the old RR73 still in the status
  at('01:28.100'); x.st(rr); x.hear('01:43.600', `${me} K9ZZB 73`, '01:30'); await x.go(); assert.deepEqual(x.did()[1], 1);
  at('01:44.000'); x.st({ ...rr, txEnabled: true }); at('01:44.500'); x.st(rr); assert.equal(x.inst().run, undefined);
  x.sent.length = 0; x.hear('01:44.800', `${me} N0ZZD EN10`, '01:30'); await nap(450); assert.deepEqual(x.did(), [0, 0]);

  // a lost status packet at the end of RR73 ends nothing, and the 73 brings the CQ back
  x = await mk(); await x.rr73(); at('01:41.800'); x.st({ ...rr, decoding: true }); assert.ok(x.inst().run); x.sent.length = 0;
  x.hear('01:43.600', `${me} K9ZZB 73`, '01:30'); at('01:43.700'); x.st(rr); await x.go(); assert.deepEqual(x.did(), [0, 1]);

  // a wait that ran out earlier is not this contact's
  x = await mk(); await x.report(); at('00:58.100'); x.st({ ...rep, txEnabled: true }); at('00:58.300'); x.st(rep); at('01:31.500'); x.st(rep); x.up(); await x.go(); assert.equal(x.did()[1], 1, 'given up');
  assert.equal(x.inst().wait, undefined);

  // Stop CQ stops whatever CQ goes out: WSJT-X's own after our RR73, or ours when it took no notice of the answer
  x = await mk(); await x.report(); at('00:58.100'); x.st({ ...rep, txEnabled: true }); at('01:15.200'); x.st({ transmitting: true, txEnabled: true, txMessage: cq }); x.sent.length = 0;
  assert.deepEqual(await x.hub.stopCq(x.inst()), { contact: null }); assert.ok(x.sent.includes('HALT(now)'));
  // a station double-clicked in WSJT-X: his own call, so no CQ after it
  x = await mk(); at('00:45.200'); x.st({ dxCall: 'W5ZZC', transmitting: true, txEnabled: true, txMessage: `W5ZZC ${me} EM58` }); assert.equal(x.inst().run, undefined);

  // the dial moved by hand while CQ is called: the CQ stops too
  x = await mk(); at('00:33.000'); x.st({ txEnabled: true, txMessage: cq, dialHz: 14_080_000 }); await x.go(); assert.ok(x.sent.includes('HALT(now)')); assert.equal(x.inst().run, undefined);
  // and Enable Tx asked for just before a stop is not pressed after it
  x = await mk(); await x.rr73(); at('01:28.100'); x.st(rr); x.hear('01:43.600', `${me} K9ZZB 73`, '01:30'); await x.go(); x.hub.dropPlans(x.inst()); at('01:43.900'); x.st({ ...rr, dialHz: 7_074_000 });
  assert.equal(x.hub.audioReport(0.5, true).enableTx, undefined);
});

test('CQ run: after a stop nobody is answered, however lately something was clicked', async (t) => {
  clean(t);
  const cq = `CQ ${me} EM58`, rep = { dxCall: 'K9ZZB', txMessage: `K9ZZB ${me} -10` }, rr = { dxCall: 'K9ZZB', txMessage: `K9ZZB ${me} RR73` };
  const ms = (s: string) => (12 * 3600 + Number(s.slice(0, 2)) * 60 + Number(s.slice(3))) * 1000;
  const mk = async () => {
    const r = rig({ txEnabled: false }), { hub, st, sent, inst } = r;
    const hear = async (s: string, m: string, period: string) => { at(s); hub.audioReport(0.5, true); hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); r.dec(m, { timeMs: ms(period) }); await nap(450); };
    at('00:00.000'); st(); hub.audioReport(0.5, true); hub.clicked(inst()); hub.startRun(inst(), cq);
    at('00:15.200'); st({ transmitting: true, txEnabled: true, txMessage: cq });
    const report = async () => { at('00:28.100'); st({ txEnabled: true, txMessage: cq }); await hear('00:43.500', `${me} K9ZZB DM79`, '00:30'); at('00:45.200'); st({ ...rep, transmitting: true, txEnabled: true }); };
    const rr73 = async () => { await report(); at('00:58.100'); st({ ...rep, txEnabled: true }); at('00:58.300'); st(rep); await hear('01:13.500', `${me} K9ZZB R-05`, '01:00'); at('01:15.200'); st({ ...rr, transmitting: true }); };
    return { ...r, hear, report, rr73, keyed: () => sent.filter((x) => x === 'REPLY' || x === String(T.FreeText)).length };
  };
  for (const [what, f] of Object.entries<(x: Awaited<ReturnType<typeof mk>>) => unknown>({
    unticked: (x) => { at('00:28.100'); x.st({ txEnabled: true, txMessage: cq }); at('00:30.000'); x.st({ txMessage: cq }); },
    'Halt in WSJT-X': (x) => { at('00:20.000'); x.st({ txMessage: cq }); },
    'SWR stop': async (x) => { at('00:20.000'); await x.hub.stop(x.inst()); x.st({ txMessage: cq }); },
    'Stop CQ': async (x) => { at('00:20.000'); await x.hub.stopCq(x.inst()); x.st({ txMessage: cq }); },
  })) { const x = await mk(); await f(x); x.sent.length = 0; await x.hear('00:43.500', `${me} K9ZZB DM79`, '00:30'); assert.equal(x.keyed(), 0, what); }
  // in the middle of the contact: their answer is not taken up either
  let x = await mk(); await x.report(); at('00:50.000'); x.st(rep); x.sent.length = 0; await x.hear('01:13.500', `${me} K9ZZB R-05`, '01:00'); assert.equal(x.keyed(), 0);
  x = await mk(); await x.rr73(); at('01:20.000'); x.st(rr); x.sent.length = 0; await x.hear('02:13.500', `${me} N0ZZD EN10`, '02:00'); assert.equal(x.keyed(), 0, 'our RR73 cut short');
  x = await mk(); await x.rr73(); await x.hub.stopCq(x.inst()); at('01:28.100'); x.st(rr); x.sent.length = 0; await x.hear('02:13.500', `${me} N0ZZD EN10`, '02:00'); assert.equal(x.keyed(), 0, 'Stop CQ in the contact');
  // nor is our RR73 repeated when they ask for it again
  x = await mk(); await x.rr73(); at('01:28.100'); x.st(rr); await x.hub.stopCq(x.inst()); x.sent.length = 0; await x.hear('01:43.500', `${me} K9ZZB R-05`, '01:30'); assert.equal(x.keyed(), 0);
  // the transmit lock: not the one that was being waited for either
  x = await mk(); await x.report(); at('00:58.100'); x.st({ ...rep, txEnabled: true }); at('00:58.300'); x.st(rep); x.hub.holdTx('the NanoVNA', 60_000); x.sent.length = 0; await x.hear('01:13.500', `${me} K9ZZB R-05`, '01:00'); assert.equal(x.keyed(), 0, 'transmit lock');
  // and the next click starts over
  x = await mk(); at('00:20.000'); x.st({ txMessage: cq }); at('00:25.000'); x.hub.clicked(x.inst()); x.sent.length = 0; await x.hear('00:43.500', `${me} K9ZZB DM79`, '00:30'); assert.equal(x.keyed(), 1);
  // WSJT-X sends RR73 again by itself while the next CQ waits: Enable Tx going off then is no stop
  x = await mk(); await x.rr73(); at('01:28.100'); x.st(rr); x.inst().run!.asked = 'cq'; x.inst().run!.askedAt = Date.parse(process.env.W1GIV_FAKE_NOW!); at('01:59.000'); x.st({ ...rr, txEnabled: true });
  x.inst().addressed.set('K9ZZB|20M', { call: 'K9ZZB', band: '20M', at: Date.parse('2026-12-08T12:02:13.500Z'), utc: '120200', snr: -10, message: `${me} K9ZZB R-05` }); at('02:15.200'); x.st(rr); assert.ok(x.inst().run);
});

test('a band reported as WSJT-X starts, or the radio comes back, is no band change: nothing may key', (t) => {
  clean(t);
  const { hub, st } = rig(), heard: string[] = [];
  hub.bandListeners.push((_i, band) => { heard.push(band); });
  at('00:00.000'); st({ dialHz: 7_074_000 });
  at('00:05.000'); st({ dialHz: 14_074_000 });
  assert.deepEqual(heard, []);
  at('01:10.000'); st({ dialHz: 7_074_000 });
  assert.deepEqual(heard, ['40M'], 'a minute on it is');
  at('02:30.000'); st({ dialHz: 0 }); at('02:40.000'); st({ dialHz: 7_074_000 }); at('02:45.000'); st({ dialHz: 14_074_000 });
  assert.deepEqual(heard, ['40M']);
});

test('a scan or other job moving the dial is no band change: not while it has the rig, nor in the minute after', async (t) => {
  clean(t);
  const { hub, st } = rig(), heard: string[] = [];
  const { acquireRig, activate, saveRig } = await import('../src/features/rigs/index.ts');
  const log = (hub as unknown as { log: Log }).log;
  const r = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1' }); activate(log, r.id);
  hub.bandListeners.push((_i, band) => { heard.push(band); });
  at('00:00.000'); st({ dialHz: 14_074_000 });
  at('01:10.000');
  const release = acquireRig(log, r.id, 'the noise scan');
  assert.equal(hub.heldReason(), 'the noise scan is using the radio');
  st({ dialHz: 3_600_000 }); st({ dialHz: 21_000_000 });
  assert.deepEqual(heard, []);
  release();
  at('01:20.000'); st({ dialHz: 14_074_000 });
  assert.deepEqual(heard, [], 'the dial coming back after the scan');
  at('02:30.000'); st({ dialHz: 7_074_000 });
  assert.deepEqual(heard, ['40M'], 'a real change a minute later is one');
  // WSJT-X reporting the dial back late (it saw the scanned band during the scan): still no band change
  const r2 = acquireRig(log, r.id, 'the noise scan');
  at('03:00.000'); st({ dialHz: 21_000_000 }); r2();
  at('05:00.000'); st({ dialHz: 7_074_000 });
  assert.deepEqual(heard, ['40M'], 'back to the band it was on, minutes later');
  at('06:30.000'); st({ dialHz: 14_074_000 });
  assert.deepEqual(heard, ['40M', '20M']);
  // the dial back on the old band while the job still runs: forgotten, so a later return to it is a band change again
  const r3 = acquireRig(log, r.id, 'the noise scan');
  at('08:00.000'); st({ dialHz: 3_600_000 }); st({ dialHz: 14_074_000 }); r3();
  at('09:30.000'); st({ dialHz: 7_074_000 });
  at('10:40.000'); st({ dialHz: 14_074_000 });
  assert.deepEqual(heard, ['40M', '20M', '40M', '20M']);
  // the tuner stays on the band: a real change just after it is auto-tuned as usual
  acquireRig(log, r.id, 'the tuner')();
  at('10:50.000'); st({ dialHz: 10_136_000 });
  assert.deepEqual(heard, ['40M', '20M', '40M', '20M', '30M']);
});

// Legal audit 2026-12-16: calling CQ again is automatic control, lawful only with the operator at the control point.
// A CQ already enabled when nobody has used a page for 10 minutes (or none is visible) is halted, and the run ends.
test('CQ run: a CQ under way is halted when nobody is at a page any more', async (t) => {
  clean(t);
  const r = rig({ txEnabled: false }), { hub, st, sent, inst } = r;
  const cq = `CQ ${me} EM58`;
  at('00:00.000'); st(); hub.audioReport(0.5, true); hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!);
  hub.startRun(inst(), cq);
  at('00:15.200'); st({ transmitting: true, txEnabled: true, txMessage: cq }); sent.length = 0;
  at('00:20.000'); hub.cqTick(inst()); await nap(30);
  assert.ok(inst().run, 'someone was there 20 s ago: the run goes on');
  assert.ok(!sent.some((x) => x.startsWith('HALT')));
  at('02:40.000'); hub.cqTick(inst()); await nap(30);
  assert.equal(inst().run, undefined, 'no page for 160 s: the run ends');
  assert.ok(sent.some((x) => x.startsWith('HALT')), 'and the CQ is halted');
});

test('wsjtx: Start WSJT-X needs the station app and is refused while WSJT-X is heard', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const hub = hubFor(log, cfg);
  hub.instances.clear(); hub.audio.at = null;
  const route = wsjtx.routes!.find((x) => x.path === '/api/wsjtx/start')!;
  const call = () => route.handle({ log, cfg, body: async () => ({}) } as never) as Promise<{ status?: number; ok?: boolean; error?: string }>;
  assert.equal((await call()).status, 422, 'no station app');
  hub.audio.at = new Date().toISOString();
  hub.instances.set('WSJT-X', { id: 'WSJT-X', lastSeen: new Date().toISOString(), status: { transmitting: false, txEnabled: false } } as never);
  assert.equal((await call()).status, 422, 'heard just now: nothing to start');
  hub.instances.set('WSJT-X', { id: 'WSJT-X', lastSeen: new Date(Date.now() - 120_000).toISOString(), status: { transmitting: false, txEnabled: false } } as never);
  assert.equal((await call()).ok, true, 'not heard for 2 min: asked');
  hub.instances.clear();
  assert.equal((await call()).ok, true, 'gone from the list: asked');
});

test('wsjtx: Restart radio is refused while WSJT-X transmits or has Enable Tx on', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const hub = hubFor(log, cfg);
  hub.audio.at = new Date().toISOString();   // the station helper is there
  const route = wsjtx.routes!.find((x) => x.path === '/api/wsjtx/restart-rig')!;
  const call = () => route.handle({ log, cfg, body: async () => ({}) } as never) as Promise<{ status?: number; ok?: boolean }>;
  hub.instances.set('WSJT-X', { id: 'WSJT-X', lastSeen: new Date().toISOString(), status: { transmitting: true, txEnabled: true } } as never);
  assert.equal((await call()).status, 422, 'transmitting');
  hub.instances.set('WSJT-X', { id: 'WSJT-X', lastSeen: new Date().toISOString(), status: { transmitting: false, txEnabled: true } } as never);
  assert.equal((await call()).status, 422, 'Enable Tx on');
  hub.instances.set('WSJT-X', { id: 'WSJT-X', lastSeen: new Date().toISOString(), status: { transmitting: false, txEnabled: false } } as never);
  assert.equal((await call()).ok, true, 'quiet: restarted');
});

/** A second program on another computer that says it is WSJT-X. */
const forged = (hub: Hub, port = 6000) => (id: string, o: Partial<WStatus> = {}) => hub.handle(encode.status(id, { ...status, decoding: false, ...o }), { address: '192.168.1.77', port });

test('two computers that both say they are WSJT-X: Enable Tx is not pressed, a band change tells nobody, the operator is told', (t) => {
  clean(t);
  const { hub, st, inst } = rig();
  at('00:00.000'); st();
  const bands: string[] = [];
  hub.bandListeners.push((_i, band) => { bands.push(band); });
  const press = () => { hub.markSiteCq(inst(), 'CQ TEST'); hub.requestEnableTx(); return hub.audioReport(50).enableTx; };
  assert.equal(press(), true, 'one WSJT-X: pressed');
  const fake = forged(hub);
  at('02:00.000'); st(); fake('evil', { dialHz: 14_074_000 });
  assert.equal(hub.crowded(), true);
  assert.match(hub.json().instances[0]!.notices.at(-1)!.text, /192\.168\.1\.77/);
  assert.equal(press(), undefined, 'two: not pressed');
  at('03:30.000'); st(); fake('evil', { dialHz: 7_074_000 });
  assert.deepEqual(bands, []);
  at('05:00.000'); st();
  assert.equal(hub.crowded(), false, 'the other one went quiet');
  assert.equal(press(), true);
  // both named one by one: the operator says both are his
  at('06:00.000'); st(); fake('evil', { dialHz: 7_074_000 });
  assert.equal(hub.crowded(), true);
  process.env.W1GIV_WSJTX_ALLOW = '127.0.0.1, 192.168.1.77/32';
  try { assert.equal(hub.crowded(), false); } finally { delete process.env.W1GIV_WSJTX_ALLOW; }
});

test('their answer after our last call is not replied to when nobody has clicked and no page is open', (t) => {
  clean(t);
  const { sent, st, dec, hub } = rig({ dxCall: 'K1ABC', txEnabled: true, txMessage: `K1ABC ${me} EM58` });
  at('00:00.100'); st({ transmitting: true }); at('00:12.740'); st({ transmitting: false }); st({ txEnabled: false });
  at('00:30.250'); dec(`${me} K1ABC -24`);
  assert.deepEqual(sent, ['halt(auto-only)']);
  assert.match(hub.json().instances[0]!.notice!.text, /nobody is at a W1GIV page/);
});

test('Halt also goes to the port before a forged packet, and to a WSJT-X somebody else said goodbye for', async (t) => {
  clean(t);
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg), to: string[] = [];
  Object.assign(hub, { sock: { send: (b: Buffer, port: number, address: string, f: (e?: Error) => void) => { if (b.readUInt32BE(8) === T.HaltTx) to.push(`${address}:${port}`); f(); } } });
  const pc = { address: '127.0.0.1', port: 50000 }, other = { address: '127.0.0.1', port: 6666 };
  at('00:00.000');
  hub.handle(encode.status('WSJT-X', { ...status, decoding: false }), pc);
  hub.handle(encode.heartbeat('WSJT-X'), other);
  await hub.haltAll(false);
  assert.deepEqual([...new Set(to)].sort(), ['127.0.0.1:50000', '127.0.0.1:6666']);
  to.length = 0;
  hub.handle(encode.status('WSJT-X', { ...status, decoding: false }), pc);
  hub.handle(Buffer.concat([Buffer.from('adbccbda0000000200000006', 'hex'), Buffer.from([0, 0, 0, 6]), Buffer.from('WSJT-X')]), other); // Close
  assert.equal(hub.instances.size, 0);
  await hub.haltAll(false);
  assert.ok(to.includes('127.0.0.1:6666'), 'the last port');
  assert.ok(to.includes('127.0.0.1:50000'), 'and the one before it');
});

test('a flood of contacts or decodes does not fill the log, and junk decodes are not taken', (t) => {
  clean(t);
  const { hub, st, dec, log, from } = rig();
  at('00:00.000'); st();
  const rec = (i: number) => `<CALL:6>K1A${String(i).padStart(3, '0')}<MODE:3>FT8<BAND:3>20m<QSO_DATE:8>20261208<TIME_ON:6>120000<EOR>`;
  const n = (q: string) => (log.db.prepare(q).get() as { n: number }).n;
  const all = () => n('SELECT COUNT(*) AS n FROM qsos') + n('SELECT COUNT(*) AS n FROM wsjtx_pending');
  hub.handle(encode.adif('WSJT-X', Array.from({ length: 100 }, (_, i) => rec(i)).join('')), from);
  assert.equal(all(), 10, 'ten of one packet at most');
  for (let i = 100; i < 300; i++) hub.handle(encode.adif('WSJT-X', rec(i)), from);
  assert.equal(all(), 60, 'sixty in a minute');
  assert.ok(hub.json().instances[0]!.notices.some((x) => /Too many contacts/.test(x.text)), 'and it says so');
  hub.handle(encode.adif('WSJT-X', '<BAND:3>20m<EOR>'), from);
  at('01:10.000'); hub.handle(encode.adif('WSJT-X', rec(999)), from);
  assert.equal(all(), 61, 'the next minute takes them again');
  dec('X'.repeat(101)); dec('CQ K1ABC FN42', { mode: 'M'.repeat(17) });
  assert.equal(hub.json().instances[0]!.decodes.length, 0);
  for (let i = 0; i < 1600; i++) dec(`CQ K1ABC FN42 ${i}`);
  flush(log);
  assert.equal(n('SELECT COUNT(*) AS n FROM digital_messages'), 1500);
});
