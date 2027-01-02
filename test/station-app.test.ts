// The station app (station/src): its WSJT-X.ini editor, the noise meter's numbers, the rigctld model list, and the
// agent's rules (radio watch, the drive presses, the control-link Halt, updates only when idle) against a fake
// computer and a fake server. Invented data only.
import './fakes/own-tmp.ts';
import { strict as assert } from 'node:assert';
import { mkdtempSync as realMkdtemp, readdirSync, readFileSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { createHash, createPublicKey, generateKeyPairSync, sign as cryptoSign } from 'node:crypto';
import { RELEASE_PUBLIC_KEY, releaseSigned } from '../station/src/release-key.js';
import { Agent } from '../station/src/agent.js';
import { Client } from '../station/src/client.js';
import { cardResult } from '../station/src/platform/soundcard.js';
import { agentWith, fakeServer, FakePlatform, HELLO, rigHello, sstvWav } from './fakes/station.js';
import { readPairing } from '../station/src/home.js';
import { editIni, iniValue, VARIANTS, wantedSettings } from '../station/src/ini.js';
import { analyse, BLOCK, NoiseMeter, RATE } from '../station/src/noise.js';
import { pair, stationName } from '../station/src/pair.js';
import { lockRun } from '../station/src/runlock.js';
import { LinuxPlatform } from '../station/src/platform/linux.js';
import { parseModels } from '../station/src/rigctl.js';
import type { Proc } from '../station/src/platform/types.js';
import { WindowsPlatform } from '../station/src/platform/windows.js';

// Every folder this file makes is removed when the file's tests end.
const madeDirs: string[] = [];
const mkdtempSync = (prefix: string): string => {
  const d = realMkdtemp(prefix);
  madeDirs.push(d);
  return d;
};
after(() => {
  for (const d of madeDirs) rmSync(d, { recursive: true, force: true });
});

// ── WSJT-X.ini ─────────────────────────────────────────────────────────────────────────────────────────────────
const INI = '[Configuration]\r\nMyCall=N0CALL\r\nRig=None\r\nMacros=TNX 73 GL, RR73\r\n\r\n[Common]\r\nMode=FT8\r\nHoldTxFreq=false\r\n\r\n[MainWindow]\r\ngeometry=@ByteArray(\\x1\\xd9\\xd0\\xcb)\r\n';

test('ini: changes only the keys asked for, keeps every other line and the CRLF endings', () => {
  const { text, changed } = editIni(INI, { Configuration: { Rig: 'Hamlib NET rigctl', CATNetworkPort: '127.0.0.1:4532' }, Common: { HoldTxFreq: 'true' } });
  assert.deepEqual(changed, ['Configuration/Rig', 'Configuration/CATNetworkPort', 'Common/HoldTxFreq']);
  assert.ok(text.includes('Macros=TNX 73 GL, RR73\r\n'));
  assert.ok(text.includes('geometry=@ByteArray(\\x1\\xd9\\xd0\\xcb)\r\n'));
  assert.equal(iniValue(text, 'Configuration', 'Rig'), 'Hamlib NET rigctl');
  assert.equal(iniValue(text, 'Configuration', 'CATNetworkPort'), '127.0.0.1:4532');
  assert.equal(iniValue(text, 'Common', 'HoldTxFreq'), 'true');
  assert.ok(!/[^\r]\n/.test(text), 'no bare LF');
  // the new key sits inside its section, before the blank line
  assert.ok(text.indexOf('CATNetworkPort') < text.indexOf('[Common]'));
});

test('ini: nothing to change gives the same text and no changes; a missing file gets both sections', () => {
  const once = editIni(INI, wantedSettings({ rigctldPort: 4532, call: 'N0CALL' })).text;
  const again = editIni(once, wantedSettings({ rigctldPort: 4532, call: 'N0CALL' }));
  assert.deepEqual(again.changed, []);
  assert.equal(again.text, once);
  const fresh = editIni('', wantedSettings({ rigctldPort: 4600, udpHost: '192.0.2.10', udpPort: 2237 })).text;
  assert.equal(iniValue(fresh, 'Configuration', 'CATNetworkPort'), '127.0.0.1:4600');
  assert.equal(iniValue(fresh, 'Configuration', 'UDPServer'), '192.0.2.10');
  assert.equal(iniValue(fresh, 'Common', 'AutoSeq'), 'true');
});

test('ini: the station sets what the server relies on, PSK Reporter off (the server spots)', () => {
  const w = wantedSettings({ rigctldPort: 4532 });
  assert.equal(w.Configuration!.AcceptUDPRequests, 'true');
  assert.equal(w.Configuration!.PSKReporter, 'false');
  assert.equal(w.Configuration!.PTTMethod, VARIANTS.pttCat);
  assert.equal(w.Common!.HoldTxFreq, 'true');
  // Qt's encoding as WSJT-X 3.0 writes it itself (checked byte for byte against a real WSJT-X.ini)
  assert.equal(VARIANTS.pttCat, '@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x1eTransceiverFactory::PTTMethod\\0\\0\\0\\0\\xfPTT_method_CAT\\0)');
});

// ── noise meter ────────────────────────────────────────────────────────────────────────────────────────────────
test('noise: a full-scale 1 kHz tone reads -3 dBFS RMS and 0 dBFS peak; silence reads the floor', () => {
  const tone = new Int16Array(BLOCK).map((_, i) => Math.round(32767 * Math.sin((2 * Math.PI * 1000 * i) / RATE)));
  const [start, med, rms, peak] = analyse(tone, 10_050);
  assert.equal(start, 10_000);
  assert.ok(Math.abs(rms - -3) < 0.2, `rms ${rms}`);
  assert.ok(Math.abs(peak) < 0.1, `peak ${peak}`);
  assert.ok(med < -40, 'one tone is not the median of the passband');
  const quiet = analyse(new Int16Array(BLOCK), 0);
  assert.ok(quiet[1] < -150 && quiet[2] < -150);
});

test('noise: the meter cuts a byte stream into 50 ms blocks and keeps at most 1200', () => {
  const m = new NoiseMeter();
  m.push(Buffer.alloc(BLOCK * 2 * 20 + 100), 5_000); // one second and a bit
  const out = m.drain();
  assert.equal(out.length, 20);
  assert.equal(out[19]![0], 5_000 - 50);
  assert.equal(m.drain().length, 0);
  m.push(Buffer.alloc(BLOCK * 2 * 1300), 9_000);
  assert.equal(m.drain().length, 1200);
});

// ── rigctld -l ─────────────────────────────────────────────────────────────────────────────────────────────────
test('models: reads hamlib 4.7 rigctld -l', () => {
  const text = [
    ' Rig #  Mfg                    Model                   Version         Status      Macro',
    '     1  Hamlib                 Dummy                   20240709.0      Stable      RIG_MODEL_DUMMY',
    '     5  TRXManager             TRXManager 5.7.630+     20210613.0      Stable      RIG_MODEL_TRXMANAGER_RIG',
    '  3070  Icom                   IC-7100                 20250517.8      Stable      RIG_MODEL_IC7100',
    '  3094  Icom                   IC-7300MK2              20250517.14     Beta        RIG_MODEL_IC7300MK2',
  ].join('\n');
  assert.deepEqual(parseModels(text), [
    { model: 1, maker: 'Hamlib', name: 'Dummy' },
    { model: 5, maker: 'TRXManager', name: 'TRXManager 5.7.630+' },
    { model: 3070, maker: 'Icom', name: 'IC-7100' },
    { model: 3094, maker: 'Icom', name: 'IC-7300MK2' },
  ]);
  assert.deepEqual(parseModels('garbage'), []);
});

// ── the agent against a fake computer and a fake server ────────────────────────────────────────────────────────
test('agent: every call carries the write header and the station token', async () => {
  const { a, srv } = agentWith(() => HELLO());
  await a.helloStep();
  assert.equal(srv.seen[0]!.path, '/api/station/hello');
  assert.equal(srv.seen[0]!.headers['X-W1GIV'], '1');
  assert.equal(srv.seen[0]!.headers.Authorization, 'Bearer tok');
  assert.equal(a.config.radio?.model, 3070);
});

test('agent: the radio counts as connected only after two polls in a row; disconnect stops the helpers before WSJT-X', async () => {
  const { a, p } = agentWith(() => HELLO());
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx';
  p.present = true;
  await a.watchStep();
  assert.equal(a.radioPresent, false, 'one poll is not enough');
  // startStation waits 3 s for rigctld before WSJT-X; skip the wait by stubbing it
  a.startStation = async () => { a.stationOn = true; };
  await a.watchStep();
  assert.equal(a.radioPresent, true);
  assert.equal(a.stationOn, true);
  p.present = false;
  await a.watchStep();
  await a.watchStep();
  assert.equal(a.radioPresent, false);
  assert.equal(a.stationOn, false);
  assert.deepEqual(p.calls.filter((c) => c === 'noiseStop' || c === 'closeWsjtx'), ['noiseStop', 'closeWsjtx']);
});

test('agent: a disconnect says what went: the port, the sound card, or every sound card (Remote Desktop)', async () => {
  const { a, p } = agentWith(() => HELLO());
  await a.helloStep();
  const port = a.config.radio!.port!;
  p.devs = { serial: [], playback: ['radio-out'], capture: ['radio-in'] };
  assert.equal(await a.whyGone(port), `${port} gone`);
  p.devs = { serial: [{ path: port, vid: '10C4', pid: 'EA60' }], playback: ['speakers'], capture: ['webcam'] };
  assert.equal(await a.whyGone(port), `${port} is still there, the radio's sound card is not`);
  p.devs = { serial: [{ path: port, vid: '10C4', pid: 'EA60' }], playback: [], capture: [] };
  assert.match(await a.whyGone(port), /no sound cards at all; Remote Desktop takes them/);
});

test('agent: drive sets the level and presses only what the server asks for', async () => {
  let reply: Record<string, unknown> = { volume: null, pollMs: 2000 };
  const { a, p } = agentWith((path) => (path === '/api/station/hello' ? HELLO() : reply));
  await a.helloStep();
  a.stationOn = true;
  assert.equal(await a.driveStep(), 2000);
  assert.deepEqual(p.calls, [], 'nothing asked, nothing pressed');
  reply = { volume: 0.55, tickHold: true, txDf: 1234, txNext: 15_000, enableTx: true };
  await a.driveStep();
  assert.deepEqual(p.calls.map((c) => c.replace(/^txFirst (true|false)$/, 'txFirst')), ['volume 0.55', 'tickHold', 'txdf 1234', 'txFirst', 'enableTx']);
  // the tick came back 2 s later, past the start of the period it was for: ticked again for the one after it
  const P = 15_000, real = a.now, start = Math.ceil(Date.now() / P) * P;
  let t = start - 100;
  a.now = () => t;
  const tick = p.setTxFirst.bind(p);
  p.setTxFirst = async (first: boolean) => { const r = await tick(first); if (t < start) t = start + 1900; return r; };
  p.calls.length = 0;
  reply = { volume: null, txNext: P, enableTx: true };
  await a.driveStep();
  a.now = real;
  const even = (start / P) % 2 === 0;
  assert.deepEqual(p.calls, [`txFirst ${even}`, `txFirst ${!even}`, 'enableTx']);
});

test('agent: Start WSJT-X from the site starts it when it is not running, and nothing else', async () => {
  let reply: Record<string, unknown> = { volume: null, pollMs: 5000, startWsjtx: true };
  const { a, p } = agentWith((path) => (path === '/api/station/hello' ? HELLO() : reply));
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx'; a.stationOn = true;
  await a.driveStep();
  assert.deepEqual(p.calls, ['startWsjtx'], 'not running: started, no Halt, no close');
  reply = { volume: null, pollMs: 5000 };
  p.calls.length = 0;
  await a.driveStep();
  assert.deepEqual(p.calls, [], 'taken once');
});

test('agent: Start WSJT-X on one that runs without sending halts it, closes it, then starts it', async () => {
  const rig = await fakeRigctld();
  const { a, p } = agentWith((path) => (path === '/api/station/hello' ? rigHello(rig.port) : { volume: null, pollMs: 5000, startWsjtx: true }));
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx'; a.stationOn = true; p.wsjtxRunning = true;
  p.closeWsjtx = async () => { p.calls.push('closeWsjtx'); p.wsjtxRunning = false; return 'closed'; };
  await a.driveStep();
  assert.deepEqual(p.calls, ['haltTx', 'closeWsjtx', 'startWsjtx'], 'Halt first, so nothing is left keyed');
  rig.close();
});

test('agent: Start WSJT-X is ignored when WSJT-X is run by hand', async () => {
  const { a, p } = agentWith((path) => (path === '/api/station/hello' ? HELLO({ config: { ...HELLO().config, wsjtx: { manage: false } } }) : { volume: null, pollMs: 5000, startWsjtx: true }));
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx'; a.stationOn = true;
  await a.driveStep();
  assert.deepEqual(p.calls, []);
});

test('agent: WSJT-X that quit by itself is reported, not left as started, and not started again', async () => {
  const { a, p, tick } = agentWith(() => HELLO());
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx';
  p.present = true;
  a.startStation = async () => { a.stationOn = true; await a.startWsjtx(); p.wsjtxRunning = true; };
  await a.watchStep(); await a.watchStep();
  assert.equal(a.jobs.wsjtx?.detail, 'started');
  p.wsjtxRunning = false; // closed or crashed
  tick(31_000); await a.watchStep();
  assert.equal(a.jobs.wsjtx?.state, 'off');
  assert.match(a.jobs.wsjtx?.detail ?? '', /not running/);
  assert.deepEqual(p.calls.filter((c) => c === 'startWsjtx'), ['startWsjtx'], 'only the start when the radio came');
});

test('agent: WSJT-X already running when the app starts is watched too: its quitting later is reported', async () => {
  const { a, p, tick } = agentWith(() => HELLO());
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx'; p.wsjtxRunning = true;
  await a.startStation();
  assert.equal(a.jobs.wsjtx?.detail, 'already running');
  assert.deepEqual(p.calls.filter((c) => c === 'startWsjtx'), [], 'not started twice');
  p.wsjtxRunning = false;
  tick(31_000); await a.checkWsjtxRunning();
  assert.equal(a.jobs.wsjtx?.state, 'off');
});

test('agent: drive does nothing while the radio is off', async () => {
  const { a, p, srv } = agentWith(() => HELLO());
  await a.helloStep();
  a.stationOn = false;
  await a.driveStep();
  assert.equal(srv.seen.filter((s) => s.path === '/api/wsjtx/audio').length, 0);
  assert.deepEqual(p.calls, []);
});

test('agent: with the server gone for over 60 s while WSJT-X runs, Halt Tx is pressed once', async () => {
  let up = true;
  const { a, p, tick } = agentWith(() => (up ? HELLO() : Object.assign(new Error('down'), { status: 502 })));
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx';
  p.wsjtxRunning = true;
  up = false;
  tick(30_000);
  await a.helloStep();
  await a.linkStep();
  assert.deepEqual(p.calls, [], '30 s is a restart, not a lost link');
  tick(31_000);
  await a.linkStep();
  await a.linkStep();
  assert.deepEqual(p.calls, ['haltTx'], 'pressed once');
  up = true;
  await a.helloStep();
  tick(120_000);
  assert.deepEqual(p.calls, ['haltTx'], 'nothing pressed again when the server is back');
});

test('agent: a quiet station (drive and noise off) keeps its link by the beat, so no Halt while the server answers', async () => {
  const { a, p, srv, tick } = agentWith(() => HELLO());
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx';
  p.wsjtxRunning = true;
  for (let i = 0; i < 40; i++) { tick(5000); await a.linkStep(); }   // 200 s with no hello, drive or noise call
  assert.deepEqual(p.calls, [], 'no Halt while the server answers');
  assert.ok(srv.seen.filter((x) => x.path === '/api/station/beat').length >= 10, 'the beat went out');
});

test('agent: a Halt that fails during an outage is pressed again until it works', async () => {
  let up = true;
  const { a, p, tick } = agentWith(() => (up ? HELLO() : Object.assign(new Error('down'), { status: 502 })));
  await a.helloStep();
  a.wsjtxExe = '/usr/bin/wsjtx';
  p.wsjtxRunning = true;
  up = false;
  let fails = 2;
  p.pressHaltTx = async () => { p.calls.push('haltTx'); if (fails-- > 0) return 'no WSJT-X window'; return 'pressed'; };
  const lines: string[] = [];
  const write = process.stdout.write.bind(process.stdout);
  process.stdout.write = ((s: string | Uint8Array, ...rest: unknown[]) => { if (String(s).includes('Halt Tx did not work (no WSJT-X window)')) lines.push(String(s)); return (write as (...a: unknown[]) => boolean)(s, ...rest); }) as typeof process.stdout.write;
  try {
    tick(61_000);
    for (let i = 0; i < 5; i++) { await a.linkStep(); tick(5000); }
    assert.deepEqual(p.calls, ['haltTx', 'haltTx', 'haltTx'], 'two failures, then it worked, then no more');
    assert.equal(lines.length, 1, 'the same failure is logged once');
    // the next silence says it again
    up = true; await a.helloStep(); up = false; fails = 1; tick(61_000);
    await a.linkStep();
    assert.equal(lines.length, 2);
  } finally { process.stdout.write = write; }
});

test('agent: WSJT-X open with settings to change is restarted once, only while the station is idle', async () => {
  let idle = false;
  const rig = await fakeRigctld();
  const { a, p } = agentWith(() => rigHello(rig.port, { idle: { idle, reason: idle ? 'no transmission for 45 min' : 'transmitted 1 min ago' } }));
  p.findWsjtx = async () => ({ exe: '/usr/bin/wsjtx', version: '3.0.2' });
  p.wsjtxRunning = true;
  a.stationOn = true;
  await a.helloStep();
  assert.deepEqual(p.calls, [], 'not idle: WSJT-X is left alone');
  assert.match(JSON.stringify(a.jobs.wsjtx), /wait until the station is idle/);
  idle = true;
  await a.helloStep();
  assert.deepEqual(p.calls, ['haltTx', 'closeWsjtx', 'startWsjtx'], 'idle: closed and started again with its settings');
  await a.helloStep();
  assert.deepEqual(p.calls, ['haltTx', 'closeWsjtx', 'startWsjtx'], 'the same settings are never tried twice');
  rig.close();
});

test('agent: no Halt when WSJT-X is not running', async () => {
  const { a, p, tick } = agentWith(() => HELLO());
  a.wsjtxExe = '/usr/bin/wsjtx';
  tick(120_000);
  await a.linkStep();
  assert.deepEqual(p.calls, []);
});

test('agent: an update waits while the station is not idle; on Linux it hands the version to the host updater', async () => {
  let idle = false;
  const { a, home } = agentWith(() => HELLO({ server: { version: '1.3.0' }, update: { version: '1.3.0' }, idle: { idle, reason: idle ? 'no transmission for 45 min' : 'transmitted 1 min ago' } }));
  await a.helloStep();
  assert.equal(a.updateState.state, 'waiting');
  assert.match(a.updateState.detail!, /until the station is idle/);
  assert.equal(existsSync(join(home, 'desired-version')), false);
  idle = true;
  await a.helloStep();
  assert.equal(readFileSync(join(home, 'desired-version'), 'utf8').trim(), '1.3.0');
});

test('agent: a version that was put back is not installed again', async () => {
  const { a, home } = agentWith(() => HELLO({ server: { version: '1.3.0' }, update: { version: '1.3.0' }, idle: { idle: true, reason: 'radio off' } }));
  writeFileSync(join(home, 'failed-version'), '1.3.0\n');
  await a.helloStep();
  assert.equal(existsSync(join(home, 'desired-version')), false);
  assert.equal(a.updateState.state, 'failed');
  await a.helloStep();
  assert.match([...a.problems].join(' '), /did not stay running/);
  // a newer release than the one that failed is installed
  writeFileSync(join(home, 'failed-version'), '1.2.9\n');
  await a.helloStep();
  assert.ok(existsSync(join(home, 'desired-version')));
});

test('agent: never updates to a version that is not a release', async () => {
  const { a, home } = agentWith(() => HELLO({ update: { version: '1.3.0-dev; rm -rf /' }, idle: { idle: true, reason: 'radio off' } }));
  await a.helloStep();
  assert.equal(a.updateState.state, 'current');
  assert.equal(existsSync(join(home, 'desired-version')), false);
});

test('agent: a Windows installer is run only from SHA256SUMS signed by the release key, with a matching checksum', async () => {
  const { a } = agentWith(() => HELLO());
  // a throwaway key stands in for the release key; the real private key never leaves the Actions secret and the vault
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  a.releaseKey = publicKey.export({ type: 'spki', format: 'pem' }).toString();
  const signed = (text: string) => cryptoSign(null, Buffer.from(text), privateKey).toString('base64');
  const P = '/gemivnet/W1GIV/releases/download/v1.3.0/';
  const files: Record<string, string> = { [`${P}W1GIV-Station-Setup-1.3.0.exe`]: 'not the real installer' };
  const sums = (text: string, sig = signed(text)) => { files[`${P}SHA256SUMS`] = text; files[`${P}SHA256SUMS.sig`] = sig; };
  const f = (async (url: string) => new Response(files[new URL(url).pathname] ?? 'missing', { status: files[new URL(url).pathname] ? 200 : 404 })) as unknown as typeof fetch;

  sums(`${'0'.repeat(64)}  W1GIV-Station-Setup-1.3.0.exe\n`);
  await assert.rejects(a.updateWindows('1.3.0', f), /does not match its checksum/);
  sums('abc  other.exe\n');
  await assert.rejects(a.updateWindows('1.3.0', f), /does not list/);
  // the right checksum, but the file was changed after signing, or signed by another key, or not signed at all
  const real = createHash('sha256').update('not the real installer').digest('hex');
  sums(`${real}  W1GIV-Station-Setup-1.3.0.exe\n`, signed(`${'1'.repeat(64)}  W1GIV-Station-Setup-1.3.0.exe\n`));
  await assert.rejects(a.updateWindows('1.3.0', f), /not signed by the W1GIV release key/);
  const other = generateKeyPairSync('ed25519').privateKey;
  sums(`${real}  W1GIV-Station-Setup-1.3.0.exe\n`, cryptoSign(null, Buffer.from(`${real}  W1GIV-Station-Setup-1.3.0.exe\n`), other).toString('base64'));
  await assert.rejects(a.updateWindows('1.3.0', f), /not signed/);
  delete files[`${P}SHA256SUMS.sig`];
  await assert.rejects(a.updateWindows('1.3.0', f), /not signed/);
});

test('release key: the pinned key is a valid Ed25519 public key', () => {
  assert.equal(createPublicKey(RELEASE_PUBLIC_KEY).asymmetricKeyType, 'ed25519');
  assert.equal(releaseSigned('x', 'AAAA'), false);
});

test('pair: a folder it cannot write stops it before the code is used; the name comes from W1GIV_STATION_NAME', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-pair-'));
  writeFileSync(join(dir, 'a-file'), '');
  let called = 0;
  const srv = fakeServer(() => { called++; return { id: 1, token: 't', name: 'x' }; });
  await assert.rejects(pair('http://192.0.2.1:8080/', 'ABCD-EFGH', join(dir, 'a-file', 'home'), '1.0.0', 'shack', srv.f));
  assert.equal(called, 0, 'the server never saw the code');
  const saved = process.env.W1GIV_STATION_NAME;
  process.env.W1GIV_STATION_NAME = 'shack-pi';
  try {
    assert.equal(stationName(), 'shack-pi');
    assert.equal(stationName('  '), 'shack-pi');
    assert.equal(stationName('Attic'), 'Attic', '--name wins');
  } finally { if (saved === undefined) delete process.env.W1GIV_STATION_NAME; else process.env.W1GIV_STATION_NAME = saved; }
});

