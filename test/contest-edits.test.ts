// Fixing contacts without losing anything, and two writers on one log file. Invented calls only.
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { isBusy, shortWaits } from '../src/dbsafe.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { cabrillo, createSession, deleteQso, editQso, getSession, logQso, sessionView, setWindow, updateSession } from '../src/features/contest.ts';
import { addScan, qsl, queueCard, updateCard } from '../src/features/qsl.ts';
import { logOrHold } from '../src/features/wsjtx.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cfg = { stations } as unknown as Config;
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const at = (min: number) => new Date(Date.now() - min * 60_000).toISOString();
const start = (log: Log, b: Record<string, unknown> = {}) => createSession(cfg, log, { def: 'ARRL-10', sent: { loc: 'CO' }, ...b });
const fields = (log: Log, id: number) => JSON.parse(log.qso(id)!.fields) as Record<string, string>;
const row = (log: Log, id: number) => ({ ...(log.db.prepare('SELECT call, band, mode, freq, ts FROM contest_qsos WHERE id = ?').get(id) as Record<string, unknown>) });
const PNG = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.alloc(300, 7)]);

test('a fix on the QSO page reaches the contest log: call, mode, frequency and time', () => {
  const log = fresh();
  const s = start(log);
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' }, ts: at(30) });
  const ts = at(20).slice(0, 19);
  log.editQso(q.qsoId!, { call: 'K1ZZY', mode: 'USB', freq: '28.400', time: `${ts}Z` });
  assert.deepEqual(row(log, q.id), { call: 'K1ZZY', band: '10M', mode: 'USB', freq: 28400, ts: ts + 'Z' });
  assert.equal(sessionView(log, s).qsos[0]!.out, null);
});

test('a fix of a sent contact carries mode and frequency to the contest log too', () => {
  const log = fresh();
  const s = start(log);
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' }, ts: at(30) });
  log.setLotw(q.qsoId!, { status: 'uploaded', uploadedAt: at(1) });
  const r = log.editQso(q.qsoId!, { mode: 'USB', freq: '28.400' });
  assert.equal(r.busted, q.qsoId);
  const c = row(log, q.id);
  assert.deepEqual([c.mode, c.freq], ['USB', 28400]);
});

test('a contest fix keeps what the contest did not write', () => {
  const log = fresh();
  const s = start(log);
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' } });
  log.editQso(q.qsoId!, { comment: 'loud', notes: 'met before', name: 'Pat', power: '100' });
  const a = editQso(cfg, log, s, q.id, { rcvd: { loc: 'MA' } });
  let f = fields(log, a.qso.qsoId!);
  assert.deepEqual([f.COMMENT, f.NOTES, f.NAME, f.TX_PWR, f.STATE], ['loud', 'met before', 'Pat', '100', 'MA']);
  // a corrected call: our own words stay, what described the other station does not
  const b = editQso(cfg, log, s, q.id, { call: 'K2ZZZ' });
  f = fields(log, b.qso.qsoId!);
  assert.deepEqual([f.COMMENT, f.NOTES, f.TX_PWR, f.NAME], ['loud', 'met before', '100', undefined]);
  const ev = log.db.prepare("SELECT detail FROM events WHERE kind = 'contest' ORDER BY id DESC LIMIT 1").get() as { detail: string };
  assert.equal((JSON.parse(ev.detail) as { row: { call: string } }).row.call, 'K1ZZZ');
});

test('a contest fix never loses a paper card', () => {
  const log = fresh();
  const s = start(log);
  const ts = at(30);
  const other = log.addQso({ CALL: 'K2ZZZ', QSO_DATE: ts.slice(0, 10).replace(/-/g, ''), TIME_ON: ts.slice(11, 19).replace(/:/g, ''), BAND: '10M', MODE: 'CW' }, 'wsjtx')!;
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' }, ts });
  queueCard(log, { qsoId: other.id, reason: 'theirs' });
  queueCard(log, { qsoId: q.qsoId!, reason: 'ours' });
  assert.throws(() => editQso(cfg, log, s, q.id, { call: 'K2ZZZ' }), /paper QSL card/);
  assert.equal(log.qso(q.qsoId!)!.call, 'K1ZZZ');
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM qsl_cards').get() as { n: number }).n, 2);
  assert.equal(row(log, q.id).call, 'K1ZZZ');
});

