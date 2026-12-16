import { awards, contestTimes, parseContestRss } from '../src/extras.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseAdif, writeAdif, adifTimestamp } from '../src/adif.ts';
import { parseStations } from '../src/config.ts';
import { assignStation } from '../src/stations.ts';
import { Log } from '../src/db.ts';
import { parseReport, LotwAuthError } from '../src/lotw/report.ts';
import { applyLotwRecord } from '../src/sync.ts';
import { importAdifText } from '../src/importer.ts';
import { stationDataXml, uploadRecord } from '../src/lotw/tqsl.ts';
import { bandFromFreq, modeGroup } from '../src/qso.ts';
import { msUntil } from '../src/server.ts';

const fx = (f: string) => readFileSync(new URL(`./fixtures/${f}`, import.meta.url), 'utf8');
const stations = parseStations(fx('stations.yaml'));

test('ADIF parse is length-delimited and ignores trailing notes', () => {
  const { header, records } = parseAdif(fx('lotw-report.adi'));
  assert.equal(header.APP_LOTW_NUMREC, '3');
  assert.equal(records.length, 3);
  assert.equal(records[0]!.MY_STATE, 'MA');
  assert.equal(records[0]!.CALL, 'K1ABC');
});

test('ADIF round trip', () => {
  const recs = [{ CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', NOTES: 'a <b> c' }];
  assert.deepEqual(parseAdif(writeAdif(recs)).records, recs);
});

test('timestamps', () => {
  assert.equal(adifTimestamp('20250102', '0012'), '2025-01-02T00:12:00Z');
  assert.equal(adifTimestamp('2025010', '0012'), null);
});

test('station assignment: grid first, date only without a grid, unknown grid unassigned', () => {
  assert.equal(assignStation({ MY_GRIDSQUARE: 'DM79WA', QSO_DATE: '20100101' }, stations), 'home');
  assert.equal(assignStation({ MY_GRIDSQUARE: 'FN42', QSO_DATE: '20250101' }, stations), 'oldqth');
  assert.equal(assignStation({ QSO_DATE: '20190704' }, stations), 'oldqth');
  assert.equal(assignStation({ QSO_DATE: '20250704' }, stations), 'home');
  assert.equal(assignStation({ MY_GRIDSQUARE: 'DN70', QSO_DATE: '20250704' }, stations), 'unassigned');
  assert.equal(assignStation({ STATION_CALLSIGN: 'K0OTHER', QSO_DATE: '20250704' }, stations), 'unassigned');
});

test('stations.yaml validation', () => {
  assert.throws(() => parseStations('stations:\n  - id: x\n    grid: ZZ99\n    callsign: N0CALL\n'), /locator/);
  assert.throws(() => parseStations('stations:\n  - id: x\n    grid: DM79\n'), /callsign/);
});

test('report parsing: bad login is an error, never an empty report', () => {
  assert.throws(() => parseReport('<html>Username/password incorrect</html>'), LotwAuthError);
  assert.throws(() => parseReport('<html>maintenance</html>'), /not an ADIF/);
  const r = parseReport(fx('lotw-report.adi'));
  assert.equal(r.watermark, '2020-05-21 00:07:09');
  assert.throws(() => parseReport(fx('lotw-report.adi').replace('<APP_LoTW_NUMREC:1>3', '<APP_LoTW_NUMREC:1>4')), /truncated/);
});

test('merge: logger export and LoTW report become one log, by station, with upload state', () => {
  const log = new Log(':memory:', stations);
  const imp = importAdifText(log, fx('logger.adi'), 'import:logger.adi');
  assert.equal(imp.added, 4);
  assert.equal(imp.skipped, 1);
  assert.equal(log.qsos({ lotwStatus: 'new' }).length, 3, 'three home QSOs wait for upload');
  assert.equal(log.qsos({ station: 'unassigned' })[0]!.call, 'G4XX');
  assert.equal(log.qsos({ station: 'unassigned' })[0]!.lotw_status, 'not_for_upload');
  const k9 = log.qsos({ call: 'K9ZZ' })[0]!;
  assert.equal(k9.band, '20M', 'band derived from frequency');
  const f = Log.fullFields(k9);
  assert.equal(JSON.parse(k9.fields).MY_RIG, undefined, 'defaults are kept apart from what the logger said');
  assert.equal(f.MY_RIG, 'Example 100', 'station defaults fill rig');
  assert.equal(f.MY_ANTENNA, 'Dipole');

  for (const rec of parseReport(fx('lotw-report.adi')).records) applyLotwRecord(log, rec);
  const ve3 = log.qsos({ call: 'VE3QQ' });
  assert.equal(ve3.length, 1, 'LoTW copy merged into the logged QSO (12 minutes apart)');
  assert.equal(ve3[0]!.lotw_status, 'in_lotw');
  const k1 = log.qsos({ call: 'K1ABC' })[0]!;
  assert.equal(k1.station, 'oldqth');
  assert.equal(k1.lotw_qsl, 1);
  assert.equal(log.qsos({ call: 'W2XYZ' })[0]!.station, 'oldqth', 'no grid, dated before the move');
  // re-applying is idempotent
  for (const rec of parseReport(fx('lotw-report.adi')).records) applyLotwRecord(log, rec);
  assert.equal(log.qsos().length, 6);
  const sum = Object.fromEntries(log.summary().map((s) => [s.station, s]));
  assert.equal(sum.home!.to_upload, 2);
  assert.equal(sum.oldqth!.confirmed, 1);
});

test('QSOs more than 30 minutes apart stay separate', () => {
  const log = new Log(':memory:', stations);
  importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8' },
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1240', BAND: '20M', MODE: 'FT4' },
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1205', BAND: '20M', MODE: 'SSB' },
  ]), 't');
  assert.equal(log.qsos().length, 3);
});

