// What a sync lock must guarantee when its holder was paused or could not write its beats, when an upload got no answer,
// and when another run or a stop gets in the way. Stand-ins only; every name, key and token is invented.
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { mock, test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseQrzLogbooks, parseStations, type Config } from '../src/config.ts';
import { msUntil, sync, upload } from '../src/sync.ts';
import { qrzSync } from '../src/qrzlog/sync.ts';
import * as locks from '../src/locks.ts';
import { CATCH_UP_DELAY_MS, createApp, schedule } from '../src/server.ts';
import { kickUploads, requestRustSync } from '../src/kick.ts';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    from: 2024-01-01\n    dxcc: 291\n    state: CO\n    upload: true\n    tqsl_location: Home\n');
const rec = (o: Record<string, string> = {}) => ({ CALL: 'K1ABC', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...o });
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const theirs = () => JSON.stringify({ at: new Date().toISOString(), pid: 1, host: 'another-container', id: 'theirs', beat: new Date().toISOString() });
const accepted = () => new Response('<!-- .UPL. accepted -->');

function setup() {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-locks3-'));
  const tq = join(dir, 'tqsl');
  mkdirSync(tq);
  const helper = join(dir, 'fake-crq');
  // signing takes a moment, so a test can change things while it runs
  writeFileSync(helper, '#!/bin/sh\nif [ "$1" = sign ]; then : > "$TQSLDIR/signing"; sleep 0.3; echo "<Rec_Type:8>tCONTACT" > "$3"; exit 0; fi\nprintf "N0CALL\\tdxcc=291\\tstatus=active\\tqso_from=2020-01-01\\tqso_to=\\n"\n');
  chmodSync(helper, 0o755);
  const cfg = { stations, dataDir: dir, tqslDir: tq, stationsPath: join(dir, 'stations.yaml'), tqsl: { keyPassword: 'invented', helper }, lotw: { username: 'u', password: 'p', baseUrl: 'https://lotw.invalid' } } as unknown as Config;
  const log = new Log(':memory:', stations);
  log.addQso(rec(), 'test');
  const posts: number[] = [];
  const lotw = (answer: () => Response | Promise<Response> = accepted) => (async () => { posts.push(Date.now()); return answer(); }) as unknown as typeof fetch;
  return { cfg, log, posts, lotw, tq, done: () => rmSync(dir, { recursive: true, force: true }) };
}
const status = (log: Log) => log.qsos({}).map((r) => r.lotw_status);
/** Run `change` while the helper signs. */
async function whileSigning(t: ReturnType<typeof setup>, change: () => void) {
  const p = upload(t.cfg, t.log, { fetchImpl: t.lotw() });
  const { existsSync } = await import('node:fs');
  for (let i = 0; i < 500 && !existsSync(join(t.tq, 'signing')); i++) await sleep(2);
  change();
  return p;
}

test('a run whose lock another took over while it signed sends nothing', async () => {
  const t = setup();
  try {
    assert.ok(t.log.tryLock('sync'));
    const [u] = await whileSigning(t, () => t.log.setState('lock.sync', theirs()));
    assert.equal(t.posts.length, 0);
    assert.match(u!.meaning, /nothing sent.*lock/);
    assert.deepEqual(status(t.log), ['new']);
    assert.match(t.log.getState('lock.sync')!, /theirs/, 'their lock is left alone');
    t.log.unlock('sync');
  } finally { t.done(); }
});

test('a row that is no longer new just before the POST stops it, and an answer never takes in_lotw back', async () => {
  const t = setup();
  try {
    const [u] = await whileSigning(t, () => t.log.db.exec("UPDATE qsos SET lotw_status = 'in_lotw'"));
    assert.equal(t.posts.length, 0);
    assert.equal(u!.sent, false);
    t.log.db.exec("UPDATE qsos SET lotw_status = 'new'");
    await upload(t.cfg, t.log, { fetchImpl: t.lotw(() => { t.log.db.exec("UPDATE qsos SET lotw_status = 'in_lotw'"); return accepted(); }) });
    assert.deepEqual(status(t.log), ['in_lotw']);
  } finally { t.done(); }
});

