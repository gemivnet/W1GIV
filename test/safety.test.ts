// The server stays up and loses nothing: a locked or full log, junk on the network, odd requests, heavy pages.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { connect } from 'node:net';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { AddressInfo } from 'node:net';
import { noStations, parseStations, type Config } from '../src/config.js';
import { Log } from '../src/db.js';
import { flushDeferred, inTx, pruneOld, rollback, shortWaits, writable, writeProblem } from '../src/dbsafe.js';
import { importAdif } from '../src/importer.js';
import { applySchemas } from '../src/features/index.js';
import { recordMessage, flush, search } from '../src/features/digital/messages.js';
import { recordRx } from '../src/features/perf.js';
import { ensureRefColumns } from '../src/features/psk.js';
import { parseChirp, writeChirp } from '../src/features/rigs/chirp.js';
import { retryUnlogged, stopUnlogged, unloggedCount, unloggedTiming } from '../src/features/unlogged.js';
import { encode, Hub } from '../src/features/wsjtx.js';
import { clearDead, releaseOwn } from '../src/locks.js';
import { offload, BadQuestion, stopThreads } from '../src/offload.js';
import { createApp, guard } from '../src/server.js';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: EN52aa\n    dxcc: 291\n    from: 2020-01-01\n');
/** Logged, or kept for review (the server did not hear the contact). */
const kept = (log: Log) => log.qsos({}).length + (log.db.prepare('SELECT COUNT(*) n FROM wsjtx_pending').get() as { n: number }).n;
const status = { dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: false, rxDf: 1500, txDf: 1500, deCall: 'N0CALL', deGrid: 'EN52', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: '', txMessage: '' };
const sleep = (ms: number) => new Promise((r) => { setTimeout(r, ms); });
const until = async (f: () => boolean, ms = 5000) => { const t = Date.now(); while (!f()) { assert.ok(Date.now() - t < ms, 'in time'); await sleep(20); } };

function onDisk(t: { after: (f: () => void) => void }) {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-safety-')), file = join(dir, 'w1giv.sqlite');
  const log = new Log(file, stations);
  applySchemas(log); shortWaits(log);
  const cfg = { stations, qrzLogbooks: {}, dataDir: dir, lotw: { baseUrl: '' }, tqsl: { helper: 'true' }, tqslDir: dir } as unknown as Config;
  t.after(() => { stopUnlogged(log); stopThreads(log); try { log.close(); } catch { /* closed */ } rmSync(dir, { recursive: true, force: true }); });
  return { dir, file, log, cfg };
}
/** Another program holding the log. */
function holder(file: string) { const db = new DatabaseSync(file); db.exec('BEGIN IMMEDIATE'); return { release: () => { db.exec('ROLLBACK'); db.close(); } }; }
function hubOf(cfg: Config, log: Log) {
  const hub = new Hub(log, cfg);
  (hub as unknown as { send: () => Promise<void> }).send = async () => {};
  return hub;
}
const from = { address: '127.0.0.1', port: 50000 };
const hms = () => new Date().toISOString();
const adif = (call: string) => `<CALL:${call.length}>${call} <QSO_DATE:8>${hms().slice(0, 10).replace(/-/g, '')} <TIME_ON:6>${hms().slice(11, 19).replace(/:/g, '')} <BAND:3>20m <MODE:3>FT8 <FREQ:9>14.075200 <RST_SENT:3>-05 <RST_RCVD:3>-12 <STATION_CALLSIGN:6>N0CALL <MY_GRIDSQUARE:6>EN52aa <EOR>`;
async function serve(t: { after: (f: () => void) => void }, cfg: Config, log: Log) {
  const s = createApp(cfg, log).listen(0, '127.0.0.1');
  await new Promise((r) => s.on('listening', r));
  t.after(() => { s.closeAllConnections(); s.close(); });
  const port = (s.address() as AddressInfo).port;
  return { port, url: `http://127.0.0.1:${port}` };
}
const raw = (port: number, head: string) => new Promise<string>((res, rej) => {
  const c = connect(port, '127.0.0.1', () => c.write(head)); let out = '';
  c.setTimeout(3000, () => { c.destroy(); rej(new Error(`no answer to ${head.slice(0, 30)}`)); });
  c.on('data', (b) => { out += b; }); c.on('end', () => res(out)); c.on('close', () => res(out)); c.on('error', () => res(out));
});

