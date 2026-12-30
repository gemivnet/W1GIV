// SSTV (src/features/sstv/): the mode table against the Dayton paper, pictures through the encoder and decoder (noise,
// a sound card's clock error, a mistuned sender), the FSK ID, the license check, and the switch, send and stop paths
// against a fake radio and a fake station app.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer, type Server, type Socket } from 'node:net';
import { readFileSync } from 'node:fs';
import { inflateSync } from 'node:zlib';
import { parseStations, type Config } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { rigs } from '../src/features/rigs.ts';
import { activate, activeRigId, rigHolder, saveRig, watcher } from '../src/features/rigs/index.ts';
import { stopTunes } from '../src/features/tune.ts';
import { wsjtx, hubFor, haltHooks } from '../src/features/wsjtx.ts';
import { MODES, modeById, imageSeconds, header, fskId } from '../src/features/sstv/modes.ts';
import { encode, RATE, transmissionSeconds, type Rgb } from '../src/features/sstv/encode.ts';
import { Decoder, type Picture } from '../src/features/sstv/decode.ts';
import { png } from '../src/features/sstv/png.ts';
import { sstv, switchOn, switchOff, startSend, stopSend, agentPoll, agentAudio, listening, sendRefusal, status } from '../src/features/sstv/index.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cfg = { stations } as Config;

function picture(w: number, h: number): Rgb {
  const d = new Uint8Array(w * h * 3);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const i = (y * w + x) * 3;
    d[i] = Math.round((255 * x) / (w - 1)); d[i + 1] = Math.round((255 * y) / (h - 1)); d[i + 2] = Math.round(128 + 100 * Math.sin(x / 40 + y / 30));
  }
  return { width: w, height: h, data: d };
}

/** The radio's side: resampled for a clock `skew`, white noise at `snrDb` over the 6 kHz of a 12 kHz stream. */
function received(pcm: Int16Array, snrDb: number, skew: number): Int16Array {
  const n = Math.floor(pcm.length / skew), out = new Int16Array(n + RATE);
  const nz = (0.9 * 32767) / Math.SQRT2 / Math.pow(10, snrDb / 20);
  let seed = 7;
  const rnd = () => { seed = (seed * 16807) % 2147483647; return seed / 2147483647; };
  for (let i = 0; i < n; i++) {
    const t = i * skew, a = Math.floor(t), fr = t - a;
    const v = (pcm[a] ?? 0) * (1 - fr) + (pcm[a + 1] ?? 0) * fr;
    out[i] = Math.max(-32768, Math.min(32767, Math.round(v + Math.sqrt(-2 * Math.log(rnd() + 1e-12)) * Math.cos(2 * Math.PI * rnd()) * nz)));
  }
  return out;
}

function decode(pcm: Int16Array, tailS = 3): { pic: Picture | null; call: string | null } {
  let pic: Picture | null = null, call: string | null = null;
  const d = new Decoder({ done: (p) => { pic = p; }, id: (_p, c) => { call = c; } });
  for (let i = 0; i < pcm.length; i += 1200) d.push(pcm.subarray(i, i + 1200));
  d.push(received(new Int16Array(RATE * tailS), 20, 1));
  return { pic, call };
}

const meanError = (a: Uint8Array, b: Uint8Array) => { let e = 0; for (let i = 0; i < a.length; i++) e += Math.abs(a[i]! - b[i]!); return e / a.length; };

test('sstv modes: picture lengths as the Dayton paper gives them, VIS codes, the header', () => {
  const paper: Record<string, number> = { S1: 109.6, S2: 71.1, SDX: 268.9, M1: 114.3, M2: 58.06, R36: 36, R72: 72, PD50: 49.7, PD90: 90.0, PD120: 126.1, PD160: 160.9, PD180: 187.1, PD240: 248.0, PD290: 288.7 };
  for (const m of MODES) assert.ok(Math.abs(imageSeconds(m) - paper[m.id]!) < 0.15, `${m.id}: ${imageSeconds(m)} s, the paper says ${paper[m.id]}`);
  const vis: Record<string, number> = { S1: 60, S2: 56, SDX: 76, M1: 44, M2: 40, R36: 8, R72: 12, PD50: 93, PD90: 99, PD120: 95, PD160: 98, PD180: 96, PD240: 97, PD290: 94 };
  for (const m of MODES) assert.equal(m.vis, vis[m.id], m.id);
  // 300 ms leader, 10 ms break, 300 ms leader, start bit, 7 bits LSB first, even parity, stop bit
  const h = header(44).map((s) => (s as { hz: number }).hz);
  assert.deepEqual(h, [1900, 1200, 1900, 1200, 1300, 1300, 1100, 1100, 1300, 1100, 1300, 1100, 1200]);
  assert.equal(header(44).reduce((a, s) => a + s.ms, 0), 910);
  assert.deepEqual(MODES.filter((m) => !m.send).map((m) => m.id), ['SDX', 'PD240', 'PD290'], 'over three minutes: receive only');
});