test('a POST with no answer is not sent again for an hour, then only after a later download', async () => {
  const t = setup();
  try {
    const cut = () => { throw new TypeError('fetch failed'); };
    await upload(t.cfg, t.log, { fetchImpl: t.lotw(cut) });
    assert.equal(t.posts.length, 1);
    await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
    assert.equal(t.posts.length, 1, 'sent again at once');
    assert.match(t.log.events(1)[0]!.summary, /1 QSOs waiting for LoTW to show them; sent \d{4}-\d\d-\d\d \d\d:\d\d UTC, sent again by the first sync after \d{4}-\d\d-\d\d \d\d:\d\d UTC/);
    // two hours on, but no download since
    const id = t.log.qsos({})[0]!.id;
    t.log.setState('lotw.unanswered', JSON.stringify({ [id]: new Date(Date.now() - 7_200_000).toISOString() }));
    await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
    assert.equal(t.posts.length, 1);
    t.log.setState('lotw.pulled', new Date().toISOString());
    await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
    assert.equal(t.posts.length, 2);
    assert.deepEqual(status(t.log), ['uploaded']);
    assert.equal(t.log.getState('lotw.unanswered'), undefined);
  } finally { t.done(); }
});

test('a POST LoTW refused, or never got, goes again at once', async () => {
  for (const first of [
    () => new Response('<!-- .UPL. rejected -->'),
    () => new Response('busy', { status: 503 }),
    () => { throw new TypeError('fetch failed', { cause: { code: 'ECONNREFUSED' } }); },
  ]) {
    const t = setup();
    try {
      await upload(t.cfg, t.log, { fetchImpl: t.lotw(first) });
      await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
      assert.equal(t.posts.length, 2);
    } finally { t.done(); }
  }
});

test('a beat more than two minutes ahead is dead; unlock without a lock of its own deletes nothing; a stopping process takes none', () => {
  const at = (ms: number) => ({ beat: new Date(Date.now() + ms).toISOString() });
  assert.equal(locks.lockLive(at(60_000)), true);
  assert.equal(locks.lockLive(at(3_600_000)), false);
  const log = new Log(':memory:', stations);
  log.setState('lock.sync', theirs());
  log.unlock('sync');
  assert.ok(log.getState('lock.sync'));
  locks.stopNewWork?.();
  try { assert.equal(log.tryLock('qrz'), false); } finally { locks.stopNewWork?.(false); }
});

test('QRZ: nothing is changed there once the lock is another run\'s', async () => {
  const log = new Log(':memory:', stations);
  log.qrzFrom = '2000-01-01';
  log.addQso(rec(), 'test');
  log.addQso(rec({ CALL: 'K2XYZ', TIME_ON: '1600' }), 'test');
  const cfg = { stations, qrzLogbooks: parseQrzLogbooks('home=AAAA-1111-BBBB-2222'), dataDir: '/nonexistent' } as unknown as Config;
  const inserts: string[] = [];
  const fetchImpl = (async (_url: string, init: RequestInit) => {
    const action = new URLSearchParams(String(init.body)).get('ACTION');
    if (action === 'INSERT') { inserts.push(action); log.setState('lock.qrz', theirs()); return new Response(`RESULT=OK&LOGID=${inserts.length}&COUNT=1`); }
    return new Response(action === 'STATUS' ? 'RESULT=OK&CALLSIGN=N0CALL&COUNT=0' : 'RESULT=OK&COUNT=0');
  }) as unknown as typeof fetch;
  await qrzSync(cfg, log, { fetchImpl, delayMs: 0 });
  assert.equal(inserts.length, 1);
  assert.match(log.events(5).map((e) => e.summary).join('\n'), /nothing sent/);
});

test('the Rust server not taking a kick or a sync request is asked again', async (t) => {
  const seen: string[] = [];
  let refuse = 2;
  const server = createServer((req, res) => { seen.push(req.url!); res.writeHead(refuse-- > 0 ? 503 : 200); res.end('{}'); }).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  const env = { W1GIV_RUST_OWNS: 'services,sync', W1GIV_RUST_URL: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, W1GIV_INTERNAL_TOKEN: 'invented', W1GIV_KICK_RETRY_MS: '50' };
  const was = { ...process.env };
  Object.assign(process.env, env);
  t.after(() => { server.close(); for (const k of Object.keys(env)) if (was[k] === undefined) delete process.env[k]; });
  const log = new Log(':memory:', stations);
  kickUploads({ stations } as unknown as Config, log);
  for (let i = 0; i < 100 && seen.length < 3; i++) await sleep(20);
  assert.deepEqual(seen, ['/api/internal/kick-uploads', '/api/internal/kick-uploads', '/api/internal/kick-uploads']);
  refuse = 1; seen.length = 0;
  assert.equal(await requestRustSync(), true, 'never run here');
  for (let i = 0; i < 100 && seen.length < 2; i++) await sleep(20);
  assert.deepEqual(seen, ['/api/internal/run-sync', '/api/internal/run-sync']);
});