test('safety: another program holding the log never holds up the server, and nothing is lost', async (t) => {
  const { file, log, cfg } = onDisk(t);
  unloggedTiming.retryMs = 50;
  const hub = hubOf(cfg, log), { url } = await serve(t, cfg, log);
  hub.handle(encode.status('WSJT-X', status), from);
  const h = holder(file);
  const t0 = performance.now();
  for (let i = 0; i < 30; i++) hub.handle(encode.decode('WSJT-X', { isNew: true, timeMs: Date.now() % 86400_000, snr: -10, dt: 0.1, df: 500 + i * 50, mode: '~', message: `CQ K1AB${String.fromCharCode(65 + i % 26)} FN42`, lowConfidence: false, offAir: false }), from);
  hub.handle(encode.adif('WSJT-X', adif('K9ZZA')), from);
  flush(log); flushDeferred(log);
  assert.ok(performance.now() - t0 < 8000, 'a moment, not the 30 seconds of the command line');
  assert.equal(log.qsos({}).length, 0);
  assert.match(hub.json().instances[0]!.notice!.text, /in use by another program/);
  // a QSO typed in on the page waits for the lock without stopping anything else
  const typed = fetch(`${url}/api/qsos`, { method: 'POST', headers: { 'X-W1GIV': '1' }, body: adif('K8ZZB') });
  await sleep(150);
  assert.equal((await fetch(`${url}/healthz`)).status, 200, 'busy is not broken');
  h.release();
  assert.equal((await typed).status, 200);
  await until(() => kept(log) === 2);
  await until(() => { flush(log); flushDeferred(log, true); return (log.db.prepare('SELECT COUNT(*) n FROM perf_rx').get() as { n: number }).n >= 26; });
  assert.ok((log.db.prepare('SELECT COUNT(*) n FROM digital_messages').get() as { n: number }).n >= 26, 'decodes kept too');
});

test('safety: a full disk: the QSO is kept in a file, the page says so, and it goes in later', async (t) => {
  const { dir, log, cfg } = onDisk(t);
  unloggedTiming.retryMs = 50;
  const hub = hubOf(cfg, log);
  hub.handle(encode.status('WSJT-X', status), from);
  const pages = (log.db.prepare('PRAGMA page_count').get() as { page_count: number }).page_count;
  log.db.exec(`PRAGMA max_page_count = ${pages}`); // the database cannot grow: SQLITE_FULL, as on a full disk
  log.db.exec('CREATE TEMP TRIGGER no_room BEFORE INSERT ON main.wsjtx_pending BEGIN UPDATE main.state SET v = hex(randomblob(4000000)) WHERE k = \'qsos.id_high\'; END');
  hub.handle(encode.adif('WSJT-X', adif('K9ZZA')), from);
  const i = hub.json().instances[0]!;
  assert.match(i.notice!.text, /K9ZZA could not be saved.*full/);
  assert.equal(i.logged[0]!.id, null);
  const file = join(dir, 'unlogged.adi');
  assert.match(readFileSync(file, 'utf8'), /<CALL:5>K9ZZA/);
  // after a restart it is still there
  const again = new Log(join(dir, 'w1giv.sqlite'), stations);
  assert.equal(unloggedCount(again), 1);
  again.close();
  log.db.exec(`DROP TRIGGER temp.no_room; PRAGMA max_page_count = 1000000`);
  await until(() => kept(log) === 1);
  assert.ok(!existsSync(file), 'the file goes when the log has it');
  assert.equal(unloggedCount(log), 0);
});

test('safety: a QSO left in the file by a stopped server goes in at the next start', async (t) => {
  const { dir, log } = onDisk(t);
  unloggedTiming.retryMs = 20;
  writeFileSync(join(dir, 'unlogged.adi'), '<CALL:5>K9ZZA <BAND:3>20m <APP_W1GIV_FROM:6>WSJT-X <APP_W1GIV_HOLD:4>hmm! <EOR>\n');
  const got: unknown[] = [];
  retryUnlogged(log, (u) => { got.push(u); });
  await until(() => got.length === 1);
  assert.deepEqual(got[0], { rec: { CALL: 'K9ZZA', BAND: '20m' }, instance: 'WSJT-X', hold: 'hmm!' });
});

test('safety: /healthz fails when the log cannot be written', async (t) => {
  const { log, cfg } = onDisk(t);
  const { url } = await serve(t, cfg, log);
  log.db.exec('PRAGMA query_only = 1');
  const r = await fetch(`${url}/healthz`);
  assert.equal(r.status, 503);
  assert.match((await r.json() as { error: string }).error, /cannot be written/);
  log.db.exec('PRAGMA query_only = 0');
  assert.equal(writeProblem(log, 0), null);
});

