// The TypeScript server over a log of invented NanoVNA scans, for tests/contract_vna.rs. No features are started: no
// network, no radio. Prints one JSON line {port, db, antennas, scans} and serves until killed.
//
//   tsx vna-serve.ts <empty work dir>

import { mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const work = resolve(process.argv[2] ?? '');
if (!process.argv[2]) throw new Error('usage: vna-serve.ts <work dir>');
mkdirSync(work, { recursive: true });
for (const k of Object.keys(process.env)) if (/^(QRZ_|LOTW_|TQSL_|W1GIV_|CLUBLOG_|HAMQTH_|WRL_)/.test(k)) delete process.env[k];
Object.assign(process.env, { W1GIV_DATA: work, W1GIV_STATIONS: join(root, 'test/fixtures/stations.yaml'), W1GIV_DB: join(work, 'w1giv.sqlite'), TZ: 'UTC', W1GIV_WSJTX_PORT: 'off' });

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { seedVna } = await import('./vna-seed.ts');

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);
const seeded = seedVna(log, 5, 12, 60);
markSchema(log.db);
log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
const server = createApp(cfg, log).listen(0, '127.0.0.1', () => {
  console.log(JSON.stringify({ port: (server.address() as AddressInfo).port, db: cfg.dbPath, ...seeded }));
});
