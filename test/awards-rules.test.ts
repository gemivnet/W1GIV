// What counts for an award and where a station is: the sponsors' exclusions, one answer for the state everywhere, spots
// that say nothing. Invented calls, grids and contacts only, no network.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { AddressInfo } from 'node:net';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { awardContacts, awards, stateOf, usState, lookupChanged } from '../src/extras.ts';
import { importAdifText } from '../src/importer.ts';
import { writeAdif } from '../src/adif.ts';
import { applySchemas } from '../src/features/index.ts';
import { createApp } from '../src/server.ts';
import { resolveCall } from '../src/features/dxcc.ts';
import { Cty } from '../src/features/dxcc.ts';
import { commentGrid, entityOf, SpotBuffer, useResolver, Worked, type Spot } from '../src/features/spots.ts';
import { whyFor } from '../src/features/digital/awards.ts';
import { parseRule, ruleOn } from '../src/features/nets/parse.ts';
import { parseTransmitters, satInfo } from '../src/features/sats.ts';
import { uplinkTone } from '../src/features/doppler.ts';
import { noSpottingHelp } from '../web/src/components/spots/contestGuard.ts';
import { needLabel } from '../web/src/components/spots/needs.ts';

process.env.W1GIV_CTY_URL = 'off';
const YAML = readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8');
const src = (f: string) => readFileSync(new URL(`../web/src/${f}`, import.meta.url), 'utf8');
let sec = 0;
function open(...recs: Record<string, string>[]): Log {
  const log = new Log(':memory:', parseStations(YAML));
  applySchemas(log);
  if (recs.length) importAdifText(log, writeAdif(recs.map((r) => ({ QSO_DATE: '20250101', TIME_ON: `12${String(sec++ % 60).padStart(2, '0')}`, BAND: '20M', MODE: 'SSB', MY_GRIDSQUARE: 'EN52wa', ...r }))), 't');
  return log;
}
let stamp = 0;
function looked(log: Log, call: string, fields: Record<string, unknown>) {
  log.db.prepare('INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, ?, 1, ?)').run(call, 'qrz', new Date(Date.UTC(2026, 0, 1) + stamp++ * 1000).toISOString(), JSON.stringify({ fields }));
}
const spot = (call: string, o: Partial<Spot> = {}): Spot => ({ source: 'cluster', call, freq: 14250, band: '20M', mode: 'SSB', spotter: 'N0CALL', comment: '', time: '2026-01-01T00:00:00.000Z', count: 1, ...o }) as Spot;

test('awards: what the sponsors exclude counts for nothing', () => {
  const log = open(
    { CALL: 'G3ZZA', DXCC: '223', BAND: '60M' }, // 60 m: no ARRL award
    { CALL: 'DL1ZZA', DXCC: '230', PROP_MODE: 'SAT', BAND: '70CM' },
    { CALL: 'F5ZZA', DXCC: '227', PROP_MODE: 'RPT' },
    { CALL: 'I1ZZA', DXCC: '248', PROP_MODE: 'ECH' },
    { CALL: 'EA1ZZA', DXCC: '281', PROP_MODE: 'IRL' },
    { CALL: 'JA1ZZA', DXCC: '339', PROP_MODE: 'INTERNET' },
    { CALL: 'K9ZZA', DXCC: '291', STATE: 'OH', BAND: '60M' },
    { CALL: 'W8ZZD', DXCC: '291', STATE: 'MI' },
    { CALL: 'W8ZZE', DXCC: '291', STATE: 'ME', PROP_MODE: 'SAT', BAND: '2M', GRIDSQUARE: 'FN54' },
  );
  const a = awards(log, 'home');
  assert.deepEqual(a.dxcc.entities.map((e) => e.dxcc), ['291']);
  assert.deepEqual(a.was.states.map((s) => s.state), ['MI']);
  assert.equal(a.vucc['2M']?.worked ?? 0, 0);
  // CQ does not exclude 60 m from WAZ
  assert.ok(a.waz.zones.some((z) => z.zone === 14));
  assert.equal(awardContacts(log, 'home').contacts.length, 9, 'they are still contacts');
});

