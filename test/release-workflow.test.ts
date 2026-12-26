// release.yml: a failed part of the Rust station app leaves only itself out, and neither Windows job can supply the
// other's installer.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parse } from 'yaml';

const root = join(import.meta.dirname, '..');
interface Job { needs?: string[]; if?: string; 'continue-on-error'?: string; steps: { run?: string; with?: { path?: string } }[] }
const jobs = (parse(readFileSync(join(root, '.github/workflows/release.yml'), 'utf8')) as { jobs: Record<string, Job> }).jobs;

test('release: the release goes on without a failed Rust part, and only without that', () => {
  const when = jobs.publish!.if!;
  assert.match(when, /!cancelled\(\)/);
  assert.match(when, /needs\.images\.result == 'success'/);
  assert.match(when, /needs\.windows\.result == 'success'/);
  assert.doesNotMatch(when, /windows-rust/);
  assert.equal(jobs.images!['continue-on-error'], "${{ matrix.suffix == '-rust' }}");
});

test('release: the Rust installer is built with the toolchain the Dockerfiles pin', () => {
  const pinned = /FROM .* rust:([\d.]+)-/.exec(readFileSync(join(root, 'station/linux/Dockerfile.rust'), 'utf8'))![1]!;
  const run = jobs['windows-rust']!.steps.map((s) => s.run ?? '').join('\n');
  assert.ok(run.includes(`rustup default ${pinned}`), run);
});

test('release: the two installers come down into folders of their own', () => {
  const paths = jobs.publish!.steps.map((s) => s.with?.path).filter(Boolean);
  assert.deepEqual(paths, ['installers/ts', 'installers/rust']);
});

test('release: an installer folder gives exactly the one file expected of it', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-rel-'));
  const pick = (from: string) => spawnSync('sh', [join(root, 'scripts/release-installers.sh'), join(dir, from), 'A.exe', join(dir, 'out')]);
  const folder = (name: string, files: string[]) => { mkdirSync(join(dir, name)); for (const f of files) writeFileSync(join(dir, name, f), name); return name; };
  try {
    assert.notEqual(pick(folder('none', [])).status, 0);
    assert.notEqual(pick(folder('other', ['B.exe'])).status, 0);
    assert.notEqual(pick(folder('more', ['A.exe', 'B.exe'])).status, 0);
    assert.equal(pick(folder('right', ['A.exe'])).status, 0);
    assert.notEqual(pick(folder('again', ['A.exe'])).status, 0, 'a name already among the release files is refused');
    assert.deepEqual(readdirSync(join(dir, 'out')), ['A.exe']);
    assert.equal(readFileSync(join(dir, 'out/A.exe'), 'utf8'), 'right');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