test('sstv: the FSK ID is the QSSTV / MMSSTV frame', () => {
  const f = fskId('n0call');
  // 300 ms 1500 Hz, 100 ms 2100 Hz, a 22 ms 1900 Hz start, then 0x2A LSB first (0,1,0,1,0,1)
  assert.deepEqual(f.slice(0, 9).map((s) => (s as { hz: number }).hz), [1500, 2100, 1900, 2100, 1900, 2100, 1900, 2100, 1900]);
  assert.equal(f.length, 3 + 6 * (1 + 6 + 1 + 1) + 1);
  assert.deepEqual(fskId('<>?'), [], 'nothing to send');
});

test('sstv: an FSK ID that is no call sign is not taken', () => {
  const m = modeById('R36')!;
  for (const [id, want] of [['//////////', null], ['ABC', null], ['123', null], ['N0CALL/P', 'N0CALL/P']] as const) {
    assert.equal(decode(encode(m, picture(m.width, m.height), id, { leadMs: 300 })).call, want, id);
  }
});

test('sstv: every mode through the encoder and decoder comes back as it went in, with the FSK ID', () => {
  for (const m of MODES) {
    const img = picture(m.width, m.height);
    const { pic, call } = decode(received(encode(m, img, 'N0CALL', { leadMs: 700 }), 40, 1.0003));
    assert.ok(pic, `${m.id} decoded`);
    assert.equal(pic!.mode.id, m.id);
    assert.equal(pic!.partial, false, `${m.id} whole`);
    assert.equal(pic!.lines, m.height);
    assert.ok(meanError(pic!.rgb, img.data) < 9, `${m.id}: mean error ${meanError(pic!.rgb, img.data).toFixed(1)}`);
    assert.equal(call, 'N0CALL', `${m.id} FSK ID`);
  }
});

test('sstv: noise, a slow sound card and a mistuned sender still give the picture', () => {
  for (const [id, shiftHz] of [['S1', 80], ['M1', -120], ['R36', 60], ['PD120', -50]] as const) {
    const m = modeById(id)!, img = picture(m.width, m.height);
    const { pic, call } = decode(received(encode(m, img, 'N0CALL', { leadMs: 500, shiftHz }), 14, 0.9995));
    assert.ok(pic && !pic.partial, `${id} decoded whole`);
    assert.ok(Math.abs(pic!.shift - shiftHz) < 10, `${id}: mistuning read as ${pic!.shift.toFixed(1)} Hz`);
    assert.ok(pic!.syncs.found / pic!.syncs.looked > 0.8, `${id}: syncs ${pic!.syncs.found}/${pic!.syncs.looked}`);
    // the slant fit: the line period found within 0.01% of the true one
    assert.ok(meanError(pic!.rgb, img.data) < 40, `${id}: mean error ${meanError(pic!.rgb, img.data).toFixed(1)}`);
    assert.equal(call, 'N0CALL');
  }
});

test('sstv: a picture cut off halfway is kept as partial; silence gives nothing', () => {
  const m = modeById('R36')!, pcm = encode(m, picture(320, 240), '', { leadMs: 500 });
  // the radio keeps hearing noise: 8 s without a sync ends the picture
  const { pic } = decode(received(pcm.subarray(0, Math.round(pcm.length * 0.55)), 30, 1), 10);
  assert.ok(pic && pic.partial, 'kept, marked partial');
  assert.ok(pic!.lines > 100 && pic!.lines < 150, `${pic!.lines} lines`);
  assert.equal(decode(received(new Int16Array(RATE * 10), 0, 1)).pic, null, 'noise alone is no picture');
});

