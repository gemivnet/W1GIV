import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { ensureRefColumns } from '../src/features/psk.ts';
import { gridToLatLon } from '../src/geo.ts';
import {
  clusterRange, compare, daily, dayStart, feedPower, importAllTxt, judge, listVariants, pairedChange, parsePeriod, pct, recordTx, scorecard, senderOf, stationDay, wordFor, type Cell,
} from '../src/features/perf.ts';

// Invented calls and grids throughout (the repository is public).
function setup() {
  const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: EM58aa\n    dxcc: 291\n');
  const log = new Log(':memory:', stations); applySchemas(log); ensureRefColumns(log);
  return { cfg: { stations } as unknown as Config, log };
}
const RXS = ['K1AA', 'K2BB', 'K3CC', 'K4DD', 'K5EE', 'K6FF'];
const GRIDS = ['FN42', 'FN20', 'EM79', 'EL96', 'EM12', 'DM79'];

/** One transmit hour per `hours`: our report and each neighbour's at the same receivers within a minute. */
function seedPsk(log: Log, t0: number, hours: number, band: number, mine: number, nbrs: [string, number][], power: { watts: number | null; fwd: number | null } = { watts: 100, fwd: 100 }, b = '40M') {
  const ins = log.db.prepare('INSERT INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, 7075000, ?, ?, ?, ?, ?)');
  const ref = log.db.prepare('INSERT INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
  for (let h = 0; h < hours; h++) {
    const at = t0 + h * 3600_000;
    recordTx(log, { start: at, end: at + 13_000, band: b, freq: 7075000, mode: 'FT8', msg: 'CQ N0CALL EM58', watts: power.watts, fwd: power.fwd, swr: 1, swrPeak: 1.1, alc: 0 });
    RXS.forEach((rx, i) => {
      const s = Math.floor(at / 1000) + 5;
      ins.run('N0CALL', rx, GRIDS[i]!, b, 'FT8', band + mine + (i % 2), s, '');
      nbrs.forEach(([call, off], j) => ref.run(s + 30 + j * 15, b, rx, GRIDS[i]!, call, 'EM58', band + off + (i % 2), 'FT8', 7075500));
    });
  }
}
const variant = (log: Log, name: string, eff: number, bands = '') => log.db.prepare("INSERT INTO perf_variants (station, name, details, effective, notes, bands, created_at) VALUES ('home', ?, '', ?, '', ?, '2026-01-01T00:00:00Z')").run(name, new Date(eff).toISOString(), bands);
const cell = (v: number, nbr: string, hour: number, far = 'K1AA'): Cell => ({ v, nbr, far, slot: hour * 6, hour, band: '40M', geo: null });

test('senderOf: the station sending, and its grid', () => {
  assert.deepEqual(senderOf('CQ K1ABC FN42'), { call: 'K1ABC', grid: 'FN42' });
  assert.deepEqual(senderOf('CQ DX K1ABC FN42'), { call: 'K1ABC', grid: 'FN42' });
  assert.deepEqual(senderOf('W9XYZ K1ABC -12'), { call: 'K1ABC', grid: null });
  assert.deepEqual(senderOf('W9XYZ K1ABC RR73'), { call: 'K1ABC', grid: null });
  assert.deepEqual(senderOf('K1ABC N0CALL R-05', 'N0CALL'), { call: null, grid: null }, 'our own transmissions are not decodes');
});

test('ALL.TXT backfill: Rx lines are decodes, Tx lines transmissions; a second import adds nothing', () => {
  const { log } = setup();
  const txt = ['260110_031230    14.074 Rx FT8     -7  0.1  924 K0AAA N0ZZZ EM12', '260110_031300    14.074 Tx FT8      0  0.0 1310 CQ N0CALL EM58', 'junk'].join('\r\n');
  assert.deepEqual(importAllTxt(log, txt, 'N0CALL'), { rx: 1, tx: 1 });
  assert.deepEqual(importAllTxt(log, txt, 'N0CALL'), { rx: 0, tx: 0 });
  const r = { ...(log.db.prepare('SELECT at, band, freq, call, grid, snr FROM perf_rx').get() as Record<string, unknown>) };
  assert.deepEqual(r, { at: Date.UTC(2026, 0, 10, 3, 12, 30), band: '20M', freq: 14074924, call: 'N0ZZZ', grid: 'EM12', snr: -7 });
});

test('variants: a timeline by effective date; the period of each runs to the next', () => {
  const { log } = setup();
  variant(log, 'Dipole, low', Date.UTC(2026, 0, 1)); variant(log, 'Dipole, flat top at 25 ft', Date.UTC(2026, 0, 20));
  const v = listVariants(log);
  assert.deepEqual(v.map((x) => [x.name, x.until]), [['Dipole, flat top at 25 ft', null], ['Dipole, low', '2026-01-20T00:00:00.000Z']]);
  const p = parsePeriod(log, `v:${v[1]!.id}`);
  assert.deepEqual([new Date(p.from).toISOString(), new Date(p.to).toISOString()], ['2026-01-01T00:00:00.000Z', '2026-01-20T00:00:00.000Z']);
  assert.throws(() => parsePeriod(log, 'x'), /a period is/);
});

test('power: measured forward power less the reflected part; the set power only without a reading', () => {
  assert.deepEqual(feedPower({ watts: 100, fwd: 10, swr: 3 }), { w: 7.5, measured: true }, 'SWR 3 reflects a quarter');
  assert.deepEqual(feedPower({ watts: 50, fwd: null, swr: null }), { w: 50, measured: false });
  assert.equal(feedPower({ watts: null, fwd: null, swr: null }), null);
});

test('judge: one neighbour or one slot is never a percentage, however many receivers', () => {
  const one = judge(Array.from({ length: 29 }, (_, i) => cell(-3, 'N9ONE', 0, `R${i}`)));
  assert.equal(one.ok, false); assert.equal(one.pct, null); assert.equal(one.word, null);
  assert.deepEqual([one.pairs, one.neighbours, one.hours, one.receivers], [29, ['N9ONE'], 1, 29]);
  assert.ok(one.needed !== null, 'and says how many more are needed');
  assert.equal(judge([cell(1, 'N1', 0)]).needed, 54, 'about 55 comparisons for a range of 2 dB either way at a 6 dB spread');
  const ok = judge(['N1', 'N2', 'N3'].flatMap((n, j) => [0, 1, 2].map((h) => cell(-3 + (j - 1), n, h))));
  assert.equal(ok.ok, true); assert.equal(ok.db, -3); assert.equal(ok.pct, 50);
  assert.equal(pct(0), 100); assert.equal(pct(3), 200); assert.equal(pct(null), null);
});

test('the cluster range is as wide as the neighbours disagree, not as narrow as the receivers count', () => {
  // three neighbours far apart, each heard by many receivers: an independent-cell bootstrap would look precise
  const cs = [['N1', -6], ['N2', 0], ['N3', 6]].flatMap(([n, v]) => [0, 1, 2].flatMap((h) => RXS.map((r) => cell(v as number, n as string, h, r))));
  const r = clusterRange(cs)!;
  assert.ok(r.lo <= -6 + 1e-9 && r.hi >= 6 - 1e-9, `range ${r.lo} to ${r.hi}`);
});

test('words: ahead or behind only clear of zero and at least 1 dB, else even or unclear', () => {
  assert.equal(wordFor(3, 1, 5), 'ahead');
  assert.equal(wordFor(0.6, 0.2, 1), 'even', 'clear of zero but under 1 dB');
  assert.equal(wordFor(-3, -6, 1), 'unclear', 'the range spans zero');
  assert.equal(wordFor(-2, -4, -1), 'behind');
});

test('paired change: per neighbour, so a new strong neighbour cannot pass for a worse antenna', () => {
  const a = ['N1', 'N2', 'N3'].flatMap((n) => [0, 1, 2].map((h) => cell(0, n, h)));
  const b = [...['N1', 'N2', 'N3'].flatMap((n) => [10, 11, 12].map((h) => cell(4, n, h))), ...[10, 11, 12].flatMap((h) => [cell(-8, 'N9BIG', h), cell(-8, 'N9BIG', h, 'K2BB'), cell(-8, 'N9BIG', h, 'K3CC'), cell(-8, 'N9BIG', h, 'K4DD')])];
  const c = pairedChange(a, b);
  assert.equal(c.change, 4); assert.equal(c.word, 'ahead'); assert.deepEqual(c.neighbours, ['N1', 'N2', 'N3']);
  assert.equal(pairedChange(a.slice(0, 3), b).lo, null, 'one neighbour in common: no range');
});

test('against the neighbours: a better antenna shows up when the band drops and the neighbour mix changes', () => {
  const { cfg, log } = setup();
  const t0 = Date.UTC(2026, 0, 8, 1), t1 = Date.UTC(2026, 0, 9, 1);
  seedPsk(log, t0, 4, -10, 0, [['W9NA', 0], ['W9NB', -2], ['W9NC', 1]]);
  seedPsk(log, t1, 4, -18, 4, [['W9NA', 0], ['W9NB', -2], ['W9NC', 1], ['W9BIG', 10]]);
  const A = { from: t0 - 60_000, to: t0 + 5 * 3600_000, label: 'A' }, B = { from: t1 - 60_000, to: t1 + 5 * 3600_000, label: 'B' };
  const c = compare(cfg, log, A, B, ['40M']).bands[0]!;
  assert.equal(c.change.psk.change, 4, 'per neighbour B is 4 dB better');
  assert.equal(c.change.psk.word, 'ahead');
  assert.equal(c.a.psk.db, 0); assert.deepEqual(c.b.psk.neighbours, ['W9BIG', 'W9NA', 'W9NB', 'W9NC']);
  const sb = scorecard(cfg, log, B);
  assert.equal(sb.source, 'psk'); assert.equal(sb.tx.ok, true); assert.equal(sb.wspr.pairs, 0);
  assert.equal(sb.distance[0]!.tx.pairs + sb.distance[1]!.tx.pairs + sb.unplaced.tx, sb.tx.pairs, 'every pair is near, far or unplaced');
  assert.equal(sb.sectors.reduce((n, x) => n + x.tx.pairs, 0) + sb.unplaced.tx, sb.tx.pairs, 'and in one direction');
  assert.equal(sb.power.measured, 24); assert.equal(sb.power.none, 0);
  // as antenna variants: the verdict against the one before is automatic
  variant(log, 'Dipole, low', A.from); variant(log, 'Dipole, flat top at 25 ft', B.from);
  const nv = listVariants(log).find((v) => v.name === 'Dipole, flat top at 25 ft')!;
  const sv = scorecard(cfg, log, parsePeriod(log, `v:${nv.id}`));
  assert.equal(sv.previous?.label, 'Dipole, low');
  assert.equal(sv.previous?.tx.change, 4); assert.equal(sv.previous?.tx.word, 'ahead'); assert.equal(sv.previous?.source, 'psk');
});

test('transmissions without any power reading are left out of the 100 W figure', () => {
  const { cfg, log } = setup();
  const t0 = Date.UTC(2026, 0, 8, 1);
  seedPsk(log, t0, 3, -10, 0, [['W9NA', 0], ['W9NB', 0], ['W9NC', 0]], { watts: null, fwd: null });
  const s = scorecard(cfg, log, { from: t0 - 60_000, to: t0 + 4 * 3600_000, label: 'x' });
  assert.equal(s.psk.pairs, 0); assert.equal(s.power.none, 18);
  const { log: l2 } = setup();
  seedPsk(l2, t0, 3, -10, 0, [['W9NA', 0], ['W9NB', 0], ['W9NC', 0]], { watts: 10, fwd: null });
  const s2 = scorecard(cfg, l2, { from: t0 - 60_000, to: t0 + 4 * 3600_000, label: 'x' });
  assert.equal(s2.psk.db, 10, '10 W set, shown as if 100 W'); assert.equal(s2.power.setOnly, 18);
});

test('transmit headline: WSPR when it has enough, never pooled with PSK', () => {
  const { cfg, log } = setup();
  const t0 = Date.UTC(2026, 0, 8, 1);
  seedPsk(log, t0, 3, -10, 5, [['W9NA', 0], ['W9NB', 0], ['W9NC', 0]]);
  const w = log.db.prepare('INSERT INTO perf_wspr (at, band, freq, rx_call, rx_grid, snr, dbm) VALUES (?, ?, 7040100, ?, ?, ?, 37)');
  const wr = log.db.prepare('INSERT INTO perf_wspr_ref (at, band, rx_call, rx_grid, ref_call, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, 37)');
  for (let h = 0; h < 3; h++) for (const [n, j] of [['W9WA', 0], ['W9WB', 1], ['W9WC', 2]] as const) {
    const at = t0 + h * 3600_000 + (j + 1) * 120_000;
    RXS.forEach((rx, i) => { w.run(at, '40M', rx, GRIDS[i]!, -20); wr.run(at, '40M', rx, GRIDS[i]!, n, -17); });
  }
  const s = scorecard(cfg, log, { from: t0 - 60_000, to: t0 + 4 * 3600_000, label: 'x' });
  assert.equal(s.source, 'wspr'); assert.equal(s.tx.db, -3); assert.equal(s.psk.db, 5);
  assert.equal(s.tx.pairs, s.wspr.pairs);
  const d = daily(cfg, log, '40M', 400).find((x) => x.tx.pairs > 0)!;
  assert.equal(d.source, 'wspr', 'the trend judges like the scorecard'); assert.equal(d.tx.db, -3);
  assert.equal(d.heardBy, RXS.length, 'a receiver on PSK and on WSPR counts once');
});

test('a variant for one band leaves the other bands to the variant before', () => {
  const { cfg, log } = setup();
  const t0 = Date.UTC(2026, 0, 8, 1);
  variant(log, 'Vertical', t0 - 86400_000); variant(log, 'Vertical, 40 m radials', t0 - 3600_000, '40M');
  seedPsk(log, t0, 3, -10, 0, [['W9NA', 0], ['W9NB', 0], ['W9NC', 0]], undefined, '20M');
  const vs = listVariants(log);
  const only40 = scorecard(cfg, log, parsePeriod(log, `v:${vs.find((v) => v.bands.length)!.id}`));
  assert.equal(only40.psk.pairs, 0); assert.deepEqual(only40.bands.map((b) => b.band), []);
  const all = scorecard(cfg, log, parsePeriod(log, `v:${vs.find((v) => !v.bands.length)!.id}`));
  assert.equal(all.psk.pairs, 54, 'the 20 m data still belongs to the all-band variant');
});

test('receive: same sender, same mode; decodes only from listening windows a neighbour query covered', () => {
  const { cfg, log } = setup();
  const t0 = Date.UTC(2026, 0, 8, 1); // on a 10-minute boundary
  const rx = log.db.prepare('INSERT INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, 0)');
  const ref = log.db.prepare('INSERT INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
  const cov = log.db.prepare("INSERT INTO psk_ref_cov (kind, band, via, from_s, to_s, rows, at) VALUES ('rx', '40M', '', ?, ?, 0, ?)");
  const senders = ['K0SA', 'K0SB', 'K0SC', 'K0SD'];
  for (let h = 0; h < 3; h++) {
    const base = t0 + h * 3600_000;
    cov.run(base / 1000 - 60, base / 1000 + 700, base / 1000 + 700);
    senders.forEach((s, i) => {
      rx.run(base + 15_000 * i, '40M', 7075000 + 300 * i, 'FT8', s, 'EM12', -10);
      ['W9RA', 'W9RB', 'W9RC'].forEach((n) => ref.run(base / 1000 + 15 * i, '40M', s, n, 'EM58', -12, 'FT8', 7075000 + 300 * i));
      ref.run(base / 1000 + 15 * i + 5, '40M', s, 'W9RD', 'EM58', 5, 'CW', 7025000); // another mode: never compared
    });
  }
  recordTx(log, { start: t0 + 2 * 3600_000 + 30_000, end: t0 + 2 * 3600_000 + 43_000, band: '20M', freq: 14074000, mode: 'FT8', msg: 'CQ N0CALL EM58', watts: 50, fwd: 50, swr: 1, swrPeak: 1, alc: 0 });
  const s = scorecard(cfg, log, { from: t0 - 60_000, to: t0 + 4 * 3600_000, label: 'x' }, ['40M']);
  assert.equal(s.rx.db, 2); assert.deepEqual(s.rx.neighbours, ['W9RA', 'W9RB', 'W9RC']);
  assert.deepEqual(s.rx.decodes, { pct: null, windows: 2 }, 'the window with a transmission is left out, and 2 is too few');
});

test('locators of 10 characters; a station day runs noon to noon', () => {
  const p = gridToLatLon('EM58aa00aa')!, q = gridToLatLon('EM58aa00')!;
  assert.ok(Math.abs(p.lat - q.lat) < 0.01 && Math.abs(p.lon - q.lon) < 0.01 && (p.lat !== q.lat || p.lon !== q.lon));
  const noon = dayStart('2026-01-10');
  assert.equal(stationDay(noon), '2026-01-10');
  assert.equal(stationDay(noon - 60_000), '2026-01-09', 'the morning still belongs to the evening before');
  assert.equal(dayStart('2026-01-11') - noon, 86400_000);
});
