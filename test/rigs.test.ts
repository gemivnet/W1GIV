// Rigs feature: rigctld client against a fake rigctld, inventory store, CHIRP, .s1p and WSPR A/B maths.
// No network: the "rigctld" is a TCP server in this file, wspr.live is a fake fetch. Invented gear and calls only.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer, type Server, type Socket } from 'node:net';
import { readFileSync } from 'node:fs';
import { IncomingMessage, ServerResponse } from 'node:http';
import { Socket as NetSocket } from 'node:net';
import { parseStations } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { rigs } from '../src/features/rigs.ts';
import { RigctldClient, RigWatcher, parseAddress, readState, parseReply } from '../src/features/rigs/rigctld.ts';
import { parseChirp, writeChirp, csvSplit } from '../src/features/rigs/chirp.ts';
import { abStats, parseS1p, sideOf, fetchWsprSpots } from '../src/features/rigs/lab.ts';
import {
  saveRig, saveAntenna, listRigs, activate, importInventory, importChirp, exportChirp, saveMemory, assignSlot, listMemories,
  addSweep, abResult, stopWatchers, watcher, setRig, sendMorse, rigAddressError,
} from '../src/features/rigs/index.ts';
import type { Ctx } from '../src/features/types.ts';
import { Reply } from '../src/features/types.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const logs: Log[] = [];
function freshLog(): Log {
  const log = new Log(':memory:', stations);
  log.db.exec(rigs.schema!);
  logs.push(log);
  return log;
}

// ---------- a fake rigctld ----------

interface Fake { server: Server; port: number; freq: number; mode: string; levels: Record<string, string>; errors: Record<string, number>; seen: string[]; silent: boolean; morseDelayMs: number; sockets: Socket[] }
async function fakeRigctld(): Promise<Fake> {
  const f: Fake = { server: createServer(), port: 0, freq: 14_074_000, mode: 'USB', levels: { STRENGTH: '-12', RFPOWER: '0.500000' }, errors: {}, seen: [], silent: false, morseDelayMs: 0, sockets: [] };
  f.server.on('connection', (s: Socket) => {
    f.sockets.push(s);
    let buf = '';
    s.setEncoding('utf8');
    s.on('data', (d: string) => {
      buf += d;
      let i;
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).trim();
        buf = buf.slice(i + 1);
        f.seen.push(line);
        if (f.silent) continue;
        const [cmd, ...args] = line.replace(/^\+/, '').split(' ');
        if (cmd === 'l' && f.errors[args[0]!] !== undefined) s.write(`get_level: ${args[0]}\nRPRT ${f.errors[args[0]!]}\n`);
        else if (cmd === 'b') setTimeout(() => s.write(`send_morse: ${args.join(' ')}\nRPRT 0\n`), f.morseDelayMs);
        else if (cmd === '\\stop_morse') s.write('stop_morse:\nRPRT 0\n');
        else if (cmd === 'f') s.write(`get_freq:\nFrequency: ${f.freq}\nRPRT 0\n`);
        else if (cmd === 'm') s.write(`get_mode:\nMode: ${f.mode}\nPassband: 2400\nRPRT 0\n`);
        else if (cmd === 't') s.write('get_ptt:\nPTT: 0\nRPRT 0\n');
        else if (cmd === 'l') s.write(f.levels[args[0]!] !== undefined ? `get_level: ${args[0]}\n${f.levels[args[0]!]}\nRPRT 0\n` : `get_level: ${args[0]}\nRPRT -11\n`);
        else if (cmd === 'F') { f.freq = Number(args[0]); s.write(`set_freq: ${args[0]}\nRPRT 0\n`); }
        else if (cmd === 'M') { f.mode = args[0]!; s.write(`set_mode: ${args.join(' ')}\nRPRT 0\n`); }
        else if (cmd === 'L') { f.levels[args[0]!] = Number(args[1]).toFixed(6); s.write(`set_level: ${args.join(' ')}\nRPRT 0\n`); }
        else s.write(`${cmd}:\nRPRT -4\n`);
      }
    });
  });
  await new Promise<void>((r) => f.server.listen(0, '127.0.0.1', r));
  f.port = (f.server.address() as { port: number }).port;
  return f;
}
/** A port with nothing listening on it. */
async function deadPort(): Promise<number> {
  const s = createServer();
  await new Promise<void>((r) => s.listen(0, '127.0.0.1', r));
  const port = (s.address() as { port: number }).port;
  await new Promise<void>((r) => s.close(() => r()));
  return port;
}

