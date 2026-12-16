// The station app's CI-V bus (station/src/civ.ts) on a simulated bus: no radio, no serial port. The fake behaves like
// a CT-17's one wire: every frame written comes back as an echo, then the radio whose address it names answers (FB, FA
// or data). Radios with invented state; nothing here is anyone's real setup.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { connect } from 'node:net';
import {
  CIV_MODELS, CivBus, CivError, CivRadio, civFrames, civReplyIn, fromBcdBe, fromBcdLe, handleLine, serveRadio, smeterDb, toBcdBe, toBcdLe,
} from '../station/src/civ.js';
import { CIV_MODEL_NAMES, configProblem } from '../src/features/station.js';

class FakeRadio {
  freq = 145_000_000; mode = 0x05; mem: number | null = null; memories = new Map<number, [number, number]>(); seen: Buffer[] = [];
  constructor(readonly address: number, readonly freqBytes = 5, readonly smeter: number | null = null, readonly maxMem = 99, readonly vfoCmd = [0x07]) {}
  answer(body: Buffer): Buffer {
    this.seen.push(body);
    const c = body[0], d = body.subarray(1);
    if (c === 0x03 && !d.length) return Buffer.concat([Buffer.from([0x03]), toBcdLe(this.freq, this.freqBytes)]);
    if (c === 0x05) { this.freq = fromBcdLe(d); return Buffer.from([0xfb]); }
    if (c === 0x04 && !d.length) return Buffer.from([0x04, this.mode, 0x01]);
    if (c === 0x06) { this.mode = d[0]!; return Buffer.from([0xfb]); }
    if (c === 0x07) return Buffer.from([body.equals(Buffer.from(this.vfoCmd)) ? 0xfb : 0xfa]);
    if (c === 0x08) { const ch = fromBcdBe(d); if (ch > this.maxMem) return Buffer.from([0xfa]); this.mem = ch; return Buffer.from([0xfb]); }
    if (c === 0x09) { this.memories.set(this.mem!, [this.freq, this.mode]); return Buffer.from([0xfb]); }
    if (c === 0x0a) { const m = this.memories.get(this.mem!); if (!m) return Buffer.from([0xfa]); [this.freq, this.mode] = m; return Buffer.from([0xfb]); }
    if (c === 0x15 && d.length === 1 && d[0] === 0x02 && this.smeter !== null) return Buffer.concat([Buffer.from([0x15, 0x02]), toBcdBe(this.smeter, 2)]);
    return Buffer.from([0xfa]);
  }
}

/** The serial port stand-in: what a write would read back on a CT-17 (the echo, then the addressed radio's answer). */
function fakeBus(radios: FakeRadio[], o: { collideFirst?: number; chatter?: boolean; noEcho?: boolean; down?: () => boolean } = {}) {
  const writes: Buffer[] = [];
  let collide = o.collideFirst ?? 0, closes = 0;
  const xfer = async (frame: Buffer, _waitMs: number, until: Buffer): Promise<Buffer> => {
    if (o.down?.()) throw new Error('could not open port COM9');
    writes.push(frame);
    if (o.noEcho) return Buffer.alloc(0);
    if (collide > 0) { collide--; return Buffer.concat([frame.subarray(0, 5), Buffer.from([0xfc, 0xfc, 0xfc, 0xfd])]); }
    const parts = [frame];
    if (o.chatter) parts.push(Buffer.concat([Buffer.from([0xfe, 0xfe, 0x00, 0x14, 0x00]), toBcdLe(432_100_000, 5), Buffer.from([0xfd])]));
    const r = radios.find((x) => x.address === frame[2]);
    if (r) parts.push(Buffer.concat([Buffer.from([0xfe, 0xfe, 0xe0, frame[2]!]), r.answer(frame.subarray(4, frame.length - 1)), Buffer.from([0xfd])]));
    const out = Buffer.concat(parts);
    assert.equal(civReplyIn(out, until), !!r, 'the transfer stops early exactly when the answer is in');
    return out;
  };
  const bus = new CivBus(xfer, async () => { closes++; }, 300, 2, () => 0);
  return { bus, writes, closes: () => closes };
}

