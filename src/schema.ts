// The database's schema version, so an upgrade can be undone and a downgrade cannot quietly damage the log.
//
// Every table is created with CREATE ... IF NOT EXISTS and every later column is added when it is missing (db.ts and
// each feature's `schema`), so a newer W1GIV opens an older log by itself. What that cannot do is go back: an older
// W1GIV on a log a newer one has changed may misread it. So the log records SCHEMA_VERSION in SQLite's user_version:
//   - opening a log with a LOWER number first copies it whole to <data>/backups/pre-v<app version>-schema<old>.sqlite
//     (the way back: stop W1GIV, put that file in place of w1giv.sqlite, run the older version);
//   - opening a log with a HIGHER number is refused, naming the backup to restore.
// test/schema-version.test.ts fails when the schema changes and SCHEMA_VERSION does not: bump it, record the new
// fingerprint it prints in SCHEMA_FINGERPRINTS, and say so in the changeset.
import { existsSync, mkdirSync, readdirSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { dirname, join } from 'node:path';
import { createHash } from 'node:crypto';

export const SCHEMA_VERSION = 7;

/** The fingerprint (see schemaFingerprint) of a fresh log at each schema version. */
export const SCHEMA_FINGERPRINTS: Record<number, string> = {
  1: 'c51ac27e555332db',
  2: '930e9f2e6e957901',
  3: '2ee4ab1a4e3bdb21',
  4: '91c5abe1b461c345',
  5: '26f92869fc3936f6',
  6: '712c9c9be92f96b2',
  7: '972c5b97a631702e',
};

/** A hash of every table, index and trigger definition, in a stable order. */
export function schemaFingerprint(db: DatabaseSync): string {
  const rows = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name").all() as { type: string; name: string; sql: string }[];
  const h = createHash('sha256');
  for (const r of rows) h.update(`${r.type}\0${r.name}\0${r.sql.replace(/\s+/g, ' ').trim()}\n`);
  return h.digest('hex').slice(0, 16);
}

export class NewerSchema extends Error {}

export interface SchemaCheck {
  /** user_version found in the file (0: a log from before schema versions, or a new one). */
  found: number;
  /** The copy made before this version changes the log, if one was made. */
  backup?: string;
}

/**
 * Call before opening the log for real use. Refuses a log from a newer W1GIV; copies a log from an older one aside.
 * A file that does not exist yet, or holds no tables, needs neither.
 */
export function checkSchema(dbPath: string, appVersion: string): SchemaCheck {
  if (dbPath === ':memory:' || !existsSync(dbPath)) return { found: 0 };
  const db = new DatabaseSync(dbPath, { timeout: 30_000 });
  try {
    const found = (db.prepare('PRAGMA user_version').get() as { user_version: number }).user_version;
    if (found > SCHEMA_VERSION) {
      const dir = join(dirname(dbPath), 'backups');
      const copies = existsSync(dir) ? readdirSync(dir).filter((f) => /^pre-v.*\.sqlite$/.test(f)).sort() : [];
      throw new NewerSchema(`this log was last opened by a newer W1GIV (schema ${found}; this is ${appVersion}, schema ${SCHEMA_VERSION}). `
        + 'Run that newer version again'
        + (copies.length ? `, or stop W1GIV and put a backup from ${dir} in place of ${dbPath} (newest: ${copies.at(-1)}).` : '.'));
    }
    if (found === SCHEMA_VERSION) return { found };
    const tables = (db.prepare("SELECT COUNT(*) n FROM sqlite_master WHERE type = 'table'").get() as { n: number }).n;
    if (!tables) return { found };
    const dir = join(dirname(dbPath), 'backups');
    mkdirSync(dir, { recursive: true });
    let backup = join(dir, `pre-v${appVersion.replace(/[^\w.-]/g, '_')}-schema${found}.sqlite`);
    for (let i = 2; existsSync(backup); i++) backup = join(dir, `pre-v${appVersion.replace(/[^\w.-]/g, '_')}-schema${found}-${i}.sqlite`);
    db.prepare('VACUUM INTO ?').run(backup);
    return { found, backup };
  } finally { db.close(); }
}

/** After the log and every feature's tables are in place: record the schema version they are at. */
export function markSchema(db: DatabaseSync): void {
  db.exec(`PRAGMA user_version = ${SCHEMA_VERSION}`);
}
