// One job per rig (the lease), background jobs on their own connection, and the VFO snapshot and restore helpers.
// The "rigctld" here is a small TCP server in this file or a fake link; invented gear only.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer, type Server, type Socket } from 'node:net';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import {
  acquireRig, assignSlot, readPtt, restoreVfo, rigHolder, RigBusy, rigs, saveMemory, saveRig, sendMorse, setRig, snapshotVfo, stopWatchers, watcher,
} from '../src/features/rigs/index.ts';
import { currentScan, scanner, startScan } from '../src/features/scanner.ts';
import { radioMemories, startRead, startWrite } from '../src/features/radio-memories.ts';
import { RigctldError } from '../src/features/rigs/rigctld.ts';
import { Reply, type Ctx } from '../src/features/types.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
const until = async (f: () => boolean, ms = 3000) => { const end = Date.now() + ms; while (!f() && Date.now() < end) await wait(10); };
const logs: Log[] = [];
const servers: Server[] = [];
after(async () => {
  for (const l of logs) { await currentScan(l)?.stop(); stopWatchers(l); }
  for (const s of servers) s.close();
});

function freshLog(): Log {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  logs.push(log);
  return log;
}

/** A fake link that answers like a quiet receiver on 146.52 FM. */
function quietLink() {
  const sent: string[] = [];
  let f = 146_520_000, m = 'FM';
  return {
    sent,
    link: async () => ({
      command: async (cmd: string) => {
        sent.push(cmd);
        if (cmd === 't') return { lines: ['PTT: 0'], values: { PTT: '0' } };
        if (cmd.startsWith('F ')) f = Number(cmd.slice(2));
        if (cmd.startsWith('M ')) m = cmd.split(' ')[1]!;
        if (cmd === 'f') return { lines: [`Frequency: ${f}`], values: { Frequency: String(f) } };
        if (cmd === 'm') return { lines: [`Mode: ${m}`, 'Passband: 0'], values: { Mode: m, Passband: '0' } };
        if (cmd === 'l STRENGTH') return { lines: ['-50'], values: {} };
        return { lines: [], values: {} };
      },
    }),
  };
}

/** A tiny rigctld over TCP, counting connections. */
async function tcpRig() {
  const st = { f: 14_074_000, m: 'USB', conns: 0, open: 0, seen: [] as string[] };
  const server = createServer((s: Socket) => {
    st.conns++; st.open++;
    s.on('close', () => { st.open--; });
    s.setEncoding('utf8');
    let buf = '';
    s.on('data', (d: string) => {
      buf += d;
      let i;
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).trim().replace(/^\+/, '');
        buf = buf.slice(i + 1);
        st.seen.push(line);
        const [c, a] = line.split(' ');
        if (c === 'f') s.write(`get_freq:\nFrequency: ${st.f}\nRPRT 0\n`);
        else if (c === 'm') s.write(`get_mode:\nMode: ${st.m}\nPassband: 2400\nRPRT 0\n`);
        else if (c === 't') s.write('get_ptt:\nPTT: 0\nRPRT 0\n');
        else if (c === 'l') s.write(`get_level: ${a}\n${a === 'STRENGTH' ? -50 : 0.5}\nRPRT 0\n`);
        else if (c === 'F') { st.f = Number(a); s.write(`set_freq: ${a}\nRPRT 0\n`); }
        else if (c === 'M') { st.m = a!; s.write(`set_mode: ${a}\nRPRT 0\n`); }
        else s.write(`${c}:\nRPRT -11\n`);
      }
    });
  });
  servers.push(server);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return { st, port: (server.address() as { port: number }).port };
}

async function call(log: Log, routes: { method: string; path: string | RegExp; handle: (c: Ctx) => unknown }[], method: string, path: string, body?: unknown) {
  const url = new URL(path, 'http://local');
  for (const r of routes) {
    if (r.method !== method) continue;
    const m = typeof r.path === 'string' ? (r.path === url.pathname ? { groups: {} } : null) : url.pathname.match(r.path);
    if (!m) continue;
    const ctx = { cfg: { stations } as never, log, url, params: { ...(m.groups ?? {}) }, body: async () => body } as unknown as Ctx;
    const out = await r.handle(ctx);
    return out instanceof Reply ? { status: out.status, body: out.body } : { status: 200, body: out };
  }
  return { status: 404, body: null };
}