test('pair: stores the server and the token', async () => {
  const home = mkdtempSync(join(tmpdir(), 'w1giv-pair-'));
  const srv = fakeServer((path, body) => {
    assert.equal(path, '/api/station/pair');
    assert.equal((body as { code: string }).code, 'ABCD-EFGH');
    return { id: 7, token: 'secret-token', name: 'shack' };
  });
  assert.match(await pair('http://192.0.2.1:8080/', 'ABCD-EFGH', home, '1.0.0', 'shack', srv.f), /paired with http:\/\/192\.0\.2\.1:8080 as "shack"/);
  const p = readPairing(home)!;
  assert.equal(p.token, 'secret-token');
  assert.equal(p.server, 'http://192.0.2.1:8080');
  writeFileSync(join(home, 'pairing.json'), '{"server":""}');
  assert.equal(readPairing(home), null);
});

// ── rigctld health ─────────────────────────────────────────────────────────────────────────────────────────────
test('rigHealth: a frequency is ok, an error answer is the radio, no listener is dead', async () => {
  const { createServer } = await import('node:net');
  const { rigHealth } = await import('../station/src/rigctl.js');
  const serve = (answer: string) => new Promise<{ port: number; close: () => void }>((resolve) => {
    const srv = createServer((c) => c.once('data', () => c.write(answer))).listen(0, '127.0.0.1', () => {
      resolve({ port: (srv.address() as { port: number }).port, close: () => srv.close() });
    });
  });
  const ok = await serve('14074000\n');
  assert.equal(await rigHealth(ok.port), 'ok');
  ok.close();
  const bad = await serve('RPRT -5\n');
  assert.equal(await rigHealth(bad.port), 'radio');
  bad.close();
  assert.equal(await rigHealth(1), 'dead');
});

