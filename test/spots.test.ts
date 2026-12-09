// Spots and solar: feed parsers on invented fixture text (no network), the buffer, "needed" marking.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseSolarXml } from '../src/features/solar.ts';
import {
  parseDxLine, parsePotaSpots, guessMode, callRegion, splitCall, SpotBuffer, Worked, querySpots, bandCounts, isBeacon, rbnFilter, type Spot,
} from '../src/features/spots.ts';
import { Log } from '../src/db.ts';
import { importAdifText } from '../src/importer.ts';
import { writeAdif } from '../src/adif.ts';
import { parseStations } from '../src/config.ts';

const fx = (f: string) => readFileSync(new URL(`./fixtures/${f}`, import.meta.url), 'utf8');
const NOW = new Date('2025-03-03T15:10:00Z');

test('solar: N0NBH XML', () => {
  const s = parseSolarXml(fx('solar.xml'));
  assert.equal(s.sfi, 148);
  assert.equal(s.a, 6);
  assert.equal(s.k, 2);
  assert.equal(s.xray, 'B7.1');
  assert.equal(s.sunspots, 112);
  assert.equal(s.bz, -1.5);
  assert.equal(s.updated, '2025-03-03T15:00:00.000Z');
  assert.equal(s.muf, 'NoRpt');
  assert.deepEqual(s.bands[0], { band: '80m-40m', day: 'Fair', night: 'Good' });
  assert.deepEqual(s.bands[3], { band: '12m-10m', day: 'Fair', night: 'Poor' });
  assert.equal(s.vhf.length, 3);
  assert.deepEqual(s.vhf[2], { name: 'E-Skip', location: 'north_america', value: '50MHz ES' });
  assert.throws(() => parseSolarXml('<html>error</html>'));
});

test('spots: DX cluster lines', () => {
  const s = parseDxLine('DX de K1ABC:     14025.0  3B8FA        CW 599 up 1                 1503Z', 'cluster', NOW)!;
  assert.equal(s.call, '3B8FA');
  assert.equal(s.freq, 14025);
  assert.equal(s.band, '20M');
  assert.equal(s.mode, 'CW');
  assert.equal(s.spotter, 'K1ABC');
  assert.equal(s.entity, 'Mauritius');
  assert.equal(s.time, '2025-03-03T15:03:00.000Z');
  const ft8 = parseDxLine('DX de N0CALL-2:  21074.5  VK6ABC       -12 dB                     1459Z EN52', 'cluster', NOW)!;
  assert.equal(ft8.mode, 'FT8');
  assert.equal(ft8.entity, 'Australia');
  // A spot from just before midnight read just after it belongs to yesterday.
  const late = parseDxLine('DX de K1ABC:     7165.0  TI2XX        SSB                        2359Z', 'cluster', new Date('2025-03-04T00:02:00Z'))!;
  assert.equal(late.time, '2025-03-03T23:59:00.000Z');
  assert.equal(late.mode, 'SSB');
  assert.equal(parseDxLine('WWV de VE7CC <15>: SFI=148, A=6, K=2', 'cluster', NOW), null);
  assert.equal(parseDxLine('DX de K1ABC:   12345.0  K2ABC  out of band  1500Z', 'cluster', NOW), null);
});

test('spots: RBN lines and the 2000 km filter', () => {
  const s = parseDxLine('DX de W9XX-#:    14025.1  3B8FA          CW    24 dB  25 WPM  CQ      1503Z', 'rbn', NOW)!;
  assert.equal(s.snr, 24);
  assert.equal(s.wpm, 25);
  assert.equal(s.spotter, 'W9XX-#');
  const home = { lat: 42, lon: -88 }; // EN52-ish
  assert.equal(rbnFilter(s, home, 'N0CALL'), 'near');
  assert.equal(rbnFilter({ ...s, spotter: 'DL1AA-#' }, home, 'N0CALL'), null);
  assert.equal(rbnFilter({ ...s, spotter: 'W6XX-#' }, home, 'N0CALL'), null); // California is too far
  assert.equal(rbnFilter({ ...s, call: 'N0CALL', spotter: 'DL1AA-#' }, home, 'N0CALL'), 'me');
});