test('TQSL station locations only for uploading stations', () => {
  const xml = stationDataXml(stations);
  assert.match(xml, /<StationData name="Home DM79wa">/);
  assert.match(xml, /<GRIDSQUARE>DM79wa<\/GRIDSQUARE>/);
  assert.match(xml, /<US_COUNTY>Denver<\/US_COUNTY>/);
  assert.doesNotMatch(xml, /FN42/);
});

test('upload records carry only what LoTW needs', () => {
  assert.deepEqual(uploadRecord({ CALL: 'K1ABC', BAND: '20M', MODE: 'FT8', QSO_DATE: '20250101', TIME_ON: '1200', MY_RIG: 'x', COMMENT: 'y' }),
    { CALL: 'K1ABC', BAND: '20M', MODE: 'FT8', QSO_DATE: '20250101', TIME_ON: '1200' });
});

test('bands and mode groups', () => {
  assert.equal(bandFromFreq('7.074'), '40M');
  assert.equal(bandFromFreq('146.52'), '2M');
  assert.equal(modeGroup('MFSK', 'FT4'), 'DATA');
  assert.equal(modeGroup('SSB'), 'PHONE');
  assert.equal(modeGroup('CW'), 'CW');
});

test('scheduler picks the next occurrence', () => {
  const now = new Date(2026, 0, 1, 4, 0, 0);
  assert.equal(msUntil('03:30', now), 23.5 * 3600 * 1000);
  assert.equal(msUntil('05:00', now), 3600 * 1000);
});

test('API refuses new QSOs for archive or unknown stations', async () => {
  const { newQsoProblems } = await import('../src/server.ts');
  const cfg = { stations } as never;
  assert.deepEqual(newQsoProblems(cfg, [{ CALL: 'K1A', QSO_DATE: '20250101', MY_GRIDSQUARE: 'DM79wa' }]), []);
  assert.match(newQsoProblems(cfg, [{ CALL: 'K1A', QSO_DATE: '20190101' }])[0]!.reason, /archive/);
  assert.match(newQsoProblems(cfg, [{ CALL: 'K1A', QSO_DATE: '20250101', MY_GRIDSQUARE: 'DN70' }])[0]!.reason, /no station/);
});

// ── regression tests for the 2026-12-07 review ─────────────────────────────────────────────────────────

