// The guard in front of rigctld (station/src/guard.ts): a web page on the radio computer cannot key the radio through
// it, honest rig clients pass as before, and nothing about the guard leaves the radio keyed. Invented data only.
// (The Rust app's twin: rust/crates/station/tests/guard.rs.)
import { strict as assert } from 'node:assert';
import { spawn } from 'node:child_process';
import { chmodSync, closeSync, copyFileSync, existsSync, mkdtempSync, mkdirSync, openSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { connect, createServer, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { after, test } from 'node:test';
import { PassThrough } from 'node:stream';
import { Agent } from '../station/src/agent.js';
import { CivBus, CivRadio, serveRadio } from '../station/src/civ.js';
import { Client } from '../station/src/client.js';
import { supervise } from '../station/src/supervise.js';
import { addrInCmd, checkLine, Guard, pickAddr, readHidden } from '../station/src/guard.js';
import { WindowsPlatform } from '../station/src/platform/windows.js';
import { logTo } from '../station/src/log.js';
import { Life, prepareWatcher, startUnkeyWatch, unkeyUntilReceive, unkeyWatch, watcherCopy } from '../station/src/watch.js';
import { FakePlatform, fakeServer, HELLO } from './fakes/station.js';

const skip = process.platform !== 'linux';
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const until = async (what: string, ok: () => boolean, ms = 10_000) => {
  const end = Date.now() + ms;
  while (!ok()) { if (Date.now() > end) assert.fail(`timed out: ${what}`); await sleep(20); }
};
const cleanup: (() => void)[] = [];
after(() => { for (const f of cleanup.reverse()) f(); });
const dir = () => { const d = mkdtempSync(join(tmpdir(), 'w1giv-guard-')); cleanup.push(() => rmSync(d, { recursive: true, force: true })); return d; };

/** A rigctld that does what the real one does with a POST: runs any line it knows and skips the rest. */
async function fakeRig() {
  const st = { got: '', keyed: false, open: new Set<Socket>(), closed: 0 };
  const server = createServer((s) => {
    st.open.add(s);
    let buf = '';
    s.on('error', () => {});
    s.on('close', () => { st.open.delete(s); st.closed++; });
    s.on('data', (d) => {
      const text = d.toString('latin1');
      st.got += text; buf += text;
      let nl;
      while ((nl = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, nl).trim(); buf = buf.slice(nl + 1);
        if (/^\+?T 1$/.test(line)) st.keyed = true;
        if (/^\+?T 0$/.test(line)) st.keyed = false;
        s.write(line.endsWith('t') ? `${st.keyed ? 1 : 0}\n` : 'RPRT 0\n');
      }
    });
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  cleanup.push(() => { server.close(); for (const s of st.open) s.destroy(); });
  return { st, server, port: (server.address() as { port: number }).port };
}

async function freePort(): Promise<number> {
  const s: Server = createServer();
  await new Promise<void>((r) => s.listen(0, '127.0.0.1', () => r()));
  const p = (s.address() as { port: number }).port;
  await new Promise((r) => s.close(r));
  return p;
}

async function guarded() {
  const rig = await fakeRig(), port = await freePort();
  const guard = new Guard(() => ({ host: '127.0.0.1', port: rig.port }), '127.0.0.1');
  await guard.listen(port);
  cleanup.push(() => guard.close());
  return { rig, port, guard };
}

/** A client: what it got back, and whether it was closed. */
function client(port: number) {
  const s = connect({ host: '127.0.0.1', port });
  const c = { s, got: '', closed: false, send: (t: string) => s.write(t, 'latin1') };
  s.on('data', (d) => { c.got += d.toString('latin1'); });
  s.on('error', () => {});
  s.on('close', () => { c.closed = true; });
  cleanup.push(() => s.destroy());
  return c;
}

const post = 'POST / HTTP/1.1\r\nHost: 127.0.0.1:4532\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\nT 1\n';

test('guard: a POST with "T 1" in its body keys a rigctld, and reaches none behind the guard', async () => {
  const { rig, port } = await guarded();
  const bare = client(rig.port);
  bare.send(post);
  await until('the bare rigctld is keyed', () => rig.st.keyed);
  rig.st.keyed = false; rig.st.got = '';
  const c = client(port);
  c.send(post);
  await until('closed', () => c.closed);
  await sleep(100);
  assert.equal(rig.st.got, '');
  assert.equal(rig.st.keyed, false);
});

test('guard: HTTP after a good line, a byte at a time, TLS, a long line: closed, and nothing of it goes on', async () => {
  for (const [name, first, bad] of [
    ['http later', 'f\n', 'GET /x HTTP/1.1\nT 1\n'],
    ['a header', 'f\n', 'X-Thing: 1\nT 1\n'],
    ['a path', '', '/T 1\nT 1\n'],
    ['TLS', '', '\x16\x03\x01\x02\x00T 1\n'],
    ['a zero byte', 'f\n', 'T \x001\nT 1\n'],
    ['a long line', 'f\n', `${'f '.repeat(600)}\nT 1\n`],
    ['a long line with no end', '', 'f'.repeat(5000)],
  ] as const) {
    const { rig, port } = await guarded();
    const c = client(port);
    c.send(first + bad);
    await until(`${name}: closed`, () => c.closed);
    await sleep(50);
    assert.equal(rig.st.got, first, name);
  }
  const { rig, port } = await guarded();
  const c = client(port);
  c.s.setNoDelay(true);
  for (const ch of post) { if (c.closed) break; c.send(ch); await sleep(1); }
  await until('closed', () => c.closed);
  assert.equal(rig.st.got, '');
});

test('guard: CRLF lines and a line in pieces pass whole', async () => {
  const { rig, port } = await guarded();
  const c = client(port);
  c.send('+f\r\n');
  c.send('T ');
  await sleep(50);
  assert.equal(rig.st.got, '+f\r\n', 'half a line waits');
  c.send('0\r\n');
  await until('both', () => rig.st.got === '+f\r\nT 0\r\n');
});

// What Hamlib 4.7.1's NET rigctl (netrigctl.c, what WSJT-X uses) and the W1GIV server send
const SEND_RAW = '+\\send_raw 14 xFE;xFE;x88;xE0;x08;xA0;x01;xFD\n';
const HONEST = ['\\chk_vfo', '\\dump_state', '\\get_powerstat', '\\set_powerstat 1', 'f', 'F 14074000.000000', 'm', 'M PKTUSB 3000', 'M ?', 'V VFOA', 'v', 'T 0', 'T 1', 't',
  's', 'S 0 VFOA', 'i', 'I 14076000', 'x', 'X USB 2400', 'l RFPOWER', 'L RFPOWER 0.500000', 'l STRENGTH', 'u TUNER', 'U TUNER 1', 'G TUNE', 'G FROM_VFO', 'G TO_VFO', 'j', 'J 0', 'z', 'n',
  '\\get_dcd', '\\get_lock_mode', '\\set_lock_mode 0', '\\get_vfo_info VFOA', 'y 0', 'q', '_', '1', '\\get_rptr_shift', '\\set_rptr_shift None', '\\get_rptr_offs', '\\get_ctcss_tone',
  '\\get_ctcss_sql', '\\get_func TONE', '\\get_func TSQL', 'E 12', '\\set_mem 12', 'B 1', 'b CQ CQ DE N0CALL w W /P?', '\\send_morse TEST', '\\stop_morse', '\\get_clock',
  '\\set_clock 2026-01-02T03:04:05+00', '+f', '+\\get_freq', ';f', '|f', ',\\get_mode', 'f m t', '+f +m', '2 0.5 14074000 USB', '# a comment w', '', '\\set_vfo_opt 0'];

test('guard: what WSJT-X and the server send passes byte for byte, and replies come back', async () => {
  for (const line of HONEST) assert.equal(checkLine(line, { vfo: false }), null, line);
  assert.equal(checkLine(SEND_RAW.slice(0, -1), { vfo: false }), null);
  const { rig, port } = await guarded();
  const c = client(port);
  const hello = `\\chk_vfo\n\\dump_state\nv\nf\nm\nM PKTUSB 3000\ns\nt\nT 1\nT 0\n${SEND_RAW}`;
  c.send(hello);
  await until('all of it', () => rig.st.got === hello);
  await until('all answers', () => c.got.split('\n').length === hello.split('\n').length);
  assert.ok(!c.closed);
  // VFO mode (rigctld -o, or set_vfo_opt): the VFO word comes first
  const vfo = { vfo: false };
  for (const l of ['\\set_vfo_opt 1', 'F VFOA 14074000', 'f VFOA', 'T VFOB 0', '\\dump_state']) assert.equal(checkLine(l, vfo), null, l);
  assert.notEqual(checkLine('t', vfo), null, 'its VFO would be the next line');
});

test('guard: a refused command cannot be hidden in a line or across lines', () => {
  for (const line of [
    'w \\0xfe', 'W x 1', 'f w', 'fw', 'f;w x', '+w x', '\\send_cmd x', '\\send_cmd_rx x 1', 'M ? w x', 'u ? w', 'T 0 w x', 'F 1 m w', '"w x', '++w x',
    // a second punctuation character is a command ('*' is reset, which takes a word): what follows would shift
    ';* M w x', '**1 w',
    // a name split: rigctld reads the letter, skips spaces, reads the rest
    '\\s end_raw -1 x41', '\\ send_raw 1 x41',
    // send_raw in any form but the server's
    'f \\send_raw 14 x41', '\\send_raw -1 x41', '\\send_raw 14 0x41', '\\send_raw ; x41', '\\send_raw 999 x41', `\\send_raw 14 ${Array(65).fill('x41').join(';')}`,
    '\\send_raw 14 x41;x', '\\send_raw 14', '\\send_raw', '+\\send_raw 14 x41 w x',
    // what would read on into the next line
    'F', 'M USB', 'b', `b ${'A'.repeat(600)}`, 'H 0', '\\set_channel 0', `F ${'1'.repeat(600)}`,
    'Z', '\\nonsense', 'f k(', '\\',
  ]) assert.notEqual(checkLine(line, { vfo: false }), null, line);
});

test('guard: one stalled client does not hold up another; closes are passed on both ways', async () => {
  const { rig, port } = await guarded();
  const stalled = client(port);
  stalled.send('T ');
  stalled.s.pause();
  const c = client(port);
  c.send('T 0\n');
  await until('answered', () => c.got.includes('RPRT 0'), 1000);
  await sleep(50);
  assert.equal(rig.st.open.size, 1, 'rigctld is connected to for a first whole line, not before');
  stalled.s.write('0\n');
  await until('two upstream', () => rig.st.open.size === 2);
  c.s.destroy();
  await until('its upstream closed', () => rig.st.open.size === 1, 1000);
  // a client that sends and leaves at once: its line still arrives
  rig.st.got = '';
  const gone = client(port);
  gone.s.end('T 0\n');
  await until('arrived', () => rig.st.got.includes('T 0\n'), 1000);
  // rigctld ends: its clients hear it at once
  const d = client(port);
  d.send('f\n');
  await until('answered', () => d.got.includes('RPRT'));
  rig.server.close();
  for (const s of rig.st.open) s.destroy();
  await until('closed with rigctld', () => d.closed, 1000);
  const e = client(port);
  e.send('f\n');
  await until('and a new one is closed at its first line', () => e.closed, 1000);
});

test('guard: the CI-V ports close on what a browser sends', async () => {
  const bus = new CivBus(async () => Buffer.alloc(0), async () => {});
  const port = await freePort();
  const srv = await serveRadio(new CivRadio(bus, 'IC-735'), '127.0.0.1', port);
  cleanup.push(() => srv.close());
  const ok = client(port);
  ok.send('+t\r\n');
  await until('answered', () => ok.got.includes('RPRT 0'));
  const c = client(port);
  c.send('POST / HTTP/1.1\r\nHost: x\r\n\r\nF 7074000\n');
  await until('closed', () => c.closed);
  assert.equal(c.got, '');
});

test('guard: rigctld gets a new hidden address, read back from its command line', () => {
  const seen = new Set<string>();
  for (let i = 0; i < 200; i++) {
    const a = pickAddr('linux');
    assert.match(a.host, /^127\.\d+\.\d+\.\d+$/);
    assert.ok(!a.host.startsWith('127.0.0.') && a.port >= 20_000);
    seen.add(`${a.host}:${a.port}`);
  }
  assert.equal(seen.size, 200);
  assert.equal(pickAddr('darwin').host, '127.0.0.1');
  assert.deepEqual(addrInCmd('"C:\\x\\rigctld-wsjtx.exe" -m 3070 -r COM6 --port=4532 -T 127.3.4.5 -t 30123'), { host: '127.3.4.5', port: 30123 });
  assert.equal(addrInCmd('rigctld -m 3070 -T 0.0.0.0 -t 4532'), null);
});

// ── the app around the guard ────────────────────────────────────────────────────────────────────────────────────
/** An app whose rigctld is the stand-in program, which really listens where it is told. */
async function app() {
  const home = dir(), exe = join(home, 'rigctld'), rigLog = join(home, 'rig.log'), port = await freePort();
  copyFileSync(new URL('./fakes/rigctld-stand-in.cjs', import.meta.url), exe);
  chmodSync(exe, 0o755);
  writeFileSync(rigLog, '');
  process.env.RIG_LOG = rigLog;
  const lines = () => readFileSync(rigLog, 'utf8').split('\n');
  cleanup.push(() => { for (const m of readFileSync(rigLog, 'utf8').matchAll(/pid (\d+)/g)) try { process.kill(Number(m[1])); } catch { /* gone */ } });
  return { home, exe, port, lines };
}
const agent = (home: string, port: number, exe: string) => {
  const p = new FakePlatform();
  const hello = HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: port } } });
  const srv = fakeServer((path) => (path === '/api/station/hello' ? hello : {}));
  const a = new Agent(p, new Client('http://192.0.2.1:8080/', 'tok', srv.f), '1.2.0', home);
  a.config = hello.config;
  a.rigctldExe = exe;
  a.rigSettleMs = 1;
  cleanup.push(() => { a.dispose(); (a as unknown as { rigChild: { kill(): void } | null }).rigChild?.kill(); });
  return { a, p, hello };
};

