// What a program that only says it is WSJT-X cannot do: keep a Halt from the real one. Real sockets on 127.0.0.1.
// And an uplink that comes and goes during a pass.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createSocket, type Socket } from 'node:dgram';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { encode, Hub, T, type WDecode, type WStatus } from '../src/features/wsjtx.ts';
import { Tracker } from '../src/features/doppler.ts';
import { parseTle, parseTransmitters, storeTle, storeTransmitters } from '../src/features/sats.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const live = stations.find((s) => !s.archive)!;
const cfg = { stations } as Config;
const status: WStatus = { dialHz: 14_074_000, mode: 'FT8', dxCall: 'K1ABC', report: '', txMode: 'FT8', txEnabled: true, transmitting: true, decoding: false,
  rxDf: 1500, txDf: 1200, deCall: live.callsign, deGrid: live.grid.slice(0, 4), dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: 'Default', txMessage: 'X' };
const bye = (id: string) => { const b = Buffer.alloc(16 + id.length); b.writeUInt32BE(0xadbccbda, 0); b.writeUInt32BE(2, 4); b.writeUInt32BE(6, 8); b.writeUInt32BE(id.length, 12); b.write(id, 16); return b; };
const nap = (ms: number) => new Promise((r) => { setTimeout(r, ms); });

/** The real hub on a real socket, and a real WSJT-X socket counting the Halts it gets. */
async function world() {
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg);
  await hub.listen(0, '127.0.0.1');
  const w = createSocket('udp4'); let halts = 0;
  w.on('message', (b) => { if (b.readUInt32BE(8) === T.HaltTx) halts++; });
  await new Promise<void>((r) => { w.bind(0, '127.0.0.1', () => r()); });
  const from = { address: '127.0.0.1', port: w.address().port };
  const end = () => { w.close(); (hub as unknown as { sock: Socket }).sock.close(); };
  return { hub, from, halts: () => halts, zero: () => { halts = 0; }, end };
}

test('a packet from port 0 does not stop the Halt', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), x.from);
    x.hub.handle(encode.heartbeat('W'), { address: '127.0.0.1', port: 0 });
    x.hub.handle(encode.status('W', status), x.from);
    const err = await x.hub.haltAll(false).then(() => null, (e: Error) => e);
    await nap(1500);
    assert.ok(x.halts() > 0, `no Halt in 1.5 s, repeats included; haltAll: ${err?.message}`);
  } finally { x.end(); }
});
test('a flood of ports with the same id does not push the real one out', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), x.from);
    for (let i = 0; i < 400; i++) x.hub.handle(encode.heartbeat('W'), { address: '127.0.0.1', port: 20000 + i });
    await x.hub.haltAll(false); await nap(1500);
    assert.ok(x.halts() > 0);
  } finally { x.end(); }
});
test('a forged goodbye and a new instance with the same id do not draw the Halt away', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), x.from);
    x.hub.handle(bye('W'), { address: '127.0.0.1', port: 20001 });
    x.hub.handle(encode.status('W', { ...status, txEnabled: false, transmitting: false }), { address: '127.0.0.1', port: 20001 });
    await x.hub.haltAll(false); await nap(1500);
    assert.ok(x.halts() > 0);
  } finally { x.end(); }
});
test('the repeats go to one that said goodbye too', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), x.from);
    x.hub.handle(bye('W'), x.from);
    await x.hub.haltAll(false); await nap(1500);
    assert.equal(x.halts(), 3);
  } finally { x.end(); }
});
test('made-up ids that come and go do not make it forgotten', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), x.from);
    x.hub.handle(bye('W'), { address: '127.0.0.1', port: 20001 });
    for (let i = 0; i < 400; i++) { const f = { address: '127.0.0.9', port: 21000 }; x.hub.handle(encode.status(`E${i}`, status), f); x.hub.handle(bye(`E${i}`), f); }
    await x.hub.haltAll(false); await nap(1500);
    assert.ok(x.halts() > 0);
  } finally { x.end(); }
});
test('a WSJT-X started again on a new port gets the Halt and both repeats', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), { address: '127.0.0.1', port: 20001 });
    x.hub.handle(bye('W'), { address: '127.0.0.1', port: 20001 });
    x.hub.handle(encode.status('W', status), x.from);
    await x.hub.haltAll(false); await nap(1500);
    assert.equal(x.halts(), 3);
  } finally { x.end(); }
});

