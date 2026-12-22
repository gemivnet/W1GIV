// The radio's own word decides whether a carrier is off. The fake answers PTT from memory for 500 ms after a command,
// as Hamlib does (rig_get_ptt), so a check made too early says "receiving" while the radio still transmits.
import { createServer } from 'node:net';
import type { AddressInfo } from 'node:net';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseStations, type Config } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import { startWrite, waitRx } from '../src/features/radio-memories.ts';
import { hubFor, wsjtx } from '../src/features/wsjtx.ts';
import { acquireRig, assignSlot, rigHolder, saveMemory, saveRig, morseSending, sendMorse, stopAllMorse, stopWatchers, unkeyConfirmed, watcher } from '../src/features/rigs/index.ts';
import { RigctldClient, RigctldError } from '../src/features/rigs/rigctld.ts';
import { currentScan, startScan } from '../src/features/scanner.ts';
import { startScan as startNoise } from '../src/features/noise.ts';
import { classAllows } from '../src/features/rigs/license.ts';
import { vna } from '../src/features/vna/index.ts';
import { TEMPLATES } from '../src/features/vna/profiles.ts';
import { keepUnkeying, pressTuner, rescue, runTune, stopTunes, tuneFeature } from '../src/features/tune.ts';

process.env.W1GIV_RECEIVE_WAIT_MS = '300';
const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };

/** A radio on a clock of its own. `deaf`: how many unkeys it ignores. */
function radio(o: { deaf?: number; tune?: 'silent' | 'refused'; blind?: boolean } = {}) {
  const sent: string[] = []; let now = 0, on = false, said = '0', at = -1e9, freq = 7_074_000, deaf = o.deaf ?? 0, blind = false;
  const set = (v: boolean, claim = v) => { on = v; said = claim ? '1' : '0'; at = now; };
  const command = async (cmd: string) => {
    sent.push(on && /^(F|M|T 1|L RFPOWER) ?/.test(cmd) ? `${cmd} (on the air)` : cmd);
    const r = (...lines: string[]) => ({ lines, values: {} }) as never;
    if (cmd === 'T 1') { set(true); return r(); }
    if (cmd === 'T 0') { if (on && deaf-- > 0) set(true, false); else set(false); return r(); }
    if (cmd === 'G TUNE') {
      set(true); at = -1e9; blind = !!o.blind;
      if (o.tune === 'silent') throw new RigctldError('timeout waiting for "G TUNE"');
      if (o.tune === 'refused') throw new RigctldError('rigctld error -5 (communication timed out)', -5);
      return r();
    }
    if (cmd === 't') { if (blind) throw new RigctldError('rigctld error -5 (communication timed out)', -5); return r(now - at < 500 ? said : on ? '1' : '0'); }
    if (cmd === 'f') return r(String(freq));
    if (cmd.startsWith('F ')) freq = Number(cmd.slice(2));
    if (cmd === 'm') return r('PKTUSB', '3000');
    if (cmd === 'l RFPOWER') return r('0.150');
    if (cmd === 'l SWR') return r('1.4');
    if (cmd === 'l RFPOWER_METER_WATTS') return r('9.8');
    return r('0');
  };
  return { link: { command }, sent, wait: async (ms: number) => { now += ms; }, get on() { return on; } };
}
const sweep = { freqs: [7_050_000, 7_100_000, 7_150_000], mode: 'RTTY', level: 0.1, seconds: 1 };

test('a sweep on a radio that ignores one unkey: told again, and never moved or keyed while on the air', async () => {
  const r = radio({ deaf: 1 });
  const out = await runTune(r.link, sweep, r.wait);
  assert.equal(r.on, false);
  assert.deepEqual(r.sent.filter((c) => /on the air/.test(c)), []);
  assert.equal(out.points.length, 3);
});

test('a radio that never unkeys: the sweep ends there, nothing is retuned, and the rescue takes over once', async () => {
  const r = radio({ deaf: 1e9 }); let stuck = 0;
  const out = await runTune(r.link, { ...sweep, onStuck: () => { stuck++; } }, r.wait);
  assert.equal(stuck, 1);
  assert.equal(r.sent.filter((c) => c.startsWith('T 1')).length, 1);
  assert.deepEqual(r.sent.filter((c) => /on the air/.test(c)), []);
  assert.ok(out.warnings.some((w) => /could not unkey/.test(w)));
});

for (const how of ['silent', 'refused'] as const) test(`the TUNE press fails (${how}) after the radio keyed: tuner off, unkeyed, the fault told`, async () => {
  const r = radio({ tune: how });
  await assert.rejects(pressTuner(r.link, r.wait), RigctldError);
  assert.equal(r.on, false);
  assert.ok(r.sent.includes('U TUNER 0'));
});

test('PTT cannot be read during a TUNE press: unkeyed, and handed to the rescue because nothing confirms it', async () => {
  const r = radio({ blind: true }); let stuck = 0;
  const out = await pressTuner(r.link, r.wait, undefined, ...([() => { stuck++; }] as never[]));
  assert.equal(r.on, false);
  assert.equal(stuck, 1);
  assert.ok(out.warnings.some((w) => /may still be transmitting/.test(w)));
});

test('a scan stopped while the radio transmits leaves the radio where it is', async () => {
  const log = fresh();
  const rig = saveRig(log, { name: 'R', control: 'rigctld', rigctld: '127.0.0.1:1' });
  saveMemory(log, { name: 'A', freq: 146_520_000, mode: 'FM', group: 'g' });
  let ptt = '0'; const sent: string[] = [];
  const link = async () => ({ command: async (c: string) => { sent.push(c); return { lines: [c === 't' ? ptt : c === 'f' ? '14074000' : c === 'm' ? 'USB' : '0'], values: {} } as never; } });
  const s = startScan(log, { rig: rig.id, groups: ['g'], dwellMs: 150 }, link);
  while (!sent.some((c) => c.startsWith('F '))) await new Promise((r) => setTimeout(r, 10));
  ptt = '1'; await new Promise((r) => setTimeout(r, 400));
  const n = sent.length;
  await currentScan(log)!.stop();
  assert.deepEqual(sent.slice(n).filter((c) => /^[FM] /.test(c)), []);
  assert.equal(s.restore?.ok, false);
  log.close();
});

test('a memory job does not take a failed PTT answer for receiving', async () => {
  let n = 0;
  await waitRx({ command: async () => { if (n++ < 2) throw new RigctldError('rigctld error -5', -5); return { lines: ['0'], values: {} } as never; } }, async () => {});
  assert.equal(n, 3);
  await waitRx({ command: async () => { throw new RigctldError('not available', -11); } }, async () => { throw new Error('a radio without a PTT reading is not waited for'); });
});

