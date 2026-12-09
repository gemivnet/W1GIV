import { test } from 'node:test';
import assert from 'node:assert/strict';
import { runTune, sweepFreqs } from '../src/features/tune.ts';

function fakeRig(o: { ptt?: string; fail?: string; freq?: number; swr?: string; fwd?: string; timeoutT1?: boolean; deadT0?: boolean } = {}) {
  const sent: string[] = [];
  let freq = o.freq ?? 7074000, mode = 'PKTUSB', ptt = o.ptt ?? '0', level = '0.150';
  const link = {
    command: async (cmd: string) => {
      sent.push(cmd);
      if (o.fail && cmd.startsWith(o.fail)) throw new Error('link lost');
      if (o.timeoutT1 && cmd === 'T 1') { ptt = '1'; throw new Error('timeout waiting for "T 1"'); } // keyed, reply lost
      if (o.deadT0 && cmd === 'T 0') throw new Error('timeout waiting for "T 0"');
      const [c, a, b] = cmd.split(' ');
      if (c === 'f') return { lines: [String(freq)], values: { Frequency: String(freq) } };
      if (c === 'm') return { lines: [mode, '3000'], values: { Mode: mode, Passband: '3000' } };
      if (c === 't') return { lines: [ptt], values: { PTT: ptt } };
      if (c === 'F') freq = Number(a);
      if (c === 'M') mode = a!;
      if (c === 'T') ptt = a!;
      if (c === 'L' && a === 'RFPOWER') level = b!;
      if (c === 'l' && a === 'RFPOWER') return { lines: [level], values: {} };
      if (c === 'l' && a === 'SWR') return { lines: [o.swr ?? '1.4'], values: {} };
      if (c === 'l' && a === 'RFPOWER_METER_WATTS') return { lines: [o.fwd ?? '9.8'], values: {} };
      if (c === 'l' && a === 'ALC') return { lines: ['0.1'], values: {} };
      return { lines: [], values: {} };
    },
  };
  return { link, sent, state: () => ({ freq, mode, ptt, level }) };
}
const fast = async () => {};

test('tune: carrier at the current frequency, meters read, everything put back and unkeyed', async () => {
  const r = fakeRig();
  const out = await runTune(r.link, { freqs: null, mode: 'RTTY', level: 0.1, seconds: 1 }, fast);
  assert.deepEqual(out.points.map((p) => [p.freq, p.swr, p.fwd]), [[7074000, 1.4, 9.8]]);
  assert.deepEqual(r.state(), { freq: 7074000, mode: 'PKTUSB', ptt: '0', level: '0.150' });
  assert.ok(r.sent.includes('M RTTY 0') && r.sent.includes('L RFPOWER 0.100'));
});

test('tune: a sweep visits each point; refuses while transmitting; unkeys when the link fails mid-way', async () => {
  const r = fakeRig();
  const out = await runTune(r.link, { freqs: sweepFreqs(7000000, 7300000, 4), mode: 'FM', level: 0.1, seconds: 1 }, fast);
  assert.deepEqual(out.points.map((p) => p.freq), [7000000, 7100000, 7200000, 7300000]);
  assert.equal(r.state().freq, 7074000);
  await assert.rejects(runTune(fakeRig({ ptt: '1' }).link, { freqs: null, mode: 'RTTY', level: 0.1, seconds: 1 }, fast), /transmitting/);
  const bad = fakeRig({ fail: 'l SWR' });
  await runTune(bad.link, { freqs: null, mode: 'RTTY', level: 0.1, seconds: 1 }, fast).catch(() => {});
  assert.equal(bad.state().ptt, '0', 'unkeyed');
});

test('tune: a key command whose reply is lost still gets unkeyed, and the radio is put back', async () => {
  const r = fakeRig({ timeoutT1: true });
  await assert.rejects(runTune(r.link, { freqs: null, mode: 'RTTY', level: 0.1, seconds: 1 }, fast), /timeout/);
  assert.ok(r.sent.includes('T 0'), 'unkeyed although T 1 timed out');
  assert.deepEqual(r.state(), { freq: 7074000, mode: 'PKTUSB', ptt: '0', level: '0.150' });
});

test('tune: when the carrier cannot be unkeyed, nothing is retuned and the power is not raised', async () => {
  const r = fakeRig({ deadT0: true });
  const out = await runTune(r.link, { freqs: null, mode: 'RTTY', level: 0.1, seconds: 1 }, fast);
  assert.ok(out.warnings.some((w) => /could not unkey/.test(w)) && out.warnings.some((w) => /may still be transmitting/.test(w)));
  assert.equal(r.state().level, '0.100', 'still the tune power, not the 0.150 it had');
  assert.equal(r.state().mode, 'RTTY');
});

test('tune: 60 m and band edges judged on the frequency the radio is really on', async () => {
  const seg = fakeRig({ freq: 5_357_000 });
  await assert.rejects(runTune(seg.link, { freqs: null, mode: 'RTTY', level: 0.1, seconds: 1, watts: 10 }, fast), /over the 60 m segment limit/);
  assert.ok(!seg.sent.some((c) => c.startsWith('T ') || c.startsWith('L ') || c.startsWith('M ')), 'nothing changed, nothing keyed');
  const ok = fakeRig({ freq: 5_357_000 });
  assert.equal((await runTune(ok.link, { freqs: null, mode: 'RTTY', level: 0.05, seconds: 1, watts: 5 }, fast)).points.length, 1);
  await assert.rejects(runTune(fakeRig({ freq: 5_332_000 }).link, { freqs: null, mode: 'AM', level: 0.05, seconds: 1, watts: 5 }, fast), /AM is not allowed/);
  await assert.rejects(runTune(fakeRig({ freq: 8_000_000 }).link, { freqs: null, mode: 'RTTY', level: 0.05, seconds: 1, watts: 5 }, fast), /outside the amateur bands/);
  await assert.rejects(runTune(fakeRig().link, { freqs: [8_000_000, 9_000_000], mode: 'RTTY', level: 0.05, seconds: 1, watts: 5 }, fast), /outside the amateur bands/);
});

test('tune: no SWR without RF out; a bad match stops the tune', async () => {
  const dead = await runTune(fakeRig({ swr: '1.0', fwd: '0' }).link, { freqs: null, mode: 'AM', level: 0.05, seconds: 1 }, fast);
  assert.equal(dead.points[0]!.swr, null, 'SWR 1.0 with 0 W out is no reading');
  assert.ok(dead.warnings.some((w) => /No RF out in AM/.test(w)));
  const bad = fakeRig({ swr: '4.2' });
  const out = await runTune(bad.link, { freqs: sweepFreqs(7_003_000, 7_297_000, 4), mode: 'RTTY', level: 0.1, seconds: 1 }, fast);
  assert.equal(out.points.length, 1, 'stopped at the first point');
  assert.ok(out.warnings.some((w) => /SWR 4.2 at 7.003 MHz: stopped/.test(w)));
  assert.equal(bad.state().ptt, '0');
});