const TLE = readFileSync(new URL('./sats.test.ts', import.meta.url), 'utf8').match(/const TLE = `([^`]*)`/)?.[1];
const lin = { uuid: 'x', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transponder', service: 'Amateur', description: 'T', uplink_low: 437_990_000, uplink_high: 438_050_000, uplink_mode: null, downlink_low: 145_900_000, downlink_high: 145_960_000, mode: 'USB', invert: true };
async function pass(tx: object, offsets: (number | 'refused')[]) {
  const log = new Log(':memory:', stations); applySchemas(log);
  storeTle(log, parseTle(TLE!)); storeTransmitters(log, parseTransmitters([tx as never]));
  const cmds: string[] = [];
  const link = async () => ({ command: async (c: string) => { cmds.push(c); const v: Record<string, string> = { t: '0', f: '145000000', m: 'USB', s: '0', v: 'VFOA' }; return { lines: [v[c] ?? 'RPRT 0'], values: {} }; } });
  const tr = new Tracker(log, cfg, link as never, () => undefined, { norad: 25544, sat: 'ISS', rig: 1, aos: new Date(Date.now() - 60_000).toISOString(), los: new Date(Date.now() + 600_000).toISOString(), maxEl: 50, offsetHz: offsets[0] as number, intervalS: 1 });
  tr.start(); await nap(700); const states = [{ up: tr.state.up, split: tr.state.split, note: tr.state.note }];
  for (const o of offsets.slice(1)) { cmds.push(`# offset ${o}`); if (o === 'refused') assert.throws(() => tr.setOffset(-60_000), /off the satellite band/); else tr.setOffset(o as number); await nap(1500); states.push({ up: tr.state.up, split: tr.state.split, note: tr.state.note }); }
  await tr.stop();
  return { cmds, states };
}
test('an uplink that comes into the band later: split and sideband are set before it', async () => {
  const r = await pass(lin, [-60_000, 60_000]);
  assert.equal(r.states[0]!.up, null);
  assert.match(r.states[0]!.note!, /not set\. Do not transmit/);
  const i = r.cmds.findIndex((c) => c.startsWith('I '));
  assert.ok(i > 0, 'an uplink was set');
  assert.ok(r.cmds.slice(0, i).includes('S 1 VFOB') && r.cmds.slice(0, i).includes('X LSB 0'), JSON.stringify(r.cmds));
  assert.equal(r.states[1]!.note, undefined);
});
test('an offset that would take the uplink off the band is refused, and the pass goes on', async () => {
  const r = await pass(lin, [60_000, 'refused']);
  assert.ok(r.states[1]!.up);
  assert.equal(r.states[1]!.split, true);
});
test('an uplink outside the satellite segments is not set, and the page says so', async () => {
  const r = await pass({ ...lin, uplink_low: 432_125_000, uplink_high: 432_175_000 }, [0]);
  assert.match(r.states[0]!.note!, /432\.150 MHz/);
  assert.ok(!r.cmds.some((c) => /^[ISX] [^0]/.test(c)), JSON.stringify(r.cmds));
});