const call = (log: Log, method: string, path: string, body: unknown = {}) => tuneFeature.routes!.find((r) => r.method === method && r.path === path)!.handle({ cfg: { stations } as Config, log, body: async () => body } as never) as Promise<{ status?: number; body?: { error: string } }>;

test('nothing keys before the operator warning is accepted', async () => {
  const log = fresh();
  saveRig(log, { name: 'R', control: 'rigctld', rigctld: '127.0.0.1:1', active: true, maxPower: 100 });
  for (const p of ['/api/tune', '/api/tune/tuner']) assert.match(JSON.stringify(await call(log, 'POST', p)), /accept the operator warning first/);
  log.close();
});

test('the last tune results are served after a tune, without the settings kept beside them', async () => {
  const log = fresh();
  log.setState('tune.keyed', ''); log.setState('tune.auto', '1'); log.setState('tune.40M', '{"band":"40M","points":[]}');
  assert.deepEqual(await call(log, 'GET', '/api/tune'), { '40M': { band: '40M', points: [] } });
  log.close();
});

test('stopping CW waits for no other command, and a text still waiting never goes out', async (t) => {
  const got: string[] = []; let hold = true;
  const srv = createServer((s) => { s.setEncoding('utf8'); s.on('error', () => {}); s.on('data', (d: string) => { for (const l of d.split('\n').filter(Boolean)) {
    got.push(l);
    const say = () => s.write(`x:\n${l === '+f' ? 'Frequency: 7030000\n' : l === '+m' ? 'Mode: CW\nPassband: 500\n' : l === '+t' ? 'PTT: 0\n' : ''}RPRT 0\n`);
    if (l === '+f' && hold) { const i = setInterval(() => { if (!hold) { clearInterval(i); say(); } }, 5); } else say();
  } }); });
  await new Promise<void>((r) => srv.listen(0, '127.0.0.1', r));
  t.after(() => srv.close());
  const log = fresh();
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
  t.after(() => stopWatchers(log));
  const rig = saveRig(log, { name: 'R', control: 'rigctld', rigctld: `127.0.0.1:${(srv.address() as AddressInfo).port}`, maxPower: 100 });
  const sending = sendMorse(log, rig.id, { text: 'TEST' }).then(() => 'sent', (e: Error) => e.message);
  while (!got.includes('+f')) await new Promise((r) => setTimeout(r, 5));
  const stop = sendMorse(log, rig.id, { stop: true });
  for (let i = 0; i < 60 && !got.includes('+\\stop_morse'); i++) await new Promise((r) => setTimeout(r, 5));
  const early = got.includes('+\\stop_morse');
  hold = false; await stop;
  const said = await sending;
  assert.ok(early, 'the stop went out while another command was waiting');
  assert.match(said, /stopped meanwhile/);
  assert.ok(!got.includes('+b TEST'));
});

test('a reply left over from before answers no later command', async (t) => {
  const srv = createServer((s) => { s.setEncoding('utf8'); s.on('error', () => {}); s.on('data', (d: string) => { s.write(d.startsWith('+F') ? 'set_freq:\nRPRT 0\nget_ptt:\nPTT: 0\nRPRT 0\n' : 'get_ptt:\nPTT: 1\nRPRT 0\n'); }); });
  await new Promise<void>((r) => srv.listen(0, '127.0.0.1', r));
  const c = new RigctldClient('127.0.0.1', (srv.address() as AddressInfo).port);
  t.after(() => { c.close(); srv.close(); });
  await c.command('F 7000000');
  assert.equal((await c.command('t')).values.PTT, '1');
  assert.equal((await c.command('t')).values.PTT, '1');
});

/**
 * A rigctld on loopback with a radio behind it: one radio, one PTT memory of 500 ms for every connection, one command
 * at a time, `lat` ms each. `deaf`: the radio takes `T 0` and goes on transmitting.
 */
async function rigctld(t: { after: (f: () => void) => void }, lat = 5) {
  const r = { on: false, deaf: false, silent: false, refuse: new Map<string, number>(), log: [] as string[], port: 0, hold: null as null | Promise<void>, mode: 'PKTUSB', freq: 7_074_000, cw: false, tunerKeys: false, holdSelf: '',
    /** The next `T 0` gets no answer and is carried out this many ms later. */ late: null as null | number };
  let said = '0', at = -1e9, chain: Promise<void> = Promise.resolve();
  const handle = async (c: string): Promise<string | null> => {
    if (r.hold && c !== '\\stop_morse') await r.hold;
    if (r.silent) return null;
    if (c === 'T 0' && r.late !== null) { setTimeout(() => { said = '0'; at = performance.now(); if (!r.deaf) r.on = false; r.log.push('T 0 (late)'); }, r.late); r.late = null; return null; }
    const mem = c === 't' && performance.now() - at < 500;
    if (!mem) await new Promise((f) => setTimeout(f, lat));
    const no = r.refuse.get(c);
    if (c === 'G TUNE' && (no === undefined || no === -5)) r.on = true;
    if (c === 'T 1' || (c === 'U TUNER 1' && r.tunerKeys)) r.on = true;
    if (c.startsWith('b ') && no === undefined) r.cw = true;
    if (c === '\\stop_morse' && no === undefined) r.cw = false;
    if (c === 'T 0' && !r.deaf) r.on = false;
    if (/^T [01]$/.test(c)) { said = c.slice(2); at = performance.now(); }
    if (c === 't' && !mem && no === undefined) { said = r.on ? '1' : '0'; at = performance.now(); }
    if (c.startsWith('F ')) r.freq = Number(c.slice(2));
    r.log.push(r.on && /^(F|M|L RFPOWER|V|S) ?/.test(c) ? `${c} (on the air)` : c);
    if (r.hold && r.holdSelf && c === r.holdSelf) await r.hold; // carried out, the answer slow
    if (no !== undefined) return `x:\nRPRT ${no}\n`;
    const v = c === 't' ? `PTT: ${said}` : c === 'f' ? `Frequency: ${r.freq}` : c === 'm' ? `Mode: ${r.mode}\nPassband: 3000` : c === 'l RFPOWER' ? '0.900' : c === 'l SWR' ? '1.4' : c === 'l RFPOWER_METER_WATTS' ? '9.8' : '0';
    return `x:\n${v}\nRPRT 0\n`;
  };
  const socks = new Set<import('node:net').Socket>();
  const srv = createServer((s) => { socks.add(s); s.setEncoding('utf8'); s.on('error', () => {}); s.on('data', (d: string) => { for (const l of d.split('\n').filter(Boolean)) {
    const one = async () => { const a = await handle(l.slice(1)); if (a !== null) s.write(a); };
    if (l === '+\\stop_morse') void one(); else chain = chain.then(one);
  } }); });
  await new Promise<void>((f) => srv.listen(0, '127.0.0.1', f));
  r.port = (srv.address() as AddressInfo).port;
  const log = fresh();
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
  const rig = saveRig(log, { name: 'R', control: 'rigctld', rigctld: `127.0.0.1:${r.port}`, active: true, maxPower: 100 });
  t.after(() => { r.deaf = false; stopWatchers(log); for (const s of socks) s.destroy(); srv.close(); });
  return { r, log, rig };
}
const until = async (what: string, f: () => boolean, ms = 20_000) => { const end = Date.now() + ms; while (!f()) { assert.ok(Date.now() < end, `never: ${what}`); await new Promise((x) => setTimeout(x, 10)); } };
const onAir = (r: { log: string[] }) => r.log.filter((c) => /on the air/.test(c));