test('lease: one owner per rig, a clear busy error, release is idempotent and per rig', () => {
  const log = freshLog();
  const release = acquireRig(log, 1, 'the scanner');
  assert.equal(rigHolder(log, 1), 'the scanner');
  assert.throws(() => acquireRig(log, 1, 'the Doppler tracker'), (e: unknown) => e instanceof RigBusy && /^busy: the scanner is using this rig/.test(e.message));
  const other = acquireRig(log, 2, 'a memory write');
  release();
  release();
  assert.equal(rigHolder(log, 1), undefined);
  assert.equal(rigHolder(log, 2), 'a memory write', 'releasing rig 1 twice does not free rig 2');
  const again = acquireRig(log, 1, 'the Doppler tracker');
  release(); // a stale release must not free the new owner
  assert.equal(rigHolder(log, 1), 'the Doppler tracker');
  again(); other();
});

test('lease: scanner, memory jobs, set and morse do not interleave on one rig (422)', async () => {
  const log = freshLog();
  log.setState('operator.ack', '2025-06-01T12:00:00Z');
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1', channels: 5 });
  const m = saveMemory(log, { name: 'Calling', freq: 146.52, mode: 'FM', group: 'local' });
  assignSlot(log, m.id, rig.id, 1);
  const q = quietLink();
  const s = startScan(log, { rig: rig.id, groups: ['local'], dwellMs: 150 }, q.link);
  await wait(50);
  assert.throws(() => startWrite(log, rig.id, {}, q.link), /busy: the scanner is using this rig/);
  assert.throws(() => startRead(log, rig.id, {}, q.link), /busy: the scanner is using this rig/);
  await assert.rejects(setRig(log, rig.id, { freq: 7_074_000 }), /busy: the scanner is using this rig/);
  await assert.rejects(sendMorse(log, rig.id, { text: 'N0CALL' }), /busy: the scanner is using this rig/);
  // through the routes: 422 with the reason
  const set = await call(log, rigs.routes!, 'POST', `/api/rigs/${rig.id}/set`, { freq: 7_074_000 });
  assert.equal(set.status, 422);
  assert.match((set.body as { error: string }).error, /busy: the scanner/);
  assert.equal((await call(log, rigs.routes!, 'POST', `/api/rigs/${rig.id}/morse`, { text: 'TEST' })).status, 422);
  const w = await call(log, radioMemories.routes!, 'POST', `/api/rigs/${rig.id}/radio/write`, {});
  assert.equal(w.status, 422);
  assert.ok(!q.sent.some((c) => c.startsWith('E ') || c === 'G FROM_VFO'), 'no memory command reached the rig');
  await currentScan(log)!.stop();
  assert.equal(s.status, 'stopped');
  assert.equal(rigHolder(log, rig.id), undefined, 'stopping the scan frees the rig');

  // a memory write holds the rig until it has put the VFO back; then the scanner may start
  const job = startWrite(log, rig.id, {}, q.link);
  assert.throws(() => startScan(log, { rig: rig.id, groups: ['local'] }, q.link), /busy: a memory write is using this rig/);
  const sc = await call(log, scanner.routes!, 'POST', '/api/scanner/start', { rig: rig.id, groups: ['local'] });
  assert.equal(sc.status, 422);
  await until(() => job.status !== 'running');
  assert.equal(job.status, 'done');
  assert.equal(rigHolder(log, rig.id), undefined, 'released by the time the job reports done');
  // a job that fails still releases
  const dead = { link: async () => ({ command: async () => { throw new RigctldError('connection closed'); } }) };
  const j2 = startWrite(log, rig.id, {}, dead.link);
  await until(() => j2.status !== 'running');
  assert.equal(j2.status, 'error');
  assert.equal(rigHolder(log, rig.id), undefined);
  // another rig is not affected
  const rig2 = saveRig(log, { name: 'Second rig', control: 'rigctld', rigctld: '127.0.0.1:1' });
  const s2 = startScan(log, { rig: rig.id, groups: ['local'], dwellMs: 150 }, q.link);
  const r2 = acquireRig(log, rig2.id, 'the Doppler tracker');
  r2();
  await currentScan(log)!.stop();
  assert.equal(s2.status, 'stopped');
});

test('a background scan has its own connection: the watcher closing its client does not stop it, and it closes at the end', async () => {
  const log = freshLog();
  const { st, port } = await tcpRig();
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: `127.0.0.1:${port}`, maxPower: 100 });
  saveMemory(log, { name: 'A', freq: 146_520_000, mode: 'FM', group: 'g' });
  saveMemory(log, { name: 'B', freq: 147_000_000, mode: 'FM', group: 'g' });
  // someone watches the rig page: the watcher has a connection of its own
  const w = watcher(log, rig.id);
  await w.touch();
  assert.equal(w.state.status, 'online');
  const s = startScan(log, { rig: rig.id, groups: ['g'], dwellMs: 150 });
  await until(() => s.steps >= 2);
  assert.equal(st.open, 2, 'the scan opened its own connection');
  // the watcher goes idle or hits a poll error and closes its client, several times
  for (let i = 0; i < 3; i++) { w.stop(); await wait(120); }
  const steps = s.steps;
  await until(() => s.steps >= steps + 3);
  assert.equal(s.status, 'scanning', s.error);
  assert.ok(s.steps >= steps + 3, 'still stepping after the watcher closed its client');
  await currentScan(log)!.stop();
  await wait(50);
  assert.equal(st.open, 0, 'the scan closed its connection');
  assert.equal(st.f, 14_074_000, 'and put the frequency back');
  assert.equal(st.m, 'USB');
});

