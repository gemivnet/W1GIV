// Club Log sync against a fake Club Log (a fetch stub): batches, qsoids, edits sent again, old copies taken off,
// deletes, refusals not repeated, a refused token stopping automatic runs, Retry-After, matches, the record, the token
// kept out of everything. Nothing here talks to Club Log.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { clublogFields } from '../src/clublog/record.ts';
import { clublogFor, clublogForRows, clublogStatus, clublogSync, logBand, plan } from '../src/clublog/sync.ts';
import { sync } from '../src/sync.ts';
import type { AdifRecord } from '../src/adif.ts';

const TOKEN = 'cl_0000111122223333444455556666777788889999aaaabbbb';

const YAML_TEXT = `callsign: N0CALL
stations:
  - id: home
    grid: EN52wa
    from: 2024-01-01
    dxcc: 291
    upload: true
  - id: old
    grid: FN42
    to: 2023-12-31
    dxcc: 291
    archive: true
`;

function setup(token: string | undefined = TOKEN) {
  const stations = parseStations(YAML_TEXT);
  const cfg = { stations, qrzLogbooks: {}, clublogToken: token, lotw: { baseUrl: 'https://lotw.invalid' }, tqsl: { helper: '/bin/false' }, dataDir: '/nonexistent', stationsPath: '/nonexistent' } as unknown as Config;
  const log = new Log(':memory:', stations);
  return { cfg, log };
}

const rec = (o: Record<string, string> = {}): AdifRecord => ({
  CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52wa', ...o,
});

interface Fake {
  /** status per DX call (default created) */
  status?: Record<string, string>;
  /** HTTP error for every request */
  httpStatus?: number;
  retryAfter?: string;
  matches?: Record<string, unknown>[];
  /** same qsoid again for a call already sent (an update); else a new one */
  sameId?: boolean;
  /** first qsoid handed out */
  firstId?: number;
  /** qsoid per DX call, fixed */
  id?: Record<string, number>;
}

function fakeClublog(o: Fake = {}) {
  const calls: { method: string; path: string; body?: { qsos?: { call: string; adif: string }[]; qsoids?: number[] }; auth?: string }[] = [];
  const ids = new Map<string, number>();
  let next = o.firstId ?? 900_000;
  const impl = (async (url: string | URL, init?: RequestInit) => {
    const u = new URL(String(url));
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    calls.push({ method: init?.method ?? 'GET', path: u.pathname + u.search, body, auth: (init?.headers as Record<string, string>)?.Authorization });
    if (o.httpStatus) return new Response(JSON.stringify({ error: { code: 'x', message: `no (${o.httpStatus})` } }), { status: o.httpStatus, headers: o.retryAfter ? { 'Retry-After': o.retryAfter } : {} });
    if (u.pathname.endsWith('/qso/batch')) {
      const results = body.qsos.map((q: { adif: string }) => {
        const call = /<CALL:\d+>([^ ]+)/.exec(q.adif)![1]!;
        const st = o.status?.[call] ?? 'created';
        if (st === 'rejected') return { status: 'rejected', qsoid: null, message: `Unsupported band for ${call}` };
        const id = o.id?.[call] ?? (o.sameId && ids.has(call) ? ids.get(call)! : next++);
        ids.set(call, id);
        return { status: st, qsoid: id };
      });
      return new Response(JSON.stringify({ results }), { status: 200 });
    }
    if (u.pathname.endsWith('/qso/deletions')) return new Response(JSON.stringify({ results: body.qsoids.map((q: number) => ({ qsoid: q, status: 'deleted' })) }), { status: 200 });
    if (u.pathname.includes('/matches')) return new Response(JSON.stringify({ matches: o.matches ?? [], next_cursor: null }), { status: 200 });
    return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no route' } }), { status: 404 });
  }) as typeof fetch;
  const batches = () => calls.filter((c) => c.path.endsWith('/qso/batch'));
  const sent = () => batches().flatMap((c) => c.body!.qsos!);
  const deleted = () => calls.filter((c) => c.path.endsWith('/qso/deletions')).flatMap((c) => c.body!.qsoids!);
  return { calls, impl, batches, sent, deleted };
}