const fakes: Fake[] = [];
after(() => { for (const f of fakes) f.server.close(); for (const l of logs) { stopWatchers(l); l.close(); } });

// ---------- rigctld client ----------

test('rigctld reply parsing', () => {
  assert.deepEqual(parseReply(['get_freq:', 'Frequency: 7074000', 'RPRT 0']).values, { Frequency: '7074000' });
  assert.deepEqual(parseReply(['get_level: STRENGTH', '-49', 'RPRT 0']).lines, ['-49']);
  assert.throws(() => parseReply(['get_level: SWR', 'RPRT -11']), /not available/);
  assert.deepEqual(parseAddress('pi.lan'), { host: 'pi.lan', port: 4532 });
  assert.deepEqual(parseAddress('192.0.2.7:4533'), { host: '192.0.2.7', port: 4533 });
  assert.deepEqual(parseAddress('[fd00::7]:4534'), { host: 'fd00::7', port: 4534 });
  assert.equal(parseAddress(''), null);
  assert.equal(parseAddress('a b'), null);
});

test('rigctld client reads state, remembers what the rig cannot do, and sets freq/mode', async () => {
  const f = await fakeRigctld(); fakes.push(f);
  const c = new RigctldClient('127.0.0.1', f.port, 1000);
  const skip = new Set<string>();
  const s = await readState(c, skip, 100);
  assert.deepEqual(s, { freq: 14_074_000, mode: 'USB', passband: 2400, ptt: false, strength: -12, powerLevel: 0.5, power: 50 });
  assert.deepEqual([...skip], ['swr']);
  f.seen.length = 0;
  await readState(c, skip, 100);
  assert.ok(!f.seen.includes('+l SWR'), 'an unsupported level is not asked again');
  await c.command('F 7030000');
  await c.command('M CW 0');
  assert.equal(f.freq, 7_030_000);
  assert.equal(f.mode, 'CW');
  c.close();
});

test('rigctld: only "not available" (-11) and "not implemented" (-4) are remembered, and a reconnect asks again', async () => {
  const f = await fakeRigctld(); fakes.push(f);
  const c = new RigctldClient('127.0.0.1', f.port, 1000);
  const skip = new Set<string>();
  f.errors = { STRENGTH: -9, RFPOWER: -5 }; // a busy rig and a CI-V timeout: one-off errors
  const s = await readState(c, skip, 100);
  assert.equal(s.strength, undefined);
  assert.deepEqual([...skip], ['swr'], 'only the -11 read is skipped');
  f.errors = {};
  assert.equal((await readState(c, skip, 100)).strength, -12, 'a one-off error is asked again next time');
  c.close();

  const w = new RigWatcher(1, () => ({ id: 1, address: `127.0.0.1:${f.port}`, maxPower: 100, control: 'rigctld' }), { pollMs: 1000, timeoutMs: 500, idleMs: 0, retryMs: 0 });
  await w.poll();
  assert.equal(w.state.swr, undefined, 'SWR is not available on this connection');
  f.levels.SWR = '1.300000';
  await w.poll();
  assert.equal(w.state.swr, undefined, 'still skipped on the same connection');
  for (const sock of f.sockets) sock.destroy(); // the Pi restarts rigctld (maybe with another radio behind it)
  await new Promise((r) => setTimeout(r, 50));
  await w.poll();
  assert.equal(w.state.swr, 1.3, 'a reconnect clears the skip list');
  w.stop();
});

test('rigctld: refused connection and silence are errors, not crashes', async () => {
  const c = new RigctldClient('127.0.0.1', await deadPort(), 500);
  await assert.rejects(c.command('f'), /connection refused/);
  const f = await fakeRigctld(); fakes.push(f);
  f.silent = true;
  const s = new RigctldClient('127.0.0.1', f.port, 300);
  await assert.rejects(s.command('f'), /timeout/);
  f.silent = false;
  assert.equal((await s.command('f')).values.Frequency, '14074000', 'reconnects after a timeout');
  s.close();
});

