import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { compare, importAllTxt, listVariants, pairedDiff, parsePeriod, pct, recordTx, scorecard, senderOf, shift } from '../src/features/perf.ts';

function setup() {
  const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: EM58aa\n    dxcc: 291\n');
  const log = new Log(':memory:', stations); applySchemas(log);
  return { cfg: { stations } as unknown as Config, log };
}

test('senderOf: the station sending, and its grid', () => {
  assert.deepEqual(senderOf('CQ K1ABC FN42'), { call: 'K1ABC', grid: 'FN42' });
  assert.deepEqual(senderOf('CQ DX K1ABC FN42'), { call: 'K1ABC', grid: 'FN42' });
  assert.deepEqual(senderOf('W9XYZ K1ABC -12'), { call: 'K1ABC', grid: null });
  assert.deepEqual(senderOf('W9XYZ K1ABC RR73'), { call: 'K1ABC', grid: null });
  assert.deepEqual(senderOf('K1ABC N0CALL R-05', 'N0CALL'), { call: null, grid: null }, 'our own transmissions are not decodes');
});

test('ALL.TXT backfill: Rx lines are decodes, Tx lines transmissions; a second import adds nothing', () => {
  const { log } = setup();
  const txt = ['261209_061630    14.074 Rx FT8     -7  0.1  924 XQ3SK K9ATX EN53', '261209_061300    14.074 Tx FT8      0  0.0 1310 CQ N0CALL EM58', 'junk'].join('\r\n');
  assert.deepEqual(importAllTxt(log, txt, 'N0CALL'), { rx: 1, tx: 1 });
  assert.deepEqual(importAllTxt(log, txt, 'N0CALL'), { rx: 0, tx: 0 });
  const r = { ...(log.db.prepare('SELECT at, band, freq, call, grid, snr FROM perf_rx').get() as Record<string, unknown>) };
  assert.deepEqual(r, { at: Date.UTC(2026, 11, 9, 6, 16, 30), band: '20M', freq: 14074924, call: 'K9ATX', grid: 'EN53', snr: -7 });
});

test('variants: a timeline by effective date; the period of each runs to the next', () => {
  const { log } = setup();
  const add = (name: string, eff: string) => log.db.prepare("INSERT INTO perf_variants (station, name, effective, created_at) VALUES ('home', ?, ?, '')").run(name, eff);
  add('Inverted V, apex low', '2026-12-01T00:00:00.000Z'); add('Flat top at 30 ft', '2026-12-20T00:00:00.000Z');
  const v = listVariants(log);
  assert.deepEqual(v.map((x) => [x.name, x.until]), [['Flat top at 30 ft', null], ['Inverted V, apex low', '2026-12-20T00:00:00.000Z']]);
  const p = parsePeriod(log, `v:${v[1]!.id}`);
  assert.deepEqual([new Date(p.from).toISOString(), new Date(p.to).toISOString()], ['2026-12-01T00:00:00.000Z', '2026-12-20T00:00:00.000Z']);
  assert.throws(() => parsePeriod(log, 'x'), /a period is/);
});

test('pairedDiff and shift: medians with a 95% range', () => {
  const d = pairedDiff([1, 2, 3, 4, 5, 6, 7]);
  assert.equal(d.median, 4);
  assert.ok(d.lo! <= 4 && d.hi! >= 4 && d.lo! >= 1 && d.hi! <= 7);
  assert.equal(pairedDiff([2, 3]).lo, null, 'too few for a range');
  const s = shift([0, 0, 1, -1, 0, 0], [4, 4, 5, 3, 4, 4]);
  assert.equal(s.change, 4);
});

