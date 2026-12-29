// Callsign lookup: local license build, callook, QRZ XML, the cache and the merge. Invented data; no network.
import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync as realMkdtemp, mkdirSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { fnv, homeCall, LicenseStore, lookupCached, lookupCall, merge, parseCallook, parseQrz, Qrz, qrzFields, titleCase } from '../src/features/lookup.ts';
import { applySchemas } from '../src/features/index.ts';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';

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

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const freshLog = () => { const l = new Log(':memory:', stations); applySchemas(l); return l; };

/** A tiny license build in the real layout: manifest + <build>/<index>/<fnv(key) % n>.json.gz. */
function makeBuild(): string {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-lic-'));
  const build = '20260101-test';
  const n = { ids: 4, places: 8 };
  const ids: Record<string, unknown[]> = {
    K0TST: [['call', '1-elm-00001', 'doe-pat', 'am', '100', 1]],
    N0OLD: [['call', '1-elm-00001', 'doe-pat', 'am', '99', 1]],
    W0CLB: [['call', '9-club-00002', 'org-example-radio-club', 'am', '200', 1]],
    K0HID: [['call', 'na-k0hid', 'roe-sam', 'am', '300', 1]],
  };
  const places: Record<string, unknown> = {
    '1-elm-00001': { b: '1-elm-00001', a: { st: '1 ELM ST', c: 'EXAMPLEVILLE', s: 'IL', z: '00001' }, people: [
      { p: 'someone-else', n: { k: 'p', first: 'ALEX', last: 'OTHER' }, r: [{ s: 'am', i: '1', cur: 1, d: { call: 'K0TST', st: 'C', cls: 'T' } }] },
      { p: 'doe-pat', n: { k: 'p', first: 'PAT', middle: 'Q', last: 'DOE' }, r: [
        { s: 'am', i: '99', cur: 0, d: { call: 'N0OLD', st: 'C', cls: 'T', g: '2015-01-01', e: '2025-01-01' } },
        { s: 'am', i: '100', cur: 1, latest: 1, d: { call: 'K0TST', st: 'A', cls: 'E', g: '2020-02-03', e: '2030-02-03', pc: 'N0OLD', frn: '0000000001' } },
      ] },
    ] },
    '9-club-00002': { b: '9-club-00002', a: { st: '9 CLUB RD', c: 'SAMPLE CITY', s: 'CT', z: '00002' }, people: [
      { p: 'org-example-radio-club', n: { k: 'o', org: 'EXAMPLE RADIO CLUB' }, r: [{ s: 'am', i: '200', cur: 1, d: { call: 'W0CLB', st: 'A', g: '2019-05-06', e: '2029-05-06' } }] },
    ] },
    'na-k0hid': { b: 'na-k0hid', a: { c: 'HIDDEN', s: 'TX', z: '00003' }, people: [
      { p: 'roe-sam', n: { k: 'p', first: 'SAM', last: 'ROE' }, r: [{ s: 'am', i: '300', cur: 1, withheld: 1, d: { call: 'K0HID', st: 'E', cls: 'G' } }] },
    ] },
  };
  const write = (index: 'ids' | 'places', data: Record<string, unknown>) => {
    mkdirSync(join(dir, build, index), { recursive: true });
    const shards: Record<number, Record<string, unknown>> = {};
    for (const [k, v] of Object.entries(data)) (shards[fnv(k) % n[index]] ??= {})[k] = v;
    for (let i = 0; i < n[index]; i++) writeFileSync(join(dir, build, index, `${i}.json.gz`), gzipSync(JSON.stringify(shards[i] ?? {})));
  };
  write('ids', ids);
  write('places', places);
  writeFileSync(join(dir, 'manifest.json'), JSON.stringify({ build, shards: { ids: { n: n.ids }, places: { n: n.places }, names: { bounds: [] } } }));
  return dir;
}

