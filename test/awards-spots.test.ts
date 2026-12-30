// Awards and what is needed for them, recomputed here by a second method from the seeded records themselves; the detail
// and missing routes; spot alerts; satellite payload sizes. Invented calls, grids and contacts only, no network.
import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import type { AddressInfo } from 'node:net';
import { mkdtempSync as realMkdtemp, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { awardBehind, awardMissing, awards } from '../src/extras.ts';
import { applyLotwRecord } from '../src/sync.ts';
import { importAdifText } from '../src/importer.ts';
import { writeAdif } from '../src/adif.ts';
import { createApp } from '../src/server.ts';
import { applySchemas } from '../src/features/index.ts';
import { AwardNeeds, parkState } from '../src/features/spots/needs.ts';
import { querySpots, seedSpots, useResolver, Worked, type Spot } from '../src/features/spots.ts';
import { storeTle, storeTransmitters } from '../src/features/sats.ts';
import { neededAlerts, ALERT_EVERY_MS } from '../web/src/components/spots/alerts.ts';
import { needLabel } from '../web/src/components/spots/needs.ts';
import { logFormUrl, spotLogUrl } from '../web/src/components/spots/links.ts';
import { unassisted } from '../web/src/components/spots/contestGuard.ts';
import { netChannel, netTone, parseNetFreq } from '../web/src/components/nets/netFreq.ts';
import { passRecord } from '../web/src/components/sats/passRecord.ts';
import type { Spot as WebSpot } from '../web/src/api/spots.ts';
import type { SatInfo } from '../web/src/api/sats.ts';
import type { Session } from '../web/src/api/contest.ts';

// Every folder this file makes is removed when the file's tests end.
const madeDirs: string[] = [];
const mkdtempSync = (prefix: string): string => {
  const d = realMkdtemp(prefix);
  madeDirs.push(d);
  return d;
};
after(() => {
  for (const d of madeDirs) rmSync(d, { recursive: true, force: true });
});

process.env.W1GIV_CTY_URL = 'off';
const YAML = readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8');

interface Rec { f: Record<string, string>; home: boolean; qsl: boolean; busted: boolean }
const STATES = ['CA', 'TX', 'OH', 'MI', 'WA', 'ME', 'WY', 'IL'];
const FOREIGN: [string, string, string][] = [['G', '223', '14'], ['DL', '230', '14'], ['JA', '339', '25'], ['VK2', '150', '30'], ['ZS', '462', '38'], ['PY', '108', '11'], ['VE3', '1', '4']];
const ZONE: Record<string, string> = { CA: '3', TX: '4', OH: '4', MI: '4', WA: '3', ME: '5', WY: '4', IL: '4' };

function seeded() {
  let seed = 42;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
  const pick = <T,>(a: T[]) => a[Math.floor(rnd() * a.length)]!;
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-aw-'));
  const stations = parseStations(YAML);
  const log = new Log(join(dir, 'log.db'), stations);
  applySchemas(log);
  const recs: Rec[] = [];
  for (let i = 0; i < 220; i++) {
    // the archived years reach entities and states the live ones never do, so pooling would show
    const home = rnd() < 0.4, busted = rnd() < 0.1;
    const us = rnd() < 0.5, st = pick(home ? STATES.slice(0, 5) : STATES);
    const [pfx, dxcc, zone] = us ? ['K9', '291', ZONE[st]!] : pick(home ? FOREIGN.slice(0, 4) : FOREIGN);
    const t = new Date(Date.parse(home ? '2024-03-01' : '2020-03-01') + i * 3600_000 * 5);
    const L = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';
    recs.push({ home, busted, qsl: rnd() < 0.5, f: {
      CALL: `${pfx}${/\d$/.test(pfx!) ? '' : '5'}${L[i % 26]}${L[Math.floor(i / 26)]}Z`, QSO_DATE: t.toISOString().slice(0, 10).replace(/-/g, ''), TIME_ON: t.toISOString().slice(11, 19).replace(/:/g, ''),
      BAND: pick(['40M', '20M', '6M']), MODE: pick(['CW', 'SSB', 'FT8']), DXCC: dxcc!, CQZ: zone!, STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: home ? 'DM79wa' : 'FN42aa',
      GRIDSQUARE: pick(['EN53', 'EM12', 'FN42', 'CM87']), ...(us ? { STATE: st } : {}), ...(busted ? { APP_W1GIV_BUSTED: 'Y' } : {}),
    } });
  }
  importAdifText(log, writeAdif(recs.map((r) => r.f)), 'import:seed.adi');
  for (const r of recs) if (r.qsl) applyLotwRecord(log, { ...r.f, APP_LOTW_OWNCALL: 'N0CALL', APP_LOTW_MODEGROUP: r.f.MODE === 'SSB' ? 'PHONE' : r.f.MODE === 'CW' ? 'CW' : 'DATA', QSL_RCVD: 'Y', QSLRDATE: r.f.QSO_DATE! });
  const cfg = { callsign: 'N0CALL', stations, dataDir: dir } as unknown as Config;
  return { log, cfg, recs };
}

/** The second method: plain sets from the records as they were made. */
function byHand(recs: Rec[], home: boolean) {
  const mine = recs.filter((r) => r.home === home && !r.busted);
  const set = (k: (r: Rec) => string | undefined, qsl: boolean) => new Set(mine.filter((r) => !qsl || r.qsl).map(k).filter((x): x is string => !!x));
  const both = (k: (r: Rec) => string | undefined) => ({ w: set(k, false), c: set(k, true) });
  return {
    dxcc: both((r) => r.f.DXCC), dxccBand: both((r) => `${r.f.DXCC}|${r.f.BAND}`), state: both((r) => r.f.STATE), zone: both((r) => r.f.CQZ),
    grid: both((r) => (r.f.BAND === '6M' ? r.f.GRIDSQUARE : undefined)),
  };
}
const sorted = (x: Iterable<string>) => [...x].sort();

async function withApp(log: Log, cfg: Config, fn: (get: (p: string) => Promise<{ status: number; body: any; bytes: number }>) => Promise<void>) {
  const server = createApp(cfg, log).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  const at = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  try {
    await fn(async (p) => { const r = await fetch(at + p); const t = await r.text(); return { status: r.status, body: JSON.parse(t), bytes: t.length }; });
  } finally { server.closeAllConnections(); await new Promise((r) => server.close(r)); }
}

test('awards: DXCC, states, zones and grids equal a count by hand, live and archived each on their own', () => {
  const { log, recs } = seeded();
  for (const [station, home] of [[undefined, true], ['oldqth', false]] as const) {
    const a = awards(log, station), h = byHand(recs, home);
    assert.ok(h.dxcc.w.size >= 4 && h.state.w.size >= 4 && h.dxcc.w.size > h.dxccBand.w.size / 4, 'the seed covers something');
    assert.deepEqual(sorted(a.dxcc.entities.map((e) => e.dxcc)), sorted(h.dxcc.w));
    assert.deepEqual(sorted(a.dxcc.entities.filter((e) => e.confirmed).map((e) => e.dxcc)), sorted(h.dxcc.c));
    assert.deepEqual(sorted(a.dxcc.entities.flatMap((e) => e.bands.map((b) => `${e.dxcc}|${b}`))), sorted(h.dxccBand.w));
    assert.deepEqual(sorted(a.dxcc.entities.flatMap((e) => e.confirmedBands.map((b) => `${e.dxcc}|${b}`))), sorted(h.dxccBand.c));
    assert.deepEqual(sorted(a.was.states.map((s) => s.state)), sorted(h.state.w));
    assert.deepEqual(sorted(a.was.states.filter((s) => s.confirmed).map((s) => s.state)), sorted(h.state.c));
    assert.deepEqual(sorted(a.waz.zones.map((z) => String(z.zone))), sorted(h.zone.w));
    assert.deepEqual(sorted(a.waz.zones.filter((z) => z.confirmed).map((z) => String(z.zone))), sorted(h.zone.c));
    assert.deepEqual(sorted(a.vucc['6M']!.grids.map((g) => g.grid)), sorted(h.grid.w));
    assert.equal(a.totals.qsos, recs.filter((r) => r.home === home && !r.busted).length);
  }
  // the archive alone has more, so nothing of it leaked into the live counts
  assert.ok(byHand(recs, false).dxcc.w.size > byHand(recs, true).dxcc.w.size);
});

test('needs: new, worked and confirmed for every entity, state and zone equal the count by hand', () => {
  const { log, recs } = seeded();
  const h = byHand(recs, true), n = new AwardNeeds(awards(log));
  const want = (x: { w: Set<string>; c: Set<string> }, k: string) => (x.c.has(k) ? undefined : x.w.has(k) ? 'unconfirmed' : 'new');
  for (const [, dxcc] of [...FOREIGN, ['K', '291']]) {
    for (const band of ['40M', '20M', '6M', '15M']) {
      const got = n.of({ dxcc: Number(dxcc), entity: 'X', state: null, zone: null, grid: null, band });
      assert.equal(got.find((g) => !g.band)?.status, want(h.dxcc, dxcc!), `${dxcc}`);
      const onBand = got.find((g) => g.band);
      if (!h.dxcc.w.has(dxcc!)) assert.equal(onBand, undefined, 'a new entity is said once');
      else if (!h.dxccBand.w.has(`${dxcc}|${band}`)) assert.equal(onBand?.status, 'new');
      else if (h.dxcc.c.has(dxcc!)) assert.equal(onBand?.status, want(h.dxccBand, `${dxcc}|${band}`));
    }
  }
  for (const st of STATES) assert.equal(n.of({ dxcc: 291, entity: 'USA', state: st, zone: null, grid: null, band: '20M' }).find((x) => x.award === 'WAS')?.status, want(h.state, st), st);
  for (let z = 1; z <= 40; z++) assert.equal(n.of({ dxcc: null, entity: null, state: null, zone: z, grid: null, band: '20M' })[0]?.status, want(h.zone, String(z)));
  for (const g of ['EN53', 'EM12', 'DM79']) {
    assert.equal(n.of({ dxcc: null, entity: null, state: null, zone: null, grid: g, band: '6M' })[0]?.status, want(h.grid, g));
    assert.equal(n.of({ dxcc: null, entity: null, state: null, zone: null, grid: g, band: '20M' }).length, 0, 'VUCC starts at 6 m');
  }
  assert.equal(n.of({ dxcc: 1, entity: 'Canada', state: 'ON', zone: null, grid: null, band: '20M' }).some((x) => x.award === 'WAS'), false, 'a Canadian province is not a state');
});

test('needs on a spot: the state from the park or the lookup cache, and nothing from a portable call', () => {
  const { log } = seeded();
  useResolver(log);
  log.db.prepare('INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, ?, 1, ?)').run('K9ZZA', 'qrz', '2026-12-01T00:00:00Z', JSON.stringify({ fields: { state: 'WY', dxcc: 291 } }));
  const w = new Worked();
  w.refresh(log, true);
  const spot = (call: string, o: Partial<Spot> = {}): Spot => ({ source: 'cluster', call, freq: 14025, band: '20M', mode: 'CW', spotter: 'N0CALL', time: '2026-12-08T12:00:00Z', comment: '', count: 1, ...o }) as Spot;
  assert.equal(w.awards(spot('K9ZZA')).state, 'WY');
  assert.ok(w.awards(spot('K9ZZA')).awards.some((n) => n.award === 'WAS' && n.key === 'WY' && n.status === 'new'), 'worked only from the archived station: still new');
  assert.equal(w.awards(spot('K9ZZA/4')).state, undefined, 'a portable is not where its license is');
  assert.equal(w.awards(spot('K9ZZA', { location: 'US-ME', source: 'pota' })).state, 'ME', 'the park wins');
  assert.equal(parkState('US-ME,US-NH'), null);
  assert.equal(w.awards(spot('K9ZZA', { mode: 'WSPR' })).awards.length, 0);
  const q = (s: string) => querySpots([spot('K9ZZA'), spot('G4ZZF', { freq: 14030 })], w, new URLSearchParams(s)).map((x) => x.call);
  assert.ok(q('award=WAS').includes('K9ZZA') && !q('award=WAS').includes('G4ZZF'));
  assert.ok(q('needed=true&status=new').includes('K9ZZA'));
  // one row per station and band: the park seen by POTA gives the cluster spot its state
  const folded = querySpots([spot('W9ZZZ'), spot('W9ZZZ', { source: 'pota', park: 'US-0001', location: 'US-WY', time: '2026-12-08T11:59:00Z' })], w, new URLSearchParams('award=WAS&status=new'));
  assert.deepEqual(folded.map((x) => [x.call, x.state]), [['W9ZZZ', 'WY']]);
});

test('behind an award: the contacts that count, the missing ones, and spots for the live station only', async () => {
  const { log, cfg, recs } = seeded();
  const live = recs.filter((r) => r.home && !r.busted);
  const ohio = live.filter((r) => r.f.STATE === 'OH');
  const b = awardBehind(log, 'state', 'oh');
  assert.equal(b.total, ohio.length);
  assert.equal(b.confirmed, ohio.some((r) => r.qsl));
  assert.equal(awardBehind(log, 'dxcc', '291', { band: '40M' }).total, live.filter((r) => r.f.DXCC === '291' && r.f.BAND === '40M').length);
  assert.equal(awardBehind(log, 'grid', 'EN53').total, live.filter((r) => r.f.GRIDSQUARE === 'EN53' && r.f.BAND === '6M').length);
  assert.equal(awardBehind(log, 'state', 'WY').total, 0, 'only the archived station worked Wyoming');
  assert.ok(awardBehind(log, 'state', 'WY', { station: 'oldqth' }).total > 0);
  const m = awardMissing(log);
  assert.ok(m.states.includes('WY') && !m.states.includes('OH'));
  assert.equal(m.states.length, 50 - byHand(recs, true).state.w.size);
  const worked = byHand(recs, true).dxcc.w;
  assert.ok(m.entities.length > 5 && m.entities.every((e) => !worked.has(e.dxcc)));
  assert.equal(new Set(m.entities.map((e) => e.dxcc)).size, m.entities.length);

  seedSpots([{ call: 'G4ZZF', freq: 14025, mode: 'CW', source: 'cluster', time: new Date().toISOString() }]);
  await withApp(log, cfg, async (get) => {
    const d = await get('/api/awards/detail?kind=dxcc&key=223');
    assert.equal(d.body.live, true);
    assert.deepEqual(d.body.spots.map((s: { call: string }) => s.call), ['G4ZZF']);
    assert.deepEqual((await get('/api/awards/detail?kind=dxcc&key=223&band=40M')).body.spots, []);
    const old = await get('/api/awards/detail?kind=dxcc&key=223&station=oldqth');
    assert.equal(old.body.live, false);
    assert.deepEqual(old.body.spots, [], 'spots are only for the live station');
    assert.equal((await get('/api/awards/detail?kind=planet&key=1')).status, 400);
    assert.equal((await get('/api/awards/missing')).body.entities.length, m.entities.length);
    assert.deepEqual((await get(`/api/contest/match?title=${encodeURIComponent('CQ Worldwide DX Contest, SSB')}`)).body.mode, 'PH');
    assert.equal((await get('/api/contest/match?title=Nothing%20Known%20Cup')).body.def, 'GENERIC');
  });
});

test('satellites: the pass list without paths is small, the next pass is one pass, the path comes on its own, the old call is unchanged', async () => {
  const { log, cfg } = seeded();
  const lines = ['1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993', '2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736'];
  // epoch near now, so SGP4 is inside its range whenever the test runs
  const d = new Date(), doy = (Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()) - Date.UTC(d.getUTCFullYear(), 0, 0)) / 86400_000;
  const l1 = lines[0]!.slice(0, 18) + `${String(d.getUTCFullYear()).slice(2)}${String(doy).padStart(3, '0')}.00000000` + lines[0]!.slice(32, 68);
  // its checksum: the digits, a minus counting one, modulo 10
  const sum = [...l1].reduce((a, c) => a + (c === '-' ? 1 : /\d/.test(c) ? Number(c) : 0), 0) % 10;
  storeTle(log, Array.from({ length: 20 }, (_, i) => ({ norad: i ? 90000 + i : 25544, name: i ? `TEST ${i}` : 'ISS (ZARYA)', line1: l1 + sum, line2: lines[1]! })), new Date());
  storeTransmitters(log, [], new Date());
  await withApp(log, cfg, async (get) => {
    const full = await get('/api/sats/passes?hours=24'), slim = await get('/api/sats/passes?hours=24&track=0'), next = await get('/api/sats/next?minEl=0&active=1');
    assert.equal(slim.body.passes.length, full.body.passes.length);
    assert.ok(full.body.passes[0].track.length > 2, 'without track=0 the reply is what it always was');
    assert.equal(slim.body.passes[0].track, undefined);
    assert.ok(slim.bytes * 5 < full.bytes, `${slim.bytes} of ${full.bytes} bytes`);
    assert.ok(slim.bytes / slim.body.passes.length < 450, `${slim.bytes / slim.body.passes.length} bytes a pass`);
    assert.ok(next.bytes < 600, `${next.bytes} bytes for the next pass`);
    assert.equal(next.body.pass.norad, 25544);
    const on = (await get('/api/sats/passes?hours=24&track=0&active=1')).body.passes;
    assert.ok(on.length > 0 && on.every((p: { norad: number }) => p.norad === 25544));
    const p = full.body.passes[0];
    const t = await get(`/api/sats/passes/track?norad=${p.norad}&aos=${encodeURIComponent(p.aos)}`);
    assert.deepEqual(t.body.track, p.track);
    assert.equal((await get('/api/sats/passes/track?norad=1&aos=2026-01-01T00:00:00Z')).status, 404);
    assert.equal((await get('/api/sats/passes/track?norad=1')).status, 400);
  });
});