test('CI-V: BCD both ways and the S-meter scale', () => {
  assert.deepEqual([...toBcdLe(14_074_000, 5)], [0x00, 0x40, 0x07, 0x14, 0x00]);
  assert.equal(fromBcdLe(Buffer.from([0x00, 0x40, 0x07, 0x14, 0x00])), 14_074_000);
  assert.deepEqual([...toBcdLe(1_296_100_000, 5)], [0x00, 0x00, 0x10, 0x96, 0x12]);
  assert.deepEqual([...toBcdBe(123, 2)], [0x01, 0x23]);
  assert.throws(() => toBcdLe(1_296_100_000, 4), RangeError);
  assert.throws(() => fromBcdLe(Buffer.from([0x1a])), RangeError);
  assert.equal(smeterDb(0), -54); assert.equal(smeterDb(120), 0); assert.equal(smeterDb(241), 60);
});

test('CI-V: frames are cut out of the bytes read, extra preambles dropped, FC is a collision', () => {
  const f = civFrames(Buffer.from([0x00, 0xfe, 0xfe, 0xfe, 0xe0, 0x34, 0xfb, 0xfd, 0xfe, 0xfe, 0x34, 0xe0, 0xfc, 0xfd, 0xfe, 0xfe]));
  assert.equal(f.length, 2);
  assert.deepEqual([...(f[0] as Buffer)], [0xfe, 0xfe, 0xe0, 0x34, 0xfb, 0xfd]);
  assert.equal(f[1], 'collision');
});

test('CI-V: each radio answers only its own address', async () => {
  const a = new FakeRadio(0x34, 5, 150), b = new FakeRadio(0x10);
  b.freq = 144_200_000;
  const { bus } = fakeBus([a, b]);
  const r7100 = new CivRadio(bus, 'IC-R7100'), r275 = new CivRadio(bus, 'IC-275');
  assert.equal(await r7100.getFreq(), 145_000_000);
  assert.equal(await r275.getFreq(), 144_200_000);
  await r7100.setFreq(1_296_100_000);
  assert.equal(a.freq, 1_296_100_000);
  assert.equal(b.freq, 144_200_000);
  assert.equal(r7100.state.answering, true);
});

test('CI-V: the IC-735 uses four-byte frequencies', async () => {
  const r = new FakeRadio(0x04, 4);
  r.freq = 7_074_000;
  const { bus, writes } = fakeBus([r]);
  const x = new CivRadio(bus, 'IC-735');
  assert.equal(await x.getFreq(), 7_074_000);
  await x.setFreq(14_074_000);
  assert.deepEqual([...writes.at(-1)!], [0xfe, 0xfe, 0x04, 0xe0, 0x05, 0x00, 0x40, 0x07, 0x14, 0xfd]);
});

test('CI-V: no answer is an error after the retries, and no echo says the interface is the problem', async () => {
  const { bus, writes } = fakeBus([]);
  const r = new CivRadio(bus, 'IC-475');
  await assert.rejects(r.getFreq(), (e: CivError) => e.code === -5 && /14h: no answer$/.test(e.message));
  assert.equal(writes.length, 3);
  assert.equal(r.state.answering, false);
  const dead = fakeBus([new FakeRadio(0x34)], { noEcho: true });
  await assert.rejects(new CivRadio(dead.bus, 'IC-R7100').getFreq(), /no echo from the CI-V interface/);
});

test('CI-V: a collision is sent again; another radio talking at the same time is ignored', async () => {
  const c = fakeBus([new FakeRadio(0x34)], { collideFirst: 1 });
  assert.equal(await new CivRadio(c.bus, 'IC-R7100').getFreq(), 145_000_000);
  assert.equal(c.writes.length, 2);
  const t = fakeBus([new FakeRadio(0x34)], { chatter: true });
  assert.equal(await new CivRadio(t.bus, 'IC-R7100').getFreq(), 145_000_000);
});

