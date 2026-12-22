// The solar fetch's variables (the feed, the two waits) and the unit `solar` of W1GIV_RUST_OWNS: unset they change nothing,
// set they point the loop at a stand-in; owned by the Rust server this server starts no loop and /api/health reads the
// Rust server's copy from the log. Nothing leaves this machine.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { solar, solarHealth } from '../src/features/solar.ts';
import { ownedUnits, rustOwns } from '../src/owns.ts';
import { solarEveryMs, solarRetryMs } from '../src/gap.ts';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    from: 2024-01-01\n    dxcc: 291\n');
const cfg = { stations } as unknown as Config;

const withEnv = async (env: Record<string, string | undefined>, fn: () => Promise<void> | void) => {
  const saved = Object.fromEntries(Object.keys(env).map((k) => [k, process.env[k]]));
  for (const [k, v] of Object.entries(env)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; }
  try { await fn(); } finally { for (const [k, v] of Object.entries(saved)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; } }
};

const xml = (updated: string) => `<solar><solardata><updated>${updated}</updated><solarflux>120</solarflux><aindex>4</aindex><kindex>1</kindex><xray>B1.0</xray><sunspots>60</sunspots></solardata></solar>`;
const stamp = (msAgo: number) => new Date(Date.now() - msAgo).toISOString().replace(/^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d).*$/, (_m, y, mo, d, h, mi) => `${d} ${['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][Number(mo) - 1]} ${y} ${h}${mi} GMT`);

async function feed(body: () => string) {
  const seen: { url: string; ua?: string }[] = [];
  const server = createServer((req, res) => { seen.push({ url: req.url!, ua: req.headers['user-agent'] }); res.end(body()); }).listen(0, '127.0.0.1');
  await new Promise((r) => server.once('listening', r));
  return { seen, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/solar`, close: () => server.close() };
}

test('the waits: an hour and 10 minutes unless W1GIV_SOLAR_EVERY_MS and W1GIV_SOLAR_RETRY_MS say otherwise', async () => {
  await withEnv({ W1GIV_SOLAR_EVERY_MS: undefined, W1GIV_SOLAR_RETRY_MS: undefined }, () => {
    assert.equal(solarEveryMs(), 3_600_000);
    assert.equal(solarRetryMs(), 600_000);
  });
  await withEnv({ W1GIV_SOLAR_EVERY_MS: '250', W1GIV_SOLAR_RETRY_MS: '0' }, () => {
    assert.equal(solarEveryMs(), 250);
    assert.equal(solarRetryMs(), 0);
  });
  await withEnv({ W1GIV_SOLAR_EVERY_MS: 'soon', W1GIV_SOLAR_RETRY_MS: '-1' }, () => {
    assert.equal(solarEveryMs(), 3_600_000);
    assert.equal(solarRetryMs(), 600_000);
  });
});

test('the feed: N0NBH unless W1GIV_SOLAR_URL says otherwise, asked as before (user agent, 30 s limit)', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const real = globalThis.fetch;
  const asked: string[] = [];
  globalThis.fetch = (async (url: string) => { asked.push(String(url)); return new Response(xml(stamp(0))); }) as typeof fetch;
  let stop: (() => void) | void = undefined;
  try {
    await withEnv({ W1GIV_SOLAR_URL: undefined, W1GIV_RUST_OWNS: undefined, W1GIV_SOLAR_EVERY_MS: '3600000' }, async () => {
      stop = solar.start!(cfg, log);
      await new Promise((r) => setTimeout(r, 100));
    });
    (stop as (() => void) | undefined)?.();
    assert.deepEqual(asked, ['https://www.hamqsl.com/solarxml.php']);
  } finally { globalThis.fetch = real; log.close(); }
});

test('the loop fetches from W1GIV_SOLAR_URL, again after the wait, and keeps the copy in the log', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const f = await feed(() => xml(stamp(60_000)));
  let stop: (() => void) | void = undefined;
  try {
    await withEnv({ W1GIV_SOLAR_URL: f.url, W1GIV_SOLAR_EVERY_MS: '150', W1GIV_RUST_OWNS: undefined }, async () => {
      stop = solar.start!(cfg, log);
      await new Promise((r) => setTimeout(r, 420));
    });
    (stop as (() => void) | undefined)?.();
    assert.ok(f.seen.length >= 2, `${f.seen.length} requests`);
    assert.equal(f.seen[0]!.ua, 'w1giv-station-manager');
    const row = log.db.prepare('SELECT fetched_at, xml FROM solar_cache WHERE id = 1').get() as { fetched_at: string; xml: string };
    assert.match(row.xml, /<solarflux>120</);
    assert.equal((log.db.prepare('SELECT sfi FROM perf_solar').get() as { sfi: number }).sfi, 120);
    assert.equal(solarHealth().error, null);
  } finally { f.close(); log.close(); }
});

test('solar is a unit of its own: this server then starts no loop and asks nobody', async () => {
  assert.deepEqual(ownedUnits({ W1GIV_RUST_OWNS: 'solar' }), ['solar']);
  assert.deepEqual(ownedUnits({ W1GIV_RUST_OWNS: 'sync,solar,services' }), ['services', 'solar', 'sync']);
  assert.equal(rustOwns('solar', { W1GIV_RUST_OWNS: 'solar' }), true);
  assert.equal(rustOwns('solar', { W1GIV_RUST_OWNS: 'sync' }), false);
  assert.throws(() => ownedUnits({ W1GIV_RUST_OWNS: 'sync,suns' }), /units are lookup, psk, radio, sats, services, solar, spots, sync/);
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const f = await feed(() => xml(stamp(0)));
  try {
    await withEnv({ W1GIV_SOLAR_URL: f.url, W1GIV_SOLAR_EVERY_MS: '50', W1GIV_RUST_OWNS: 'solar' }, async () => {
      const stop = solar.start!(cfg, log);
      assert.equal(stop, undefined);
      await new Promise((r) => setTimeout(r, 250));
    });
    assert.equal(f.seen.length, 0);
  } finally { f.close(); log.close(); }
});

test('/api/health with the Rust server owning solar: the copy and the error come from the log', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  await withEnv({ W1GIV_RUST_OWNS: 'solar' }, () => {
    assert.deepEqual(solarHealth(log), { okAt: null, error: null });
    log.db.prepare('INSERT INTO solar_cache (id, fetched_at, xml) VALUES (1, ?, ?)').run('2025-03-03T19:00:00.000Z', xml(stamp(0)));
    assert.deepEqual(solarHealth(log), { okAt: '2025-03-03T19:00:00.000Z', error: null });
    log.setState('solar.error', 'HTTP 500');
    assert.deepEqual(solarHealth(log), { okAt: '2025-03-03T19:00:00.000Z', error: 'HTTP 500' });
    log.db.prepare('UPDATE solar_cache SET xml = ?').run(xml('01 Jan 2020 0000 GMT'));
    log.db.prepare("DELETE FROM state WHERE k = 'solar.error'").run();
    const h = solarHealth(log);
    assert.equal(h.okAt, '2020-01-01T00:00:00.000Z');
    assert.match(h.error!, /has not updated its data for \d+ hours/);
    // not owned: this server's own memory answers, whatever the log holds
    return withEnv({ W1GIV_RUST_OWNS: undefined }, () => { assert.notEqual(solarHealth(log).okAt, h.okAt); });
  });
  log.close();
});