const me = live.callsign;
const at = (s: string) => { process.env.W1GIV_FAKE_NOW = `2026-12-08T12:${s}Z`; };
const X = '192.168.1.77';
/** A hub whose socket only records. */
function rec() {
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = new Hub(log, cfg), to: string[] = [];
  Object.assign(hub, { sock: { send: (b: Buffer, port: number, address: string, f: (e?: Error) => void) => { const t = b.readUInt32BE(8); if (t !== T.Replay) to.push(`${t === T.HaltTx ? (b.at(-1) ? 'haltauto' : 'HALT') : t === T.Reply ? 'REPLY' : t} ${address}:${port}`); f(); } } });
  return { log, hub, to };
}
const pc = { address: '127.0.0.1', port: 50000 };
const dec = (hub: Hub, message: string, o: Partial<WDecode> = {}, from = pc) => { const ms = Date.parse(process.env.W1GIV_FAKE_NOW!) % 86400_000; hub.handle(encode.decode('WSJT-X', { isNew: true, timeMs: Math.floor(ms / 15000) * 15000 - 15000, snr: -12, dt: 0.1, df: 900, mode: '~', message, lowConfidence: false, offAir: false, ...o }), from); };
const idle = { ...status, txEnabled: false, transmitting: false, dxCall: '', txMessage: '' };

test('WSJT-X started in the middle of a flood gets the Halt (its id held by the flooder)', async () => {
  const { hub, to } = rec();
  try {
    at('00:00.000'); hub.handle(encode.status('WSJT-X', idle), { address: X, port: 7000 });
    for (let i = 0; i < 257; i++) hub.handle(encode.heartbeat('WSJT-X'), { address: X, port: 7000 + i });
    at('00:30.000'); for (let i = 0; i < 257; i++) hub.handle(encode.heartbeat('WSJT-X'), { address: X, port: 7000 + i });
    // the real one, 5 minutes of status once a second; the flooder sends 257 small packets a second
    let miss = 0, n = 0;
    for (let s = 60; s < 360; s++) {
      at(`${String(Math.floor(s / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}.000`); hub.handle(encode.status('WSJT-X', status), pc);
      at(`${String(Math.floor(s / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}.500`); for (let i = 0; i < 257; i++) hub.handle(encode.heartbeat('WSJT-X'), { address: X, port: 7000 + i });
      if (s % 30 === 0) { to.length = 0; await hub.haltAll(false); n++; if (!to.some((x) => x.includes('127.0.0.1:50000'))) miss++; }
    }
    assert.equal(miss, 0, `${miss} of ${n} Halts did not go to the real WSJT-X`);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});
test('repeats after a forged goodbye once the real one is listed again', async () => {
  const x = await world();
  try {
    x.hub.handle(encode.status('W', status), x.from);
    x.hub.handle(bye('W'), { address: '127.0.0.1', port: 20001 });
    await x.hub.haltAll(false);
    x.hub.handle(encode.status('W', status), x.from); // still transmitting: the first Halt was lost
    await nap(1500);
    assert.equal(x.halts(), 3);
  } finally { x.end(); }
});
test('tries over on one computer does not halt a second honest one with the same default id', async () => {
  const { hub, to } = rec();
  try {
    at('00:00.000'); hub.handle(encode.status('WSJT-X', idle), pc);
    hub.handle(encode.status('WSJT-X', { ...status, dxCall: 'W5ZZC', txMessage: 'W5ZZC N0CALL R-10' }), { address: X, port: 2300 });
    const st = { ...status, txMessage: `K1ABC ${me} EM58` };
    at('00:15.100'); hub.handle(encode.status('WSJT-X', st), pc);
    at('00:27.740'); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false }), pc);
    assert.deepEqual(to.filter((x) => x.includes(X)), []);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});
