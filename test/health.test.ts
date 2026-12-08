// /api/health: a feed that never worked is fine during its first max age after start, stale after; only alerting
// feeds turn the reply into a 503.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { feeds, health } from '../src/features/health.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));

test('health: feeds go stale after their max age, and only alerting ones fail the check', async () => {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const cfg = { stations, lotw: { baseUrl: 'x' } } as unknown as Config;
  const saved = { ...process.env };
  Object.assign(process.env, { SATS_TX_URL: 'off', W1GIV_CTY_URL: 'off', W1GIV_WSJTX_PORT: 'off' });
  delete process.env.W1GIV_LICENSES_DIR; delete process.env.W1GIV_NET_DIRECTORY_CSV; delete process.env.W1GIV_HAMFEST_CSV;
  const route = health.routes![0]!;
  try {
    const now = feeds(cfg, log);
    assert.equal(now.find((f) => f.id === 'solar')!.stale, false, 'grace after start');
    assert.equal(now.find((f) => f.id === 'satnogs')!.enabled, false);
    assert.equal(now.find((f) => f.id === 'lotw')!.enabled, false, 'no LoTW login');
    const ok = await route.handle({ cfg, log } as never) as { ok: boolean };
    assert.equal(ok.ok, true);

    process.env.W1GIV_FAKE_NOW = new Date(Date.now() + 5 * 3600_000).toISOString();
    const later = feeds(cfg, log);
    assert.equal(later.find((f) => f.id === 'solar')!.stale, true);
    assert.equal(later.find((f) => f.id === 'tle')!.stale, false, '48 h allowed');
    const r = await route.handle({ cfg, log } as never) as { status: number; body: { ok: boolean; stale: string[] } };
    assert.equal(r.status, 503);
    assert.ok(r.body.stale.includes('solar'));
    assert.ok(!r.body.stale.includes('contests'), 'contests never alert');
  } finally {
    process.env = saved;
  }
});
