// DXCC resolver (cty.csv), its refresh, and the award counts that use it. Invented calls; no network.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Cty, ctyFor, ctyInfo, refreshCty, resolveCall, usCqZone } from '../src/features/dxcc.ts';
import { CTY_FALLBACK } from '../src/features/dxcc-fallback.ts';
import { applySchemas } from '../src/features/index.ts';
import { awards } from '../src/extras.ts';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { importAdifText } from '../src/importer.ts';
import { writeAdif } from '../src/adif.ts';
import { applyLotwRecord } from '../src/sync.ts';

// A few rows in cty.csv's format, enough for every rule.
const CSV = [
  'K,United States,291,NA,5,8,37.60,91.87,5.0,AA AB K N W =K1XYZ(4)[7] =N0CALL/9;',
  'KH6,Hawaii,110,OC,31,61,21.12,157.48,10.0,AH6 KH6 NH6 WH6;',
  'VE,Canada,1,NA,5,9,44.35,78.75,5.0,VA VE VE2[4] VE7(3)[2];',
  'UA,European Russia,54,EU,16,29,53.65,-41.37,-4.0,R U;',
  'VP2E,Anguilla,12,NA,8,11,18.23,63.00,4.0,VP2E;',
  'KG4,Guantanamo Bay,105,NA,8,11,20.00,75.00,5.0,KG4;',
  'G,England,223,EU,14,27,52.77,1.47,0.0,G M;',
  'GM,Scotland,279,EU,14,27,56.82,4.18,0.0,GM MM;',
  '*GM/s,Shetland Islands,279,EU,14,27,60.50,1.50,0.0,=GM9ZZZ =GM9ZZZ/P;',
  'I,Italy,248,EU,15,28,42.82,-12.58,-1.0,I;',
  '*IT9,Sicily,248,EU,15,28,37.50,-14.00,-1.0,IT9 IW9;',
  'F,France,227,EU,14,27,46.00,-2.00,-1.0,F;',
  '3Y/b,Bouvet,24,AF,38,67,-54.42,-3.38,-1.0,=3Y/ZZ9X;',
].join('\n');
const cty = new Cty(CSV);

test('cty: prefixes, longest match, entity numbers, east-positive coordinates', () => {
  const r = cty.resolve('w9abc')!;
  assert.equal(r.dxcc, 291);
  assert.equal(r.entity, 'United States');
  assert.equal(r.matched, 'W');
  assert.equal(r.lon, -91.87);
  assert.equal(r.tz, -5);
  assert.equal(cty.resolve('KH6ZZ')!.dxcc, 110);
  assert.equal(cty.resolve('KG4ZZ')!.dxcc, 105, 'KG4 + two letters is Guantanamo Bay');
  assert.equal(cty.resolve('K1ABC/R')!.dxcc, 291, 'a /R rover stays where its call is, not European Russia');
  assert.equal(cty.resolve('K1ABC/T')!.dxcc, 291);
  assert.equal(cty.resolve('R1ABC')!.dxcc, 54);
  assert.equal(cty.resolve('KG4ZZZ')!.dxcc, 291, 'KG4 + three letters is the USA');
  assert.equal(cty.resolve('VE3ZZZ')!.ituz, 4);
});

test('cty: exact calls and override zones', () => {
  const r = cty.resolve('K1XYZ')!;
  assert.deepEqual([r.dxcc, r.cqz, r.ituz, r.matched], [291, 4, 7, '=K1XYZ']);
  assert.deepEqual([cty.resolve('VE7ZZ')!.cqz, cty.resolve('VE7ZZ')!.ituz], [3, 2]);
  assert.equal(cty.resolve('VE2ZZ')!.ituz, 4);
  assert.equal(cty.resolve('3Y/ZZ9X')!.entity, 'Bouvet');
  assert.equal(cty.resolve('N0CALL/9')!.matched, '=N0CALL/9');
});

test('cty: WAE-only areas count as their parent DXCC entity', () => {
  const r = cty.resolve('IT9ZZZ')!;
  assert.deepEqual([r.dxcc, r.entity, r.area], [248, 'Italy', 'Sicily']);
  const s = cty.resolve('GM9ZZZ/P')!;
  assert.deepEqual([s.dxcc, s.entity, s.area, s.matched], [279, 'Scotland', 'Shetland Islands', '=GM9ZZZ/P']);
  assert.equal(cty.resolve('GM9ZZZ')!.area, 'Shetland Islands');
});

