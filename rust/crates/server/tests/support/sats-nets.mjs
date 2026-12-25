// Puts the invented sample net directory into a seeded log, for tests/sats_contract.rs.
//   tsx sats-nets.mjs <w1giv.sqlite>
import { readFileSync } from 'node:fs';
import { Log } from '../../../../../src/db.ts';
import { storeDirectory } from '../../../../../src/features/nets.ts';

const log = new Log(process.argv[2], []);
storeDirectory(log, readFileSync(new URL('../../../../../test/fixtures/net-directory.csv', import.meta.url), 'utf8'), new Date('2026-12-01T00:00:00Z'));