test('against the neighbours: a better antenna shows up even when the band gets worse', () => {
  const { cfg, log } = setup();
  const t0 = Date.UTC(2026, 11, 8, 2), t1 = Date.UTC(2026, 11, 9, 2); // two evenings
  const rxs = ['K1AA', 'K2BB', 'K3CC', 'K4DD', 'K5EE', 'K6FF'];
  const grids = ['FN42', 'FN20', 'EM79', 'EL96', 'EM12', 'DM79'];
  const ins = log.db.prepare('INSERT INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, 7075000, ?, ?, ?, ?, ?)');
  const ref = log.db.prepare('INSERT INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr) VALUES (?, ?, ?, ?, ?, ?, ?)');
  const day = (t: number, band: number, mine: number) => {
    for (let k = 0; k < 6; k++) {
      const at = t + k * 600_000;
      recordTx(log, { start: at, end: at + 13_000, band: '40M', freq: 7075000, mode: 'FT8', msg: 'CQ N0CALL EM58', watts: 100, fwd: 95, swr: 1.4, swrPeak: 1.5, alc: 0 });
      rxs.forEach((rx, i) => {
        const s = Math.floor(at / 1000) + 5;
        ins.run('N0CALL', rx, grids[i]!, '40M', 'FT8', band + mine + (i % 2), s, '');
        ref.run(s + 30, '40M', rx, grids[i]!, 'W9NBR', 'EM58', band + (i % 2));
        ref.run(s + 45, '40M', rx, grids[i]!, 'W9OTH', 'EM58', band - 2 + (i % 2));
      });
    }
  };
  day(t0, -10, 0);   // night A: good band, our antenna level with the neighbour W9NBR
  day(t1, -18, 4);   // night B: band 8 dB worse, our antenna 4 dB better than before
  const A = { from: t0 - 60_000, to: t0 + 3600_000, label: 'A' }, B = { from: t1 - 60_000, to: t1 + 3600_000, label: 'B' };
  const c = compare(cfg, log, A, B, ['40M']).bands[0]!;
  assert.equal(c.a.psk.medianSnr100W! - c.b.psk.medianSnr100W!, 4.5 - 0.5, 'raw numbers say B was worse (the band dropped)');
  assert.equal(c.change.tx.change, 4, 'against the neighbours B is 4 dB better');
  assert.ok(c.change.tx.lo !== null && c.change.tx.lo > 0, 'and the range excludes zero');
  assert.equal(c.a.bench.tx.neighbours, 2);
  assert.equal(c.b.bench.tx.reach, null, 'no transmit reach: neighbour reports only come from receivers that heard us');
  assert.ok(c.b.bench.tx.sectors.some((s) => s.pairs > 0));
  // the scorecard: night A is 1 dB ahead of the neighbours (126%), night B 5 dB ahead (316%), whatever the band did
  const sa = scorecard(cfg, log, A), sb = scorecard(cfg, log, B);
  assert.equal(sa.tx.db, 1); assert.equal(sa.tx.pct, 126);
  assert.equal(sb.tx.db, 5); assert.equal(sb.tx.pct, 316);
  assert.equal(sb.bands[0]!.band, '40M');
  assert.equal(sb.sectors.reduce((n, x) => n + x.tx.pairs, 0), sb.tx.pairs, 'every pair has a direction');
  assert.equal(sb.rx.pct, null, 'nothing received in the test');
  assert.equal(sb.distance[0]!.tx.pairs + sb.distance[1]!.tx.pairs, sb.tx.pairs, 'every pair is near or far');
  assert.ok(sb.distance[0]!.tx.pairs > 0 && sb.distance[1]!.tx.pairs > 0, 'the test receivers span both');
  // B as an antenna variant after A: the change is judged automatically
  log.db.prepare("INSERT INTO perf_variants (station, name, details, effective, notes, bands, created_at) VALUES ('', 'old', '', ?, '', '[]', '2026-12-01T00:00:00Z')").run(new Date(A.from).toISOString());
  log.db.prepare("INSERT INTO perf_variants (station, name, details, effective, notes, bands, created_at) VALUES ('', 'new', '', ?, '', '[]', '2026-12-01T00:00:00Z')").run(new Date(B.from).toISOString());
  const nv = listVariants(log).find((v) => v.name === 'new')!;
  const sv = scorecard(cfg, log, { ...B, to: B.to, variant: nv.id });
  assert.equal(sv.previous?.label, 'old');
  assert.equal(sv.previous?.tx.change, 4, 'the new antenna is 4 dB better against the neighbours');
});

test('pct: share of the neighbours\' signal power', () => {
  assert.equal(pct(0), 100); assert.equal(pct(-3), 50); assert.equal(pct(3), 200); assert.equal(pct(-10), 10); assert.equal(pct(null), null);
});