test('a radio that never unkeys, 1 to 120 ms a command: tune and rescue never take each other\'s unkey for the radio\'s word', async (t) => {
  await Promise.all([1, 5, 15, 30, 50, 80, 120].map(async (lat) => {
  const { r, log, rig } = await rigctld(t, lat);
  r.deaf = true;
  const out = await call(log, 'POST', '/api/tune', { watts: 10, seconds: 1, lo: 7_050_000, hi: 7_150_000, points: 3 });
  await new Promise((f) => setTimeout(f, 3500));
  assert.deepEqual(onAir(r), [], 'nothing is retuned and no power raised on the air');
  assert.equal(r.log.filter((c) => c === 'T 1').length, 1);
  assert.match(JSON.stringify(out), /may still be transmitting/);
  assert.equal(rigHolder(log, rig.id), 'the tune carrier', 'nothing else gets the rig');
  assert.equal(log.getState('tune.keyed'), String(rig.id), 'a restart goes on with it');
  r.deaf = false;
  await until('the rescue ends', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false);
  assert.equal(log.getState('tune.keyed'), '');
  }));
});

test('the server stops in the middle of a sweep on a deaf radio, at many moments: nothing moves on the air', async (t) => {
  await Promise.all([900, 1200, 1500, 1900, 2350, 2600, 3000].map(async (ms) => {
    const { r, log } = await rigctld(t, 15);
    const tuning = call(log, 'POST', '/api/tune', { watts: 10, seconds: 1, lo: 7_050_000, hi: 7_150_000, points: 3 });
    await new Promise((f) => setTimeout(f, ms));
    r.deaf = r.on;
    await stopTunes(4000);
    await tuning;
    assert.deepEqual(onAir(r), [], `stopped after ${ms} ms`);
  }));
});

for (const code of [-5, -11]) test(`the TUNE press answered with ${code}: ${code === -5 ? 'it may have keyed, so the rescue stays until the radio is off' : 'the radio did nothing, so its tuner stays on'}`, async (t) => {
  const { r, log, rig } = await rigctld(t);
  r.deaf = true; r.refuse.set('G TUNE', code);
  const pressing = call(log, 'POST', '/api/tune/tuner');
  await until('pressed', () => r.log.includes('G TUNE'));
  assert.equal(log.getState('tune.keyed'), String(rig.id), 'a server that dies now takes it off at its next start');
  await pressing;
  assert.equal(r.log.includes('U TUNER 0'), code === -5);
  assert.equal(rigHolder(log, rig.id), code === -5 ? 'the tuner' : undefined);
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false); assert.equal(log.getState('tune.keyed'), '');
});

test('one lost PTT answer neither ends a tune nor switches the tuner off; a tune still going after 20 s is switched off', async () => {
  const r = radio(); let n = 0;
  const flaky = { command: async (c: string) => { if (c === 't' && [3, 6].includes(++n)) throw new RigctldError('rigctld error -5', -5); if (n === 5) await r.link.command('T 0'); return r.link.command(c); } };
  const out = await pressTuner(flaky, r.wait);
  assert.deepEqual([out.keyed, out.warnings], [true, []]);
  assert.ok(!r.sent.includes('U TUNER 0'));
  const long = radio();
  await pressTuner(long.link, long.wait);
  assert.ok(long.sent.includes('U TUNER 0')); assert.equal(long.on, false);
});

test('CW stopped while its text waits behind a poll: the text never goes out', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const shared = await watcher(log, rig.id).link(), real = shared.command.bind(shared);
  let open: () => void = () => {};
  // the poll that gets in front of the text just before it is written
  shared.command = (c: string, go?: () => void) => { if (c.startsWith('b ')) { r.hold = new Promise((f) => { open = () => { r.hold = null; f(); }; }); void real('l STRENGTH'); } return real(c === 'm' ? 'm' : c, go).then((x) => (c === 'm' ? { ...x, values: { ...x.values, Mode: 'CW' }, lines: ['Mode: CW'] } : x)); };
  const sending = sendMorse(log, rig.id, { text: 'TEST' }).then(() => 'sent', (e: Error) => e.message);
  await until('the text waits', () => r.hold !== null);
  await sendMorse(log, rig.id, { stop: true });
  open();
  assert.match(await sending, /stopped meanwhile/);
  assert.ok(!r.log.includes('b TEST'), r.log.join(' | '));
});

test('a stop that passes a text already on its way is sent again after it', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const shared = await watcher(log, rig.id).link(), real = shared.command.bind(shared);
  let open: () => void = () => {}, wrote = false;
  shared.command = (c: string, go?: () => void) => real(c, go && (() => { go(); wrote = true; r.hold = new Promise((f) => { open = () => { r.hold = null; f(); }; }); })).then((x) => (c === 'm' ? { ...x, values: { ...x.values, Mode: 'CW' }, lines: ['Mode: CW'] } : x));
  const sending = sendMorse(log, rig.id, { text: 'TEST' }).then(() => 'sent', (e: Error) => e.message);
  await until('written', () => wrote);
  await sendMorse(log, rig.id, { stop: true });
  open();
  await sending;
  assert.ok(r.log.lastIndexOf('\\stop_morse') > r.log.indexOf('b TEST'), r.log.join(' | '));
});

test('a scan stopped on a link that hangs ends within seconds and frees the rig', async (t) => {
  const { r, log, rig } = await rigctld(t);
  saveMemory(log, { name: 'A', freq: 146_520_000, mode: 'FM', group: 'g' });
  const s = startScan(log, { rig: rig.id, groups: ['g'], dwellMs: 150 });
  await until('scanning', () => r.log.some((c) => c.startsWith('F ')));
  r.silent = true;
  delete process.env.W1GIV_RECEIVE_WAIT_MS; // the real 30 s
  const at = performance.now();
  await currentScan(log)!.stop();
  process.env.W1GIV_RECEIVE_WAIT_MS = '300';
  assert.ok(performance.now() - at < 12_000, `${Math.round(performance.now() - at)} ms`);
  assert.equal(s.restore?.ok, false); assert.equal(rigHolder(log, rig.id), undefined);
});