// two connections to one file: the second writes in the middle of the first one's read and write
function pair() {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-two-'));
  const a = new Log(join(dir, 'log.db'), stations), b = new Log(join(dir, 'log.db'), stations);
  applySchemas(a); shortWaits(a); shortWaits(b);
  return { a, b, done: () => { a.db.close(); b.db.close(); rmSync(dir, { recursive: true, force: true }); } };
}
const between = (log: Log, then: () => void) => {
  const find = log.findMatch.bind(log);
  let once = false;
  log.findMatch = (...x) => { const r = find(...x); if (!once) { once = true; then(); } return r; };
};
const REC = { CALL: 'K1ZZZ', QSO_DATE: '20250601', TIME_ON: '120000', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL' };

test('two processes cannot store one contact twice', () => {
  for (const first of [(l: Log) => l.addQso(REC, 'one'), (l: Log) => logOrHold(cfg, l, { ...REC }, 'w')]) {
    const { a, b, done } = pair();
    let refused: unknown;
    between(a, () => { try { b.addQso(REC, 'two'); } catch (e) { refused = e; } });
    first(a);
    assert.ok(isBusy(refused), 'the second writer waits its turn');
    b.addQso(REC, 'two'); // its retry
    assert.equal(b.qsos().length, 1);
    done();
  }
});

test('a calendar answer for a deleted session sets nothing on another', () => {
  const log = fresh();
  const s = start(log, { title: 'Some Test' });
  log.db.prepare('DELETE FROM contest_sessions WHERE id = ?').run(s.id);
  const t = start(log, { title: 'Some Test' });
  assert.notEqual(t.id, s.id);
  const later = { ...t, startedAt: '2000-01-01T00:00:00.000Z' }; // the session that asked, under the same number
  setWindow(log, later, [{ title: 'Some Test', start: '2000-01-02T00:00:00Z', end: '2000-01-02T23:59:00Z' }]);
  assert.equal((log.db.prepare('SELECT from_at FROM contest_sessions WHERE id = ?').get(t.id) as { from_at: string | null }).from_at, null);
});

test('control characters never add a line to a Cabrillo file', () => {
  const log = fresh();
  const s = start(log, { category: { club: 'Radio\r\nQSO: forged', name: 'A\u2028B' } });
  assert.equal(s.category.club, 'Radio  QSO: forged');
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'C\nT' }, force: true });
  // one saved before this rule is cleaned as it is written
  log.db.prepare('UPDATE contest_sessions SET category = ? WHERE id = ?').run(JSON.stringify({ address: '1 Main\nEND-OF-LOG:' }), s.id);
  const out = cabrillo(log, updateSession(log, s.id, {}), stations[0]).split('\r\n');
  assert.ok(out.every((l) => !/[\u0000-\u001f\u2028\u2029]/.test(l)));
  assert.ok(out.includes('ADDRESS: 1 Main END-OF-LOG:'));
});

test('a scan is what its type says, and numbers are not used twice', () => {
  const log = fresh();
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-scan-'));
  const url = (type: string, b: Buffer) => `data:image/${type};base64,${b.toString('base64')}`;
  assert.throws(() => addScan(log, dir, { image: url('png', Buffer.alloc(300, 7)) }), /not a PNG/);
  assert.throws(() => addScan(log, dir, { image: url('jpeg', PNG) }), /not a JPG/);
  const first = addScan(log, dir, { image: url('png', PNG) });
  log.db.prepare('DELETE FROM qsl_scans WHERE id = ?').run(first.id);
  assert.equal(addScan(log, dir, { image: url('png', PNG) }).id, first.id + 1);
  rmSync(dir, { recursive: true, force: true });

  const s = start(log);
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' } });
  const card = queueCard(log, { qsoId: q.qsoId! });
  log.db.prepare('DELETE FROM qsl_cards WHERE id = ?').run(card.id);
  assert.equal(queueCard(log, { qsoId: q.qsoId! }).id, card.id + 1);
  deleteQso(log, s, q.id);
  assert.equal(logQso(cfg, log, s, { call: 'K2ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' } }).id, q.id + 1);
});

test('a report, name or grid corrected on the QSO page is not undone by a later contest fix', () => {
  const log = fresh();
  const s = start(log);
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' } });
  log.editQso(q.qsoId!, { rstRcvd: '559', rstSent: '579', grid: 'DM79' });
  const seen = sessionView(log, s).qsos[0]!;
  assert.deepEqual([seen.rcvd.rst, seen.sent.rst], ['559', '579']);
  assert.match(cabrillo(log, getSession(log, s.id)!, stations[0]), / 579 .* 559 /);
  const a = editQso(cfg, log, s, q.id, { rcvd: { ...seen.rcvd, loc: 'RI' } });
  const f = fields(log, a.qso.qsoId!);
  assert.deepEqual([f.RST_RCVD, f.RST_SENT, f.GRIDSQUARE, f.STATE], ['559', '579', 'DM79', 'RI']);

  const n = createSession(cfg, log, { def: 'NAQP', sent: { name: 'PAT', loc: 'CO' } });
  const p = logQso(cfg, log, n, { call: 'K2ZZZ', freq: 14035, mode: 'CW', rcvd: { name: 'SAM', loc: 'CT' } });
  log.editQso(p.qsoId!, { name: 'Samuel' });
  let r = editQso(cfg, log, n, p.id, { rcvd: { name: 'SAM', loc: 'MA' } });
  assert.deepEqual([fields(log, r.qso.qsoId!).NAME, fields(log, r.qso.qsoId!).STATE], ['Samuel', 'MA']);
  r = editQso(cfg, log, n, p.id, { rcvd: { name: 'TOM', loc: 'MA' } });
  assert.equal(fields(log, r.qso.qsoId!).NAME, 'TOM', 'what the contest fix does change wins');
  log.editQso(r.qso.qsoId!, { name: 'Thomas' });
  r = editQso(cfg, log, n, p.id, { call: 'K3ZZZ' });
  assert.equal(fields(log, r.qso.qsoId!).NAME, 'TOM', 'another station: the old one keeps nothing');
});

