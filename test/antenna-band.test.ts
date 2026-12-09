// The antenna stamped on a QSO follows its band: an HF wire's QSOs keep it, 2 m goes to the 2 m vertical.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import { antennaForBand } from '../src/db.js';

test('antenna for band: own when it covers the band, the one other that does, or none', () => {
  const db = new DatabaseSync(':memory:');
  db.exec("CREATE TABLE rigs_antennas (id INTEGER PRIMARY KEY, name TEXT, bands TEXT, status TEXT, sort INTEGER)");
  const add = (name: string, bands: string[], status = 'up') => db.prepare('INSERT INTO rigs_antennas (name, bands, status, sort) VALUES (?, ?, ?, 0)').run(name, JSON.stringify(bands), status);
  add('HF wire', ['40m', '20m']);
  add('2 m vertical', ['2m']);
  assert.equal(antennaForBand(db, 'HF wire', '20M'), 'HF wire');
  assert.equal(antennaForBand(db, 'HF wire', '2M'), '2 m vertical');
  assert.equal(antennaForBand(db, 'HF wire', '6M'), null, 'nothing covers 6 m: no antenna rather than the wrong one');
  assert.equal(antennaForBand(db, 'Unknown', '2M'), 'Unknown', 'not in the inventory: kept');
  assert.equal(antennaForBand(db, 'HF wire', ''), 'HF wire');
  add('70 cm yagi', ['70cm'], 'down');
  assert.equal(antennaForBand(db, 'HF wire', '70CM'), null, 'a down antenna is not used');
});
