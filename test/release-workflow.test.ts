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

test('release: the tag stays on the tested commit, and what merged meanwhile is joined', () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-push-'));
  const env = { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null' };
  const git = (at: string, ...a: string[]) => {
    const r = spawnSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...a], { cwd: join(dir, at), encoding: 'utf8', env });
    assert.equal(r.status, 0, `git ${a.join(' ')}: ${r.stderr}`);
    return r.stdout.trim();
  };
  const commit = (at: string, files: Record<string, string>, m: string) => { for (const [f, t] of Object.entries(files)) writeFileSync(join(dir, at, f), t); git(at, 'add', '-A'); git(at, 'commit', '-qm', m); return git(at, 'rev-parse', 'HEAD'); };
  const push = (tag: string) => spawnSync('sh', [join(root, 'scripts/release-push.sh'), join(dir, 'main.git'), tag], { cwd: join(dir, 'release'), encoding: 'utf8',
    env: { ...env, GIT_AUTHOR_NAME: 't', GIT_AUTHOR_EMAIL: 't@example.com', GIT_COMMITTER_NAME: 't', GIT_COMMITTER_EMAIL: 't@example.com' } });
  const pkg = (version: string, dep: string) => `{\n  "name": "w1giv",\n  "version": "${version}",\n  "type": "module",\n  "main": "x",\n  "bin": "y",\n  "dependencies": {\n    "a": "${dep}"\n  }\n}\n`;
  try {
    git('.', 'init', '-q', '--bare', '-b', 'main', 'main.git');
    git('.', 'clone', '-q', 'main.git', 'work');
    git('work', 'checkout', '-qb', 'main');
    commit('work', { 'package.json': pkg('1.0.0', '1'), 'CHANGELOG.md': 'old\n', 'code.ts': 'a\n' }, 'first');
    git('work', 'push', '-q', 'origin', 'main');
    git('.', 'clone', '-q', 'main.git', 'release');
    const release = (v: string) => { const c = commit('release', { 'package.json': pkg(v, '1'), 'CHANGELOG.md': `${v}\nold\n` }, `chore(release): v${v}`); git('release', 'tag', '-a', `v${v}`, '-m', v); return c; };
    // nothing merged meanwhile: main is the release commit itself
    const one = release('1.0.1');
    assert.equal(push('v1.0.1').status, 0);
    assert.equal(git('main.git', 'rev-parse', 'main'), one);
    // an update merges while the tests run
    const two = release('1.0.2');
    git('work', 'pull', '-q', 'origin', 'main');
    const late = commit('work', { 'package.json': pkg('1.0.1', '2'), 'code.ts': 'b\n' }, 'an update');
    git('work', 'push', '-q', 'origin', 'main');
    assert.equal(push('v1.0.2').status, 0);
    assert.equal(git('main.git', 'rev-parse', 'v1.0.2^{commit}'), two, 'the tag is on what was tested');
    assert.equal(git('main.git', 'show', 'main:package.json'), pkg('1.0.2', '2').trim());
    assert.equal(git('main.git', 'show', 'main:code.ts'), 'b');
    // the next release still finds the late one
    assert.equal(git('main.git', 'describe', '--tags', '--abbrev=0', 'main'), 'v1.0.2');
    assert.ok(git('main.git', 'log', '--first-parent', '--format=%H', 'v1.0.2..main').split('\n').includes(late));
    // a merge that does not fit leaves both alone
    git('release', 'checkout', '-q', '--detach', git('main.git', 'rev-parse', 'main'));
    release('1.0.3');
    git('work', 'pull', '-q', 'origin', 'main');
    const now = commit('work', { 'CHANGELOG.md': 'another\n' }, 'the same lines');
    git('work', 'push', '-q', 'origin', 'main');
    assert.notEqual(push('v1.0.3').status, 0);
    assert.equal(git('main.git', 'rev-parse', 'main'), now);
    assert.equal(git('main.git', 'tag', '-l', 'v1.0.3'), '');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