test('spot alerts: a new entity or state a radio can work, once per call and band an hour', () => {
  const now = Date.parse('2026-12-08T12:00:00Z');
  const rigs = [{ kind: 'transceiver' as const, bands: ['20m', '40m'], modes: ['SSB', 'CW'] }];
  const s = (call: string, o: Partial<WebSpot> = {}) => ({ call, freq: 14025, band: '20M', mode: 'CW', time: new Date(now - 60_000).toISOString(), awards: [{ award: 'DXCC', key: '165', name: 'Mauritius', status: 'new' }], ...o }) as WebSpot;
  const run = (l: WebSpot[], shown = {}, at = now) => neededAlerts(l, rigs, shown, at);
  const first = run([s('3B8ZZA')]);
  assert.equal(first.alerts.length, 1);
  assert.match(first.alerts[0]!.title, /3B8ZZA.*new DXCC, Mauritius/);
  assert.equal(run([s('3B8ZZA')], first.shown).alerts.length, 0, 'the same call and band waits');
  assert.equal(run([s('3B8ZZA', { band: '40M' })], first.shown).alerts.length, 1, 'another band does not');
  const later = now + ALERT_EVERY_MS;
  assert.equal(run([s('3B8ZZA', { time: new Date(later).toISOString() })], first.shown, later).alerts.length, 1, 'again after an hour');
  assert.equal(run([s('3B8ZZA', { band: '2M', mode: 'FM' })]).alerts.length, 0, 'no radio works it');
  assert.equal(run([s('3B8ZZA', { time: new Date(now - 20 * 60_000).toISOString() })]).alerts.length, 0, 'stale');
  for (const n of [{ award: 'DXCC', status: 'unconfirmed' }, { award: 'DXCC', status: 'new', band: '20M' }, { award: 'WAZ', status: 'new' }]) {
    assert.equal(run([s('3B8ZZA', { awards: [{ key: '1', name: 'x', ...n }] as WebSpot['awards'] })]).alerts.length, 0);
  }
  const many = run(['A1A', 'A2A', 'A3A', 'A4A', 'A5A'].map((c) => s(c)));
  assert.equal(many.alerts.length, 1);
  assert.match(many.alerts[0]!.title, /^5 needed stations/);
  assert.equal(Object.keys(many.shown).length, 5);
  assert.equal(needLabel({ award: 'WAS', key: 'OH', name: 'OH', status: 'new' }), 'New state OH');
  assert.equal(needLabel({ award: 'WAS', key: 'OH', name: 'OH', status: 'unconfirmed' }), 'OH not confirmed');
});