test('clock set back an hour, then a flood: one heard for long stays', async () => {
  const { hub, to } = rec();
  try {
    process.env.W1GIV_FAKE_NOW = '2026-12-08T12:00:00Z'; hub.handle(encode.status('W', status), pc);
    process.env.W1GIV_FAKE_NOW = '2026-12-08T12:09:00Z'; hub.handle(encode.status('W', status), pc);
    process.env.W1GIV_FAKE_NOW = '2026-12-08T11:09:00Z'; hub.handle(encode.status('W', status), pc); 
    for (let i = 0; i < 300; i++) hub.handle(encode.heartbeat('W'), { address: '127.0.0.1', port: 20000 + i });
    await hub.haltAll(false);
    assert.ok(to.some((x) => x.endsWith(':50000')));
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});
test('forged list: nominal on the band edge, sent outside the amateur band', async () => {
  const out: string[] = [];
  for (const [hz, lo, hi] of [[144_000_000, 144e6, 148e6], [28_000_000, 28e6, 29.7e6], [2_450_000_000, 2300e6, 2450e6], [5_650_000_000, 5650e6, 5925e6], [21_450_000, 21e6, 21.45e6]] as const) {
    const log = new Log(':memory:', stations); applySchemas(log);
    storeTle(log, parseTle(TLE!)); storeTransmitters(log, parseTransmitters([{ ...lin, type: 'Transceiver', uplink_low: hz, uplink_high: null, mode: 'FM', invert: false }] as never));
    const tr = new Tracker(log, cfg, (async () => ({})) as never, () => undefined, { norad: 25544, sat: 'ISS', rig: 1, aos: '', los: '', maxEl: 1, offsetHz: 0, intervalS: 1 });
    let min = Infinity, max = -Infinity;
    for (let m = 0; m < 1440; m++) { const f = tr.compute(new Date(Date.now() + m * 60_000)); if (f?.up && f.el > 0) { min = Math.min(min, f.up.hz); max = Math.max(max, f.up.hz); } }
    if (min < lo || max > hi) out.push(`${hz}: set to ${min}..${max}`);
  }
  assert.deepEqual(out, []);
});
test('a contact begun by a double-click in WSJT-X itself is finished', async () => {
  const { hub, to } = rec();
  try {
    const st = { ...status, txMessage: `K1ABC ${me} EM58` };
    at('00:00.000'); hub.handle(encode.status('WSJT-X', idle), pc);
    at('00:15.100'); hub.handle(encode.status('WSJT-X', st), pc);
    at('00:27.740'); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false }), pc); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false, txEnabled: false }), pc);
    at('00:45.250'); dec(hub, `${me} K1ABC -12`);
    assert.ok(to.some((x) => x.startsWith('REPLY')), JSON.stringify({ to, notes: hub.json().instances[0]!.notices.map((n) => n.text) }, null, 1));
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});
test('CQ run, page not touched for 10 minutes: the contact under way is finished', async () => {
  const { hub, to } = rec();
  try {
    at('00:00.000'); hub.handle(encode.status('WSJT-X', idle), pc); hub.audioReport(0.5, true); hub.pageAt = Date.parse('2026-12-08T12:00:00Z');
    const inst = hub.instances.get('WSJT-X')!; hub.clicked(inst); hub.startRun(inst, `CQ ${me} EM58`);
    for (let m = 1; m < 12; m++) { at(`${String(m).padStart(2, '0')}:00.000`); hub.handle(encode.status('WSJT-X', idle), pc); }
    // twelve minutes later (last sign of the page 12:10:00), a caller has our report
    hub.pageAt = Date.parse('2026-12-08T12:10:00Z');
    const st = { ...status, txMessage: `K1ABC ${me} -10` };
    at('12:15.100'); hub.audioReport(0.5, true); inst.answered = { call: 'K1ABC', at: Date.parse('2026-12-08T12:12:14Z') };
    dec(hub, `${me} K1ABC FN42`); hub.handle(encode.status('WSJT-X', st), pc); 
    at('12:27.740'); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false }), pc); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false, txEnabled: false }), pc);
    at('12:31.000'); hub.audioReport(0.5, true); hub.cqTick(inst);
    to.length = 0;
    at('12:44.000'); dec(hub, `${me} K1ABC R-12`, { timeMs: (12 * 3600 + 12 * 60 + 30) * 1000 });
    assert.ok(to.some((x) => x.startsWith('REPLY')), JSON.stringify({ to, notes: inst.notices.map((n) => n.text) }, null, 1));
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});
test('a second computer appears during a CQ run: the CQ that is said to have stopped is stopped', async () => {
  const { hub, to } = rec();
  try {
    at('00:00.000'); hub.pageAt = Date.parse('2026-12-08T12:00:00Z');
    const st = { ...status, dxCall: '', txMessage: `CQ ${me} EM58` };
    hub.handle(encode.status('WSJT-X', st), pc); hub.audioReport(0.5, true);
    const inst = hub.instances.get('WSJT-X')!; hub.clicked(inst); hub.startRun(inst, `CQ ${me} EM58`);
    at('00:05.000'); hub.handle(encode.status('JTDX', idle), { address: X, port: 2300 }); hub.cqTick(inst);
    assert.equal(inst.run, undefined);
    assert.ok(to.some((x) => x.includes('HALT') || x.includes('haltauto')), JSON.stringify({ to, notes: inst.notices.map((n) => n.text) }, null, 1));
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a Halt says so when more senders pose as WSJT-X than it can go to', async () => {
  const { hub } = rec();
  try {
    at('00:00.000'); hub.handle(encode.status('WSJT-X', status), pc);
    for (let i = 0; i < 200; i++) hub.handle(encode.heartbeat('WSJT-X'), { address: X, port: 7000 + i });
    assert.equal(hub.flooded(), false);
    for (let i = 200; i < 300; i++) hub.handle(encode.heartbeat('WSJT-X'), { address: X, port: 7000 + i });
    assert.equal(hub.flooded(), true);
    at('11:00.000'); assert.equal(hub.flooded(), false, 'ten minutes later it is over');
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('an answer is still not replied to long after the last sign of somebody', () => {
  const { hub, to } = rec();
  try {
    const st = { ...status, txMessage: `K1ABC ${me} EM58` };
    at('00:00.000'); hub.handle(encode.status('WSJT-X', idle), pc);
    at('00:15.100'); hub.handle(encode.status('WSJT-X', st), pc);
    const inst = hub.instances.get('WSJT-X')!;
    assert.ok(inst.handAt, 'Enable Tx went on by hand');
    inst.handAt = Date.parse(process.env.W1GIV_FAKE_NOW!) - 11 * 60_000;
    hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!) - 6 * 60_000;
    at('00:27.740'); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false }), pc); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false, txEnabled: false }), pc);
    at('00:45.250'); dec(hub, `${me} K1ABC -12`);
    assert.equal(to.some((x) => x.startsWith('REPLY')), false);
    // what the server turned on itself is nobody's hand
    inst.handAt = undefined; inst.keyedAt = Date.parse(process.env.W1GIV_FAKE_NOW!);
    at('00:46.000'); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false }), pc);
    assert.equal(inst.handAt, undefined);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a rig that takes split but refuses the uplink frequency is taken out of split again', async () => {
  const { RigctldError } = await import('../src/features/rigs/rigctld.ts');
  for (const stuck of [false, true]) {
    const log = new Log(':memory:', stations); applySchemas(log);
    storeTle(log, parseTle(TLE!)); storeTransmitters(log, parseTransmitters([lin as never]));
    const cmds: string[] = [];
    const link = async () => ({ command: async (c: string) => {
      cmds.push(c);
      if (c.startsWith('I ') || (stuck && c === 'S 0 VFOA')) throw Object.assign(Object.create(RigctldError.prototype), { message: 'no', code: -1 });
      const v: Record<string, string> = { t: '0', f: '145000000', m: 'USB', s: '0', v: 'VFOA' };
      return { lines: [v[c] ?? 'RPRT 0'], values: {} };
    } });
    const tr = new Tracker(log, cfg, link as never, () => undefined, { norad: 25544, sat: 'ISS', rig: 1, aos: new Date(Date.now() - 60_000).toISOString(), los: new Date(Date.now() + 600_000).toISOString(), maxEl: 50, offsetHz: 60_000, intervalS: 1 });
    tr.start();
    for (const end = Date.now() + 10_000; Date.now() < end && !/refused/.test(tr.state.note ?? '');) await nap(20);
    const i = cmds.findIndex((c) => c.startsWith('I '));
    assert.ok(cmds.slice(i).includes('S 0 VFOA'), JSON.stringify(cmds));
    assert.equal(tr.state.split, false);
    assert.match(tr.state.note!, stuck ? /stayed in split. Do not transmit/ : /split is off again/);
    await tr.stop();
  }
});

