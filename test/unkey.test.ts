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
import { hubFor } from '../src/features/wsjtx.ts';
import { acquireRig, assignSlot, rigHolder, saveMemory, saveRig, sendMorse, stopWatchers, watcher } from '../src/features/rigs/index.ts';
import { RigctldClient, RigctldError } from '../src/features/rigs/rigctld.ts';
import { currentScan, startScan } from '../src/features/scanner.ts';
import { keepUnkeying, pressTuner, runTune, stopTunes, tuneFeature } from '../src/features/tune.ts';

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
  const r = { on: false, deaf: false, silent: false, refuse: new Map<string, number>(), log: [] as string[], port: 0, hold: null as null | Promise<void> };
  let said = '0', at = -1e9, freq = 7_074_000, chain: Promise<void> = Promise.resolve();
  const handle = async (c: string): Promise<string | null> => {
    if (r.hold && c !== '\\stop_morse') await r.hold;
    if (r.silent) return null;
    const mem = c === 't' && performance.now() - at < 500;
    if (!mem) await new Promise((f) => setTimeout(f, lat));
    const no = r.refuse.get(c);
    if (c === 'G TUNE' && (no === undefined || no === -5)) r.on = true;
    if (c === 'T 1') r.on = true;
    if (c === 'T 0' && !r.deaf) r.on = false;
    if (/^T [01]$/.test(c)) { said = c.slice(2); at = performance.now(); }
    if (c === 't' && !mem && no === undefined) { said = r.on ? '1' : '0'; at = performance.now(); }
    if (c.startsWith('F ')) freq = Number(c.slice(2));
    r.log.push(r.on && /^(F|M|L RFPOWER|V|S) ?/.test(c) ? `${c} (on the air)` : c);
    if (no !== undefined) return `x:\nRPRT ${no}\n`;
    const v = c === 't' ? `PTT: ${said}` : c === 'f' ? `Frequency: ${freq}` : c === 'm' ? 'Mode: PKTUSB\nPassband: 3000' : c === 'l RFPOWER' ? '0.900' : c === 'l SWR' ? '1.4' : c === 'l RFPOWER_METER_WATTS' ? '9.8' : '0';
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
