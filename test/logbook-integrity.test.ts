// The log as a record: numbers never used twice, deletes that can be taken back whole, edits that do not throw a
// confirmation away, busted calls that stay out of the way. Invented calls and contacts only, no network.
import './fakes/own-tmp.ts';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import type { AddressInfo } from 'node:net';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Conflict, isBusted, isSent, Log, LosesConfirmation, uploadProblem } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applyLotwRecord } from '../src/sync.ts';
import { importAdifText } from '../src/importer.ts';
import { createApp } from '../src/server.ts';
import { applySchemas } from '../src/features/index.ts';
import { receiveCard } from '../src/features/qsl.ts';
import { writeAdif } from '../src/adif.ts';

const stations = parseStations(`callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    upload: true
    tqsl_location: Home
  - id: old
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    archive: true
`);
const fresh = (path = ':memory:') => { const log = new Log(path, stations); applySchemas(log); return log; };
const q = (o: Record<string, string> = {}) => ({ CALL: 'K9ZZA', QSO_DATE: '20260301', TIME_ON: '150000', BAND: '20M', MODE: 'FT8', FREQ: '14.074', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...o });
const lotw = (o: Record<string, string> = {}) => ({ CALL: 'K9ZZA', QSO_DATE: '20260301', TIME_ON: '150000', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', QSL_RCVD: 'Y', QSLRDATE: '20260305', ...o });
const sent = (log: Log, id: number) => log.setLotw(id, { status: 'uploaded', uploadedAt: '2026-03-02T00:00:00Z' });

test('numbers: never used twice, across restarts and on a database from before', () => {
  const path = join(mkdtempSync(join(tmpdir(), 'w1giv-int-')), 'log.db');
  const old = new DatabaseSync(path); // as the first version made it
  old.exec(`CREATE TABLE qsos (id INTEGER PRIMARY KEY, station TEXT NOT NULL, call TEXT NOT NULL, band TEXT NOT NULL, mode TEXT NOT NULL, submode TEXT NOT NULL DEFAULT '',
      mode_group TEXT NOT NULL, ts TEXT NOT NULL, freq TEXT, source TEXT NOT NULL, sources TEXT NOT NULL DEFAULT '', lotw_status TEXT NOT NULL DEFAULT 'new', lotw_uploaded_at TEXT,
      lotw_qsl INTEGER NOT NULL DEFAULT 0, lotw_qsl_date TEXT, fields TEXT NOT NULL, defaults TEXT NOT NULL DEFAULT '{}', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
    CREATE TABLE events (id INTEGER PRIMARY KEY, at TEXT NOT NULL, kind TEXT NOT NULL, ok INTEGER NOT NULL, summary TEXT NOT NULL, detail TEXT);
    INSERT INTO events (at, kind, ok, summary, detail) VALUES ('2026-01-01T00:00:00Z', 'delete', 1, 'x', '{"id":9}');`);
  const ins = old.prepare("INSERT INTO qsos (id, station, call, band, mode, mode_group, ts, source, lotw_status, lotw_uploaded_at, fields, created_at, updated_at) VALUES (?, 'home', ?, '20M', 'FT8', 'DATA', '2026-02-01T10:00:00Z', 'x', ?, ?, ?, '', '')");
  ins.run(3, 'K1ZZA', 'uploaded', '2026-02-02T00:00:00Z', JSON.stringify(q({ CALL: 'K1ZZA', QSO_DATE: '20260201', TIME_ON: '100000' })));
  ins.run(4, 'K1ZZB', 'new', null, JSON.stringify(q({ CALL: 'K1ZZB', QSO_DATE: '20260201', TIME_ON: '100000' })));
  old.close();
  let log = fresh(path);
  assert.deepEqual(log.qsos().map((r) => [r.id, r.call, !!r.lotw_attempted_at]).sort(), [[3, 'K1ZZA', true], [4, 'K1ZZB', false]]);
  const a = log.addQso(q(), 't')!;
  assert.equal(a.id, 10, 'past the deleted 9');
  log.deleteQso(a.id);
  log.db.close();
  log = fresh(path);
  assert.equal(log.addQso(q({ CALL: 'W8ZZD' }), 't')!.id, 11);
});

test('busted: later contacts and LoTW records go to the live QSO; the busted one can be undone', () => {
  const log = fresh();
  const a = log.addQso(q(), 't')!;
  sent(log, a.id);
  log.markBusted(a.id);
  const b = log.addQso(q({ TIME_ON: '150200' }), 't')!;
  assert.ok(b.created && b.id !== a.id, 'the same call minutes later is another contact');
  applyLotwRecord(log, lotw({ TIME_ON: '150200' }));
  assert.equal(log.qso(b.id)!.lotw_qsl, 1);
  assert.equal(log.qso(a.id)!.lotw_qsl, 0);
  log.unbust(a.id);
  assert.equal(isBusted(log.qso(a.id)!), false);
  assert.equal(log.qso(a.id)!.lotw_status, 'uploaded');
  // not while the QSO that replaced it counts
  const e = log.editQso(a.id, { call: 'K9ZZX' });
  assert.throws(() => log.unbust(a.id), Conflict);
  log.deleteQso(e.id);
  log.unbust(a.id);
});

test('busted: what LoTW was sent wrong still settles the busted row', () => {
  const log = fresh();
  const a = log.addQso(q(), 't')!;
  sent(log, a.id);
  const e = log.editQso(a.id, { call: 'K9ZZX' });
  applyLotwRecord(log, lotw({ QSL_RCVD: 'N', QSLRDATE: '' }));
  assert.equal(log.qso(a.id)!.lotw_status, 'in_lotw');
  assert.equal(log.qso(e.id)!.lotw_status, 'new');
});

test('editing a confirmed QSO: in place while LoTW\'s match holds, refused on an archive, asked before it costs the credit', () => {
  const log = fresh();
  const a = log.addQso(q(), 't')!;
  applyLotwRecord(log, lotw());
  assert.equal(log.qso(a.id)!.lotw_qsl, 1);
  const r = log.editQso(a.id, { time: '2026-03-01T15:10:00Z', mode: 'FT4' });
  assert.equal(r.busted, undefined);
  assert.deepEqual([r.id, log.qso(a.id)!.lotw_qsl, log.qso(a.id)!.ts], [a.id, 1, '2026-03-01T15:10:00Z']);
  // 30 minutes from what LoTW has, not from the last edit
  assert.throws(() => log.editQso(a.id, { time: '2026-03-01T15:35:00Z' }), LosesConfirmation);
  assert.throws(() => log.editQso(a.id, { call: 'K9ZZX' }), LosesConfirmation);
  assert.equal(log.qso(a.id)!.call, 'K9ZZA');
  const c = log.editQso(a.id, { call: 'K9ZZX', loseConfirmation: true });
  assert.equal(c.busted, a.id);
  const o = log.addQso(q({ QSO_DATE: '20200301', MY_GRIDSQUARE: 'FN42aa' }), 't')!;
  applyLotwRecord(log, lotw({ QSO_DATE: '20200301', MY_GRIDSQUARE: 'FN42aa' }));
  assert.throws(() => log.editQso(o.id, { call: 'K9ZZX', loseConfirmation: true }), /archived station/);
  log.editQso(o.id, { notes: 'fine' });
  assert.equal(log.qso(o.id)!.lotw_qsl, 1);
});

test('LoTW: a plain report (N) after a confirmation (Y) does not take it back', () => {
  const log = fresh();
  log.addQso(q(), 't');
  applyLotwRecord(log, lotw({ DXCC: '291' }));
  applyLotwRecord(log, lotw({ QSL_RCVD: 'N', QSLRDATE: '' }));
  const r = log.db.prepare('SELECT qsl_rcvd, qslrdate, fields FROM lotw_records').get() as { qsl_rcvd: string; qslrdate: string; fields: string };
  assert.equal(r.qsl_rcvd, 'Y');
  assert.equal(JSON.parse(r.fields).DXCC, '291');
});

test('undo of a delete: same number, paper card and all; not twice, not over the same contact', () => {
  const log = fresh();
  const a = log.addQso(q(), 't')!;
  receiveCard(log, a.id, { at: '2026-04-01', route: 'bureau', reply: false });
  const before = log.qso(a.id)!;
  const { undo } = log.deleteQso(a.id);
  assert.equal(log.restoreQso(undo!), a.id);
  const after = log.qso(a.id)!;
  assert.deepEqual([after.source, after.created_at, after.fields, after.lotw_status], [before.source, before.created_at, before.fields, before.lotw_status]);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM qsl_cards WHERE qso_id = ?').get(a.id) as { n: number }).n, 1);
  assert.throws(() => log.restoreQso(undo!), Conflict);
  const second = log.deleteQso(a.id).undo!;
  log.addQso(q(), 't');
  assert.throws(() => log.restoreQso(second), Conflict);
  assert.equal(log.qsos().length, 1);
});

test('what must not go to LoTW: the form\'s own rules, for imports too; kept in the log, and said', () => {
  const ok = (o: Record<string, string>) => uploadProblem(q(o));
  assert.equal(ok({}), null);
  assert.equal(ok({ FREQ: '0' }), null);
  for (const bad of [{ CALL: 'CQ' }, { CALL: 'N0CALL' }, { BAND: '99M', FREQ: '' }, { FREQ: '7.074' }, { QSO_DATE: '20991231' }, { QSO_DATE: '19000101' }]) assert.ok(ok(bad), JSON.stringify(bad));
  const log = fresh();
  const s = importAdifText(log, writeAdif([q(), q({ CALL: 'K9ZZB', QSO_DATE: '20991231' })]), 'x.adi');
  assert.equal(s.added, 2);
  assert.equal(s.heldCount, 1);
  assert.match(s.held![0]!.why, /future/);
  assert.equal(log.qso(s.held![0]!.id)!.lotw_status, 'not_for_upload');
  log.reassign();
  assert.equal(log.qso(s.held![0]!.id)!.lotw_status, 'not_for_upload', 'a restart does not let it through');
  log.editQso(s.held![0]!.id, { time: '2026-03-03T10:00:00Z' });
  assert.equal(log.qso(s.held![0]!.id)!.lotw_status, 'new', 'fixed, it goes');
  assert.equal(isSent(log.qso(s.held![0]!.id)!), false);
});

test('HTTP: a stale page cannot edit or delete, a bad record is refused, busted can be undone', async () => {
  const log = fresh();
  const server = createApp({ stations, lotw: {}, tqsl: {}, dataDir: '/nonexistent', qrzLogbooks: {} } as unknown as Config, log);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  const go = (m: string, p: string, body?: unknown) => fetch(base + p, { method: m, headers: { 'X-W1GIV': '1', 'Content-Type': typeof body === 'string' ? 'text/plain' : 'application/json' }, body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body) });
  try {
    const a = log.addQso(q(), 't')!;
    const was = { call: 'K9ZZA', updated: log.qso(a.id)!.updated_at };
    for (const p of [`/api/qsos/${a.id}`, `/api/logentry/${a.id}`]) {
      assert.equal((await go('PUT', p, { notes: 'x', expect: { call: 'W8ZZD' } })).status, 409);
      assert.equal((await go('PUT', p, { notes: 'x', expect: { ...was, updated: '2020' } })).status, 409);
    }
    assert.equal((await go('DELETE', `/api/qsos/${a.id}?call=W8ZZD`)).status, 409);
    assert.equal((await go('PUT', `/api/logentry/${a.id}`, { notes: 'x', expect: was })).status, 200);
    const bad = await go('POST', '/api/qsos', writeAdif([q({ CALL: 'W8ZZD' }), q({ CALL: 'CQ' })]));
    assert.equal(bad.status, 422);
    assert.match(await bad.text(), /CQ is not a callsign/);
    assert.equal(log.qsos().length, 1, 'all or nothing');
    sent(log, a.id); log.markBusted(a.id);
    assert.equal((await go('POST', `/api/qsos/${a.id}/unbust`)).status, 200);
    applyLotwRecord(log, lotw());
    const lose = await go('PUT', `/api/logentry/${a.id}`, { call: 'K9ZZX' });
    assert.equal(lose.status, 409);
    assert.equal(((await lose.json()) as { losesConfirmation?: boolean }).losesConfirmation, true);
    const b = log.addQso(q({ CALL: 'W8ZZD' }), 't')!;
    const del = (await (await go('DELETE', `/api/qsos/${b.id}?call=W8ZZD&updated=${encodeURIComponent(log.qso(b.id)!.updated_at)}`)).json()) as { undo: number };
    log.addQso(q({ CALL: 'W8ZZD' }), 't');
    const again = await go('POST', `/api/qsos/restore/${del.undo}`);
    assert.ok([404, 409].includes(again.status), String(again.status));
  } finally { server.close(); }
});

test('one live stream per rig, however many parts of the page read it; none while the tab is hidden', async () => {
  const made: { url: string; closed: boolean; onmessage?: (e: { data: string }) => void }[] = [];
  class Fake { static CLOSED = 2; closed = false; onmessage?: (e: { data: string }) => void; constructor(public url: string) { made.push(this); } close() { this.closed = true; } }
  const doc = Object.assign(new EventTarget(), { hidden: false });
  const g = globalThis as Record<string, unknown>;
  g.EventSource = Fake; g.document = doc;
  try {
    const { sharedStream } = await import('../web/src/api/rigs.ts');
    const got: unknown[] = [];
    const off = [1, 2, 3].map((i) => sharedStream('/api/rigs/active/stream', (d) => got.push([i, d])));
    assert.equal(made.length, 1);
    made[0]!.onmessage!({ data: '{"id":1}' });
    assert.equal(got.length, 3);
    doc.hidden = true; doc.dispatchEvent(new Event('visibilitychange'));
    assert.equal(made[0]!.closed, true);
    doc.hidden = false; doc.dispatchEvent(new Event('visibilitychange'));
    assert.equal(made.length, 2);
    off.forEach((f) => f());
    assert.equal(made[1]!.closed, true);
    doc.dispatchEvent(new Event('visibilitychange'));
    assert.equal(made.length, 2, 'nothing left listening');
  } finally { delete g.EventSource; delete g.document; }
});