test('agent: the CI-V bus serves each radio on its own port, says which answer, and lets the port go when removed', async () => {
  const civ = { port: '/dev/ttyUSB1', radios: [{ model: 'IC-R7100', tcp: 0 }, { model: 'IC-735', tcp: 0 }] };
  let config: HelloAnswer['config'] = { civ };
  const { a, p } = agentWith(() => HELLO({ config }));
  await a.civStep();
  assert.equal(a.jobs.civ?.state, 'off', 'nothing before the server has said what to run');
  await a.helloStep();
  await a.civStep();
  assert.equal(a.civRadios.length, 2);
  assert.equal(a.civRadios[0]!.radio.state.answering, true);
  assert.equal(a.civRadios[1]!.radio.state.answering, false);
  assert.equal(a.jobs.civ?.state, 'warn');
  assert.match(a.jobs.civ!.detail!, /^1 of 2 answering on \/dev\/ttyUSB1; IC-735: radio 04h: no answer$/);
  const r = await a.report(false) as { civ: { radios: { model: string; address: string; answering: boolean }[] } };
  assert.deepEqual(r.civ.radios.map((x) => [x.model, x.address, x.answering]), [['IC-R7100', '34', true], ['IC-735', '04', false]]);
  // nothing asked again within a minute
  const n = p.calls.filter((c) => c.startsWith('serial ')).length;
  await a.civStep();
  assert.equal(p.calls.filter((c) => c.startsWith('serial ')).length, n);
  config = {};
  await a.helloStep();
  await a.civStep();
  assert.equal(a.jobs.civ?.state, 'off');
  assert.ok(p.calls.includes('serialClose /dev/ttyUSB1'));
  assert.equal(a.civRadios.length, 0);
});


