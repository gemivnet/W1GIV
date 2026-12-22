// Contract test support: fills an empty log with invented performance, PSK Reporter and heard data.
//
//   tsx rust/crates/server/tests/support/perf-seed.ts <log.sqlite> [decodes]
//
// Everything is invented (N0CALL and made-up calls, grids picked from a list). Never run on a real log.

import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const { Log } = await import(join(root, 'src/db.ts'));
const { parseStations } = await import(join(root, 'src/config.ts'));
const { readFileSync } = await import('node:fs');
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));
const { ensureRefColumns } = await import(join(root, 'src/features/psk.ts'));
const { writeAdif } = await import(join(root, 'src/adif.ts'));
const { importAdifText } = await import(join(root, 'src/importer.ts'));

const stations = parseStations(readFileSync(join(root, 'test/fixtures/stations.yaml'), 'utf8'));
const log = new Log(resolve(process.argv[2]!), stations);
applySchemas(log);
ensureRefColumns(log);
const db = log.db;

let seed = 7;
const rnd = () => ((seed = (seed * 48271) % 2147483647) / 2147483647);
const int = (n: number) => Math.floor(rnd() * n);
const any = <T,>(xs: T[]) => xs[int(xs.length)]!;
const HOUR = 3600_000, DAY = 24 * HOUR;
const now = Math.floor(Date.now() / HOUR) * HOUR;
// near and far, every direction from DM79, plus the US, Canada and odd shapes
const GRIDS = ['DM79', 'DN70', 'EM29', 'DM65', 'CN87', 'DM04', 'EN34', 'EM12', 'FN42', 'FN20', 'EL96', 'EN82', 'FN03', 'DO33', 'CN89', 'BP51', 'BL11', 'IO91', 'JO31', 'JN58', 'PM95', 'QF56', 'GG66', 'RF70', 'KP20', 'FK68', 'EK09', 'dn70ka', 'DM79ab', '', 'ZZ99', 'AA00'];
const L = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';
const PFX = ['K', 'W', 'N', 'KD', 'KL7', 'KH6', 'VE3', 'VE7', 'VY2', 'VO1', 'G', 'DL', 'JA', 'VK', 'PY', 'ZL', 'KP4'];
const call = () => { const p = any(PFX); return `${p}${/\d$/.test(p) ? '' : int(10)}${any([...L])}${any([...L])}`; };
const far = Array.from({ length: 70 }, () => ({ call: call(), grid: any(GRIDS) }));
far.push({ call: 'VE3/K1ABC', grid: '' }, { call: 'K1ABC/P', grid: 'FN42' }, { call: '<K9XYZ>', grid: 'EN52' }, { call: 'AB', grid: 'EN52' }, { call: 'G4ABC/MM', grid: 'IN59' });
const nbrs = Array.from({ length: 11 }, (_, i) => `N${i % 10}NB${L[i]}`);
const BANDS = ['20M', '40M', '6M'];
const DIAL: Record<string, number> = { '20M': 14_074_000, '40M': 7_074_000, '6M': 50_313_000, '15M': 21_074_000 };