test('links: the log form, a not-assisted contest log', () => {
  assert.equal(logFormUrl({ call: 'k9zza', hz: 14_025_000.4, mode: 'cw' }), '/?call=K9ZZA&freq=14.025&mode=CW');
  assert.equal(logFormUrl({}), '/');
  assert.equal(spotLogUrl({ call: 'K9ZZA', freq: 14075.2, mode: 'FT8' }), '/?call=K9ZZA&freq=14.074&mode=FT8');
  const now = Date.parse('2026-12-08T12:00:00Z');
  const ses = (o: Partial<Session>) => [{ id: 1, title: 'Test', category: { assisted: 'NON-ASSISTED' }, startedAt: '2026-12-08T10:00:00Z', endedAt: null, ...o } as Session];
  assert.ok(unassisted(ses({}), now));
  assert.equal(unassisted(ses({ category: { assisted: 'ASSISTED' } }), now), undefined);
  assert.equal(unassisted(ses({ endedAt: '2026-12-08T11:00:00Z' }), now), undefined);
  assert.equal(unassisted(ses({ startedAt: '2026-11-01T10:00:00Z' }), now), undefined, 'one left open long ago hides nothing');
});

test('nets: a frequency in words becomes one the radio can be set to', () => {
  const f = (t: string, m?: string) => { const x = parseNetFreq(t, m); return x && [x.mhz, x.mode]; };
  assert.deepEqual(f('146.940 - PL 103.5'), [146.94, 'FM']);
  assert.deepEqual(f('3.860 LSB'), [3.86, 'LSB']);
  assert.deepEqual(f('3860 kHz'), [3.86, 'LSB']);
  assert.deepEqual(f('14.290', 'SSB'), [14.29, 'USB']);
  assert.deepEqual(f('28.450'), [28.45, 'USB']);
  assert.deepEqual(f('144.205'), [144.205, 'USB']);
  assert.equal(f('EchoLink 12345'), null);
  assert.equal(f('Zoom'), null);
});