test('spots: POTA activators', () => {
  const list = parsePotaSpots(JSON.parse(fx('pota-spots.json')));
  assert.equal(list.length, 2);
  assert.equal(list[0].call, 'K1ABC');
  assert.equal(list[0].park, 'US-0001');
  assert.equal(list[0].parkName, 'Example State Park');
  assert.equal(list[0].time, '2025-03-03T15:01:09.000Z');
  assert.equal(list[0].band, '20M');
  assert.equal(list[1].mode, 'CW'); // empty mode: guessed from the comment
  assert.equal(list[1].entity, 'Germany');
  assert.deepEqual(parsePotaSpots({ error: 'x' }), []);
});

test('spots: calls, regions, modes', () => {
  assert.deepEqual(splitCall('W1AW/P'), { base: 'W1AW', where: 'W1AW' });
  assert.deepEqual(splitCall('VP2E/K1ABC'), { base: 'K1ABC', where: 'VP2E' });
  assert.deepEqual(splitCall('DL/K1ABC'), { base: 'K1ABC', where: 'DL' });
  assert.equal(callRegion('KH6ABC')?.entity, 'Hawaii');
  assert.equal(callRegion('AH6AB')?.entity, 'Hawaii');
  assert.equal(callRegion('K9ABC')?.entity, 'United States');
  assert.deepEqual([callRegion('W9ABC')?.lat, callRegion('W9ABC')?.lon], [41.5, -88]);
  assert.equal(callRegion('UA9ABC')?.entity, 'Asiatic Russia');
  assert.equal(callRegion('UA3ABC')?.entity, 'European Russia');
  assert.equal(callRegion('GM4ABC')?.entity, 'Scotland');
  assert.equal(callRegion('PJ4ABC')?.entity, 'Bonaire');
  assert.equal(callRegion('VE3ABC')?.entity, 'Canada');
  assert.equal(callRegion('JA1ABC')?.entity, 'Japan');
  assert.equal(callRegion('QQ1ABC'), null);
  assert.equal(guessMode(14074.5), 'FT8');
  assert.equal(guessMode(7010), 'CW');
  assert.equal(guessMode(14250), 'SSB');
  assert.equal(guessMode(50260), 'MSK144');
  assert.equal(guessMode(50323), 'FT8');
  assert.equal(guessMode(52525), 'FM');
  assert.equal(guessMode(50150), 'SSB');
  assert.equal(guessMode(14095), '');
  assert.equal(guessMode(14250, 'RTTY contest'), 'RTTY');
});

const spot = (call: string, band: string, source: Spot['source'] = 'cluster', time = '2025-03-03T15:00:00.000Z'): Spot =>
  ({ source, call, freq: 14025, band, mode: 'CW', spotter: 'K1ABC', time, comment: '', entity: callRegion(call)?.entity, count: 1 });

test('spots: buffer dedupes, caps and prunes', () => {
  const b = new SpotBuffer(3);
  b.add(spot('K2AA', '20M'));
  b.add(spot('K2AA', '20M', 'cluster', '2025-03-03T15:02:00.000Z'));
  assert.equal(b.size, 1);
  assert.equal(b.list()[0].count, 2);
  b.add(spot('K2AA', '20M', 'pota')); // another source is its own entry
  b.add(spot('K2AA', '40M'));
  b.add(spot('K3AA', '40M'));
  assert.equal(b.size, 3); // the oldest fell out
  b.replace('pota', []);
  assert.equal(b.list().some((s) => s.source === 'pota'), false);
  b.prune(Date.parse('2025-03-03T17:00:00Z'));
  assert.equal(b.size, 0);
});