test('app: rigctld is hidden, the station port relays to it, and the app reaches it without the guard', { skip }, async () => {
  const { home, exe, port, lines } = await app();
  const { a } = agent(home, port, exe);
  await a.startRigctld();
  await until('rigctld listens', () => lines().some((l) => l.startsWith('listening 127.')));
  const [, host, hidden] = lines().find((l) => l.startsWith('listening'))!.split(' ');
  assert.ok(!host!.startsWith('127.0.0.') && Number(hidden) !== port, `${host} ${hidden}`);
  assert.deepEqual(readHidden(home), { host, port: Number(hidden) });
  assert.ok(!JSON.stringify(a.jobs).includes(host!), 'the address is not reported');
  const c = client(port);
  c.send('f\n');
  await until('relayed', () => c.got.includes('RPRT 0'));
  a.guard.close();
  assert.equal(await a.ptt(false), true, 'unkeying does not depend on the guard');
});

test('app: a port it cannot have is reported, and unkeying still works', { skip }, async () => {
  const { home, exe, port, lines } = await app();
  const holder = createServer();
  await new Promise<void>((r) => holder.listen(port, '0.0.0.0', () => r()));
  cleanup.push(() => holder.close());
  const { a } = agent(home, port, exe);
  await a.startRigctld();
  await until('rigctld listens', () => lines().some((l) => l.startsWith('listening')));
  assert.equal(await a.ptt(false), true);
  const report = await a.report(false) as { problems: string[] };
  assert.ok(report.problems.some((x) => x.includes(`could not listen on port ${port}`)), report.problems.join(' '));
});