test('watcher: online, offline, manual, unconfigured; stops when nobody watches', async () => {
  const f = await fakeRigctld(); fakes.push(f);
  let t = { id: 1, address: `127.0.0.1:${f.port}`, maxPower: 100, control: 'rigctld' };
  const w = new RigWatcher(1, () => t, { pollMs: 50, timeoutMs: 500, idleMs: 120, retryMs: 0 });
  const seen: string[] = [];
  const unsub = w.subscribe((s) => seen.push(s.status));
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(w.state.status, 'online');
  assert.equal(w.state.freq, 14_074_000);
  t = { ...t, address: `127.0.0.1:${await deadPort()}` };
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(w.state.status, 'offline');
  assert.match(w.state.error!, /refused/);
  t = { ...t, control: 'manual' };
  await new Promise((r) => setTimeout(r, 120));
  assert.equal(w.state.status, 'manual');
  t = { ...t, control: 'rigctld', address: '' };
  await new Promise((r) => setTimeout(r, 120));
  assert.equal(w.state.status, 'unconfigured');
  unsub();
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(w.running, false, 'polling stops once nobody is watching');
  assert.ok(seen.includes('online') && seen.includes('offline'));
});

// ---------- inventory ----------

test('inventory: CRUD, active rig, presets, import upserts by name', () => {
  const log = freshLog();
  const ant = saveAntenna(log, { name: 'Test dipole', type: 'Dipole', bands: '40m, 20m', status: 'up' });
  assert.deepEqual(ant.bands, ['40m', '20m']);
  const a = saveRig(log, { name: 'Example HF-100', maker: 'Example', model: 'HF-100', kind: 'transceiver', bands: ['20m'], modes: ['usb', 'cw'], maxPower: 100, control: 'rigctld', rigctld: '', preset: { antennaId: ant.id, power: 50 } });
  assert.deepEqual(a.modes, ['USB', 'CW']);
  assert.equal(a.preset.antenna, 'Test dipole');
  const b = saveRig(log, { name: 'Boat anchor', control: 'manual' });
  assert.throws(() => saveRig(log, { name: '' }), /name is required/);
  assert.throws(() => saveRig(log, { name: 'x', control: 'telepathy' }), /control must be/);
  assert.throws(() => saveRig(log, { name: 'x', rigctld: 'not an address' }), /host or host:port/);
  activate(log, a.id);
  activate(log, b.id);
  assert.deepEqual(listRigs(log).filter((r) => r.active).map((r) => r.id), [b.id], 'one active rig at a time');
  const edited = saveRig(log, { rigctld: '192.0.2.10:4532' }, a.id);
  assert.equal(edited.rigctld, '192.0.2.10:4532');
  assert.equal(edited.name, 'Example HF-100', 'a partial update keeps the other fields');
  log.db.prepare('DELETE FROM rigs_antennas WHERE id = ?').run(ant.id);
  assert.equal(listRigs(log).find((r) => r.id === a.id)!.preset.antennaId, null, 'deleting an antenna clears presets');

  const res = importInventory(log, {
    antennas: [{ name: 'Loop', bands: ['20m'] }],
    rigs: [{ name: 'Example HF-100', notes: 'updated' }, { name: 'New rig', control: 'manual', preset: { antenna: 'Loop', power: 5 }, active: true }],
  });
  assert.deepEqual(res.rigs, { added: 1, updated: 1 });
  assert.equal(listRigs(log).find((r) => r.name === 'Example HF-100')!.notes, 'updated');
  assert.equal(listRigs(log).find((r) => r.active)!.name, 'New rig');
  assert.deepEqual(importInventory(log, [{ name: 'Another' }]).rigs, { added: 1, updated: 0 }, 'a bare list means rigs');
  assert.throws(() => importInventory(log, { rigs: [{ name: 'Bad', preset: { antenna: 'Nope' } }] }), /no antenna named/);
  assert.equal(listRigs(log).filter((r) => r.name === 'Bad').length, 0, 'a failed import changes nothing');
});

test('QSO counts per rig come from MY_RIG in the log', () => {
  const log = freshLog();
  const r = saveRig(log, { name: 'Example HF-100', model: 'HF-100' });
  const t = new Date().toISOString();
  const ins = log.db.prepare(`INSERT INTO qsos (station, call, band, mode, mode_group, ts, source, fields, defaults, created_at, updated_at)
    VALUES ('home', ?, '20m', 'FT8', 'DATA', ?, 'test', ?, ?, ?, ?)`);
  ins.run('K1ABC', '2025-01-01T00:00:00Z', JSON.stringify({ MY_RIG: 'HF-100' }), '{}', t, t);
  ins.run('K1ABD', '2025-01-02T00:00:00Z', '{}', JSON.stringify({ MY_RIG: 'hf-100' }), t, t);
  const got = listRigs(log).find((x) => x.id === r.id)!;
  assert.equal(got.qsos.count, 2);
  assert.equal(got.qsos.last, '2025-01-02T00:00:00Z');
});

