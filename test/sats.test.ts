// Satellite passes, transmitters and Doppler. No network: elements and SatNOGS rows are fixture text below, the
// observer is the invented sample grid DM79wa.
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
  { uuid: 'a', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transceiver', service: 'Amateur', description: 'Mode V/U FM - Voice Repeater CTCSS 67.0 Hz', uplink_low: 145990000, uplink_high: null, uplink_mode: 'FM', downlink_low: 437800000, downlink_high: null, mode: 'FM', invert: false },
  { uuid: 'b', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transmitter', service: 'Amateur', description: 'Mode U - SSTV', uplink_low: null, uplink_high: null, uplink_mode: null, downlink_low: 437800000, downlink_high: 437800000, mode: 'SSTV', invert: false },
  { uuid: 'c', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transceiver', service: 'Unknown', description: 'Mode V APRS', uplink_low: 145825000, uplink_high: null, uplink_mode: 'AFSK', downlink_low: 145825000, downlink_high: null, mode: 'AFSK', invert: false },
  { uuid: 'd', alive: true, status: 'active', norad_cat_id: 44909, type: 'Transponder', service: 'Amateur', description: 'Mode V/U - Transponder', uplink_low: 145935000, uplink_high: 145995000, uplink_mode: 'LSB', downlink_low: 435610000, downlink_high: 435670000, mode: 'USB', invert: true },
  { uuid: 'e', alive: false, status: 'active', norad_cat_id: 27607, type: 'Transceiver', service: 'Amateur', description: 'dead', uplink_low: 1, downlink_low: 2, mode: 'FM' },
  { uuid: 'f', alive: true, status: 'inactive', norad_cat_id: 27607, type: 'Transceiver', service: 'Amateur', description: 'off', uplink_low: 1, downlink_low: 2, mode: 'FM' },
];

const obs = gridToLatLon('DM79wa')!;
const T0 = Date.parse('2026-12-08T12:00:00Z');

// the fixtures' epoch: stored elements are used only near theirs, and these tests would otherwise end with 2027
process.env.W1GIV_FAKE_NOW = '2026-12-08T12:00:00Z';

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
    assert.equal(list.grid, 'DM79wa');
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

test('Doppler tracking: waits for AOS, aims ahead, never retunes under PTT, puts the rig back, re-arms cleanly', async () => {
  const { storeTle, storeTransmitters } = await import('../src/features/sats.ts');
  const { arm, currentTrack, minStep, rigMode, uplinkTone, PTT_FAIL_LIMIT } = await import('../src/features/doppler.ts');
  assert.equal(uplinkTone('Mode V/U FM Voice CTCSS 67.0 Hz'), 67);
  assert.equal(uplinkTone('Mode V/U - Transponder'), null);
  const { saveRig, rigHolder } = await import('../src/features/rigs/index.ts');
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
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  // A rig with two VFOs and split; the operator left it on 14.074 USB / 7.074 LSB, split off, VFO A selected
  const rigS = { cur: 'VFOA', split: '0', tx: 'VFOA', A: { f: 14_074_000, m: 'USB' }, B: { f: 7_074_000, m: 'LSB' } };
  const sent: string[] = [];
  let ptt: string | null = '0', refuseSplit = false;
  const link = async () => ({
    command: async (cmd: string) => {
      if (cmd === 't') { if (ptt === null) throw new RigctldError('not available', -11); return { lines: [`PTT: ${ptt}`], values: {} }; } // extended reply, as rigctld sends it
      if (refuseSplit && cmd.startsWith('S 1')) throw new RigctldError('not available', -11);
      sent.push(cmd);
      const [c, a, b] = cmd.split(' ');
      const v = rigS.cur === 'VFOB' ? rigS.B : rigS.A;
      if (c === 'v') return { lines: [`VFO: ${rigS.cur}`], values: { VFO: rigS.cur } };
      if (c === 's') return { lines: [`Split: ${rigS.split}`, `TX VFO: ${rigS.tx}`], values: { Split: rigS.split, 'TX VFO': rigS.tx } };
      if (c === 'V') rigS.cur = a!;
      if (c === 'S') { rigS.split = a!; rigS.tx = b!; }
      if (c === 'F') v.f = Number(a);
      if (c === 'M') v.m = a!;
      if (c === 'I') rigS.B.f = Number(a);
      if (c === 'f') return { lines: [`Frequency: ${v.f}`], values: { Frequency: String(v.f) } };
      if (c === 'm') return { lines: [`Mode: ${v.m}`, 'Passband: 0'], values: { Mode: v.m, Passband: '0' } };
      return { lines: [], values: {} };
    },
  });
  const tunes = () => sent.filter((c) => /^(F|I|M|X) /.test(c) || c === 'S 1 VFOB');
  const leftAsFound = () => {
    assert.deepEqual(rigS.A, { f: 14_074_000, m: 'USB' }, 'VFO A back');
    assert.deepEqual(rigS.B, { f: 7_074_000, m: 'LSB' }, 'VFO B back');
    assert.equal(rigS.split, '0', 'split off');
    assert.equal(rigS.cur, 'VFOA');
  };
  try {
    // a 4-character grid is refused
    const coarse = { stations: stations.map((x) => ({ ...x, grid: x.grid.slice(0, 4) })) } as Config;
    await assert.rejects(arm(coarse, log, { norad: 25544, rig: rig.id }, link), /4-character grid is up to 2 kHz off on 70 cm; set the 6-character grid in Station Profiles/);

    // too early: the rig stays free until 15 min before AOS
    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.aos) - 20 * 60_000).toISOString();
    await assert.rejects(arm(cfg, log, { norad: 25544, rig: rig.id }, link), /can be armed from 15 minutes before AOS/);
    assert.equal(rigHolder(log, rig.id), undefined);

    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.aos) - 10 * 60_000).toISOString();
    const s = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1 }, link);
    await wait(150);
    assert.equal(s.status, 'waiting');
    assert.equal(sent.length, 0, 'nothing at all is sent to the rig while waiting');
    assert.equal(rigHolder(log, rig.id), 'the Doppler tracker');
    process.env.W1GIV_FAKE_NOW = pass.tca;
    await wait(1300);
    assert.equal(s.status, 'tracking');
    assert.ok(sent.includes('s') && sent.includes('V VFOB'), 'VFO A, VFO B and split recorded at AOS');
    assert.ok(sent.includes('\\set_ctcss_tone 670') && sent.includes('\\set_func TONE 1'), `the 67.0 Hz uplink tone is set: ${sent.join(', ')}`);
    assert.equal(rigS.cur, 'VFOA', 'back on VFO A after setting the tone');
    const f = sent.find((c) => c.startsWith('F ') && Number(c.slice(2)) > 400e6)!;
    assert.ok(f && Math.abs(Number(f.slice(2)) - 437_800_000) < 12_000, `downlink near 437.8 MHz: ${f}`);
    // aimed half an interval (0.5 s) ahead of now
    const aimed = currentTrack(log)!.compute(new Date(Date.parse(pass.tca) + 500))!.down!.hz;
    assert.equal(Number(f.slice(2)), aimed);
    assert.ok(sent.includes('S 1 VFOB'));
    assert.ok(sent.some((c) => c.startsWith('I ') && Math.abs(Number(c.slice(2)) - 145_990_000) < 5_000));
    assert.equal(s.split, true);
    // keyed up: no retune
    ptt = '1';
    const n = tunes().length;
    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.tca) + 60_000).toISOString();
    await wait(1200);
    assert.equal(tunes().length, n);
    assert.equal(s.tx, true);
    // any PTT value but '0' counts as transmitting
    ptt = '2';
    await wait(1100);
    assert.equal(tunes().length, n);
    ptt = '0';
    await wait(1100);
    assert.ok(tunes().length > n, 'retunes again once receiving');
    ptt = '0';
    process.env.W1GIV_FAKE_NOW = new Date(Date.parse(pass.los) + 31_000).toISOString();
    await wait(1200);
    assert.equal(s.status, 'done');
    assert.ok(sent.includes('S 0 VFOA'));
    assert.ok(sent.includes('\\set_func TONE 0'), 'the tone is turned off again');
    leftAsFound();
    assert.equal(s.restore?.ok, true);
    assert.equal(rigHolder(log, rig.id), undefined, 'the rig is free after LOS');

    // PTT that cannot be read: the rig is not touched, and after five cycles tracking stops
    process.env.W1GIV_FAKE_NOW = pass.tca;
    ptt = null;
    sent.length = 0;
    const s3 = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    await wait(PTT_FAIL_LIMIT * 1000 + 600);
    assert.equal(s3.status, 'error');
    assert.match(s3.error!, /PTT could not be read 5 times in a row/);
    assert.deepEqual(sent, [], 'nothing at all is sent without a PTT reading');
    leftAsFound();
    ptt = '0';

    // re-arming while tracking: the old tracker stops and puts the rig back before the new one reads it
    const s4 = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    await wait(300);
    assert.equal(s4.status, 'tracking');
    sent.length = 0;
    const s5 = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    assert.equal(s4.status, 'stopped');
    for (let i = 0; i < 100 && !sent.includes('v'); i++) await wait(5); // it asks whether the rig receives first
    const restoreAt = sent.indexOf('S 0 VFOA'), readAt = sent.indexOf('v');
    assert.ok(restoreAt >= 0 && readAt > restoreAt, `old restore before the new arm reads: ${sent.join(', ')}`);
    assert.equal(sent.slice(restoreAt, readAt).filter((c) => c.startsWith('F ') && Number(c.slice(2)) > 400e6).length, 0, 'no command from the old tracker after its stop');
    await wait(300);
    // stopping: nothing after the restore
    await currentTrack(log)!.stop();
    assert.equal(s5.status, 'stopped');
    leftAsFound();
    const m = sent.length;
    await wait(1200);
    assert.equal(sent.length, m, 'a stopped tracker sends nothing more');

    // armed under a transmission: nothing is touched; stopped under one: nothing is put back
    ptt = '1'; sent.length = 0;
    const s7 = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    await wait(300);
    assert.deepEqual(sent, []); assert.equal(s7.tx, true);
    ptt = '0'; await wait(1200);
    assert.equal(s7.status, 'tracking');
    ptt = '1'; sent.length = 0;
    process.env.W1GIV_RECEIVE_WAIT_MS = '300';
    await currentTrack(log)!.stop();
    delete process.env.W1GIV_RECEIVE_WAIT_MS;
    assert.deepEqual(sent, []); assert.equal(s7.restore?.ok, false); assert.equal(s7.tx, false);
    ptt = '0'; Object.assign(rigS, { cur: 'VFOA', split: '0', tx: 'VFOA', A: { f: 14_074_000, m: 'USB' }, B: { f: 7_074_000, m: 'LSB' } });

    // retuned by hand during the pass: left on his frequency, split off, nothing else put back
    const s6 = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    await wait(300);
    assert.equal(s6.status, 'tracking');
    rigS.A.f = 14_200_000; // the operator turns the knob (and the tracker is stopped before its next retune)
    await currentTrack(log)!.stop();
    assert.equal(rigS.A.f, 14_200_000, 'his frequency stays');
    assert.equal(rigS.split, '0');
    assert.match(s6.restore!.warnings.join(' '), /retuned by hand/);
    rigS.A = { f: 14_074_000, m: 'USB' }; rigS.B = { f: 7_074_000, m: 'LSB' };

    // a rig without split: downlink only, with a note
    refuseSplit = true;
    const s2 = await arm(cfg, log, { norad: 25544, rig: rig.id, intervalS: 1, aos: pass.aos }, link);
    await wait(300);
    assert.equal(s2.split, false);
    assert.match(s2.note ?? '', /only the downlink/);
    await currentTrack(log)!.stop();
  } finally {
    delete process.env.W1GIV_FAKE_NOW;
    await currentTrack(log)?.stop();
  }
});