test('app: a hidden rigctld left by an app before is found, unkeyed, and WSJT-X started again', { skip }, async () => {
  const { home, exe, port, lines } = await app();
  const first = agent(home, port, exe);
  await first.a.startRigctld();
  await until('rigctld listens', () => lines().some((l) => l.startsWith('listening')));
  const [, host, hidden] = lines().find((l) => l.startsWith('listening'))!.split(' ');
  first.a.guard.close();
  rmSync(join(home, 'rigctld.json'));
  const next = agent(home, port, exe);
  next.p.processes = async (image: string) => (image === 'wsjtx' ? [{ pid: 4242, cmd: 'wsjtx' }] : [{ pid: 999_999, cmd: `rigctld -m 3070 --port=${port} -T ${host} -t ${hidden}` }]);
  next.a.wsjtxExe = '/usr/bin/wsjtx';
  await next.a.startRigctld();
  assert.ok(next.a.guard.listening);
  assert.equal(next.a.needWsjtx, true);
  await until('T 0', () => lines().includes('T 0'));
});

test('app: an older version\'s open rigctld is replaced only when the station is idle', { skip }, async () => {
  const { home, exe, port, lines } = await app();
  const rig = await fakeRig();
  // (the older one listens on the station's port itself)
  const { a, p, hello } = agent(home, rig.port, exe);
  let old = true;
  p.processes = async (image: string) => (image === 'rigctld' && old ? [{ pid: 7, cmd: `rigctld -m 3070 -T 0.0.0.0 -t ${rig.port}` }] : []);
  p.kill = (pid: number) => { p.calls.push(`kill ${pid}`); if (pid === 7) { old = false; rig.server.close(); for (const s of rig.st.open) s.destroy(); } };
  a.stationOn = true;
  await a.startRigctld();
  assert.ok(!a.guard.listening);
  const replace = (idle: boolean) => (a as unknown as { replaceOpenRigctld(h: unknown): Promise<void> }).replaceOpenRigctld({ ...hello, idle: { idle, reason: '' } });
  await replace(false);
  assert.ok(!p.calls.includes('kill 7'), 'not while the station is busy');
  rig.st.keyed = true;
  await replace(true);
  assert.ok(!p.calls.includes('kill 7'), 'not while the radio transmits');
  rig.st.keyed = false;
  a.lastWsjtxRestart = Date.now();
  await replace(true);
  assert.ok(!p.calls.includes('kill 7'), 'not when WSJT-X could not be started again at once');
  a.lastWsjtxRestart = 0;
  let restarted = 0;
  a.wsjtxExe = '/usr/bin/wsjtx';
  a.restartWsjtx = async () => { restarted++; return true; };
  const look = p.processes;
  p.processes = async (image: string) => (image === 'wsjtx' ? [{ pid: 4242, cmd: 'wsjtx' }] : look(image));
  await replace(true);
  assert.ok(p.calls.includes('kill 7'));
  assert.equal(restarted, 1, 'in the same step');
  await until('the guarded one listens', () => lines().some((l) => l.startsWith('listening 127.')));
  await until('and the station\'s port with it', () => a.guard.listening);
  assert.equal(port > 0, true);
});