test('set freq/mode through the API path, offline is a 503 not a crash', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100 });
  const st = await setRig(log, r.id, { freq: 7.074, mode: 'pktusb' });
  assert.equal(f.freq, 7_074_000);
  assert.equal(f.mode, 'PKTUSB');
  assert.equal(st.status, 'online');
  assert.equal(st.power, 50);
  watcher(log, r.id).stop();

  const dead = saveRig(log, { name: 'Off', control: 'rigctld', rigctld: `127.0.0.1:${await deadPort()}` });
  const out = await call(log, 'POST', `/api/rigs/${dead.id}/set`, { freq: 14_074_000 });
  assert.equal(out.status, 503);
  const state = await call(log, 'GET', `/api/rigs/${dead.id}/state`);
  assert.equal((state.body as { status: string }).status, 'offline');
  const manual = saveRig(log, { name: 'Manual', control: 'manual' });
  assert.equal((await call(log, 'POST', `/api/rigs/${manual.id}/set`, { freq: 7e6 })).status, 400);
  assert.equal(((await call(log, 'GET', `/api/rigs/${manual.id}/state`)).body as { status: string }).status, 'manual');
  const unconf = saveRig(log, { name: 'No Pi yet', control: 'rigctld', rigctld: '' });
  assert.equal(((await call(log, 'GET', `/api/rigs/${unconf.id}/state`)).body as { status: string }).status, 'unconfigured');
  assert.equal((await call(log, 'GET', '/api/rigs/active/state')).status, 404);
  assert.equal((await call(log, 'GET', '/api/rigs/999')).status, 404);
});

test('SSE stream sends the rig state and stops polling when the client leaves', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, active: true });
  const { req, res, chunks } = fakeHttp();
  await call(log, 'GET', '/api/rigs/active/stream', undefined, { req, res });
  await new Promise((ok) => setTimeout(ok, 300));
  const events = chunks.join('').split('\n\n').filter((c) => c.startsWith('data: ')).map((c) => JSON.parse(c.slice(6)));
  assert.ok(events.some((e) => e.status === 'online' && e.freq === 14_074_000 && e.id === r.id), JSON.stringify(events));
  req.emit('close');
  await new Promise((ok) => setTimeout(ok, 5300 + 1200));
  assert.equal(watcher(log, r.id).running, false);
});

// ---------- memories ----------

const CHIRP = `Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE
0,CALLING,146.520000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,"simplex, national",,,,
1,RPT1,147.090000,+,0.600000,Tone,107.2,107.2,023,NN,023,Tone->Tone,NFM,5.00,,,,,,,
2,RPT2,443.500000,-,5.000000,TSQL,88.5,100.0,023,NN,023,Tone->Tone,FM,5.00,,,,,,,
3,SPLIT,145.000000,split,145.600000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,,,,,
4,,0,,0,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,,,,,
`;

test('CHIRP CSV parse and write', () => {
  assert.deepEqual(csvSplit('a,"b, c","d ""e"""'), ['a', 'b, c', 'd "e"']);
  const got = parseChirp(CHIRP);
  assert.equal(got.length, 4);
  assert.deepEqual(got[0], { name: 'CALLING', freq: 146_520_000, mode: 'FM', offset: 0, toneMode: '', tone: null, group: 'Simplex', notes: 'simplex, national', location: 0 });
  assert.equal(got[1]!.offset, 600_000);
  assert.equal(got[1]!.tone, 107.2);
  assert.equal(got[1]!.mode, 'FM');
  assert.equal(got[2]!.offset, -5_000_000);
  assert.equal(got[2]!.tone, 100, 'TSQL uses cToneFreq');
  assert.equal(got[3]!.offset, 600_000, 'split: offset = TX - RX');
  const back = parseChirp(writeChirp(got.map((g, i) => ({ ...g, location: i }))));
  assert.deepEqual(back, got);
  assert.deepEqual(parseChirp('not,a,chirp\n1,2,3'), []);
});

const CHIRP_RISKY = `Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE
5,WX,162.550000,off,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,weather,,,,
6,DTCSRPT,442.100000,+,5.000000,DTCS,88.5,88.5,047,NR,047,Tone->Tone,FM,5.00,,,,,,,
7,CROSS,146.700000,-,0.600000,Cross,88.5,88.5,023,NN,023,Tone->DTCS,FM,5.00,,,,,,,
8,BADSPLIT,146.000000,split,151.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,,,,,
`;

