// Power on the log is what went out to that station; the setting and the meter follow each band's own maximum.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import { bandMaxPower, median, wattsText } from '../src/features/rigs/power.js';
import { txPowerUsed } from '../src/features/wsjtx.js';
import type { Log } from '../src/db.js';

test('band maximum: IC-7100 is 100 W on HF, 50 W on 2 m, 35 W on 70 cm; unknown models keep their own', () => {
  assert.equal(bandMaxPower('IC-7100', 100, 14_074_000), 100);
  assert.equal(bandMaxPower('IC-7100', 100, 144_174_000), 50);
  assert.equal(bandMaxPower('Icom IC-7100', 100, 432_174_000), 35);
  assert.equal(bandMaxPower('FT-991A', 100, 144_174_000), 100);
  assert.equal(bandMaxPower('IC-7100', null, 144_174_000), null);
});

test('TX power used: median of the transmissions sent to that call, else everything in the window', () => {
  const db = new DatabaseSync(':memory:');
  db.exec('CREATE TABLE perf_tx (start INTEGER, end INTEGER, band TEXT, freq INTEGER, mode TEXT, msg TEXT, watts REAL, fwd REAL, swr REAL, swr_peak REAL, alc REAL)');
  const add = (iso: string, msg: string, fwd: number) => db.prepare('INSERT INTO perf_tx (start, band, msg, fwd) VALUES (?, ?, ?, ?)').run(Date.parse(iso), '2M', msg, fwd);
  add('2026-12-09T22:52:30Z', 'CQ K1ABC FN42', 30);
  add('2026-12-09T22:53:00Z', 'K9XYZ K1ABC -25', 21.6);
  add('2026-12-09T22:54:00Z', 'K9XYZ K1ABC -25', 22.1);
  add('2026-12-09T22:55:00Z', 'K9XYZ K1ABC RR73', 21.6);
  const log = { db } as unknown as Log;
  const rec = { CALL: 'K9XYZ', QSO_DATE: '20261209', TIME_ON: '225400', TIME_OFF: '225500', BAND: '2m' };
  assert.equal(txPowerUsed(log, rec), 21.6);
  assert.equal(txPowerUsed(log, { ...rec, CALL: 'N0NE' }), 21.85, 'no transmission to that call: what was sent from 30 s before TIME_ON');
  assert.equal(txPowerUsed(log, { ...rec, BAND: '20m' }), null);
  assert.equal(median([3, 1, 2]), 2);
  assert.equal(wattsText(21.6), '22');
  assert.equal(wattsText(6.84), '6.8');
});