/** A rigctld that serves as the real one does: one command at a time over all connections, and the next one only when
 *  the reply to this one has been written out. */
async function lockedRig(reply: string) {
  let turn: Promise<unknown> = Promise.resolve();
  const server = createServer((s) => {
    let buf = '';
    s.on('error', () => {});
    s.on('data', (d) => {
      buf += d;
      let nl;
      while ((nl = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, nl); buf = buf.slice(nl + 1);
        turn = turn.then(() => new Promise<void>((done) => {
          if (s.destroyed || s.write(line === '1' ? reply : 'RPRT 0\n')) return done();
          s.once('drain', () => done()).once('close', () => done());
        }));
      }
    });
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  const socks = new Set<Socket>();
  server.on('connection', (s) => socks.add(s));
  cleanup.push(() => { server.close(); for (const s of socks) s.destroy(); });
  return (server.address() as { port: number }).port;
}

test('guard: a client that never takes its replies is dropped, and unkeying by another is not held up', async () => {
  const to = await lockedRig(`${'x'.repeat(65_000)}\n`);
  const port = await freePort();
  const guard = new Guard(() => ({ host: '127.0.0.1', port: to }), '127.0.0.1');
  await guard.listen(port);
  cleanup.push(() => guard.close());
  // one that asks at an honest pace and reads nothing
  const deaf = client(port);
  deaf.s.pause();
  const asking = setInterval(() => { for (let i = 0; i < 20; i++) deaf.send('1\n'); }, 50);
  cleanup.push(() => clearInterval(asking));
  await sleep(1000);
  const c = client(port), from = Date.now();
  c.send('T 0\n');
  await until('T 0 answered', () => c.got.includes('RPRT 0'), 3000);
  assert.ok(Date.now() - from < 3000);
  clearInterval(asking);
});

test('guard: 20,000 commands at once from one client are not all passed on', async () => {
  const { rig, port } = await guarded();
  const c = client(port);
  c.send('1\n'.repeat(20_000));
  await until('closed', () => c.closed, 3000);
  assert.ok(rig.st.got.split('\n').length <= 65, `${rig.st.got.length}`);
  const d = client(port);
  d.send('T 0\n');
  await until('answered', () => d.got.includes('RPRT 0'), 3000);
});

// ── the watch ───────────────────────────────────────────────────────────────────────────────────────────────────
/** The app in a process of its own, its watch running, and WSJT-X keyed through it. */
async function keyedApp() {
  const { home, port, lines } = await app();
  const child = spawn(process.execPath, ['--import', 'tsx', new URL('./fakes/guard-app.ts', import.meta.url).pathname, home, String(port)], { stdio: ['ignore', 'pipe', 'inherit'] });
  cleanup.push(() => child.kill('SIGKILL'));
  let out = '', gone: string | null = null;
  child.stdout.on('data', (d) => { out += d; });
  child.on('exit', (code, sig) => { gone = sig ?? String(code); });
  await until('the app is up', () => out.includes('up') && lines().some((l) => l.startsWith('listening 127.')), 20_000);
  // past what the app itself sends at a start, and past the watch's own start
  await sleep(2500);
  const wsjtx = client(port);
  wsjtx.send('T 1\n');
  await until('keyed', () => lines().includes('T 1'));
  const since = () => lines().slice(lines().indexOf('T 1') + 1);
  return { home, port, lines, child, since, gone: () => gone };
}

test('app: frozen while WSJT-X transmits, the radio is unkeyed and the app ended', { skip }, async () => {
  const k = await keyedApp();
  // an app that runs and beats is left alone
  await sleep(7000);
  assert.equal(k.gone(), null);
  assert.ok(!k.since().includes('T 0'));
  k.child.kill('SIGSTOP');
  await until('unkeyed', () => k.since().includes('T 0'), 12_000);
  await until('read back', () => k.since().includes('t'), 3000);
  await until('the hung app is ended', () => k.gone() === 'SIGKILL', 15_000);
});

test('app: killed while WSJT-X transmits, the radio is unkeyed within seconds', { skip }, async () => {
  const k = await keyedApp();
  k.child.kill('SIGKILL');
  await until('unkeyed', () => k.since().includes('T 0'), 5000);
});

test('watch: a T 1 that lands after the first T 0 is unkeyed again', async () => {
  const home = dir(), rig = await fakeRig();
  writeFileSync(join(home, 'rigctld.json'), JSON.stringify({ host: '127.0.0.1', port: rig.port }));
  rig.st.keyed = true;
  const done = unkeyUntilReceive(home, 20_000);
  await until('the first T 0', () => rig.st.got.includes('T 0'));
  await sleep(100);
  rig.st.keyed = true;
  assert.equal(await done, true);
  assert.equal(rig.st.keyed, false);
  assert.ok(rig.st.got.split('T 0').length > 2, rig.st.got);
});

test('watch: it runs from a copy of the program, one per version and size', async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station.exe');
  writeFileSync(exe, 'one');
  const copy = await watcherCopy(exe, home);
  assert.notEqual(copy, exe);
  assert.ok(basename(copy).startsWith('w1giv-watcher-') && copy.endsWith('.exe'));
  assert.equal(await watcherCopy(exe, home), copy);
  writeFileSync(exe, 'longer');
  const next = await watcherCopy(exe, home);
  assert.notEqual(next, copy);
  assert.ok(!existsSync(copy) && readFileSync(next, 'utf8') === 'longer');
});

// ── unreadable processes, stale notes, the replacement ──────────────────────────────────────────────────────────
test('windows: a command line that cannot be read comes as an empty one', async () => {
  const p = new WindowsPlatform();
  (p as unknown as { lane: unknown }).lane = () => ({ call: async () => [{ pid: 77, cmd: null }] });
  assert.deepEqual(await p.processes('rigctld'), [{ pid: 77, cmd: '' }]);
});

test('app: a rigctld that cannot be read counts as running and is never killed; a bad answer does not crash', { skip }, async () => {
  const { home, exe, port } = await app();
  const { a, p } = agent(home, port, exe);
  p.processes = async (image: string) => (image === 'rigctld' ? [{ pid: 77, cmd: '' }] : []);
  p.kill = (pid: number) => { p.calls.push(`kill ${pid}`); };
  await a.startRigctld();
  assert.ok(!p.calls.some((c) => c.startsWith('kill')));
  assert.equal((a as unknown as { rigChild: unknown }).rigChild, null, 'none started beside it');
  await a.stopRigctld();
  assert.ok(!p.calls.includes('kill 77'));
  // the exit of a rigctld followed by a look that answers with nonsense
  p.processes = async () => [];
  await a.startRigctld();
  let unhandled = '';
  const on = (e: Error) => { unhandled = e.message; };
  process.on('unhandledRejection', on);
  p.processes = async (image: string) => (image === 'rigctld' ? [{ pid: 77, cmd: null as unknown as string }] : []);
  (a as unknown as { rigChild: { kill(): void } }).rigChild.kill();
  await sleep(2600);
  process.off('unhandledRejection', on);
  assert.equal(unhandled, '');
});

test('app: with WSJT-X run by hand, the guarded rigctld goes and its address is forgotten', { skip }, async () => {
  const { home, exe, port, lines } = await app();
  const { a, p } = agent(home, port, exe);
  await a.startRigctld();
  await until('rigctld listens', () => lines().some((l) => l.startsWith('listening')));
  const [, host, hidden, , pid] = lines().find((l) => l.startsWith('listening'))!.split(' ');
  p.processes = async (image: string) => (image === 'rigctld' ? [{ pid: Number(pid), cmd: `rigctld --port=${port} -T ${host} -t ${hidden}` }] : []);
  p.kill = (n: number) => { p.calls.push(`kill ${n}`); };
  a.config = { ...a.config, wsjtx: { manage: false } };
  await (a as unknown as { dropHidden(): Promise<void> }).dropHidden();
  assert.ok(p.calls.includes(`kill ${pid}`));
  assert.equal(readHidden(home), null);
  assert.ok(!a.guard.listening);
  assert.ok(lines().includes('T 0'));
});

test('app: a restart that has to wait two minutes stays owed', { skip }, async () => {
  const { home, exe, port } = await app();
  const { a, p } = agent(home, port, exe);
  a.wsjtxExe = '/usr/bin/wsjtx';
  a.lastWsjtxRestart = Date.now();
  p.processes = async () => [{ pid: 4242, cmd: 'wsjtx' }];
  assert.equal(await a.restartWsjtx('rig back'), false);
  await a.startRigctld();
  await sleep(300);
  a.stationOn = true;
  a.needWsjtx = true;
  a.nextRig = 0;
  (a as unknown as { rig: unknown }).rig = async () => 'RPRT 0\n';
  await a.rigStep();
  assert.equal(a.needWsjtx, true);
});

// ── the second look's six findings and the restart ───────────────────────────────────────────────────────────────
test('watch copy: a folder that will not take it is tried again, then a second folder, never at once the program itself', async () => {
  const exe = join(dir(), 'w1giv-station.exe');
  writeFileSync(exe, 'program');
  const home = dir(), second = join(dir(), 'second');
  writeFileSync(join(home, 'watch'), 'a file where the folder goes');
  const copy = await watcherCopy(exe, home, second, 0);
  assert.ok(copy.startsWith(second) && readFileSync(copy, 'utf8') === 'program', copy);
  // held for a moment only (a virus scanner): the station's own folder it is
  const soon = dir();
  writeFileSync(join(soon, 'watch'), 'in the way');
  setTimeout(() => rmSync(join(soon, 'watch')), 700);
  const own = await watcherCopy(exe, soon, second, 3000);
  assert.ok(own.startsWith(join(soon, 'watch')), own);
  // and with neither, the program
  assert.equal(await watcherCopy(exe, home, join(home, 'watch'), 0), exe);
});

test('watch copy: one of the right name and size that is not the program is replaced', async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station.exe');
  writeFileSync(exe, 'good');
  const copy = await watcherCopy(exe, home);
  writeFileSync(copy, 'evil');
  assert.equal(readFileSync(await watcherCopy(exe, home), 'utf8'), 'good');
});

