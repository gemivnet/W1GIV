// Contract test support for the Settings page, the setup wizard, the lookup providers and their routes
// (tests/setup_contract.rs, tests/lookup_providers.rs). Invented data only; the environment is exactly what the test
// gives (it clears everything else).
//
//   tsx setup-serve.ts <dir> seed    make an invented log, stored settings and certificate requests in <dir>
//   tsx setup-serve.ts <dir> serve   serve <dir> with the TypeScript server on 127.0.0.1 (nothing started)
//
// SEED_SETTINGS: JSON of settings to store (through SettingsStore, so secrets are sealed as the page seals them).
// SEED_EXTRAS=1: certificate requests, station computers, the operator warning accepted and PSK Reporter on.
// Both print one JSON line {port, db} when done.

import { mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const dir = resolve(process.argv[2] ?? '');
const mode = process.argv[3];
if (!process.argv[2] || (mode !== 'seed' && mode !== 'serve')) throw new Error('usage: setup-serve.ts <dir> seed|serve');
mkdirSync(dir, { recursive: true });

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));
const { applyStoredSettings, registerStore, SettingsStore } = await import(join(root, 'src/settings.ts'));

const store = registerStore(new SettingsStore(dir));
if (mode === 'seed') store.set(JSON.parse(process.env.SEED_SETTINGS ?? '{}'));
if (mode === 'serve') applyStoredSettings(store);
const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);

if (mode === 'serve') {
  const server = createApp(cfg, log);
  server.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port, db: cfg.dbPath })));
} else {
  if (process.env.SEED_EXTRAS === '1') {
    mkdirSync(join(dir, 'requests'), { recursive: true });
    for (const f of ['N0CALL-2025-06-14.tq5', 'K1ABC-2024-01-02.tq5', 'notes.txt']) writeFileSync(join(dir, 'requests', f), `invented request ${f}\n`);
    const add = log.db.prepare('INSERT INTO station_agents (name, token_hash, platform, version, created_at, last_seen) VALUES (?, ?, ?, ?, ?, ?)');
    const ago = (s: number) => new Date(Date.now() - s * 1000).toISOString();
    for (const [i, seen] of [ago(1), ago(3600), null].entries()) add.run(`shack-${i}`, `invented-${i}`, 'linux', '1.0.0', ago(9000), seen);
    log.setState('operator.ack', '2025-06-01T12:00:00.000Z');
    log.setState('psk.upload', 'on');
  }
  markSchema(log.db);
  log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
  log.close();
  console.log(JSON.stringify({ port: 0, db: cfg.dbPath }));
  process.exit(0);
}