const fast = { gapMs: 0 };
const row = (log: Log, id: number) => log.db.prepare('SELECT * FROM clublog_qsos WHERE qso_id = ?').get(id) as { qsoid: string | null; status: string; error: string | null; matched_at: string | null; hash: string } | undefined;

test('everything goes up in batches of 100, both stations to the one callsign log; a second run sends nothing', async () => {
  const { cfg, log } = setup();
  for (let i = 0; i < 230; i++) log.addQso(rec({ CALL: `K${i}AA`, TIME_ON: String(1000 + (i % 50)).padStart(4, '0'), QSO_DATE: `202503${String(1 + Math.floor(i / 50)).padStart(2, '0')}` }), 'import');
  const old = log.addQso(rec({ CALL: 'W1OLD', QSO_DATE: '20150601', MY_GRIDSQUARE: 'FN42' }), 'import')!;
  assert.equal(log.qso(old.id)!.station, 'old');
  const f = fakeClublog();
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(r.ok, true, r.error);
  assert.equal(r.uploaded, 231);
  assert.deepEqual(f.batches().map((b) => b.body!.qsos!.length), [100, 100, 31]);
  assert.ok(f.sent().every((q) => q.call === 'N0CALL'));
  assert.ok(f.calls.every((c) => c.auth === `Bearer ${TOKEN}`));
  assert.ok(row(log, old.id)!.qsoid, 'the archive station went up too');
  const f2 = fakeClublog();
  const r2 = await clublogSync(cfg, log, { ...fast, fetchImpl: f2.impl });
  assert.equal(f2.sent().length, 0);
  assert.equal(r2.uploaded, 0);
  assert.equal(clublogStatus(cfg, log).counts.waiting, 0);
});

test('an edit goes again: updated in place keeps the qsoid, a new contact takes the old copy off', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({}), 'import')!;
  const b = log.addQso(rec({ CALL: 'K2YYY', TIME_ON: '1600' }), 'import')!;
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl });
  const idA = row(log, a.id)!.qsoid, idB = row(log, b.id)!.qsoid;
  log.editQso(a.id, { rstSent: '579' });
  log.editQso(b.id, { rstSent: '559' });
  assert.equal(clublogFor(cfg, log, a.id)!.status, 'changed');
  // Club Log calls A an update (same id) and B a new contact (new id)
  const f = fakeClublog({ status: { K1ZZZ: 'updated' }, id: { K1ZZZ: Number(idA) }, firstId: 950_000 });
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(r.uploaded, 2);
  assert.equal(f.sent().length, 2);
  assert.notEqual(row(log, b.id)!.qsoid, idB);
  assert.ok(f.deleted().includes(Number(idB)), 'the old copy of B comes off');
  assert.equal(row(log, a.id)!.qsoid, idA, 'A keeps its qsoid');
  assert.deepEqual(f.deleted(), [Number(idB)], 'only the old copy of B comes off');
});

test('a deleted or busted QSO comes off Club Log; a restored one goes up again', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({}), 'import')!;
  const b = log.addQso(rec({ CALL: 'K2YYY', TIME_ON: '1600' }), 'import')!;
  const c = log.addQso(rec({ CALL: 'K2YYZ', TIME_ON: '1601' }), 'import')!;
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl });
  const idA = Number(row(log, a.id)!.qsoid), idB = Number(row(log, b.id)!.qsoid);
  log.db.prepare('DELETE FROM qsos WHERE id = ?').run(a.id);
  log.markBusted(b.id, c.id);
  assert.equal(clublogFor(cfg, log, b.id)!.status, 'skip');
  const f = fakeClublog();
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual(f.deleted().sort(), [idA, idB].sort());
  assert.equal(r.deleted, 2);
  assert.equal(row(log, a.id), undefined);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM clublog_deletes').get() as { n: number }).n, 0);
});