/** A watch in this process, a rigctld that says `ptt`, and the pipe to it. */
async function watched(ptt: () => string) {
  const home = dir(), got: string[] = [];
  const server = createServer((s) => s.on('error', () => {}).on('data', (d) => {
    const line = String(d).trim();
    got.push(line);
    s.write(line === 't' ? `${ptt()}\n` : 'RPRT 0\n');
  }));
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  cleanup.push(() => server.close());
  writeFileSync(join(home, 'rigctld.json'), JSON.stringify({ host: '127.0.0.1', port: (server.address() as { port: number }).port }));
  logTo(home);
  const pipe = new PassThrough();
  const done = unkeyWatch(home, 0, '', pipe);
  const logged = () => readFileSync(join(home, 'station.log'), 'utf8');
  return { pipe, got, done, logged };
}

test('watch: an announced step is waited out on receive, the next beat ends that, and what it does is logged', async () => {
  const w = await watched(() => '0');
  w.pipe.write('L');
  await sleep(7000);
  assert.ok(!w.got.includes('T 0'), w.got.join());
  w.pipe.write('.');
  await until('the short silence holds again', () => w.got.includes('T 0'), 8000);
  await w.done;
  assert.match(w.logged(), /stopped answering/);
  assert.match(w.logged(), /unkeyed, the radio reads receive/);
});

