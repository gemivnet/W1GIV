// World Radio League sync against a fake one (a fetch stub) that answers the way the real API was seen to (2026-12-19):
// ids, duplicates refused within 15 minutes with the copy's id, null empties a field. Nothing here talks to them.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { parseAdif, type AdifRecord } from '../src/adif.ts';
import { metres, wrlChanges, wrlContact } from '../src/wrl/record.ts';
import { wrlForRows, wrlStatus, wrlSync } from '../src/wrl/sync.ts';
import { kickUploads } from '../src/kick.ts';
import { sync } from '../src/sync.ts';

const KEY = 'wrl_live_TEST0000_notarealkey';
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
function setup() {
  const stations = parseStations(YAML_TEXT);
  const cfg = { stations, qrzLogbooks: {}, wrlKey: KEY, lotw: { baseUrl: 'https://lotw.invalid' }, tqsl: { helper: '/bin/false' }, dataDir: '/nonexistent', stationsPath: '/nonexistent' } as unknown as Config;
  return { cfg, log: new Log(':memory:', stations) };
}
const rec = (o: Record<string, string> = {}): AdifRecord => ({ CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '150030', BAND: '20M', FREQ: '14.03', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...o });
const many = (log: Log, n: number, pre = 'K') => { for (let i = 0; i < n; i++) log.addQso(rec({ CALL: `${pre}${i % 10}${String.fromCharCode(65 + Math.floor(i / 260), 65 + Math.floor(i / 10) % 26, 66)}` }), 'import'); };

interface There { id: string; logbookId: string; call: string; stationCallsign: string; timestamp: string; band: number; mode: string; gridsquare?: string | null; [k: string]: unknown }
interface Fake { books?: { id: string; name?: string; isLocked?: boolean }[]; standard?: string; stored?: There[]; refuse?: string; lose?: string; end?: { status: string; errorCode?: string }; status?: number; retryAfter?: string; busy?: number }
function fake(o: Fake = {}) {
  const calls: { method: string; path: string; body?: Record<string, unknown>; auth?: string }[] = [];
  const books = [...(o.books ?? [])]; let there = [...(o.stored ?? [])], ids = 0, busy = o.busy ?? 0, polls = 0;
  const j = (data: unknown, status = 200, meta: unknown = null) => new Response(JSON.stringify({ data, meta, error: null }), { status });
  const no = (status: number, code: string, message: string, x = {}, h = {}) => new Response(JSON.stringify({ data: null, meta: null, error: { code, message, ...x } }), { status, headers: h });
  const dup = (c: { call: string; stationCallsign: string; timestamp: string; band: number; mode: string }) => there.find((t) => t.call === c.call && t.stationCallsign === c.stationCallsign && t.band === c.band && t.mode === c.mode && Math.abs(Date.parse(t.timestamp) - Date.parse(c.timestamp)) <= 900_000);
  const impl = (async (url: string | URL, init?: RequestInit) => {
    const u = new URL(String(url)), method = init?.method ?? 'GET', p = u.pathname;
    const body = method !== 'PUT' && typeof init?.body === 'string' ? JSON.parse(init.body) : undefined;
    calls.push({ method, path: p, body, auth: (init?.headers as Record<string, string>)?.Authorization });
    if (u.host === 'files.invalid') {
      for (const r of parseAdif(Buffer.from(String(init!.body))).records) {
        const c = { call: r.CALL!, stationCallsign: r.STATION_CALLSIGN!, timestamp: `${r.QSO_DATE!.replace(/(....)(..)(..)/, '$1-$2-$3')}T${r.TIME_ON!.replace(/(..)(..)(..)/, '$1:$2:$3')}+00:00`, band: metres(r.BAND!), mode: r.MODE! };
        if (c.call !== o.lose && !dup(c)) there.push({ id: `c${++ids}`, logbookId: 'file', ...c });
      }
      return new Response('{}');
    }
    if (o.status) return no(o.status, 'X', 'no', {}, o.retryAfter ? { 'Retry-After': o.retryAfter } : {});
    if (busy > 0) { busy--; return no(429, 'RATE_LIMITED', 'slow down', {}, { 'Retry-After': '20' }); }
    if (p === '/v1/me') return j({ defaultLogbook: { logbookId: o.standard ?? null } });
    if (p === '/v1/logbooks') { if (method === 'POST') { const b = { id: `new-${body.name}`, name: body.name }; books.push(b); return j(b, 201); } return j(books, 200, { nextCursor: null }); }
    if (p === '/v1/imports') return j({ id: 'i1', upload: { url: 'https://files.invalid/up?token=t' } }, 201);
    if (p === '/v1/imports/i1') return j(polls++ ? o.end ?? { status: 'complete' } : { status: 'processing' });
    if (p === '/v1/contacts' && method === 'GET') { const at = Number(u.searchParams.get('cursor') ?? 0); return j(there.slice(at, at + 100), 200, { nextCursor: at + 100 < there.length ? String(at + 100) : null }); }
    if (p === '/v1/contacts') {
      const c = { ...body, band: metres(body.band) } as unknown as There;
      if (c.call === o.refuse) return no(422, 'VALIDATION_ERROR', 'Not a callsign.', { field: 'call' });
      const d = dup(c); if (d) return no(409, 'DUPLICATE_CONTACT', 'already', { existingContactId: d.id });
      c.id = `c${++ids}`; there.push(c); return j(c, 201);
    }
    const t = there.find((x) => p.endsWith(`/${x.id}`));
    if (!t) return no(404, 'NOT_FOUND', 'No such contact.');
    if (method === 'DELETE') { there = there.filter((x) => x !== t); return j({ id: t.id, deleted: true }); }
    Object.assign(t, body, body.band ? { band: metres(body.band) } : {}); return j(t);
  }) as typeof fetch;
  return { impl, calls, there: () => there, n: (m: string, p = '/v1/contacts') => calls.filter((c) => c.method === m && c.path.startsWith(p)).length };
}
const fast = { gapMs: 0 };