test('CI-V: a refusal is RPRT -9, and still counts as the radio answering', async () => {
  const { bus } = fakeBus([new FakeRadio(0x34, 5, null, 99)]);
  const r = new CivRadio(bus, 'IC-R7100');
  assert.match((await handleLine(r, '+E 500'))!, /RPRT -9\n$/);
  assert.equal(r.state.answering, true);
});

test('CI-V: VFO mode falls back to 07 00', async () => {
  const f = new FakeRadio(0x34, 5, null, 99, [0x07, 0x00]);
  const { bus } = fakeBus([f]);
  assert.match((await handleLine(new CivRadio(bus, 'IC-R7100'), '+V VFOA'))!, /RPRT 0\n$/);
  assert.deepEqual([...f.seen.at(-1)!], [0x07, 0x00]);
});

test('CI-V rigctld: the replies W1GIV parses (src/features/rigs/rigctld.ts)', async () => {
  const f = new FakeRadio(0x34, 5, 120);
  const { bus } = fakeBus([f, new FakeRadio(0x10)]);
  const r = new CivRadio(bus, 'IC-R7100');
  const h = (l: string) => handleLine(r, l);
  assert.equal(await h('+f'), 'get_freq:\nFrequency: 145000000\nRPRT 0\n');
  assert.equal(await h('+F 162550000'), 'set_freq: 162550000\nRPRT 0\n');
  assert.equal(f.freq, 162_550_000);
  assert.equal(await h('+M AM 0'), 'set_mode: AM 0\nRPRT 0\n');
  assert.equal(await h('+m'), 'get_mode:\nMode: AM\nPassband: 0\nRPRT 0\n');
  assert.equal(await h('+l STRENGTH'), 'get_level: STRENGTH\n0\nRPRT 0\n');
  assert.equal(await h('+t'), 'get_ptt:\nPTT: 0\nRPRT 0\n');
  assert.equal(await h('+l RFPOWER'), 'l:\nRPRT -11\n');
  assert.equal(await h('+M DIGI 0'), 'M:\nRPRT -1\n');
  assert.equal(await h('+F banana'), 'F:\nRPRT -1\n');
  assert.equal(await h('f'), '162550000\n', 'the short form answers the value only');
  assert.equal(await h('m'), 'AM\nPassband: 0\n');
  assert.equal(await h('q'), null);
});

test('CI-V rigctld: nothing can key', async () => {
  const { bus, writes } = fakeBus([new FakeRadio(0x34)]);
  const r = new CivRadio(bus, 'IC-R7100');
  for (const line of ['+T 1', '+\\set_ptt 1', '+T 0', '+\\send_morse CQ', '+L RFPOWER 1']) assert.match((await handleLine(r, line))!, /RPRT -11\n$/, line);
  assert.equal(writes.length, 0, 'nothing even reached the bus');
});

test('CI-V rigctld: no S-meter is RPRT -11; memories are written and recalled', async () => {
  const n = fakeBus([new FakeRadio(0x10)]);
  assert.match((await handleLine(new CivRadio(n.bus, 'IC-275'), '+l STRENGTH'))!, /RPRT -11\n$/);
  const f = new FakeRadio(0x34, 5, 120);
  const { bus } = fakeBus([f]);
  const r = new CivRadio(bus, 'IC-R7100');
  for (const line of ['+V VFOA', '+F 146520000', '+M FM 0', '+E 12', '+G FROM_VFO', '+F 100000000', '+G TO_VFO']) assert.match((await handleLine(r, line))!, /RPRT 0\n$/, line);
  assert.deepEqual(f.memories.get(12), [146_520_000, 0x05]);
  assert.equal(await handleLine(r, '+f'), 'get_freq:\nFrequency: 146520000\nRPRT 0\n');
});

