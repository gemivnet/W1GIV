// The radio is never left keyed: a radio and its rigctld that record what reached them and how they stood when
// rigctld was killed, against the station app's stops, restarts and WSJT-X's deaths, one by one and in random order.
// (The Rust app's twin: rust/crates/station/tests/rig_safety.rs.) Invented data only.
import { strict as assert } from 'node:assert';
import { join } from 'node:path';
import { chmodSync, existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:net';
import { after, test } from 'node:test';
import { agentWith, HELLO, sstvWav } from './fakes/station.js';
import { Agent } from '../station/src/agent.js';
import { Client } from '../station/src/client.js';

const PID = 7;
/** The fake rigctld servers still open: closed at the end, so a test that fails does not hang the run. */
const servers = new Set<Server>();
after(() => { for (const s of servers) s.close(); });

interface Internals {
  wsjtxExe: string | null; wsjtxSeen: boolean; wsjtxDeferred: boolean; stationOn: boolean; rigWanted: boolean; mayBeKeyed: boolean; needWsjtx: boolean; radioDown: boolean; nextRig: number;
  rigSettleMs: number; pause: (ms: number) => Promise<unknown>;
  sstv: { state: 'playing' | 'done' | 'stopped' | 'error' } | null; sstvStarting: Promise<void> | null;
}

/** The radio and its rigctld. */
class Radio {
  alive = true;
  there = true;
  ptt = 0;
  /** A running WSJT-X is transmitting normally. */
  wsjtxTx = false;
  refuseT0 = false;
  unreadable = false;
  /** Hamlib's code when 'T 0' is refused, and when 't' cannot say. */
  refuseCode = -9;
  unreadCode = -5;
  hung = false;
  /** Every answer comes this late. */
  delayMs = 0;
  /** The next 'T 1' is carried out late and answered with a time out. */
  lateKey = false;
  /** Halt Tx reaches WSJT-X but its unkey does not reach the radio. */
  haltKeepsKey = false;
  log: string[] = [];
  broke: string[] = [];
  /** The stand-in rigctld program leaves this file when the app starts it. */
  started = '';
  spawned = false;

  /** The app started a rigctld since the last look: it answers. */
  lookForAStart(): void {
    if (!this.started || !existsSync(this.started)) return;
    rmSync(this.started);
    this.alive = true; this.hung = false; this.spawned = true;
  }

  answer(line: string): string {
    if (line === 'T 1' || line === 'T 0') {
      this.log.push(line);
      if (line === 'T 0' && this.there && this.wsjtxTx) this.broke.push('T 0 cut WSJT-X');
      if (!this.there) return 'RPRT -5\n';
      if (line === 'T 0' && this.refuseT0) return `RPRT ${this.refuseCode}\n`;
      this.ptt = line === 'T 1' ? 1 : 0;
      return 'RPRT 0\n';
    }
    if (line === 't') return !this.there ? 'RPRT -5\n' : this.unreadable ? `RPRT ${this.unreadCode}\n` : `${this.ptt}\n`;
    return line === 'f' && this.there ? '14074000\n' : 'RPRT -5\n';
  }
}

async function world() {
  const radio = new Radio();
  const server: Server = createServer((c) => {
    c.on('error', () => {});
    c.on('data', (d) => {
      for (const line of d.toString().split('\n').filter(Boolean)) {
        radio.lookForAStart();
        if (!radio.alive || radio.hung) { c.destroy(); return; }
        if (line === 'T 1' && radio.lateKey) {
          radio.lateKey = false; radio.log.push(line);
          c.write('RPRT -5\n');
          setTimeout(() => { radio.ptt = 1; }, 40);
          continue;
        }
        const reply = radio.answer(line);
        if (radio.delayMs) setTimeout(() => { if (!c.destroyed) c.write(reply); }, radio.delayMs);
        else c.write(reply);
      }
    });
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  servers.add(server);
  const port = (server.address() as { port: number }).port;
  const wav = sstvWav(100);
  const hello = HELLO({ config: { radio: { model: 3070, port: '/dev/ttyUSB0', rigctldPort: port }, audio: { playback: 'radio-out', capture: 'radio-in' } } });
  const site = { down: false };
  const made = agentWith((path) => (site.down ? Object.assign(new Error('down'), { status: 503 }) : path === '/api/station/hello' ? hello : path.startsWith('/api/sstv/agent/wav/') ? wav : {}));
  const { p, home, tick, srv } = made;
  let { a } = made;
  let x = a as unknown as Internals;
  await a.helloStep();
  x.rigSettleMs = 1;
  x.pause = async () => {};
  x.wsjtxExe = '/usr/bin/wsjtx';
  // the stand-in rigctld is the fake one on the station's port (where a real app hides it: station-guard.test.ts)
  a.pickRigAddr = () => ({ host: '127.0.0.1', port });
  let listed = true;
  p.wsjtxIni = () => join(home, 'WSJT-X.ini');
  const look = { broken: false };
  let child: unknown = null;
  p.processes = async (image: string) => {
    // a rigctld the app starts is a running program like any other, and answers
    const c = (a as unknown as { rigChild: unknown }).rigChild;
    if (c && c !== child) { child = c; radio.alive = true; radio.hung = false; listed = true; }
    if (look.broken) throw new Error('cannot look');
    if (image === 'wsjtx') return p.wsjtxRunning ? [{ pid: 4242, cmd: 'wsjtx' }] : [];
    return listed ? [{ pid: PID, cmd: `rigctld -t ${port}` }] : [];
  };
  p.kill = (pid: number) => {
    p.calls.push(`kill ${pid}`);
    if (pid !== PID) return;
    radio.log.push(`killed ptt=${radio.ptt}`);
    radio.alive = false;
    listed = false;
  };
  p.pressHaltTx = async () => {
    p.calls.push('haltTx');
    if (radio.wsjtxTx && !radio.haltKeepsKey) radio.ptt = 0;
    radio.wsjtxTx = false;
    return 'pressed';
  };
  // closed while it transmits: the key stays
  p.closeWsjtx = async () => { p.calls.push('closeWsjtx'); p.wsjtxRunning = false; radio.wsjtxTx = false; return 'closed'; };
  p.startWsjtx = () => {
    p.calls.push('startWsjtx');
    if (x.mayBeKeyed) radio.broke.push('WSJT-X started beside a radio that may be keyed');
    p.wsjtxRunning = true;
  };
  p.present = true;
  p.wsjtxRunning = true;
  return {
    radio, p, tick, look, site,
    get a() { return a; },
    get x() { return x; },
    /** The station app ends and another starts on the same folder. `clean`: it was told to stop, else it crashed.
     *  `everythingDies`: WSJT-X and rigctld go with it (a container). */
    restart: async (clean: boolean, everythingDies: boolean) => {
      if (clean) await a.shutdown(everythingDies);
      if (everythingDies) { p.wsjtxRunning = false; radio.wsjtxTx = false; radio.alive = false; listed = false; }
      const now = (a as unknown as { now: () => number }).now;
      (a as unknown as { rigChild: { kill(): void } | null }).rigChild?.kill();
      // (the one that ended does nothing more: what it still awaits reaches no program)
      (a as unknown as Internals).mayBeKeyed = false;
      (a as unknown as { p: unknown }).p = Object.assign(Object.create(p) as typeof p, { startWsjtx: () => {}, closeWsjtx: async () => 'closed', kill: () => {}, pressHaltTx: async () => 'pressed' });
      a = new Agent(p, new Client('http://192.0.2.1:8080/', 'tok', srv.f), '1.2.0', home, now);
      x = a as unknown as Internals;
      a.pickRigAddr = () => ({ host: '127.0.0.1', port });
      await a.helloStep().catch(() => {});
      x.rigSettleMs = 1;
      x.pause = async () => {};
      x.wsjtxExe = '/usr/bin/wsjtx';
      (a as unknown as { rigctldExe: string }).rigctldExe = join(home, 'rigctld-stand-in');
    },
    /** Everything outside the app works again. Nothing is done for it: it gets the radio to receive by its own jobs. */
    /** `refusing`: all but the radio's refusal of 'T 0'. `stayOff`: a stopped station is not started again. */
    everythingWorksAgain: async (refusing = false, stayOff = false) => {
      site.down = false; look.broken = false; radio.there = true; radio.refuseT0 = refusing; radio.unreadable = false;
      for (let i = 0; i < 12; i++) {
        // (there already, after enough rounds to see that it stays: the rest of the bound is not needed)
        if (i >= 4 && radio.ptt !== 1 && !x.mayBeKeyed) break;
        tick(31_000);
        await a.helloStep().catch(() => {});
        await a.linkStep();
        await a.checkWsjtxRunning();
        if (!stayOff || x.stationOn) {
          await a.watchStep().catch(() => {});
          await a.watchStep().catch(() => {});
        }
        x.nextRig = 0;
        await a.rigStep().catch(() => {});
        await a.unkeyStep().catch(() => {});
      }
    },
    procs: (on: boolean) => { listed = on; },
    /** It takes connections no more. */
    refuse: () => { server.close(); },
    /** A rigctld is running (again). */
    rigctldUp: () => { radio.alive = true; radio.hung = false; listed = true; },
    keyed: () => radio.ptt === 1,
    /** WSJT-X unkeys at the end of its transmission; through a rigctld that is hung or gone that unkey is lost. */
    wsjtxStopsTransmitting: () => { if (radio.wsjtxTx && radio.alive && !radio.hung) radio.ptt = 0; radio.wsjtxTx = false; },
    clear: () => { radio.log.length = 0; p.calls.length = 0; },
    wsjtxRuns: (transmitting: boolean) => { p.wsjtxRunning = true; radio.wsjtxTx = transmitting; if (transmitting) radio.ptt = 1; },
    picture: () => a.sstvStart({ id: 5, seconds: 60 }),
    // (as a station stands after its start: WSJT-X's job reads ok)
    runningStation: () => { x.stationOn = true; x.rigWanted = true; x.wsjtxSeen = true; (a.jobs as Record<string, { state: string }>).wsjtx = { state: 'ok' }; },
    assertKilledOnReceive: (what: string) => {
      const at = radio.log.find((l) => l.startsWith('killed'));
      assert.equal(at, 'killed ptt=0', `${what}: ${radio.log.join(', ')}`);
    },
    close: () => { (a as unknown as { rigChild: { kill(): void } | null }).rigChild?.kill(); servers.delete(server); server.close(); rmSync(home, { recursive: true, force: true }); },
    /** The W1GIV server does not answer. */
    serverDown: (on: boolean) => { site.down = on; },
    /** Sixty silent seconds, the link's step, then the unkey job's. */
    serverLost: async () => { site.down = true; tick(61_000); await a.linkStep(); await a.unkeyStep(); },
    srv, home,
    /** The computer has a rigctld, and this app has started nothing yet. */
    withRigctldExe: () => { (a as unknown as { rigctldExe: string }).rigctldExe = '/nonexistent/rigctld'; },
    /** A rigctld program the app can really start: it makes the fake one answer. */
    withRigctldProgram: () => {
      const exe = join(home, 'rigctld-stand-in');
      radio.started = join(home, 'rigctld-started');
      writeFileSync(exe, `#!/bin/sh\necho > '${radio.started}'\nexec sleep 20\n`);
      chmodSync(exe, 0o755);
      (a as unknown as { rigctldExe: string }).rigctldExe = exe;
    },
  };
}

test('safety: a station stop halts and unkeys before rigctld goes', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  // neither the Halt nor the close unkeys: only the app's own 'T 0' can
  w.radio.haltKeepsKey = true;
  await w.a.stopStation();
  assert.equal(w.p.calls.filter((c) => c === 'haltTx' || c === 'closeWsjtx')[0], 'haltTx');
  w.assertKilledOnReceive('station stop');
  w.close();
});

test('safety: every stop of rigctld ends the picture and unkeys first', async () => {
  for (const how of ['station stop', 'restart radio', 'dead rigctld', 'new settings']) {
    const w = await world();
    w.runningStation();
    await w.picture();
    assert.ok(w.keyed(), `${how}: keyed`);
    w.clear();
    if (how === 'station stop') await w.a.stopStation();
    else if (how === 'restart radio') await w.a.restartRadioLink();
    else if (how === 'new settings') await w.a.stopRigctld();
    else {
      // it answers no more: the second look restarts it
      w.refuse();
      for (let i = 0; i < 2; i++) { w.x.nextRig = 0; await w.a.rigStep(); }
    }
    assert.equal(w.x.sstv?.state, 'stopped', how);
    if (how === 'dead rigctld') assert.ok(w.x.mayBeKeyed, "the next rigctld gets the 'T 0'");
    else w.assertKilledOnReceive(how);
    w.close();
  }
});

test('safety: a key left over from before is taken off before rigctld is stopped', async () => {
  const w = await world();
  w.p.wsjtxRunning = false;
  w.radio.ptt = 1; w.x.mayBeKeyed = true;
  await w.a.stopRigctld();
  w.assertKilledOnReceive('new settings');
  w.close();
});

test('safety: a hung rigctld that WSJT-X used is replaced and the new one gets T 0', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  w.radio.haltKeepsKey = true;
  w.radio.hung = true;
  await w.a.stopRigctld();
  assert.ok(w.x.mayBeKeyed);
  w.rigctldUp();
  await w.a.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: after WSJT-X is closed the unkey is read back, and no WSJT-X starts until then', async () => {
  for (const how of ['restart', 'start from the site', 'station stop', 'found gone']) {
    const w = await world();
    w.runningStation();
    w.wsjtxRuns(true);
    w.radio.haltKeepsKey = true;
    w.radio.refuseT0 = true;
    if (how === 'restart') await w.a.restartWsjtx('test', true);
    else if (how === 'start from the site') await w.a.startWsjtxFromSite();
    else if (how === 'station stop') await w.a.stopStation();
    else {
      w.p.wsjtxRunning = false; w.radio.wsjtxTx = false; w.radio.ptt = 0;
      await w.a.startWsjtx(); // the job reads ok
      w.radio.ptt = 1; w.x.mayBeKeyed = false; w.x.wsjtxDeferred = false; w.p.wsjtxRunning = false;
      w.clear();
      await w.a.checkWsjtxRunning();
    }
    assert.ok(w.keyed() && w.x.mayBeKeyed, `${how}: ${w.radio.log.join(', ')}`);
    assert.ok(!w.p.calls.includes('startWsjtx'), how);
    w.radio.refuseT0 = false;
    w.rigctldUp();
    await w.a.unkeyStep();
    assert.ok(!w.keyed(), `${how}: ${w.radio.log.join(', ')}`);
    const waits = how === 'restart' || how === 'start from the site';
    assert.equal(w.p.calls.filter((c) => c === 'startWsjtx').length, waits ? 1 : 0, how);
    assert.deepEqual(w.radio.broke, [], how);
    w.close();
  }
});

test('safety: a WSJT-X that dies while its job only waits is noticed, and the radio unkeyed', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  (w.a.jobs as Record<string, { state: string }>).wsjtx = { state: 'waiting' };
  await w.a.checkWsjtxRunning();
  w.p.wsjtxRunning = false; w.radio.wsjtxTx = false;
  w.tick(31_000);
  await w.a.checkWsjtxRunning();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: a WSJT-X that died unnoticed has its key taken off before the next one starts', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  w.p.wsjtxRunning = false; w.radio.wsjtxTx = false;
  await w.a.startStation();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  assert.ok(w.p.calls.includes('startWsjtx'));
  assert.deepEqual(w.radio.broke, []);
  w.close();
});