test('many QSOs gone at once (a profile dropped by mistake) are held until a run allows it', async () => {
  const { cfg, log } = setup();
  for (let i = 0; i < 40; i++) log.addQso(rec({ CALL: `K${i}AB`, TIME_ON: String(1000 + i) }), 'import');
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl });
  log.db.exec('DELETE FROM qsos');
  const f = fakeClublog();
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(r.ok, false);
  assert.match(r.error!, /40 QSOs left the log/);
  assert.equal(f.deleted().length, 0);
  const f2 = fakeClublog();
  const r2 = await clublogSync(cfg, log, { ...fast, fetchImpl: f2.impl, allowDeletes: true });
  assert.equal(f2.deleted().length, 40);
  assert.equal(r2.deleted, 40);
});

test('no station profiles at all: nothing runs (it would take the whole log off)', async () => {
  const { log } = setup();
  log.addQso(rec({}), 'import');
  const cfg = { stations: [], clublogToken: TOKEN, stationsPath: '/x/stations.yaml' } as unknown as Config;
  await assert.rejects(clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl }), /no station profiles/);
});

test('a refused QSO keeps its reason and is not sent again until it changes, or a retry is asked for', async () => {
  const { cfg, log } = setup();
  const bad = log.addQso(rec({ CALL: 'K4BAD' }), 'import')!;
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog({ status: { K4BAD: 'rejected' } }).impl });
  assert.equal(r.refused, 1);
  assert.equal(row(log, bad.id)!.status, 'error');
  assert.match(row(log, bad.id)!.error!, /Unsupported band/);
  const f = fakeClublog();
  await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.sent().length, 0, 'not sent again unchanged');
  const f2 = fakeClublog();
  await clublogSync(cfg, log, { ...fast, fetchImpl: f2.impl, retryErrors: true });
  assert.equal(f2.sent().length, 1);
  assert.equal(row(log, bad.id)!.status, 'uploaded');
});

test('a QSO that cannot go (not a callsign) is said once and never sent', async () => {
  const { cfg, log } = setup();
  const q = log.addQso(rec({ CALL: 'N0CALL' }), 'import')!;
  const f = fakeClublog();
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.sent().length, 0);
  assert.equal(r.refused, 1);
  assert.match(row(log, q.id)!.error!, /^Not sent: .*own call/);
  const r2 = await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl });
  assert.equal(r2.refused, 0, 'counted once');
  assert.equal(clublogStatus(cfg, log).counts.total, 1, 'still counted in the total');
});

test('a refused token stops automatic runs until it changes; a run by hand tries again', async () => {
  const { cfg, log } = setup();
  log.addQso(rec({}), 'import');
  const f = fakeClublog({ httpStatus: 401 });
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(r.ok, false);
  assert.match(r.error!, /refused the token/);
  assert.equal(f.calls.length, 1, 'one request, no retry loop');
  assert.equal(clublogStatus(cfg, log).tokenRefused, true);
  await assert.rejects(clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl }), /refused the token earlier/);
  const r2 = await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl, manual: true });
  assert.equal(r2.ok, true);
  assert.equal(clublogStatus(cfg, log).tokenRefused, false);
  // a new token is tried at once
  log.setState('clublog.refused_token', 'something-else');
  assert.equal(clublogStatus(cfg, log).tokenRefused, false);
});

test('429: the run stops and waits for Retry-After', async () => {
  const { cfg, log } = setup();
  log.addQso(rec({}), 'import');
  const now = new Date('2026-01-01T12:00:00Z');
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog({ httpStatus: 429, retryAfter: '300' }).impl, now: () => now });
  assert.equal(r.ok, false);
  assert.equal(log.getState('clublog.hold_until'), '2026-01-01T12:05:00.000Z');
  await assert.rejects(clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl, now: () => new Date('2026-01-01T12:04:00Z'), manual: true }), /waiting until 12:05/);
  const r2 = await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl, now: () => new Date('2026-01-01T12:06:00Z') });
  assert.equal(r2.ok, true);
});

