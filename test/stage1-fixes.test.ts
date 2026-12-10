// Regressions fixed 2026-12-10: needed counts the live station only, edits drop what no longer fits, deletes can be undone.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { neededFor } from '../src/features/spots.ts';
import { awardScope } from '../src/extras.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const live = stations.find((s) => !s.archive)!, old = stations.find((s) => s.archive)!;
const fresh = () => new Log(':memory:', stations);
const qso = (call: string, grid: string, date: string, extra: Record<string, string> = {}) =>
  ({ CALL: call, QSO_DATE: date, TIME_ON: '120000', BAND: '20M', MODE: 'FT8', FREQ: '14.074', MY_GRIDSQUARE: grid, ...extra });
const oldDate = (old.to ?? old.from ?? '2015-06-01').replace(/-/g, '');

test('needed: an archived profile\'s contacts do not count as worked, a busted call neither', () => {
  const log = fresh();
  const a = log.addQso(qso('DL1ABC', old.grid, oldDate), 'test')!;
  assert.equal(log.qso(a.id)!.station, old.id);
  assert.equal(neededFor(log, 'DL2XYZ', '20M', 'FT8', null, true), 'entity');
  const b = log.addQso(qso('DL1ABC', live.grid, '20261201'), 'test')!;
  assert.ok(awardScope(stations).scope.dxcc.stations.includes(log.qso(b.id)!.station));
  assert.notEqual(neededFor(log, 'DL2XYZ', '20M', 'FT8', null, true), 'entity');
  log.markBusted(b.id);
  assert.equal(neededFor(log, 'DL2XYZ', '20M', 'FT8', null, true), 'entity');
});

test('edit: a new band drops the old frequency, a new call drops the old country', () => {
  const log = fresh();
  const a = log.addQso(qso('DL1ABC', live.grid, '20261201', { DXCC: '230', COUNTRY: 'Germany' }), 'test')!;
  log.editQso(a.id, { band: '40M' });
  let r = log.qso(a.id)!;
  assert.equal(r.freq, null); assert.equal(JSON.parse(r.fields).FREQ, undefined); assert.equal(JSON.parse(r.fields).DXCC, '230');
  log.editQso(a.id, { call: 'F1ABC' });
  r = log.qso(a.id)!;
  assert.equal(JSON.parse(r.fields).DXCC, undefined); assert.equal(JSON.parse(r.fields).COUNTRY, undefined);
});

test('delete: undo puts the whole record back, once', () => {
  const log = fresh();
  const a = log.addQso(qso('DL1ABC', live.grid, '20261201', { COMMENT: 'kept' }), 'test')!;
  const { undo } = log.deleteQso(a.id);
  assert.equal(log.qsos().length, 0);
  const id = log.restoreQso(undo!);
  assert.equal(JSON.parse(log.qso(id)!.fields).COMMENT, 'kept');
  assert.equal(log.qso(id)!.station, live.id);
  assert.throws(() => log.restoreQso(undo!), /already/);
});