test('a few QSOs go one at a time, each profile to a logbook of its own named after it, each with its own grid; a second run sends nothing', async () => {
  const { cfg, log } = setup();
  log.addQso(rec({ COMMENT: 'private', NOTES: 'private', EMAIL: 'x@example.com' }), 'import');
  log.addQso(rec({ CALL: 'W1OLD', QSO_DATE: '20150601', MY_GRIDSQUARE: 'DM79wb' }), 'import');
  const f = fake();
  const r = await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.ok, r.uploaded, r.file, f.n('POST'), f.n('POST', '/v1/logbooks')], [true, 2, false, 2, 2], r.error);
  assert.deepEqual(f.there().map((t) => [t.call, t.myGridsquare, t.logbookId]).sort(), [['K1ZZZ', 'DM79wa', 'new-home'], ['W1OLD', 'DM79wb', 'new-old']]);
  assert.ok(!JSON.stringify(f.calls.map((c) => c.body)).match(/private|example/));
  const before = f.calls.length;
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.calls.length, before, 'nothing to say, nothing asked');
  assert.equal(log.countQsos({ wrl: 'uploaded' }), 2);
});

test('many new QSOs, and one without a frequency, go as a file and get their ids from the log there', async () => {
  const { cfg, log } = setup();
  many(log, 230);
  const lost = log.addQso(rec({ CALL: 'K4BAD' }), 'import')!, twice = log.addQso(rec({ CALL: 'K1ZZZ', TIME_ON: '151000' }), 'import')!;
  const f = fake({ books: [{ id: 'b1', name: 'Home' }], lose: 'K4BAD', stored: [{ id: 'old', logbookId: 'file', call: 'K1ZZZ', stationCallsign: 'N0CALL', timestamp: '2025-03-01T15:00:00+00:00', band: 20, mode: 'CW' }] });
  const r = await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.file, r.uploaded, r.refused, r.left, f.n('POST'), f.n('POST', '/v1/logbooks')], [true, 231, 1, 0, 0, 0], r.error);
  assert.match(wrlForRows(cfg, log, [lost.id]).get(lost.id)!.error!, /Not in the log there/);
  const id = (q: number) => (log.db.prepare('SELECT wrl_id FROM wrl_qsos WHERE qso_id = ?').get(q) as { wrl_id: string }).wrl_id;
  assert.equal(id(twice.id), 'old', 'the copy they already had');
  assert.equal(f.calls.find((c) => c.method === 'PUT')!.auth, undefined, 'the key does not go to the file storage');
  const bare = rec({ CALL: 'K5NOF' }); delete bare.FREQ;
  const nof = log.addQso(bare, 'import')!;
  const r2 = await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r2.file, r2.uploaded, f.n('POST')], [true, 1, 0]);
  assert.ok(id(nof.id));
});

