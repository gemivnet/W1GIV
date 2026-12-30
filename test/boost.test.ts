// Power boost for a repeated report (src/features/boost.ts): a fake radio, WSJT-X statuses and decodes; nothing keys.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { encode, Hub, type Instance, type WStatus } from '../src/features/wsjtx.ts';
import { Boost, boostTo, type BoostIo } from '../src/features/boost.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const me = stations.find((s) => !s.archive)!;
const base: WStatus = {
  dialHz: 14_074_000, mode: 'FT8', dxCall: 'K1ABC', report: '', txMode: 'FT8', txEnabled: true, transmitting: false, decoding: false, rxDf: 900, txDf: 900,
  deCall: me.callsign, deGrid: me.grid.slice(0, 4), dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: 'Default', txMessage: '',
};
const at = (s: string) => { process.env.W1GIV_FAKE_NOW = `2026-06-14T12:${s}Z`; };
const from = { address: '127.0.0.1', port: 50001 };

function setup(o: { watts?: number; dialHz?: number; log?: Log } = {}) {
  const log = o.log ?? new Log(':memory:', stations);
  applySchemas(log);
  const hub = new Hub(log, { stations } as Config);
  const replies: number[] = [];
  (hub as unknown as { send: () => Promise<void> }).send = async () => { replies.push(radio.watts); };
  const radio = { watts: o.watts ?? 29, ptt: false, hz: o.dialHz ?? 14_074_000, sets: [] as number[], busy: false, online: true };
  const io: BoostIo = {
    rig: () => 1, busy: () => radio.busy,
    read: async () => ({ online: radio.online, hz: radio.hz, band: radio.hz < 4e6 ? '80M' : '20M', ptt: radio.ptt, watts: radio.watts, level: radio.watts / 100 }),
    set: async (_r, w) => { if (radio.ptt) throw new Error('transmitting'); radio.watts = w; radio.sets.push(w); },
    wattsAt: (_r, l) => Math.round(l * 1000) / 10,
  };
  const b = new Boost(log, hub, io);
  hub.boost = b;
  const st = (x: Partial<WStatus> = {}) => hub.handle(encode.status('X', { ...base, dialHz: radio.hz, ...x }), from);
  const dec = (message: string) => {
    const ms = Date.parse(process.env.W1GIV_FAKE_NOW!) % 86400_000;
    hub.handle(encode.decode('X', { isNew: true, timeMs: Math.floor(ms / 15000) * 15000, snr: -12, dt: 0.1, df: 900, mode: '~', message, lowConfidence: false, offAir: false }), from);
  };
  const inst = () => hub.instances.get('X') as Instance;
  /** Our R-report goes out at 12:00:00 and ends. */
  const report = (msg = `K1ABC ${me.callsign} R-11`) => { at('00:00.100'); st(); st({ transmitting: true, txMessage: msg }); at('00:12.700'); st({ txMessage: msg }); };
  return { log, hub, b, radio, st, dec, inst, report, replies };
}
const clean = (t: { after: (f: () => void) => void }, b: Boost) => t.after(() => { delete process.env.W1GIV_FAKE_NOW; b.stop(); });

test('boost: doubles, up to 50 W, and only when it helps', () => {
  assert.deepEqual([5, 14, 20, 29, 45, 50, 100].map(boostTo), [10, 28, 40, 50, null, null, null]);
});

test('boost: their report again, or silence, raises the power; it goes back when the contact ends', async (t) => {
  const { b, radio, dec, inst, report, st, hub } = setup(); clean(t, b);
  report(); at('00:27.500'); dec(`${me.callsign} K1ABC -11`); at('00:29.100');
  assert.equal(await b.raise(inst()), true);
  assert.deepEqual(radio.sets, [50]);
  assert.match(inst().notice!.text, /K1ABC has not copied your report: power up from 29 to 50 W/);
  assert.deepEqual(hub.json().boost!.active, { call: 'K1ABC', from: 29, to: 50 });
  st({ transmitting: true, txMessage: `K1ABC ${me.callsign} R-11` }); await b.tick();
  assert.deepEqual(radio.sets, [50], 'stays up for the repeat');
  at('00:42.700'); st({ txEnabled: false, dxCall: 'W9XYZ' }); await b.tick();
  assert.deepEqual(radio.sets, [50, 29]);
  assert.equal(b.active, null);
  const two = setup(); t.after(() => two.b.stop()); // nothing heard at all
  two.report(); at('00:29.100');
  assert.equal(await two.b.raise(two.inst()), true);
});