test('safety: the radio returning restarts WSJT-X only after the picture', async () => {
  const w = await world();
  w.runningStation();
  await w.picture();
  for (const starting of [false, true]) {
    w.x.radioDown = true; w.x.nextRig = 0;
    if (starting) { w.x.sstv!.state = 'done'; w.x.sstvStarting = Promise.resolve(); }
    w.clear();
    await w.a.rigStep();
    assert.ok(!w.p.calls.includes('closeWsjtx'));
    assert.ok(!w.radio.log.includes('T 0'), w.radio.log.join(', '));
    assert.ok(w.x.needWsjtx);
  }
  w.x.sstvStarting = null; w.x.nextRig = 0;
  await w.a.rigStep();
  assert.equal(w.p.calls.filter((c) => c === 'closeWsjtx').length, 1);
  assert.ok(!w.x.needWsjtx);
  w.close();
});

test('safety: a radio that cannot say stops the repeats with a problem, one that says keyed never', async () => {
  const w = await world();
  assert.ok(await w.a.ptt(true));
  w.radio.unreadable = true;
  for (let i = 0; i < 4; i++) { await w.a.unkeyStep(); assert.ok(w.x.mayBeKeyed); }
  await w.a.unkeyStep();
  assert.ok(!w.x.mayBeKeyed);
  assert.match(JSON.stringify((await w.a.report(false)).problems), /check that it is on receive/);
  w.radio.unreadable = false;
  assert.ok(await w.a.ptt(true));
  // it takes 'T 0' and goes on transmitting
  for (let i = 0; i < 12; i++) { w.radio.ptt = 1; w.radio.refuseT0 = true; await w.a.unkeyStep(); }
  assert.ok(w.x.mayBeKeyed);
  w.close();
});

