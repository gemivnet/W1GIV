// Test support for tests/radio_rigs.rs: an invented log with one computer controlled radio, reached at a fake rigctld
// on 127.0.0.1. Nothing is started by itself and no address outside this machine is used.
//
//   tsx radio-serve.ts <dir> <rigctld port> seed|serve      prints one JSON line {port, db}

import { mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const [, , where, rigPort, mode] = process.argv;
if (!where || !rigPort || (mode !== 'seed' && mode !== 'serve')) throw new Error('usage: radio-serve.ts <dir> <port> seed|serve');
const dir = resolve(where);
mkdirSync(dir, { recursive: true });

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);

if (mode === 'serve') {
  const server = createApp(cfg, log);
  server.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port, db: cfg.dbPath })));
} else {
  const rigs = await import(join(root, 'src/features/rigs/index.ts'));
  rigs.saveRig(log, {
    name: 'Base', maker: 'Example', model: 'Example 7100', control: 'rigctld', rigctld: `127.0.0.1:${rigPort}`,
    hamlibModel: 3070, civ: 'CI-V 0x88', modes: ['SSB', 'CW', 'FM'], maxPower: 100, coverage: '0.03-199.999, 400-470', active: true,
  });
  rigs.saveAntenna(log, { name: 'Example Vertical', type: 'vertical', bands: ['40m', '20m'] });
  rigs.saveMemory(log, { name: 'N0CALL Repeater', freq: 146.61, offset: -0.6, tone: 100, category: 'Repeaters' });
  rigs.saveMemory(log, { name: 'Simplex', freq: 446.0, category: 'Repeaters' });
  rigs.assignSlot(log, 1, 1, 1, { name: 'RPT' });
  rigs.assignSlot(log, 2, 1, 2, { name: 'SIMP' });
  log.setState('operator.ack', '2025-01-01T00:00:00.000Z');
  markSchema(log.db);
  log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
  log.close();
  console.log(JSON.stringify({ port: 0, db: cfg.dbPath }));
  process.exit(0);
}