test('an import they stop part way: what arrived is kept, the rest waits for the next run', async () => {
  const { cfg, log } = setup();
  many(log, 12);
  const r = await wrlSync(cfg, log, { ...fast, fileAt: 5, fetchImpl: fake({ books: [{ id: 'b1', name: 'home' }], lose: 'K3AAB', end: { status: 'failed', errorCode: 'QUOTA_EXCEEDED' } }).impl });
  assert.deepEqual([r.ok, r.uploaded, r.left, wrlStatus(cfg, log).counts.waiting], [false, 11, 1, 1]);
  assert.match(r.error!, /QUOTA_EXCEEDED/);
});

test('an edit changes only what changed, by id, and empties what was emptied; a copy deleted there goes again', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({ GRIDSQUARE: 'DN70', RST_SENT: '599' }), 'import')!;
  const f = fake();
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.prepare("UPDATE qsos SET fields = json_set(json_remove(fields, '$.GRIDSQUARE'), '$.RST_SENT', '579') WHERE id = ?").run(a.id);
  assert.equal(wrlForRows(cfg, log, [a.id]).get(a.id)!.status, 'changed');
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual(f.calls.find((c) => c.method === 'PATCH')!.body, { rstSent: '579', gridsquare: null });
  const f2 = fake({ books: [{ id: 'new-home', name: 'home' }] });
  log.editQso(a.id, { rstSent: '559' });
  await wrlSync(cfg, log, { ...fast, fetchImpl: f2.impl });
  assert.equal(f2.there().length, 1);
});

test('deleted QSOs come off; many at once are held; two that are one contact there leave it until both are gone', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  const f = fake();
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  const r = log.qso(a.id)!, cols = Object.keys(r).filter((k) => k !== 'id');
  log.db.prepare(`INSERT INTO qsos (${cols.join(',')}) SELECT ${cols.map((k) => (k === 'ts' ? "'2025-03-01T15:00:50Z'" : k)).join(',')} FROM qsos WHERE id = ?`).run(a.id);
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.prepare('DELETE FROM qsos WHERE id = ?').run(a.id);
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.there().length, 1);
  many(log, 40, 'N');
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.exec('DELETE FROM qsos');
  const held = await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.match(held.error!, /41 QSOs left the log/);
  assert.equal(f.there().length, 41);
  assert.equal((await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl, allowDeletes: true })).deleted, 41);
  assert.equal(f.there().length, 0);
});

test('a refused QSO keeps its reason; a logbook named after the profile is used; a deleted logbook is refilled', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  const books = [{ id: 'b1', name: 'HOME' }, { id: 'b2', name: 'Something else' }];
  const f = fake({ books, refuse: 'K1ZZZ' });
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([wrlForRows(cfg, log, [a.id]).get(a.id)!.error, f.calls.at(-1)!.body!.logbookId, f.n('POST', '/v1/logbooks')], ['Not a callsign. (call)', 'b1', 0]);
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.n('POST'), 1, 'not sent again unchanged');
  await wrlSync(cfg, log, { ...fast, fetchImpl: fake({ books }).impl, retryErrors: true });
  log.addQso(rec({ CALL: 'K2NEW' }), 'import');
  const g = fake({ books: [{ id: 'b3', name: 'home' }] });
  await wrlSync(cfg, log, { ...fast, fetchImpl: g.impl });
  assert.deepEqual(g.there().map((t) => [t.call, t.logbookId]).sort(), [['K1ZZZ', 'b3'], ['K2NEW', 'b3']]);
});