test('a rig that refuses one step of the uplink stays on the last one and is asked again', async () => {
  const { RigctldError } = await import('../src/features/rigs/rigctld.ts');
  const log = new Log(':memory:', stations); applySchemas(log);
  storeTle(log, parseTle(TLE!)); storeTransmitters(log, parseTransmitters([lin as never]));
  const cmds: string[] = []; let n = 0;
  const link = async () => ({ command: async (c: string) => {
    cmds.push(c);
    if (c.startsWith('I ') && ++n === 2) throw Object.assign(Object.create(RigctldError.prototype), { message: 'no', code: -5 });
    const v: Record<string, string> = { t: '0', f: '145000000', m: 'USB', s: '0', v: 'VFOA' };
    return { lines: [v[c] ?? 'RPRT 0'], values: {} };
  } });
  const tr = new Tracker(log, cfg, link as never, () => undefined, { norad: 25544, sat: 'ISS', rig: 1, aos: new Date(Date.now() - 60_000).toISOString(), los: new Date(Date.now() + 600_000).toISOString(), maxEl: 50, offsetHz: 60_000, intervalS: 1 });
  tr.start(); let off = 60_000;
  for (const end = Date.now() + 15_000; Date.now() < end && n < 3;) { await nap(300); if (n) tr.setOffset(off += 100); }
  assert.ok(n >= 3, JSON.stringify(cmds));
  await nap(50);
  assert.equal(cmds.includes('S 0 VFOA'), false, 'PTT must not move to the downlink');
  assert.equal(tr.state.split, true);
  assert.equal(tr.state.note, undefined);
  await tr.stop();
});

