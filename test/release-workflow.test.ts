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
interface Job { needs?: string[]; if?: string; 'continue-on-error'?: string; strategy?: { matrix: { include: { suffix?: string }[] } }; steps: { id?: string; run?: string; env?: Record<string, string>; with?: { path?: string } }[] }
const jobs = (parse(readFileSync(join(root, '.github/workflows/release.yml'), 'utf8'), { maxAliasCount: 10 }) as { jobs: Record<string, Job> }).jobs;

test('release: the release goes on without a failed Rust part, and only without that', () => {
  const when = jobs.publish!.if!;
  assert.match(when, /!cancelled\(\)/);
  assert.match(when, /needs\.images\.result == 'success'/);
  assert.match(when, /needs\.image-tags\.result == 'success'/);
  assert.match(when, /needs\.windows\.result == 'success'/);
  assert.doesNotMatch(when, /windows-rust/);
  assert.doesNotMatch(when, /image-rust/);
});

test('release: the Rust image is part of the release only when its whole job succeeded', () => {
  // continue-on-error would report a failed job as a success
  assert.equal(jobs['image-rust']!['continue-on-error'], undefined);
  assert.equal(jobs.images!.strategy!.matrix.include.some((m) => m.suffix), false);
  assert.deepEqual(jobs['image-rust']!.strategy!.matrix.include.map((m) => m.suffix), ['-rust', '-rust']); // one per architecture
  // its tags are given only when both architectures are there, and never touch the TypeScript image's
  assert.deepEqual(jobs['image-rust-tags']!.needs, ['version', 'image-rust']);
  assert.deepEqual(jobs['image-rust-tags']!.strategy!.matrix.include.map((m) => m.suffix), ['-rust']);
  assert.equal(jobs['image-tags']!.strategy!.matrix.include.some((m) => m.suffix), false);
  assert.deepEqual(jobs['image-rust-tags']!.steps, jobs['image-tags']!.steps);
  assert.equal(jobs['image-rust-tags']!['continue-on-error'], undefined);
  assert.deepEqual(jobs['image-rust']!.steps, jobs.images!.steps);
  assert.ok(jobs.publish!.needs!.includes('image-rust-tags'));
  const step = jobs.publish!.steps.find((s) => s.id === 'rust')!;
  assert.equal(step.env!.IMAGE_BUILT, '${{ needs.image-rust-tags.result }}');
  assert.match(step.run!, /\[ "\$IMAGE_BUILT" = success \] && docker manifest inspect/);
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

test('installer: host.ps1 goes in before the program, a held file or session 0 ends the run before anything changes', () => {
  const iss = readFileSync(join(root, 'station/windows/installer.iss'), 'utf8');
  const files = iss.slice(iss.indexOf('[Files]'), iss.indexOf('[Icons]'));
  assert.ok(files.indexOf('\\host.ps1"') < files.indexOf('\\w1giv-station.exe"'));
  const prepare = iss.slice(iss.indexOf('function PrepareToInstall'), iss.indexOf('procedure StartApp'));
  assert.ok(prepare.indexOf('InSessionZero()') >= 0 && prepare.indexOf('InSessionZero()') < prepare.indexOf('taskkill.exe'));
  const again = prepare.indexOf('if IsUpdate() and FailedBefore()');
  assert.ok(again > 0 && again < prepare.indexOf('taskkill.exe'), 'an update that failed here before is refused before the app is stopped');
  assert.match(prepare, /Replaceable\('host\.ps1'\) or not Replaceable\('w1giv-station\.exe'\)/);
  assert.match(readFileSync(join(root, 'rust/STATION-SWITCH.md'), 'utf8'), /Register-ScheduledTask .* -Force/);
});