test('safety: a server lost while keyed ends with the radio on receive', async () => {
  for (const how of ['pressed, the key stays', 'the press fails', 'no window']) {
    const w = await world();
    w.runningStation();
    w.wsjtxRuns(true);
    w.radio.haltKeepsKey = true;
    if (how === 'no window') w.p.pressHaltTx = async () => 'no WSJT-X window';
    if (how === 'the press fails') w.p.pressHaltTx = async () => { throw new Error('Enable Tx is still on after Halt Tx'); };
    await w.serverLost();
    assert.ok(!w.keyed(), `${how}: ${w.radio.log.join(', ')}`);
    w.close();
  }
});

test('safety: a server lost with no WSJT-X sends nothing to the radio', async () => {
  const w = await world();
  w.runningStation();
  w.p.wsjtxRunning = false;
  await w.serverLost();
  assert.deepEqual(w.radio.log, []);
  w.close();
});

test('safety: the first start takes off a key left by the app before', async () => {
  const w = await world();
  w.withRigctldExe();
  w.radio.ptt = 1;
  w.p.wsjtxRunning = false;
  await w.a.startStation();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  assert.equal(w.p.calls.filter((c) => c === 'startWsjtx').length, 1);
  assert.deepEqual(w.radio.broke, []);
  w.close();
});