test('two programs with one id, or a clock set back, are nobody at WSJT-X', () => {
  const { hub } = rec();
  try {
    const on = { ...idle, txEnabled: true }, other = { ...pc, port: pc.port + 1 };
    for (let s = 10; s < 50; s++) { at(`00:${s}.000`); hub.handle(encode.status('WSJT-X', s % 2 ? on : idle), s % 2 ? other : pc); }
    const inst = hub.instances.get('WSJT-X')!;
    assert.equal(inst.handAt, undefined);
    at('01:00.000'); hub.handle(encode.status('WSJT-X', idle), pc); hub.handle(encode.status('WSJT-X', idle), pc); hub.handle(encode.status('WSJT-X', on), pc);
    assert.ok(inst.handAt);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a hand in the future does not count', () => {
  const { hub, to } = rec();
  try {
    const st = { ...status, txMessage: `K1ABC ${me} EM58` };
    at('00:00.000'); hub.handle(encode.status('WSJT-X', idle), pc);
    at('00:15.100'); hub.handle(encode.status('WSJT-X', st), pc);
    const inst = hub.instances.get('WSJT-X')!;
    inst.handAt = Date.parse(process.env.W1GIV_FAKE_NOW!) + 3600_000;
    at('00:27.740'); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false }), pc); hub.handle(encode.status('WSJT-X', { ...st, transmitting: false, txEnabled: false }), pc);
    at('00:45.250'); dec(hub, `${me} K1ABC -12`);
    assert.equal(to.some((x) => x.startsWith('REPLY')), false);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

for (const halt of [false, true]) test(`a clock set back after a click${halt ? ' and a Halt' : ''}: a cold call is not answered, not even when the clock has caught up`, async () => {
  const { hub, to } = rec();
  const go = (t: string) => { process.env.W1GIV_FAKE_NOW = `2026-12-08T${t}Z`; hub.handle(encode.status('WSJT-X', idle), pc); };
  try {
    go('12:00:00.000'); hub.clicked(hub.instances.get('WSJT-X')!);
    go('11:01:00.000');
    if (halt) await hub.haltAll(false);
    go('11:30:00.250'); dec(hub, `${me} K1ABC FN42`);
    go('12:01:00.250'); dec(hub, `${me} K1ABC FN42`);
    await nap(50);
    assert.deepEqual(to.filter((x) => x.startsWith('REPLY')), []);
    // a click now counts as ever
    go('12:02:00.000'); hub.clicked(hub.instances.get('WSJT-X')!);
    go('12:02:15.250'); dec(hub, `${me} K1ABC FN42`);
    await nap(50);
    assert.equal(to.some((x) => x.startsWith('REPLY')), true);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

const clk = (t: string) => { process.env.W1GIV_FAKE_NOW = `2026-12-08T${t}Z`; };
const say = (hub: Hub, o: Partial<WStatus> = {}) => hub.handle(encode.status('WSJT-X', { ...idle, ...o }), pc);

test('a clock set back hides no Halt from an answer that waits, nor one that was not noticed', async () => {
  for (const noticed of [true, false]) {
    const { hub, to } = rec();
    try {
      clk('12:00:00.000'); say(hub); const i = hub.instances.get('WSJT-X')!; hub.jobTookRadio();
      clk('11:50:00.000');
      if (noticed) say(hub); else (hub as unknown as { clockAt: number }).clockAt = 0;
      const p = hub.moveTxTo(i, 1777, 600);
      await nap(100); await hub.haltAll(false);
      assert.equal(await p, false);
      assert.deepEqual(to.filter((x) => x.startsWith('REPLY')), []);
    } finally { delete process.env.W1GIV_FAKE_NOW; }
  }
});

test('a clock set back ends what was planned, and a stop by hand still counts after it', async () => {
  const { hub } = rec();
  try {
    clk('12:00:00.000'); say(hub); await hub.haltAll(false);
    const i = hub.instances.get('WSJT-X')!; hub.startRun(i, `CQ ${me} DM79`);
    clk('11:50:00.000'); say(hub);
    assert.equal(i.run, undefined);
    assert.match(i.notices[0]!.text, /clock of the server was set back/);
    clk('11:50:06.000'); hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); hub.startRun(i, `CQ ${me} DM79`);
    clk('11:50:15.100'); say(hub, { txEnabled: true, transmitting: true, txMessage: `K1ABC ${me} RR73`, dxCall: 'K1ABC' });
    clk('11:50:18.000'); say(hub, { txMessage: `K1ABC ${me} RR73`, dxCall: 'K1ABC' });
    assert.equal(i.run, undefined);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a clock set back right after a Halt is one more Halt, with its own repeats', async () => {
  const { hub, to } = rec();
  try {
    clk('12:00:00.000'); say(hub, { txEnabled: true, transmitting: true }); await hub.haltAll(false);
    clk('11:50:00.000'); say(hub, { txEnabled: true, transmitting: true });
    await nap(1500);
    assert.equal(to.filter((x) => x.startsWith('HALT')).length, 4);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a CQ on the air is halted when the clock is set back: nobody would watch over it', async () => {
  const { hub, to } = rec();
  try {
    const cq = { txEnabled: true, transmitting: true, txMessage: `CQ ${me} DM79`, dxCall: '' };
    clk('12:00:00.000'); say(hub); const i = hub.instances.get('WSJT-X')!;
    hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!); hub.startRun(i, `CQ ${me} DM79`); say(hub, cq);
    clk('11:59:58.500'); say(hub, cq); // a second or two is no step
    assert.ok(i.run); assert.equal(to.some((x) => x.startsWith('HALT')), false);
    clk('11:59:50.000'); say(hub, cq);
    assert.equal(i.run, undefined); assert.equal(to.some((x) => x.startsWith('HALT')), true);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('small steps back add up to a clock set back', () => {
  const { hub } = rec();
  try {
    for (const t of ['12:00:10.000', '12:00:08.500', '12:00:07.000']) { clk(t); say(hub); }
    assert.match(hub.instances.get('WSJT-X')!.notices[0]!.text, /clock of the server was set back/);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a Halt of a clock that ran ahead does not hold back an honest click', async () => {
  const { hub, to } = rec();
  try {
    clk('13:00:00.000'); say(hub); await hub.haltAll(false);
    clk('12:00:00.000'); say(hub); clk('12:00:01.000'); hub.clicked(hub.instances.get('WSJT-X')!);
    clk('12:00:15.250'); dec(hub, `${me} K1ABC FN42`); await nap(50);
    assert.equal(to.filter((x) => x.startsWith('REPLY')).length, 1);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a CQ called after a small step back is still watched over, and one whose press lands late is stopped', async () => {
  const { hub, to } = rec();
  try {
    const halts = () => to.filter((x) => x.startsWith('HALT')).length;
    clk('12:00:00.000'); say(hub); const i = hub.instances.get('WSJT-X')!; hub.pageAt = Date.parse(process.env.W1GIV_FAKE_NOW!);
    clk('11:59:56.500'); say(hub); await nap(1300); to.length = 0; // the step's own Halt and its repeats
    hub.clicked(i); hub.startRun(i, `CQ ${me} DM79`); i.keyedAt = Date.parse(process.env.W1GIV_FAKE_NOW!);
    clk('11:59:57.000'); hub.cqTick(i);
    assert.ok(i.run, i.notices[0]!.text); // the page reported a moment ago
    // the page goes while the press is on its way
    hub.pageAt = -Infinity; hub.cqTick(i);
    assert.equal(i.run, undefined); assert.equal(halts(), 0);
    clk('11:59:57.400'); say(hub, { txEnabled: true, txMessage: `CQ ${me} DM79` });
    assert.equal(halts(), 1);
    // only that press: a hand on Enable Tx later is left alone
    clk('11:59:58.000'); say(hub); clk('11:59:59.000'); say(hub, { txEnabled: true, txMessage: `CQ ${me} DM79` });
    assert.equal(halts(), 1);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});

test('a press of Enable Tx that lands long after a Halt is stopped, and a new call is not', () => {
  const { hub, to } = rec();
  try {
    const on = { txEnabled: true, txMessage: `CQ ${me} DM79` }, halts = () => to.filter((x) => x.startsWith('HALT')).length;
    const pressed = (t: string) => { clk(t); say(hub); const i = hub.instances.get('WSJT-X')!; hub.clicked(i); hub.startRun(i, `CQ ${me} DM79`); i.keyedAt = Date.parse(process.env.W1GIV_FAKE_NOW!); return i; };
    const stops: [string, () => void][] = [['Halt', () => { void hub.haltAll(false); }], ['a job', () => hub.jobTookRadio()], ['a hold', () => hub.holdTx('testing', 1)]];
    for (const [n, [why, stop]] of stops.entries()) {
      const i = pressed(`12:0${n}:00.000`); clk(`12:0${n}:00.500`); stop(); to.length = 0;
      clk(`12:0${n}:03.500`); say(hub, on);
      assert.equal(halts(), 1, why); assert.match(i.notices[0]!.text, /came on after it was stopped/);
    }
    // the clock goes back with the press on its way
    pressed('12:10:00.000'); clk('12:09:57.000'); say(hub); to.length = 0; clk('12:09:59.500'); say(hub, on);
    assert.equal(halts(), 1);
    // called again after the Halt: that press is meant
    const i = pressed('12:20:00.000'); void hub.haltAll(false); clk('12:20:01.000'); hub.clicked(i); to.length = 0;
    clk('12:20:02.000'); say(hub, on); assert.equal(halts(), 0);
  } finally { delete process.env.W1GIV_FAKE_NOW; }
});