test('awards: confirmed by LoTW, by QRZ, or by either', () => {
  const log = open({ CALL: 'G3ZZA', DXCC: '223' }, { CALL: 'DL1ZZA', DXCC: '230' }, { CALL: 'W8ZZD', DXCC: '291', STATE: 'MI' });
  log.db.exec("UPDATE qsos SET lotw_qsl = 1 WHERE call = 'G3ZZA'; UPDATE qsos SET qrz_status = 'confirmed', qrz_confirmed_at = '2026-01-01' WHERE call IN ('DL1ZZA', 'W8ZZD')");
  const got = (via?: 'lotw' | 'qrz' | 'both') => { const a = awards(log, 'home', via); return [a.dxcc.entities.filter((e) => e.confirmed).map((e) => e.dxcc).sort(), a.was.confirmed, a.totals.confirmed]; };
  assert.deepEqual(got(), [['223'], 0, 1], 'LoTW unless asked');
  assert.deepEqual(got('lotw'), got());
  assert.deepEqual(got('qrz'), [['230', '291'], 1, 2]);
  assert.deepEqual(got('both'), [['223', '230', '291'], 1, 3]);
});

test('awards: VUCC goals: 10 on 2.3 GHz, 5 above', () => {
  const log = open({ CALL: 'K9ZZA', BAND: '3CM', GRIDSQUARE: 'EN51' }, { CALL: 'K9ZZA', BAND: '9CM', GRIDSQUARE: 'EN51' }, { CALL: 'K9ZZA', BAND: '6CM', GRIDSQUARE: 'EN51' }, { CALL: 'K9ZZA', BAND: '13CM', GRIDSQUARE: 'EN51' });
  const v = awards(log, 'home').vucc;
  assert.deepEqual(['13CM', '9CM', '6CM', '3CM'].map((b) => v[b]?.goal), [10, 5, 5, 5]);
});

test('state: one answer for every page', async () => {
  const log = open();
  looked(log, 'K3ABX', { state: 'HI', dxcc: 291 });
  looked(log, 'K9ZZA', { state: 'IL', dxcc: 291, grid: 'EN51aa' });
  looked(log, 'W3ZZC', { state: 'DC', dxcc: 291 });
  assert.equal(stateOf(log, 'K3ABX/4').state, null, 'portable: not at home');
  assert.equal(stateOf(log, 'K9ZZA').state, 'IL');
  assert.equal(stateOf(log, 'K9ZZA', { grid: 'DM79' }).state, null, 'sent from far away');
  assert.equal(stateOf(log, 'W3ZZC').state, 'MD', 'DC counts for Maryland');
  assert.equal(usState('dc'), 'MD');
  assert.equal(stateOf(log, 'KL7ZZ').state, 'AK');
  assert.equal(stateOf(log, 'KH6ZZ').state, 'HI');
  assert.equal(stateOf(log, 'KL7ZZ', { location: 'US-TN' }).state, 'TN');
  assert.equal(stateOf(log, 'KL7ZZ', { location: 'US-TN' }).dxcc, 291);
  // a park in two states, or an unknown one, says nothing
  assert.equal(stateOf(log, 'W9ZZB', { location: 'US-NC,US-TN' }).state, null);
  const app = createApp({ stations: log.stationList, dbPath: ':memory:' } as unknown as Config, log).listen(0, '127.0.0.1');
  await new Promise((r) => app.once('listening', r));
  try {
    const get = async (q: string) => (await fetch(`http://127.0.0.1:${(app.address() as AddressInfo).port}/api/awards/place?${q}`)).json() as Promise<{ state: string | null }>;
    assert.equal((await get('call=K3ABX/4')).state, null);
    assert.equal((await get('call=W3ZZC')).state, 'MD');
  } finally { app.close(); }
});

test('awards: Alaska and Hawaii count as states with their zone, DC as Maryland', () => {
  const log = open({ CALL: 'KL7ZZ', DXCC: '6' }, { CALL: 'KH6ZZ' }, { CALL: 'W3ZZC', DXCC: '291', STATE: 'DC' });
  const a = awards(log, 'home');
  assert.deepEqual(a.was.states.map((s) => s.state).sort(), ['AK', 'HI', 'MD']);
  assert.deepEqual(a.waz.zones.map((z) => z.zone).sort((x, y) => x - y), [1, 5, 31]);
});