test('fnv-1a matches the reference values', () => {
  assert.equal(fnv(''), 0x811c9dc5);
  assert.equal(fnv('a'), 0xe40c292c);
  assert.equal(fnv('foobar'), 0xbf9cf968);
});

test('home call behind portable forms', () => {
  assert.equal(homeCall('K0TST'), 'K0TST');
  assert.equal(homeCall('K0TST/P'), 'K0TST');
  assert.equal(homeCall('K0TST/4'), 'K0TST');
  assert.equal(homeCall('VP2E/K0TST'), 'K0TST');
  assert.equal(homeCall('K0TST/VP2E'), 'K0TST');
  assert.equal(titleCase('PAT Q DOE'), 'Pat Q Doe');
  assert.equal(titleCase('McDoe'), 'McDoe');
});

test('license build: picks the person and record for the call', () => {
  const s = new LicenseStore(makeBuild());
  const k = s.lookup('K0TST')!.fields;
  assert.deepEqual(k, {
    name: 'Pat Q Doe', street: '1 Elm St', city: 'Exampleville', state: 'IL', zip: '00001', licenseClass: 'Amateur Extra', licenseStatus: 'Active',
    granted: '2020-02-03', expires: '2030-02-03', previousCall: 'N0OLD',
  });
  assert.equal(s.lookup('N0OLD')!.fields.licenseStatus, 'Cancelled');
  const c = s.lookup('W0CLB')!.fields;
  assert.equal(c.name, 'Example Radio Club');
  assert.equal(c.licenseClass, undefined);
  const h = s.lookup('K0HID')!.fields;
  assert.deepEqual([h.city, h.zip, h.state, h.licenseStatus], [undefined, undefined, 'TX', 'Expired'], 'withheld address keeps only the state');
  assert.equal(s.lookup('K0NONE'), null);
  assert.throws(() => new LicenseStore('/nonexistent').lookup('K0TST'), /no license build/);
});

const CALLOOK = {
  status: 'VALID', type: 'PERSON', current: { callsign: 'K0WEB', operClass: 'EXTRA' }, previous: { callsign: 'N0WEB', operClass: 'GENERAL' },
  name: 'ROBIN EXAMPLE', address: { line1: '1 SAMPLE RD', line2: 'SAMPLETOWN, IA 00004', attn: '' },
  location: { latitude: '41.5', longitude: '-93.5', gridsquare: 'EN31am' },
  otherInfo: { grantDate: '03/04/2021', expiryDate: '03/04/2031', frn: '0000000002' },
};

test('callook: VALID parsed, INVALID is not found, anything else is an error', () => {
  const h = parseCallook(CALLOOK)!;
  assert.deepEqual(h.fields, {
    name: 'Robin Example', street: '1 Sample Rd', city: 'Sampletown', state: 'IA', zip: '00004', grid: 'EN31am', lat: 41.5, lon: -93.5,
    licenseClass: 'Amateur Extra', licenseStatus: 'Active', granted: '2021-03-04', expires: '2031-03-04', previousCall: 'N0WEB',
  });
  assert.equal(h.notes!.grid, 'from geocoded address');
  assert.equal(parseCallook({ status: 'INVALID' }), null);
  assert.throws(() => parseCallook({ status: 'UPDATING' }), /UPDATING/);
});

