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
import { RigctldClient, rigIpAllowed, RigWatcher, parseAddress, readState, parseReply } from '../src/features/rigs/rigctld.ts';
import { parseChirp, writeChirp, csvSplit } from '../src/features/rigs/chirp.ts';
import { parseS1p } from '../src/features/rigs/lab.ts';
import {
  saveRig, saveAntenna, listRigs, activate, importInventory, importChirp, exportChirp, saveMemory, assignSlot, listMemories,
  parseCoverage, covers, rigCoverage, planGroup,
  addSweep, stopWatchers, watcher, setRig, setRigWhenClear, tuneMemory, civAddress, sendMorse, rigAddressError, acquireRig, RigBusy, offsetHz,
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

interface Fake { server: Server; port: number; freq: number; mode: string; levels: Record<string, string>; errors: Record<string, number>; seen: string[]; silent: boolean; morseDelayMs: number; sockets: Socket[]; ptt: string; cmdErrors: Record<string, number>; onCmd?: (line: string) => void; shift?: string }
async function fakeRigctld(): Promise<Fake> {
  const f: Fake = { server: createServer(), port: 0, freq: 14_074_000, mode: 'USB', levels: { STRENGTH: '-12', RFPOWER: '0.500000' }, errors: {}, seen: [], silent: false, morseDelayMs: 0, sockets: [], ptt: '0', cmdErrors: {} };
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
        f.onCmd?.(line);
        if (f.silent) continue;
        const [cmd, ...args] = line.replace(/^\+/, '').split(' ');
        if (f.cmdErrors[cmd!] !== undefined) { s.write(`${cmd}:\nRPRT ${f.cmdErrors[cmd!]}\n`); continue; }
        if (cmd === 'l' && f.errors[args[0]!] !== undefined) s.write(`get_level: ${args[0]}\nRPRT ${f.errors[args[0]!]}\n`);
        else if (cmd === 'b') setTimeout(() => s.write(`send_morse: ${args.join(' ')}\nRPRT 0\n`), f.morseDelayMs);
        else if (cmd === '\\stop_morse') s.write('stop_morse:\nRPRT 0\n');
        else if (cmd === 'f') s.write(`get_freq:\nFrequency: ${f.freq}\nRPRT 0\n`);
        else if (cmd === 'm') s.write(`get_mode:\nMode: ${f.mode}\nPassband: 2400\nRPRT 0\n`);
        else if (cmd === 't') s.write(`get_ptt:\nPTT: ${f.ptt}\nRPRT 0\n`);
        else if (cmd === 'T') { f.ptt = args[0]!; s.write('set_ptt:\nRPRT 0\n'); }
        else if (cmd === 'l') s.write(f.levels[args[0]!] !== undefined ? `get_level: ${args[0]}\n${f.levels[args[0]!]}\nRPRT 0\n` : `get_level: ${args[0]}\nRPRT -11\n`);
        else if (cmd === 'F') { f.freq = Number(args[0]); s.write(`set_freq: ${args[0]}\nRPRT 0\n`); }
        else if (cmd === 'M') { f.mode = args[0]!; s.write(`set_mode: ${args.join(' ')}\nRPRT 0\n`); }
        else if (cmd === 'L') { f.levels[args[0]!] = Number(args[1]).toFixed(6); s.write(`set_level: ${args.join(' ')}\nRPRT 0\n`); }
        else if (cmd === '\\get_rptr_shift' && f.shift !== undefined) s.write(`get_rptr_shift:\nRepeater Shift: ${f.shift}\nRPRT 0\n`);
        else if (cmd === '\\set_rptr_shift' && f.shift !== undefined) { f.shift = args[0]!; s.write('set_rptr_shift:\nRPRT 0\n'); }
        else if ((cmd === 'V' || cmd === '\\set_mem') && f.shift !== undefined) s.write(`${cmd}:\nRPRT 0\n`);
        else if (cmd === '\\send_raw' && f.shift !== undefined) {
          const frame = args[1]!.split(';').map((x) => x.slice(1));
          s.write(`send_raw:\nSend raw answer: ${[...frame, 'FE', 'FE', 'E0', frame[2], frame[6] === '09' ? 'FA' : 'FB', 'FD'].join(' ')}\nRPRT 0\n`);
        }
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
  const rx = await readState(c, skip, 100);
  assert.deepEqual(rx, { freq: 14_074_000, mode: 'USB', passband: 2400, ptt: false, strength: -12, powerLevel: 0.5, power: 50 });
  assert.deepEqual([...skip], [], 'receiving: SWR, forward power and ALC are not asked (an IC-7100 reads SWR 1.0 on receive)');
  f.ptt = '1';
  const s = await readState(c, skip, 100);
  assert.deepEqual(s, { freq: 14_074_000, mode: 'USB', passband: 2400, ptt: true, strength: -12, powerLevel: 0.5, power: 50 });
  assert.deepEqual([...skip].sort(), ['alc', 'fwd', 'swr']);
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
  f.ptt = '1'; // transmitting, so SWR is asked
  const s = await readState(c, skip, 100);
  assert.equal(s.strength, undefined);
  assert.deepEqual([...skip].sort(), ['alc', 'fwd', 'swr'], 'only the -11 reads are skipped');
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

test('memory channel select: bank then channel; the next tune off FM takes the VFO again and clears a repeater shift', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  f.shift = 'None';
  const r = saveRig(log, { name: 'Example 7100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100, channels: 495, hamlibModel: 3070, civ: 'CI-V 0x88, 19200 baud', profile: { banks: 'A,B,C,D,E', bankSize: 99 } });
  const sel = (from: number) => f.seen.slice(from).filter((l) => /^\+(V |\\send_raw|\\set_mem|\\set_rptr_shift|F )/.test(l));
  let n = f.seen.length;
  const st = await tuneMemory(log, r.id, { channel: 'B23' });
  assert.deepEqual(sel(n), ['+V MEM', '+\\send_raw 14 xFE;xFE;x88;xE0;x08;xA0;x02;xFD', '+\\set_mem 23'], 'CI-V 08 A0 02 (one byte, as the manual has it), then 08 0023');
  assert.match(st.notice!, /B23/);
  assert.equal((await call(log, 'POST', `/api/rigs/${r.id}/memory`, { channel: 'Z99' })).status, 400, 'not a channel of this radio');
  // the radio refuses the bank (FA): an error, and no channel is selected
  const many = saveRig(log, { name: 'Nine banks', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, channels: 900, hamlibModel: 3070, civ: '88', profile: { banks: 'A,B,C,D,E,F,G,H,I', bankSize: 100 } });
  n = f.seen.length;
  await assert.rejects(tuneMemory(log, many.id, { channel: 'I01' }), /did not take bank I/);
  assert.equal(sel(n).filter((l) => l.startsWith('+\\set_mem')).length, 0);
  watcher(log, many.id).stop();
  // straight-through numbering (IC-R7100, 000-899): no bank, the plain number
  const scan = saveRig(log, { name: 'Example receiver', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, channels: 900, hamlibModel: 3041, civ: '34', profile: { banks: '0,1,2,3,4,5,6,7,8', bankSize: 100, numberFrom: 0, bankInLabel: false } });
  n = f.seen.length;
  await tuneMemory(log, scan.id, { channel: 357 });
  assert.deepEqual(sel(n), ['+V MEM', '+\\set_mem 356']);
  watcher(log, scan.id).stop();
  const other = saveRig(log, { name: 'Other maker', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, channels: 200, hamlibModel: 1035, profile: { banks: 'A,B', bankSize: 100 } });
  await assert.rejects(tuneMemory(log, other.id, { channel: 'B01' }), /only known for Icom/);
  assert.equal(civAddress('USB CP210x, CI-V 0x88, 19200 baud'), 0x88);
  assert.equal(civAddress('needs a CI-V interface'), null);
  f.ptt = '1';
  await assert.rejects(tuneMemory(log, r.id, { channel: 1 }), /transmitting/);
  f.ptt = '0';
  // the memory had DUP+: back to FT8 the VFO is selected and the shift cleared before the dial moves
  f.shift = '+';
  n = f.seen.length;
  await setRig(log, r.id, { freq: 14.074, mode: 'pktusb' });
  assert.deepEqual(sel(n), ['+V VFO', '+\\set_rptr_shift None', '+F 14074000']);
  assert.equal(f.shift, 'None');
  // an FM tune keeps a shift: a repeater needs it
  f.shift = '-';
  n = f.seen.length;
  await setRig(log, r.id, { freq: 146.94, mode: 'FM' });
  assert.deepEqual(sel(n), ['+F 146940000'], 'no VFO change (not on a memory now) and the shift stays');
  assert.equal(f.shift, '-');
  watcher(log, r.id).stop();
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
  assert.deepEqual(got[0], {
    name: 'CALLING', freq: 146_520_000, mode: 'FM', offset: 0, toneMode: '', tone: null, ctone: null, group: 'Simplex', notes: 'simplex, national', location: 0,
    dtcs: null, rxDtcs: null, dtcsPolarity: '', crossMode: '', duplex: '', tstep: 5, skip: '', dvCode: null, urcall: '', rpt1call: '', rpt2call: '',
  });
  assert.equal(got[1]!.offset, 600_000);
  assert.equal(got[1]!.tone, 107.2);
  assert.equal(got[1]!.mode, 'NFM', 'narrow FM stays narrow: most public safety and rail channels are 12.5 kHz');
  assert.equal(got[2]!.offset, -5_000_000);
  assert.equal(got[2]!.tone, 100, 'TSQL uses cToneFreq');
  assert.equal(got[3]!.offset, 600_000, 'split: offset = TX - RX');
  assert.equal(got[3]!.duplex, 'split');
  // written out, Power gets CHIRP's default (CHIRP refuses an empty one); everything else reads back the same
  const back = parseChirp(writeChirp(got.map((g, i) => ({ ...g, location: i }))));
  assert.deepEqual(back.map(({ power, ...b }) => { assert.equal(power, '50W'); return b; }), got);
  assert.deepEqual(parseChirp('not,a,chirp\n1,2,3'), []);
});

const CHIRP_RISKY = `Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE
5,WX,162.550000,off,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,weather,,,,
6,DTCSRPT,442.100000,+,5.000000,DTCS,88.5,88.5,047,NR,047,Tone->Tone,FM,5.00,,,,,,,
7,CROSS,146.700000,-,0.600000,Cross,88.5,88.5,023,NN,023,Tone->DTCS,FM,5.00,,,,,,,
8,BADSPLIT,146.000000,split,151.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,,,,,,
`;

test('CHIRP: Duplex off is kept as receive only, DTCS and Cross are kept in their fields, an out-of-band split is refused', () => {
  const rejected: string[] = [];
  const got = parseChirp(CHIRP_RISKY, rejected);
  assert.deepEqual(got.map((g) => g.name), ['WX', 'DTCSRPT', 'CROSS']);
  assert.equal(rejected.length, 1);
  assert.match(rejected[0]!, /BADSPLIT.*151\.0000 MHz is outside the amateur bands/);
  assert.equal(got[0]!.duplex, 'off');
  assert.equal(got[0]!.notes, 'weather');
  assert.equal(got[0]!.location, 5);
  assert.deepEqual([got[1]!.toneMode, got[1]!.dtcs, got[1]!.rxDtcs, got[1]!.dtcsPolarity], ['DTCS', 47, 47, 'NR']);
  assert.equal(got[1]!.notes, '');
  assert.deepEqual([got[2]!.toneMode, got[2]!.crossMode, got[2]!.tone, got[2]!.dtcs], ['Cross', 'Tone->DTCS', 88.5, 23]);
  // written back out, every field survives
  const back = parseChirp(writeChirp(got.map((g) => ({ ...g, location: g.location ?? 0 }))));
  assert.match(writeChirp([{ ...got[0]!, location: 5 }]).split('\r\n')[1]!, /^5,WX,162\.550000,off,/);
  assert.deepEqual(back.map(({ power: _p, ...b }) => b), got);
  // CHIRP refuses a row with an empty Power ("Invalid power specification"): the radio's maximum, else CHIRP's 50 W
  const cells = (csv: string) => { const [h, row] = csv.split('\r\n'); const hs = csvSplit(h!); return csvSplit(row!)[hs.indexOf('Power')]; };
  assert.equal(cells(writeChirp([{ ...got[0]!, location: 1 }])), '50W');
  assert.equal(cells(writeChirp([{ ...got[0]!, location: 1 }], 5)), '5W');
  assert.equal(cells(writeChirp([{ ...got[0]!, location: 1 }], 0.5)), '0.5W');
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
  const at = assignSlot(log, m.id, radio.id, 3);
  assert.deepEqual([at.rig, at.channel, at.label], [radio.id, 3, '003']);
});

test('memories: CRUD, radio channel plans, CHIRP import dedupes, export per radio', () => {
  const log = freshLog();
  const radio = saveRig(log, { name: 'Handheld', control: 'manual', channels: 5 });
  // the CSV Location is kept as the channel; Location 0 is not a channel, so CALLING takes the next free one
  assert.deepEqual(importChirp(log, CHIRP, { rig: radio.id }), { rows: 4, added: 4, skipped: 0, rejected: [], moved: [{ name: 'CALLING', location: 0, channel: 4 }] });
  assert.equal(importChirp(log, CHIRP).added, 0, 'the same file twice adds nothing');
  assert.equal(listMemories(log).length, 4);
  const at = (name: string) => listMemories(log).find((m) => m.name === name)!.radios.map((r) => ({ rig: r.rig, channel: r.channel }));
  assert.deepEqual(at('RPT1'), [{ rig: radio.id, channel: 1 }]);
  assert.deepEqual(at('SPLIT'), [{ rig: radio.id, channel: 3 }]);
  const m = saveMemory(log, { name: 'Test simplex', freq: 446.0, mode: 'fm', group: 'Simplex' });
  assert.equal(m.freq, 446_000_000);
  assert.equal(m.mode, 'FM');
  assert.throws(() => assignSlot(log, m.id, radio.id, 1), /already used/);
  assert.equal(assignSlot(log, m.id, radio.id).channel, 5);
  const m2 = saveMemory(log, { name: 'Second', freq: 145_550_000 });
  assert.throws(() => assignSlot(log, m2.id, radio.id), /outside the radio's 5 channels/);
  log.db.prepare('DELETE FROM rigs_memories WHERE name = ?').run('SPLIT');
  assert.equal(assignSlot(log, m2.id, radio.id).channel, 3);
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

test('.s1p thinning keeps the lowest SWR point (the resonance)', () => {
  // 1,000 points with the dip on an index the every-5th thinning would skip
  const lines = ['# MHZ S RI R 50'];
  for (let i = 0; i < 1000; i++) lines.push(`${(14 + i / 1000).toFixed(3)} ${i === 503 ? 0.01 : 0.5} 0`);
  const pts = parseS1p(lines.join('\n'));
  assert.ok(pts.length <= 202);
  const low = pts.reduce((m, p) => (p[1] < m[1] ? p : m));
  assert.equal(low[0], 14.503);
  assert.ok(low[1] < 1.03);
});

test('the retired WSPR A/B test routes are gone', () => {
  const paths = rigs.routes.map((r) => String(r.path));
  assert.ok(!paths.some((p) => p.includes('abtests')));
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
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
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
    '169.254.1.1:4532', '192.168.1.20:0', '192.168.1.20:70000', '192.168.1.20', 'pi.example.com:4532', '8.8.8.8:4532', 'rigctld:4532', '[fe80::1]:4532', '172.32.0.1:4532', 'evil.arpa:4532', 'home.arpa.example.com:4532'];
  bad.push('010.010.010.010:4532', '010.0.0.1:80', '192.168.1.05:4532'); // the resolver reads 010 as octal: 8.x
  for (const a of bad) assert.ok(rigAddressError(a), `${a} should be refused`);
  const good = ['192.168.1.20:4532', '10.0.0.5:4533', 'shackpi.lan:4532', 'shack-pi.local:4532', '[fd00::7]:4534', 'shack-pc.home.arpa:4532', 'radio.internal:4532'];
  for (const a of good) assert.equal(rigAddressError(a), null, `${a} should be fine`);
  await assert.rejects(new RigctldClient('010.0.0.1', 4532).connect(), /not a private network address/);
  for (const ip of ['10.0.0.3', '192.168.1.2', '172.17.0.1', '100.64.0.9', 'fd00::7', 'fe80::1']) assert.ok(rigIpAllowed(ip), ip);
  for (const ip of ['127.0.0.1', '0.0.0.0', '169.254.169.254', '8.8.8.8', '::1', '::ffff:127.0.0.1', '2001:db8::1', 'x']) assert.ok(!rigIpAllowed(ip), ip);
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
  assert.deepEqual(cmds.slice(-3), ['+L RFPOWER 0.091', '+M PKTUSB 3000', '+F 5357000'], 'into 60 m: power first, then the mode, then the dial');
  assert.match(st.notice!, /Power set to 9.1 W: the 60 m limit/);
  await assert.rejects(setRig(log, r.id, { power: 15 }), /over the 60 m limit of 9.1 W/);
  await assert.rejects(setRig(log, r.id, { freq: 5_287_200 }), /outside the 60 m allocation/);
  await assert.rejects(setRig(log, r.id, { freq: 5_357_000, mode: 'AM' }), /AM is not allowed on 60 m/);
  const ch = await setRig(log, r.id, { freq: 5_330_500, mode: 'USB', power: 80 }); // the 5332 channel, voice
  assert.equal(ch.notice, undefined);
  watcher(log, r.id).stop();
});

test('60 m: judged on what the radio really has, never on a stale or partial cached state', async () => {
  const mk = async (o: { freq?: number; mode?: string; rf?: string; maxPower?: number | null } = {}) => {
    const log = freshLog();
    const f = await fakeRigctld(); fakes.push(f);
    f.freq = o.freq ?? 14_074_000; f.mode = o.mode ?? 'USB'; f.levels.RFPOWER = o.rf ?? '1.000000';
    const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, ...(o.maxPower === null ? {} : { maxPower: o.maxPower ?? 100 }) });
    return { log, f, r };
  };
  // no max power: 60 m cannot be checked, so it is refused
  { const { log, f, r } = await mk({ maxPower: null });
    await assert.rejects(setRig(log, r.id, { freq: 5_357_000, mode: 'PKTUSB' }), /max power first/);
    assert.equal(f.freq, 14_074_000); watcher(log, r.id).stop(); }
  // 9.4 W must not pass as "9 W"
  { const { log, f, r } = await mk({ rf: '0.094000' });
    const st = await setRig(log, r.id, { freq: 5_357_000, mode: 'PKTUSB' });
    assert.equal(f.levels.RFPOWER, '0.091000'); assert.match(st.notice!, /9.1 W/); watcher(log, r.id).stop(); }
  // the poller is in its back-off after a failure (no frequency cached): the radio is still read live
  { const { log, f, r } = await mk({ freq: 5_357_000, mode: 'PKTUSB', rf: '0.091000' });
    f.silent = true; await watcher(log, r.id).touch(); f.silent = false;
    f.sockets.forEach((x) => x.destroy());
    assert.equal(watcher(log, r.id).state.status, 'offline');
    await assert.rejects(setRig(log, r.id, { power: 100 }), /over the 60 m limit/);
    await assert.rejects(setRig(log, r.id, { mode: 'AM' }), /AM is not allowed/);
    assert.equal(f.levels.RFPOWER, '0.091000'); watcher(log, r.id).stop(); }
  // the mode cannot be read: refused on 60 m instead of skipping the check
  { const { log, f, r } = await mk();
    f.cmdErrors.m = -5;
    await assert.rejects(setRig(log, r.id, { freq: 5_357_000 }), /could not read the radio's mode/);
    assert.equal(f.levels.RFPOWER, '1.000000'); watcher(log, r.id).stop(); }
  // two requests at once (two browser tabs) are run one after the other, each checked on the radio as it is then
  { const { log, f, r } = await mk({ rf: '0.091000' });
    const [a, b] = await Promise.allSettled([setRig(log, r.id, { power: 100 }), setRig(log, r.id, { freq: 5_357_000, mode: 'PKTUSB' })]);
    assert.equal(a.status, 'fulfilled'); assert.equal(b.status, 'fulfilled');
    assert.equal(f.freq, 5_357_000); assert.equal(f.levels.RFPOWER, '0.091000', 'the second one saw 100 W and brought it down');
    watcher(log, r.id).stop(); }
  // leaving 60 m: dial first, power last; if the dial fails, the power never went up
  { const { log, f, r } = await mk({ freq: 5_357_000, mode: 'PKTUSB', rf: '0.091000' });
    f.cmdErrors.F = -5;
    await assert.rejects(setRig(log, r.id, { freq: 14_074_000, power: 100 }), /rigctld error/);
    assert.equal(f.freq, 5_357_000); assert.equal(f.levels.RFPOWER, '0.091000');
    delete f.cmdErrors.F;
    await setRig(log, r.id, { freq: 14_074_000, mode: 'USB', power: 100 });
    const cmds = f.seen.filter((c) => /^\+[LFM] /.test(c)).slice(-3);
    assert.deepEqual(cmds, ['+F 14074000', '+M USB 0', '+L RFPOWER 1.000'], 'out of 60 m: power goes up last');
    watcher(log, r.id).stop(); }
  // into 60 m, the mode fails after the power came down: the radio is put back where it was
  { const { log, f, r } = await mk({ freq: 7_200_000, mode: 'LSB' });
    f.cmdErrors.F = -9;
    await assert.rejects(setRig(log, r.id, { freq: 5_330_500, mode: 'USB' }), /rigctld error/);
    assert.equal(f.freq, 7_200_000); watcher(log, r.id).stop(); }
  // transmitting: nothing is changed under the carrier
  { const { log, f, r } = await mk();
    f.ptt = '1';
    await assert.rejects(setRig(log, r.id, { freq: 7_074_000 }), /transmitting/);
    assert.equal(f.freq, 14_074_000); watcher(log, r.id).stop(); }
  // in a channel, CW sits on the centre and voice at the channel dial
  { const { log, f, r } = await mk({ freq: 5_330_500, mode: 'USB' });
    await assert.rejects(setRig(log, r.id, { freq: 5_331_000, mode: 'CW' }), /centred on the channel centre \(5332.0 kHz\)/);
    await setRig(log, r.id, { freq: 5_332_000, mode: 'CW' });
    assert.equal(f.mode, 'CW'); watcher(log, r.id).stop(); }
});

test('set: power asked for during a transmission waits for it to end', async () => {
  const f = await fakeRigctld(); fakes.push(f);
  const log = freshLog();
  const r = saveRig(log, { name: 'Example HF-100', maxPower: 100, control: 'rigctld', rigctld: `127.0.0.1:${f.port}` });
  const o = { stepMs: 20, waitMs: 3000 }, sent = () => f.seen.filter((c) => c.startsWith('+L RFPOWER'));
  f.ptt = '1';
  const first = assert.rejects(setRigWhenClear(log, r.id, { power: 20 }, o), /newer power setting/);
  await new Promise((r) => setTimeout(r, 60));
  const second = setRigWhenClear(log, r.id, { power: 30 }, o);
  await first;
  assert.deepEqual(sent(), [], 'nothing is sent under the carrier');
  f.ptt = '0';
  await second;
  assert.deepEqual(sent(), ['+L RFPOWER 0.300']);
  // another band by the time it ends: not applied there
  f.ptt = '1';
  const third = assert.rejects(setRigWhenClear(log, r.id, { power: 90 }, o), /band changed/);
  await new Promise((r) => setTimeout(r, 60));
  f.freq = 7_074_000; f.ptt = '0';
  await third;
  // never ends: gives up, says why
  f.ptt = '1';
  await assert.rejects(setRigWhenClear(log, r.id, { power: 90 }, { stepMs: 20, waitMs: 100 }), /transmitting/);
  assert.equal(sent().length, 1);
  watcher(log, r.id).stop();
});

test('set: a tune or scan cannot start while a manual set is sending its commands', async () => {
  const log = freshLog();
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100 });
  let busy = false;
  f.onCmd = (line) => {
    if (!line.startsWith('+F ')) return;
    try { acquireRig(log, r.id, 'the tune carrier')(); } catch (e) { busy = e instanceof RigBusy; }
  };
  await setRig(log, r.id, { freq: 7_074_000, mode: 'PKTUSB' });
  assert.ok(busy, 'the set held the rig while it worked');
  assert.doesNotThrow(() => acquireRig(log, r.id, 'the tune carrier')(), 'and let go afterwards');
  watcher(log, r.id).stop();
});

test('morse on 60 m: only where and as loud as the rules allow', async () => {
  const log = freshLog();
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
  const f = await fakeRigctld(); fakes.push(f);
  const r = saveRig(log, { name: 'Example HF-100', control: 'rigctld', rigctld: `127.0.0.1:${f.port}`, maxPower: 100 });
  f.mode = 'CW'; f.levels.RFPOWER = '1.000000';
  f.freq = 5_300_000;
  await assert.rejects(sendMorse(log, r.id, { text: 'CQ' }), /outside the 60 m allocation/);
  f.freq = 5_357_000;
  await assert.rejects(sendMorse(log, r.id, { text: 'CQ' }), /over the 60 m segment limit/);
  f.freq = 5_331_000;
  await assert.rejects(sendMorse(log, r.id, { text: 'CQ' }), /centred/);
  f.freq = 5_332_000;
  assert.deepEqual(await sendMorse(log, r.id, { text: 'CQ' }), { sent: 'CQ' }, '100 W on a channel centre is fine');
  f.freq = 5_357_000; f.levels.RFPOWER = '0.090000';
  assert.deepEqual(await sendMorse(log, r.id, { text: 'CQ' }), { sent: 'CQ' }, '9 W in the segment');
  f.errors.RFPOWER = -11;
  await assert.rejects(sendMorse(log, r.id, { text: 'CQ' }), /could not be read/);
  assert.equal(f.seen.filter((c) => c.startsWith('+b ')).length, 2);
  watcher(log, r.id).stop();
});

test('memories: a channel the radio must not transmit on is refused; offsets typed as MHz, kHz or Hz', () => {
  const log = freshLog();
  assert.equal(offsetHz(0.6), 600_000); assert.equal(offsetHz(-5), -5_000_000); assert.equal(offsetHz(600), 600_000); assert.equal(offsetHz(-600_000), -600_000);
  assert.throws(() => saveMemory(log, { name: '60 LSB', freq: 5.3335, mode: 'LSB' }), /LSB is not allowed in the 60 m channels/);
  assert.throws(() => saveMemory(log, { name: '60 centre as dial', freq: 5.332, mode: 'USB' }), /centred|outside the 60 m allocation/);
  assert.throws(() => saveMemory(log, { name: '60 AM', freq: 5.357, mode: 'AM' }), /AM is not allowed/);
  assert.throws(() => saveMemory(log, { name: 'Edge rpt', freq: 147.99, mode: 'FM', offset: 0.6 }), /outside the amateur bands/);
  assert.equal(saveMemory(log, { name: 'Ch 1', freq: 5.3305, mode: 'USB' }).freq, 5_330_500);
  assert.equal(saveMemory(log, { name: 'Cross', freq: 146.52, mode: 'FM', offset: 299_480_000 }).offset, 299_480_000, '2 m in, 70 cm out');
  assert.equal(saveMemory(log, { name: 'NOAA', freq: 162.55, mode: 'FM' }).freq, 162_550_000, 'receive only, outside the bands');
  assert.equal(saveMemory(log, { name: 'Rpt', freq: 146.94, mode: 'FM', offset: 600 }).offset, 600_000, '"600" is kHz, not 600 MHz');
  const csv = 'Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE\n1,BAD60,5.357000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,AM,5.00,,,,,,,\n';
  const res = importChirp(log, csv);
  assert.equal(res.added, 0); assert.match(res.rejected!.join(), /BAD60: AM is not allowed on 60 m/);
});

test('memory jobs: wait for the radio to stop transmitting before each retune; an illegal 60 m entry is not written', async () => {
  const { writePlan, waitRx } = await import('../src/features/radio-memories.ts');
  const sent: string[] = [];
  let ptt = '1', polls = 0;
  const link = { command: async (cmd: string) => {
    sent.push(cmd);
    if (cmd === 't') { if (++polls >= 3) ptt = '0'; return { lines: [ptt], values: { PTT: ptt } }; }
    if (cmd === 'f') return { lines: ['146520000'], values: { Frequency: '146520000' } };
    return { lines: [], values: {} };
  } };
  const waits: number[] = [];
  await waitRx(link as never, async (ms) => { waits.push(ms); });
  assert.equal(waits.length, 2, 'waited while PTT read 1');
  ptt = '1'; polls = -1000;
  await assert.rejects(waitRx(link as never, async () => {}, 1000, 500), /stayed in transmit/);
  ptt = '0'; polls = 0; sent.length = 0;
  const job = { rig: 1, kind: 'write' as const, status: 'running' as const, total: 2, done: 0, results: [], read: [], startedAt: '', endedAt: null };
  await writePlan(job, link as never, [
    { channel: 1, name: 'BAD60', freq: 5_357_000, mode: 'AM', offset: 0, toneMode: '', tone: null },
    { channel: 2, name: 'Simplex', freq: 146_520_000, mode: 'FM', offset: 0, toneMode: '', tone: null },
  ], async () => {});
  assert.match(job.results[0]!.error!, /AM is not allowed on 60 m/);
  assert.ok(!sent.includes('F 5357000'), 'the illegal channel never reached the radio');
  assert.equal(job.results[1]!.ok, true);
  assert.ok(sent.indexOf('t') < sent.indexOf('F 146520000'), 'PTT read before the retune');
});

// ---------- scanner library: receive only out of band, coverage, whole groups ----------

test('CHIRP export: nothing outside the amateur bands can transmit; DTCS, D-STAR and C4FM are written the way CHIRP names them', () => {
  const row = (name: string, freq: number, extra: Partial<Parameters<typeof writeChirp>[0][number]> = {}) =>
    ({ name, freq, mode: 'FM', offset: 0, toneMode: '', tone: null, group: '', notes: '', location: 1, ...extra });
  const lines = writeChirp([
    row('Fire dispatch', 154_190_000, { mode: 'NFM' }),
    row('Low band', 42_500_000),
    row('Air', 118_700_000, { mode: 'AM' }),
    row('GMRS 20', 462_675_000, { offset: 5_000_000 }),
    row('Ham rpt', 147_060_000, { offset: 600_000, toneMode: 'Tone', tone: 107.2 }),
    row('Cross out', 146_520_000, { offset: 10_000_000 }),
    row('DCS rpt', 442_100_000, { offset: 5_000_000, notes: 'CHIRP tone mode DTCS 432 NN' }),
    row('DV rpt', 145_270_000, { offset: -600_000, mode: 'DSTAR' }),
    row('Fusion', 444_250_000, { offset: 5_000_000, mode: 'C4FM' }),
  ]).trim().split('\r\n').slice(1).map(csvSplit);
  const duplex = lines.map((l) => [l[1], l[3]]);
  assert.deepEqual(duplex, [['Fire dispatch', 'off'], ['Low band', 'off'], ['Air', 'off'], ['GMRS 20', 'off'], ['Ham rpt', '+'], ['Cross out', 'off'], ['DCS rpt', '+'], ['DV rpt', '-'], ['Fusion', '+']]);
  assert.equal(lines[0]![12], 'NFM');
  assert.equal(lines[1]![4], '0.000000', 'an off channel has no offset');
  assert.deepEqual([lines[6]![5], lines[6]![8], lines[6]![9], lines[6]![10]], ['DTCS', '432', 'NN', '432']);
  assert.equal(lines[7]![12], 'DV');
  assert.equal(lines[8]![12], 'DN');
  const back = parseChirp(lines.length ? writeChirp([row('Fusion', 444_250_000, { offset: 5_000_000, mode: 'C4FM' })]) : '');
  assert.equal(back[0]!.mode, 'C4FM', 'DN reads back as C4FM');
});

test('rigs: receive coverage is checked and stored in one spelling; a whole group goes into a plan, minus what the radio cannot use', () => {
  const log = freshLog();
  assert.deepEqual(parseCoverage('0.03-199.999, 400 to 470 MHz'), [[30_000, 199_999_000], [400_000_000, 470_000_000]]);
  assert.throws(() => parseCoverage('144-148, uhf'), /"uhf" is not a range/);
  assert.throws(() => saveRig(log, { name: 'Bad', coverage: '148-144' }), /not a range/);
  const ht = saveRig(log, { name: 'HT', kind: 'transceiver', modes: ['FM'], channels: 3, coverage: '136-174 ; 400-520' });
  assert.equal(ht.coverage, '136-174, 400-520');
  assert.ok(covers(rigCoverage(log, ht.id), 154_190_000));
  assert.ok(!covers(rigCoverage(log, ht.id), 118_700_000));
  assert.ok(covers([], 1), 'no coverage set means nothing is filtered');
  for (const [name, freq, mode] of [['Air', 118.7, 'AM'], ['Fire', 154.19, 'NFM'], ['P25 ch', 155.0, 'P25'], ['Rail', 160.83, 'NFM'], ['Rail 2', 161.1, 'NFM'], ['Rail 3', 161.4, 'NFM']] as const) {
    saveMemory(log, { name, freq, mode, group: 'Scan' });
  }
  const first = listMemories(log).find((m) => m.name === 'Fire')!;
  assignSlot(log, first.id, ht.id);
  const r = planGroup(log, ht.id, 'Scan');
  assert.deepEqual(r, { added: 2, already: 1, outside: ['Air'], mode: ['P25 ch'], full: ['Rail 3'] });
  assert.deepEqual(listMemories(log).filter((m) => m.radios.some((s) => s.rig === ht.id)).map((m) => m.name).sort(), ['Fire', 'Rail', 'Rail 2']);
  assert.throws(() => planGroup(log, ht.id, 'Nothing'), /no entries in the category Nothing/);
});