test('safety: a rollback that fails does not hide the real error', () => {
  const db = new DatabaseSync(':memory:');
  assert.throws(() => inTx(db, () => { db.exec('ROLLBACK'); throw new Error('disk is full'); }), /disk is full/);
  db.close();
  assert.doesNotThrow(() => rollback(db));
});

test('safety: a long import lets the server breathe, and can be undone as one', async () => {
  const log = new Log(':memory:', stations);
  const text = Array.from({ length: 240 }, (_, i) => adif(`K${i % 10}${String.fromCharCode(65 + Math.floor(i / 26), 65 + (i % 26))}Z`)).join('\n');
  let beats = 0; const b = setInterval(() => { beats++; }, 1);
  const r = await importAdif(log, text, 'import:old.adi');
  clearInterval(b);
  assert.equal(r.added + r.merged, 240);
  assert.ok(beats > 3, `${beats} beats`);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM log_imports').get() as { n: number }).n, 1);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM log_import_rows WHERE import_id = ?').get(r.importId!) as { n: number }).n, log.qsos({}).length);
});

test('safety: an import that fails part way remembers what went in', async () => {
  const log = new Log(':memory:', stations);
  const text = Array.from({ length: 60 }, (_, i) => adif(`K${i % 10}${String.fromCharCode(65 + Math.floor(i / 26), 65 + (i % 26))}Z`)).join('\n');
  const add = log.addQso.bind(log); let n = 0;
  log.addQso = ((...a: Parameters<typeof add>) => { if (n++ === 40) throw new Error('no room'); return add(...a); }) as typeof log.addQso;
  await assert.rejects(importAdif(log, text, 'import:old.adi'), /no room/);
  assert.equal(log.qsos({}).length, 30);
  const imp = log.db.prepare('SELECT id, added FROM log_imports').get() as { id: number; added: number };
  assert.equal(imp.added, 30);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM log_import_rows').get() as { n: number }).n, 30);
});

test('safety: a stopped run\'s sync lock does not outlive it; a running one\'s does', () => {
  const log = new Log(':memory:', stations);
  assert.ok(log.tryLock('sync'));
  assert.ok(!log.tryLock('sync'));
  assert.deepEqual(releaseOwn(log), ['sync']);
  assert.ok(log.tryLock('sync'));
  const at = new Date().toISOString(), put = (k: string, v: object) => log.setState(`lock.${k}`, JSON.stringify({ at, ...v }));
  const host = JSON.parse(log.getState('lock.sync')!).host as string;
  put('sync', { pid: 424242, host }); put('qrz', { pid: 515151, host }); put('old', { pid: 515151, host: 'another-container' }); put('legacy', { pid: process.pid });
  assert.deepEqual(clearDead(log, (pid) => pid === 515151).sort(), ['legacy', 'old', 'sync']);
  assert.ok(log.getState('lock.qrz'));
});