test('safety: a stop that takes everything with it halts and unkeys first', async () => {
  for (const how of ['WSJT-X transmits', 'a picture goes out']) {
    const w = await world();
    w.runningStation();
    if (how === 'a picture goes out') await w.picture();
    else { w.wsjtxRuns(true); w.radio.haltKeepsKey = true; }
    w.clear();
    await w.a.shutdown(true);
    assert.ok(!w.keyed(), `${how}: ${w.radio.log.join(', ')}`);
    assert.ok(w.p.calls.includes('haltTx'), `${how}: halted`);
    // and nothing is started or keyed afterwards
    w.p.wsjtxRunning = false;
    w.p.calls.length = 0;
    await w.a.startWsjtx();
    assert.ok(!w.p.calls.includes('startWsjtx'), how);
    w.close();
  }
});

test('safety: an app stop that leaves WSJT-X running does not cut it', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  await w.a.shutdown(false);
  assert.ok(w.keyed() && !w.radio.log.length, w.radio.log.join(', '));
  w.close();
});

test('safety: an app started after one that crashed while keyed unkeys', async () => {
  const w = await world();
  assert.ok(await w.a.ptt(true));
  // the next app on the same folder: no hello yet, and WSJT-X runs on
  const next = new Agent(w.p, new Client('http://127.0.0.1:1', null), '1.2.0', w.home);
  (next as unknown as Internals).rigSettleMs = 1;
  await next.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  assert.ok(!(next as unknown as Internals).mayBeKeyed);
  assert.ok(!existsSync(join(w.home, 'keyed')), 'the note is gone');
  w.close();
});

test('safety: a stopped station that could not unkey starts a rigctld for it', async () => {
  const w = await world();
  w.withRigctldProgram();
  w.runningStation();
  w.wsjtxRuns(true);
  w.radio.haltKeepsKey = true;
  w.radio.hung = true;
  await w.a.stopStation();
  assert.ok(w.keyed() && w.x.mayBeKeyed);
  w.tick(31_000);
  await w.a.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  assert.ok(!w.x.mayBeKeyed && !w.x.rigWanted);
  assert.equal((w.a.jobs as Record<string, { state: string }>).rigctld!.state, 'off', 'stopped again');
  w.close();
});

