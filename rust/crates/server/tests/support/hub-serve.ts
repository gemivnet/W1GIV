// Test support for tests/hub_live.rs: the seeded log of radio-serve.ts served with the WSJT-X link and what belongs to
// it started (not the feeds: nothing here leads outside this machine).
//
//   tsx hub-serve.ts <dir>                          prints one JSON line {port, db}

import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const [, , where] = process.argv;
if (!where) throw new Error('usage: hub-serve.ts <dir>');

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { wsjtx } = await import(join(root, 'src/features/wsjtx.ts'));
const { boost } = await import(join(root, 'src/features/boost.ts'));
const { digital } = await import(join(root, 'src/features/digital/index.ts'));

const { useResolver } = await import(join(root, 'src/features/spots.ts'));

const { settleDefault } = await import(join(root, 'src/features/pskupload.ts'));
const { sstv } = await import(join(root, 'src/features/sstv/index.ts'));
const { shortWaits } = await import(join(root, 'src/dbsafe.ts'));
const { tuneFeature } = await import(join(root, 'src/features/tune.ts'));

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);
useResolver(log); // as the spots feature's start does
settleDefault(log); // and the PSK Reporter upload's, without the uploader: it would send to the real one
const server = createApp(cfg, log);
// as `serve` does: this thread runs the radio's rules, so it never sits waiting for another program's lock
shortWaits(log);
for (const f of [wsjtx, boost, digital, sstv, tuneFeature]) f.start?.(cfg, log);
server.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port, db: cfg.dbPath })));