test('log a pass: what LoTW needs to match a satellite contact', () => {
  const iss: SatInfo = { norad: 25544, sat: 'ISS', name: 'ISS', epoch: '', kind: 'FM', mode: 'FM', transmitters: 1, active: true, primary: { description: '', invert: false, uplink: { hz: 145_990_000, mode: 'FM' }, downlink: { hz: 437_800_000, mode: 'FM' } } };
  const now = new Date('2026-12-08T00:05:00Z');
  const base = { sat: iss, call: 'k9zza', grid: 'DM79', mode: 'FM', time: '', sent: '59', rcvd: '59', now };
  const r = passRecord(base);
  assert.ok('rec' in r);
  assert.deepEqual([r.rec.CALL, r.rec.BAND, r.rec.BAND_RX, r.rec.FREQ, r.rec.FREQ_RX, r.rec.PROP_MODE, r.rec.SAT_NAME], ['K9ZZA', '2M', '70CM', '145.990000', '437.800000', 'SAT', 'ARISS']);
  const late = passRecord({ ...base, time: '23:58' });
  assert.ok('rec' in late && late.rec.QSO_DATE === '20261207' && late.rec.TIME_ON === '235800', 'a time later than now is yesterday');
  const lin = passRecord({ ...base, mode: 'SSB', sat: { ...iss, sat: 'RS-44', kind: 'Linear' } });
  assert.ok('rec' in lin && lin.rec.FREQ === undefined && lin.rec.SAT_NAME === 'RS-44', 'no invented exact frequency');
  assert.ok('error' in passRecord({ ...base, call: '' }) && 'error' in passRecord({ ...base, time: '25:00' }) && 'error' in passRecord({ ...base, grid: 'ZZ' }));
  assert.ok('error' in passRecord({ ...base, sat: { ...iss, primary: undefined } }));
});

