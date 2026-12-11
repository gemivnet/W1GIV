// The power to try (src/features/digital/power.ts).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { suggestPower } from '../src/features/digital/power.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const now = Date.parse('2026-12-10T12:00:00Z'), t0 = now - 600_000;
function run(snrs: number[], o: { watts?: number; sentAt?: number; band?: string; target?: string; noMore?: boolean; old?: boolean; ran?: number } = {}) {
  const log = new Log(':memory:', stations); applySchemas(log);
  const band = o.band ?? '40M', at = o.old ? now - 3 * 3600_000 : t0;
  log.db.prepare('INSERT INTO perf_tx (start, end, band, freq, mode, msg, watts) VALUES (?, ?, ?, ?, ?, ?, ?)').run(at, at + 12_600, band, 7_075_000, 'FT8', 'CQ', o.sentAt ?? 30);
  if (o.ran) log.db.prepare('INSERT INTO perf_tx (start, end, band, freq, mode, msg, watts, fwd, swr) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)').run(at - 86400_000, at, band, 7_075_000, 'FT8', 'CQ', o.ran, o.ran, 1.2);
  snrs.forEach((s, i) => log.db.prepare('INSERT INTO psk_reports (call, rx_call, freq, band, snr, at) VALUES (?, ?, ?, ?, ?, ?)').run('N0CALL', `K${i}ZZ`, 7_075_000, band, s, at / 1000));
  return suggestPower(log, { me: 'N0CALL', band, watts: o.watts ?? 30, target: o.target, noMore: o.noMore, now });
}
const many = (n: number, v: number) => Array<number>(n).fill(v);

test('power: more when stations barely copy us, never past the limit of the band', () => {
  const weak = [...many(6, -19), ...many(6, -5)];
  assert.equal(run(weak)?.watts, 50);
  assert.match(run(weak)!.why, /50% of the 12 stations hearing you on 40m barely copy you/);
  assert.equal(run(weak, { noMore: true }), null, 'not into a mismatch');
  assert.equal(run(weak, { watts: 50, sentAt: 50 }), null, 'at the limit');
  assert.equal(run(weak, { watts: 100, sentAt: 100 }), null);
  assert.equal(run(weak, { band: '80M' }), null, '30 W there');
  assert.equal(run(weak, { watts: 50, sentAt: 50, ran: 100 })?.watts, 75, 'more only where more has been run');
  assert.deepEqual(['60M', '2M', ''].map((band) => run(weak, { band })), [null, null, null]);
});
test('power: the station being called comes first, when it has reported us', () => {
  const r = run([-17, ...many(3, 0)], { target: 'k0zz', watts: 15, sentAt: 15 });
  assert.equal(r?.watts, 50, '15 to 50 W is 4.4 dB here: -17 becomes about -13');
  assert.match(r!.why, /hears you weakly, about -17 dB at 15 W\. 50 W would be about -13 dB/);
  assert.equal(run([0, ...many(3, 0)], { target: 'K0ZZ' }), null);
});
test('power: less only when it would hardly be missed, and nothing without enough evidence', () => {
  const r = run(many(12, 3), { watts: 80, sentAt: 80 });
  assert.equal(r?.watts, 10);
  assert.equal(run([...many(8, 3), ...many(4, -17)], { watts: 80, sentAt: 80 }), null, 'some would be lost');
  assert.equal(run([-12, ...many(12, 3)], { watts: 80, sentAt: 80, target: 'K0ZZ' }), null, 'not while calling one that is weak');
  assert.equal(run(many(5, -20)), null, 'too few');
  assert.equal(run(many(12, -20), { old: true }), null, 'too old');
  assert.equal(run(many(12, -12), { watts: 5, sentAt: 50 })?.watts, 10, 'a report counts at the power it was made with');
});
