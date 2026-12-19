// HamQTH sync against a fake HamQTH (a fetch stub) that keeps a log the way the real one was seen to (2026-12-19): QSOs
// named by call, date, minute, band and (sub)mode, a file replacing everything and keeping duplicates. Nothing here
// talks to HamQTH.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { gunzipSync } from 'node:zlib';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { parseAdif, type AdifRecord } from '../src/adif.ts';
import { hamqthLogin } from '../src/hamqth/client.ts';
import { hamqthFields, keyOf } from '../src/hamqth/record.ts';
import { hamqthForRows, hamqthStatus, hamqthSync, plan } from '../src/hamqth/sync.ts';
import { kickUploads } from '../src/kick.ts';
import { sync } from '../src/sync.ts';

const PASSWORD = 'pa ss#word@0', KEY = 'hqk_0000111122223333';
const YAML_TEXT = `callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    upload: true
  - id: old
    grid: DM79wb
    to: 2023-12-31
    dxcc: 291
    archive: true
`;
function setup(login: Config['hamqth'] = { username: 'n0call', password: PASSWORD }) {
  const stations = parseStations(YAML_TEXT);
  const cfg = { stations, qrzLogbooks: {}, hamqth: login, lotw: { baseUrl: 'https://lotw.invalid' }, tqsl: { helper: '/bin/false' }, dataDir: '/nonexistent', stationsPath: '/nonexistent' } as unknown as Config;
  return { cfg, log: new Log(':memory:', stations) };
}
const rec = (o: Record<string, string> = {}): AdifRecord => ({ CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '150030', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...o });
const many = (log: Log, n: number, pre = 'K') => { for (let i = 0; i < n; i++) log.addQso(rec({ CALL: `${pre}${i % 10}${String.fromCharCode(65 + Math.floor(i / 260), 65 + Math.floor(i / 10) % 26, 66)}`, TIME_ON: `${String(10 + (i % 12))}${String(i % 60).padStart(2, '0')}` }), 'import'); };

interface Fake { status?: number; retryAfter?: string; badBand?: string[]; stored?: string[]; found?: string[]; noLog?: string[]; refuse?: string; badToken?: boolean }
function fake(o: Fake = {}) {
  const calls: { method: string; path: string; body?: Record<string, unknown>; auth?: string }[] = [];
  let there = [...(o.stored ?? [])], tokens = 0, stale = o.badToken;
  const files: AdifRecord[][] = [];
  const j = (b: unknown, status = 200, h = {}) => new Response(b === undefined ? null : JSON.stringify(b), { status, headers: h });
  const key = (q: Record<string, string>) => [q.call, q.qso_date, q.time_on?.slice(0, 4), q.band, q.submode || q.mode].join('|');
  const impl = (async (url: string | URL, init?: RequestInit) => {
    const u = new URL(String(url)), method = init?.method ?? 'GET', p = u.pathname.replace('/api/v2', '');
    const auth = (init?.headers as Record<string, string>)?.Authorization;
    const body = typeof init?.body === 'string' ? JSON.parse(init.body) : undefined;
    calls.push({ method, path: p + u.search, body, auth });
    if (p === '/login') return o.status === 401 ? j({ detail: 'Wrong password.' }, 401) : j({ token: `tok${++tokens}`, expiresIn: 3600 });
    if (o.status) return j({ detail: `no (${o.status})` }, o.status, o.retryAfter ? { 'Retry-After': o.retryAfter } : {});
    if (p === '/verify') {
      const his = u.searchParams.get('hiscall')!;
      if (his === 'N0CALL') return j({ log: there.length > 0, found: false });
      return j({ log: !(o.noLog ?? []).includes(his), found: (o.found ?? []).includes(his) });
    }
    if (stale) { stale = false; return j({ detail: 'Expired token.' }, 401); }
    if (p === '/log/uploads') {
      const f = (init!.body as FormData).get('file') as Blob;
      const recs = parseAdif(gunzipSync(Buffer.from(await f.arrayBuffer()))).records;
      files.push(recs);
      there = recs.filter((r) => !(o.badBand ?? []).includes(r.CALL!)).map((r) => key(Object.fromEntries(Object.entries(r).map(([k, v]) => [k.toLowerCase(), v])) as Record<string, string>));
      return j({ id: 7, status: 'queued' }, 202);
    }
    if (p === '/log/uploads/7') {
      const bad = files.at(-1)!.filter((r) => (o.badBand ?? []).includes(r.CALL!));
      return j({ status: 'done', rejected: { total: bad.length, records: bad.map((r) => ({ reason: 'bad_band', message: 'Unknown band.', record: `CALL=${r.CALL} QSO_DATE=${r.QSO_DATE} TIME_ON=${r.TIME_ON} BAND=${r.BAND} MODE=${r.MODE}` })) } });
    }
    const q = body?.qso as Record<string, string> | undefined;
    if (q && q.call === o.refuse) return j({ detail: 'Invalid callsign.' }, 422);
    if (method === 'POST') { if (there.includes(key(q!))) return j({ detail: 'The QSO is in the log already.' }, 409); there.push(key(q!)); return j({}, 201); }
    if (method === 'PUT') {
      const from = key(body!.original as Record<string, string>), to = key(q!);
      if (!there.includes(from)) return j({ detail: 'The QSO is not in the log.' }, 404);
      if (from !== to && there.includes(to)) return j({ detail: 'Another QSO.' }, 409);
      there[there.indexOf(from)] = to; return j({});
    }
    const gone = key(Object.fromEntries(u.searchParams));
    if (!there.includes(gone)) return j({ detail: 'The QSO is not in the log.' }, 404);
    there.splice(there.indexOf(gone), 1); return j(undefined, 204);
  }) as typeof fetch;
  return { impl, calls, files, there: () => [...there].sort(), n: (m: string) => calls.filter((c) => c.method === m && c.path.startsWith('/log/qso')).length };
}
const fast = { gapMs: 0 };

