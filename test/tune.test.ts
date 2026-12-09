import { test } from 'node:test';
import assert from 'node:assert/strict';
import { runTune, sweepFreqs } from '../src/features/tune.ts';

function fakeRig(o: { ptt?: string; fail?: string } = {}) {
  const sent: string[] = [];
  let freq = 7074000, mode = 'PKTUSB', ptt = o.ptt ?? '0', level = '0.150';
  const link = {
    command: async (cmd: string) => {
      sent.push(cmd);
      if (o.fail && cmd.startsWith(o.fail)) throw new Error('link lost');
      const [c, a, b] = cmd.split(' ');
      if (c === 'f') return { lines: [String(freq)], values: { Frequency: String(freq) } };
      if (c === 'm') return { lines: [mode, '3000'], values: { Mode: mode, Passband: '3000' } };
      if (c === 't') return { lines: [ptt], values: { PTT: ptt } };
      if (c === 'F') freq = Number(a);
      if (c === 'M') mode = a!;
      if (c === 'T') ptt = a!;
      if (c === 'L' && a === 'RFPOWER') level = b!;
      if (c === 'l' && a === 'RFPOWER') return { lines: [level], values: {} };
      if (c === 'l' && a === 'SWR') return { lines: ['1.4'], values: {} };
      if (c === 'l' && a === 'RFPOWER_METER_WATTS') return { lines: ['9.8'], values: {} };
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
