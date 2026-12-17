// The Map page: outlines, placing contacts and heard stations by grid, entity, zone, state and province, the heard
// layers summed per day, and nothing pruned. Invented calls and data only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { gridRegion, mapOf, mapViaOf, rebuildDay, refreshHeard, regionAt, shape, veProvince, type MapVia } from '../src/features/maps.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
// cty.csv rows (invented subset of the real format): US, Alaska, Hawaii, Canada, Germany, Japan
const CTY = [
  'K,United States,291,NA,5,8,37.60,91.87,5.0,AA AB K N W;',
  'KL,Alaska,6,NA,1,1,61.40,148.87,8.0,AL KL NL WL;',
  'KH6,Hawaii,110,OC,31,61,21.12,157.48,10.0,AH6 KH6 NH6 WH6;',
  'VE,Canada,1,NA,5,9,44.35,78.75,5.0,VA VE VO VY CF CG;',
  'DL,Fed. Rep. of Germany,230,EU,14,28,51.00,-10.00,-1.0,DA DB DC DD DF DG DJ DK DL DM DO;',
  'JA,Japan,339,AS,25,45,36.40,-138.38,-9.0,JA JE JF JG JH JI JJ JK JL JM JN JO JP JQ JR JS;',
].join('\n');

function setup() {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  log.db.prepare('INSERT INTO dxcc_cty (id, text, url, fetched_at, checked_at, last_modified) VALUES (1, ?, ?, ?, ?, NULL)').run(CTY, 'test', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
  return log;
}
const qso = (log: Log, f: Record<string, string>) => log.addQso({ QSO_DATE: '20261201', TIME_ON: '120000', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...f }, 'test');

test('maps: the outlines place known spots in the right zone, state and entity', () => {
  // grid centres: Denver-area DM79, Boston FN42, Berlin JO62, Anchorage BP51, Honolulu BL11, Fiji RH91 (over 180 degrees)
  assert.deepEqual(['DM79', 'FN42', 'JO62', 'BP51', 'BL11', 'RH91'].map((g) => gridRegion('cq', g)), ['4', '5', '14', '1', '31', '32']);
  assert.deepEqual(['DM79', 'FN42', 'JO62', 'BP51', 'BL11'].map((g) => gridRegion('itu', g)), ['7', '8', '28', '1', '61']);
  assert.deepEqual(['DM79', 'FN42', 'CN87', 'FN25', 'DO21'].map((g) => gridRegion('state', g)), ['US-CO', 'US-MA', 'US-WA', 'CA-ON', 'CA-AB']);
  assert.equal(gridRegion('state', 'JO62'), null, 'no state outside the US and Canada');
  // DXCC outlines: islands that are entities of their own are split off their country
  const dxcc = shape('dxcc');
  const at = (lat: number, lon: number) => regionAt(dxcc, lat, lon);
  assert.deepEqual([at(41.9, -87.6), at(61.2, -149.9), at(21.3, -157.8), at(39.9, 9.1), at(42.1, 9.1), at(28.3, -16.5), at(35.2, 24.9), at(54.7, 20.5), at(55.7, 37.6), at(55.0, 82.9)],
    ['291', '6', '110', '225', '214', '29', '40', '126', '54', '15'], 'USA, Alaska, Hawaii, Sardinia, Corsica, Canary Is., Crete, Kaliningrad, European and Asiatic Russia');
  assert.deepEqual([at(51.5, -0.1), at(55.9, -3.2), at(51.5, -3.2), at(54.6, -5.9)], ['223', '279', '294', '265'], 'England, Scotland, Wales, Northern Ireland');
  assert.equal(at(0, -30), null, 'open sea is no entity');
});

test('maps: a Canadian call gives its province by prefix', () => {
  assert.deepEqual(['VE3ZZZ', 'VA7ZZZ', 'VE1ZZ', 'VE9ZZ', 'VO1ZZ', 'VO2ZZ', 'VY0ZZ', 'VY1ZZ', 'VY2ZZ', 'VE8ZZ', 'CG3ZZ'].map(veProvince),
    ['ON', 'BC', 'NS', 'NB', 'NL', 'NL', 'NU', 'YT', 'PE', 'NT', 'ON']);
  assert.equal(veProvince('VE3/K1ZZZ'), 'ON', 'a US call operating from Ontario');
  assert.equal(veProvince('K1ZZZ'), null);
  assert.equal(veProvince('VE0ZZ'), null, 'VE0 is maritime mobile');
});

test('maps: contacts by entity, zone, state and province, confirmed only from the record', () => {
  const log = setup();
  qso(log, { CALL: 'W8ZZA', GRIDSQUARE: 'EN82', STATE: 'OH', CQZ: '4', ITUZ: '8', DXCC: '291' });
  qso(log, { CALL: 'K1ZZB', GRIDSQUARE: 'FN42' }); // no STATE, CQZ or ITUZ: zones from the grid, worked only
  qso(log, { CALL: 'VE3ZZC', GRIDSQUARE: 'FN03', DXCC: '1' }); // province from the prefix
  qso(log, { CALL: 'VA7ZZD', STATE: 'BC', DXCC: '1' });
  qso(log, { CALL: 'DL1ZZE', GRIDSQUARE: 'JO62', DXCC: '230', CQZ: '14' });
  const ids = (k: Parameters<typeof mapOf>[1]) => mapOf(log, k).regions.filter((r) => r.contacts.length).map((r) => r.id).sort();
  assert.deepEqual(ids('dxcc'), ['1', '230', '291']);
  assert.deepEqual(ids('cq'), ['14', '3', '4', '5']);
  assert.deepEqual(ids('itu'), ['2', '28', '4', '8']);
  assert.deepEqual(ids('state'), ['CA-BC', 'CA-ON', 'US-OH'], 'a US contact with no STATE and no lookup is not placed, as on the Awards page');
  assert.equal(mapOf(log, 'state').unplaced, 1);
  const m = mapOf(log, 'dxcc');
  assert.equal(m.home, '291');
  assert.ok(m.names['230']?.includes('Germany'));
  assert.deepEqual(m.regions.find((r) => r.id === '230')!.at, [10, 51], 'where a dot goes when an entity has no outline');
});

test('maps: confirmed by LoTW, QRZ, either, or both (each by one contact or two)', () => {
  const log = setup();
  qso(log, { CALL: 'W8ZZA', GRIDSQUARE: 'EN82', STATE: 'OH', CQZ: '4', ITUZ: '8', DXCC: '291' });
  qso(log, { CALL: 'W8ZZB', GRIDSQUARE: 'EN82', STATE: 'OH', CQZ: '4', ITUZ: '8', DXCC: '291', TIME_ON: '130000' });
  qso(log, { CALL: 'W9ZZC', GRIDSQUARE: 'EN70', STATE: 'IN', CQZ: '4', ITUZ: '8', DXCC: '291' });
  // Ohio: LoTW by one contact, QRZ by the other; Indiana: LoTW only
  log.db.prepare("UPDATE qsos SET lotw_qsl = 1 WHERE call IN ('W8ZZA', 'W9ZZC')").run();
  log.db.prepare("UPDATE qsos SET qrz_confirmed_at = '2026-12-02T00:00:00Z' WHERE call = 'W8ZZB'").run();
  const conf = (via: 'lotw' | 'qrz' | 'both' | 'all') => {
    const m = mapOf(log, 'state', { via });
    const by = (id: string) => m.regions.find((r) => r.id === id)!.contacts;
    // the page's rule: with Both, LoTW and QRZ each have, by any contact; otherwise any contact confirmed
    const ok = (id: string) => (via === 'all' ? by(id).some((c) => c.lotw) && by(id).some((c) => c.qrz) : by(id).some((c) => c.confirmed));
    return ['US-OH', 'US-IN'].filter(ok);
  };
  assert.deepEqual(conf('lotw'), ['US-OH', 'US-IN']);
  assert.deepEqual(conf('qrz'), ['US-OH']);
  assert.deepEqual(conf('both'), ['US-OH', 'US-IN']);
  assert.deepEqual(conf('all'), ['US-OH']);
  const oh = mapOf(log, 'state', { via: 'all' }).regions.find((r) => r.id === 'US-OH')!.contacts;
  assert.deepEqual(oh.map((c) => [c.call, c.lotw, c.qrz, c.confirmed]).sort(), [['W8ZZA', true, false, false], ['W8ZZB', false, true, false]], 'no one contact has both');
});

test('maps: confirmed by a Club Log match, on the map only (2026-12-16)', () => {
  const log = setup();
  qso(log, { CALL: 'W8ZZA', GRIDSQUARE: 'EN82', STATE: 'OH', CQZ: '4', ITUZ: '8', DXCC: '291' });
  qso(log, { CALL: 'W9ZZC', GRIDSQUARE: 'EN70', STATE: 'IN', CQZ: '4', ITUZ: '8', DXCC: '291' });
  qso(log, { CALL: 'K1ZZB', GRIDSQUARE: 'FN42' }); // no state: a match cannot place what the log does not say
  const id = (call: string) => (log.db.prepare('SELECT id FROM qsos WHERE call = ?').get(call) as { id: number }).id;
  const put = log.db.prepare("INSERT INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, matched_at, at) VALUES (?, 'N0CALL', 'x', 'h', 'uploaded', '2026-12-01', ?, '2026-12-01')");
  put.run(id('W8ZZA'), '2026-12-02T00:00:00Z'); put.run(id('W9ZZC'), null); put.run(id('K1ZZB'), '2026-12-02T00:00:00Z');
  const conf = (kind: Parameters<typeof mapOf>[1], via: MapVia) =>
    mapOf(log, kind, { via }).regions.filter((r) => r.contacts.some((c) => c.confirmed)).map((r) => r.id).sort();
  assert.deepEqual(conf('state', 'clublog'), ['US-OH'], 'uploaded but not matched is not confirmed');
  assert.deepEqual(conf('grid', 'clublog'), ['EN82', 'FN42']);
  assert.deepEqual(conf('cq', 'clublog'), ['4'], 'a zone placed from a grid alone stays worked');
  assert.deepEqual(conf('state', 'both'), [], 'Either still means LoTW or QRZ');
  const oh = mapOf(log, 'state', { via: 'both' }).regions.find((r) => r.id === 'US-OH')!.contacts[0]!;
  assert.deepEqual([oh.clublog, oh.lotw, oh.qrz, oh.confirmed], [true, false, false, false]);
  assert.equal(mapViaOf('clublog'), 'clublog');
  assert.equal(mapViaOf('nonsense'), 'lotw');
});

test('maps: heard here and heard me, summed per day, by span and band, only on the live station', (t) => {
  // the clock at noon UTC today: an hour and two hours before it are the same UTC day (from 00:00 to 02:00 UTC they were not)
  const h = 3600_000, d = 24 * h;
  t.mock.timers.enable({ apis: ['Date'], now: Date.parse(`${new Date().toISOString().slice(0, 10)}T12:00:00Z`) });
  const log = setup(), now = Date.now();
  const rx = log.db.prepare('INSERT INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, 14074000, ?, ?, ?, ?, 0)');
  rx.run(now - h, '20M', 'FT8', 'JA1ZZA', '', -15); rx.run(now - 2 * h, '20M', 'FT8', 'JA1ZZA', '', -9);
  rx.run(now - 3 * d, '40M', 'FT8', 'VE3ZZB', '', -12);
  rx.run(now - 30 * d, '20M', 'FT8', 'DL1ZZC', '', -20);
  rx.run(now - h, '20M', 'FT8', '<...>', '', -20); // a hashed call is never placed
  log.db.prepare('INSERT INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, ?, 14074000, 1000, ?, ?, ?, ?, ?)').run(now - h, '20M', 'FT8', -15, 'CQ JA1ZZA PM95', 'JA1ZZA', null);
  log.db.prepare('INSERT INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, 14074000, ?, ?, ?, ?, ?)').run('N0CALL', 'KL7ZZD', 'BP51ab', '20M', 'FT8', -18, Math.floor((now - 5 * h) / 1000), 'Alaska');
  log.db.prepare('INSERT INTO perf_wspr (at, band, freq, rx_call, rx_grid, snr, dbm) VALUES (?, ?, 14097000, ?, ?, ?, 37)').run(now - 6 * h, '30M', 'KH6ZZE', 'BL11', -22);
  assert.ok(refreshHeard(log, now) >= 31, 'every day from the first');
  const rows = log.db.prepare("SELECT src, band, call, grid, n, best FROM heard_daily WHERE call = 'JA1ZZA'").all() as { src: string; band: string; call: string; grid: string; n: number; best: number }[];
  assert.deepEqual(rows.map((r) => [r.src, r.band, r.grid, r.n, r.best]), [['rx', '20M', 'PM95', 2, -9]], 'two decodes, the grid from its CQ, the best report');

  const day = mapOf(log, 'dxcc', { span: '1d', heard: ['rx', 'tx'] });
  const of = (m: typeof day, id: string) => m.regions.find((r) => r.id === id)?.heard;
  assert.deepEqual(of(day, '339')?.rx?.calls.map((c) => [c.call, c.n, c.best]), [['JA1ZZA', 2, -9]]);
  assert.equal(of(day, '1'), undefined, 'heard 3 days ago: not in the last 24 hours');
  assert.deepEqual(of(day, '6')?.tx?.calls.map((c) => c.call), ['KL7ZZD'], 'PSK Reporter');
  assert.deepEqual(of(day, '110')?.tx?.calls.map((c) => c.call), ['KH6ZZE'], 'WSPRnet');
  assert.ok(!day.regions.some((r) => r.heard.rx?.calls.some((c) => c.call.includes('<'))));
  const all = mapOf(log, 'dxcc', { span: 'all', heard: ['rx'] });
  assert.deepEqual(['339', '1', '230'].map((id) => of(all, id)?.rx?.n), [1, 1, 1], 'all: a month back too');
  assert.equal(of(all, '6'), undefined, 'only the layer asked for');
  assert.deepEqual(mapOf(log, 'dxcc', { span: 'all', band: '40M', heard: ['rx'] }).regions.filter((r) => r.heard.rx).map((r) => r.id), ['1'], 'one band');
  assert.deepEqual(mapOf(log, 'state', { span: '7d', heard: ['rx'] }).regions.filter((r) => r.heard.rx).map((r) => r.id), ['CA-ON'], 'a province from the prefix');
  assert.deepEqual(mapOf(log, 'cq', { span: '1d', heard: ['rx', 'tx'] }).regions.map((r) => r.id).sort(), ['1', '25', '31'], 'zones from the grid sent, else cty');
  assert.deepEqual(mapOf(log, 'dxcc', { station: 'oldqth', span: 'all', heard: ['rx', 'tx'] }).heard, [], 'heard is from where the station is now');

  // a late report for yesterday is picked up the next time
  log.db.prepare('INSERT INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, 14074000, ?, ?, ?, ?, ?)').run('N0CALL', 'DL2ZZF', 'JO62', '20M', 'FT8', -10, Math.floor((now - d) / 1000), '');
  refreshHeard(log, now);
  assert.ok(log.db.prepare("SELECT 1 FROM heard_daily WHERE call = 'DL2ZZF'").get());
  // a day rebuilt twice holds the same
  const before = log.db.prepare('SELECT count(*) AS n FROM heard_daily').get();
  rebuildDay(log, new Date(now).toISOString().slice(0, 10));
  assert.deepEqual(log.db.prepare('SELECT count(*) AS n FROM heard_daily').get(), before);
});