test('a few QSOs go one at a time, archive stations too, no file; a second run sends nothing', async () => {
  const { cfg, log } = setup();
  log.addQso(rec(), 'import');
  log.addQso(rec({ CALL: 'W1OLD', QSO_DATE: '20150601', MY_GRIDSQUARE: 'DM79wb' }), 'import');
  const f = fake();
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(r.ok, true, r.error);
  assert.deepEqual([r.uploaded, r.left, r.whole, f.files.length], [2, 0, false, 0]);
  assert.deepEqual(f.there(), ['K1ZZZ|20250301|1500|20M|CW', 'W1OLD|20150601|1500|20M|CW']);
  const before = f.calls.length;
  const r2 = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(r2.uploaded, 0);
  assert.equal(f.calls.length, before, 'nothing to say, nothing asked');
  assert.equal(hamqthStatus(cfg, log).counts.waiting, 0);
});

test('many changes go as one file of the whole log; what HamQTH refused is marked', async () => {
  const { cfg, log } = setup();
  many(log, 230);
  const bad = log.addQso(rec({ CALL: 'K4BAD' }), 'import')!;
  const f = fake({ badBand: ['K4BAD'] });
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.ok, r.whole, r.uploaded, r.refused, r.left, f.n('POST')], [true, true, 230, 1, 0, 0], r.error);
  assert.equal(hamqthForRows(cfg, log, [bad.id]).get(bad.id)!.error, 'Unknown band.');
  const f2 = fake({ stored: f.there() });
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f2.impl });
  assert.equal(f2.calls.length, 0, 'a refused QSO is not sent again unchanged');
  // a second batch: the file holds the QSOs already there too, or they would be gone
  many(log, 210, 'N');
  const r3 = await hamqthSync(cfg, log, { ...fast, fetchImpl: f2.impl });
  assert.deepEqual([r3.whole, r3.uploaded, f2.there().length], [true, 210, 440]);
});

test('a log on HamQTH that W1GIV did not fill is never replaced, unless asked', async () => {
  const { cfg, log } = setup();
  many(log, 230);
  const f = fake({ stored: ['DL1ABC|20100101|1200|40M|SSB'] });
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.whole, r.uploaded, f.files.length], [false, 230, 0]);
  assert.ok(f.there().includes('DL1ABC|20100101|1200|40M|SSB'), 'the older log is still there');
  const r2 = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl, replace: true });
  assert.deepEqual([r2.whole, f.there().length], [true, 230]);
});

