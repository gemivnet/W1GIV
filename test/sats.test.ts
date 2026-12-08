// Satellite passes, transmitters and Doppler. No network: elements and SatNOGS rows are fixture text below, the
// observer is the invented sample grid EN52wa.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseStations } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import {
  doppler, findPasses, kindOf, parseTle, parseTransmitters, primaryTransmitter, refresh, sats, shortName, type Pass,
} from '../src/features/sats.ts';
import { gridToLatLon } from '../src/geo.ts';
import type { Config } from '../src/config.ts';

// Public orbital elements (CelesTrak amateur group, epoch early December 2026).
const TLE = `ISS (ZARYA)
1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993
2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736
SAUDISAT 1C (SO-50)
1 27607U 02058C   26341.97679363  .00001109  00000+0  14808-3 0  9997
2 27607  64.5526 311.1533 0065983 230.2116 129.3170 14.83390102290235
ES'HAIL 2
1 43700U 18090A   26340.96903829  .00000160  00000+0  00000+0 0  9998
2 43700   0.0165  45.4473 0002139 260.4289 144.5548  1.00275961 29419
garbage line
`;

const TX = [
  { uuid: 'a', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transceiver', service: 'Amateur', description: 'Mode V/U FM - Voice Repeater', uplink_low: 145990000, uplink_high: null, uplink_mode: 'FM', downlink_low: 437800000, downlink_high: null, mode: 'FM', invert: false },
  { uuid: 'b', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transmitter', service: 'Amateur', description: 'Mode U - SSTV', uplink_low: null, uplink_high: null, uplink_mode: null, downlink_low: 437800000, downlink_high: 437800000, mode: 'SSTV', invert: false },
  { uuid: 'c', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transceiver', service: 'Unknown', description: 'Mode V APRS', uplink_low: 145825000, uplink_high: null, uplink_mode: 'AFSK', downlink_low: 145825000, downlink_high: null, mode: 'AFSK', invert: false },
  { uuid: 'd', alive: true, status: 'active', norad_cat_id: 44909, type: 'Transponder', service: 'Amateur', description: 'Mode V/U - Transponder', uplink_low: 145935000, uplink_high: 145995000, uplink_mode: 'LSB', downlink_low: 435610000, downlink_high: 435670000, mode: 'USB', invert: true },
  { uuid: 'e', alive: false, status: 'active', norad_cat_id: 27607, type: 'Transceiver', service: 'Amateur', description: 'dead', uplink_low: 1, downlink_low: 2, mode: 'FM' },
  { uuid: 'f', alive: true, status: 'inactive', norad_cat_id: 27607, type: 'Transceiver', service: 'Amateur', description: 'off', uplink_low: 1, downlink_low: 2, mode: 'FM' },
];

const obs = gridToLatLon('EN52wa')!;
const T0 = Date.parse('2026-12-08T12:00:00Z');

test('TLE text parses into element sets, skipping junk', () => {
  const list = parseTle(TLE);
  assert.deepEqual(list.map((t) => t.norad), [25544, 27607, 43700]);
  assert.equal(list[0]!.name, 'ISS (ZARYA)');
});

test('short names are what operators say', () => {
  assert.equal(shortName('ISS (ZARYA)'), 'ISS');
  assert.equal(shortName('SAUDISAT 1C (SO-50)'), 'SO-50');
  assert.equal(shortName('GREENCUBE (IO-117)'), 'IO-117');
  assert.equal(shortName('RS-44 & BREEZE-KM R/B'), 'RS-44');
  assert.equal(shortName('TEVEL2-4'), 'TEVEL2-4');
});

test('ISS passes over the sample grid are physically sensible', () => {
  const iss = parseTle(TLE)[0]!;
  const passes = findPasses(iss, obs, T0, T0 + 24 * 3600_000);
  assert.ok(passes.length >= 3 && passes.length <= 8, `${passes.length} passes`);
  let last = 0;
  for (const p of passes) {
    const [a, c, l] = [Date.parse(p.aos), Date.parse(p.tca), Date.parse(p.los)];
    assert.ok(a < c && c < l, p.id);
    assert.ok(a > last, 'passes do not overlap');
    last = l;
    assert.ok(p.durationS > 60 && p.durationS < 12 * 60, `${p.durationS} s`);
    assert.ok(p.maxEl > 0 && p.maxEl <= 90);
    assert.equal(p.track[0]!.t, p.aos);
    assert.equal(p.track.at(-1)!.t, p.los);
    assert.ok(p.track.every((s, i) => i === 0 || Date.parse(s.t) - Date.parse(p.track[i - 1]!.t) <= 30_000));
    assert.ok(Math.max(...p.track.map((s) => s.el)) <= p.maxEl + 0.1, 'refined peak is the highest point');
    // Approaching at AOS, receding at LOS, at roughly orbital speed.
    assert.ok(p.track[0]!.rr < -3 && p.track[0]!.rr > -8, `${p.track[0]!.rr}`);
    assert.ok(p.track.at(-1)!.rr > 3 && p.track.at(-1)!.rr < 8);
  }
  const high = findPasses(iss, obs, T0, T0 + 24 * 3600_000, { minEl: 30 });
  assert.ok(high.every((p) => p.maxEl >= 30));
  assert.ok(high.length < passes.length);
});

test('a pass in progress keeps its real AOS', () => {
  const iss = parseTle(TLE)[0]!;
  const p = findPasses(iss, obs, T0, T0 + 24 * 3600_000)[0]!;
  const mid = Date.parse(p.tca);
  const again = findPasses(iss, obs, mid, mid + 3600_000)[0]!;
  assert.equal(again.aos, p.aos);
});

test('a geostationary satellite never rises or sets, so it has no passes', () => {
  assert.deepEqual(findPasses(parseTle(TLE)[2]!, obs, T0, T0 + 24 * 3600_000), []);
});

test('Doppler from range rate', () => {
  // Approaching at 7 km/s: a 436.795 MHz downlink is heard about 10.2 kHz high; transmit the uplink about 3.4 kHz low.
  assert.equal(Math.round(doppler(436_795_000, -7, 'down') - 436_795_000), 10_199);
  assert.equal(Math.round(doppler(145_850_000, -7, 'up') - 145_850_000), -3_405);
  assert.ok(doppler(145_850_000, 7, 'up') > 145_850_000);
});

test('SatNOGS transmitters: dead ones dropped, the voice repeater preferred', () => {
  const list = parseTransmitters(TX);
  assert.deepEqual(list.map((t) => t.uuid), ['a', 'b', 'c', 'd']);
  const iss = primaryTransmitter(list.filter((t) => t.norad === 25544))!;
  assert.equal(iss.uuid, 'a');
  assert.equal(kindOf(iss), 'FM');
  const rs44 = primaryTransmitter(list.filter((t) => t.norad === 44909));
  assert.equal(kindOf(rs44), 'Linear');
  assert.equal(kindOf(undefined), 'Other');
  assert.deepEqual(parseTransmitters({ detail: 'nope' }), []);
});

test('refresh stores elements and transmitters, then waits 12 h and a day', async () => {
  const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const calls: string[] = [];
  const fake = (async (url: string | URL) => {
    calls.push(String(url));
    return String(url).includes('celestrak') ? new Response(TLE) : new Response(JSON.stringify(TX));
  }) as typeof fetch;
  const r = await refresh(log, fake, T0);
  assert.deepEqual([r.tle, r.tx, r.errors], [3, 4, []]);
  assert.equal(calls.length, 2);
  await refresh(log, fake, T0 + 6 * 3600_000);
  assert.equal(calls.length, 2, 'nothing due yet');
  await refresh(log, fake, T0 + 13 * 3600_000);
  assert.equal(calls.length, 3, 'elements again after 12 h, transmitters not');

  // The routes, for the first non-archive station.
  const cfg = { stations } as Config;
  const route = (p: string) => sats.routes!.find((x) => x.path === p || (x.path instanceof RegExp && x.path.test(p)))!;
  process.env.W1GIV_FAKE_NOW = new Date(T0).toISOString();
  try {
    const list = (await route('/api/sats').handle({ log, cfg, url: new URL('http://x/api/sats') } as never)) as { grid: string; sats: { sat: string; kind: string; primary?: { uplink?: { hz: number } } }[] };
    assert.equal(list.grid, 'EN52wa');
    const iss = list.sats.find((s) => s.sat === 'ISS')!;
    assert.equal(iss.kind, 'FM');
    assert.equal(iss.primary?.uplink?.hz, 145_990_000);
    const res = (await route('/api/sats/passes').handle({ log, cfg, url: new URL('http://x/api/sats/passes?hours=24&minEl=10') } as never)) as { passes: Pass[] };
    assert.ok(res.passes.length > 0);
    assert.ok(res.passes.every((p) => p.maxEl >= 10));
    assert.ok(res.passes.some((p) => p.sat === 'ISS' && p.kind === 'FM' && p.mode === 'FM'));
    assert.deepEqual(res.passes.map((p) => p.aos), [...res.passes.map((p) => p.aos)].sort());
    const d = (await route('/api/sats/25544/doppler').handle({ log, cfg, url: new URL('http://x/api/sats/25544/doppler'), params: { norad: '25544' } } as never)) as { uplink: { hz: number; nominalHz: number } };
    assert.ok(Math.abs(d.uplink.hz - d.uplink.nominalHz) < 4000);
  } finally {
    delete process.env.W1GIV_FAKE_NOW;
  }
});

test('Doppler tracking: waits for AOS, retunes down and up over a fake rig, leaves PTT alone, ends at LOS', async () => {
  const { storeTle, storeTransmitters } = await import('../src/features/sats.ts');
  const { arm, minStep, rigMode } = await import('../src/features/doppler.ts');
  const { saveRig } = await import('../src/features/rigs/index.ts');
  const { RigctldError } = await import('../src/features/rigs/rigctld.ts');
  assert.equal(rigMode('FM'), 'FM');
  assert.equal(rigMode('LSB'), 'LSB');
  assert.equal(minStep('USB'), 20);
  const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
  const log = new Log(':memory:', stations);
  applySchemas(log);
  storeTle(log, parseTle(TLE));
  storeTransmitters(log, parseTransmitters(TX));
  const cfg = { stations } as Config;
  const rig = saveRig(log, { name: 'Sat rig', control: 'rigctld', rigctld: '127.0.0.1:1' });
  const pass = findPasses(parseTle(TLE)[0]!, obs, T0, T0 + 24 * 3600_000)[0]!;
  const sent: string[] = [];
  let ptt = false, refuseSplit = false;
  const link = async () => ({
    command: async (cmd: string) => {
      if (cmd === 't') return { lines: [`PTT: ${ptt ? 1 : 0}`], values: {} }; // extended reply, as rigctld sends it
      if (refuseSplit && cmd.startsWith('S ')) throw new RigctldError('not available', -11);
      sent.push(cmd);
      return { lines: [], values: {} };
    },
  });
  try {
    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.aos) - 10 * 60_000).toISOString();
    const s = arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1 }, link);
    await new Promise((r) => setTimeout(r, 150));
    assert.equal(s.status, 'waiting');
    assert.equal(sent.length, 0, 'nothing tuned before AOS');
    process.env.W1GIV_FAKE_NOW = pass.tca;
    await new Promise((r) => setTimeout(r, 1300));
    assert.equal(s.status, 'tracking');
    const f = sent.find((c) => c.startsWith('F '));
    assert.ok(f && Math.abs(Number(f.slice(2)) - 437_800_000) < 12_000, `downlink near 437.8 MHz: ${f}`);
    assert.ok(sent.includes('S 1 VFOB'));
    assert.ok(sent.some((c) => c.startsWith('I ') && Math.abs(Number(c.slice(2)) - 145_990_000) < 5_000));
    assert.equal(s.split, true);
    // keyed up: no retune
    ptt = true;
    const n = sent.length;
    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.tca) + 60_000).toISOString();
    await new Promise((r) => setTimeout(r, 1200));
    assert.equal(sent.length, n);
    ptt = false;
    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.los) + 31_000).toISOString();
    await new Promise((r) => setTimeout(r, 1200));
    assert.equal(s.status, 'done');
    // a rig without split: downlink only, with a note
    refuseSplit = true;
    process.env.W1GIV_FAKE_NOW = pass.tca;
    const s2 = arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    await new Promise((r) => setTimeout(r, 300));
    assert.equal(s2.split, false);
    assert.match(s2.note ?? '', /only the downlink/);
    const { currentTrack } = await import('../src/features/doppler.ts');
    await currentTrack(log)!.stop();
  } finally {
    delete process.env.W1GIV_FAKE_NOW;
  }
});