test('the nightly run that meets a held lock waits for it instead of being dropped', async (t) => {
  process.env.W1GIV_CATCH_UP_MS = '1000';
  t.after(() => { delete process.env.W1GIV_CATCH_UP_MS; });
  const now = new Date(2026, 2, 1, 2, 59, 59);
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now });
  const log = new Log(':memory:', stations);
  log.setState('lock.sync', theirs());
  // nothing linked: no catch-up, and the run itself ends at once ("LOTW_USERNAME is not set")
  schedule({ stations, syncAt: '03:00', lotw: {}, tqsl: {}, dbPath: ':memory:' } as unknown as Config, log);
  const settle = async () => { for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r)); };
  t.mock.timers.tick(2000); await settle();
  assert.equal(log.getState('sync.last'), undefined);
  log.db.exec("DELETE FROM state WHERE k = 'lock.sync'");
  t.mock.timers.tick(1500); await settle();
  assert.match(log.getState('sync.last') ?? '', /LOTW_USERNAME/);
});

test('a nightly run stopped during LoTW starts nothing more and is not written down as done', async () => {
  const t = setup();
  const real = globalThis.fetch;
  const last = JSON.stringify({ started: new Date(Date.now() - 50 * 3600_000).toISOString(), ok: true });
  const calls: string[] = [];
  // the stop arrives while LoTW is being asked
  globalThis.fetch = (async (url: string | URL) => { calls.push(String(url)); locks.stopNewWork?.(); return new Response('<APP_LoTW_NUMREC:1>0\n<eoh>\n'); }) as typeof fetch;
  mock.timers.enable({ apis: ['setTimeout'] });
  try {
    t.log.setState('sync.last', last);
    schedule({ ...t.cfg, syncAt: '03:30' }, t.log);
    mock.timers.tick(CATCH_UP_DELAY_MS);
    // long enough for the run to sign and send, had it gone on (timers are mocked, the clock is not)
    for (const end = Date.now() + 2000; Date.now() < end;) await new Promise((r) => setImmediate(r));
    assert.ok(calls.length > 0, 'the run started');
    assert.deepEqual(calls.filter((u) => u.includes('/lotw/upload')), [], 'nothing sent');
    assert.deepEqual(status(t.log), ['new']);
    assert.equal(t.log.getState('sync.last'), last);
  } finally { locks.stopNewWork?.(false); mock.timers.reset(); globalThis.fetch = real; delete process.env.W1GIV_CONFIRM_DELAY_MS; t.done(); }
});

test('a time from a wrong clock counts from now, and what is no time is dropped', async () => {
  const t = setup();
  try {
    const id = t.log.qsos({})[0]!.id;
    t.log.setState('lotw.unanswered', JSON.stringify({ [id]: new Date(Date.now() + 48 * 3600_000).toISOString() }));
    await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
    assert.equal(t.posts.length, 0);
    assert.ok(Date.parse((JSON.parse(t.log.getState('lotw.unanswered')!) as Record<string, string>)[id]!) <= Date.now());
    t.log.setState('lotw.unanswered', JSON.stringify({ [id]: 5, 77: 'soon', 78: null }));
    await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
    assert.equal(t.posts.length, 1);
    assert.equal(t.log.getState('lotw.unanswered'), undefined);
  } finally { t.done(); }
});

/** The server's own sync (POST /api/sync), with LoTW and the monitor standing in. */
async function served(t: ReturnType<typeof setup>, run: (sync: () => Promise<{ ok: boolean; uploads: { ok: boolean; meaning: string }[] }>, seen: { posts: number; pulls: number; beats: string[] }) => Promise<void>) {
  const real = globalThis.fetch;
  process.env.W1GIV_CONFIRM_DELAY_MS = '20';
  const seen = { posts: 0, pulls: 0, beats: [] as string[] };
  globalThis.fetch = (async (url: string | URL) => {
    const u = String(url);
    if (u.includes('monitor.invalid')) { seen.beats.push(new URL(u).searchParams.get('status')!); return new Response('ok'); }
    if (u.includes('/lotw/upload')) { seen.posts++; return accepted(); }
    seen.pulls++;
    return new Response('<APP_LoTW_NUMREC:1>0\n<eoh>\n');
  }) as typeof fetch;
  const server = createApp({ ...t.cfg, kumaPushUrl: 'https://monitor.invalid/push', qrzLogbooks: {} }, t.log);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  try {
    const at = `http://127.0.0.1:${(server.address() as AddressInfo).port}/api/sync`;
    await run(async () => (await (await real(at, { method: 'POST', headers: { 'X-W1GIV': '1' } })).json()) as never, seen);
  } finally { server.closeAllConnections(); server.close(); globalThis.fetch = real; delete process.env.W1GIV_CONFIRM_DELAY_MS; t.done(); }
}