test('CHIRP: Duplex off is kept as receive only, DTCS and Cross go into the notes, an out-of-band split is refused', () => {
  const rejected: string[] = [];
  const got = parseChirp(CHIRP_RISKY, rejected);
  assert.deepEqual(got.map((g) => g.name), ['WX', 'DTCSRPT', 'CROSS']);
  assert.equal(rejected.length, 1);
  assert.match(rejected[0]!, /BADSPLIT.*151\.0000 MHz is outside the amateur bands/);
  assert.equal(got[0]!.notes, 'RX only (CHIRP Duplex off); weather');
  assert.equal(got[0]!.location, 5);
  assert.equal(got[1]!.notes, 'CHIRP tone mode DTCS 047 NR');
  assert.equal(got[1]!.toneMode, '');
  assert.equal(got[2]!.notes, 'CHIRP tone mode Cross Tone->DTCS');
  // written back out, Duplex off survives and nothing is doubled
  const back = parseChirp(writeChirp(got.map((g) => ({ ...g, location: g.location ?? 0 }))));
  assert.match(writeChirp([{ ...got[0]!, location: 5 }]).split('\r\n')[1]!, /^5,WX,162\.550000,off,/);
  assert.deepEqual(back.map((b) => b.notes), got.map((g) => g.notes));
  const log = freshLog();
  const r = importChirp(log, CHIRP_RISKY);
  assert.equal(r.added, 3);
  assert.equal(r.rejected.length, 1);
});