test('a net tunes to the channel that holds it: frequency, FM, and the tone when the net lists one', () => {
  assert.equal(netTone('147.120+ · 123.0 Hz'), 123);
  assert.equal(netTone('146.940 - PL 103.5'), 103.5);
  assert.equal(netTone('3.860 LSB'), null);
  const mem = (freq: number, mode: string, tone: number | null, label: string, rig = 1) => ({ freq, mode, tone, toneMode: tone ? 'Tone' : '', radios: [{ rig, label }] });
  const mems = [mem(147_120_000, 'FM', 100, 'A03'), mem(147_120_000, 'FM', 123, 'A40'), mem(147_000_000, 'FM', 100, 'A10'), mem(7_258_000, 'LSB', null, 'C01'), mem(147_000_000, 'FM', 100, '007', 2)];
  const ch = (text: string, rig = 1) => netChannel(parseNetFreq(text)!, mems, rig);
  assert.equal(ch('147.120+ · 123.0 Hz'), 'A40', 'the tone picks the repeater');
  assert.equal(ch('147.120+ · 100.0 Hz'), 'A03');
  assert.equal(ch('147.120+'), null, 'two repeaters on the frequency and no tone: neither');
  assert.equal(ch('147.120+ · 88.5 Hz'), null, 'a tone no channel holds: another repeater');
  assert.equal(ch('147.000+'), 'A10', 'one channel, no tone listed');
  assert.equal(ch('147.000+', 2), '007', 'on the active rig only');
  assert.equal(ch('7.258'), 'C01');
  assert.equal(ch('7.258 · AM'), null, 'an AM net is not the LSB channel');
});
