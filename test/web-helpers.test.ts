// Pure helpers from the web client that decide behaviour (rig matching, tune requests).
import test from 'node:test';
import assert from 'node:assert/strict';
import { modeFamily, rigCanWork, spotTune } from '../web/src/api/rigs.ts';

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

test('toGrid: latitude and longitude to a 6 character locator', async () => {
  const { toGrid } = await import('../web/src/api/stations.ts');
  assert.equal(toGrid(51.4769, -0.0005), 'IO91xl'); // Greenwich
  assert.equal(toGrid(-33.8568, 151.2153), 'QF56od'); // Sydney Opera House
  assert.equal(toGrid(40.75, -74.0), 'FN30as');
});