test('matches: by call, band and time within 15 minutes, on the callsign\'s stations; shown, never counted', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({}), 'import')!;
  const b = log.addQso(rec({ CALL: 'K2YYY', TIME_ON: '1600', BAND: '70CM', FREQ: '432.100', MODE: 'SSB' }), 'import')!;
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl });
  const f = fakeClublog({ matches: [
    { dxcall: 'K1ZZZ', dxcc: 291, qsodate: '2025-03-01T15:10:00Z', band: '20', mode: 'CW' },
    { dxcall: 'K2YYY', datetime: '2025-03-01T16:00:00Z', band: 70, mode: 'SSB' },
    { dxcall: 'K9NOT', datetime: '2025-03-01T16:00:00Z', band: '20', mode: 'CW' },
    { dxcall: 'K1ZZZ', datetime: '2025-03-01T15:00:00Z', band: '40', mode: 'CW' },
  ] });
  const r = await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl, now: () => new Date('2026-01-02T00:00:00Z') });
  assert.equal(r.matched, 2);
  assert.equal(r.unmatched, 2);
  assert.ok(row(log, a.id)!.matched_at);
  assert.ok(row(log, b.id)!.matched_at);
  assert.equal(log.qso(a.id)!.lotw_qsl, 0, 'a Club Log match is not a LoTW confirmation');
  // the next look starts a day before this one
  const f2 = fakeClublog();
  await clublogSync(cfg, log, { ...fast, fetchImpl: f2.impl, now: () => new Date('2026-01-03T00:00:00Z') });
  assert.ok(f2.calls.some((c) => c.path.includes('/logs/N0CALL/matches') && c.path.includes('since=2026-01-01T00%3A00%3A00Z')));
});

test('the Logbook list: each row\'s Club Log state in one read, and the matched / no match yet / refused filter', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({}), 'import')!;
  const b = log.addQso(rec({ CALL: 'K2YYY', TIME_ON: '1600' }), 'import')!;
  const c = log.addQso(rec({ CALL: 'K4BAD', TIME_ON: '1700' }), 'import')!;
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog({ status: { K4BAD: 'rejected' }, matches: [{ dxcall: 'K1ZZZ', qsodate: '2025-03-01T15:00:00Z', band: '20', mode: 'CW' }] }).impl });
  const d = log.addQso(rec({ CALL: 'K5NEW', TIME_ON: '1800' }), 'import')!;
  const m = clublogForRows(cfg, log, [a.id, b.id, c.id, d.id]);
  assert.deepEqual([a, b, c, d].map((q) => m.get(q.id)!.status), ['uploaded', 'uploaded', 'error', 'new']);
  assert.ok(m.get(a.id)!.matchedAt);
  assert.equal(m.get(b.id)!.matchedAt, undefined);
  assert.deepEqual(m.get(a.id), clublogFor(cfg, log, a.id), 'the list and the QSO page say the same');
  const ids = (clublog: string) => log.qsos({ clublog }).map((q) => q.id).sort();
  assert.deepEqual(ids('matched'), [a.id]);
  assert.deepEqual(ids('unmatched'), [b.id]);
  assert.deepEqual(ids('error'), [c.id]);
  assert.equal(log.countQsos({ clublog: 'matched' }), 1);
  // a QSO kept off Club Log that another station's log matches stays under "not on Club Log", not "matched"
  log.db.prepare('UPDATE clublog_qsos SET matched_at = ? WHERE qso_id = ?').run('2026-01-01T00:00:00Z', c.id);
  assert.deepEqual(ids('matched'), [a.id]);
  assert.deepEqual(ids('error'), [c.id]);
});