// ── SSTV ───────────────────────────────────────────────────────────────────────────────────────────────────────
/** A rigctld that keeps PTT: 'T 1' / 'T 0' set it, 't' reads it. */
/** keyDelay: a T 1 takes effect (and is answered) that many ms late, as a slow rig would; onKey runs when one arrives. */
async function fakeRigctld(opts: { keyDelay?: number; onKey?: () => void; dropKeys?: number; stuck?: boolean; healthy?: boolean } = {}) {
  const { createServer } = await import('node:net');
  const st = { ptt: 0, log: [] as string[], pending: 0 };
  let dropped = 0;
  const srv = createServer((c) => c.on('data', (d) => {
    for (const line of d.toString().split('\n').filter(Boolean)) {
      st.log.push(line);
      if (line === 'T 1' && dropped < (opts.dropKeys ?? 0)) { dropped++; opts.onKey?.(); continue; }
      if (line === 'T 1' && opts.keyDelay) {
        st.pending++; opts.onKey?.();
        setTimeout(() => { st.pending--; st.ptt = 1; c.write('RPRT 0\n'); }, opts.keyDelay);
      } else if (line === 'T 0' && opts.stuck) c.write('RPRT -9\n');
      else if (line === 'f' && opts.healthy) c.write('14074000\n');
      else if (/^T [01]$/.test(line)) { st.ptt = Number(line[2]); c.write('RPRT 0\n'); } else if (line === 't') c.write(`${st.ptt}\n`); else c.write('RPRT -1\n');
    }
  }));
  await new Promise<void>((r) => srv.listen(0, '127.0.0.1', () => r()));
  return { st, port: (srv.address() as { port: number }).port, close: () => srv.close() };
}

