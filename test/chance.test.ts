// The chance of an answer (src/features/digital/chance.ts): what it learns from, and that it never looks ahead.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { recordMessage, flush, read } from '../src/features/digital/messages.ts';
import { callers, chanceOf, fit, history, learn, record, type Facts } from '../src/features/digital/chance.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const ME = stations.find((s) => !s.archive)!.callsign;
const setup = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const tx = (log: Log, start: number, msg: string, fwd: number | null = 30, len = 12_600) => log.db.prepare('INSERT INTO perf_tx (start, end, band, freq, mode, msg, fwd, swr) VALUES (?, ?, ?, ?, ?, ?, ?, ?)').run(start, start + len, '20M', 14_075_000, 'FT8', msg, fwd, 1);
const rx = (log: Log, at: number, call: string, snr: number) => log.db.prepare('INSERT INTO perf_rx (at, band, freq, mode, call, snr) VALUES (?, ?, ?, ?, ?, ?)').run(at, '20M', 14_075_000, 'FT8', call, snr);
const f = (o: Partial<Facts> = {}): Facts => ({ snr: -12, heard: false, heardSnr: null, recent: { n: 0, answered: 0 }, missed: 0, others: 0, ...o });
const all = (log: Log) => log.db.prepare('SELECT call, x, p, ans FROM digital_chances ORDER BY id').all() as { call: string; x: string; p: number; ans: number }[];

test('chance: each fact moves it the way it should, and it stays within 5 to 80%', () => {
  const log = setup(), pct = (o: Partial<Facts>) => chanceOf(log, f(o)).pct, base = pct({});
  assert.ok(pct({ snr: 0 }) > base && pct({ snr: -23 }) < base, 'their signal');
  assert.ok(pct({ heard: true, heardSnr: -12 }) > base, 'they heard us');
  assert.ok(pct({ recent: { n: 10, answered: 8 } }) > base && pct({ recent: { n: 10, answered: 0 } }) < base, 'how calls are going');
  assert.ok(pct({ missed: 2 }) < base); assert.ok(pct({ others: 4 }) < base);
  for (const o of [{ snr: 30, heard: true, heardSnr: 20, recent: { n: 10, answered: 10 } }, { snr: -30, missed: 9, others: 50, recent: { n: 10, answered: 0 } }]) { const p = pct(o); assert.ok(p >= 5 && p <= 80 && p % 5 === 0, String(p)); }
  assert.match(chanceOf(log, f({ heard: true, heardSnr: -9, missed: 1 })).why, /a rough guess so far\. You copy them fairly \(-12 dB\)\. They heard you in the last hour \(-9 dB\)\. You called them once today/);
});

test('chance: it follows his own calls once there are enough of them', () => {
  // the opposite of the starting guess: weak stations answer, strong ones do not
  const rows = Array.from({ length: 300 }, (_, i) => ({ f: f({ snr: i % 2 ? 0 : -22 }), ans: i % 2 === 0 }));
  const w = fit(rows);
  assert.ok(w[1]! < 0); assert.ok(fit([])[1]! > 0);
});

test('chance: learns a call once it is over, from what was known when it began', () => {
  const log = setup(), now = Date.now(), t = now - 3600_000;
  rx(log, t - 20_000, 'K9ZZA', -5); rx(log, t + 30_000, 'K9ZZA', 9);
  tx(log, t, `K9ZZA ${ME} EN52`); tx(log, t + 30_000, `K9ZZA ${ME} R-05`); tx(log, t + 60_000, `K9ZZA ${ME} 73`);
  tx(log, t + 300_000, `W8ZZD ${ME} EN52`);
  tx(log, t + 600_000, `W8ZZD ${ME} EN52`, 0); // no power: no evidence
  tx(log, t + 900_000, `G4ZZF ${ME} -10`); // they called us
  tx(log, t + 1200_000, `W8ZZD ${ME} EN52`); // called again
  tx(log, now - 30_000, `N0ZZQ ${ME} EN52`); // still on
  learn(log, ME, now); learn(log, ME, now);
  const r = all(log);
  assert.deepEqual(r.map((x) => [x.call, x.ans]), [['K9ZZA', 1], ['W8ZZD', 0], ['W8ZZD', 0]]);
  const x = r.map((y) => JSON.parse(y.x) as Facts);
  assert.equal(x[0]!.snr, -5, 'not what was heard later');
  assert.deepEqual(x.map((y) => [y.recent.n, y.recent.answered, y.missed]), [[0, 0, 0], [1, 1, 0], [1, 1, 1]]);
  assert.equal(history(log, '40M', now).missed('W8ZZD'), 0);
  learn(log, ME, now + 600_000); assert.equal(all(log).length, 4);
});

test('chance: how all earlier calls on the band went counts', () => {
  const log = setup(), pct = (n: number, answered: number) => chanceOf(log, f({ band: { n, answered } })).pct;
  assert.ok(pct(100, 23) < pct(0, 0) && pct(0, 0) < pct(100, 60));
  assert.match(chanceOf(log, f({ band: { n: 99, answered: 23 } })).why, /23 of all your 99 calls on this band did/);
  for (const [i, c, ans] of [[1, 'K9ZZA', 1], [2, 'K9ZZB', 0], [3, 'K9ZZB', 1]] as const) log.db.prepare('INSERT INTO digital_chances VALUES (?, ?, ?, ?, ?, ?, ?)').run(i, i, c, '20M', JSON.stringify(f()), 0.5, ans);
  assert.deepEqual(history(log, '20M', 10).band('K9ZZB'), { n: 1, answered: 1 }, 'not its own calls');
  assert.deepEqual(history(log, '20M', 2).band('W8ZZD'), { n: 1, answered: 1 }, 'never what came later');
});

test('chance: counts the others calling a station, not its own contact nor us', () => {
  const log = setup(), now = Date.now();
  for (const m of ['K9ZZA W8ZZD EN82', 'K9ZZA N0ZZQ EN10', 'K9ZZA W1ZZK -10', `K9ZZA ${ME} EN52`]) recordMessage(log, { at: now - 15_000, band: '20M', dial: 14_074_000, df: 900, mode: 'FT8', snr: -9, message: m, call: read(m).from });
  recordMessage(log, { at: now - 300_000, band: '20M', dial: 14_074_000, df: 900, mode: 'FT8', snr: -9, message: 'K9ZZA W5ZZC EM10', call: 'W5ZZC' });
  flush(log);
  assert.equal(callers(log, '20M', ME, now).get('K9ZZA')!.size, 2);
});

test('chance: says how right it was only when there is enough', () => {
  const log = setup(); assert.equal(record(log), null);
  for (let i = 0; i < 40; i++) log.db.prepare('INSERT INTO digital_chances VALUES (?, ?, ?, ?, ?, ?, ?)').run(i + 1, i + 1, 'K9ZZA', '20M', JSON.stringify(f()), i % 2 ? 0.6 : 0.1, i % 4 === 1 ? 1 : 0);
  assert.match(record(log)!, /10 of 20 answered at 50% or more, 0 of 20 under 25%/);
});