const QRZ_LOGIN = `<?xml version="1.0" ?><QRZDatabase version="1.34" xmlns="http://xmldata.qrz.com">
<Session><Key>abc123key</Key><Count>12</Count><SubExp>Thu Jan 1 00:00:00 2027</SubExp><GMTime>Sun Dec 7 00:00:00 2026</GMTime></Session></QRZDatabase>`;
const QRZ_BADLOGIN = `<?xml version="1.0" ?><QRZDatabase version="1.34"><Session><Error>Username/password incorrect</Error></Session></QRZDatabase>`;
const QRZ_TIMEOUT = `<?xml version="1.0" ?><QRZDatabase version="1.34"><Session><Error>Session Timeout</Error></Session></QRZDatabase>`;
const QRZ_NOTFOUND = `<?xml version="1.0" ?><QRZDatabase version="1.34"><Session><Error>Not found: ZZ0ZZ</Error><Key>abc123key</Key></Session></QRZDatabase>`;
const QRZ_RECORD = `<?xml version="1.0" ?><QRZDatabase version="1.34" xmlns="http://xmldata.qrz.com">
<Callsign><call>DL0TST</call><fname>Kim</fname><name>Beispiel</name><addr1>Musterweg 1</addr1><addr2>Musterstadt</addr2>
<country>Germany</country><land>Germany</land><lat>50.1</lat><lon>8.6</lon><grid>JO40bc</grid><dxcc>230</dxcc><cqzone>14</cqzone>
<ituzone>28</ituzone><class>A</class><efdate>2010-01-01</efdate><expdate>0000-00-00</expdate><geoloc>user</geoloc><p_call>DL9OLD</p_call></Callsign>
<Session><Key>abc123key</Key><Count>13</Count></Session></QRZDatabase>`;

test('QRZ XML: session key, errors and the Callsign record', () => {
  assert.equal(parseQrz(QRZ_LOGIN).key, 'abc123key');
  assert.equal(parseQrz(QRZ_BADLOGIN).error, 'Username/password incorrect');
  const p = parseQrz(QRZ_RECORD);
  const f = qrzFields(p.callsign!).fields;
  assert.deepEqual(f, {
    name: 'Kim Beispiel', street: 'Musterweg 1', city: 'Musterstadt', country: 'Germany', grid: 'JO40bc',
    lat: 50.1, lon: 8.6, licenseClass: 'Advanced', granted: '2010-01-01', previousCall: 'DL9OLD', dxcc: 230, cqz: 14, ituz: 28,
  });
  assert.equal(qrzFields({ ...p.callsign!, geoloc: 'geocode' }).notes!.grid, 'QRZ location from geocode');
});

test('QRZ client: logs in once, renews an expired session, not found is null, bad login throws', async () => {
  const urls: URL[] = [];
  let lookups = 0;
  const f = (async (u: string) => {
    const url = new URL(u); urls.push(url);
    if (url.searchParams.has('username')) return new Response(QRZ_LOGIN);
    lookups++;
    if (url.searchParams.get('callsign') === 'ZZ0ZZ') return new Response(QRZ_NOTFOUND);
    return new Response(lookups === 2 ? QRZ_TIMEOUT : QRZ_RECORD);
  }) as typeof fetch;
  const q = new Qrz('n0call', 'secret', f);
  assert.equal((await q.lookup('DL0TST'))!.fields.grid, 'JO40bc');
  assert.equal(urls[0]!.searchParams.get('agent'), 'w1giv-station-manager');
  assert.equal(urls[1]!.searchParams.get('s'), 'abc123key');
  assert.equal((await q.lookup('DL0TST'))!.fields.dxcc, 230, 'second lookup hits a timeout, logs in again and retries');
  assert.equal(urls.filter((x) => x.searchParams.has('username')).length, 2);
  assert.equal(await q.lookup('ZZ0ZZ'), null);
  const bad = new Qrz('n0call', 'wrong', (async () => new Response(QRZ_BADLOGIN)) as typeof fetch);
  await assert.rejects(bad.lookup('DL0TST'), /Username\/password incorrect/);
});

