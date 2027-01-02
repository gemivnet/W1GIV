// The notices of the Rust crates: a crate without a license text, or with a license that may not ship, stops the
// build. Invented crates only.
import './fakes/own-tmp.ts';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const script = new URL('../scripts/rust-notices.mjs', import.meta.url).pathname;

type Crate = { name: string; license?: string; file?: string; ours?: boolean };
function run(crates: Crate[], overrides: Record<string, string> = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'notices-')), notices = join(dir, 'notices');
  mkdirSync(notices);
  writeFileSync(join(notices, 'overrides.json'), JSON.stringify({ crates: overrides }));
  for (const f of Object.values(overrides)) writeFileSync(join(notices, f), 'the override text');
  const packages = crates.map((c) => {
    const at = join(dir, c.name);
    mkdirSync(at);
    if (c.file) writeFileSync(join(at, 'LICENSE-MIT'), c.file);
    return { name: c.name, version: '1.0.0', license: c.license, source: c.ours ? null : 'registry', manifest_path: join(at, 'Cargo.toml') };
  });
  writeFileSync(join(dir, 'fixture.json'), JSON.stringify({ trees: crates.map((c) => `${c.name} v1.0.0`), packages }));
  const r = spawnSync('node', [script, '--fixture', join(dir, 'fixture.json'), '--notices', notices, '--out', join(dir, 'out.txt')], { encoding: 'utf8' });
  return { code: r.status, err: r.stderr, out: r.status === 0 ? readFileSync(join(dir, 'out.txt'), 'utf8') : '' };
}

test('each crate is listed with its text, one copy of a text for all who share it', () => {
  const r = run([
    { name: 'one', license: 'MIT OR Apache-2.0', file: 'the shared text' }, { name: 'two', license: 'MIT/Apache-2.0', file: 'the  shared\ntext' },
    { name: 'three', license: 'ISC AND (Apache-2.0 OR GPL-2.0-only)' }, { name: 'ours', ours: true },
  ], { three: 'three.txt' });
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /one 1\.0\.0 .*\ntwo 1\.0\.0 .*\n\nthe shared text/);
  assert.match(r.out, /three 1\.0\.0 \(ISC AND .*\n\nthe override text/);
  assert.equal(r.out.match(/shared/g)!.length, 1);
  assert.doesNotMatch(r.out, /ours/);
});

for (const [what, crate, says] of [
  ['no license text', { name: 'bare', license: 'MIT' }, /bare v1\.0\.0 \(MIT\): no license text/],
  ['a license that may not ship', { name: 'gpl', license: 'GPL-2.0-only', file: 'x' }, /gpl v1\.0\.0: license "GPL-2\.0-only" is not on the list/],
  ['a license that must be taken whole', { name: 'ssl', license: 'MIT AND OpenSSL', file: 'x' }, /ssl v1\.0\.0: license/],
  ['no license at all', { name: 'none', file: 'x' }, /none v1\.0\.0: license "none given"/],
] as const) {
  test(`a crate with ${what} stops it`, () => {
    const r = run([{ name: 'fine', license: 'MIT', file: 'y' }, crate]);
    assert.equal(r.code, 1);
    assert.match(r.err, says);
  });
}

test('every override file is there', () => {
  const dir = new URL('../notices/rust/', import.meta.url).pathname;
  const { crates } = JSON.parse(readFileSync(join(dir, 'overrides.json'), 'utf8')) as { crates: Record<string, string> };
  for (const f of Object.values(crates)) assert.ok(readFileSync(join(dir, f), 'utf8').trim(), f);
  execFileSync('node', ['--check', script]);
});