test('channel numbers start at 1 and stay inside the radio', () => {
  const log = freshLog();
  const radio = saveRig(log, { name: 'Handheld', control: 'manual', channels: 3 });
  const m = saveMemory(log, { name: 'Test simplex', freq: 446.0, mode: 'FM' });
  assert.throws(() => assignSlot(log, m.id, radio.id, 0), /channels start at 1/);
  assert.throws(() => assignSlot(log, m.id, radio.id, -2), /channels start at 1/);
  assert.throws(() => assignSlot(log, m.id, radio.id, 4), /outside the radio's 3 channels/);
  assert.deepEqual(assignSlot(log, m.id, radio.id, 3), { rig: radio.id, channel: 3 });
});

test('memories: CRUD, radio channel plans, CHIRP import dedupes, export per radio', () => {
  const log = freshLog();
  const radio = saveRig(log, { name: 'Handheld', control: 'manual', channels: 5 });
  // the CSV Location is kept as the channel; Location 0 is not a channel, so CALLING takes the next free one
  assert.deepEqual(importChirp(log, CHIRP, { rig: radio.id }), { rows: 4, added: 4, skipped: 0, rejected: [], moved: [{ name: 'CALLING', location: 0, channel: 4 }] });
  assert.equal(importChirp(log, CHIRP).added, 0, 'the same file twice adds nothing');
  assert.equal(listMemories(log).length, 4);
  assert.deepEqual(listMemories(log).find((m) => m.name === 'RPT1')!.radios, [{ rig: radio.id, channel: 1 }]);
  assert.deepEqual(listMemories(log).find((m) => m.name === 'SPLIT')!.radios, [{ rig: radio.id, channel: 3 }]);
  const m = saveMemory(log, { name: 'Test simplex', freq: 446.0, mode: 'fm', group: 'Simplex' });
  assert.equal(m.freq, 446_000_000);
  assert.equal(m.mode, 'FM');
  assert.throws(() => assignSlot(log, m.id, radio.id, 1), /already used/);
  assert.deepEqual(assignSlot(log, m.id, radio.id), { rig: radio.id, channel: 5 });
  const m2 = saveMemory(log, { name: 'Second', freq: 145_550_000 });
  assert.throws(() => assignSlot(log, m2.id, radio.id), /outside the radio's 5 channels/);
  log.db.prepare('DELETE FROM rigs_memories WHERE name = ?').run('SPLIT');
  assert.deepEqual(assignSlot(log, m2.id, radio.id), { rig: radio.id, channel: 3 });
  const edited = saveMemory(log, { offset: 0.6, tone: 100 }, m.id);
  assert.equal(edited.offset, 600_000);
  assert.equal(edited.toneMode, 'Tone');
  assert.equal(edited.name, 'Test simplex');
  const csv = exportChirp(log, { rig: radio.id });
  assert.deepEqual(parseChirp(csv).map((x) => x.name), ['RPT1', 'RPT2', 'Second', 'CALLING', 'Test simplex']);
  assert.match(csv.split('\r\n')[1]!, /^1,RPT1,/);
  assert.equal(parseChirp(exportChirp(log)).length, 5);
});

// ---------- antenna lab ----------

const S1P = `! NanoVNA export
# MHz S RI R 50
14.0 0.2 0.0
14.1 0.1 0.0
14.2 0.0 0.05
14.3 0.15 0.0
`;

test('.s1p sweeps are parsed and stored per antenna', () => {
  const pts = parseS1p(S1P);
  assert.equal(pts.length, 4);
  assert.equal(pts[0]![0], 14);
  assert.equal(pts[0]![1], 1.5);
  assert.ok(Math.abs(pts[2]![1] - 1.105) < 0.01);
  const db = parseS1p('# Hz S DB R 50\n7000000 -20 0\n7100000 -10 0\n');
  assert.equal(db[0]![0], 7);
  assert.ok(Math.abs(db[0]![1] - 1.222) < 0.01);
  const log = freshLog();
  const ant = saveAntenna(log, { name: 'Test dipole' });
  const s = addSweep(log, ant.id, S1P, { name: 'dipole.s1p', taken: '2025-03-01T12:00:00Z' });
  assert.equal(s.label, 'Mar 01');
  assert.equal(s.points.length, 4);
  assert.throws(() => addSweep(log, ant.id, 'hello'), /Touchstone/);
});

const spot = (time: string, rx: string, snr: number, power = 23, distance = 1000) => ({ time, rx, snr, power, distance });

test('WSPR A/B: sides, power-normalised SNR over common reporters, hourly deltas', () => {
  const def = { start: '2025-03-01T00:00:00Z', days: 4, method: 'sequential' as const };
  assert.equal(sideOf(new Date('2025-03-01T23:00:00Z'), def), 0);
  assert.equal(sideOf(new Date('2025-03-02T01:00:00Z'), def), 1);
  assert.equal(sideOf(new Date('2025-03-03T01:00:00Z'), def), 0);
  const alt = { ...def, method: 'alternating' as const };
  assert.equal(sideOf(new Date('2025-03-01T10:04:00Z'), alt), 0);
  assert.equal(sideOf(new Date('2025-03-01T10:14:00Z'), alt), 1);
  const r = abStats([
    spot('2025-03-01 12:00:00', 'K1AAA', -10), spot('2025-03-01 12:10:00', 'K1AAA', -12),
    spot('2025-03-02 12:00:00', 'K1AAA', -15), // B, same hour: A median -11, B -15 => +4
    spot('2025-03-01 13:00:00', 'K1BBB', -20, 23, 5000),
    spot('2025-03-02 13:00:00', 'K1BBB', -14, 30), // B at 30 dBm: normalised -44 vs A -43 => +1
    spot('2025-03-02 14:00:00', 'K1CCC', -5), // B only
    spot('2025-02-28 12:00:00', 'K1AAA', 10), // before the test: ignored
  ], def);
  assert.deepEqual(r.spots, [3, 3]);
  assert.deepEqual(r.reporters, [2, 3]);
  assert.equal(r.common, 2);
  assert.equal(r.snrDelta, 2.5);
  assert.deepEqual(r.bestDx, [5000, 1000]);
  assert.equal(r.hourly[12], 4);
  assert.equal(r.hourly[13], 1);
  assert.equal(r.hourly[14], null);
});

test('wspr.live fetch: query shape, parse, cached result in the test row', async () => {
  let asked = '';
  const fake = (async (url: string | URL) => {
    asked = decodeURIComponent(String(url));
    return new Response(JSON.stringify({ meta: [], data: [['2025-03-01 12:00:00', 'K1AAA', -10, 23, 900], ['2025-03-02 12:00:00', 'K1AAA', -13, 23, 900]] }));
  }) as typeof fetch;
  const spots = await fetchWsprSpots('N0CALL', 14, new Date('2025-03-01T00:00:00Z'), new Date('2025-03-03T00:00:00Z'), fake);
  assert.equal(spots.length, 2);
  assert.match(asked, /tx_sign = 'N0CALL' AND band = 14 AND time >= '2025-03-01 00:00:00' AND time < '2025-03-03 00:00:00'/);
  await assert.rejects(fetchWsprSpots("N0CALL' OR 1=1", 14, new Date(), new Date(), fake), /not a callsign/);

  const log = freshLog();
  const a = saveAntenna(log, { name: 'A' }), b = saveAntenna(log, { name: 'B' });
  log.db.prepare(`INSERT INTO rigs_abtests (a, b, band, method, start, days, callsign, created_at) VALUES (?, ?, '20 M', 'sequential', '2025-03-01T00:00:00.000Z', 2, 'N0CALL', '')`).run(a.id, b.id);
  let calls = 0;
  const counting = (async (u: string | URL) => { calls++; return fake(u); }) as typeof fetch;
  const r1 = await abResult(log, 1, counting);
  assert.equal(r1.finished, true);
  assert.equal(r1.result!.snrDelta, 3);
  await abResult(log, 1, counting);
  assert.equal(calls, 1, 'a finished test is fetched once');
  const failing = (async () => new Response('nope', { status: 500 })) as typeof fetch;
  log.db.prepare(`INSERT INTO rigs_abtests (a, b, band, method, start, days, callsign, created_at) VALUES (?, ?, '20 M', 'sequential', '2025-03-01T00:00:00.000Z', 2, 'N0CALL', '')`).run(a.id, b.id);
  const r2 = await abResult(log, 2, failing);
  assert.match(r2.error!, /HTTP 500/);
  assert.equal(r2.result, null);
});

// ---------- safety of set, morse and addresses ----------

test('set: frequency 100 kHz to 10 GHz, passband 0 to 20000 Hz', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}` });
  await assert.rejects(setRig(log, r.id, { freq: 99_999 }), /outside 100 kHz to 10 GHz/, '99999 Hz is not taken as MHz either');
  await assert.rejects(setRig(log, r.id, { freq: 10_000_000_001 }), /outside 100 kHz to 10 GHz/);
  await assert.rejects(setRig(log, r.id, { mode: 'USB', passband: 20_001 }), /passband must be 0 to 20000/);
  await assert.rejects(setRig(log, r.id, { mode: 'USB', passband: -1 }), /passband must be 0 to 20000/);
  await assert.rejects(setRig(log, r.id, { mode: 'USB', passband: 2.5 }), /passband/);
  assert.equal(f.seen.filter((c) => /^\+[FM] /.test(c)).length, 0, 'nothing reached the rig');
  await setRig(log, r.id, { freq: 100_000, mode: 'AM', passband: 6000 });
  assert.equal(f.freq, 100_000);
  assert.ok(f.seen.includes('+M AM 6000'));
  assert.equal((await call(log, 'POST', `/api/rigs/${r.id}/set`, { freq: 50 })).status, 200, '50 is MHz');
  assert.equal((await call(log, 'POST', `/api/rigs/${r.id}/set`, { freq: 20e9 })).status, 400);
  watcher(log, r.id).stop();
});

test('morse: only in CW inside an amateur band, one send at a time per rig, stop always works', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}` });
  f.freq = 14_030_000; f.mode = 'USB';
  await assert.rejects(sendMorse(log, r.id, { text: 'N0CALL' }), /in USB, not CW/);
  f.mode = 'CW'; f.freq = 13_900_000;
  await assert.rejects(sendMorse(log, r.id, { text: 'N0CALL' }), /13\.9000 MHz, outside the amateur bands/);
  f.freq = 14_030_000;
  assert.deepEqual(await sendMorse(log, r.id, { text: 'cq n0call' }), { sent: 'CQ N0CALL' });
  f.mode = 'CWR';
  f.morseDelayMs = 200;
  const first = sendMorse(log, r.id, { text: 'TEST' });
  await new Promise((ok) => setTimeout(ok, 20));
  await assert.rejects(sendMorse(log, r.id, { text: 'AGAIN' }), /busy: another morse send/);
  assert.deepEqual(await sendMorse(log, r.id, { stop: true }), { stopped: true });
  assert.deepEqual(await first, { sent: 'TEST' });
  assert.equal(f.seen.filter((c) => c.startsWith('+b ')).length, 2);
  f.mode = 'FM';
  assert.equal((await call(log, 'POST', `/api/rigs/${r.id}/morse`, { text: 'TEST' })).status, 400);
  watcher(log, r.id).stop();
});