test('merge: QRZ over FCC over callook over cty, each field labelled', () => {
  const r = merge('K0TST', {
    qrz: { fields: { grid: 'DM79xx', name: 'From Qrz' } },
    fcc: { fields: { name: 'From Fcc', city: 'Fcc City', licenseClass: 'General' } },
    callook: { fields: { city: 'Callook City', zip: '00009', lat: 1, lon: 2 } },
    cty: { fields: { country: 'United States', dxcc: 291 } },
  }, []);
  assert.deepEqual([r.name, r.city, r.zip, r.grid, r.dxcc], ['From Qrz', 'Fcc City', '00009', 'DM79xx', 291]);
  assert.deepEqual(r.from, { grid: 'qrz', name: 'qrz', city: 'fcc', licenseClass: 'fcc', zip: 'callook', country: 'cty', dxcc: 'cty' });
  assert.equal(r.lat, undefined, 'coordinates from another provider than the grid are dropped');
  assert.equal(r.found, true);
  assert.equal(merge('G0ZZZ', { cty: { fields: { country: 'England' } } }, []).found, false);
});

test('lookup: local build first, callook only when it lacks the call, cache with TTLs, errors not cached', async () => {
  const dir = makeBuild();
  const log = freshLog();
  const calls: string[] = [];
  let down = false;
  const f = (async (u: string) => {
    calls.push(u);
    if (down) throw new Error('network down');
    if (u.includes('/K0WEB/')) return Response.json(CALLOOK);
    return Response.json({ status: 'INVALID' });
  }) as typeof fetch;
  const t0 = new Date('2026-01-01T00:00:00Z');
  const o = { fetch: f, now: t0, licensesDir: dir, qrz: null };

  const a = await lookupCall(log, 'k0tst', o);
  assert.equal(a.name, 'Pat Q Doe');
  assert.equal(a.from.name, 'fcc');
  assert.equal(a.from.country, 'cty');
  assert.equal(a.cqz, 4, 'CQ zone from the FCC state (IL), not cty\'s single US zone');
  assert.equal(a.notes.cqz, 'from the state (IL)');
  assert.deepEqual(a.sources.map((s) => `${s.source}:${s.status}`), ['qrz:skipped', 'fcc:found', 'callook:skipped', 'cty:found']);
  assert.equal(calls.length, 0, 'the local build answered; nothing went out');

  const p = await lookupCall(log, 'VP2E/K0TST', o);
  assert.equal(p.homeCall, 'K0TST');
  assert.equal(p.name, 'Pat Q Doe');
  assert.equal(p.entity, 'Anguilla');

  const b = await lookupCall(log, 'K0WEB', o);
  assert.deepEqual([b.name, b.grid, b.from.grid, b.notes.grid], ['Robin Example', 'EN31am', 'callook', 'from geocoded address']);
  assert.equal(calls.length, 1);
  await lookupCall(log, 'K0WEB', { ...o, now: new Date('2026-01-20T00:00:00Z') });
  assert.equal(calls.length, 1, 'cached for 30 days');
  const stale = await lookupCall(log, 'K0WEB', { ...o, now: new Date('2026-02-15T00:00:00Z') });
  assert.equal(calls.length, 2, 'refetched after 30 days');
  assert.equal(stale.sources.find((s) => s.source === 'callook')!.cachedAt, undefined);

  const m = await lookupCall(log, 'K0NONE', o);
  assert.equal(m.found, false);
  assert.equal(m.country, 'United States');
  await lookupCall(log, 'K0NONE', { ...o, now: new Date('2026-01-02T00:00:00Z') });
  assert.equal(calls.length, 3, 'not found is cached');
  await lookupCall(log, 'K0NONE', { ...o, now: new Date('2026-01-05T00:00:00Z') });
  assert.equal(calls.length, 4, 'but only for 3 days');

  down = true;
  const e = await lookupCall(log, 'K0DOWN', o);
  assert.equal(e.sources.find((s) => s.source === 'callook')!.status, 'error');
  assert.equal(log.db.prepare("SELECT COUNT(*) n FROM lookup_cache WHERE call = 'K0DOWN'").get()!.n, 0, 'errors are not cached');
  const s2 = await lookupCall(log, 'K0WEB', { ...o, now: new Date('2026-06-01T00:00:00Z') });
  assert.equal(s2.name, 'Robin Example', 'an old answer beats none while the provider is down');
  assert.match(s2.sources.find((s) => s.source === 'callook')!.detail!, /refresh failed/);

  const g = await lookupCall(log, 'G0ZZZ', o);
  assert.equal(g.found, false);
  assert.equal(g.country, 'England');
  assert.equal(g.sources.find((s) => s.source === 'fcc')!.detail, 'not an FCC-issued call');
});