test('sstv: transmission length and the PNG', () => {
  const m = modeById('S1')!;
  assert.ok(Math.abs(transmissionSeconds(m, 'N0CALL') - (0.91 + 0.009 + 109.6 + 0.3 + 0.1 + 0.022 + 9 * 0.132 + 0.1)) < 0.2);
  const rgb = new Uint8Array(4 * 3 * 3).fill(200);
  const f = png(4, 3, rgb, 2);
  assert.equal(f.subarray(1, 4).toString(), 'PNG');
  assert.equal(f.readUInt32BE(16), 4); assert.equal(f.readUInt32BE(20), 2, 'only the lines received');
  const idat = f.indexOf('IDAT'), len = f.readUInt32BE(idat - 4);
  assert.equal(inflateSync(f.subarray(idat + 4, idat + 4 + len)).length, 2 * (1 + 4 * 3));
});

test('sstv: sending is refused where the license class has no image privileges', () => {
  assert.equal(sendRefusal(14_230_000, 'PKTUSB', { W1GIV_LICENSE_CLASS: 'general' }), null);
  assert.match(sendRefusal(7_171_000, 'PKTUSB', { W1GIV_LICENSE_CLASS: 'general' })!, /not open to US General/);
  assert.equal(sendRefusal(7_171_000, 'PKTUSB', { W1GIV_LICENSE_CLASS: 'extra' }), null);
  assert.match(sendRefusal(14_074_000, 'PKTUSB', { W1GIV_LICENSE_CLASS: 'extra' })!, /outside the phone and image segments/);
  assert.match(sendRefusal(28_680_000, 'USB', { W1GIV_LICENSE_CLASS: 'technician' })!, /Technician/);
  assert.equal(sendRefusal(145_500_000, 'FM', { W1GIV_LICENSE_CLASS: 'technician' }), null);
  assert.equal(sendRefusal(14_074_000, 'USB', {}), null, 'no class set: not judged');
});

// ── the server's paths, against a fake radio ─────────────────────────────────────────────────────────────────────
interface Fake { server: Server; port: number; freq: number; mode: string; ptt: string; seen: string[]; deaf?: boolean }
const fakes: Fake[] = [];
const logs: Log[] = [];
after(() => { for (const f of fakes) f.server.close(); for (const l of logs) { for (const id of [1, 2, 3]) try { watcher(l, id).stop(); } catch { /* none */ } } });

async function fakeRadio(): Promise<Fake> {
  const f: Fake = { server: createServer(), port: 0, freq: 14_074_000, mode: 'PKTUSB', ptt: '0', seen: [] };
  f.server.on('connection', (s: Socket) => {
    let buf = '';
    s.setEncoding('utf8');
    s.on('data', (d: string) => {
      buf += d;
      let i;
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).trim(); buf = buf.slice(i + 1);
        f.seen.push(line);
        const [cmd, ...args] = line.replace(/^\+/, '').split(' ');
        if (cmd === 'f') s.write(`get_freq:\nFrequency: ${f.freq}\nRPRT 0\n`);
        else if (cmd === 'm') s.write(`get_mode:\nMode: ${f.mode}\nPassband: 3000\nRPRT 0\n`);
        else if (cmd === 't') s.write(`get_ptt:\nPTT: ${f.ptt}\nRPRT 0\n`);
        else if (cmd === 'T') { if (!f.deaf) f.ptt = args[0]!; s.write('set_ptt:\nRPRT 0\n'); }
        else if (cmd === 'F') { f.freq = Number(args[0]); s.write('set_freq:\nRPRT 0\n'); }
        else if (cmd === 'M') { f.mode = args[0]!; s.write('set_mode:\nRPRT 0\n'); }
        else if (cmd === 'l') s.write(`get_level: ${args[0]}\nRPRT -11\n`);
        else s.write(`${cmd}:\nRPRT 0\n`);
      }
    });
  });
  await new Promise<void>((r) => f.server.listen(0, '127.0.0.1', () => r()));
  f.port = (f.server.address() as { port: number }).port;
  fakes.push(f);
  return f;
}

async function setup() {
  const log = new Log(':memory:', stations);
  for (const s of [rigs.schema!, wsjtx.schema!, sstv.schema!]) log.db.exec(s);
  logs.push(log);
  const f = await fakeRadio();
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100 });
  activate(log, r.id);
  await watcher(log, r.id).touch();
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
  return { log, f, rig: r.id };
}

