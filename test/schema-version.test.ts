// The schema version moves with the schema, upgrades leave a backup, and a newer log is refused.
import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync as realMkdtemp, existsSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import { checkSchema, markSchema, NewerSchema, SCHEMA_FINGERPRINTS, SCHEMA_VERSION, schemaFingerprint } from '../src/schema.ts';

// Every folder this file makes is removed when the file's tests end.
const madeDirs: string[] = [];
const mkdtempSync = (prefix: string): string => {
  const d = realMkdtemp(prefix);
  madeDirs.push(d);
  return d;
};
after(() => {
  for (const d of madeDirs) rmSync(d, { recursive: true, force: true });
});

test('the schema fingerprint is recorded for SCHEMA_VERSION (bump it when the schema changes)', () => {
  const log = new Log(':memory:', []);
  applySchemas(log);
  const now = schemaFingerprint(log.db);
  log.close();
  assert.equal(SCHEMA_FINGERPRINTS[SCHEMA_VERSION], now,
    `the schema changed: set SCHEMA_VERSION to ${SCHEMA_VERSION + 1} in src/schema.ts and record ${SCHEMA_VERSION + 1}: '${now}' in SCHEMA_FINGERPRINTS`);
});

test('a new log needs no backup and is marked', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-schema-'));
  const path = join(dir, 'w1giv.sqlite');
  assert.deepEqual(checkSchema(path, '1.0.0'), { found: 0 });
  const log = new Log(path, []); applySchemas(log); markSchema(log.db); log.close();
  assert.equal(checkSchema(path, '1.0.0').found, SCHEMA_VERSION);
  assert.ok(!existsSync(join(dir, 'backups')));
});

test('an older log is copied aside before it is upgraded, once per run', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-schema-'));
  const path = join(dir, 'w1giv.sqlite');
  const log = new Log(path, []); log.setState('x', 'kept'); log.close(); // user_version 0: from before versions
  const a = checkSchema(path, '1.2.3');
  assert.equal(a.found, 0);
  assert.ok(a.backup && existsSync(a.backup), 'a backup was made');
  const copy = new DatabaseSync(a.backup!);
  assert.equal((copy.prepare("SELECT v FROM state WHERE k = 'x'").get() as { v: string }).v, 'kept');
  copy.close();
  const b = checkSchema(path, '1.2.3'); // not marked yet (the run failed before markSchema): a second copy, not an overwrite
  assert.notEqual(b.backup, a.backup);
  assert.equal(readdirSync(join(dir, 'backups')).length, 2);
});

test('a log from a newer W1GIV is refused, naming the backup', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-schema-'));
  const path = join(dir, 'w1giv.sqlite');
  const log = new Log(path, []); log.close();
  checkSchema(path, '1.0.0');
  const db = new DatabaseSync(path); db.exec(`PRAGMA user_version = ${SCHEMA_VERSION + 1}`); db.close();
  assert.throws(() => checkSchema(path, '1.0.0'), (e: Error) => e instanceof NewerSchema && /newer W1GIV/.test(e.message) && /pre-v1\.0\.0-schema0\.sqlite/.test(e.message));
});