test('rigctld addresses saved through the API must be on the shack LAN', async () => {
  const bad = ['127.0.0.1:4532', '127.8.9.1:4532', 'localhost:4532', '[::1]:4532', '0.0.0.0:4532', '172.17.0.1:4532', '172.31.255.1:4532',
    '169.254.1.1:4532', '192.168.1.20:0', '192.168.1.20:70000', '192.168.1.20', 'pi.example.com:4532', '8.8.8.8:4532', 'rigctld:4532', '[fe80::1]:4532', '172.32.0.1:4532'];
  for (const a of bad) assert.ok(rigAddressError(a), `${a} should be refused`);
  const good = ['192.168.1.20:4532', '10.0.0.5:4533', 'shackpi.lan:4532', 'shack-pi.local:4532', '[fd00::7]:4534'];
  for (const a of good) assert.equal(rigAddressError(a), null, `${a} should be fine`);
  const log = freshLog();
  const post = await call(log, 'POST', '/api/rigs', { name: 'Example HF-100', control: 'rigctld', rigctld: '127.0.0.1:4532' });
  assert.equal(post.status, 400);
  assert.match((post.body as { error: string }).error, /loopback/);
  const ok = await call(log, 'POST', '/api/rigs', { name: 'Example HF-100', control: 'rigctld', rigctld: 'shackpi.lan:4532' });
  assert.equal(ok.status, 200);
  const id = (ok.body as { id: number }).id;
  assert.equal((await call(log, 'PUT', `/api/rigs/${id}`, { rigctld: '172.18.0.2:4532' })).status, 400);
  assert.equal((await call(log, 'PUT', `/api/rigs/${id}`, { notes: 'renamed' })).status, 200, 'other edits do not re-check the address');
  assert.equal((await call(log, 'POST', '/api/rigs/import', [{ name: 'Second', rigctld: 'localhost:4532' }])).status, 400);
});