test('safety: a refused T 0 is not the end of it, and has a way out', async () => {
  // refused and unreadable for good: kept trying, a problem that names what to do, and Start gets out; but not while
  // the radio says it transmits, nor when rigctld does not reach it
  for (const [code, unreadable, out] of [[-9, true, true], [-9, false, false], [-5, true, false]] as const) {
    const w = await world();
    w.p.wsjtxRunning = false;
    Object.assign(w.radio, { ptt: 1, refuseT0: true, refuseCode: code, unreadable, unreadCode: code });
    w.x.mayBeKeyed = true;
    for (let i = 0; i < 8; i++) await w.a.unkeyStep();
    assert.ok(w.x.mayBeKeyed, `${code}: not given up`);
    assert.ok([...w.a.problems].some((p) => p.includes('refuses to be switched')), `${code}`);
    await w.a.startWsjtxFromSite();
    assert.equal(w.p.calls.includes('startWsjtx'), out, `${code} ${unreadable}`);
    w.close();
  }
});

test('safety: a refused T 0 on a radio that reads receive is receive, and no CAT PTT is given up', async () => {
  const w = await world();
  w.radio.refuseT0 = true;
  w.x.mayBeKeyed = true;
  await w.a.unkeyStep();
  assert.ok(!w.x.mayBeKeyed, 'it reads receive');
  for (const code of [-4, -11]) {
    Object.assign(w.radio, { unreadable: true, refuseCode: code, unreadCode: code });
    w.x.mayBeKeyed = true;
    for (let i = 0; i < 5; i++) await w.a.unkeyStep();
    assert.ok(!w.x.mayBeKeyed, `${code}`);
    assert.ok([...w.a.problems].some((p) => p.includes('does not say')), `${code}`);
  }
  w.close();
});

test('safety: a failed look at the programs is not rigctld gone', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  w.look.broken = true;
  for (let i = 0; i < 3; i++) { w.x.nextRig = 0; await w.a.rigStep(); await w.a.unkeyStep(); }
  assert.ok(w.keyed() && !w.x.mayBeKeyed, w.radio.log.join(', '));
  assert.deepEqual(w.radio.broke, []);
  assert.equal((w.a.jobs as Record<string, { state: string }>).rigctld!.state, 'ok');
  w.close();
});

test('safety: a failed look at WSJT-X counts as running', async () => {
  const w = await world();
  w.look.broken = true;
  await w.a.startStation();
  assert.ok(w.x.stationOn);
  assert.ok(!w.p.calls.includes('startWsjtx'));
  w.clear();
  await w.a.startWsjtxFromSite();
  const halt = w.p.calls.indexOf('haltTx'), close = w.p.calls.indexOf('closeWsjtx');
  assert.ok(halt >= 0 && halt < close, w.p.calls.join(', '));
  w.close();
  // a start that waits for receive goes on waiting while nobody knows
  const v = await world();
  v.p.wsjtxRunning = false;
  v.x.wsjtxDeferred = true;
  v.look.broken = true;
  await v.a.unkeyStep();
  assert.ok(v.x.wsjtxDeferred);
  v.look.broken = false;
  await v.a.unkeyStep();
  assert.equal(v.p.calls.filter((c) => c === 'startWsjtx').length, 1);
  v.close();
});

test('safety: a Halt that hangs does not hold back the next rigctld', async () => {
  const w = await world();
  const starts = join(w.home, 'starts'), exe = join(w.home, 'rigctld-that-dies');
  writeFileSync(exe, `#!/bin/sh\necho x >> '${starts}'\nsleep 0.2\n`);
  chmodSync(exe, 0o755);
  (w.a as unknown as { rigctldExe: string }).rigctldExe = exe;
  w.procs(false);
  w.wsjtxRuns(true);
  w.p.pressHaltTx = () => { w.p.calls.push('haltTx'); return new Promise<string>(() => {}); };
  await w.a.startRigctld();
  const count = () => (existsSync(starts) ? readFileSync(starts, 'utf8').split('\n').filter(Boolean).length : 0);
  const end = Date.now() + 6000;
  while (count() < 2 && Date.now() < end) await new Promise((r) => setTimeout(r, 100));
  assert.ok(count() >= 2, 'started again after the one that died');
  assert.ok(w.p.calls.includes('haltTx'));
  w.x.rigWanted = false;
  w.close();
});

test('safety: WSJT-X is halted and the radio unkeyed before it is closed', async () => {
  for (const how of ['restart', 'start from the site']) {
    const w = await world();
    w.runningStation();
    w.wsjtxRuns(true);
    // Halt presses, and the radio stays keyed
    w.radio.haltKeepsKey = true;
    w.clear();
    let closedKeyed: boolean | null = null;
    const close = w.p.closeWsjtx.bind(w.p);
    w.p.closeWsjtx = async (ms: number) => { closedKeyed = w.radio.ptt === 1; return close(ms); };
    if (how === 'restart') await w.a.restartWsjtx('test', true);
    else await w.a.startWsjtxFromSite();
    const halt = w.p.calls.indexOf('haltTx'), closed = w.p.calls.indexOf('closeWsjtx');
    assert.ok(halt >= 0 && halt < closed, `${how}: ${w.p.calls.join(', ')}`);
    assert.equal(closedKeyed, false, how);
    w.close();
  }
});

test('safety: a player that hangs leaves the radio on receive', async () => {
  for (const how of ['at the start', 'while it plays']) {
    const w = await world();
    w.runningStation();
    w.wsjtxRuns(false);
    const hang = () => new Promise<never>(() => {});
    const run = async () => {
      if (how === 'at the start') { w.p.playStart = hang; await w.picture(); return; }
      await w.picture();
      assert.ok(w.keyed());
      w.p.playState = hang;
      await w.a.sstvStep();
    };
    let timer: NodeJS.Timeout | undefined;
    const late = new Promise<string>((r) => { timer = setTimeout(() => r('still waiting on the player'), 4000); });
    assert.equal(await Promise.race([run().then(() => 'done'), late]), 'done', how);
    clearTimeout(timer);
    assert.ok(!w.keyed(), `${how}: ${w.radio.log.join(', ')}`);
    w.close();
  }
});

