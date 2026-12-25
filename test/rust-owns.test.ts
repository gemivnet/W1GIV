// W1GIV_RUST_OWNS: which units the Rust server runs, what the TypeScript server then hands over, and its internal
// routes. Nothing leaves this machine: the "Rust server" here is a stand-in on 127.0.0.1.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { createApp } from '../src/server.ts';
import { checkOwnsAgree, ownedUnits, rustOwns } from '../src/owns.ts';
import { kickUploads, requestRustSync } from '../src/kick.ts';
import { syncRest } from '../src/sync.ts';
import { gapMs, kickDelayMs, serviceWaitMs } from '../src/gap.ts';

const stations = parseStations(`callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    upload: true
`);

const withEnv = async (env: Record<string, string | undefined>, fn: () => Promise<void> | void) => {
  const saved = Object.fromEntries(Object.keys(env).map((k) => [k, process.env[k]]));
  for (const [k, v] of Object.entries(env)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; }
  try { await fn(); } finally { for (const [k, v] of Object.entries(saved)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; } }
};

/** A stand-in for the Rust server: writes down what it is asked and answers `owns`. */
async function standIn(owns: string[]) {
  const seen: { method: string; url: string; token?: string }[] = [];
  const server = createServer((req, res) => {
    seen.push({ method: req.method!, url: req.url!, token: req.headers['x-w1giv-internal'] as string | undefined });
    res.setHeader('content-type', 'application/json');
    res.end(JSON.stringify(req.url === '/api/internal/owns' ? { owns } : { ok: true }));
  }).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  return { seen, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, close: () => server.close() };
}

test('W1GIV_RUST_OWNS: a comma list of units, sorted; an unknown name is an error', () => {
  assert.deepEqual(ownedUnits({}), []);
  assert.deepEqual(ownedUnits({ W1GIV_RUST_OWNS: ' Sync , sync' }), ['sync']);
  assert.equal(rustOwns('sync', { W1GIV_RUST_OWNS: 'sync' }), true);
  assert.equal(rustOwns('sync', {}), false);
  assert.throws(() => ownedUnits({ W1GIV_RUST_OWNS: 'sync,rotator' }), /names rotator/);
});

test('services is a unit of its own and needs sync', () => {
  assert.deepEqual(ownedUnits({ W1GIV_RUST_OWNS: 'services,sync' }), ['services', 'sync']);
  assert.equal(rustOwns('services', { W1GIV_RUST_OWNS: 'sync,services' }), true);
  assert.equal(rustOwns('services', { W1GIV_RUST_OWNS: 'sync' }), false);
  assert.throws(() => ownedUnits({ W1GIV_RUST_OWNS: 'services' }), /services without sync/);
});

test('the service pauses and the kick delay: the defaults, shortened only by their variables', async () => {
  await withEnv({ W1GIV_SERVICE_GAP_MS: undefined, W1GIV_KICK_DELAY_MS: undefined, W1GIV_SERVICE_WAIT_MS: undefined }, () => {
    assert.equal(gapMs(1100), 1100);
    assert.equal(kickDelayMs(), 30_000);
    assert.equal(serviceWaitMs(), 20_000);
  });
  await withEnv({ W1GIV_SERVICE_GAP_MS: '0', W1GIV_KICK_DELAY_MS: '250', W1GIV_SERVICE_WAIT_MS: '600000' }, () => {
    assert.equal(gapMs(1100), 0);
    assert.equal(kickDelayMs(), 250);
    assert.equal(serviceWaitMs(), 600_000);
  });
  await withEnv({ W1GIV_SERVICE_GAP_MS: 'soon', W1GIV_KICK_DELAY_MS: '-5' }, () => {
    assert.equal(gapMs(1100), 1100);
    assert.equal(kickDelayMs(), 30_000);
  });
});