// ---------- route helper ----------

function fakeHttp() {
  const req = new IncomingMessage(new NetSocket());
  const res = new ServerResponse(req);
  const chunks: string[] = [];
  res.write = ((c: string | Buffer) => { chunks.push(String(c)); return true; }) as typeof res.write;
  return { req, res, chunks };
}

async function call(log: Log, method: string, path: string, body?: unknown, http = fakeHttp()): Promise<{ status: number; body: unknown }> {
  const url = new URL(path, 'http://local');
  for (const r of rigs.routes!) {
    if (r.method !== method) continue;
    const m = typeof r.path === 'string' ? (r.path === url.pathname ? { groups: {} } : null) : url.pathname.match(r.path);
    if (!m) continue;
    const ctx = { cfg: { stations } as never, log, req: http.req, res: http.res, url, params: { ...(m.groups ?? {}) }, body: async () => body } as Ctx;
    const out = await r.handle(ctx);
    if (out instanceof Reply) return { status: out.status, body: out.body };
    return { status: 200, body: out };
  }
  return { status: 404, body: null };
}

test('set power: watts become the RFPOWER level, bounded by the rig max', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100 });
  const st = await setRig(log, r.id, { power: 25 });
  assert.ok(f.seen.includes('+L RFPOWER 0.250'));
  assert.equal(st.power, 25);
  await assert.rejects(setRig(log, r.id, { power: 101 }), /power must be 1 to 100 W/);
  await assert.rejects(setRig(log, r.id, { power: 0 }), /power must be 1 to 100 W/);
  await assert.rejects(setRig(log, r.id, { power: 'lots' }), /not a number/);
  const nomax = saveRig(log, { name: 'No max', control: 'rigctld', rigctld: `127.0.0.1:${f.port}` });
  await assert.rejects(setRig(log, nomax.id, { power: 10 }), /max power first/);
  assert.equal(f.seen.filter((c) => c.startsWith('+L ')).length, 1, 'only the good one reached the rig');
  watcher(log, r.id).stop(); watcher(log, nomax.id).stop();
});

test('60 m rules: power lowered before the dial moves into the segment; off-allocation, AM and too much power refused', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100 });
  // the radio is at 50 W on 20 m; FT8 on 60 m
  const st = await setRig(log, r.id, { freq: 5_357_000, mode: 'PKTUSB' });
  const cmds = f.seen.filter((c) => /^\+[LFM] /.test(c));
  assert.deepEqual(cmds.slice(-3), ['+L RFPOWER 0.091', '+F 5357000', '+M PKTUSB 0'], 'power first, then the dial');
  assert.match(st.notice!, /Power set to 9.1 W: the 60 m limit/);
  await assert.rejects(setRig(log, r.id, { power: 15 }), /over the 60 m limit of 9.1 W/);
  await assert.rejects(setRig(log, r.id, { freq: 5_287_200 }), /outside the 60 m allocation/);
  await assert.rejects(setRig(log, r.id, { freq: 5_357_000, mode: 'AM' }), /AM is not allowed on 60 m/);
  const ch = await setRig(log, r.id, { freq: 5_330_500, mode: 'USB', power: 80 }); // the 5332 channel, voice
  assert.equal(ch.notice, undefined);
  watcher(log, r.id).stop();
});