test('a memory job touches no VFO before the radio receives', async (t) => {
  const { r, log } = await rigctld(t);
  const rig = saveRig(log, { name: 'M', control: 'rigctld', rigctld: `127.0.0.1:${r.port}`, channels: 5 });
  const m = saveMemory(log, { name: 'Calling', freq: 146.52, mode: 'FM', group: 'local' });
  assignSlot(log, m.id, rig.id, 1);
  r.on = true;
  const job = startWrite(log, rig.id, {});
  await until('asked twice', () => r.log.filter((c) => c === 't').length >= 2);
  assert.deepEqual(r.log.filter((c) => c !== 't'), []);
  r.on = false;
  await until('done', () => job.status !== 'running');
  assert.deepEqual(onAir(r), []);
});

test('a carrier left on by a server that died: the rig is taken until it is off', async (t) => {
  const { r, log, rig } = await rigctld(t);
  log.setState('tune.keyed', String(rig.id)); r.on = r.deaf = true;
  const stop = tuneFeature.start!({ stations } as Config, log) as () => void;
  t.after(stop);
  assert.throws(() => acquireRig(log, rig.id, 'the scanner'), /switching a tune carrier off/);
  assert.match(JSON.stringify(await call(log, 'POST', '/api/tune/tuner')), /still switching off/);
  await until('told twice', () => r.log.filter((c) => c === 'T 0').length >= 2);
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false); assert.equal(log.getState('tune.keyed'), '');
});

test('the tuner switched on again after a noise scan keys the radio: unkeyed until the radio itself says so', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const { restoreLeftover } = await import('../src/features/noise.ts');
  log.setState('noise.restore', JSON.stringify({ rig: rig.id, at: new Date().toISOString(), before: { freq: 7_074_000, mode: 'PKTUSB', passband: 3000, tuner: '1' }, last: 7_074_000 }));
  let ignored = 0;
  const c = new RigctldClient('127.0.0.1', r.port);
  t.after(() => c.close());
  await restoreLeftover(log, async () => ({ command: async (x: string) => {
    if (x === 'T 0') { r.deaf = ignored++ < 1; }
    const a = await c.command(x);
    if (x === 'U TUNER 1') r.on = true;
    return a;
  } }));
  assert.equal(r.on, false, r.log.join(' | '));
});

test('once the rescue has the radio its unkeys make rigctld say "receiving": the tune puts nothing back on that word', async () => {
  const r = radio({ deaf: 1e9 }); let stuck = false;
  const link = { command: async (c: string) => (stuck && c === 't' ? { lines: ['0'], values: {} } as never : r.link.command(c)) };
  await runTune(link, { ...sweep, onStuck: () => { stuck = true; } }, r.wait);
  assert.deepEqual(r.sent.filter((c) => /on the air/.test(c)), []);
});

test('after a restart a radio that receives is asked and left alone', async (t) => {
  const { r, log, rig } = await rigctld(t);
  log.setState('tune.keyed', String(rig.id));
  t.after(tuneFeature.start!({ stations } as Config, log) as () => void);
  await until('forgotten', () => log.getState('tune.keyed') === '');
  assert.deepEqual(r.log, ['t']); assert.equal(rigHolder(log, rig.id), undefined);
});

test('two radios stuck at once: each has its own rescue', async () => {
  const log = {} as never, off = [0, 0];
  const link = (k: number, up: () => boolean) => async () => { if (!up()) throw new Error('refused'); return { command: async (c: string) => { if (c === 'T 0') off[k]!++; return { lines: ['0'], values: {} } as never; } }; };
  const a = keepUnkeying(log, 1, () => {}, () => {}, { everyMs: 5, link: link(0, () => off[1]! > 0) });
  await Promise.all([a, keepUnkeying(log, 2, () => {}, () => {}, { everyMs: 5, link: link(1, () => true) })]);
  assert.deepEqual(off, [1, 1]);
});

test('after a restart with the carrier still on: said once somebody can see it, and once only', async (t) => {
  const { r, log, rig } = await rigctld(t);
  log.setState('tune.keyed', String(rig.id)); r.on = r.deaf = true;
  const cfg = { stations } as Config, hub = hubFor(log, cfg), notes: string[] = [];
  hub.noteAnswer = ((_i: unknown, text: string) => { notes.push(text); }) as never;
  t.after(tuneFeature.start!(cfg, log) as () => void);
  await until('told twice', () => r.log.filter((c) => c === 'T 0').length >= 2);
  assert.deepEqual(notes, []);
  hub.instances.set('A', {} as never);
  await until('said', () => notes.length > 0);
  const n = r.log.length; await until('goes on', () => r.log.length > n + 2);
  hub.instances.clear(); r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(notes.length, 1); assert.match(notes[0]!, /Switch it off at the radio/);
});

test('a mark left on a radio no longer run through rigctld holds nothing', async (t) => {
  const { log, rig } = await rigctld(t);
  log.setState('tune.keyed', String(rig.id));
  saveRig(log, { name: 'R', control: 'manual', active: true, maxPower: 100 }, rig.id);
  t.after(tuneFeature.start!({ stations } as Config, log) as () => void);
  await until('forgotten', () => log.getState('tune.keyed') === '');
  assert.equal(rigHolder(log, rig.id), undefined);
});

// ---------- an unkey carried out late ----------

for (const late of [0, 1600, 1900, 2050, 2300]) test(`an unkey that got no answer and is carried out ${late} ms later is not taken for the radio receiving`, async (t) => {
  const { r } = await rigctld(t);
  const c = new RigctldClient('127.0.0.1', r.port);
  t.after(() => c.close());
  r.on = r.deaf = true; r.late = late;
  assert.equal(await unkeyConfirmed(c), false, r.log.join(' | '));
  assert.ok(r.log.includes('T 0 (late)'), 'it was carried out meanwhile');
  assert.ok(c.late > 0);
  r.deaf = false;
  assert.equal(await unkeyConfirmed(c), true);
  assert.equal(c.late, 0, 'the radio was seen receiving, so it is over');
});

test('an unkey without an answer counts for every connection to that rigctld, and nothing else does', async (t) => {
  const { r } = await rigctld(t);
  const a = new RigctldClient('127.0.0.1', r.port, 100), b = new RigctldClient('127.0.0.1', r.port);
  t.after(() => { a.close(); b.close(); });
  r.refuse.set('T 0', -9);
  await a.command('T 0').catch(() => {});
  assert.equal(b.late, 0, 'refused is an answer');
  r.silent = true;
  await a.command('t').catch(() => {});
  assert.equal(b.late, 0, 'a read changes nothing');
  await a.command('T 0').catch(() => {});
  assert.equal(b.late, 1);
});