const twoLive = parseStations(`callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    upload: true
    tqsl_location: Home
  - id: park
    grid: EN72aa
    upload: true
    tqsl_location: Park
  - id: club
    callsign: K1CLB
    grid: DM79wa
    upload: true
    tqsl_location: Club
`);

test('never merges across stations or callsigns', () => {
  const log = new Log(':memory:', twoLive);
  importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'EN72aa', STATION_CALLSIGN: 'N0CALL' },
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1225', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa', STATION_CALLSIGN: 'N0CALL' },
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1210', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa', STATION_CALLSIGN: 'K1CLB' },
  ]), 't');
  assert.deepEqual(log.qsos().map((r) => r.station).sort(), ['club', 'home', 'park']);
  // LoTW's copy of the N0CALL home contact attaches to home, not to the K1CLB row 10 minutes away
  applyLotwRecord(log, { APP_LOTW_OWNCALL: 'N0CALL', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79WA', CALL: 'K1ABC', BAND: '20M', MODE: 'FT8', APP_LOTW_MODEGROUP: 'DATA', QSO_DATE: '20250101', TIME_ON: '122500', QSL_RCVD: 'N' });
  const by = Object.fromEntries(log.qsos().map((r) => [r.station, r.lotw_status]));
  assert.deepEqual(by, { home: 'in_lotw', park: 'new', club: 'new' });
});

test('two local QSOs in different modes 20 minutes apart stay two', () => {
  const log = new Log(':memory:', twoLive);
  importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa' },
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1220', BAND: '20M', MODE: 'RTTY', MY_GRIDSQUARE: 'DM79wa' },
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1221', BAND: '20M', MODE: 'RTTY', MY_GRIDSQUARE: 'DM79wa' },
  ]), 't');
  assert.equal(log.qsos().length, 2);
});

test('turning upload on later, and fixing dates, are applied by reassign', () => {
  const off = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    from: 2010-01-01\n    tqsl_location: Home\n');
  const log = new Log(':memory:', off);
  importAdifText(log, writeAdif([{ CALL: 'K1ABC', QSO_DATE: '20120101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8' }]), 't');
  assert.equal(log.qsos()[0]!.lotw_status, 'not_for_upload');
  const on = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    from: 2015-01-01\n    upload: true\n    tqsl_location: Home\n  - id: old\n    grid: FN20aa\n    from: 2010-01-01\n    to: 2014-12-31\n    archive: true\n');
  const log2 = Object.assign(Object.create(Object.getPrototypeOf(log)), log, { stations: on }) as Log;
  assert.equal(log2.reassign(), 1);
  const r = log2.qsos()[0]!;
  assert.equal(r.station, 'old', 'a grid filled in by default does not pin the QSO');
  assert.equal(Log.fullFields(r).MY_GRIDSQUARE, 'FN20aa');
});

test('ADIF lengths are bytes; impossible dates are skipped, not fatal; BOM and no header', () => {
  const t = '<CALL:5>K1ABC<NAME:4>Zoë<EOR><CALL:4>W1AW<EOR>';
  const r = parseAdif(Buffer.from(t, 'utf8')).records;
  assert.equal(r.length, 2);
  assert.equal(r[0]!.NAME, 'Zoë');
  assert.deepEqual(parseAdif(writeAdif([{ CALL: 'K1ABC', NAME: 'Zoë' }])).records, [{ CALL: 'K1ABC', NAME: 'Zoë' }]);
  assert.equal(parseAdif(Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from('<CALL:4>W1AW<EOR>')])).records.length, 1);
  assert.equal(parseAdif('My log export\n<CALL:4>W1AW<EOR>').records.length, 1);
  assert.equal(adifTimestamp('20251301', '1200'), null);
  assert.equal(adifTimestamp('20250230', '1200'), null);
  assert.equal(adifTimestamp('20250101', '2460'), null);
  const log = new Log(':memory:', stations);
  const sum = importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '2460', BAND: '20M', MODE: 'FT8' },
    { CALL: 'K1ABD', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8' },
  ]), 't');
  assert.equal(sum.added, 1);
  assert.equal(sum.skipped, 1);
});