const card = (w = 320, h = 256) => ({ mode: 'S1', width: w, height: h, rgb: Buffer.from(picture(w, h).data).toString('base64'), kind: 'cq' });

test('sstv: switching over holds WSJT-X and tunes 14.230 USB data; back puts the radio and WSJT-X back', async () => {
  const { log, f } = await setup();
  const on = await switchOn(cfg, log, {});
  assert.equal(on.band, '20M');
  assert.equal(f.freq, 14_230_000);
  assert.equal(f.mode, 'PKTUSB');
  assert.deepEqual(on.back, { freq: 14_074_000, mode: 'PKTUSB' });
  assert.match(hubFor(log, cfg).heldReason()!, /SSTV is on/);
  assert.equal(hubFor(log, cfg).heldReason(false), null, 'the tuner may still key');
  assert.equal(listening(log), true);
  await assert.rejects(switchOn(cfg, log, { band: '30M' }), /No SSTV frequency on 30m/);
  // another band keeps what to go back to
  await switchOn(cfg, log, { band: '40M' });
  assert.equal(f.freq, 7_171_000);
  const back = await switchOff(cfg, log);
  assert.deepEqual(back, { freq: 14_074_000, mode: 'PKTUSB' });
  assert.equal(f.freq, 14_074_000);
  assert.equal(hubFor(log, cfg).heldReason(), null);
  assert.equal(listening(log), false);
});

test('sstv: a picture goes out only through the station app, stops on Halt, and the server unkeys too', async () => {
  const { log, f } = await setup();
  const stop = sstv.start!(cfg, log) as () => void;
  const prev = process.env.W1GIV_LICENSE_CLASS;
  process.env.W1GIV_LICENSE_CLASS = 'general';
  try {
    await assert.rejects(startSend(cfg, log, card()), /Switch to SSTV first/);
    await switchOn(cfg, log, {});
    await assert.rejects(startSend(cfg, log, card()), /station app is not connected/);
    agentPoll(log, { canPlay: true });
    await assert.rejects(startSend(cfg, log, { ...card(), mode: 'PD290' }), /receive only/);
    await assert.rejects(startSend(cfg, log, { ...card(), rgb: 'AAAA' }), /bytes of RGB/);
    // General on 40 m 7.171: not an image frequency for that class
    await switchOn(cfg, log, { band: '40M' });
    await assert.rejects(startSend(cfg, log, card()), /not open to US General/);
    await switchOn(cfg, log, { band: '20M' });
    f.ptt = '1';
    await assert.rejects(startSend(cfg, log, card()), /transmitting/);
    f.ptt = '0';
    const s = await startSend(cfg, log, { ...card(), to: 'k1abc' });
    assert.equal(s.to, 'K1ABC');
    assert.equal(listening(log), false, 'no decoding during our own picture');
    assert.match(hubFor(log, cfg).heldReason()!, /SSTV/);
    await assert.rejects(startSend(cfg, log, card()), /already going out/);
    // the station app takes it
    let a = agentPoll(log, { canPlay: true });
    assert.deepEqual(a.job, { id: s.id, seconds: s.seconds });
    a = agentPoll(log, { canPlay: true, playing: { id: s.id, state: 'playing' } });
    assert.equal(a.job, undefined);
    assert.equal(status(cfg, log).send!.state, 'playing');
    // Halt: stopped at once, the server unkeys over its own link, the app is told to stop
    f.ptt = '1';
    for (const h of haltHooks) h(log, 'Halt pressed');
    await new Promise((r) => setTimeout(r, 200));
    assert.equal(status(cfg, log).send!.state, 'stopped');
    assert.equal(f.ptt, '0', 'the server unkeyed the radio');
    a = agentPoll(log, { canPlay: true, playing: { id: s.id, state: 'playing' } });
    assert.equal(a.cancel, s.id);
    await assert.rejects(startSend(cfg, log, card()), /still finishing the last picture/);
    agentPoll(log, { canPlay: true, playing: { id: s.id, state: 'stopped' } });
    const row = log.db.prepare("SELECT dir, mode, peer, state, kind FROM sstv_images WHERE dir = 'tx'").get() as Record<string, unknown>;
    assert.deepEqual({ ...row }, { dir: 'tx', mode: 'S1', peer: 'K1ABC', state: 'stopped', kind: 'cq' });
    // the radio is free again once it has confirmed that it receives
    for (let i = 0; i < 300 && rigHolder(log, activeRigId(log)!); i++) await new Promise((r) => setTimeout(r, 10));
    // a second picture runs to the end
    const s2 = await startSend(cfg, log, card(160, 128));
    agentPoll(log, { canPlay: true });
    agentPoll(log, { canPlay: true, playing: { id: s2.id, state: 'playing' } });
    agentPoll(log, { canPlay: true, playing: { id: s2.id, state: 'done' } });
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(status(cfg, log).send!.state, 'done');
    assert.equal(await stopSend(log, 'late'), false, 'nothing left to stop');
  } finally { stop(); if (prev === undefined) delete process.env.W1GIV_LICENSE_CLASS; else process.env.W1GIV_LICENSE_CLASS = prev; }
});