test('agent: SSTV listening starts the capture without the Noise job and posts the audio at 12 kHz', async () => {
  let listen = true;
  const audio: unknown[] = [];
  const { a, p } = agentWith((path, body) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: 1 }, audio: { playback: 'radio-out', capture: 'radio-in' }, jobs: { noise: false } } });
    if (path === '/api/sstv/agent') return { listen };
    if (path === '/api/sstv/agent/audio') { audio.push(body); return { took: 1 }; }
    return {};
  });
  await a.helloStep();
  a.stationOn = true;
  await a.noiseStep();
  assert.ok(!p.calls.includes('noiseStart'), 'nothing to capture for yet');
  await a.sstvStep();
  assert.equal(a.sstvListen, true);
  await a.noiseStep();
  assert.ok(p.calls.includes('noiseStart'), 'the capture runs for SSTV');
  p.pcm = Buffer.from([1, 0, 2, 0]);
  await a.sstvStep();
  assert.deepEqual(audio, [{ rate: 12000, pcm: Buffer.from([1, 0, 2, 0]).toString('base64') }]);
  listen = false;
  await a.sstvStep();
  await a.noiseStep();
  assert.ok(p.calls.includes('noiseStop'), 'and stops when SSTV no longer listens');
});

test('agent: an SSTV picture keys the radio, plays at WSJT-X\'s level, unkeys at the end and reports it once', async () => {
  const rig = await fakeRigctld();
  const reports: unknown[] = [];
  let job: { id: number; seconds: number } | undefined = { id: 5, seconds: 2 };
  const { a, p, home } = agentWith((path, body) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') { reports.push((body as { playing?: unknown }).playing); const j = job; job = undefined; return { listen: false, ...(j ? { job: j } : {}) }; }
    if (path === '/api/sstv/agent/wav/5') return sstvWav(100);
    return {};
  });
  // WSJT-X's Pwr slider at -6.0 dB
  const ini = join(home, 'WSJT-X.ini');
  writeFileSync(ini, '[Common]\nOutAttenuation=60\n');
  p.wsjtxIni = () => ini;
  await a.helloStep();
  a.stationOn = true;
  try {
    await a.sstvStep();
    assert.equal(rig.st.ptt, 1, 'keyed');
    assert.deepEqual(p.calls.filter((c) => c.startsWith('play ')), ['play radio-out']);
    assert.equal(p.played!.readInt16LE(44), Math.round(20000 * Math.pow(10, -6 / 20)), 'the samples are scaled to WSJT-X\'s level');
    await a.sstvStep();
    assert.equal(rig.st.ptt, 1, 'still keyed while it plays');
    p.playing = false;
    await a.sstvStep();
    assert.equal(rig.st.ptt, 0, 'unkeyed when it ends');
    await a.sstvStep();
    assert.deepEqual(reports.slice(0, 5), [undefined, { id: 5, state: 'playing' }, { id: 5, state: 'playing' }, { id: 5, state: 'done' }, undefined]);
  } finally { rig.close(); }
});

test('agent: an SSTV picture stops on a cancel from the server and after 10 s without it', async () => {
  const rig = await fakeRigctld();
  let answer: unknown = { listen: false, job: { id: 7, seconds: 60 } };
  const { a, p, tick } = agentWith((path) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') return answer instanceof Error ? answer : answer;
    if (path.startsWith('/api/sstv/agent/wav/')) return sstvWav(100);
    return {};
  });
  await a.helloStep();
  a.stationOn = true;
  try {
    await a.sstvStep();
    assert.equal(rig.st.ptt, 1);
    answer = { listen: false, cancel: 7 };
    await a.sstvStep();
    assert.equal(rig.st.ptt, 0, 'cancel unkeys');
    assert.ok(p.calls.includes('playStop'));
    // a new picture, then the server goes away
    answer = { listen: false, job: { id: 8, seconds: 60 } };
    await a.sstvStep(); await a.sstvStep();
    assert.equal(a.sstv?.id, 8);
    assert.equal(rig.st.ptt, 1);
    answer = Object.assign(new Error('down'), { status: 502 });
    tick(5000); await a.sstvStep();
    assert.equal(rig.st.ptt, 1, 'a few seconds without the server are not enough');
    tick(6000); await a.sstvStep();
    assert.equal(rig.st.ptt, 0, 'over 10 s: unkeyed');
    assert.equal(a.sstv?.state, 'stopped');
  } finally { rig.close(); }
});

test('agent: an SSTV picture still being fetched when the app stops never keys the radio', async () => {
  const rig = await fakeRigctld();
  let agent: Agent | null = null;
  const { a, p } = agentWith((path) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') return { listen: false, job: { id: 9, seconds: 60 } };
    // the stop signal arrives while the WAV is on its way
    if (path === '/api/sstv/agent/wav/9') { void agent!.sstvAbort(); return sstvWav(100); }
    return {};
  });
  agent = a;
  await a.helloStep();
  a.stationOn = true;
  try {
    await a.sstvStep();
    assert.ok(!rig.st.log.includes('T 1'), 'never keyed');
    assert.equal(rig.st.ptt, 0);
    assert.ok(!p.calls.some((c) => c.startsWith('play ')), 'nothing played');
  } finally { rig.close(); }
});

test('agent: a stop while the key is still on its way to the radio waits for it and leaves the radio unkeyed', async () => {
  let agent: Agent | null = null;
  let abort: Promise<void> | null = null;
  const rig = await fakeRigctld({ keyDelay: 300, onKey: () => { abort = agent!.sstvAbort(); } });
  const { a } = agentWith((path) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') return { listen: false, job: { id: 10, seconds: 60 } };
    if (path === '/api/sstv/agent/wav/10') return sstvWav(100);
    return {};
  });
  agent = a;
  await a.helloStep();
  a.stationOn = true;
  try {
    const step = a.sstvStep();
    // (the key takes 300 ms to arrive; how soon it is sent depends on how busy the computer is)
    for (let i = 0; i < 1000 && !abort; i++) await new Promise((r) => setTimeout(r, 5));
    assert.ok(abort, 'the stop ran while the key was on its way');
    await abort;
    // the app exits right after this: nothing may still be on its way, and the radio must be unkeyed
    assert.equal(rig.st.pending, 0, 'no key still on its way');
    assert.equal(rig.st.ptt, 0, 'unkeyed');
    await step;
  } finally { rig.close(); }
});

test('agent: after a stop, keying makes no new try, so no T 1 reaches the radio after the last unkey', async () => {
  let agent: Agent | null = null;
  let abort: Promise<void> | null = null;
  // the radio does not answer the first two T 1s: without the stop, the third try would key it about 6 s later
  const rig = await fakeRigctld({ dropKeys: 2, onKey: () => { abort ??= agent!.sstvAbort(); } });
  const { a } = agentWith((path) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') return { listen: false, job: { id: 11, seconds: 60 } };
    if (path === '/api/sstv/agent/wav/11') return sstvWav(100);
    return {};
  });
  agent = a;
  await a.helloStep();
  a.stationOn = true;
  try {
    const step = a.sstvStep();
    await new Promise((r) => setTimeout(r, 50));
    assert.ok(abort, 'the stop ran while the first T 1 went unanswered');
    await abort;
    const at = rig.st.log.length;
    await step;
    await new Promise((r) => setTimeout(r, 4000));
    assert.equal(rig.st.log.filter((l) => l === 'T 1').length, 1, 'no second try at keying');
    assert.ok(!rig.st.log.slice(at).includes('T 1'), 'nothing keyed after the stop finished');
    assert.equal(rig.st.ptt, 0);
  } finally { rig.close(); }
});

const pictures = (id: number) => readdirSync(tmpdir()).filter((f) => f.startsWith(`w1giv-sstv-${id}-${process.pid}-`));
const sstvAgent = (port: number, id: number, more: Record<string, unknown> = {}) => {
  // the first poll hands the picture out, the second is the app's last question before it keys
  let given = 0;
  return agentWith((path) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') { if (given++) return { listen: false, ...(given > 2 ? more : {}) }; return { listen: false, job: { id, seconds: 60 } }; }
    if (path === `/api/sstv/agent/wav/${id}`) return sstvWav(100);
    return {};
  });
};