test('watch: an announced step is not waited out while the radio transmits or cannot say', async () => {
  for (const ptt of ['1', 'RPRT -11', '']) {
    const w = await watched(() => ptt);
    w.pipe.write('L');
    const began = Date.now();
    await until(`ptt "${ptt}"`, () => w.got.includes('T 0'), 12_000);
    assert.ok(Date.now() - began < 9000);
    w.pipe.end();
  }
});

test('watch: a radio that cannot report its PTT is given 5 tries, each with T 0', async () => {
  const home = dir(), got: string[] = [];
  const server = createServer((s) => s.on('data', (d) => { const t = String(d).trim(); got.push(t); s.write(t === 'T 0' ? 'RPRT 0\n' : 'RPRT -11\n'); }));
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  cleanup.push(() => server.close());
  writeFileSync(join(home, 'rigctld.json'), JSON.stringify({ host: '127.0.0.1', port: (server.address() as { port: number }).port }));
  const t = Date.now();
  assert.equal(await unkeyUntilReceive(home, 30_000), false);
  assert.ok(Date.now() - t < 20_000, `${Date.now() - t} ms`);
  assert.deepEqual(got, Array(5).fill(['T 0', 't']).flat());
});

test('watch: one that keeps ending at once is started again less and less often, and the log says so', { skip }, async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station'), starts = join(home, 'starts');
  writeFileSync(exe, `#!/bin/sh\necho x >> '${starts}'\n`);
  chmodSync(exe, 0o755);
  logTo(home);
  const watch = startUnkeyWatch(home, { exe, entry: '' });
  cleanup.push(() => { watch()?.removeAllListeners('exit'); });
  await sleep(8500);
  // each time it is started from the program, and from the copy when that is ready first
  const n = readFileSync(starts, 'utf8').trim().split('\n').length;
  const again = readFileSync(join(home, 'station.log'), 'utf8').split('starting it again').length - 1;
  assert.ok(again >= 3 && again <= 4 && n <= 8, `${again} restarts, ${n} starts`);
  assert.match(readFileSync(join(home, 'station.log'), 'utf8'), /starting it again in 4 s/);
});

test('guard: blank and comment lines are not passed on', async () => {
  const { rig, port } = await guarded();
  const c = client(port);
  c.send('\n\n  \n# a comment\n\r\n#\nf\n');
  await until('answered', () => c.got.includes('RPRT 0'));
  assert.equal(rig.st.got, 'f\n');
  // a command after a comment on the same line is still a command
  c.send('# x\rf\n');
  await until('passed', () => rig.st.got === 'f\n# x\rf\n');
  // a long run of # before a command is judged at once
  c.send(`${'#'.repeat(900)}\rf\n`);
  await until('passed at once', () => rig.st.got.endsWith(`${'#'.repeat(900)}\rf\n`), 2000);
  // a connection that pumps them is closed: it would keep the app too busy for its watch
  const pump = client(port);
  pump.send('\n'.repeat(101));
  await until('closed', () => pump.closed, 3000);
});

test('guard: 32 connections; a newer one may only unkey, and none of the older ones is closed for it', async () => {
  const { rig, port } = await guarded();
  const held = Array.from({ length: 32 }, () => client(port));
  for (const c of held) c.send('f\n');
  await until('all served', () => held.every((c) => c.got.includes('RPRT 0')), 15_000);
  const newer = client(port);
  newer.send('F 14074000\n');
  await until('refused', () => newer.closed);
  assert.ok(!rig.st.got.includes('F 14074000'));
  const keying = client(port);
  keying.send('T 1\n');
  await until('refused', () => keying.closed);
  assert.equal(rig.st.keyed, false);
  // silent ones on top do not keep a Halt out either
  Array.from({ length: 20 }, () => client(port));
  await sleep(200);
  rig.st.keyed = true;
  const halt = client(port);
  halt.send('+T 0\n+t\n');
  await until('unkeyed and read back', () => halt.got === 'RPRT 0\n0\n');
  assert.equal(rig.st.keyed, false);
  assert.ok(held.every((c) => !c.closed));
});

test('app: the guarded rigctld is started only when the old one is gone', { skip }, async () => {
  const { home, exe, lines } = await app();
  const rig = await fakeRig();
  const { a, p, hello } = agent(home, rig.port, exe);
  let old = true;
  p.processes = async (image: string) => (image === 'rigctld' && old ? [{ pid: 7, cmd: `rigctld -m 3070 -T 0.0.0.0 -t ${rig.port}` }] : []);
  // it takes a while to go
  p.kill = () => { setTimeout(() => { old = false; rig.server.close(); for (const s of rig.st.open) s.destroy(); }, 1200); };
  a.stationOn = true;
  await a.startRigctld();
  await (a as unknown as { replaceOpenRigctld(h: unknown): Promise<void> }).replaceOpenRigctld({ ...hello, idle: { idle: true, reason: '' } });
  await until('the guarded one listens', () => lines().some((l) => l.startsWith('listening 127.')));
});