test('a tune that fails before it keys reads the radio, not the memory of its own unkey, before it puts anything back', async () => {
  const r = radio({ deaf: 1e9 }); let on = false;
  // somebody holds PTT from just before the mode is set, and the mode is refused
  const link = { command: async (c: string) => {
    if (c.startsWith('M ') && !on) { on = true; await r.link.command('T 1'); throw new RigctldError('rigctld error -9', -9); }
    return r.link.command(c);
  } };
  await assert.rejects(runTune(link, sweep, r.wait));
  assert.deepEqual(r.sent.filter((c) => /on the air/.test(c)), []);
});

test('after a quick restart the last run\'s own unkey, still in rigctld\'s memory, is not taken for the radio receiving', async (t) => {
  const { r, log, rig } = await rigctld(t);
  log.setState('tune.keyed', String(rig.id)); r.on = r.deaf = true;
  const old = new RigctldClient('127.0.0.1', r.port);
  await old.command('T 0'); old.close();
  t.after(tuneFeature.start!({ stations } as Config, log) as () => void);
  await until('told again', () => r.log.filter((c) => c === 'T 0').length >= 2);
  assert.equal(log.getState('tune.keyed'), String(rig.id));
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false);
});

test('a noise scan put back later, on a radio that keys with its tuner and will not stop: held and unkeyed until it does', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const { restoreLeftover } = await import('../src/features/noise.ts');
  log.setState('noise.restore', JSON.stringify({ rig: rig.id, at: new Date().toISOString(), before: { freq: 7_074_000, mode: 'PKTUSB', passband: 3000, tuner: '1' }, last: 7_074_000 }));
  r.tunerKeys = r.deaf = true;
  await restoreLeftover(log);
  assert.equal(rigHolder(log, rig.id), 'switching a tune carrier off');
  assert.equal(r.on, true);
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false);
});

// ---------- CW ----------

const cwRig = async (t: Parameters<typeof rigctld>[0]) => { const x = await rigctld(t); x.r.mode = 'CW'; x.r.freq = 7_030_000; return x; };
const withClass = async (cls: string | undefined, f: () => Promise<void>) => {
  const was = process.env.W1GIV_LICENSE_CLASS;
  if (cls === undefined) delete process.env.W1GIV_LICENSE_CLASS; else process.env.W1GIV_LICENSE_CLASS = cls;
  try { await f(); } finally { if (was === undefined) delete process.env.W1GIV_LICENSE_CLASS; else process.env.W1GIV_LICENSE_CLASS = was; }
};

test('CW goes out only with the operator warning accepted, a readable class, and inside that class\'s part of the band', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const send = () => sendMorse(log, rig.id, { text: 'TEST' });
  log.setState('operator.ack', '');
  await assert.rejects(send(), /accept the operator warning first/);
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
  await withClass('genral', () => assert.rejects(send(), /license class that is set cannot be read/));
  await withClass('general', async () => {
    r.freq = 14_010_000;
    await assert.rejects(send(), /14\.0100 MHz is outside a General license's part of the band/);
    r.freq = 14_025_100;
    await assert.rejects(send(), /outside a General/, 'its lower side is below the edge');
    assert.ok(!r.log.some((c) => c.startsWith('b ')));
    r.freq = 14_025_200;
    assert.deepEqual(await send(), { sent: 'TEST' });
  });
  await withClass('extra', async () => { r.freq = 14_010_000; assert.deepEqual(await send(), { sent: 'TEST' }); });
  assert.equal(classAllows('Technician', 28_400_000, 150), true);
  assert.equal(classAllows('Technician', 14_030_000, 150), false);
  assert.equal(classAllows('Advanced', 14_160_000, 150), false);
});

const withTune = (t: { after: (f: () => void) => void }, log: Log) => {
  const cfg = { stations } as Config, hub = hubFor(log, cfg), notes: string[] = [];
  hub.noteAnswer = ((_i: unknown, text: string) => { notes.push(text); }) as never;
  hub.send = (async () => {}) as never;
  t.after(tuneFeature.start!(cfg, log) as () => void);
  return { hub, notes };
};

test('Halt stops the radio\'s keyer, however long ago the text went out, and once is enough', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const { hub } = withTune(t, log);
  await hub.haltAll(false);
  await sendMorse(log, rig.id, { text: 'TEST' });
  assert.ok(!r.log.includes('\\stop_morse'), 'no CW was sent before the first Halt');
  assert.equal(r.cw, true);
  await hub.haltAll(false);
  await until('stopped', () => !r.cw);
  await hub.haltAll(false);
  assert.deepEqual(await stopAllMorse(log), { stopped: 0, bad: null });
  assert.equal(r.log.filter((c) => c === '\\stop_morse').length, 1);
});

test('Halt drops a CW text that is still waiting', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const { hub } = withTune(t, log);
  let open: () => void = () => {};
  r.hold = new Promise((f) => { open = () => { r.hold = null; f(); }; });
  const sending = sendMorse(log, rig.id, { text: 'TEST' }).then(() => 'sent', (e: Error) => e.message);
  await hub.haltAll(false);
  open();
  assert.match(await sending, /stopped meanwhile/);
  assert.ok(!r.log.includes('b TEST'));
});

test('a stop for CW that fails is tried three times, then the radio is unkeyed and the operator told; the next Halt tries again', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const { hub, notes } = withTune(t, log);
  hub.instances.set('A', {} as never);
  await sendMorse(log, rig.id, { text: 'TEST' });
  r.refuse.set('\\stop_morse', -5);
  await assert.rejects(sendMorse(log, rig.id, { stop: true }), /-5/);
  assert.deepEqual(r.log.slice(-4), ['\\stop_morse', '\\stop_morse', '\\stop_morse', 'T 0']);
  hub.instances.set('A', { id: 'A' } as never);
  await hub.haltAll(false);
  await until('told', () => notes.length > 0);
  assert.match(notes[0]!, /did not take the stop for CW.*Stop it at the radio/);
  r.refuse.clear();
  await hub.haltAll(false);
  await until('stopped', () => !r.cw);
});

test('a radio that has no stop for CW is asked once, unkeyed, and not asked again', async (t) => {
  const { r, log, rig } = await cwRig(t);
  await sendMorse(log, rig.id, { text: 'TEST' });
  r.refuse.set('\\stop_morse', -11);
  assert.match((await stopAllMorse(log)).bad!, /did not take the stop/);
  assert.deepEqual(r.log.slice(-2), ['\\stop_morse', 'T 0']);
  assert.deepEqual(await stopAllMorse(log), { stopped: 0, bad: null });
});

test('a text whose answer was lost may be going out: Halt stops it too', async (t) => {
  const { r, log, rig } = await cwRig(t);
  r.refuse.set('b TEST', -5);
  await assert.rejects(sendMorse(log, rig.id, { text: 'TEST' }));
  await stopAllMorse(log);
  assert.ok(r.log.includes('\\stop_morse'));
});

// ---------- the noise scan's tuner, and the analyzer ----------

