import test from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.js';
import { applySchemas } from '../src/features/index.js';
import { gridMap } from '../src/features/grids.js';
import { gridHave } from '../src/features/digital/awards.js';

test('grids: one square per 4 characters, by band, confirmed or not; the old station only when asked', () => {
  const base = { name: 'x', lat: 0, lon: 0, kind: 'fixed', dxcc: 291, callsign: 'N0CALL' };
  const stations = [{ ...base, id: 'home', grid: 'EN52aa' }, { ...base, id: 'old', grid: 'FN42aa', archive: true, to: '2025-01-01' }] as never;
  const log = new Log(':memory:', stations); applySchemas(log);
  const q = (CALL: string, BAND: string, GRIDSQUARE: string, date = '20261201', grid = 'EN52aa') => log.addQso({ CALL, QSO_DATE: date, TIME_ON: '120000', BAND, MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: grid, GRIDSQUARE }, 'test');
  q('K5ZZQ', '20M', 'EM12ab'); q('K5ZZR', '40M', 'EM12'); q('W8ZZD', '20M', 'EN82'); q('W9ZZD', '20M', '');
  q('F5ZZX', '20M', 'JN18', '20240101', 'FN42aa');
  const m = gridMap(log);
  assert.deepEqual(m.grids.map((g) => [g.grid, g.contacts.length]).sort(), [['EM12', 2], ['EN82', 1]]);
  assert.deepEqual([m.home, m.total, m.noGrid], ['EN52', 4, 1]);
  assert.ok(gridMap(log, 'all').grids.some((g) => g.grid === 'JN18'));
  assert.equal(gridHave(log, 'EM12', '20M')!.have, 'yes');
  assert.equal(gridHave(log, 'EN82', '40M')!.have, 'other-band');
  assert.equal(gridHave(log, 'JN18xx', '20M')!.have, 'no', 'the old station does not count');
  assert.equal(gridHave(log, null, '20M'), null);
});