test('needed: a new lookup shows at once in Spots and Digital', () => {
  const log = open({ CALL: 'K9ZZA', DXCC: '291', STATE: 'IL' });
  const w = new Worked();
  w.refresh(log, true);
  const state = () => w.awards(spot('W8ZZD')).state;
  assert.equal(state(), undefined);
  assert.ok(!whyFor(log, 'W8ZZD', '20M', null).some((x) => x.kind === 'state'));
  looked(log, 'W8ZZD', { state: 'OH', dxcc: 291 });
  lookupChanged(log); // the lookup feature says so when it saves one
  w.refresh(log, true);
  assert.equal(state(), 'OH');
});

test('digital: the DC chip says Maryland, 60 m gives no country or state', () => {
  const log = open({ CALL: 'K9ZZA', DXCC: '291', STATE: 'IL' });
  looked(log, 'W3ZZC', { state: 'DC', dxcc: 291 });
  assert.ok(whyFor(log, 'W3ZZC', '20M', null).some((x) => x.text === 'New state: Maryland'));
  assert.deepEqual(whyFor(log, 'W3ZZC', '60M', null).filter((x) => x.kind === 'state' || x.kind === 'entity'), []);
});

test('needed: no 60 m, no mode, a KL7 in a Tennessee park is the USA', () => {
  const log = open({ CALL: 'K9ZZA', DXCC: '291', STATE: 'IL' });
  useResolver(log);
  try {
    const w = new Worked();
    w.refresh(log, true);
    assert.equal(w.needed(spot('JA1ZZ')), 'entity');
    assert.equal(w.needed(spot('JA1ZZ', { band: '60M' })), null);
    assert.ok(!w.awards(spot('JA1ZZ', { band: '60M' })).awards.some((n) => n.award === 'DXCC' || n.award === 'WAS'));
    assert.equal(w.needed(spot('W9ZZB', { mode: 'CW' })), null);
    assert.equal(w.needed(spot('KL7ZZ')), 'entity');
    assert.equal(w.needed(spot('KL7ZZ', { location: 'US-TN' })), null);
    // a ship has no entity, not the one its prefix looks like
    assert.equal(entityOf('JA1ZZ/MM'), null);
  } finally { useResolver(null); }
});

test('spots: one that says QRT takes the station off; RR73 is no grid', () => {
  const b = new SpotBuffer();
  b.add(spot('K9ZZA'));
  b.add(spot('W8ZZD'));
  b.add(spot('K9ZZA', { source: 'pota', comment: 'QRT, thanks', time: '2026-01-01T00:05:00.000Z' }));
  assert.deepEqual(b.list().map((s) => s.call), ['W8ZZD']);
  b.add(spot('W8ZZD', { comment: 'not QRT yet' }));
  b.add(spot('K9ZZB', { comment: 'QRT soon' }));
  assert.equal(b.size, 2);
  assert.equal(commentGrid('N0CALL K9ZZA RR73'), undefined);
  assert.equal(commentGrid('RR73 EN52'), 'EN52');
});

test('dxcc: Canadian zones, Lord Howe and Macquarie when the file leaves them out', () => {
  const r = (c: string) => resolveCall(open(), c);
  assert.equal(r('VO2ZZ')!.cqz, 2);
  assert.equal(r('VE7ZZ')!.cqz, 3);
  assert.equal(r('VY1ZZ')!.cqz, 1);
  const std = new Cty('VE,Canada,1,NA,5,9,44.35,78.75,5.0,VA VE VO VO2(2)[9] VY;\nVK9N,Norfolk Island,189,OC,32,60,-29.03,-167.93,-11.5,VK9 VK9N;\nVK9L,Lord Howe Island,147,OC,30,60,-31.55,-159.08,-10.5,=VK9LZZ;\nVK0M,Macquarie Island,153,OC,30,60,-54.6,-158.88,-10.0,=VK0MZZ;\n' as never);
  assert.equal(std.resolve('VK9LA')!.dxcc, 147);
  assert.equal(std.resolve('VK0MA')!.dxcc, 153);
  assert.deepEqual(['VO2ZZ', 'VE3ZZ', 'VA7ZZ', 'VE2ZZ'].map((c) => std.resolve(c)!.cqz), [2, 4, 3, 5]);
});