test('a radio that keys when a noise scan switches its tuner on again, and will not stop: held and unkeyed until it does', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const own = new RigctldClient('127.0.0.1', r.port);
  t.after(() => own.close());
  // the tuner was on before the scan, and this radio transmits when it is switched on
  const link = { command: async (c: string) => { const a = await own.command(c); return c === 'u TUNER' ? { lines: ['1'], values: {} } as never : a; } };
  r.tunerKeys = r.deaf = true;
  const s = startNoise(log, async () => link, [7_074_000], 5);
  await until('scanned', () => s.status !== 'scanning');
  assert.match(JSON.stringify(s.restore), /may still be transmitting/);
  assert.equal(rigHolder(log, rig.id), 'switching a tune carrier off');
  assert.equal(log.getState('tune.keyed'), String(rig.id));
  assert.ok(r.log.indexOf('T 0') < r.log.lastIndexOf('U TUNER 0'), 'unkeyed first');
  const n = r.log.filter((c) => c === 'T 0').length;
  await until('goes on', () => r.log.filter((c) => c === 'T 0').length > n);
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false); assert.equal(log.getState('tune.keyed'), '');
});

test('the analyzer measures nothing while one of the server\'s own jobs may have the radio on the air', async (t) => {
  const { log, rig } = await rigctld(t);
  const free = acquireRig(log, rig.id, 'the tuner');
  const post = async (path: string, body: unknown) => JSON.stringify(await vna.routes!.find((x) => x.method === 'POST' && x.path === path)!.handle({ cfg: { stations } as Config, log, params: {}, query: new URLSearchParams(), body: async () => body } as never).catch((e: Error) => e.message));
  log.db.exec('PRAGMA foreign_keys = OFF');
  log.db.prepare('INSERT INTO vna_profiles (antenna_id, profile, updated_at) VALUES (1, ?, ?)').run(JSON.stringify(TEMPLATES.hfWire!.profile), '2025-06-01T12:00:00Z');
  for (const [p, b] of [['/api/vna/live', { start: 7, stop: 7.3 }], ['/api/vna/calibrate', { standard: 'open' }]] as const) assert.match(await post(p, b), /the tuner has the radio/, p);
  free();
  // nor while the radio's keyer may still be sending
  const cw = await cwRig(t);
  cw.log.db.exec('PRAGMA foreign_keys = OFF');
  await sendMorse(cw.log, cw.rig.id, { text: 'TEST' });
  const live = await vna.routes!.find((x) => x.method === 'POST' && x.path === '/api/vna/live')!.handle({ cfg: { stations } as Config, log: cw.log, params: {}, query: new URLSearchParams(), body: async () => ({ start: 7, stop: 7.3 }) } as never).catch((e: Error) => e.message);
  assert.match(JSON.stringify(live), /still be sending CW/);
});

test('a stop refused for the moment is tried again, and its last-resort unkey does not forget the text', async (t) => {
  const { r, log, rig } = await cwRig(t);
  await sendMorse(log, rig.id, { text: 'TEST' });
  r.refuse.set('\\stop_morse', -9);
  assert.ok((await stopAllMorse(log)).bad);
  assert.equal(r.log.filter((c) => c === '\\stop_morse').length, 3);
  r.refuse.clear();
  assert.deepEqual(await stopAllMorse(log), { stopped: 1, bad: null });
  assert.equal(r.cw, false);
});

test('a text that passed the stop and then does not take one of its own: said, and the next Halt still stops it', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const shared = await watcher(log, rig.id).link(), real = shared.command.bind(shared);
  let open: () => void = () => {}, wrote = false;
  shared.command = (c: string, go?: () => void) => real(c, go && (() => { go(); wrote = true; r.hold = new Promise((f) => { open = () => { r.hold = null; f(); }; }); }));
  const sending = sendMorse(log, rig.id, { text: 'TEST' }).then(() => 'sent', (e: Error) => e.message);
  await until('written', () => wrote);
  assert.deepEqual(await stopAllMorse(log), { stopped: 1, bad: null }, 'before the text');
  r.refuse.set('\\stop_morse', -5);
  open();
  assert.match(await sending, /did not take the stop.*Stop it at the radio/);
  assert.equal(r.cw, true);
  r.refuse.clear();
  assert.equal((await stopAllMorse(log)).stopped, 1);
  assert.equal(r.cw, false);
});

for (const code of [-5, -11]) test(`Halt while a stuck carrier is being switched off, with CW sent before and its stop answered ${code}: the carrier is not called off`, async (t) => {
  const { r, log, rig } = await cwRig(t);
  const { hub, notes } = withTune(t, log);
  hub.instances.set('A', { id: 'A' } as never);
  await sendMorse(log, rig.id, { text: 'TEST' });
  r.refuse.set('\\stop_morse', code);
  r.on = r.deaf = true;
  rescue(log, rig.id);
  for (let i = 0; i < 4; i++) { await new Promise((f) => setTimeout(f, 370)); await hub.haltAll(false); await hub.haltEnds; }
  assert.equal(rigHolder(log, rig.id), 'switching a tune carrier off');
  assert.ok(!notes.some((n) => /answers again/.test(n)));
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false);
});

test('an unkey from another connection of ours is not taken for the radio receiving', async (t) => {
  const { r } = await rigctld(t);
  const a = new RigctldClient('127.0.0.1', r.port), b = new RigctldClient('127.0.0.1', r.port);
  r.on = r.deaf = true;
  const every = setInterval(() => { void b.command('T 0').catch(() => {}); }, 400);
  t.after(() => { clearInterval(every); a.close(); b.close(); });
  assert.equal(await unkeyConfirmed(a), false);
});

test('a link that was silent for long costs a few more readings, not one for every unkey it missed', async (t) => {
  const { r } = await rigctld(t);
  const c = new RigctldClient('127.0.0.1', r.port, 20);
  t.after(() => c.close());
  r.silent = true;
  for (let i = 0; i < 40; i++) await c.command('T 0').catch(() => {});
  assert.equal(c.late, 40);
  r.silent = false; r.log.length = 0;
  assert.equal(await unkeyConfirmed(new RigctldClient('127.0.0.1', r.port)), true);
  assert.equal(r.log.filter((x) => x === 't').length, 5);
});

test('a log that cannot be read does not end the unkeying: it goes on at the last known address', async (t) => {
  const { r, log, rig } = await rigctld(t);
  r.on = r.deaf = true;
  rescue(log, rig.id);
  await until('told', () => r.log.includes('T 0'));
  const real = log.db.prepare;
  log.db.prepare = (() => { throw Object.assign(new Error('unable to open database file'), { errcode: 14 }); }) as never;
  const n = r.log.filter((c) => c === 'T 0').length;
  await until('goes on', () => r.log.filter((c) => c === 'T 0').length > n + 2);
  assert.equal(rigHolder(log, rig.id), 'switching a tune carrier off');
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  log.db.prepare = real;
  assert.equal(r.on, false);
});

