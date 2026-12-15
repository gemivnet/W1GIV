// Scanner: steps channels over a fake rigctld, holds on a signal, logs the hit when it ends, lockouts, PTT holds,
// minimum dwell, and the rig put back at the end.
import { test, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { currentScan, hamlibMode, hits, MIN_DWELL_MS, rangeChannels, startScan } from '../src/features/scanner.ts';
import { rigHolder, saveMemory, saveRig } from '../src/features/rigs/index.ts';
import { RigctldError } from '../src/features/rigs/rigctld.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

const until = async (f: () => boolean, ms = 3000) => { const end = Date.now() + ms; while (!f() && Date.now() < end) await wait(10); };

/** A rig whose signal per frequency comes from `level`; records the commands sent. Starts on 14.074 USB. */
function fakeRig(level: (hz: number) => number) {
  const rig = { f: 14_074_000, m: 'USB', ptt: '0' as string | null };
  const sent: string[] = [];
  return {
    sent, rig,
    link: async () => ({
      command: async (cmd: string) => {
        if (cmd === 't') {
          if (rig.ptt === null) throw new RigctldError('not available', -11);
          return { lines: [`PTT: ${rig.ptt}`], values: { PTT: rig.ptt } };
        }
        sent.push(cmd);
        if (cmd.startsWith('F ')) rig.f = Number(cmd.slice(2));
        if (cmd.startsWith('M ')) rig.m = cmd.split(' ')[1]!;
        if (cmd === 'f') return { lines: [`Frequency: ${rig.f}`], values: { Frequency: String(rig.f) } };
        if (cmd === 'm') return { lines: [`Mode: ${rig.m}`, 'Passband: 2400'], values: { Mode: rig.m, Passband: '2400' } };
        return { lines: cmd === 'l STRENGTH' ? [String(level(rig.f))] : [], values: {} };
      },
    }),
  };
}

const open: Log[] = [];
afterEach(async () => { for (const l of open.splice(0)) await currentScan(l)?.stop(); }); // a failed test must not leave a scan running

function setup() {
  const log = new Log(':memory:', stations);
  open.push(log);
  applySchemas(log);
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1' });
  return { log, rig };
}

test('scanner: modes and ranges', () => {
  assert.equal(hamlibMode('nfm'), 'FM');
  assert.equal(hamlibMode('DMR'), null);
  const r = rangeChannels(146_520_000, 146_580_000, 15_000, 'FM');
  assert.deepEqual(r.map((c) => c.freq), [146_520_000, 146_535_000, 146_550_000, 146_565_000, 146_580_000]);
  assert.throws(() => rangeChannels(1e8, 2e8, 100, 'FM'), /too many/);
});

test('scanner: holds on a signal, logs it when it ends, skips locked-out channels, puts the rig back', async () => {
  const { log, rig } = setup();
  saveMemory(log, { name: 'Quiet', freq: 146_520_000, mode: 'FM', group: 'local' });
  saveMemory(log, { name: 'Busy', freq: 147_000_000, mode: 'FM', group: 'local' });
  saveMemory(log, { name: 'Tower', freq: 118_700_000, mode: 'AM', group: 'air' });
  saveMemory(log, { name: 'Digital', freq: 145_000_000, mode: 'DMR', group: 'local' });
  let busyUntil = Date.now() + 700;
  const fake = fakeRig((hz) => (hz === 147_000_000 && Date.now() < busyUntil ? 10 : -50));
  const s = startScan(log, { rig: rig.id, groups: ['local'], threshold: -20, dwellMs: 20, hangS: 0.2 } as Record<string, unknown>, fake.link);
  assert.equal(s.dwellMs, MIN_DWELL_MS, 'a dwell under 150 ms is raised to 150');
  assert.deepEqual(s.channels.map((c) => c.name), ['Quiet', 'Busy'], 'the DMR channel and the other group are left out');
  await until(() => s.status === 'holding');
  assert.equal(s.status, 'holding');
  assert.equal(s.current?.name, 'Busy');
  await until(() => s.status === 'scanning');
  assert.equal(s.status, 'scanning');
  const h = hits(log);
  assert.equal(h.length, 1);
  assert.equal(h[0]!.name, 'Busy');
  assert.equal(h[0]!.peak, 10);
  assert.ok(h[0]!.seconds >= 1);
  // the mode goes with every retune, not only when it changes: someone may have turned the mode knob
  await until(() => fake.sent.filter((c) => c === 'F 146520000').length >= 2);
  const tunes = fake.sent.filter((c) => c.startsWith('F ')).length;
  const modes = fake.sent.filter((c) => c === 'M FM 0').length;
  assert.ok(modes >= tunes - 1 && tunes >= 3, `M with each F: ${tunes} F, ${modes} M`);
  // lock the busy channel out: it is never tuned again
  busyUntil = Date.now() + 10_000;
  const sc = currentScan(log)!;
  sc.lockout(147_000_000);
  await wait(200);
  const before = fake.sent.filter((c) => c === 'F 147000000').length;
  await wait(400);
  assert.equal(fake.sent.filter((c) => c === 'F 147000000').length, before);
  assert.throws(() => startScan(log, { rig: rig.id }, fake.link), /already running/);
  await sc.stop();
  assert.equal(sc.state.status, 'stopped');
  // the frequency and mode from before the scan are back
  assert.equal(fake.rig.f, 14_074_000);
  assert.equal(fake.rig.m, 'USB');
  assert.deepEqual(fake.sent.slice(-2), ['M USB 2400', 'f'], 'mode restored with its passband, then checked');
  assert.equal(sc.state.restore?.ok, true);
});

test('scanner: never retunes while the rig transmits or PTT cannot be read, and the hang is extended', async () => {
  const { log, rig } = setup();
  saveMemory(log, { name: 'A', freq: 146_520_000, mode: 'FM', group: 'g' });
  saveMemory(log, { name: 'B', freq: 147_000_000, mode: 'FM', group: 'g' });
  let busy = true;
  const fake = fakeRig((hz) => (hz === 146_520_000 && busy ? 10 : -50));
  const s = startScan(log, { rig: rig.id, groups: ['g'], threshold: -20, dwellMs: 150, hangS: 0.2 }, fake.link);
  await until(() => s.status === 'holding');
  // key up and the signal goes: the scan stays on A while PTT is down, well past the 0.2 s hang
  fake.rig.ptt = '1';
  busy = false;
  const n = fake.sent.length;
  await wait(900);
  assert.equal(s.status, 'holding', 'the hang is extended while transmitting');
  assert.equal(s.tx, true);
  assert.equal(fake.sent.slice(n).filter((c) => /^[FM] /.test(c)).length, 0, 'no F or M under PTT');
  // a PTT read that fails is treated the same
  fake.rig.ptt = null;
  await wait(500);
  assert.equal(fake.sent.slice(n).filter((c) => /^[FM] /.test(c)).length, 0, 'no F or M when PTT is unreadable');
  assert.match(s.note ?? '', /PTT cannot be read/);
  fake.rig.ptt = '0';
  await until(() => fake.sent.slice(n).some((c) => c === 'F 147000000'));
  assert.equal(s.tx, false);
  await currentScan(log)!.stop();
  assert.equal(fake.rig.f, 14_074_000);
});

test('scanner: an error still puts the rig back and frees it', async () => {
  const { log, rig } = setup();
  saveMemory(log, { name: 'A', freq: 146_520_000, mode: 'FM', group: 'g' });
  const fake = fakeRig(() => -50);
  let fail = false;
  const link = async () => {
    const l = await fake.link();
    return { command: async (cmd: string) => { if (fail && cmd === 'l STRENGTH') throw new RigctldError('the rig gave no signal strength'); return l.command(cmd); } };
  };
  const s = startScan(log, { rig: rig.id, groups: ['g'], dwellMs: 150 }, link);
  await wait(200);
  fail = true;
  await until(() => s.status === 'error');
  assert.equal(s.status, 'error');
  assert.equal(fake.rig.f, 14_074_000);
  assert.equal(fake.rig.m, 'USB');
  assert.equal(rigHolder(log, rig.id), undefined, 'the rig is free again');
});

test('scanner: available with a rigctld address, memories or not (a range scan needs none)', async () => {
  const { availability, scanner } = await import('../src/features/scanner.ts');
  const log = new Log(':memory:', stations);
  open.push(log);
  applySchemas(log);
  assert.deepEqual(availability(log), { available: false, rigs: 0, channels: 0, reason: 'No rig has a rigctld address yet.' });
  saveRig(log, { name: 'Manual rig', control: 'manual' });
  saveRig(log, { name: 'No address', control: 'rigctld', rigctld: '' });
  assert.equal(availability(log).rigs, 0);
  saveRig(log, { name: 'Pi rig', control: 'rigctld', rigctld: '127.0.0.1:4532' });
  assert.deepEqual(availability(log), { available: true, rigs: 1, channels: 0, reason: null });
  saveMemory(log, { name: 'Simplex', freq: 146_520_000, mode: 'FM', group: 'Local' });
  const a = availability(log);
  assert.equal(a.available, true);
  assert.equal(a.reason, null);
  const route = scanner.routes!.find((r) => r.path === '/api/scanner/available')!;
  assert.equal(((await route.handle({ log } as never)) as { available: boolean }).available, true);
});

test('scanner: channels outside the radio coverage are left out, and a channel the radio refuses is locked out, not the end of the scan', async () => {
  const { log, rig } = setup();
  saveRig(log, { coverage: '0.03-199.999, 400-470' }, rig.id);
  saveMemory(log, { name: 'Tower', freq: 118_700_000, mode: 'AM', group: 'air' });
  saveMemory(log, { name: 'Mil UHF', freq: 269_125_000, mode: 'AM', group: 'air' });
  saveMemory(log, { name: 'Refused', freq: 135_200_000, mode: 'AM', group: 'air' });
  const fake = fakeRig(() => -50);
  const inner = await fake.link();
  const link = async () => ({ command: async (cmd: string) => { if (cmd === 'F 135200000') throw new RigctldError('Invalid parameter', -1); return inner.command(cmd); } });
  const s = startScan(log, { rig: rig.id, groups: ['air'], dwellMs: 150 } as Record<string, unknown>, link);
  assert.deepEqual(s.channels.map((c) => c.name), ['Tower', 'Refused'], 'UHF military air is outside 0.03-199.999 and 400-470');
  assert.deepEqual(s.untunable, [{ name: 'Mil UHF', freq: 269_125_000, why: 'coverage' }]);
  await until(() => s.steps >= 2);
  assert.equal(s.status, 'scanning', 'a refused frequency does not stop the scan');
  assert.ok(s.lockouts.includes(135_200_000));
  assert.ok(s.untunable!.some((u) => u.name === 'Refused' && u.why === 'refused'));
  await currentScan(log)!.stop();
  saveRig(log, { coverage: '400-470' }, rig.id);
  assert.throws(() => startScan(log, { rig: rig.id, groups: ['air'] } as Record<string, unknown>, link), /does not receive any of those 3 channels/);
});

test('scanner: every channel refused ends the scan with the reason', async () => {
  const { log, rig } = setup();
  saveMemory(log, { name: 'A', freq: 118_700_000, mode: 'AM', group: 'air' });
  const inner = await fakeRig(() => -50).link();
  const link = async () => ({ command: async (cmd: string) => { if (cmd.startsWith('F ')) throw new RigctldError('Invalid parameter', -1); return inner.command(cmd); } });
  const s = startScan(log, { rig: rig.id, groups: ['air'], dwellMs: 150 } as Record<string, unknown>, link);
  await until(() => s.status === 'error');
  assert.equal(s.error, 'the radio would not tune any of these channels');
});