for (const [how, answer, state] of [
  ['stopped from the site', { listen: false, cancel: 9110 }, 'stopped'],
  ['no answer from the server', Object.assign(new Error('down'), { status: 502 }), 'error'],
] as const) test(`agent: a picture whose sound file took long never keys the radio: ${how} meanwhile`, async () => {
  const rig = await fakeRigctld();
  let fetched = false;
  const said: unknown[] = [];
  const { a, p } = agentWith((path, body) => {
    if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
    if (path === '/api/sstv/agent') { said.push((body as { playing?: unknown }).playing); return fetched ? answer : { listen: false, job: { id: 9110, seconds: 60 } }; }
    // Stop is pressed, or the server goes away, while the file is on its way
    if (path === '/api/sstv/agent/wav/9110') { fetched = true; return sstvWav(100); }
    return {};
  });
  await a.helloStep();
  a.stationOn = true;
  try {
    await a.sstvStep();
    assert.deepEqual(said, [undefined, { id: 9110, state: 'playing' }], 'asked once more before the key');
    assert.ok(!rig.st.log.includes('T 1'), 'never keyed');
    assert.equal(a.sstv!.state, state);
    assert.ok(!p.calls.some((c) => c.startsWith('play ')), 'nothing played');
    assert.deepEqual(pictures(9110), []);
  } finally { rig.close(); }
});

test('agent: a sound player that hangs does not keep the radio keyed', async () => {
  const rig = await fakeRigctld();
  const { a, p } = sstvAgent(rig.port, 9101, { cancel: 9101 });
  await a.helloStep();
  a.stationOn = true;
  try {
    await a.sstvStep();
    assert.equal(rig.st.ptt, 1);
    let free = () => {};
    p.playStop = () => new Promise<void>((r) => { free = r; });
    const step = a.sstvStep();
    for (let i = 0; i < 100 && rig.st.ptt; i++) await new Promise((r) => setTimeout(r, 20));
    assert.equal(rig.st.ptt, 0, 'unkeyed while the player still hangs');
    free(); await step;
  } finally { rig.close(); }
});

test('agent: two station apps on one computer do not take each other\'s picture away, and none is left behind', async () => {
  const rigs = [await fakeRigctld(), await fakeRigctld()];
  const two = rigs.map((r) => sstvAgent(r.port, 9102));
  try {
    for (const { a } of two) { await a.helloStep(); a.stationOn = true; await a.sstvStep(); }
    assert.equal(new Set(two.map(({ a }) => a.sstv!.path)).size, 2);
    await two[0]!.a.sstvAbort();
    assert.ok(existsSync(two[1]!.a.sstv!.path), 'the other one keeps its file');
    await two[1]!.a.sstvAbort();
    assert.deepEqual(pictures(9102), []);
  } finally { rigs.forEach((r) => r.close()); }
});

test('agent: a picture that did not start and a radio that will not unkey: both are said, and the file is gone', async () => {
  const rig = await fakeRigctld({ stuck: true });
  const { a, p } = sstvAgent(rig.port, 9103);
  p.playStart = async () => 'the player is broken';
  await a.helloStep();
  a.stationOn = true;
  try {
    await a.sstvStep();
    assert.equal(a.sstv!.state, 'error');
    assert.equal(a.sstv!.error, 'the player is broken; the radio did not confirm it went back to receive');
    assert.deepEqual(pictures(9103), []);
  } finally { rig.close(); }
});

test('agent: a WSJT-X path set on the site is looked for at once, not at the next full report', async () => {
  const c = agentWith(() => HELLO({ config: { wsjtx: { path: '/opt/wsjtx/bin/wsjtx' } } }));
  const hints: (string | undefined)[] = [];
  c.p.findWsjtx = async (hint?: string) => { hints.push(hint); return hint ? { exe: hint } : null; };
  await c.a.helloStep();
  assert.equal(c.a.wsjtxExe, '/opt/wsjtx/bin/wsjtx');
  assert.deepEqual(hints, [undefined, '/opt/wsjtx/bin/wsjtx']);
  await c.a.helloStep();
  assert.equal(hints.length, 2, 'the same path is not looked for again');
});

test('agent: a failed or hung look for WSJT-X never holds up the Halt', async () => {
  for (const broken of ['fails', 'hangs']) {
    let up = true;
    const { a, p, tick } = agentWith(() => (up ? HELLO() : Object.assign(new Error('down'), { status: 502 })));
    await a.helloStep();
    a.wsjtxExe = '/usr/bin/wsjtx';
    p.processes = () => (broken === 'fails' ? Promise.reject(new Error('cannot look')) : new Promise<Proc[]>(() => {}));
    up = false;
    tick(61_000);
    let held: NodeJS.Timeout | undefined;
    await Promise.race([a.linkStep(), new Promise((_, no) => { held = setTimeout(() => no(new Error('the Halt waited for the look')), 5000); })]);
    clearTimeout(held);
    assert.deepEqual(p.calls, ['haltTx'], broken);
  }
});

test('windows: the process list has a lane of its own, apart from the device queries', async () => {
  const p = new WindowsPlatform();
  const asked: string[] = [];
  (p as unknown as { lane: (n: string) => unknown }).lane = (name) => ({ call: async (cmd: string) => { asked.push(`${name} ${cmd}`); return []; } });
  await p.devices();
  await p.processes('wsjtx.exe');
  assert.deepEqual(asked, ['watch devices', 'procs processes']);
});

/** A picture ended while rigctld could not unkey: the radio is left keyed. */
async function leftKeyed(opts: { healthy?: boolean } = {}) {
  const o = { ...opts, stuck: false };
  const rig = await fakeRigctld(o);
  const { a, p } = agentWith((path) => (path === '/api/station/hello' ? HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port } } }) : {}));
  await a.helloStep();
  assert.equal(await a.ptt(true), true);
  o.stuck = true;
  assert.equal(await a.ptt(false), false);
  o.stuck = false;
  assert.equal(rig.st.ptt, 1);
  rig.st.log.length = 0;
  p.processes = async (image: string) => (image === 'rigctld' ? [{ pid: 7, cmd: `rigctld -t ${rig.port}` }] : []);
  return { a, p, rig, o };
}

test('agent: an unkey that failed is sent again until the radio reads receive', async () => {
  const { a, rig, o } = await leftKeyed();
  try {
    o.stuck = true;
    for (let i = 0; i < 4; i++) await a.unkeyStep();
    assert.equal(rig.st.ptt, 1);
    o.stuck = false;
    await a.unkeyStep();
    assert.equal(rig.st.ptt, 0);
    assert.ok(!rig.st.log.includes('T 1'));
    rig.st.log.length = 0;
    await a.unkeyStep();
    assert.deepEqual(rig.st.log, [], 'done: nothing more');
  } finally { rig.close(); }
});

test('agent: a radio that may be keyed is unkeyed when rigctld starts and when the radio returns', async () => {
  const started = await leftKeyed();
  try {
    started.a.rigctldExe = '/nonexistent/rigctld';
    await started.a.startRigctld();
    for (let i = 0; i < 200 && started.rig.st.ptt; i++) await new Promise((r) => setTimeout(r, 20));
    assert.equal(started.rig.st.ptt, 0, 'rigctld started');
  } finally { started.rig.close(); }
  const back = await leftKeyed({ healthy: true });
  try {
    back.a.stationOn = true;
    Object.assign(back.a, { rigWanted: true, radioDown: true });
    await back.a.rigStep();
    assert.equal(back.rig.st.ptt, 0, 'the radio is back');
  } finally { back.rig.close(); }
});