test('CI-V rigctld: over TCP, two commands in one packet answered in order', async () => {
  const { bus } = fakeBus([new FakeRadio(0x34, 5, 120)]);
  const srv = await serveRadio(new CivRadio(bus, 'IC-R7100'), '127.0.0.1', 0);
  try {
    const port = (srv.address() as { port: number }).port;
    const got = await new Promise<string>((resolve, reject) => {
      const s = connect(port, '127.0.0.1', () => s.write('+f\n+l STRENGTH\n'));
      let out = '';
      s.setEncoding('latin1');
      s.on('data', (d: string) => { out += d; if (out.split('RPRT').length > 2) { s.end(); resolve(out); } });
      s.on('error', reject);
    });
    assert.equal(got, 'get_freq:\nFrequency: 145000000\nRPRT 0\nget_level: STRENGTH\n0\nRPRT 0\n');
  } finally { srv.close(); }
});

test('CI-V: the adapter unplugged, then back', async () => {
  let up = false;
  const f = fakeBus([new FakeRadio(0x34)], { down: () => !up });
  const r = new CivRadio(f.bus, 'IC-R7100');
  assert.match((await handleLine(r, '+f'))!, /RPRT -5\n$/);
  assert.ok(f.closes() > 0, 'the port is let go after an error');
  assert.match(r.state.detail!, /serial port: could not open port COM9/);
  up = true;
  assert.equal(await handleLine(r, '+f'), 'get_freq:\nFrequency: 145000000\nRPRT 0\n');
});

test('CI-V: one exchange at a time, even when two clients ask at once', async () => {
  let inFlight = 0, most = 0;
  const radio = new FakeRadio(0x34);
  const bus = new CivBus(async (frame) => {
    inFlight++; most = Math.max(most, inFlight);
    await new Promise((r) => setTimeout(r, 10));
    inFlight--;
    return Buffer.concat([frame, Buffer.from([0xfe, 0xfe, 0xe0, 0x34]), radio.answer(frame.subarray(4, frame.length - 1)), Buffer.from([0xfd])]);
  }, async () => {}, 300, 0, () => 0);
  const r = new CivRadio(bus, 'IC-R7100');
  await Promise.all([r.getFreq(), r.getMode(), r.setFreq(146_000_000), r.getFreq()]);
  assert.equal(most, 1);
});

test('CI-V: the server knows the same radios as the station app, and checks the bus config', () => {
  assert.deepEqual([...CIV_MODEL_NAMES].sort(), Object.keys(CIV_MODELS).sort());
  const ok = { civ: { port: 'COM9', baud: 1200, radios: [{ model: 'IC-R7100', tcp: 4539 }, { model: 'IC-735', tcp: 4533 }] } };
  assert.equal(configProblem(ok), null);
  assert.match(configProblem({ civ: { port: 'COM9', radios: [{ model: 'IC-7300', tcp: 4533 }] } })!, /model is one of/);
  assert.match(configProblem({ civ: { port: 'COM9', radios: [{ model: 'IC-735', tcp: 4533 }, { model: 'IC-275', tcp: 4533 }] } })!, /used twice/);
  assert.match(configProblem({ civ: { port: 'COM9', radios: [{ model: 'IC-735', tcp: 4532 }] } })!, /used twice/, 'not the main radio\'s rigctld port');
  assert.match(configProblem({ civ: { port: 'COM9', radios: [{ model: 'IC-735', tcp: 4533 }, { model: 'IC-735', tcp: 4534 }] } })!, /same address/);
  assert.equal(configProblem({ civ: { port: 'COM9', radios: [{ model: 'IC-735', tcp: 4533 }, { model: 'IC-735', address: '05', tcp: 4534 }] } }), null);
  assert.match(configProblem({ civ: { port: '', radios: [] } })!, /civ.port/);
  assert.match(configProblem({ civ: { port: 'COM9', baud: 38400, radios: [] } })!, /civ.baud/);
});