test('Doppler: an inverting linear transponder with no uplink mode is worked LSB up, USB down', async () => {
  const { storeTle, storeTransmitters } = await import('../src/features/sats.ts');
  const { Tracker } = await import('../src/features/doppler.ts');
  const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
  const log = new Log(':memory:', stations);
  applySchemas(log);
  storeTle(log, parseTle(TLE));
  const lin = { uuid: 'x', alive: true, status: 'active', norad_cat_id: 25544, type: 'Transponder', service: 'Amateur', description: 'Mode V/U - Transponder', uplink_low: 145935000, uplink_high: 145995000, uplink_mode: null, downlink_low: 435610000, downlink_high: 435670000, mode: 'USB', invert: true };
  storeTransmitters(log, parseTransmitters([lin]));
  const track = () => new Tracker(log, { stations } as Config, async () => ({ command: async () => ({ lines: [], values: {} }) }), () => undefined,
    { norad: 25544, sat: 'ISS', rig: 1, aos: '', los: '', maxEl: 0, offsetHz: 0, intervalS: 2 });
  const tr = track();
  const f = tr.compute(new Date(T0))!;
  assert.equal(f.up!.mode, 'LSB');
  assert.equal(f.down!.mode, 'USB');
  storeTransmitters(log, parseTransmitters([{ ...lin, invert: false }]));
  assert.equal(track().compute(new Date(T0))!.up!.mode, 'USB', 'a non-inverting one stays USB');
  // the list is a download: a pass under way keeps its frequencies, and an uplink off the satellite bands is never set
  storeTransmitters(log, parseTransmitters([{ ...lin, uplink_low: 121500000, uplink_high: 121500000 }]));
  assert.ok(Math.abs(tr.compute(new Date(T0))!.up!.hz - 145965000) < 5000, 'the pass keeps the uplink it was armed with');
  const bad = track().compute(new Date(T0))!;
  assert.equal(bad.up, null, 'the airband is never put on the transmit VFO');
  assert.ok(bad.down, 'and it is still received');
});