for (const how of ['scan', 'later']) test(`a busy log does not lose a radio left transmitting by the noise scan's tuner (${how})`, async (t) => {
  const { r, log, rig } = await rigctld(t);
  const { restoreLeftover } = await import('../src/features/noise.ts');
  const busy = () => { throw Object.assign(new Error('database is locked'), { errcode: 5 }); };
  const set = log.setState.bind(log); let shut = false;
  log.setState = ((k: string, v: string) => (shut ? busy() : set(k, v))) as never;
  r.tunerKeys = r.deaf = true;
  const own = new RigctldClient('127.0.0.1', r.port);
  t.after(() => own.close());
  const link = async () => ({ command: async (c: string) => { if (c === 'U TUNER 1') shut = true; const a = await own.command(c); return c === 'u TUNER' ? { lines: ['1'], values: {} } as never : a; } });
  if (how === 'scan') { const s = startNoise(log, link, [7_074_000], 5); await until('scanned', () => s.status !== 'scanning'); } else {
    set('noise.restore', JSON.stringify({ rig: rig.id, at: new Date().toISOString(), before: { freq: 7_074_000, mode: 'PKTUSB', passband: 3000, tuner: '1' }, last: 7_074_000 }));
    await restoreLeftover(log, link);
  }
  assert.equal(rigHolder(log, rig.id), 'switching a tune carrier off');
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(r.on, false);
});

test('"Stop auto TX" leaves CW alone; a Halt with no WSJT-X linked says how the CW stop went', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const { hub } = withTune(t, log), cfg = { stations } as Config;
  const halt = (body: unknown) => wsjtx.routes!.find((x) => x.method === 'POST' && x.path === '/api/wsjtx/halt')!.handle({ cfg, log, body: async () => body } as never) as Promise<unknown>;
  await sendMorse(log, rig.id, { text: 'TEST' });
  await hub.haltAll(true);
  await new Promise((f) => setTimeout(f, 100));
  assert.equal(r.cw, true);
  r.refuse.set('\\stop_morse', -5);
  assert.match(JSON.stringify(await halt({})), /did not take the stop for CW/);
  r.refuse.clear();
  assert.deepEqual(await halt({}), { ok: true });
  assert.equal(r.cw, false);
  assert.match(JSON.stringify(await halt({})), /no WSJT-X is linked now/);
});

test('the last-resort unkey for CW does not cut a call started since', async (t) => {
  const { r, log, rig } = await cwRig(t);
  const { hub } = withTune(t, log);
  await sendMorse(log, rig.id, { text: 'TEST' });
  r.refuse.set('\\stop_morse', -5);
  await hub.haltAll(false);
  hub.calls++;
  await hub.haltEnds;
  assert.ok(!r.log.includes('T 0'));
});

test('CW is stopped where it was sent, also after the rig got another address or was removed', async (t) => {
  const one = await cwRig(t), two = await cwRig(t), { log, rig } = one;
  await sendMorse(log, rig.id, { text: 'TEST' });
  saveRig(log, { name: 'R', control: 'rigctld', rigctld: `127.0.0.1:${two.r.port}`, active: true, maxPower: 100 }, rig.id);
  await sendMorse(log, rig.id, { stop: true });
  assert.equal(one.r.cw, false);
  saveRig(log, { name: 'R', control: 'rigctld', rigctld: `127.0.0.1:${one.r.port}`, active: true, maxPower: 100 }, rig.id);
  await sendMorse(log, rig.id, { text: 'TEST' });
  saveRig(log, { name: 'R', control: 'manual', active: true, maxPower: 100 }, rig.id);
  assert.equal((await stopAllMorse(log)).stopped, 1);
  assert.equal(one.r.cw, false);
});

test('CW keeps 150 Hz from the edges of the band, whatever the class', async (t) => {
  const { r, log, rig } = await cwRig(t);
  await withClass('extra', async () => {
    for (const f of [14_000_000, 7_299_900, 10_100_100]) { r.freq = f; await assert.rejects(sendMorse(log, rig.id, { text: 'TEST' }), /too close to the edge/, String(f)); }
    r.freq = 14_000_200; assert.deepEqual(await sendMorse(log, rig.id, { text: 'TEST' }), { sent: 'TEST' });
  });
  assert.equal(classAllows('Technician', 475_000, 150), false);
  assert.equal(classAllows('Novice', 146_000_000, 150), false);
  assert.equal(classAllows('Novice', 223_000_000, 150), true);
});

test('once the server is stopping no text goes out, and the analyzer waits for CW', async (t) => {
  const { log, rig } = await cwRig(t);
  assert.equal(morseSending(log), false);
  await sendMorse(log, rig.id, { text: 'TEST' });
  assert.equal(morseSending(log), true);
  assert.equal((await stopAllMorse(log, { closing: true })).stopped, 1);
  assert.equal(morseSending(log), false);
  await assert.rejects(sendMorse(log, rig.id, { text: 'TEST' }), /the server is stopping/);
});

test('Halt ends a tune that is on the air', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const { hub } = withTune(t, log);
  const tuning = call(log, 'POST', '/api/tune', { watts: 10, seconds: 4, lo: 7_050_000, hi: 7_150_000, points: 3 });
  await until('keyed', () => r.on);
  const at = performance.now();
  await hub.haltAll(false);
  await until('unkeyed', () => !r.on);
  assert.ok(performance.now() - at < 1500);
  await tuning;
  assert.equal(r.log.filter((c) => c === 'T 1').length, 1);
  assert.equal(rigHolder(log, rig.id), undefined);
});

test('a job that ends on one radio leaves the marks of a radio still stuck', async (t) => {
  const { r, log, rig } = await rigctld(t);
  const other = saveRig(log, { name: 'B', control: 'rigctld', rigctld: '127.0.0.1:1' });
  r.on = r.deaf = true;
  rescue(log, rig.id);
  rescue(log, other.id);
  saveRig(log, { name: 'B', control: 'manual' }, other.id);
  await until('B is let go', () => !rigHolder(log, other.id));
  assert.equal(log.getState('tune.keyed'), String(rig.id));
  assert.match(JSON.stringify(await call(log, 'POST', '/api/tune/tuner')), /still switching off/);
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  assert.equal(log.getState('tune.keyed'), '');
});