test('safety: a failing device look does not hide a WSJT-X that died', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  w.p.radioPresent = async () => { throw new Error('cannot list the sound devices'); };
  w.p.wsjtxRunning = false;
  w.tick(31_000);
  await w.a.watchStep();
  await w.a.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: sleep is held off only while the station is on', async () => {
  const w = await world();
  w.runningStation();
  await w.a.watchStep();
  assert.equal(w.p.powers.at(-1)![0], true);
  await w.a.stopStation();
  await w.a.watchStep();
  assert.equal(w.p.powers.at(-1)![0], false);
  w.close();
});

test('safety: the Windows host hears of sleep and logoff, and unkeys', () => {
  const host = readFileSync(new URL('../station/windows/host.ps1', import.meta.url), 'utf8');
  for (const part of ["'power' {", '0x218', '0x16 &&', 'T 0', 'SetThreadExecutionState']) assert.ok(host.includes(part), part);
  assert.match(readFileSync(new URL('../station/src/platform/windows.ts', import.meta.url), 'utf8'), /lane\('power'\)\.call\('power'/);
});

test('safety: a rigctld that answers nothing while keyed is replaced', async () => {
  const w = await world();
  w.withRigctldProgram();
  w.runningStation();
  assert.ok(await w.a.ptt(true));
  w.radio.hung = true;
  for (let i = 0; i < 3; i++) {
    w.x.nextRig = 0;
    await w.a.rigStep();
    await new Promise((r) => setTimeout(r, 100));
    await w.a.unkeyStep();
  }
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

/** Looks for a hung rigctld and takes the key off, a few rounds. */
async function rounds(w: Awaited<ReturnType<typeof world>>, n: number): Promise<void> {
  for (let i = 0; i < n; i++) {
    w.x.nextRig = 0;
    await w.a.rigStep();
    await new Promise((r) => setTimeout(r, 100));
    await w.a.unkeyStep();
  }
}

test('safety: a rigctld gone silent under a transmitting WSJT-X is replaced', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(true);
  w.radio.haltKeepsKey = true;
  w.radio.hung = true;
  w.wsjtxStopsTransmitting(); // its unkey is lost in the hung rigctld
  assert.ok(w.keyed() && !w.x.mayBeKeyed);
  await rounds(w, 2);
  assert.ok(w.radio.log.some((l) => l.startsWith('killed')), w.radio.log.join(', '));
  w.rigctldUp();
  await rounds(w, 1);
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: a slow rigctld is not cut off', async () => {
  // the real waits: 5 s for every answer, an error one, so that only the silence rule could replace it
  const w = await world();
  w.x.rigSettleMs = 600;
  w.runningStation();
  w.wsjtxRuns(false);
  w.radio.there = false;
  w.radio.delayMs = 5000;
  for (let i = 0; i < 2; i++) { w.x.nextRig = 0; await w.a.rigStep(); }
  assert.ok(!w.p.calls.some((c) => c.startsWith('kill')), w.p.calls.join(', '));
  w.close();
});

test('safety: the key coming off brings an owed restart forward', async () => {
  const w = await world();
  w.runningStation();
  w.x.needWsjtx = true; w.x.nextRig = 1e15; w.x.mayBeKeyed = true;
  await w.a.unkeyStep();
  assert.equal(w.x.nextRig, 0);
  w.close();
});

test('safety: every way of being keyed is noted on disk', async () => {
  const w = await world();
  w.runningStation();
  w.wsjtxRuns(false);
  const note = join(w.home, 'keyed');
  // a lost server, then WSJT-X found gone: neither goes through 'T 1'
  for (const how of ['server lost', 'wsjtx gone']) {
    w.radio.refuseT0 = true; w.radio.ptt = 1;
    if (how === 'server lost') { w.serverDown(true); w.tick(61_000); await w.a.linkStep(); }
    else { w.p.wsjtxRunning = false; w.tick(31_000); await w.a.checkWsjtxRunning(); }
    assert.ok(existsSync(note), how);
    w.radio.refuseT0 = false;
    await w.a.unkeyStep();
    assert.ok(!existsSync(note), how);
  }
  w.close();
});

test('safety: a fresh WSJT-X is not restarted for what came before', async () => {
  const w = await world();
  w.runningStation();
  w.p.wsjtxRunning = false;
  w.x.needWsjtx = true; w.x.radioDown = true; w.x.wsjtxDeferred = true;
  await w.a.unkeyStep();
  assert.equal(w.p.calls.filter((c) => c === 'startWsjtx').length, 1);
  w.clear();
  w.x.nextRig = 0; w.tick(600_000);
  await w.a.rigStep();
  assert.ok(!w.p.calls.includes('haltTx') && !w.p.calls.includes('closeWsjtx'), w.p.calls.join(', '));
  w.close();
});

test('safety: a start owed after a failed look is made', async () => {
  const w = await world();
  w.p.wsjtxRunning = false;
  w.look.broken = true;
  await w.a.startStation();
  await w.a.unkeyStep();
  assert.ok(!w.p.calls.includes('startWsjtx'));
  w.look.broken = false;
  for (let i = 0; i < 2; i++) await w.a.unkeyStep();
  assert.equal(w.p.calls.filter((c) => c === 'startWsjtx').length, 1);
  w.close();
});

test('safety: a restart with the server away still unkeys', async () => {
  const w = await world();
  w.withRigctldProgram();
  w.runningStation();
  assert.ok(await w.a.ptt(true));
  const saved = existsSync(join(w.home, 'radio.json')) ? readFileSync(join(w.home, 'radio.json'), 'utf8') : '';
  assert.ok(!saved.includes('tok'), saved);
  w.serverDown(true);
  w.radio.alive = false;
  w.procs(false);
  await w.restart(false, false);
  for (let i = 0; i < 3; i++) await w.a.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: a refusal names what helps', async () => {
  for (const [code, unreadable, names] of [[-9, true, 'press Start WSJT-X'], [-9, false, 'switch the radio off'], [-5, true, 'press Restart radio']] as const) {
    const w = await world();
    Object.assign(w.radio, { ptt: 1, refuseT0: true, refuseCode: code, unreadable, unreadCode: code });
    w.x.mayBeKeyed = true;
    for (let i = 0; i < 4; i++) await w.a.unkeyStep();
    assert.ok([...w.a.problems].some((p) => p.includes(names)), `${code}: ${[...w.a.problems].join(' ')}`);
    w.close();
  }
});

test("safety: 'T 1' is sent once, and a late key is switched back", async () => {
  const w = await world();
  (w.x as unknown as { lateWatchMs: number }).lateWatchMs = 400;
  w.radio.lateKey = true;
  assert.ok(!(await w.a.ptt(true)));
  assert.equal(w.radio.log.filter((l) => l === 'T 1').length, 1, w.radio.log.join(', '));
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: a stopped station replaces a hung rigctld for the unkey', async () => {
  const w = await world();
  w.withRigctldProgram();
  w.radio.ptt = 1; w.radio.hung = true; w.x.mayBeKeyed = true;
  await w.a.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: a rigctld left by Restart radio with the station off is replaced', async () => {
  const w = await world();
  w.withRigctldProgram();
  w.x.rigWanted = true;
  w.radio.ptt = 1; w.radio.hung = true; w.x.mayBeKeyed = true;
  await w.a.unkeyStep();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: a WSJT-X that dies with the station off is noticed', async () => {
  const w = await world();
  w.wsjtxRuns(true);
  w.x.wsjtxSeen = true;
  w.p.wsjtxRunning = false; w.radio.wsjtxTx = false;
  await w.a.checkWsjtxRunning();
  assert.ok(!w.keyed(), w.radio.log.join(', '));
  w.close();
});

test('safety: no WSJT-X starts when a rigctld dies while its settings are written', async () => {
  const w = await world();
  w.p.wsjtxRunning = false;
  // what a rigctld's exit does, at each look at the programs
  const look = w.p.processes.bind(w.p);
  w.p.processes = async (image: string) => { w.x.mayBeKeyed = true; return look(image); };
  await w.a.startWsjtx();
  assert.ok(!w.p.calls.includes('startWsjtx'), w.p.calls.join(', '));
  assert.ok(w.x.wsjtxDeferred);
  w.close();
});

// ── in random order ──────────────────────────────────────────────────────────────────────────────────────────
function rng(seed: number): (n: number) => number {
  let s = (Math.imul(seed + 1, 0x9e3779b1) | 1) >>> 0;
  return (n) => {
    s ^= s << 13; s >>>= 0;
    s ^= s >>> 17;
    s ^= s << 5; s >>>= 0;
    return s % n;
  };
}

type World = Awaited<ReturnType<typeof world>>;

async function event(w: World, n: number, unseen: { killed: boolean }): Promise<string> {
  const { a, x, radio, p } = w;
  const tx = radio.wsjtxTx;
  switch (n) {
    case 0: if (tx) return ''; if (!x.sstv) await w.picture(); return 'picture';
    case 1: if (tx) return ''; await a.ptt(true); return 'T 1';
    // (the app stops only what it keys itself: a picture)
    case 2: if (tx) return ''; await a.ptt(false); await a.sstvEnd('stopped', 'stopped'); return 'stop';
    case 3: p.playing = false; await a.sstvStep(); return 'picture end';
    case 4: await a.stopStation(); return 'station stop';
    case 5: await a.startStation(); return 'station start';
    // (the app sees an exit while its station runs: it started that rigctld)
    case 6:
      if (!x.stationOn || !x.rigWanted) return '';
      radio.alive = false; radio.wsjtxTx = false; w.procs(false); x.nextRig = 0;
      await a.rigStep();
      return 'rigctld exit';
    case 7: w.rigctldUp(); return 'rigctld back';
    case 8: radio.there = false; return 'radio gone';
    case 9: radio.there = true; return 'radio back';
    // the operator: a running WSJT-X can only be enabled once the app is done with the radio
    case 10:
      if (!p.wsjtxRunning || radio.hung || !radio.alive || !radio.there || x.mayBeKeyed) return '';
      radio.wsjtxTx = true; radio.ptt = 1;
      return 'WSJT-X transmits';
    case 11:
      if (!p.wsjtxRunning) return '';
      p.wsjtxRunning = false;
      if (radio.wsjtxTx) unseen.killed = true;
      radio.wsjtxTx = false;
      return 'WSJT-X killed';
    case 12: x.nextRig = 0; await a.rigStep(); return 'rig step';
    case 13: await a.unkeyStep(); return 'unkey step';
    case 14: w.tick(31_000); await a.checkWsjtxRunning(); return 'look for WSJT-X';
    case 15: await a.restartRadioLink(); return 'restart radio';
    case 16: await a.restartWsjtx('test', true); return 'restart WSJT-X';
    case 17: radio.refuseT0 = !radio.refuseT0; return 'T 0 refused or not';
    case 18: radio.haltKeepsKey = !radio.haltKeepsKey; return 'Halt unkeys or not';
    case 19: {
      const was = w.site.down;
      w.site.down = !was;
      w.tick(61_000);
      await a.helloStep().catch(() => {});
      await a.linkStep();
      return was ? 'server back' : 'server lost';
    }
    case 20: w.look.broken = !w.look.broken; return 'looks fail or not';
    case 21: radio.unreadable = !radio.unreadable; return 'PTT reads or not';
    case 22: radio.hung = true; return 'rigctld hangs';
    case 23: if (!tx) return ''; w.wsjtxStopsTransmitting(); return 'WSJT-X ends its transmission';
    // switched off (nothing transmits then), and a rigctld that says nothing to anything
    case 24: radio.there = false; radio.hung = true; radio.wsjtxTx = false; radio.ptt = 0; return 'radio off, rigctld silent';
    // the server is lost while WSJT-X transmits, and the Halt does not take the key with it: receive, and soon
    case 26:
      if (w.site.down || !p.wsjtxRunning || radio.hung || !radio.alive || !radio.there || radio.refuseT0 || radio.unreadable
        || x.mayBeKeyed || x.sstvStarting || x.sstv?.state === 'playing') return '';
      radio.wsjtxTx = true; radio.ptt = 1; radio.haltKeepsKey = true;
      w.site.down = true;
      w.tick(61_000);
      await a.linkStep();
      await a.unkeyStep();
      if (w.keyed()) radio.broke.push('still keyed after the server was lost');
      return 'server lost under WSJT-X';
    default: return '';
  }
}

async function oneRun(seed: number): Promise<void> {
  const w = await world();
  const r = rng(seed);
  const unseen = { killed: false };
  w.withRigctldProgram();
  w.runningStation();
  const story: string[] = [];
  try {
    for (let i = 3 + r(14); i > 0; i--) {
      const n = r(27);
      if (n === 25 && !w.radio.wsjtxTx) {
        await w.a.ptt(true);
        await w.restart(false, false);
        story.push('app crashed with the key held');
      } else if (r(12) === 0) {
        const clean = r(2) === 0, all = r(2) === 0;
        await w.restart(clean, all);
        story.push(`app ${all ? 'and all ' : ''}${clean ? 'stopped' : 'crashed'}`);
      } else if (r(8) === 0) {
        // at the same time: a picture or an unkey against a stop
        const m = [0, 2, 13][r(3)]!, stop = [4, 15][r(2)]!;
        story.push(...await Promise.all([event(w, m, unseen), event(w, stop, unseen)]));
      } else story.push(await event(w, n, unseen));
      assert.deepEqual(w.radio.broke, [], `seed ${seed}: after ${story.join(', ')}`);
    }
    // a picture still going out is keyed on purpose: it ends
    w.p.playing = false;
    await w.a.sstvStep();
    // and so does a transmission of WSJT-X
    w.wsjtxStopsTransmitting();
    const refusing = r(4) === 0, stayOff = r(3) === 0;
    await w.everythingWorksAgain(refusing, stayOff);
    assert.deepEqual(w.radio.broke, [], `seed ${seed}: at the end, after ${story.join(', ')}`);
    // (a radio that refuses 'T 0' and is keyed stays so; one on receive is taken as that: nothing waits for ever)
    assert.ok(!(refusing && !w.keyed() && w.x.mayBeKeyed), `seed ${seed}: on receive and still held for keyed after ${story.join(', ')}; ${w.radio.log.join(', ')}`);
    assert.ok(!w.keyed() || refusing, `seed ${seed}: still keyed after ${story.join(', ')}; ${w.radio.log.join(', ')}`);
  } finally { w.close(); }
}

test('safety: in any order of events nothing is left keyed (about a minute; longer with W1GIV_FUZZ_SECONDS)', async () => {
  if (process.env.W1GIV_SEED) return oneRun(Number(process.env.W1GIV_SEED));
  const end = Date.now() + Number(process.env.W1GIV_FUZZ_SECONDS ?? 55) * 1000;
  let runs = 0;
  const write = process.stdout.write.bind(process.stdout);
  // thousands of agents: their log lines are dropped
  process.stdout.write = ((s: string | Uint8Array, ...rest: unknown[]) => (/^\d{4}-\d\d-\d\dT/.test(String(s)) ? true : (write as (...a: unknown[]) => boolean)(s, ...rest))) as typeof process.stdout.write;
  try {
    await Promise.all(Array.from({ length: 8 }, async (_, first) => {
      for (let seed = first; Date.now() < end; seed += 8) {
        const began = Date.now();
        await oneRun(seed);
        runs++;
        // at most about 40 runs a second in all: this computer's ports are shared with whatever else runs on it
        await new Promise((r) => setTimeout(r, Math.max(0, 200 - (Date.now() - began))));
      }
    }));
  } finally { process.stdout.write = write; }
  console.log(`${runs} random runs`);
});