test('spots: needed against the log', () => {
  const log = new Log(':memory:', parseStations(fx('stations.yaml')));
  importAdifText(log, writeAdif([
    { CALL: 'K2AA', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20m', MODE: 'CW', MY_GRIDSQUARE: 'EN52wa' },
    { CALL: 'DL1AA', QSO_DATE: '20250101', TIME_ON: '1300', BAND: '40m', MODE: 'SSB', MY_GRIDSQUARE: 'EN52wa' },
  ]), 'test');
  const w = new Worked();
  w.refresh(log, true);
  assert.equal(w.needed(spot('K2AA', '20M')), null);
  assert.equal(w.needed(spot('K2AA/P', '20M')), null);
  assert.equal(w.needed(spot('K2AA', '40M')), 'band');
  // a call never worked in an entity already worked on this band and mode is not needed, only a new call
  assert.equal(w.needed(spot('K3ZZ', '20M')), null);
  assert.equal(w.newCall(spot('K3ZZ', '20M')), true);
  assert.equal(w.newCall(spot('K2AA/P', '40M')), false);
  assert.equal(w.neededCall(spot('K3ZZ', '20M')), 'call', 'WSJT-X decodes still mark new calls');
  assert.equal(w.needed(spot('K3ZZ', '40M')), 'band', 'the entity on a new band');
  assert.equal(w.needed(spot('JA1ZZ', '20M')), 'entity');
  // beacons and WSPR are never needed
  assert.equal(w.needed(spot('JA1ZZ/B', '20M')), null);
  assert.equal(w.needed({ ...spot('JA2ZZ', '20M'), comment: 'CW 4 dB 19 WPM NCDXF B' }), null);
  assert.equal(w.needed({ ...spot('VK6ZZ', '40M'), mode: 'WSPR', comment: 'WSPR -21 dB' }), null);
  assert.equal(w.newCall({ ...spot('VK6ZZ', '40M'), mode: 'WSPR', comment: 'WSPR -21 dB' }), false);
  const list = [spot('K2AA', '20M'), spot('K3ZZ', '20M'), spot('K3ZY', '40M'), spot('JA1ZZ', '20M', 'pota')];
  assert.deepEqual(querySpots(list, w, new URLSearchParams('needed=true')).map((s) => s.call), ['K3ZY', 'JA1ZZ']);
  assert.deepEqual(querySpots(list, w, new URLSearchParams('needed=true&newcalls=true')).map((s) => s.call), ['K3ZZ', 'K3ZY', 'JA1ZZ']);
  assert.deepEqual(querySpots(list, w, new URLSearchParams('band=20m&source=pota')).map((s) => s.call), ['JA1ZZ']);
  assert.equal(querySpots(list, w, new URLSearchParams('limit=1')).length, 1);
  // band chips count the same rows as the list, whatever the band filter
  assert.deepEqual(bandCounts(list, w, new URLSearchParams('needed=true&band=20M')), { '40M': 1, '20M': 1 });
  assert.deepEqual(bandCounts(list, w, new URLSearchParams('')), { '20M': 3, '40M': 1 });
});

test('spots: one row per station and band across cluster, POTA and RBN, with the park', () => {
  const w = { needed: () => null, newCall: () => false };
  const list = [
    { ...spot('K9ZZ', '20M', 'rbn', '2025-03-03T15:05:00.000Z') },
    { ...spot('K9ZZ', '20M', 'pota', '2025-03-03T15:04:00.000Z'), park: 'US-0001', parkName: 'Example Park', location: 'US-IL' },
    { ...spot('K9ZZ/P', '20M', 'cluster', '2025-03-03T15:03:00.000Z') },
    { ...spot('K9ZZ', '40M', 'cluster', '2025-03-03T15:02:00.000Z') },
  ];
  const out = querySpots(list, w, new URLSearchParams(''));
  assert.equal(out.length, 2);
  assert.equal(out[0]!.source, 'rbn');
  assert.deepEqual(out[0]!.sources, ['rbn', 'pota', 'cluster']);
  assert.equal(out[0]!.park, 'US-0001');
  assert.equal(out[0]!.parkName, 'Example Park');
});

test('spots: WSPR, beacons, and AM or FM only as a mode word', () => {
  assert.equal(guessMode(7040, 'WSPR -21 dB heard in BP51'), 'WSPR');
  assert.equal(guessMode(14250, 'I am qrt, thanks'), 'SSB');
  assert.equal(guessMode(14250, 'tnx QSO 73 AM'), 'AM');
  assert.equal(guessMode(29000, 'AM 5/9'), 'AM');
  assert.equal(guessMode(14250, 'FM18 to EN52'), 'SSB');
  assert.equal(guessMode(7090), 'SSB', 'DX phone above 7.060');
  assert.equal(guessMode(7035), 'CW');
  assert.equal(isBeacon({ call: 'KR4XX/B', comment: '', mode: 'CW' }), true);
  assert.equal(isBeacon({ call: 'K1ZZ', comment: 'CQ', mode: 'CW' }), false);
});

test('spots: new mode and new grid, and entities through the DXCC resolver', async () => {
  const { dxcc } = await import('../src/features/dxcc.ts');
  const { useResolver, commentGrid } = await import('../src/features/spots.ts');
  const log = new Log(':memory:', parseStations(fx('stations.yaml')));
  log.db.exec(dxcc.schema!);
  importAdifText(log, writeAdif([
    { CALL: 'K2AA', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20m', MODE: 'CW', MY_GRIDSQUARE: 'EN52wa' },
    { CALL: 'K2AB', QSO_DATE: '20250101', TIME_ON: '1210', BAND: '6m', MODE: 'FT8', GRIDSQUARE: 'FN20', MY_GRIDSQUARE: 'EN52wa' },
    { CALL: 'IT9AA', QSO_DATE: '20250101', TIME_ON: '1220', BAND: '20m', MODE: 'SSB', MY_GRIDSQUARE: 'EN52wa' },
  ]), 'test');
  useResolver(log);
  try {
    const w = new Worked();
    w.refresh(log, true);
    assert.equal(w.needed({ ...spot('K2AA', '20M'), mode: 'SSB' }), 'mode');
    assert.equal(w.needed({ ...spot('K2AA', '20M'), mode: '' }), null); // unknown mode: no claim
    assert.equal(w.needed({ ...spot('K2AB', '6M'), mode: 'FT8', comment: 'EN52<ES>FN20' }), null);
    assert.equal(w.needed({ ...spot('K2AB', '6M'), mode: 'FT8', comment: 'EN52<ES>FN42 tnx' }), 'grid');
    // Sicily counts as Italy: an I call is not a new one after IT9
    assert.equal(w.needed({ ...spot('I1ZZ', '20M'), mode: 'SSB' }), null);
    assert.equal(w.newCall({ ...spot('I1ZZ', '20M'), mode: 'SSB' }), true);
    assert.equal(commentGrid('CQ de EM79 -12dB'), 'EM79');
    assert.equal(commentGrid('599 TU'), undefined);
  } finally { useResolver(null); }
  log.close();
});

test('solar: stale when N0NBH itself has not updated for over 6 hours', async () => {
  const { staleness } = await import('../src/features/solar.ts');
  const now = Date.parse('2025-03-03T20:00:00Z');
  assert.equal(staleness({ updated: '2025-03-03T17:00:00.000Z', updatedText: '03 Mar 2025 1700 GMT' }, now), null);
  assert.match(staleness({ updated: '2025-03-03T12:00:00.000Z', updatedText: '03 Mar 2025 1200 GMT' }, now)!, /not updated its data for 8 hours/);
  assert.match(staleness({ updated: null, updatedText: 'soon' }, now)!, /no readable update time/);
});