test('contacts that wait are no failure, and a retry sends them the same day', async () => {
  const t = setup();
  await served(t, async (sync, seen) => {
    const at = new Date(Date.now() - 3600_000 + 1500).toISOString();
    t.log.setState('lotw.unanswered', JSON.stringify({ [t.log.qsos({})[0]!.id]: at }));
    const r = await sync();
    assert.equal(r.ok, true);
    assert.ok(r.uploads[0]!.meaning.startsWith(`waiting for LoTW to show them; sent ${at.slice(0, 10)} ${at.slice(11, 16)} UTC, sent again by the first sync after `), r.uploads[0]!.meaning);
    assert.deepEqual(seen.beats, ['up']);
    assert.ok(t.log.getState('sync.retry'), 'no retry set');
    assert.equal(seen.posts, 0);
    for (let i = 0; i < 300 && (seen.posts === 0 || t.log.getState('sync.retry')); i++) await sleep(20);
    assert.equal(seen.posts, 1);
    assert.ok(seen.pulls >= 2, 'downloaded first');
    assert.equal(t.log.getState('sync.retry'), undefined);
  });
});

test('a run that lost its lock writes, reports and retries nothing', async () => {
  const t = setup();
  await served(t, async (sync, seen) => {
    t.log.addQso(rec({ CALL: 'K2XYZ', TIME_ON: '1600' }), 'test');
    const held = t.log.qsos({}).find((q) => q.call === 'K2XYZ')!.id;
    t.log.setState('lotw.unanswered', JSON.stringify({ [held]: new Date().toISOString(), 4040: new Date().toISOString() }));
    const p = sync();
    const { existsSync } = await import('node:fs');
    for (let i = 0; i < 500 && !existsSync(join(t.tq, 'signing')); i++) await sleep(2);
    t.log.setState('lock.sync', theirs());
    const r = await p;
    assert.ok(r.uploads.some((u) => /lost its lock/.test(u.meaning)), JSON.stringify(r.uploads));
    assert.equal(t.log.getState('sync.last'), undefined);
    assert.equal(t.log.getState('sync.retry'), undefined);
    assert.deepEqual(seen.beats, []);
    assert.deepEqual(Object.keys(JSON.parse(t.log.getState('lotw.unanswered')!) as object), [String(held)], 'the entry of a contact that is gone');
  });
});

test('a POST without an answer is made again twice by itself, then by hand or the nightly run', async () => {
  const hung = () => { throw new DOMException('The operation was aborted due to timeout', 'TimeoutError'); };
  for (const answer of [() => new Response('bad gateway', { status: 502 }), () => new Response('gateway timeout', { status: 504 }), () => new Response('a page of something else'), hung]) {
    const t = setup();
    process.env.W1GIV_UNANSWERED_WAIT_MS = '5';
    try {
      const run = async (auto: boolean) => {
        await sleep(10);
        t.log.setState('lotw.pulled', new Date().toISOString());
        return upload(t.cfg, t.log, { fetchImpl: t.lotw(answer), auto });
      };
      await run(true);
      await run(true);
      const third = await run(true);
      assert.match(third[0]!.meaning, /sent again by the nightly sync at \d{4}-\d\d-\d\d \d\d:\d\d UTC/);
      for (let i = 0; i < 4; i++) await run(true);
      assert.equal(t.posts.length, 3);
      assert.match((await run(true))[0]!.meaning, /^waiting for LoTW to show them; sent .*, sent again by the nightly sync at /);
      await run(false);
      assert.equal(t.posts.length, 4, 'by hand');
      // never reached says nothing about the POST before: still no tries left
      await sleep(10);
      t.log.setState('lotw.pulled', new Date().toISOString());
      await upload(t.cfg, t.log, { fetchImpl: t.lotw(() => { throw new TypeError('fetch failed', { cause: { code: 'ECONNREFUSED' } }); }) });
      await run(true);
      assert.equal(t.posts.length, 5);
      await sleep(10);
      await upload(t.cfg, t.log, { fetchImpl: t.lotw() });
      assert.equal(t.log.getState('lotw.resent'), undefined);
    } finally { delete process.env.W1GIV_UNANSWERED_WAIT_MS; t.done(); }
  }
});