const rx = db.prepare('INSERT OR IGNORE INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
const tx = db.prepare('INSERT OR IGNORE INTO perf_tx (start, end, band, freq, mode, msg, watts, fwd, swr, swr_peak, alc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)');
const rep = db.prepare('INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const rtx = db.prepare('INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const rrx = db.prepare('INSERT OR IGNORE INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
const wspr = db.prepare('INSERT OR IGNORE INTO perf_wspr (at, band, freq, rx_call, rx_grid, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, ?)');
const wref = db.prepare('INSERT OR IGNORE INTO perf_wspr_ref (at, band, rx_call, rx_grid, ref_call, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, ?)');
const rbn = db.prepare('INSERT OR IGNORE INTO perf_rbn (at, skimmer, freq, band, mode, snr, wpm) VALUES (?, ?, ?, ?, ?, ?, ?)');
const sun = db.prepare('INSERT OR IGNORE INTO perf_solar (at, sfi, a, k, ssn, xray) VALUES (?, ?, ?, ?, ?, ?)');
const tune = db.prepare('INSERT OR IGNORE INTO perf_tune (at, band, mode, watts, points) VALUES (?, ?, ?, ?, ?)');

const DECODES = Number(process.argv[3] ?? 9000);
db.exec('BEGIN');
// sessions over the last 24 days, three hours each, one band at a time
for (let s = 0; s < 40; s++) {
  const band = BANDS[s % 7 === 6 ? 2 : s % 2]!;
  const from = now - DAY * (24 - s * 0.6) + int(20) * HOUR;
  if (from > now - 3 * HOUR) continue;
  const mode = s % 5 === 4 ? 'FT4' : 'FT8';
  const dial = DIAL[band]!;
  for (let slot = 0; slot < 36; slot++) {
    const at = from + slot * 5 * 60_000;
    const watts = s % 4 === 0 ? 50 : 100;
    const fwd = s % 6 === 5 ? null : watts * (0.7 + rnd() * 0.3);
    const swr = s % 9 === 8 ? null : 1 + rnd() * 1.4;
    if (slot % 9 !== 8) tx.run(at, at + 12_640, band, dial + int(2500), mode, 'CQ N0CALL DM79', s % 6 === 5 && s % 12 === 11 ? null : watts, fwd, swr, swr === null ? null : swr + rnd() * 0.3, rnd() < 0.5 ? null : rnd() * 40);
    const sec = Math.floor(at / 1000);
    for (let i = 0; i < 4; i++) {
      const h = any(far);
      const snr = i === 3 && slot % 11 === 0 ? null : -int(22) - (s > 20 ? -3 : 0);
      rep.run('N0CALL', h.call, h.grid, dial + int(2500), band.toLowerCase(), i === 2 ? '' : mode, snr, sec + int(280) - 100, '291');
      for (let n = 0; n < 4; n++) {
        const nb = any(nbrs);
        rtx.run(sec + int(400) - 160, band, h.call, h.grid, nb, 'DM79aa', -int(22), rnd() < 0.2 ? null : rnd() < 0.1 ? 'FT4' : mode, dial);
      }
      wspr.run(sec - (sec % 120) * 1, band, dial + int(200), h.call, h.grid, -int(25), 37);
      for (let n = 0; n < 2; n++) wref.run((sec - (sec % 120)) * 1000, band, h.call, h.grid, any(nbrs), -int(25), 23 + 7 * int(3));
    }
    db.prepare('UPDATE perf_wspr SET at = at * 1000 WHERE at < 100000000000').run();
    if (slot % 3 === 0) rbn.run(at + int(60_000), any(far).call, dial / 1000, band, 'CW', rnd() < 0.2 ? null : int(30), 22);
  }
  tune.run(from, band, mode, 10, JSON.stringify([{ freq: dial, swr: 1.3, fwd: 9 }, { freq: dial + 1000, swr: null }, { freq: dial + 2000.5 }]));
}
// what we decoded, and what the neighbor receivers heard of the same senders
for (let i = 0; i < DECODES; i++) {
  const s = int(40), band = BANDS[s % 7 === 6 ? 2 : s % 2]!;
  const from = now - DAY * (24 - s * 0.6);
  const at = Math.floor((from + int(20 * HOUR)) / 15_000) * 15_000;
  if (at > now) continue;
  const h = any(far), f = DIAL[band]! + int(2500), mode = s % 5 === 4 ? 'FT4' : 'FT8';
  rx.run(at, band, f, mode, h.call, rnd() < 0.3 ? '' : h.grid.toUpperCase(), -int(24), rnd() - 0.5);
  for (let n = 0; n < 2; n++) if (rnd() < 0.6) rrx.run(Math.floor(at / 1000) + int(80) - 40, band, h.call, any(nbrs), 'DM79aa', -int(24), rnd() < 0.2 ? null : mode, f);
}
for (let h = 0; h < 26 * 24; h += 1) if (h % 7) sun.run(now - h * HOUR, 90 + int(100), int(30), rnd() < 0.05 ? null : int(7), int(150), 'B1.0');
// bands that sit exactly on, and one short of, what a figure needs (6 neighbors, 3 hours, 20 pairs), in two periods
for (const [band, dial, neighbors, hours, pairs] of [['10M', 28_074_000, 6, 3, 20], ['12M', 24_915_000, 5, 3, 20], ['15M', 21_074_000, 6, 2, 20], ['17M', 18_100_000, 6, 3, 19]] as const) {
  for (const ago of [16, 4]) {
    for (let i = 0; i < pairs; i++) {
      // one pair: one far station, one neighbor, one ten minutes
      const at = now - ago * DAY + (i % hours) * HOUR + Math.floor(i / hours) * 6 * 60_000;
      const sender = `K${i % 10}EDG`, nb = nbrs[i % neighbors]!, sec = at / 1000;
      tx.run(at, at + 12_640, band, dial, 'FT8', 'CQ N0CALL DM79', 100, 90, 1.2, 1.3, 0);
      rx.run(at, band, dial + i, 'FT8', sender, 'FN42', -10 + (i % 3) + (ago === 4 ? 2 : 0), 0);
      rrx.run(sec + 5, band, sender, nb, 'DM79aa', -12, 'FT8', dial);
      rep.run('N0CALL', sender, 'FN42', dial + i, band.toLowerCase(), 'FT8', -9 + (i % 4), sec + 5, '291');
      rtx.run(sec + 7, band, sender, 'FN42', nb, 'DM79aa', -13, 'FT8', dial);
    }
  }
}
// an older setup, at the other station
for (let i = 0; i < 60; i++) rx.run(Date.parse('2023-06-01T18:00:00Z') + i * 60_000, '20M', 14_074_000 + i, 'FT8', any(far).call, 'DM79', -int(20), 0);

const variant = db.prepare('INSERT INTO perf_variants (station, antenna_id, name, details, bands, effective, notes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
const iso = (ago: number) => new Date(now - ago).toISOString();
variant.run('home', null, 'Dipole at 25 ft', 'flat top', '', iso(40 * DAY), '', iso(40 * DAY));
variant.run('home', 3, 'Vertical', '', '20M,6M', iso(12 * DAY), 'ground radials', iso(12 * DAY));
variant.run('home', null, 'Sloper', '', '40M', iso(6 * DAY), '', iso(6 * DAY));
variant.run('oldqth', null, 'Old wire', '', '', '2023-05-01T00:00:00.000Z', '', '2023-05-01T00:00:00.000Z');
variant.run('home', null, 'Next spring', '', '20M', iso(-90 * DAY), 'not up yet', iso(0));

// neighbor coverage, and messages that carry grids
db.prepare("INSERT INTO psk_ref_cov (kind, band, via, from_s, to_s, rows, at) VALUES ('rx', '20M', '', ?, ?, 4, ?)").run(Math.floor(now / 1000) - 3000, Math.floor(now / 1000) - 1500, Math.floor(now / 1000) - 1500);
const msg = db.prepare('INSERT OR IGNORE INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
for (let i = 0; i < 400; i++) {
  const h = any(far), at = now - int(10 * DAY);
  const tail = any(['FN42', 'EM12', 'RR73', 'CN87', '-07', 'DN70']);
  msg.run(at, '20M', 14_074_000, int(2500), 'FT8', -int(20), `CQ ${h.call} ${tail}`, h.call, null);
}
// a few days decoded only as messages (before perf_rx began)
for (let i = 0; i < 40; i++) msg.run(now - 50 * DAY + i * 60_000, '40M', 7_074_000, i, 'FT8', -5, `N0CALL ${far[i % far.length]!.call} EM29`, far[i % far.length]!.call, null);
for (let i = 0; i < 12; i++) {
  db.prepare("INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)")
    .run(far[i]!.call, iso(0), JSON.stringify({ fields: { state: any(['CO', 'TX', 'DC', 'ON']), grid: any(['EM12ab', 'EN82', 'x']), dxcc: 291 } }));
}
db.exec('COMMIT');
const day = (ago: number) => new Date(now - ago);
importAdifText(log, writeAdif(Array.from({ length: 60 }, (_, i) => {
  const t = day(int(20 * DAY)), h = far[i % 70]!;
  return { CALL: h.call, QSO_DATE: t.toISOString().slice(0, 10).replace(/-/g, ''), TIME_ON: t.toISOString().slice(11, 19).replace(/:/g, ''), BAND: any(BANDS), MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...(h.grid.length >= 4 ? { GRIDSQUARE: h.grid.toUpperCase() } : {}) };
})), 'import:perf.adi');
markSchema(db);
log.close();
process.exit(0);