test('nets: "except 2nd", and ordinals that belong to their own day', () => {
  const on = (t: string) => Array.from({ length: 31 }, (_, i) => `2026-12-${String(i + 1).padStart(2, '0')}`).filter((d) => ruleOn(parseRule(t), d)).map((d) => Number(d.slice(8)));
  assert.deepEqual(on('Tue except 2nd'), [1, 15, 22, 29]);
  assert.deepEqual(on('Tuesdays except last'), [1, 8, 15, 22]);
  assert.deepEqual(on('1st Mon & 3rd Wed'), [7, 16]);
  assert.deepEqual(on('Mon 1st & Wed 3rd'), [7, 16]);
  assert.deepEqual(on('1st & 3rd Tuesday'), [1, 15]);
});

test('sats: AO-7 offers both modes, PO-101 its tone', () => {
  const tx = (o: Record<string, unknown>) => ({ alive: true, status: 'active', type: 'Transponder', service: 'Amateur', invert: true, mode: 'USB', uplink_mode: 'LSB', ...o });
  const t = { norad: 7530, name: 'OSCAR 7 (AO-7)', line1: '1 07530U 74089B   26341.00000000', line2: '' };
  const i = satInfo(t, parseTransmitters([
    tx({ uuid: 'a', norad_cat_id: 7530, description: 'Mode A', invert: false, uplink_low: 145850000, uplink_high: 145950000, downlink_low: 29400000, downlink_high: 29500000 }),
    tx({ uuid: 'b', norad_cat_id: 7530, description: 'Mode B', uplink_low: 432125000, uplink_high: 432175000, downlink_low: 145925000, downlink_high: 145975000 }),
    tx({ uuid: 'c', norad_cat_id: 7530, description: 'Mode B CW', uplink_low: 432125000, uplink_high: 432175000, downlink_low: 145925000, downlink_high: 145975000, mode: 'CW' }),
  ]));
  assert.equal(1 + i.also!.length, 2);
  assert.deepEqual([i.primary!.uplink!.hz, i.also![0]!.uplink!.hz].sort(), [145900000, 432150000]);
  const po = satInfo({ ...t, norad: 43678 }, parseTransmitters([tx({ uuid: 'd', norad_cat_id: 43678, type: 'Transceiver', description: 'FM voice', mode: 'FM', uplink_mode: 'FM', uplink_low: 437500000, uplink_high: null, downlink_low: 145900000, downlink_high: null, invert: false })]));
  assert.equal(uplinkTone(po.primary!.description), 141.3);
});

test('contest: when the check fails, spotting help stays hidden', async () => {
  const real = globalThis.fetch;
  globalThis.fetch = (async () => new Response('{}', { status: 500 })) as typeof fetch;
  try { assert.equal((await noSpottingHelp())?.unknown, true); } finally { globalThis.fetch = real; }
});

test('pages: labels and panels', () => {
  assert.match(needLabel({ award: 'DXCC', key: '', name: '', status: 'new', band: '20M' }), /^Country new on 20m$/);
  assert.match(src('screens/Spots.tsx'), /<HeardCard/); // asked for on Spots as well as Digital
  assert.doesNotMatch(src('screens/Spots.tsx'), /bands and modes/);
  assert.doesNotMatch(src('screens/Awards.tsx'), /By rig|Needed: /);
  assert.match(src('screens/Awards.tsx'), /Live station\{live/);
  assert.match(src('components/CallPanel.tsx'), /archive: false[\s\S]*not counted/);
  assert.match(src('components/CallPanel.tsx'), /Open in log form/);
  assert.match(src('components/Sidebar.tsx'), /x\.archive/);
  assert.match(src('screens/Nets.tsx'), /kind !== 'contest'/);
});