test('a QSO whose profile changes leaves the old logbook for the new one', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  const f = fake();
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  log.db.prepare("UPDATE qsos SET station = 'old' WHERE id = ?").run(a.id);
  assert.equal(wrlForRows(cfg, log, [a.id]).get(a.id)!.status, 'changed', 'goes to the other logbook');
  const r = await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.deepEqual([r.deleted, r.uploaded, f.there().map((t) => t.logbookId)], [1, 1, ['new-old']]);
  assert.equal((await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl })).uploaded, 0);
});

test('one profile: the account default, its only logbook, or a question when there are several', async () => {
  const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    dxcc: 291\n');
  const cfg = { stations, qrzLogbooks: {}, wrlKey: KEY } as unknown as Config, log = new Log(':memory:', stations);
  log.addQso(rec(), 'import');
  const two = [{ id: 'b1', name: 'A' }, { id: 'b2', name: 'B' }];
  assert.match((await wrlSync(cfg, log, { ...fast, fetchImpl: fake({ books: two }).impl })).error!, /several logbooks/);
  const f = fake({ books: two, standard: 'b2' });
  await wrlSync(cfg, log, { ...fast, fetchImpl: f.impl });
  assert.equal(f.there()[0].logbookId, 'b2');
});

test('a refused key stops automatic runs until it changes; a short 429 is waited out, a long one ends the run; no key is kept', async () => {
  const { cfg, log } = setup();
  log.addQso(rec(), 'import');
  assert.match((await wrlSync(cfg, log, { ...fast, fetchImpl: fake({ status: 401 }).impl })).error!, /refused the API key/);
  assert.equal(wrlStatus(cfg, log).keyRefused, true);
  await assert.rejects(wrlSync(cfg, log, { ...fast, fetchImpl: fake().impl }), /refused the API key earlier/);
  const boom = (async () => { throw new Error(`cannot reach ${KEY}`); }) as typeof fetch;
  await wrlSync(cfg, log, { ...fast, fetchImpl: boom, manual: true });
  const dump = JSON.stringify([log.db.prepare('SELECT * FROM state').all(), log.db.prepare('SELECT * FROM events').all(), wrlStatus(cfg, log)]);
  assert.ok(!dump.includes(KEY));
  cfg.wrlKey = 'another';
  const now = new Date('2026-01-01T12:00:00Z');
  await wrlSync(cfg, log, { ...fast, fetchImpl: fake({ status: 429, retryAfter: '3600' }).impl, now: () => now });
  await assert.rejects(wrlSync(cfg, log, { ...fast, fetchImpl: fake().impl, now: () => now, manual: true }), /waiting until 13:00/);
  assert.equal((await wrlSync(cfg, log, { ...fast, fetchImpl: fake({ busy: 2 }).impl })).uploaded, 1);
});

test('the contact: submode as the mode, UTC time, grids cut to what they take, bands in metres', () => {
  const { log } = setup();
  const a = log.addQso(rec({ MODE: 'MFSK', SUBMODE: 'FT4', TIME_ON: '1500', GRIDSQUARE: 'DN70ab12cd' }), 'import')!;
  const c = wrlContact(log.qso(a.id)!, 'n0call');
  assert.deepEqual([c.mode, c.timestamp, c.gridsquare, c.band, c.freq, c.stationCallsign], ['FT4', '2025-03-01T15:00:00Z', 'DN70ab12', '20m', 14.03, 'N0CALL']);
  assert.deepEqual(['20m', '70CM', '1.25m'].map(metres), [20, 0.7, 1.25]);
  assert.deepEqual(wrlChanges({ ...c, name: 'A' }, c), { name: null });
});

test('nightly, never after each contact', async () => {
  const { cfg, log } = setup();
  log.addQso(rec(), 'import');
  const f = fake(), impl = (async (u: string | URL, i?: RequestInit) => (String(u).includes('worldradioleague') ? f.impl(u, i) : new Response('down', { status: 503 }))) as typeof fetch;
  kickUploads(cfg, log, 1);
  await new Promise((r) => setTimeout(r, 30));
  await sync(cfg, log, { fetchImpl: impl }).catch(() => undefined);
  assert.equal(f.calls.length, 0);
});