test('agent: a picture that cannot be played never keys', async () => {
  for (const noSpeaker of [false, true]) {
    const rig = await fakeRigctld();
    const wav = sstvWav(100);
    if (!noSpeaker) wav[16] = 200; // a chunk length that runs past the samples
    const { a, p } = agentWith((path) => {
      if (path === '/api/station/hello') return HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
      if (path === '/api/sstv/agent/wav/5') return wav;
      return {};
    });
    try {
      await a.helloStep();
      p.noSpeaker = noSpeaker;
      await a.sstvStart({ id: 5, seconds: 2 });
      assert.ok(!rig.st.log.includes('T 1'), `noSpeaker ${noSpeaker}`);
      assert.ok(!p.calls.some((c) => c.startsWith('play ')));
    } finally { rig.close(); }
  }
});

test('agent: a restart of WSJT-X takes PTT off after closing it', async () => {
  const rig = await fakeRigctld();
  const { a } = agentWith((path) => (path === '/api/station/hello' ? HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: rig.port } } }) : {}));
  try {
    await a.helloStep();
    a.wsjtxExe = '/usr/bin/wsjtx';
    rig.st.ptt = 1; // a WSJT-X that was killed while it keyed
    await a.restartWsjtx('test', true);
    assert.equal(rig.st.ptt, 0);
  } finally { rig.close(); }
});

test('host.ps1: the Halt lists no processes, tries every window and reads Enable Tx back', () => {
  const ps = readFileSync(join(import.meta.dirname, '..', 'station', 'windows', 'host.ps1'), 'utf8');
  const halt = ps.slice(ps.indexOf('function Get-WsjtxWindows'), ps.indexOf('function Get-Hold'));
  assert.ok(halt.length > 0);
  for (const never of ['Get-Process', 'Get-CimInstance', 'Get-WmiObject', 'Find-Control']) assert.ok(!halt.includes(never), `${never} in the Halt path`);
  assert.match(halt, /foreach \(\$h in \(Get-WsjtxWindows\)\)/);
  assert.ok(halt.indexOf('.Invoke()') < halt.indexOf('still on after Halt Tx'));
});

test('agent: a version that did not install is not tried again by a restarted app, and less often after three tries', async () => {
  const first = agentWith(() => HELLO({ update: { version: '1.3.0' }, idle: { idle: true, reason: 'radio off' } }));
  const { srv, home } = first;
  let clock = 1_000_000;
  const desired = join(home, 'desired-version');
  /** A new app on the same computer: did it try to install? */
  const restarted = async (ms: number) => {
    clock += ms;
    rmSync(desired, { force: true });
    const a = new Agent(new FakePlatform(), new Client('http://192.0.2.1:8080/', 'tok', srv.f), '1.2.0', home, () => clock);
    await a.helloStep();
    return { a, tried: existsSync(desired) };
  };
  assert.equal((await restarted(0)).tried, true);
  assert.equal((await restarted(60_000)).tried, false);
  const later = await restarted(600_000);
  assert.equal(later.tried, false);
  assert.equal(later.a.updateState.state, 'failed');
  await later.a.helloStep();
  assert.ok((srv.seen.at(-1)!.body as { state?: { problems?: string[] } }) !== null);
  assert.ok([...later.a.problems].some((m) => m.includes('1.3.0 did not work')), 'shown as a problem');
  assert.equal((await restarted(3_600_000)).tried, true);
  assert.equal((await restarted(3_600_000)).tried, true);
  assert.equal((await restarted(3_600_000)).tried, false, 'three tries: now a day');
  assert.equal((await restarted(86_400_000)).tried, true);
});

test('run.lock: a second app for the folder is refused until the first lets go', { skip: process.platform === 'win32' }, async () => {
  const home = mkdtempSync(join(tmpdir(), 'w1giv-lock-'));
  const warned: string[] = [];
  const first = await lockRun(home, (t) => warned.push(t));
  assert.ok(first);
  assert.equal(await lockRun(home, (t) => warned.push(t)), null);
  first.release();
  const next = await lockRun(home, (t) => warned.push(t));
  assert.ok(next);
  next.release();
  assert.deepEqual(warned, []);
  assert.match(readFileSync(join(import.meta.dirname, '..', 'station', 'src', 'main.ts'), 'utf8'), /if \(!running\)/);
});

test('play check: the playback device is opened, not only listed (both Windows hosts too)', { skip: process.platform === 'win32' }, async () => {
  const bin = mkdtempSync(join(tmpdir(), 'w1giv-pa-'));
  writeFileSync(join(bin, 'pactl'), '#!/bin/sh\necho \'[{"name":"radio_out","description":"Radio out"}]\'\n', { mode: 0o755 });
  writeFileSync(join(bin, 'paplay'), `#!/bin/sh\necho "$1" >> ${join(bin, 'opened')}\n[ -e ${join(bin, 'busy')} ] && { echo 'Stream error: busy' >&2; exit 1; }\nexit 0\n`, { mode: 0o755 });
  const wav = join(bin, 'picture.wav');
  writeFileSync(wav, sstvWav(100));
  const path = process.env.PATH;
  process.env.PATH = `${bin}:${path}`;
  try {
    const p = new LinuxPlatform();
    assert.equal(await p.playCheck('radio', wav), '');
    assert.equal(readFileSync(join(bin, 'opened'), 'utf8'), '--device=radio_out\n');
    writeFileSync(join(bin, 'busy'), '');
    assert.match(await p.playCheck('radio', wav), /did not open: Stream error: busy/);
    p.close();
  } finally { process.env.PATH = path; }
  const read = (f: string) => readFileSync(join(import.meta.dirname, '..', f), 'utf8');
  const ps = read('station/windows/host.ps1');
  const at = ps.indexOf('public static class W1Play');
  const check = ps.slice(ps.indexOf('public static string Check(', at), ps.indexOf('public static string Start(', at));
  assert.ok(check.includes('waveOutOpen(') && check.includes('waveOutClose('));
  const rs = read('rust/crates/station/src/platform/windows/audio.rs');
  const rust = rs.slice(rs.indexOf('pub fn check('), rs.indexOf('fn start_inner('));
  assert.ok(rust.includes('waveOutOpen(') && rust.includes('waveOutClose('));
});

test('an answer that does not end is cut off at its limit, and the app goes on', async () => {
  // as much as is asked for, a megabyte at a time: counted, not taken from any header
  let sent = 0, endless = true;
  const f = (async () => new Response(endless
    ? new ReadableStream({ pull(c) { sent++; c.enqueue(new Uint8Array(1 << 20).fill(0x20)); if (sent > 1000) c.close(); } })
    : '{"ok":true}', { headers: { 'content-length': '2' } })) as unknown as typeof fetch;
  const client = new Client('http://192.0.2.1:8080', 'tok', f);
  await assert.rejects(client.call('/api/station/hello', {}), /too large \(over 2 MB\)/);
  assert.ok(sent < 10, String(sent));
  sent = 0;
  await assert.rejects(client.bytes('/api/sstv/agent/wav/1'), /too large \(over 20 MB\)/);
  assert.ok(sent < 30, String(sent));
  endless = false;
  assert.deepEqual(await client.call('/api/station/hello', {}), { ok: true });
  endless = true; sent = 0;
  const a = new Agent(new FakePlatform(), client, '1.2.0', mkdtempSync(join(tmpdir(), 'w1giv-limit-')));
  await assert.rejects(a.updateWindows('1.3.0', f), /too large/);
  assert.ok(sent < 10, String(sent));
});