test('boost: nothing when they copied it, on 80 m, with it off, on a first call, with high SWR or Enable Tx off', async (t) => {
  const none = async (f: (s: ReturnType<typeof setup>) => void, o = {}) => { const s = setup(o); clean(t, s.b); f(s); at('00:29.100'); assert.equal(await s.b.raise(s.inst()), false); assert.deepEqual(s.radio.sets, []); };
  await none((s) => { s.report(); at('00:27.500'); s.dec(`${me.callsign} K1ABC RR73`); });
  await none((s) => { s.report(`K1ABC ${me.callsign} -11`); at('00:27.500'); s.dec(`${me.callsign} K1ABC R-05`); });
  await none((s) => s.report(), { dialHz: 3_573_000 });
  await none((s) => { s.report(); s.log.setState('wsjtx.boost', '0'); });
  await none((s) => s.report(`K1ABC ${me.callsign} EM58`));
  await none((s) => { s.report(); s.inst().meter = { at: '', swr: 2.4, peakSwr: 2.4, fwd: 20, alc: 0, band: '20M' }; });
  await none((s) => { s.report(); s.st({ txEnabled: false }); });
  await none((s) => s.report(), { watts: 50 });
  await none((s) => { s.report(); s.radio.busy = true; });
  await none((s) => { s.report(); s.b.operatorSet(); });
});

test('boost: Halt puts it back, waiting for the transmission to end; the operator\'s own setting stands', async (t) => {
  const { b, radio, inst, report, hub } = setup(); clean(t, b);
  report(); at('00:29.100'); await b.raise(inst());
  radio.ptt = true; await hub.haltAll(false); await b.tick();
  assert.deepEqual(radio.sets, [50]);
  radio.ptt = false; await b.tick();
  assert.deepEqual(radio.sets, [50, 29]);
  const two = setup(); t.after(() => two.b.stop());
  two.report(); at('00:29.100'); await two.b.raise(two.inst());
  two.radio.watts = 40; two.b.operatorSet(); await two.b.tick();
  assert.deepEqual(two.radio.sets, [50]);
  const knob = setup(); t.after(() => knob.b.stop()); // turned at the radio
  knob.report(); at('00:29.100'); await knob.b.raise(knob.inst());
  knob.radio.watts = 15; knob.b.active!.end = true; await knob.b.tick();
  assert.deepEqual(knob.radio.sets, [50]); assert.equal(knob.b.active, null);
});

test('boost: a server restart still puts the power back; a radio out of reach is tried again', async (t) => {
  const { b, log, inst, report } = setup(); clean(t, b);
  report(); at('00:29.100'); await b.raise(inst());
  const two = setup({ log, watts: 50 }); t.after(() => two.b.stop());
  two.radio.online = false; await two.b.tick();
  assert.deepEqual(two.radio.sets, []);
  two.radio.online = true; await two.b.tick();
  assert.deepEqual(two.radio.sets, [29]); assert.equal(log.getState('wsjtx.boosted'), '');
});

test('boost: when the server sends the repeat itself, the power is up first', async (t) => {
  const { hub, b, radio, dec, report, st, inst, replies } = setup(); clean(t, b);
  hub.pageAt = Date.parse('2026-06-14T12:00:00Z'); // somebody is at the page, else it does not reply by itself
  report(); inst().wait = { dx: 'K1ABC', since: 0, until: Date.parse('2026-06-14T12:02:00Z'), last: `K1ABC ${me.callsign} R-11`, replied: false };
  st({ txEnabled: false }); replies.length = 0;
  at('00:28.000'); dec(`${me.callsign} K1ABC -11`);
  for (let n = 0; n < 5; n++) await new Promise((r) => setImmediate(r));
  assert.deepEqual(radio.sets, [50]);
  assert.deepEqual(replies, [50], 'one Reply, sent at the raised power');
});

test('boost: the feature starts with the server, and the page can switch it off', async (t) => {
  const { boost } = await import('../src/features/boost.ts');
  const { hubFor } = await import('../src/features/wsjtx.ts');
  const log = new Log(':memory:', stations); applySchemas(log);
  const cfg = { stations } as Config;
  const stop = boost.start!(cfg, log) as () => void; t.after(stop);
  assert.deepEqual(hubFor(log, cfg).json().boost, { on: true, active: null });
  const h = boost.routes![0]!.handle as (c: unknown) => Promise<unknown>;
  assert.deepEqual(await h({ log, body: async () => ({ on: false }) }), { on: false });
  assert.equal(hubFor(log, cfg).json().boost!.on, false);
});

test('boost: a report that started late, so only part of it went out, is no reason for more power', async (t) => {
  const { b, st, radio, inst } = setup();
  clean(t, b);
  const msg = `K1ABC ${me.callsign} -11`;
  at('00:08.300'); st(); st({ transmitting: true, txMessage: msg }); at('00:13.700'); st({ txMessage: msg });
  at('00:29.100'); assert.equal(await b.raise(inst()), false);
  assert.deepEqual(radio.sets, []);
});