test('snapshot and restore: what is read is put back, unsupported reads are left alone, the restore is checked', async () => {
  const st = { cur: 'VFOA', split: '1', tx: 'VFOB', A: { f: 145_800_000, m: 'FM', pb: 15_000 }, B: { f: 435_000_000, m: 'USB', pb: 3_000 } };
  const sent: string[] = [];
  let lieOnF = false;
  const c = {
    command: async (cmd: string) => {
      sent.push(cmd);
      const [x, a, b] = cmd.split(' ');
      const v = st.cur === 'VFOB' ? st.B : st.A;
      switch (x) {
        case 'v': return { lines: [`VFO: ${st.cur}`], values: { VFO: st.cur } };
        case 's': return { lines: [`Split: ${st.split}`, `TX VFO: ${st.tx}`], values: { Split: st.split, 'TX VFO': st.tx } };
        case 'S': st.split = a!; st.tx = b!; return { lines: [], values: {} };
        case 'V': st.cur = a!; return { lines: [], values: {} };
        case 'F': if (!lieOnF) v.f = Number(a); return { lines: [], values: {} };
        case 'M': v.m = a!; v.pb = Number(b); return { lines: [], values: {} };
        case 'f': return { lines: [`Frequency: ${v.f}`], values: { Frequency: String(v.f) } };
        case 'm': return { lines: [`Mode: ${v.m}`, `Passband: ${v.pb}`], values: { Mode: v.m, Passband: String(v.pb) } };
        default: throw new RigctldError('not available', -11);
      }
    },
  };
  const snap = await snapshotVfo(c, { vfo: true, b: true, memory: true });
  assert.deepEqual(snap, { vfo: 'VFOA', split: { on: true, tx: 'VFOB' }, a: { freq: 145_800_000, mode: 'FM', passband: 15_000 }, b: { freq: 435_000_000, mode: 'USB', passband: 3_000 } });
  // a job messes everything up
  Object.assign(st, { cur: 'VFOB', split: '0', tx: 'VFOA' });
  st.A.f = 146_000_000; st.A.m = 'AM'; st.B.f = 1; st.B.m = 'CW';
  sent.length = 0;
  const r = await restoreVfo(c, snap, { splitOff: true });
  assert.deepEqual(r, { ok: true, warnings: [] });
  assert.equal(sent[0], 'S 0 VFOA', 'split off first');
  assert.deepEqual(st, { cur: 'VFOA', split: '1', tx: 'VFOB', A: { f: 145_800_000, m: 'FM', pb: 15_000 }, B: { f: 435_000_000, m: 'USB', pb: 3_000 } });
  assert.ok(!sent.some((x) => x.startsWith('\\set_')), 'nothing the rig could not read is written');
  // a rig that does not take the frequency: the check catches it
  st.A.f = 1;
  lieOnF = true;
  const bad = await restoreVfo(c, snap);
  assert.equal(bad.ok, false);
  assert.match(bad.warnings.join(), /reads 1 Hz after the restore, not 145800000 Hz/);
  // a dead link: no throw, a warning
  const dead = await restoreVfo({ command: async () => { throw new RigctldError('connection closed'); } }, snap);
  assert.equal(dead.ok, false);
  assert.match(dead.warnings[0]!, /link dropped/);
  // no frequency, no snapshot: the job must not start
  await assert.rejects(snapshotVfo({ command: async () => ({ lines: [''], values: {} }) }), /could not read the rig's frequency/);
});

test('PTT reads: only a digit counts, anything unreadable is null', async () => {
  const say = (lines: string[], values: Record<string, string> = {}) => ({ command: async () => ({ lines, values }) });
  assert.equal(await readPtt(say(['PTT: 0'])), '0');
  assert.equal(await readPtt(say([], { PTT: '1' })), '1');
  assert.equal(await readPtt(say([''])), null);
  assert.equal(await readPtt(say(['PTT: maybe'])), null);
  assert.equal(await readPtt({ command: async () => { throw new RigctldError('not available', -11); } }), null);
});