test('agent: the installer is started as a step the watch waits out, but not while the radio may transmit', async () => {
  const { a } = agentWith(() => HELLO());
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  a.releaseKey = publicKey.export({ type: 'spki', format: 'pem' }).toString();
  const exe = 'not a program';
  const sums = `${createHash('sha256').update(exe).digest('hex')}  W1GIV-Station-Setup-1.3.0.exe\n`;
  const f = (async (url: string) => new Response(url.endsWith('.sig') ? cryptoSign(null, Buffer.from(sums), privateKey).toString('base64') : url.endsWith('SUMS') ? sums : exe)) as unknown as typeof fetch;
  let long = 0;
  a.longStep = (run) => { long++; return run(); };
  await a.updateWindows('1.3.0', f);
  assert.equal(long, 1);
  a.mayBeKeyed = true;
  await a.updateWindows('1.3.0', f);
  assert.equal(long, 1);
});

// ── audio: the sound card that stops sending ─────────────────────────────────────────────────────────────────────────
function deadCard(rigPort: number) {
  const r = agentWith((path) => (path === '/api/station/hello' ? rigHello(rigPort) : { pollMs: 1000 }));
  const restarts: number[] = [];
  r.p.restartSoundCard = async () => { r.p.calls.push('restartSoundCard'); restarts.push(1); return ''; };
  r.p.present = true;
  r.a.pause = async () => {};
  return { ...r, restarts };
}

test('audio: no receive audio for 45 s restarts the sound card once the radio reads receive, at most every 10 min and 3 times an hour', async () => {
  const rig = await fakeRigctld();
  const { a, p, tick, restarts } = deadCard(rig.port);
  await a.helloStep();
  a.stationOn = true;
  await a.noiseStep(); // starts listening
  await a.noiseStep(); // the first look: the clock starts
  tick(30_000);
  await a.noiseStep();
  assert.equal(restarts.length, 0, 'not before 45 s');
  tick(16_000);
  await a.noiseStep();
  assert.equal(restarts.length, 1);
  assert.ok(rig.st.log.includes('T 0') && rig.st.log.includes('t'), 'the radio was asked to be and to read receive first');
  assert.ok(p.calls.indexOf('noiseStop') < p.calls.indexOf('restartSoundCard'), 'the capture let go of it first');
  assert.equal(a.jobs.audio?.state, 'restarted', 'ok only once audio comes again');
  assert.equal(a.recovering, false);
  const drain = p.noiseDrain;
  p.noiseDrain = async () => ({ blocks: [[0, -60, -55, -20]], device: 'radio-in', error: '', idleMs: 0 });
  await a.noiseStep(); await a.noiseStep(); // listens again, then hears
  assert.equal(a.jobs.audio?.state, 'ok');
  assert.match(a.jobs.audio!.detail!, /receive audio back/);
  p.noiseDrain = drain;
  // still dead: not again within 10 min
  for (let i = 0; i < 3; i++) { tick(60_000); await a.noiseStep(); }
  assert.equal(restarts.length, 1);
  tick(10 * 60_000); await a.noiseStep(); await a.noiseStep(); tick(46_000); await a.noiseStep();
  assert.equal(restarts.length, 2);
  tick(11 * 60_000); await a.noiseStep(); await a.noiseStep(); tick(46_000); await a.noiseStep();
  assert.equal(restarts.length, 3);
  tick(11 * 60_000); await a.noiseStep(); await a.noiseStep(); tick(46_000); await a.noiseStep();
  assert.equal(restarts.length, 3, 'a fourth in the hour is left to the operator');
  assert.equal(a.jobs.audio?.state, 'error');
  assert.match(a.jobs.audio!.detail!, /turn the radio off and on/);
  rig.close();
});

test('audio: blocks coming in keep the clock fresh; a keyed radio, a picture or no setup never restarts it', async () => {
  const rig = await fakeRigctld({ stuck: true });
  const { a, p, tick, restarts } = deadCard(rig.port);
  await a.helloStep();
  a.stationOn = true;
  await a.noiseStep(); await a.noiseStep();
  // audio comes: never dead
  p.noiseDrain = async () => ({ blocks: [[0, -60, -55, -20]], device: 'radio-in', error: '', idleMs: 0 });
  for (let i = 0; i < 5; i++) { tick(30_000); await a.noiseStep(); }
  assert.equal(restarts.length, 0);
  p.noiseDrain = async () => ({ blocks: [], device: 'radio-in', error: '', idleMs: 0 });
  // keying under way: waits
  a.keying = true; tick(50_000); await a.noiseStep(); a.keying = false;
  assert.equal(restarts.length, 0);
  // the radio will not say it is on receive (stuck keyed): left alone
  rig.st.ptt = 1;
  await a.noiseStep();
  assert.equal(restarts.length, 0);
  assert.equal(a.jobs.audio?.state, 'error');
  assert.match(a.jobs.audio!.detail!, /did not confirm it is on receive/);
  rig.close();
  // no task set up: said, nothing else
  const b = agentWith((path) => (path === '/api/station/hello' ? HELLO({ config: { audio: { playback: 'radio-out', capture: 'radio-in' } } }) : { pollMs: 1000 }));
  b.p.restartSoundCard = async () => 'not set up: run allow-sound-card-restart.ps1 once as administrator';
  b.a.pause = async () => {};
  await b.a.helloStep(); b.a.stationOn = true;
  await b.a.noiseStep(); await b.a.noiseStep(); b.tick(46_000); await b.a.noiseStep();
  assert.equal(b.a.jobs.audio?.state, 'error');
  assert.match(b.a.jobs.audio!.detail!, /not set up/);
});

test('audio: nothing keys while the sound card restarts, and the guard is closed meanwhile', async () => {
  const rig = await fakeRigctld();
  const { a, p, tick } = deadCard(rig.port);
  await a.helloStep();
  a.stationOn = true;
  await a.noiseStep(); await a.noiseStep();
  await a.guard.listen(0);
  assert.ok(a.guard.listening);
  let during: { ptt: boolean; listening: boolean } | null = null;
  p.restartSoundCard = async () => { during = { ptt: await a.ptt(true), listening: a.guard.listening }; return ''; };
  tick(46_000);
  await a.noiseStep();
  assert.deepEqual(during, { ptt: false, listening: false }, 'a picture that comes in meanwhile cannot key, nothing reaches rigctld');
  assert.ok(!rig.st.log.includes('T 1'));
  rig.close();
});

test('audio: the restart task\'s answer is read, not taken for granted', () => {
  assert.equal(cardResult('result 0\r\n'), '');
  assert.match(cardResult('missing'), /not set up/);
  assert.match(cardResult('timeout'), /90 s/);
  assert.match(cardResult('notstarted 1'), /did not start \(schtasks ended with 1\)/);
  assert.match(cardResult('result 3010'), /3010/);
  assert.match(cardResult('result -2147024891'), /pnputil ended with -2147024891: if the radio is on another USB port/);
  assert.match(cardResult(''), /could not be checked: no answer/);
  assert.match(cardResult('Get-ScheduledTask : Access is denied\n  at line 3'), /could not be checked: Get-ScheduledTask : Access is denied at line 3/);
  assert.match(cardResult('result 1; Remove-Item'), /could not be checked/);
});