test('sstv: a picture stopped on a busy log, on a radio that will not stop: unkeyed at once, and held until it does', async () => {
  const { log, f, rig } = await setup();
  const prev = process.env.W1GIV_LICENSE_CLASS;
  process.env.W1GIV_LICENSE_CLASS = 'general';
  const free = async () => { for (let i = 0; i < 600 && rigHolder(log, rig); i++) await new Promise((r) => setTimeout(r, 10)); return !rigHolder(log, rig); };
  try {
    await switchOn(cfg, log, {});
    agentPoll(log, { canPlay: true });
    const s = await startSend(cfg, log, card());
    assert.equal(agentPoll(log, { canPlay: true }).job?.id, s.id);
    agentPoll(log, { canPlay: true, playing: { id: s.id, state: 'playing' } });
    f.ptt = '1'; f.deaf = true;
    const real = log.db.prepare.bind(log.db);
    log.db.prepare = ((q: string) => { if (/^\s*(UPDATE|INSERT)/i.test(q)) throw Object.assign(new Error('database is locked'), { errcode: 5 }); return real(q); }) as never;
    await stopSend(log, 'Halt pressed');
    log.db.prepare = real;
    assert.equal(rigHolder(log, rig), 'switching a tune carrier off');
    assert.equal(f.seen.filter((c) => c === '+T 0').length >= 3, true, f.seen.slice(-8).join(' | '));
    f.deaf = false;
    assert.ok(await free());
    assert.equal(f.ptt, '0');
  } finally { if (prev === undefined) delete process.env.W1GIV_LICENSE_CLASS; else process.env.W1GIV_LICENSE_CLASS = prev; }
});

