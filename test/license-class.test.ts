// The class that comes from the FCC license data when none is set: what is not installed or not in it checks nothing,
// what is there and cannot be read refuses. Invented licensees only.
import './fakes/own-tmp.ts';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { ClassError, operatorClass, UNREADABLE_FCC } from '../src/features/rigs/license.ts';
import type { Config } from '../src/config.ts';

const cfg = (callsign: string) => ({ stations: [{ callsign }] }) as unknown as Config;

/** A build with one licensee, N0CALL, a General. */
function build(): string {
  const dir = mkdtempSync(join(tmpdir(), 'lic-'));
  const shard = (what: string, body: unknown) => {
    mkdirSync(join(dir, 'b1', what), { recursive: true });
    writeFileSync(join(dir, 'b1', what, '0.json.gz'), gzipSync(JSON.stringify(body)));
  };
  shard('ids', { N0CALL: [['call', 'pl-1', 'p-1', 'am', 'r1']] });
  shard('places', { 'pl-1': { a: {}, people: [{ p: 'p-1', n: { first: 'PAT' }, r: [{ s: 'am', d: { call: 'N0CALL', cls: 'G' } }] }] } });
  writeFileSync(join(dir, 'manifest.json'), JSON.stringify({ build: 'b1', shards: { ids: { n: 1 }, places: { n: 1 } } }));
  return dir;
}

function withDir<T>(dir: string | undefined, f: () => T): T {
  const was = { dir: process.env.W1GIV_LICENSES_DIR, cls: process.env.W1GIV_LICENSE_CLASS };
  delete process.env.W1GIV_LICENSE_CLASS;
  if (dir === undefined) delete process.env.W1GIV_LICENSES_DIR; else process.env.W1GIV_LICENSES_DIR = dir;
  try { return f(); } finally {
    for (const [k, v] of [['W1GIV_LICENSES_DIR', was.dir], ['W1GIV_LICENSE_CLASS', was.cls]] as const) if (v === undefined) delete process.env[k]; else process.env[k] = v;
  }
}

test('no license data, and a callsign that is not in it, check nothing', () => {
  const dir = build();
  assert.equal(withDir(undefined, () => operatorClass(cfg('N0CALL'))), undefined);
  assert.equal(withDir(join(dir, 'nothing-here'), () => operatorClass(cfg('N0CALL'))), undefined);
  assert.equal(withDir(mkdtempSync(join(tmpdir(), 'empty-')), () => operatorClass(cfg('N0CALL'))), undefined);
  assert.equal(withDir(dir, () => operatorClass(cfg('K1ABC'))), undefined);
  assert.equal(withDir(dir, () => operatorClass(cfg('N0CALL/P'))), 'General');
});

for (const [what, spoil] of [
  ['a manifest that is not JSON', (d: string) => writeFileSync(join(d, 'manifest.json'), '{"build":')],
  ['a manifest without its shards', (d: string) => writeFileSync(join(d, 'manifest.json'), '{"build":"b1"}')],
  ['a shard that is gone', (d: string) => rmSync(join(d, 'b1', 'ids', '0.json.gz'))],
  ['a shard that is not gzip', (d: string) => writeFileSync(join(d, 'b1', 'places', '0.json.gz'), 'x')],
  ['a folder that is a file', (d: string) => { rmSync(d, { recursive: true }); writeFileSync(d, 'x'); }],
] as const) {
  test(`${what} refuses`, () => {
    const dir = build();
    spoil(dir);
    assert.throws(() => withDir(dir, () => operatorClass(cfg('N0CALL'))), (e) => e instanceof ClassError && e.message === UNREADABLE_FCC);
  });
}

test('a folder that may not be read refuses', { skip: process.getuid?.() === 0 && 'root reads anything' }, () => {
  const dir = build();
  chmodSync(dir, 0);
  try { assert.throws(() => withDir(dir, () => operatorClass(cfg('N0CALL'))), ClassError); } finally { chmodSync(dir, 0o700); }
});

test('a class that is set is used and the data is not read', () => {
  const dir = build();
  writeFileSync(join(dir, 'manifest.json'), 'broken');
  withDir(dir, () => {
    process.env.W1GIV_LICENSE_CLASS = 'extra';
    assert.equal(operatorClass(cfg('N0CALL')), 'Amateur Extra');
  });
});
