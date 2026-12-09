// Pure helpers from the web client that decide behaviour (rig matching, tune requests).
import test from 'node:test';
import assert from 'node:assert/strict';
import { modeFamily, parseMhz, parseWatts, rigCanWork, spotTune, tuneSwr } from '../web/src/api/rigs.ts';
import { BANDS, bandTarget } from '../web/src/bandplan.ts';

test('rigs: which rig can work a spot', () => {
  const hf = { kind: 'transceiver' as const, bands: ['40m', '20m'], modes: ['SSB', 'CW'] };
  const vhf = { kind: 'transceiver' as const, bands: ['2m'], modes: ['FM'] };
  const rx = { kind: 'receiver' as const, bands: ['20m'], modes: ['SSB', 'CW'] };
  assert.equal(rigCanWork(hf, '20M', 'CW'), true);
  assert.equal(rigCanWork(hf, '20M', 'FT8'), true); // data over SSB
  assert.equal(rigCanWork(hf, '15M', 'CW'), false);
  assert.equal(rigCanWork(vhf, '2M', 'SSB'), false);
  assert.equal(rigCanWork(vhf, '2M', ''), true);
  assert.equal(rigCanWork(rx, '20M', 'CW'), false);
  assert.equal(modeFamily('PKTUSB'), 'DATA');
  assert.equal(modeFamily('LSB'), 'SSB');
});

test('rigs: a spot as a tune request', () => {
  assert.deepEqual(spotTune(7165, 'SSB'), { freq: 7_165_000, mode: 'LSB' });
  assert.deepEqual(spotTune(14205, 'SSB'), { freq: 14_205_000, mode: 'USB' });
  assert.deepEqual(spotTune(5357, 'SSB'), { freq: 5_357_000, mode: 'USB' });
  assert.deepEqual(spotTune(14074, 'FT8'), { freq: 14_074_000, mode: 'PKTUSB' });
  assert.deepEqual(spotTune(14025.5, 'CW'), { freq: 14_025_500, mode: 'CW' });
  assert.deepEqual(spotTune(146520, ''), { freq: 146_520_000, mode: undefined });
});

test('rigs: FT8 and FT4 spots go to the standard dial; 60 m channel spots to where the rules want the radio', () => {
  assert.deepEqual(spotTune(21075.4, 'FT8'), { freq: 21_074_000, mode: 'PKTUSB' }, 'the signal is above the dial');
  assert.deepEqual(spotTune(7048.3, 'FT4'), { freq: 7_047_500, mode: 'PKTUSB' });
  assert.deepEqual(spotTune(14081.2, 'FT4'), { freq: 14_080_000, mode: 'PKTUSB' });
  assert.deepEqual(spotTune(14090, 'FT8'), { freq: 14_090_000, mode: 'PKTUSB' }, 'far from any FT8 dial: as spotted');
  assert.deepEqual(spotTune(5332, 'SSB'), { freq: 5_330_500, mode: 'USB' }, 'spotted on the centre: the USB dial');
  assert.deepEqual(spotTune(5330.5, 'SSB'), { freq: 5_330_500, mode: 'USB' }, 'spotted on the dial');
  assert.deepEqual(spotTune(5332.1, 'CW'), { freq: 5_332_000, mode: 'CW' }, 'CW on the centre');
  assert.deepEqual(spotTune(5373, 'FT8'), { freq: 5_371_500, mode: 'PKTUSB' });
  assert.deepEqual(spotTune(5358.2, 'FT8'), { freq: 5_357_000, mode: 'PKTUSB' }, 'the segment: the FT8 dial');
});

test('rigs: frequencies and watts as people type them', () => {
  for (const t of ['14.074', '14,074', '14.074.000', '14074', '14074000', ' 14.074 MHz ']) assert.equal(parseMhz(t), 14.074, t);
  assert.equal(parseMhz('146.52'), 146.52);
  assert.equal(parseMhz('5.3305'), 5.3305);
  assert.equal(parseMhz('abc'), null);
  assert.equal(parseMhz('0'), null);
  assert.equal(parseWatts('9.1'), 9.1); assert.equal(parseWatts('9,1'), 9.1); assert.equal(parseWatts('50 W'), 50); assert.equal(parseWatts('lots'), null);
});

test('tune: an SWR with no RF out is no reading', () => {
  assert.equal(tuneSwr({ swr: 1, fwd: 0 }), null, 'the stored 80 m check: SWR 1.0 at 0 W');
  assert.equal(tuneSwr({ swr: 1.4, fwd: 9.8 }), 1.4);
  assert.equal(tuneSwr({ swr: 1.4, fwd: null }), 1.4, 'a rig without a watts meter');
  assert.equal(tuneSwr({ swr: null, fwd: 10 }), null);
});

test('band buttons keep the kind of operating and never land on a mode the band does not allow there', () => {
  const b = (l: string) => BANDS.find((x) => x.label === l)!;
  assert.deepEqual(bandTarget(b('20 m'), 'FM'), { mhz: 14.205, mode: 'USB' }, 'no FM on 20 m');
  assert.deepEqual(bandTarget(b('20 m'), 'DATA'), { mhz: 14.074, mode: 'DATA' }, 'data at the FT8 dial, not in the phone segment');
  assert.deepEqual(bandTarget(b('40'), 'USB'), { mhz: 7.2, mode: 'LSB' });
  assert.deepEqual(bandTarget(b('80'), 'CW'), { mhz: 3.53, mode: 'CW' });
  assert.deepEqual(bandTarget(b('30'), 'USB'), { mhz: 10.136, mode: 'DATA' }, 'no phone on 30 m');
  assert.deepEqual(bandTarget(b('2'), 'USB'), { mhz: 146.52, mode: 'FM' });
  assert.deepEqual(bandTarget(b('60'), 'LSB'), { mhz: 5.3305, mode: 'USB' }, '60 m: USB on the channel dial');
  assert.deepEqual(bandTarget(b('60'), 'CW'), { mhz: 5.332, mode: 'CW' }, 'CW on the channel centre');
  assert.deepEqual(bandTarget(b('60'), 'DATA'), { mhz: 5.357, mode: 'DATA' });
});

test('toGrid: latitude and longitude to a 6 character locator', async () => {
  const { toGrid } = await import('../web/src/api/stations.ts');
  assert.equal(toGrid(51.4769, -0.0005), 'IO91xl'); // Greenwich
  assert.equal(toGrid(-33.8568, 151.2153), 'QF56od'); // Sydney Opera House
  assert.equal(toGrid(40.75, -74.0), 'FN30as');
});