// ── the third look ───────────────────────────────────────────────────────────────────────────────────────────────
const alive = (pid: number) => { try { return !/^State:\s+Z/m.test(readFileSync(`/proc/${pid}/status`, 'utf8')); } catch { return false; } };

test('watch: a copy that cannot be started (held open by another) ends nothing, at the start or from the timer', { skip }, async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station');
  writeFileSync(exe, '#!/bin/sh\nexec sleep 30\n');
  chmodSync(exe, 0o755);
  logTo(home);
  const held = openSync(await watcherCopy(exe, home), 'r+');
  const watch = startUnkeyWatch(home, { exe, entry: '' });
  cleanup.push(() => { watch()?.removeAllListeners('exit'); watch()?.kill('SIGKILL'); closeSync(held); });
  await sleep(1500);
  const first = watch()!.pid!;
  assert.ok(alive(first), 'the one from the program watches');
  assert.match(readFileSync(join(home, 'station.log'), 'utf8'), /did not start from .*w1giv-watcher.*ETXTBSY/);
  // and when it is the program that will not start, from the timer
  watch()!.kill('SIGKILL');
  await sleep(100);
  const busy = openSync(exe, 'r+');
  await sleep(2500);
  closeSync(busy);
  assert.match(readFileSync(join(home, 'station.log'), 'utf8'), /did not start from [^\n]*\/w1giv-station: [^\n]*ETXTBSY/);
  await until('it watches again', () => !!watch() && alive(watch()!.pid!), 10_000);
});

test('supervise: a new version whose watch copy cannot be started stays up and is not rolled back', { skip }, async () => {
  const home = dir(), d = dir(), app = join(d, 'w1giv-station.exe'), fake = join(d, 'app.mjs');
  mkdirSync(join(d, 'previous'));
  writeFileSync(app, 'new');
  writeFileSync(join(d, 'previous', 'w1giv-station.exe'), 'old');
  writeFileSync(join(home, 'on-trial'), '1.19.0');
  const exe = join(d, 'program');
  writeFileSync(exe, '#!/bin/sh\nexec sleep 30\n');
  chmodSync(exe, 0o755);
  const W = new URL('../station/src/watch.ts', import.meta.url).pathname;
  writeFileSync(fake, `import { openSync } from 'node:fs';
const { startUnkeyWatch, watcherCopy } = await import(${JSON.stringify(W)});
openSync(await watcherCopy(${JSON.stringify(exe)}, ${JSON.stringify(home)}), 'r+');
const w = startUnkeyWatch(${JSON.stringify(home)}, { exe: ${JSON.stringify(exe)}, entry: '' });
setTimeout(() => { w()?.kill('SIGKILL'); process.exit(0); }, 2500);`);
  await supervise(process.execPath, ['--import', 'tsx', fake], app, home, { waits: [100, 100], steady: 1500 }, AbortSignal.timeout(20_000));
  assert.equal(readFileSync(app, 'utf8'), 'new');
  assert.ok(!existsSync(join(home, 'failed-version')));
});

test('watch: it runs as soon as it is started, and from the copy when that is made', { skip }, async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station'), starts = join(home, 'starts');
  writeFileSync(exe, `#!/bin/sh\necho "$0" >> '${starts}'\nexec sleep 30\n`);
  chmodSync(exe, 0o755);
  // the copy is held up
  writeFileSync(join(home, 'watch'), 'in the way');
  setTimeout(() => rmSync(join(home, 'watch')), 1200);
  const watch = startUnkeyWatch(home, { exe, entry: '' });
  cleanup.push(() => { watch()?.removeAllListeners('exit'); watch()?.kill('SIGKILL'); });
  const first = watch()?.pid;
  assert.ok(first, 'there at once');
  await until('the copy takes over', () => watch()!.pid !== first, 6000);
  await until('the first is gone', () => !alive(first!), 2000);
  await until('from the copy', () => readFileSync(starts, 'utf8').includes('w1giv-watcher-'), 2000);
});

test('guard: an extra connection waiting for its answer is not given up for newer ones', async () => {
  const port = await freePort(), locked = await lockedRig('RPRT 0\n');
  let slow = false;
  const rig = createServer((s) => s.on('error', () => {}).on('data', (d) => { if (String(d).includes('T 0')) setTimeout(() => s.write('RPRT 0\n'), slow ? 800 : 0); else s.write('RPRT 0\n'); }));
  await new Promise<void>((r) => rig.listen(0, '127.0.0.1', () => r()));
  cleanup.push(() => rig.close());
  const guard = new Guard(() => ({ host: '127.0.0.1', port: (rig.address() as { port: number }).port }), '127.0.0.1');
  await guard.listen(port);
  cleanup.push(() => guard.close());
  const held = Array.from({ length: 32 }, () => client(port));
  for (const c of held) c.send('f\n');
  await until('all served', () => held.every((c) => c.got.includes('RPRT 0')), 15_000);
  slow = true;
  const halt = client(port);
  halt.send('T 0\n');
  await sleep(100);
  Array.from({ length: 700 }, () => client(port));
  await until('answered', () => halt.got === 'RPRT 0\n', 5000);
  void locked;
});

