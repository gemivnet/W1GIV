// /api/health: each feed against its maximum age (just inside is fine, just past is stale), the grace after start
// for a feed that never worked, which feeds alert, and the summary Kuma reads.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { feeds, health } from '../src/features/health.ts';
import { spotSources } from '../src/features/spots.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const H = 3600_000;

test('health: feeds against their max age, grace after start, and the summary', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const cfg = { stations, lotw: { baseUrl: 'x' } } as unknown as Config;
  const saved = { ...process.env };
  Object.assign(process.env, { SATS_TX_URL: 'off', W1GIV_CTY_URL: 'off', W1GIV_WSJTX_PORT: 'off', W1GIV_NET_DIRECTORY_CSV: 'x', W1GIV_HAMFEST_CSV: 'x' });
  delete process.env.W1GIV_LICENSES_DIR;
  const route = health.routes![0]!;
  const call = async (q = '') => route.handle({ cfg, log, url: new URL(`http://x/api/health${q}`) } as never) as Promise<{ ok: boolean; summary: string; stale: string[] } & { status?: number }>;
  const sp = spotSources();
  const before = JSON.stringify(sp);
  const at = (msAgo: number) => new Date(Date.now() - msAgo).toISOString();
  const nets = (okAgo: number) => {
    log.db.exec('DELETE FROM nets_sources');
    for (const s of ['directory', 'hamfests']) log.db.prepare('INSERT INTO nets_sources (source, attempted_at, ok_at, rows) VALUES (?, ?, ?, 1)').run(s, at(okAgo), at(okAgo));
  };
  const stale = (id: string) => feeds(cfg, log).find((f) => f.id === id)!.stale;
  try {
    // never worked: fine during its max age after start
    assert.equal(stale('solar'), false);
    assert.equal((await call()).summary, 'ok');

    // the sheets refetch once a day: 13 h old is normal, 31 h is not
    nets(13 * H);
    assert.equal(stale('directory'), false);
    nets(31 * H);
    assert.equal(stale('directory'), true);
    assert.equal(stale('hamfests'), true);
    let r = await call();
    assert.equal(r.ok, false);
    assert.equal(r.summary, 'stale: directory, hamfests');
    assert.equal(r.status, undefined, '200 by default, so Kuma can read the summary');
    const strict = await call('?strict=1') as unknown as { status: number };
    assert.equal(strict.status, 503);
    nets(1 * H);

    // spot feeds judge the last parsed line or poll, not the socket
    Object.assign(sp.cluster, { enabled: true, connected: true, okAt: at(50 * 60_000) });
    Object.assign(sp.rbn, { enabled: true, connected: true, okAt: at(70 * 60_000) });
    Object.assign(sp.pota, { enabled: true, connected: false, okAt: at(5 * 60_000), lastError: 'HTTP 502' });
    assert.equal(stale('cluster'), false);
    assert.equal(stale('rbn'), true, 'connected but no spot line for 70 min');
    assert.equal(stale('pota'), false, 'one failed poll is not an outage');

    // later on: solar never worked past its 4 h, contests never alert
    process.env.W1GIV_FAKE_NOW = new Date(Date.now() + 5 * H).toISOString();
    r = await call();
    assert.ok(r.stale.includes('solar'));
    assert.ok(!r.stale.includes('contests'));
    assert.ok(!r.stale.includes('lotw'));
  } finally {
    process.env = saved;
    Object.assign(sp, JSON.parse(before));
  }
});