test('cty: portable suffixes, call areas, portable prefixes, maritime mobile', () => {
  assert.equal(cty.resolve('G4ZZZ/P')!.dxcc, 223);
  assert.equal(cty.resolve('G4ZZZ/M')!.dxcc, 223);
  assert.equal(cty.resolve('K1ZZ/QRP')!.dxcc, 291);
  assert.equal(cty.resolve('K1ZZ/MM'), null);
  assert.equal(cty.resolve('K1ZZ/AM'), null);
  assert.equal(cty.resolve('VP2E/K1ZZ')!.entity, 'Anguilla');
  assert.equal(cty.resolve('K1ZZ/VP2E')!.entity, 'Anguilla');
  assert.equal(cty.resolve('F/G4ZZZ')!.entity, 'France');
  assert.equal(cty.resolve('KH6/K1ZZ')!.entity, 'Hawaii');
  assert.equal(cty.resolve('VE3ZZ/7')!.cqz, 3, 'VE3ZZ/7 is in call area 7');
  assert.equal(cty.resolve('K1ZZ/4')!.dxcc, 291);
  assert.equal(cty.resolve('Q1ZZ'), null);
  assert.equal(cty.resolve('1234'), null);
});

test('cty: the built-in fallback resolves the common entities', () => {
  const fb = new Cty(CTY_FALLBACK);
  assert.ok(fb.size > 300);
  assert.equal(fb.resolve('K1ZZ')!.dxcc, 291);
  assert.equal(fb.resolve('KL7ZZ')!.dxcc, 6);
  assert.equal(fb.resolve('JA1ZZZ')!.dxcc, 339);
  assert.equal(fb.resolve('DL1ZZZ/P')!.dxcc, 230);
  assert.equal(fb.resolve('VK2ZZZ')!.dxcc, 150);
});

test('US CQ zones by state', () => {
  assert.equal(usCqZone('il'), 4);
  assert.equal(usCqZone('CT'), 5);
  assert.equal(usCqZone('CA'), 3);
  assert.equal(usCqZone('ZZ'), undefined);
});

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const res = (body: string, status = 200, headers: Record<string, string> = {}) => new Response(status === 304 ? null : body, { status, headers });
// A plausible country file: the sample plus filler entities to pass the size check.
const BIG = CSV + '\n' + Array.from({ length: 300 }, (_, i) => `X${i},Filler ${i},${900 + i},EU,1,1,0,0,0,X${i}Q;`).join('\n');

test('refresh: downloads once a week, keeps Last-Modified, refuses junk, 304 only moves the check', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  assert.equal(ctyInfo(log).source, 'built-in');
  assert.equal(resolveCall(log, 'K1ZZ')!.dxcc, 291, 'the built-in copy answers before any download');
  const seen: Record<string, string>[] = [];
  const t0 = new Date('2026-01-01T00:00:00Z');
  const ok = (async (_u: string, init?: RequestInit) => { seen.push(init!.headers as Record<string, string>); return res(BIG, 200, { 'last-modified': 'Wed, 31 Dec 2025 00:00:00 GMT' }); }) as typeof fetch;
  assert.equal(await refreshCty(log, { fetch: ok, now: t0 }), 'updated');
  assert.equal(seen[0]!['User-Agent'], 'w1giv-station-manager');
  assert.equal(ctyInfo(log).source, 'cty.csv');
  assert.equal(ctyFor(log)!.resolve('IT9ZZZ')!.area, 'Sicily');
  assert.equal(await refreshCty(log, { fetch: ok, now: new Date('2026-01-03T00:00:00Z') }), 'fresh');
  const nm = (async (_u: string, init?: RequestInit) => { seen.push(init!.headers as Record<string, string>); return res('', 304); }) as typeof fetch;
  assert.equal(await refreshCty(log, { fetch: nm, now: new Date('2026-01-09T00:00:00Z') }), 'not-modified');
  assert.equal(seen.at(-1)!['If-Modified-Since'], 'Wed, 31 Dec 2025 00:00:00 GMT');
  assert.equal(ctyInfo(log).checkedAt, '2026-01-09T00:00:00.000Z');
  await assert.rejects(refreshCty(log, { fetch: (async () => res('<html>oops</html>')) as typeof fetch, force: true }), /does not look like/);
  assert.equal(ctyInfo(log).source, 'cty.csv', 'junk leaves the old copy');
});

