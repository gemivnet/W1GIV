import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { rustSchema, SCHEMA_FILE } from '../scripts/rust-schema.js';

test('the tables the Rust server makes are the ones written here (tsx scripts/rust-schema.ts)', () => {
  assert.equal(readFileSync(SCHEMA_FILE, 'utf8'), rustSchema());
});