test('the record: LoTW confirmation as LOTW_QSL_RCVD, LoTW\'s own QSL_RCVD never as a card, bands lower case', () => {
  const r = { fields: JSON.stringify(rec({ QSL_RCVD: 'Y', APP_LOTW_RXQSO: 'x', LOTW_QSL_RCVD: 'Y', BAND: '70CM' })), defaults: '{}', band: '70CM', mode: 'CW', call: 'K1ZZZ', lotw_qsl: 1, lotw_qsl_date: '2025-03-04' };
  const f = clublogFields(r, 'N0CALL');
  assert.equal(f.BAND, '70cm');
  assert.equal(f.LOTW_QSL_RCVD, 'Y');
  assert.equal(f.LOTW_QSLRDATE, '20250304');
  assert.equal(f.QSL_RCVD, undefined);
  assert.equal(f.APP_LOTW_RXQSO, undefined);
  assert.equal(f.STATION_CALLSIGN, 'N0CALL');
  const card = clublogFields({ ...r, lotw_qsl: 0 }, 'N0CALL', { sent_at: '2025-04-01T00:00:00Z', rcvd_at: '2025-05-01' });
  assert.deepEqual([card.QSL_RCVD, card.QSLRDATE, card.QSL_SENT, card.QSLSDATE, card.LOTW_QSL_RCVD], ['Y', '20250501', 'Y', '20250401', undefined]);
  assert.equal(logBand('20'), '20M');
  assert.equal(logBand('70'), '70CM');
  assert.equal(logBand('20m'), '20M');
});

test('a LoTW confirmation changes the record, so Club Log gets it', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({}), 'import')!;
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl });
  log.setLotw(a.id, { qsl: true, qslDate: '2025-03-05' });
  assert.equal(plan(cfg, log).send.length, 1);
  const f = fakeClublog({ status: { K1ZZZ: 'updated' }, sameId: true });
  await clublogSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.match(f.sent()[0]!.adif, /<LOTW_QSL_RCVD:1>Y/);
  assert.equal(f.deleted().length, 0);
});

test('the token never appears in events, state or the status', async () => {
  const { cfg, log } = setup();
  log.addQso(rec({}), 'import');
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog({ httpStatus: 401 }).impl });
  await clublogSync(cfg, log, { ...fast, fetchImpl: fakeClublog().impl, manual: true });
  const dump = JSON.stringify([log.db.prepare('SELECT * FROM state').all(), log.db.prepare('SELECT * FROM events').all(), clublogStatus(cfg, log)]);
  assert.ok(!dump.includes(TOKEN));
  assert.ok(!dump.includes(TOKEN.slice(3, 20)));
  assert.equal(clublogStatus(cfg, log).tokenHint, '…bbbb');
});

test('the nightly sync runs Club Log after LoTW even when LoTW fails; without a token it is left alone', async () => {
  const { cfg, log } = setup();
  log.addQso(rec({}), 'import');
  const f = fakeClublog();
  const impl = (async (url: string | URL, init?: RequestInit) => (String(url).includes('clublog') ? f.impl(url, init) : new Response('down', { status: 503 }))) as typeof fetch;
  const c2 = { ...cfg, lotw: { ...cfg.lotw, username: 'u', password: 'p' } } as Config;
  await assert.rejects(sync(c2, log, { qrz: true, fetchImpl: impl }));
  assert.equal(f.sent().length, 1);
  const { cfg: none, log: l2 } = setup(undefined);
  l2.addQso(rec({}), 'import');
  const f2 = fakeClublog();
  await assert.rejects(sync({ ...none, lotw: { ...none.lotw, username: 'u', password: 'p' } } as Config, l2, { qrz: true, fetchImpl: (async () => new Response('down', { status: 503 })) as unknown as typeof fetch }));
  assert.equal(f2.calls.length, 0);
});