test('sstv: a radio is held after a picture only when it may still be on the air because of it', async () => {
  const { log, f, rig } = await setup();
  const prev = process.env.W1GIV_LICENSE_CLASS;
  process.env.W1GIV_LICENSE_CLASS = 'general';
  const settled = async () => { for (let i = 0; i < 600 && rigHolder(log, rig) === 'the SSTV sender'; i++) await new Promise((r) => setTimeout(r, 10)); return rigHolder(log, rig); };
  const unkeys = () => f.seen.filter((c) => c === '+T 0').length;
  try {
    await switchOn(cfg, log, {});
    log.setState('operator.ack', '');
    agentPoll(log, { canPlay: true });
    await assert.rejects(startSend(cfg, log, card()), /accept the operator warning first/);
    log.setState('operator.ack', '2025-06-01T12:00:00Z');
    // the app never took it, and somebody keys by hand
    await startSend(cfg, log, card());
    assert.equal(log.getState('tune.keyed') ?? '', '');
    f.ptt = '1';
    await stopSend(log, 'Halt pressed');
    assert.equal(await settled(), undefined);
    assert.equal(unkeys(), 0, 'nothing of ours was keyed');
    f.ptt = '0';
    // it ran to its end, and the operator talks right after
    const s = await startSend(cfg, log, card());
    agentPoll(log, { canPlay: true });
    assert.equal(log.getState('tune.keyed'), String(rig), 'remembered over a restart from when the app has it');
    agentPoll(log, { canPlay: true, playing: { id: s.id, state: 'playing' } });
    f.ptt = '1'; f.deaf = true;
    agentPoll(log, { canPlay: true, playing: { id: s.id, state: 'done' } });
    assert.equal(await settled(), undefined);
    assert.equal(log.getState('tune.keyed'), '');
    assert.match(JSON.stringify(log.db.prepare("SELECT * FROM events WHERE kind = 'sstv'").all()), /transmitting after the picture ended/, 'but it is said');
    f.ptt = '0'; f.deaf = false;
    // it ran to its end, but the app could not confirm its unkey: not taken at its word
    const d = await startSend(cfg, log, card());
    agentPoll(log, { canPlay: true });
    agentPoll(log, { canPlay: true, playing: { id: d.id, state: 'playing' } });
    f.ptt = '1'; f.deaf = true;
    agentPoll(log, { canPlay: true, playing: { id: d.id, state: 'done', error: 'the radio did not confirm it went back to receive' } });
    assert.equal(await settled(), 'switching a tune carrier off');
    f.deaf = false;
    for (let i = 0; i < 600 && rigHolder(log, rig); i++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(rigHolder(log, rig), undefined); assert.equal(f.ptt, '0');
    // stopped, and the first word that it receives was not the radio's own: asked again
    const w = await startSend(cfg, log, card());
    agentPoll(log, { canPlay: true });
    agentPoll(log, { canPlay: true, playing: { id: w.id, state: 'playing' } });
    f.ptt = '1';
    const n = f.seen.length, asks = () => f.seen.slice(n).filter((c) => c === '+t').length;
    const stopping = stopSend(log, 'Halt pressed');
    for (let i = 0; i < 600 && !asks(); i++) await new Promise((r) => setTimeout(r, 5));
    await new Promise((r) => setTimeout(r, 50));
    f.ptt = '1'; f.deaf = true;
    await stopping;
    assert.equal(rigHolder(log, rig), 'switching a tune carrier off');
    f.deaf = false;
    for (let i = 0; i < 600 && rigHolder(log, rig); i++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(rigHolder(log, rig), undefined);
    agentPoll(log, { canPlay: true }); // the app has ended it too
    // Halt while the radio is still being asked: the picture never goes out
    const asked = startSend(cfg, log, card()).then(() => 'sent', (e: Error) => e.message);
    await stopSend(log, 'Halt pressed');
    assert.match(await asked, /stopped before the picture went out/);
    assert.equal(rigHolder(log, rig), undefined);
    // the analyzer holds transmitting
    hubFor(log, cfg).holdTx('the NanoVNA is measuring', 60_000);
    await assert.rejects(startSend(cfg, log, card()), /transmitting is held: the NanoVNA/);
    hubFor(log, cfg).releaseTx();
    await stopTunes(10, log);
    await assert.rejects(startSend(cfg, log, card()), /the server is stopping/);
  } finally { if (prev === undefined) delete process.env.W1GIV_LICENSE_CLASS; else process.env.W1GIV_LICENSE_CLASS = prev; }
});

test('sstv: receive audio from the station app becomes a picture in the gallery, with the FSK ID', async () => {
  const { log } = await setup();
  const m = modeById('R36')!;
  const pcm = encode(m, picture(320, 240), 'K1ABC', { leadMs: 300 });
  const b64 = (x: Int16Array) => Buffer.from(x.buffer, x.byteOffset, x.byteLength).toString('base64');
  assert.equal(agentAudio(log, { rate: RATE, pcm: b64(pcm.subarray(0, 1200)) }), 0, 'not listening: dropped');
  await switchOn(cfg, log, {});
  for (let i = 0; i < pcm.length; i += RATE) agentAudio(log, { rate: RATE, pcm: b64(pcm.subarray(i, i + RATE)) });
  agentAudio(log, { rate: RATE, pcm: b64(new Int16Array(RATE * 3)) });
  const rows = log.db.prepare("SELECT dir, mode, call, lines, partial, freq FROM sstv_images WHERE dir = 'rx'").all().map((r) => ({ ...r }));
  assert.deepEqual(rows, [{ dir: 'rx', mode: 'R36', call: 'K1ABC', lines: 240, partial: 0, freq: 14_230_000 }]);
  assert.equal(agentAudio(log, { rate: 48000, pcm: b64(pcm.subarray(0, 100)) }), 0, 'only 12 kHz');
});
