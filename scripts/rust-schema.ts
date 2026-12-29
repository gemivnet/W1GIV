// What the Rust server that runs alone (W1GIV_SERVER=rust-only) takes from the TypeScript sources: the SQL itself,
// so that a log either server makes is the same to the letter, and the features' routes. test/rust-schema.test.ts fails when
// the file is not what this script gives now. Run: tsx scripts/rust-schema.ts
import { readFileSync, writeFileSync } from 'node:fs';
import { FEATURES } from '../src/features/index.js';

export const SCHEMA_FILE = new URL('../rust/crates/server/src/alone/schema.json', import.meta.url);

export function rustSchema(): string {
  const db = readFileSync(new URL('../src/db.ts', import.meta.url), 'utf8');
  const core = /\nconst SCHEMA = `([^`]*)`;/.exec(db)?.[1];
  if (!core) throw new Error('src/db.ts: no SCHEMA');
  // every route a feature has: what the server that runs alone refuses, rather than calls unknown, when it cannot answer
  const routes = FEATURES.flatMap((f) => (f.routes ?? []).map((r) => [r.method, typeof r.path === 'string' ? `^${r.path}$` : r.path.source]));
  return `${JSON.stringify({ core, features: FEATURES.flatMap((f) => (f.schema ? [{ name: f.name, sql: f.schema }] : [])), routes }, null, 1)}\n`;
}

if (process.argv[1]?.endsWith('rust-schema.ts')) writeFileSync(SCHEMA_FILE, rustSchema());