test('locks keep a second sync out', () => {
  const log = new Log(':memory:', stations);
  assert.equal(log.tryLock('sync'), true);
  assert.equal(log.tryLock('sync'), false);
  log.unlock('sync');
  assert.equal(log.tryLock('sync'), true);
});

test('scheduler across spring-forward keeps the wall-clock time', () => {
  const now = new Date(2026, 2, 8, 3, 31, 0);
  const next = new Date(now.getTime() + msUntil('02:30', now));
  assert.equal(next.getDate(), 9);
  assert.equal(next.getHours(), 2);
  assert.equal(next.getMinutes(), 30);
});

test('defaults shrink when a later source supplies the field, so reassign has nothing to fix', () => {
  const log = new Log(':memory:', stations);
  importAdifText(log, writeAdif([{ CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa' }]), 'a');
  importAdifText(log, writeAdif([{ CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa', MY_RIG: 'Other rig' }]), 'b');
  const r = log.qsos()[0]!;
  assert.equal(JSON.parse(r.defaults).MY_RIG, undefined);
  assert.equal(Log.fullFields(r).MY_RIG, 'Other rig');
  assert.equal(log.reassign(), 0);
});

// ── web app endpoints ─────────────────────────────────────────────────────────────────────────────────

test('contest feed times: same-day, overnight and multi-day, year rollover', () => {
  const now = new Date('2026-12-30T12:00:00Z');
  assert.deepEqual(contestTimes('0100Z-0300Z, Dec 31', now), { start: '2026-12-31T01:00:00.000Z', end: '2026-12-31T03:00:00.000Z' });
  assert.deepEqual(contestTimes('2300Z-0100Z, Dec 31', now), { start: '2026-12-31T23:00:00.000Z', end: '2027-01-01T01:00:00.000Z' });
  assert.deepEqual(contestTimes('1800Z, Dec 31 to 0600Z, Jan 2', now), { start: '2026-12-31T18:00:00.000Z', end: '2027-01-02T06:00:00.000Z' });
  assert.deepEqual(contestTimes('see rules', now), {});
  const items = parseContestRss('<rss><channel><item><title>Test &amp; Sprint</title><link>https://x/y?a=1&amp;b=2</link><description>0100Z-0300Z, Dec 31</description></item></channel></rss>', now);
  assert.equal(items[0]!.title, 'Test & Sprint');
  assert.equal(items[0]!.link, 'https://x/y?a=1&b=2');
  assert.equal(items[0]!.start, '2026-12-31T01:00:00.000Z');
});

test('awards count DXCC (field, else the callsign) and WAS, per station', () => {
  const log = new Log(':memory:', stations);
  importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa', DXCC: '291', COUNTRY: 'UNITED STATES OF AMERICA', STATE: 'CT' },
    { CALL: 'K2ABC', QSO_DATE: '20250101', TIME_ON: '1300', BAND: '40M', MODE: 'CW', MY_GRIDSQUARE: 'DM79wa', DXCC: '291', STATE: 'NY' },
    { CALL: 'G3ABC', QSO_DATE: '20250101', TIME_ON: '1400', BAND: '20M', MODE: 'SSB', MY_GRIDSQUARE: 'DM79wa', DXCC: '223', COUNTRY: 'ENGLAND', STATE: 'XX' },
    { CALL: 'VE3ABC', QSO_DATE: '20250101', TIME_ON: '1500', BAND: '20M', MODE: 'SSB', MY_GRIDSQUARE: 'DM79wa' },
  ]), 't');
  applyLotwRecord(log, { APP_LOTW_OWNCALL: 'N0CALL', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79WA', CALL: 'K1ABC', BAND: '20M', MODE: 'FT8', APP_LOTW_MODEGROUP: 'DATA', QSO_DATE: '20250101', TIME_ON: '120000', QSL_RCVD: 'Y', QSLRDATE: '20250105', DXCC: '291', STATE: 'CT' });
  const a = awards(log, 'home');
  assert.equal(a.dxcc.worked, 3); // VE3ABC has no DXCC field: Canada from the callsign
  assert.equal(a.dxcc.confirmed, 1);
  assert.deepEqual(a.dxcc.byBand['20M'], { worked: 3, confirmed: 1 });
  assert.equal(a.dxcc.entities.find((e) => e.dxcc === '223')!.country, 'England');
  const { combos, ...was } = a.was;
  assert.deepEqual(was, { worked: 2, confirmed: 1, states: [{ state: 'CT', confirmed: true }, { state: 'NY', confirmed: false }] });
  assert.deepEqual(combos['20M|FT8'], [{ state: 'CT', confirmed: true }], 'FT8 counted on its own as well');
  assert.equal(a.totals.qsos, 4);
  assert.equal(awards(log, 'oldqth').totals.qsos, 0);
});

test('QSO search, filters and counts for the logbook', () => {
  const log = new Log(':memory:', stations);
  importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'DM79wa', NAME: 'Pat' },
    { CALL: 'K2XYZ', QSO_DATE: '20250102', TIME_ON: '1200', BAND: '40M', MODE: 'SSB', SUBMODE: 'USB', MY_GRIDSQUARE: 'DM79wa', GRIDSQUARE: 'FN20ab' },
    { CALL: 'W1OLD', QSO_DATE: '20140102', TIME_ON: '1200', BAND: '40M', MODE: 'CW', MY_GRIDSQUARE: 'FN42aa' },
  ]), 't');
  assert.deepEqual(log.qsos({ q: 'pat' }).map((r) => r.call), ['K1ABC']);
  assert.deepEqual(log.qsos({ q: 'fn20' }).map((r) => r.call), ['K2XYZ']);
  assert.deepEqual(log.qsos({ q: '%' }).map((r) => r.call), [], 'LIKE wildcards are literal');
  assert.deepEqual(log.qsos({ mode: 'usb' }).map((r) => r.call), ['K2XYZ']);
  assert.equal(log.countQsos({ band: '40m' }), 2);
  assert.deepEqual(log.qsos({ notStations: ['oldqth'] }).map((r) => r.call).sort(), ['K1ABC', 'K2XYZ']);
  assert.equal(log.countQsos({ confirmed: false }), 3);
  assert.deepEqual(log.facets(), { bands: ['20M', '40M'], modes: ['CW', 'FT8', 'SSB'] });
});

test('grid squares to coordinates and paths', async () => {
  const { gridToLatLon, pathTo } = await import('../src/geo.ts');
  assert.deepEqual(gridToLatLon('FN20'), { lat: 40.5, lon: -75 });
  const p = gridToLatLon('JJ00aa')!;
  assert.ok(Math.abs(p.lat - 0.0208) < 0.001 && Math.abs(p.lon - 0.0417) < 0.001);
  assert.equal(gridToLatLon('ZZ99'), null);
  const d = pathTo(gridToLatLon('FN20')!, gridToLatLon('IO91')!);
  assert.ok(d.km > 5400 && d.km < 5800 && d.bearing > 45 && d.bearing < 56, JSON.stringify(d));
});

test('contests: major ones are flagged', async () => {
  const { isMajorContest } = await import('../src/extras.ts');
  for (const t of ['CQ World Wide DX Contest, CW', 'ARRL 10-Meter Contest', 'ARRL Field Day', 'Winter Field Day', 'Ohio QSO Party', 'ARRL June VHF Contest', 'CWops Test (CWT)', 'North American QSO Party, SSB'])
    assert.equal(isMajorContest(t), true, t);
  for (const t of ['NCCC Sprint', 'Mini-Test 40', 'QRP Fox Hunt', 'K1USN Slow Speed Test']) assert.equal(isMajorContest(t), false, t);
});

test('bands: the ADIF table beyond 23 cm, and 8/5/4 m', async () => {
  const { bandFromFreq } = await import('../src/qso.ts');
  assert.deepEqual(['40.68', '60.1', '70.2', '2304.1', '3400.1', '5760.1', '10368.1', '24192.1'].map(bandFromFreq), ['8M', '5M', '4M', '13CM', '9CM', '6CM', '3CM', '1.25CM']);
  assert.equal(bandFromFreq('54'), '6M');
});