test('safety: no profiles and a full log: refused', (t) => {
  const { dir, file, log } = onDisk(t);
  assert.equal(noStations({ stations: [], stationsPath: 'x' }, log), null, 'a new, empty log is fine');
  log.addQso({ CALL: 'K9ZZA', QSO_DATE: '20260105', TIME_ON: '0100', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52aa' }, 't');
  assert.match(noStations({ stations: [], stationsPath: 'x' }, log)!, /1 QSOs/);
  const r = spawnSync(process.execPath, ['--import', 'tsx', 'src/cli.ts', 'reassign'], { encoding: 'utf8', env: { PATH: process.env.PATH, W1GIV_DB: file, W1GIV_DATA: dir } });
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stderr, /no station profiles/);
  assert.equal(log.qsos({})[0]!.station, 'home');
});

test('safety: another site cannot read /api/', () => {
  const g = (method: string, url: string, site: string) => guard({ method, url, headers: { host: 'x', 'sec-fetch-site': site } })?.status;
  assert.equal(g('GET', '/api/qsos', 'cross-site'), 403);
  assert.equal(g('HEAD', '/api/qsos', 'cross-site'), 403);
  assert.equal(g('GET', '//API/qsos', 'cross-site'), 403);
  assert.equal(g('GET', '/api/qsos', 'same-origin'), undefined);
  assert.equal(g('GET', '/api/qsos', 'none'), undefined);
  assert.equal(g('GET', '/digital', 'cross-site'), undefined, 'a link from elsewhere opens the page');
});

test('safety: junk on the WSJT-X port neither starts nor evicts an instance', (t) => {
  t.after(() => { delete process.env.W1GIV_FAKE_NOW; });
  const log = new Log(':memory:', stations); applySchemas(log);
  const hub = hubOf({ stations } as Config, log), at = (s: string) => { process.env.W1GIV_FAKE_NOW = `2026-01-10T${s}Z`; };
  at('12:00:00');
  const st = (id: string, addr: string, o: object = {}) => hub.handle(encode.status(id, { ...status, ...o }), { address: addr, port: 1 });
  st('WSJT-X', '127.0.0.1');
  for (let i = 0; i < 100; i++) { hub.handle(encode.heartbeat(`junk${i}`), { address: '10.0.0.9', port: 2 }); st(`bad${i}`, '10.0.0.9', { deCall: '' }); st(`bad${i}`, '10.0.0.9', { mode: '' }); }
  assert.deepEqual([...hub.instances.keys()], ['WSJT-X']);
  for (let i = 0; i < 100; i++) { at(`12:00:${String(1 + Math.floor(i / 10)).padStart(2, '0')}`); st(`fake${i}`, `10.0.0.${i}`); st(`more${i}`, '10.0.0.9'); st('WSJT-X', '127.0.0.1'); }
  assert.ok(hub.instances.has('WSJT-X') && hub.instances.size <= 8);
  assert.ok([...hub.instances.values()].filter((i) => i.address === '10.0.0.9').length <= 4);
  // an id does not stay taken for good
  at('13:30:00'); st('fake0', '10.0.0.200');
  assert.equal(hub.instances.get('fake0')?.address, '10.0.0.200');
  // a QSO from a WSJT-X nothing else was heard from is not thrown away
  hub.handle(encode.adif('New', adif('K9ZZA')), { address: '10.0.0.201', port: 3 });
  assert.equal(kept(log), 1);
});

test('safety: odd requests get a proper answer', async (t) => {
  const { log, cfg } = onDisk(t);
  const { url, port } = await serve(t, cfg, log);
  const h = 'Host: x\r\nConnection: close\r\n\r\n';
  for (const p of ['//', '///x', '//[', '/%']) assert.match(await raw(port, `GET ${p} HTTP/1.1\r\n${h}`), /^HTTP\/1\.1 [2-4]\d\d/, p);
  const head = await fetch(`${url}/api/qsos`, { method: 'HEAD' });
  assert.equal(head.status, 200); assert.equal(await head.text(), '');
  for (const q of ['limit=abc', 'limit=-1', 'offset=x', 'limit=1.5']) assert.equal((await fetch(`${url}/api/qsos?${q}`)).status, 400, q);
  assert.equal((await fetch(`${url}/api/qsos?limit=5&offset=0`)).status, 200);
  const post = (body: string, type = 'application/json') => fetch(`${url}/api/qsos`, { method: 'POST', headers: { 'X-W1GIV': '1', 'content-type': type }, body });
  assert.equal((await post('{nope')).status, 400);
  assert.match(await raw(port, `POST /api/qsos HTTP/1.1\r\nX-W1GIV: 1\r\nContent-Length: 99999999\r\n${h}`), /^HTTP\/1\.1 413/);
});

test('safety: a formula in a memory name is only text in the CSV, and reads back', () => {
  const m = { name: '=1+1', freq: 146_520_000, mode: 'FM', offset: 0, toneMode: '' as const, tone: null, group: 'Simplex', notes: '@x, "y"', location: 1 };
  const csv = writeChirp([m]);
  assert.ok(!/(^|,)"?[=@]/m.test(csv), csv);
  const [back] = parseChirp(csv);
  assert.deepEqual([back!.name, back!.notes], [m.name, m.notes]);
});

test('safety: a message search that ran out of time says how far it got', () => {
  const log = new Log(':memory:', stations); applySchemas(log);
  recordMessage(log, { at: Date.now() - 20 * 86400_000, band: '20M', dial: 14_074_000, df: 1, mode: 'FT8', snr: 0, message: 'CQ K9ZZA EN52', call: 'K9ZZA' });
  assert.equal(search(log, 'EN52', 10, Date.now(), -1).searchedTo !== null, true);
  const all = search(log, 'EN52', 10);
  assert.equal(all.rows.length, 1); assert.equal(all.searchedTo, null);
});

test('safety: neighbors older than 90 days go, in pieces', async () => {
  const log = new Log(':memory:', stations); applySchemas(log); ensureRefColumns(log);
  const ins = log.db.prepare("INSERT INTO psk_ref_rx (at, band, sender, rx_call, snr) VALUES (?, '20M', ?, 'N1NBR', 0)");
  for (let i = 0; i < 50; i++) ins.run(1000 + Math.floor(i / 2), `K${i}ZZA`);
  assert.equal(await pruneOld(log, 'psk_ref_rx', 'at', 1020, 7), 40);
  assert.equal((log.db.prepare('SELECT MIN(at) m FROM psk_ref_rx').get() as { m: number }).m, 1020);
});

test('safety: the Performance page is worked out in another thread, from the same log', async (t) => {
  const { log, cfg } = onDisk(t);
  ensureRefColumns(log);
  const now = Date.now();
  for (let i = 0; i < 40; i++) {
    const at = now - 3600_000 - i * 15_000;
    recordRx(log, { at, band: '20m', freq: 14_075_000, mode: 'FT8', call: `K${i % 5}ZZA`, grid: 'FN42', snr: -5, dt: 0 });
    log.db.prepare("INSERT INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr, mode) VALUES (?, '20M', ?, ?, 'EN52', -8, 'FT8')").run(Math.floor(at / 1000) + 4, `K${i % 5}ZZA`, `N${i % 7}NBR`);
  }
  flushDeferred(log, true);
  const { url } = await serve(t, cfg, log);
  const p = `r:${new Date(now - 86400_000).toISOString()},${new Date(now).toISOString()}`;
  const r = await (await fetch(`${url}/api/perf/score?p=${p}`)).json() as { rx: { db: number; pairs: number; neighbors: string[] } };
  assert.equal(r.rx.neighbors.length, 7);
  assert.ok(r.rx.pairs >= 7);
  assert.equal((await fetch(`${url}/api/perf/score?p=nonsense`)).status, 400, 'a bad question is still told so');
  assert.equal((await fetch(`${url}/api/perf/daily?band=20M&days=2`)).status, 200);
  assert.equal((await fetch(`${url}/api/perf/status`)).status, 200);
  assert.equal((await fetch(`${url}/api/psk?minutes=10080`)).status, 200);
  assert.equal((await fetch(`${url}/api/digital/review?days=1`)).status, 200);
  const m = await (await fetch(`${url}/api/digital/messages?q=ZZZ`)).json() as { complete: boolean };
  assert.equal(m.complete, true);
  await assert.rejects(offload(cfg, log, 'perf', 'perf.score', { p: 'x' }, () => 1), BadQuestion);
  assert.ok(await writable(log, 0));
});

test('Halt goes out at once while another program holds the log; a change to the log waits its turn', async (t) => {
  const { file, log, cfg } = onDisk(t);
  const { url } = await serve(t, cfg, log);
  const h = holder(file);
  t.after(() => { try { h.release(); } catch { /* released */ } });
  const post = (p: string, body: object) => fetch(`${url}${p}`, { method: 'POST', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: JSON.stringify(body) });
  const t0 = Date.now();
  const r = await post('/api/wsjtx/halt', {});
  assert.ok(Date.now() - t0 < 1000, `${Date.now() - t0} ms`);
  assert.equal(r.status, 422, 'it reached the route (no WSJT-X here to stop)');
  const t1 = Date.now(), slow = post('/api/wsjtx/tries', { tries: 2 });
  setTimeout(() => h.release(), 700);
  assert.equal((await slow).status, 200);
  assert.ok(Date.now() - t1 >= 600);
});

test('a busted QSO read again from a file stays busted; a later contact is its own', (t) => {
  const { log } = onDisk(t);
  const rec = { CALL: 'K1ABC', QSO_DATE: '20260108', TIME_ON: '120000', BAND: '20m', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52aa' };
  const a = log.addQso(rec, 'one.adi')!;
  log.setLotw(a.id, { status: 'uploaded', uploadedAt: '2026-01-09T00:00:00Z' });
  log.deleteQso(a.id);
  const again = log.addQso(rec, 'two.adi')!;
  assert.deepEqual([again.id, again.created], [a.id, false]);
  assert.equal((JSON.parse(log.qso(a.id)!.fields) as Record<string, string>).APP_W1GIV_BUSTED, 'Y');
  assert.equal(log.addQso({ ...rec, TIME_ON: '121000' }, 'two.adi')!.created, true);
});