test('a contact moved to a band the contest does not have stops counting', () => {
  const log = fresh();
  const s = start(log);
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' } });
  assert.ok(sessionView(log, s).stats.score > 0);
  log.editQso(q.qsoId!, { band: '20M' });
  const v = sessionView(log, s);
  assert.match(v.qsos[0]!.out!, /20M is not a band of this contest/);
  assert.deepEqual([v.stats.qsos, v.stats.score], [0, 0]);
  assert.match(cabrillo(log, s, stations[0]), /X-QSO:/);
});

test('a scan that cannot be stored leaves no file behind', () => {
  const log = fresh();
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-scan-'));
  log.db.exec("CREATE TRIGGER no_room BEFORE UPDATE ON qsl_scans BEGIN SELECT RAISE(ABORT, 'no room'); END");
  assert.throws(() => addScan(log, dir, { image: `data:image/png;base64,${PNG.toString('base64')}` }), /no room/);
  assert.deepEqual(readdirSync(join(dir, 'qsl-scans')), []);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM qsl_scans').get() as { n: number }).n, 0);
  rmSync(dir, { recursive: true, force: true });
});

test('a serial number is never given out twice', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'ARRL-SS', sent: { prec: 'A', check: '15', section: 'CO' } });
  const x = (call: string) => logQso(cfg, log, s, { call, freq: 14035, mode: 'CW', rcvd: { nr: '1', prec: 'A', check: '90', section: 'CT' } });
  x('K1ZZZ');
  const second = x('K2ZZZ');
  deleteQso(log, s, second.id);
  assert.equal(sessionView(log, s).nextSerial, 3);
  assert.equal(x('K3ZZZ').sent.nr, '3');
});

test('a typed date far from the rest of the contest log is not taken without a second look', () => {
  const log = fresh();
  const s = start(log);
  const q = { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' }, ts: '2025-03-01T16:00:00Z' };
  const first = logQso(cfg, log, s, q); // typed in later: the first one says when the contest was
  assert.throws(() => logQso(cfg, log, s, { ...q, call: 'K2ZZZ', ts: '2024-03-01T16:05:00Z' }), /more than a week/);
  logQso(cfg, log, s, { ...q, call: 'K2ZZZ', ts: '2025-03-02T10:00:00Z' });
  assert.throws(() => editQso(cfg, log, s, first.id, { ts: '2024-03-01T16:00:00Z' }), /more than a week/);
  assert.equal(editQso(cfg, log, s, first.id, { ts: '2024-03-01T16:00:00Z', force: true }).qso.ts, '2024-03-01T16:00:00.000Z');
});

test('null for a title, reason, note or via means empty', () => {
  const log = fresh();
  const s = start(log);
  assert.equal(updateSession(log, s.id, { title: null }).title, '');
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' } });
  const card = queueCard(log, { qsoId: q.qsoId!, via: 'K9ZZZ', reason: 'r' });
  const c = updateCard(log, card.id, { via: null, reason: null, note: null });
  assert.deepEqual([c.via, c.reason, c.note], ['', '', '']);
  assert.equal(queueCard(log, { qsoId: q.qsoId!, via: null }).via, '');
});

const route = (method: string, path: string) => qsl.routes!.find((r) => r.method === method && (typeof r.path === 'string' ? r.path === path : r.path.test(path)))!;
const call = (log: Log, method: string, path: string, body: unknown, dataDir = '') => route(method, path).handle({
  cfg: { ...cfg, dataDir }, log, params: { id: path.split('/').at(-1) }, body: async () => body,
} as never);

test('QSL settings are all checked before any is saved', async () => {
  const log = fresh();
  await call(log, 'PUT', '/api/qsl/settings', { returnAddress: 'kept', postageUs: 80 });
  await call(log, 'PUT', '/api/qsl/settings', { returnAddress: 'new', postageUs: 90, postageIntl: 0 });
  assert.deepEqual([log.getState('qsl.return'), log.getState('qsl.postage.us')], ['kept', '80']);
  await call(log, 'PUT', '/api/qsl/settings', { returnAddress: null });
  assert.equal(log.getState('qsl.return'), '');
});

test('a scan that cannot be deleted keeps its picture', async () => {
  const log = fresh();
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-scan-'));
  const sc = addScan(log, dir, { image: `data:image/png;base64,${PNG.toString('base64')}` });
  log.db.exec("CREATE TRIGGER keep BEFORE DELETE ON qsl_scans BEGIN SELECT RAISE(ABORT, 'no'); END");
  await assert.rejects(async () => call(log, 'DELETE', `/api/qsl/scans/${sc.id}`, {}, dir), /no/);
  assert.deepEqual(readdirSync(join(dir, 'qsl-scans')), [`${sc.id}.png`]);
  rmSync(dir, { recursive: true, force: true });
});