test('lookup: no local build configured falls back to callook; QRZ wins when configured', async () => {
  const log = freshLog();
  const f = (async (u: string) => {
    if (u.includes('callook')) return Response.json(CALLOOK);
    const url = new URL(u);
    return new Response(url.searchParams.has('username') ? QRZ_LOGIN : QRZ_RECORD.replace(/DL0TST/g, 'K0WEB').replace('<dxcc>230</dxcc>', '<dxcc>291</dxcc>'));
  }) as typeof fetch;
  const r = await lookupCall(log, 'K0WEB', { fetch: f, licensesDir: '', qrz: { user: 'n0call', pass: 'x' } });
  assert.equal(r.sources.find((s) => s.source === 'fcc')!.detail, 'W1GIV_LICENSES_DIR not set');
  assert.equal(r.from.name, 'qrz');
  assert.equal(r.grid, 'JO40bc');
  assert.equal(r.from.zip, 'callook', 'QRZ had no ZIP, callook did');
  assert.equal(r.dxcc, 291);
  assert.equal(r.from.dxcc, 'qrz');
});

test('what the cache holds is answered at once, also when it is due to be asked again', () => {
  const log = freshLog();
  const put = (call: string, at: string, found: number, data: unknown) => log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, ?, ?)").run(call, at, found, data === null ? null : typeof data === 'string' ? data : JSON.stringify(data));
  const raw = { call: 'K0TST', fname: 'PAT', name: 'DOE', addr2: 'EXAMPLEVILLE', state: 'IL', dxcc: '291' }, now = new Date().toISOString();
  put('K0TST', now, 1, { fields: {}, raw });
  put('N0OLD', '2020-01-01T00:00:00.000Z', 1, { fields: {}, raw: { ...raw, call: 'N0OLD' } });
  put('K0BAD', now, 1, '{');
  put('K0NON', now, 0, null);
  const hit = lookupCached(log, 'k0tst')!;
  assert.deepEqual([hit.result.state, hit.result.city?.toUpperCase(), hit.stale], ['IL', 'EXAMPLEVILLE', false]);
  assert.match(hit.result.name!, /^Pat/);
  assert.equal(lookupCached(log, 'K0TST/P')!.result.homeCall, 'K0TST');
  assert.equal(lookupCached(log, 'N0OLD')!.stale, true);
  for (const c of ['K0BAD', 'K0NON', 'W0CLB']) assert.equal(lookupCached(log, c), null, c);
});

test('a QRZ error text never shows the password or the session key', async () => {
  const pass = 'inv ented:&pw'; // gitleaks:allow (invented)
  const xml = (session: string) => new Response(`<?xml version="1.0"?><QRZDatabase><Session>${session}</Session></QRZDatabase>`);
  const echo = 'no inv ented:&amp;pw, inv+ented%3A%26pw, inv%20ented%3a%26pw';
  const bad = new Qrz('N0CALL', pass, async () => xml(`<Error>${echo}</Error>`));
  await assert.rejects(bad.lookup('K1ABC'), (e: Error) => !/ented/.test(e.message) && e.message.includes('[hidden]'));
  let n = 0;
  const later = new Qrz('N0CALL', pass, async () => (n++ ? xml('<Key>sess-invented-1</Key><Error>odd: sess-invented-1 and inv+ented%3A%26pw</Error>') : xml('<Key>sess-invented-1</Key>')));
  await assert.rejects(later.lookup('K1ABC'), (e: Error) => e.message === 'QRZ: odd: [hidden] and [hidden]');
});