test('retries, the inbox and restarts together post a contact three times, the nightly run again', async () => {
  const t = setup();
  process.env.W1GIV_UNANSWERED_WAIT_MS = '20';
  const real = globalThis.fetch;
  let posts = 0;
  globalThis.fetch = (async (url: string | URL) => {
    if (String(url).includes('/lotw/upload')) { posts++; return new Response('bad gateway', { status: 502 }); }
    return new Response('<APP_LoTW_NUMREC:1>0\n<eoh>\n');
  }) as typeof fetch;
  const server = createApp({ ...t.cfg, qrzLogbooks: {} }, t.log);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  try {
    const at = `http://127.0.0.1:${(server.address() as AddressInfo).port}/api/sync`;
    await (await real(at, { method: 'POST', headers: { 'X-W1GIV': '1' } })).json();
    await sleep(2500);
    assert.equal(posts, 3);
    assert.equal(t.log.getState('sync.retry'), undefined);
  } finally { server.closeAllConnections(); server.close(); globalThis.fetch = real; delete process.env.W1GIV_UNANSWERED_WAIT_MS; t.done(); }
});

/** The one contact was sent two hours ago with no answer, and `tries` automatic posts of it were made since. */
function sentBefore(t: ReturnType<typeof setup>, tries: number): { id: number; at: string } {
  const id = t.log.qsos({})[0]!.id, at = new Date(Date.now() - 7_200_000).toISOString();
  t.log.setState('lotw.unanswered', JSON.stringify({ [id]: at }));
  t.log.setState('lotw.resent', JSON.stringify({ [id]: tries }));
  t.log.setState('lotw.pulled', new Date().toISOString());
  return { id, at };
}

test('a refusal says nothing about an earlier POST that got no answer: its time and count stay', async () => {
  for (const no of [() => new Response('busy', { status: 503 }), () => new Response('no', { status: 400 }), () => new Response('<!-- .UPL. rejected -->')]) {
    const t = setup();
    try {
      const { id, at } = sentBefore(t, 1);
      await upload(t.cfg, t.log, { fetchImpl: t.lotw(no), auto: true });
      assert.equal(t.posts.length, 1);
      assert.deepEqual(JSON.parse(t.log.getState('lotw.unanswered') ?? '{}'), { [id]: at });
      assert.deepEqual(JSON.parse(t.log.getState('lotw.resent') ?? '{}'), { [id]: 1 });
    } finally { t.done(); }
  }
});

test('a nightly run stopped and caught up again and again posts three times, not every hour', async () => {
  const t = setup();
  process.env.W1GIV_UNANSWERED_WAIT_MS = '5';
  try {
    let posts = 0;
    const fetchImpl = (async (url: string | URL) => {
      if (String(url).includes('/lotw/upload')) { posts++; return new Response('bad gateway', { status: 502 }); }
      return new Response('<APP_LoTW_NUMREC:1>0\n<eoh>\n');
    }) as unknown as typeof fetch;
    for (let i = 0; i < 6; i++) { await sleep(10); await sync(t.cfg, t.log, { qrz: true, fetchImpl }); }
    assert.equal(posts, 3);
  } finally { delete process.env.W1GIV_UNANSWERED_WAIT_MS; t.done(); }
});

test('within the hour before the nightly run, what sends a capped contact is the first sync after the hour', async () => {
  const t = setup();
  try {
    sentBefore(t, 2);
    const soon = new Date(Date.now() + 30 * 60_000);
    const syncAt = `${soon.getHours()}:${soon.getMinutes()}`;
    assert.ok(msUntil(syncAt) < 3600_000);
    const [u] = await upload({ ...t.cfg, syncAt }, t.log, { fetchImpl: t.lotw(() => new Response('bad gateway', { status: 502 })) });
    assert.match(u!.meaning, /502; sent again by the first sync after \d{4}-/);
  } finally { t.done(); }
});

test('when all that waits has had its tries, a later sync is to look, not to try', async () => {
  const t = setup();
  const real = globalThis.fetch;
  globalThis.fetch = (async () => { throw new TypeError('fetch failed'); }) as typeof fetch;
  mock.timers.enable({ apis: ['setTimeout'] });
  try {
    sentBefore(t, 2);
    t.log.setState('sync.last', JSON.stringify({ started: new Date().toISOString(), ok: false }));
    t.log.setState('sync.retry', JSON.stringify({ at: new Date(Date.now() - 1000).toISOString(), attempt: 0 }));
    schedule({ ...t.cfg, syncAt: '03:30' }, t.log);
    mock.timers.tick(CATCH_UP_DELAY_MS);
    const said = () => t.log.events(10).map((e) => e.summary).find((s) => / again at /.test(s));
    for (const end = Date.now() + 3000; Date.now() < end && !said();) await new Promise((r) => setImmediate(r));
    assert.match(said() ?? '', /looking again at \d\d:\d\d UTC/);
  } finally { mock.timers.reset(); globalThis.fetch = real; t.done(); }
});