for (const [path, first, key] of [['/api/tune', 't', 'T 1'], ['/api/tune', 'M RTTY 0', 'T 1'], ['/api/tune/tuner', 'f', 'G TUNE'], ['/api/tune/tuner', 'U TUNER 1', 'G TUNE']] as const) test(`Halt just after ${path} was asked for (the radio is at "${first}"): nothing keys`, async (t) => {
  const { r, log, rig } = await rigctld(t);
  const { hub } = withTune(t, log);
  const cfg = { stations } as Config;
  const real = r.log.push.bind(r.log); let open: () => void = () => {}, held = false;
  // the radio is slow to answer everything after this command
  r.log.push = ((c: string) => { if (c === first && !held) { held = true; r.hold = new Promise((f) => { open = () => { r.hold = null; f(); }; }); } return real(c); }) as never;
  r.holdSelf = first;
  const asked = call(log, 'POST', path, { watts: 10, seconds: 1 });
  await until('under way', () => held);
  const halt = wsjtx.routes!.find((x) => x.method === 'POST' && x.path === '/api/wsjtx/halt')!.handle({ cfg, log, body: async () => ({}) } as never) as Promise<unknown>;
  await new Promise((f) => setTimeout(f, 50));
  open();
  assert.deepEqual(await halt, { ok: true }, 'it did end something');
  assert.match(JSON.stringify(await asked), /stopped before the radio keyed/);
  assert.ok(!r.log.includes(key), r.log.join(' | '));
  assert.equal(rigHolder(log, rig.id), undefined);
  assert.equal(hub.instances.size, 0);
  // and the next one is not held up by it
  assert.ok(!/stopped before/.test(JSON.stringify(await call(log, 'POST', '/api/tune', { watts: 10, seconds: 1 }))));
  assert.ok(r.log.includes('T 1'));
});

test('once the server is stopping no tune and no tuner starts', async (t) => {
  const { r, log } = await rigctld(t);
  await stopTunes(100, log);
  for (const p of ['/api/tune', '/api/tune/tuner']) assert.match(JSON.stringify(await call(log, 'POST', p, { watts: 10, seconds: 1 })), /the server is stopping/);
  assert.deepEqual(r.log, []);
});

test('a carrier being switched off on one radio does not stop a tune on another', async (t) => {
  const { r, log, rig } = await rigctld(t), two = await rigctld(t);
  r.on = r.deaf = true;
  rescue(log, rig.id);
  assert.match(JSON.stringify(await call(log, 'POST', '/api/tune', { watts: 10, seconds: 1 })), /still switching off/);
  saveRig(log, { name: 'B', control: 'rigctld', rigctld: `127.0.0.1:${two.r.port}`, active: true, maxPower: 100 });
  await call(log, 'POST', '/api/tune', { watts: 10, seconds: 1 });
  assert.ok(two.r.log.includes('T 1'), two.r.log.join(' | '));
  assert.equal(log.getState('tune.keyed'), String(rig.id), 'the stuck one is still remembered');
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
});

test('the last-resort unkey for CW does not follow a new text', async (t) => {
  const { r, log, rig } = await cwRig(t);
  await sendMorse(log, rig.id, { text: 'TEST' });
  r.refuse.set('\\stop_morse', -5);
  const stopping = stopAllMorse(log);
  await until('tried', () => r.log.includes('\\stop_morse'));
  await sendMorse(log, rig.id, { text: 'AGAIN' });
  await stopping;
  assert.ok(!r.log.includes('T 0'));
});

test('Stop works for CW on a rig that has since been set to manual', async (t) => {
  const { r, log, rig } = await cwRig(t);
  await sendMorse(log, rig.id, { text: 'TEST' });
  saveRig(log, { name: 'R', control: 'manual', active: true, maxPower: 100 }, rig.id);
  assert.deepEqual(await sendMorse(log, rig.id, { stop: true }), { stopped: true });
  assert.equal(r.cw, false);
  await assert.rejects(sendMorse(log, rig.id, { stop: true }), /not computer controlled/);
});

const pressHalt = (log: Log, body: unknown = {}) => (wsjtx.routes!.find((x) => x.method === 'POST' && x.path === '/api/wsjtx/halt')!.handle({ cfg: { stations } as Config, log, body: async () => body } as never) as Promise<unknown>).then((r) => JSON.stringify(r), (e: Error) => e.message);

test('Halt with no WSJT-X linked does not say ok while the radio still transmits, and says ok once it does not', async (t) => {
  const { r, log, rig } = await rigctld(t);
  withTune(t, log);
  const asked = call(log, 'POST', '/api/tune', { watts: 10, seconds: 4 });
  await until('keyed', () => r.on);
  r.deaf = true;
  assert.match(await pressHalt(log), /may still be transmitting/);
  assert.equal(r.on, true);
  await asked;
  r.deaf = false;
  await until('free', () => !rigHolder(log, rig.id));
  const again = call(log, 'POST', '/api/tune', { watts: 10, seconds: 4 });
  await until('keyed again', () => r.on);
  assert.equal(await pressHalt(log), '{"ok":true}');
  assert.equal(r.on, false);
  await again;
});

test('a Halt while the tuner is switched on: the radio is let go only after its unkey is over', async (t) => {
  const { r, log, rig } = await rigctld(t);
  withTune(t, log);
  const real = r.log.push.bind(r.log); let open: () => void = () => {}, held = false;
  r.holdSelf = 'U TUNER 1';
  r.log.push = ((c: string) => { if (c === 'U TUNER 1' && !held) { held = true; r.hold = new Promise((f) => { open = () => { r.hold = null; f(); }; }); } return real(c); }) as never;
  const asked = call(log, 'POST', '/api/tune/tuner', {});
  await until('under way', () => held);
  const halt = pressHalt(log);
  await new Promise((f) => setTimeout(f, 50));
  open();
  await asked;
  assert.equal(rigHolder(log, rig.id), undefined);
  const n = r.log.length;
  await halt;
  await new Promise((f) => setTimeout(f, 1500));
  assert.deepEqual(r.log.slice(n), [], 'nothing of the old press reaches the radio any more');
});

test('the time CW may still be sending does not add up over a contest, and a short text does not shorten a long one', async (t) => {
  const { log, rig } = await cwRig(t);
  await sendMorse(log, rig.id, { text: 'TEST '.repeat(8).trim() });
  await sendMorse(log, rig.id, { text: 'TU' });
  assert.equal(morseSending(log, 100_000), true);
  await sendMorse(log, rig.id, { stop: true });
  for (let i = 0; i < 12; i++) await sendMorse(log, rig.id, { text: 'TU 5NN' });
  assert.equal(morseSending(log, 20_000), true);
  assert.equal(morseSending(log, 60_000), false);
});

for (const key of ['T 1', 'G TUNE'] as const) test(`a Halt while "${key}" waits for its turn on the link: it is never written`, async () => {
  const r = radio(); let halted = false;
  const link = { command: async (c: string, go?: () => void) => { if (c === key) halted = true; go?.(); return r.link.command(c); } };
  await assert.rejects(key === 'T 1' ? runTune(link, { ...sweep, halted: () => halted }, r.wait) : pressTuner(link, r.wait, undefined, undefined, () => halted), /stopped before the radio keyed/);
  assert.ok(!r.sent.some((c) => c.startsWith(key)), r.sent.join(' | '));
});