test('guard: past what can wait, an unkey still reaches rigctld', async () => {
  const port = await freePort();
  const got: string[] = [];
  const rig = createServer((s) => s.on('error', () => {}).on('data', (d) => { const t = String(d); got.push(t); if (t.startsWith('f')) s.write('RPRT 0\n'); }));
  await new Promise<void>((r) => rig.listen(0, '127.0.0.1', () => r()));
  cleanup.push(() => rig.close());
  const guard = new Guard(() => ({ host: '127.0.0.1', port: (rig.address() as { port: number }).port }), '127.0.0.1');
  await guard.listen(port);
  cleanup.push(() => guard.close());
  const held = Array.from({ length: 32 }, () => client(port));
  for (const c of held) c.send('f\n');
  await until('all served', () => held.every((c) => c.got.includes('RPRT 0')), 15_000);
  // 64 that wait for an answer that does not come
  const waiting = Array.from({ length: 64 }, () => client(port));
  for (const c of waiting) c.send('t\n');
  await until('all passed on', () => got.filter((x) => x === 't\n').length === 64);
  const halt = client(port);
  halt.send('+T 0\n');
  await until('it reaches the radio', () => got.includes('T 0\n'), 3000);
  assert.ok(waiting.every((c) => !c.closed), 'none of the waiting ones is given up for it');
});

test('watch: with the radio off and nothing noted as keyed, an announced step is waited out', async () => {
  for (const noted of [false, true]) {
    const home = dir(), port = await freePort();
    writeFileSync(join(home, 'rigctld.json'), JSON.stringify({ host: '127.0.0.1', port }));
    if (noted) writeFileSync(join(home, 'keyed'), String(port));
    logTo(home);
    const pipe = new PassThrough();
    void unkeyWatch(home, 0, '', pipe);
    pipe.write('L');
    await sleep(8000);
    const hung = existsSync(join(home, 'station.log')) && readFileSync(join(home, 'station.log'), 'utf8').includes('stopped answering');
    assert.equal(hung, noted, `noted ${noted}`);
    pipe.end();
  }
});

test('guard: one that never sends a command is closed, one that has may sit idle; keepalive is on', async () => {
  const { port, guard } = await guarded();
  guard.silentFor = 500;
  const silent = client(port), half = client(port), spoke = client(port);
  half.send('T ');
  spoke.send('f\n');
  await until('both closed', () => silent.closed && half.closed, 3000);
  await sleep(700);
  assert.ok(!spoke.closed);
  if (skip) return;
  // (tr 02 in /proc/net/tcp: the keepalive timer of the guard's side)
  const hex = (n: number) => n.toString(16).toUpperCase().padStart(4, '0');
  const row = readFileSync('/proc/net/tcp', 'utf8').split('\n').map((l) => l.trim().split(/\s+/))
    .find((f) => f[1]?.endsWith(`:${hex(port)}`) && f[2]?.endsWith(`:${hex(spoke.s.localPort!)}`));
  assert.equal(row?.[5]?.slice(0, 2), '02', String(row));
});

test('app: the wait for the old rigctld is 5 s of clock time, however slow the look', { skip }, async () => {
  const { home, exe } = await app();
  const rig = await fakeRig();
  const { a, p, hello } = agent(home, rig.port, exe);
  let killed = 0, after = 0;
  p.processes = async (image: string) => {
    if (image !== 'rigctld') return [];
    if (killed) { await sleep(1000); after++; }
    // it never goes
    return [{ pid: 7, cmd: `rigctld -m 3070 -T 0.0.0.0 -t ${rig.port}` }];
  };
  p.kill = () => { killed ||= Date.now(); };
  a.stationOn = true;
  await a.startRigctld();
  await (a as unknown as { replaceOpenRigctld(h: unknown): Promise<void> }).replaceOpenRigctld({ ...hello, idle: { idle: true, reason: '' } });
  assert.ok(Date.now() - killed < 9000, `${Date.now() - killed} ms after the kill, ${after} looks`);
});

test('watch copy: a link planted at the half-written name is not written through', { skip }, async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station.exe'), victim = join(dir(), 'victim');
  writeFileSync(exe, 'program');
  writeFileSync(victim, 'keep');
  const name = basename(await watcherCopy(exe, dir()));
  mkdirSync(join(home, 'watch'));
  symlinkSync(victim, join(home, 'watch', `${name}.${process.pid}`));
  const copy = await watcherCopy(exe, home, join(dir(), 'second'), 1000);
  assert.equal(readFileSync(victim, 'utf8'), 'keep');
  assert.equal(readFileSync(copy, 'utf8'), 'program');
});

test('watch: the 60 s count from the first "L", and are whole again only after ordinary beats', () => {
  const life = new Life(0);
  life.heard('L', 1000);
  life.heard('L', 50_000);
  assert.equal(life.state(56_000), 'allowed');
  assert.equal(life.state(62_000), 'quiet');
  // a few ordinary beats and another 'L': still the same allowance
  life.heard('.', 62_500);
  life.heard('L', 63_000);
  assert.equal(life.state(70_000), 'quiet');
  for (let t = 71_000; t <= 102_000; t += 1000) life.heard('.', t);
  life.heard('L', 103_000);
  assert.equal(life.state(110_000), 'allowed');
});

test('watch: an app that only repeats "L" is called hung at 60 s', async () => {
  const w = await watched(() => '0');
  const t = Date.now();
  const again = setInterval(() => w.pipe.write('L'), 4000);
  w.pipe.write('L');
  try { await until('unkeyed', () => w.got.includes('T 0'), 75_000); } finally { clearInterval(again); w.pipe.end(); }
  assert.ok(Date.now() - t > 58_000, `${Date.now() - t} ms`);
});

test('watch: a copy made beforehand is what runs, and the program itself never does', { skip }, async () => {
  const home = dir(), exe = join(dir(), 'w1giv-station'), starts = join(home, 'starts');
  writeFileSync(exe, `#!/bin/sh\necho "$0" >> '${starts}'\nexec sleep 30\n`);
  chmodSync(exe, 0o755);
  const copy = await prepareWatcher(home, exe);
  assert.ok(copy && copy !== exe);
  const watch = startUnkeyWatch(home, { exe, entry: '', copy });
  cleanup.push(() => { watch()?.removeAllListeners('exit'); watch()?.kill('SIGKILL'); });
  await sleep(1500);
  assert.equal(readFileSync(starts, 'utf8'), `${copy}\n`);
});