test('sats owned by the Rust server: Doppler and the passes follow what it writes into the log, and only then', async () => {
  const S = await import('../src/features/sats.ts');
  const { Tracker } = await import('../src/features/doppler.ts');
  const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
  const before = process.env.W1GIV_RUST_OWNS;
  try {
    for (const owned of [true, false]) {
      if (owned) process.env.W1GIV_RUST_OWNS = 'sats'; else delete process.env.W1GIV_RUST_OWNS;
      const log = new Log(':memory:', stations);
      applySchemas(log);
      S.storeTle(log, parseTle(TLE), new Date(T0));
      S.storeTransmitters(log, parseTransmitters(TX), new Date(T0));
      const tr = new Tracker(log, { stations } as Config, async () => ({ command: async () => ({ lines: [], values: {} }) }), () => undefined,
        { norad: 25544, sat: 'ISS', rig: 1, aos: '', los: '', maxEl: 0, offsetHz: 0, intervalS: 2 });
      S.allPasses(log, obs, 24, T0);
      const n = S.passComputations;
      S.allPasses(log, obs, 24, T0 + 1000);
      assert.equal(S.passComputations, n, 'nothing new in the log: nothing computed again');
      const first = tr.compute(new Date(T0))!; // after the passes, so the tracker's copy is current when the log changes
      // another process replaces the elements: the ISS gets the orbit of another satellite, and the stamp moves with it
      const other = parseTle(TLE).find((x) => x.norad !== 25544)!;
      log.db.exec('BEGIN IMMEDIATE');
      log.db.prepare('UPDATE sats_tle SET line1 = ?, line2 = ? WHERE norad = 25544').run(other.line1, other.line2);
      log.db.prepare("UPDATE sats_meta SET value = ? WHERE key = 'tle_fetched'").run(new Date(T0 + 5000).toISOString());
      log.db.exec('COMMIT');
      const next = tr.compute(new Date(T0))!;
      S.allPasses(log, obs, 24, T0 + 2000);
      if (owned) {
        assert.notEqual(next.az, first.az, 'the tracker uses the new elements');
        assert.equal(S.passComputations, n + 1, 'the passes are computed again');
      } else {
        assert.equal(next.az, first.az, 'not owned: this server is the only writer, and it did not write');
        assert.equal(S.passComputations, n);
      }
    }
  } finally {
    if (before === undefined) delete process.env.W1GIV_RUST_OWNS; else process.env.W1GIV_RUST_OWNS = before;
  }
});