test('awards: entity from the DXCC field, else the resolver; confirmed only from LoTW; WAZ, VUCC, rigs', () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  importAdifText(log, writeAdif([
    { CALL: 'K1ABC', QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'EN52wa', DXCC: '291', STATE: 'CT', MY_RIG: 'Rig A' },
    // No DXCC field: resolved from the call. The paper QSL does not make it confirmed.
    { CALL: 'G3ABC', QSO_DATE: '20250101', TIME_ON: '1300', BAND: '20M', MODE: 'SSB', MY_GRIDSQUARE: 'EN52wa', QSL_RCVD: 'Y', MY_RIG: 'Rig A' },
    { CALL: 'VE3ABC', QSO_DATE: '20250101', TIME_ON: '1400', BAND: '40M', MODE: 'SSB', MY_GRIDSQUARE: 'EN52wa', STATE: 'ON', MY_RIG: 'Rig B' },
    // The ADIF field wins over the call.
    { CALL: 'K9ABC', QSO_DATE: '20250101', TIME_ON: '1500', BAND: '20M', MODE: 'CW', MY_GRIDSQUARE: 'EN52wa', DXCC: '6', CQZ: '1' },
    { CALL: 'K1ABC/MM', QSO_DATE: '20250101', TIME_ON: '1600', BAND: '20M', MODE: 'CW', MY_GRIDSQUARE: 'EN52wa' },
    // VUCC: 6 m grids, 4 characters.
    { CALL: 'W9ABC', QSO_DATE: '20250102', TIME_ON: '1200', BAND: '6M', MODE: 'FT8', MY_GRIDSQUARE: 'EN52wa', GRIDSQUARE: 'EN50ab', STATE: 'IL' },
    { CALL: 'W8ABC', QSO_DATE: '20250102', TIME_ON: '1300', BAND: '6M', MODE: 'FT8', MY_GRIDSQUARE: 'EN52wa', GRIDSQUARE: 'EN50' },
    { CALL: 'W7ABC', QSO_DATE: '20250102', TIME_ON: '1400', BAND: '6M', MODE: 'FT8', MY_GRIDSQUARE: 'EN52wa', GRIDSQUARE: 'DN13' },
    { CALL: 'W6ABC', QSO_DATE: '20250102', TIME_ON: '1500', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: 'EN52wa', GRIDSQUARE: 'CM87' },
  ]), 't');
  applyLotwRecord(log, { APP_LOTW_OWNCALL: 'N0CALL', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52WA', CALL: 'W9ABC', BAND: '6M', MODE: 'FT8', APP_LOTW_MODEGROUP: 'DATA', QSO_DATE: '20250102', TIME_ON: '120000', QSL_RCVD: 'Y', QSLRDATE: '20250105', GRIDSQUARE: 'EN50AB' });
  const a = awards(log, 'home');
  const ids = a.dxcc.entities.map((e) => e.dxcc).sort();
  assert.deepEqual(ids, ['1', '223', '291', '6']);
  assert.equal(a.dxcc.entities.find((e) => e.dxcc === '223')!.country, 'England');
  assert.equal(a.dxcc.entities.find((e) => e.dxcc === '223')!.confirmed, false, 'a paper QSL is not a LoTW confirmation');
  assert.equal(a.dxcc.confirmed, 1);
  assert.equal(a.dxcc.unknown, 1, 'the /MM contact has no entity');
  assert.ok(a.dxcc.resolved >= 6);
  assert.deepEqual(a.dxcc.byBand['20M'], { worked: 3, confirmed: 0 });
  assert.deepEqual(a.was.states.map((s) => s.state), ['AK', 'CT', 'IL'], 'Ontario is not a US state; the Alaska entity is AK');
  // per band and mode group, FT8 also on its own
  const combos = Object.keys(a.was.combos).sort();
  assert.ok(combos.length > 0 && combos.every((k) => /^[0-9]+C?M\|[A-Z0-9]+$/.test(k)), combos.join(' '));
  assert.deepEqual(new Set(Object.values(a.was.combos).flat().map((s) => s.state)), new Set(['AK', 'CT', 'IL']));
  // Zones (this log has no download, so the built-in country file answers).
  const z = new Map(a.waz.zones.map((x) => [x.zone, x.confirmed]));
  assert.equal(z.get(1), false, 'CQZ field');
  assert.equal(z.get(4), true, 'IL by state, confirmed in LoTW');
  assert.equal(z.get(14), false, 'England from the resolver');
  assert.ok(!z.has(3), 'US calls without a state or CQZ count no zone');
  assert.deepEqual(a.vucc['6M'], { worked: 2, confirmed: 1, goal: 100, grids: [{ grid: 'DN13', confirmed: false }, { grid: 'EN50', confirmed: true }] });
  assert.equal(a.vucc['20M'], undefined);
  assert.deepEqual(a.rigs, [{ rig: 'Example 100', qsos: 6 }, { rig: 'Rig A', qsos: 2 }, { rig: 'Rig B', qsos: 1 }], 'station default rig fills the rest');
});