test('an edit changes the copy as it is named there; a QSO there already is brought up to date', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  const f = fake({ stored: ['K1ZZZ|20250301|1500|20M|CW'] });
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.uploaded, f.n('POST'), f.n('PUT'), f.there().length], [1, 1, 1, 1]);
  log.editQso(a.id, { rstSent: '579' });
  assert.equal(hamqthForRows(cfg, log, [a.id]).get(a.id)!.status, 'changed');
  log.db.prepare("UPDATE qsos SET fields = json_set(fields, '$.BAND', '40M'), band = '40M' WHERE id = ?").run(a.id);
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual(f.there(), ['K1ZZZ|20250301|1500|40M|CW'], 'moved, not doubled');
  // gone there meanwhile: added again
  const f2 = fake();
  log.editQso(a.id, { rstSent: '559' });
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f2.impl });
  assert.deepEqual(f2.there(), ['K1ZZZ|20250301|1500|40M|CW']);
});

test('deleted and busted QSOs come off; many at once are held until allowed, and no file drops them meanwhile', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!, b = log.addQso(rec({ CALL: 'K2YYY' }), 'import')!, c = log.addQso(rec({ CALL: 'K2YYZ' }), 'import')!;
  const f = fake();
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.prepare('DELETE FROM qsos WHERE id = ?').run(a.id);
  log.markBusted(b.id, c.id);
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.deleted, f.there()], [2, ['K2YYZ|20250301|1500|20M|CW']]);
  many(log, 40);
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.exec("DELETE FROM qsos WHERE call <> 'K2YYZ'");
  const held = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl, wholeAt: 5 });
  assert.match(held.error!, /40 QSOs left the log/);
  assert.equal(f.there().length, 41);
  const ok = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl, wholeAt: 5, allowDeletes: true });
  assert.deepEqual([ok.ok, ok.deleted, f.there().length], [true, 40, 1], ok.error);
});

test('two QSOs HamQTH cannot tell apart are one copy, which stays while either does', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  await hamqthSync(cfg, log, { ...fast, fetchImpl: fake().impl });
  const r = log.qso(a.id)!;
  log.db.prepare(`INSERT INTO qsos (${Object.keys(r).filter((k) => k !== 'id').join(',')}) SELECT ${Object.keys(r).filter((k) => k !== 'id').map((k) => (k === 'ts' ? "'2025-03-01T15:00:50Z'" : k)).join(',')} FROM qsos WHERE id = ?`).run(a.id);
  const f = fake({ stored: ['K1ZZZ|20250301|1500|20M|CW'] });
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.prepare('DELETE FROM qsos WHERE id = ?').run(a.id);
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.there().length, 1);
});

test('a refused QSO keeps its reason and is sent again only when it changes or is asked for', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  const f = fake({ refuse: 'K1ZZZ' });
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.refused, hamqthForRows(cfg, log, [a.id]).get(a.id)!.error], [1, 'Invalid callsign.']);
  await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.n('POST'), 1);
  const ok = fake();
  await hamqthSync(cfg, log, { ...fast, fetchImpl: ok.impl, retryErrors: true });
  assert.equal(ok.there().length, 1);
  assert.equal(log.countQsos({ hamqth: 'error' }), 0);
  assert.equal(log.countQsos({ hamqth: 'unmatched' }), 1);
});

test('a refused login stops automatic runs until it changes; a 429 waits; an expired token is replaced', async () => {
  const { cfg, log } = setup({ username: 'n0call', password: 'wrong' });
  log.addQso(rec(), 'import');
  log.setState('hamqth.N0CALL.log', 'ours');
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: fake({ status: 401 }).impl });
  assert.match(r.error!, /refused the login/);
  assert.equal(hamqthStatus(cfg, log).loginRefused, true);
  await assert.rejects(hamqthSync(cfg, log, { ...fast, fetchImpl: fake().impl }), /refused the login earlier/);
  cfg.hamqth = { username: 'n0call', password: 'right' };
  assert.equal(hamqthStatus(cfg, log).loginRefused, false);
  const now = new Date('2026-01-01T12:00:00Z');
  await hamqthSync(cfg, log, { ...fast, fetchImpl: fake({ status: 429, retryAfter: '300' }).impl, now: () => now });
  await assert.rejects(hamqthSync(cfg, log, { ...fast, fetchImpl: fake().impl, now: () => now, manual: true }), /waiting until 12:05/);
  const f = fake({ badToken: true });
  const ok = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(ok.uploaded, 1, ok.error);
  assert.equal(f.calls.filter((c) => c.path === '/login').length, 1, 'the kept token was tried, then a new one');
});