test('kickUploads goes to the Rust server when it owns the sync, and carries the delay', async () => {
  const rust = await standIn(['sync']);
  const log = new Log(':memory:', stations);
  try {
    await withEnv({ W1GIV_RUST_OWNS: 'sync', W1GIV_RUST_URL: rust.url, W1GIV_INTERNAL_TOKEN: 'tok' }, async () => {
      kickUploads({ stations } as unknown as Config, log, 60_000);
      assert.equal(await requestRustSync(), true);
      await new Promise((r) => setTimeout(r, 100));
    });
    assert.deepEqual(rust.seen, [
      { method: 'POST', url: '/api/internal/kick-uploads?delay=60000', token: 'tok' },
      { method: 'POST', url: '/api/internal/run-sync', token: 'tok' },
    ]);
    // not owned: nothing is sent
    rust.seen.length = 0;
    await withEnv({ W1GIV_RUST_OWNS: undefined, W1GIV_RUST_URL: rust.url, W1GIV_INTERNAL_TOKEN: 'tok' }, async () => {
      kickUploads({ stations } as unknown as Config, log);
      assert.equal(await requestRustSync(), false);
    });
    assert.deepEqual(rust.seen, []);
  } finally { rust.close(); log.close(); }
});

test('both sides refuse to start when they disagree about what Rust owns', async () => {
  const rust = await standIn(['sync']);
  try {
    await checkOwnsAgree({ W1GIV_RUST_OWNS: 'sync', W1GIV_RUST_URL: rust.url, W1GIV_INTERNAL_TOKEN: 'tok' });
    await assert.rejects(checkOwnsAgree({ W1GIV_RUST_URL: rust.url, W1GIV_INTERNAL_TOKEN: 'tok' }), /disagrees/);
    await assert.rejects(checkOwnsAgree({ W1GIV_RUST_OWNS: 'sync' }), /W1GIV_RUST_URL and W1GIV_INTERNAL_TOKEN/);
    // the Rust server not up yet: its own check runs when it starts
    await checkOwnsAgree({ W1GIV_RUST_OWNS: 'sync', W1GIV_RUST_URL: 'http://127.0.0.1:9', W1GIV_INTERNAL_TOKEN: 'tok' });
    await checkOwnsAgree({});
  } finally { rust.close(); }
});

test('a Rust server that is up and will not say: not a proven difference, so this one starts and says so', async () => {
  const server = createServer((_req, res) => { res.writeHead(403); res.end('{"error":"refused"}'); }).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  try {
    await checkOwnsAgree({ W1GIV_RUST_OWNS: 'solar', W1GIV_RUST_URL: url, W1GIV_INTERNAL_TOKEN: 'tok' });
    await checkOwnsAgree({ W1GIV_RUST_URL: url, W1GIV_INTERNAL_TOKEN: 'tok' });
  } finally { server.close(); }
});

test('the internal routes: loopback and the token only; kick-uploads runs the timers here, owns and sync-rest answer', async () => {
  const log = new Log(':memory:', stations);
  const cfg = { stations, dbPath: ':memory:' } as unknown as Config;
  const server = createApp(cfg, log).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  try {
    await withEnv({ W1GIV_INTERNAL_TOKEN: 'tok', W1GIV_RUST_OWNS: 'sync' }, async () => {
      const call = (method: string, path: string, token?: string) => fetch(`${base}${path}`, { method, headers: token ? { 'x-w1giv-internal': token } : {} });
      assert.equal((await call('POST', '/api/internal/kick-uploads')).status, 403);
      assert.equal((await call('POST', '/api/internal/sync-rest', 'bad')).status, 403);
      assert.equal((await call('GET', '/api/internal/owns')).status, 403);
      assert.deepEqual(await (await call('GET', '/api/internal/owns', 'tok')).json(), { owns: ['sync'], problem: null });
      // nothing linked: the rest of the nightly run has nothing to do
      assert.deepEqual(await (await call('POST', '/api/internal/sync-rest', 'tok')).json(), {});
      // with the Rust server owning the sync this must still start the timers HERE (and not send itself in a loop)
      assert.deepEqual(await (await call('POST', '/api/internal/kick-uploads?only=clublog&delay=5', 'tok')).json(), { ok: true });
      assert.deepEqual(await (await call('POST', '/api/internal/kick-uploads', 'tok')).json(), { ok: true });
    });
    assert.deepEqual(await syncRest(cfg, log), {});
  } finally { server.close(); log.close(); }
});