test('passes are computed once per element refresh and sliced per request; curated active list and OSCAR names', async () => {
  const S = await import('../src/features/sats.ts');
  const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
  const log = new Log(':memory:', stations);
  applySchemas(log);
  S.storeTle(log, parseTle(TLE));
  S.storeTransmitters(log, parseTransmitters(TX));
  const n0 = S.passComputations;
  const day = S.allPasses(log, obs, 24, T0);
  const half = S.allPasses(log, obs, 12, T0 + 60_000);
  const three = S.allPasses(log, obs, 72, T0 + 120_000);
  assert.equal(S.passComputations, n0 + 1, 'one computation serves 12, 24 and 72 hours');
  assert.ok(half.length < day.length && day.length < three.length);
  assert.ok(half.every((p) => Date.parse(p.aos) <= T0 + 60_000 + 12 * 3600_000 && Date.parse(p.los) > T0 + 60_000));
  const direct = parseTle(TLE).flatMap((t) => findPasses(t, obs, T0, T0 + 24 * 3600_000)).map((p) => p.id).sort();
  assert.deepEqual(day.map((p) => p.id).sort(), direct, 'the slice is what a direct 24 h computation finds');
  S.storeTle(log, parseTle(TLE));
  S.allPasses(log, obs, 24, T0 + 180_000);
  assert.equal(S.passComputations, n0 + 2, 'new elements: computed again');
  // ISS and SO-50 are on the curated list; the names operators use
  assert.ok(day.every((p) => p.active === (p.norad === 25544 || p.norad === 27607)));
  assert.equal(S.satName({ norad: 43700, name: "ES'HAIL 2" }), 'QO-100');
  assert.equal(S.satName({ norad: 43678, name: 'DIWATA-2B' }), 'PO-101');
  assert.equal(S.satName({ norad: 43017, name: 'RADFXSAT (FOX-1B)' }), 'AO-91');
  process.env.SATS_ACTIVE = '27607';
  try {
    assert.equal(S.activeSet().has(25544), false);
    assert.ok(S.allPasses(log, obs, 24, T0 + 240_000).every((p) => p.active === (p.norad === 27607)));
  } finally { delete process.env.SATS_ACTIVE; }
  log.close();
});

test('an uplink is only ever an amateur satellite one', async () => {
  const { uplinkOk } = await import('../src/features/doppler.ts');
  for (const hz of [145.99e6, 435.25e6, 438e6, 29.4e6, 21.3e6, 18.1e6, 1268e6]) assert.equal(uplinkOk(hz), true, String(hz));
  for (const hz of [121.5e6, 156.8e6, 155.1e6, 162.55e6, 440e6, 432.15e6, 438.01e6, 146.94e6, 1275e6, 50.1e6, 7.1e6, 14.1e6, 40.68e6, 0, NaN, Infinity, -1]) assert.equal(uplinkOk(hz), false, String(hz));
});