test('the other log: found ones are marked, a call with no log there is not asked about again', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  for (const t of ['1600', '1700']) log.addQso(rec({ CALL: 'K2NIL', TIME_ON: t }), 'import');
  const f = fake({ found: ['K1ZZZ'], noLog: ['K2NIL'] });
  const r = await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl, checks: 10 });
  assert.deepEqual([r.checked, r.matched], [2, 1]);
  assert.equal(log.countQsos({ hamqth: 'matched' }), 1);
  assert.equal(log.qso(a.id)!.lotw_qsl, 0, 'never a confirmation');
  const verify = f.calls.find((c) => c.path.includes('hiscall=K1ZZZ'))!;
  assert.match(verify.path, /mycall=N0CALL.*date=2025-03-01&band=20M/);
  assert.equal(verify.auth, undefined);
  assert.equal((await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl, checks: 10 })).checked, 0);
});

test('only the fields HamQTH stores go, never comments or notes; the key is its submode', () => {
  const { log } = setup();
  const a = log.addQso(rec({ MODE: 'MFSK', SUBMODE: 'FT4', COMMENT: 'private', NOTES: 'private', EMAIL: 'x@example.com' }), 'import')!;
  const row = log.qso(a.id)!;
  const f = hamqthFields({ ...row, lotw_qsl: 1, lotw_qsl_date: '2025-03-05' }, 'N0CALL');
  assert.ok(!JSON.stringify(f).includes('private') && !f.EMAIL && !f.STATION_CALLSIGN);
  assert.deepEqual([f.TIME_ON, f.LOTW_QSL_RCVD, f.LOTW_QSLRDATE], ['1500', 'Y', '20250305']);
  assert.equal(keyOf(f).mode, 'FT4');
  assert.equal(keyOf({ MODE: 'SSB', SUBMODE: 'USB' }).mode, 'SSB');
});

test('an API key wins over the password, and no secret reaches the state, the events or the API', async () => {
  assert.deepEqual(hamqthLogin({ HAMQTH_API_KEY: KEY, HAMQTH_USERNAME: 'a', HAMQTH_PASSWORD: 'b' }), { key: KEY });
  assert.equal(hamqthLogin({ HAMQTH_USERNAME: 'a' }), undefined);
  for (const login of [{ key: KEY }, { username: 'n0call', password: PASSWORD }]) {
    const { cfg, log } = setup(login);
    log.addQso(rec(), 'import');
    const boom = (async () => { throw new Error(`cannot reach ${login.key ?? login.password}`); }) as typeof fetch;
    await hamqthSync(cfg, log, { ...fast, fetchImpl: boom });
    const f = fake();
    await hamqthSync(cfg, log, { ...fast, fetchImpl: f.impl });
    if (login.key) assert.ok(f.calls.some((c) => c.auth === `Bearer ${KEY}`) && !f.calls.some((c) => c.path === '/login'));
    const dump = JSON.stringify([log.db.prepare('SELECT * FROM state').all(), log.db.prepare('SELECT * FROM events').all(), hamqthStatus(cfg, log)]);
    assert.ok(!dump.includes(KEY) && !dump.includes(PASSWORD) && !dump.includes('tok1'));
  }
});

test('nightly, never after each contact: HamQTH emails the owner about a file', async () => {
  const { cfg, log } = setup();
  log.addQso(rec(), 'import');
  const f = fake();
  const impl = (async (u: string | URL, i?: RequestInit) => (String(u).includes('hamqth') ? f.impl(u, i) : new Response('down', { status: 503 }))) as typeof fetch;
  const was = process.env.W1GIV_SERVING;
  process.env.W1GIV_SERVING = '1';
  try {
    kickUploads(cfg, log, 1);
    await new Promise((r) => setTimeout(r, 30));
    await sync(cfg, log, { fetchImpl: impl }).catch(() => undefined);
    assert.equal(log.getState('hamqth.last') ?? null, null);
    assert.equal(f.calls.length, 0);
    await sync(cfg, log, { fetchImpl: impl, qrz: true }).catch(() => undefined);
    assert.equal(f.there().length, 1, 'the nightly run sends it, even when LoTW failed');
    assert.equal(plan(cfg, log).send.length, 0);
  } finally { if (was === undefined) delete process.env.W1GIV_SERVING; else process.env.W1GIV_SERVING = was; }
});
