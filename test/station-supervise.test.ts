// `supervise`: a crashed app is started again without a loop, the radio it left keyed is unkeyed, and a new version that
// does not stay up gives way to the one before; and a closed terminal ends the app in order. Stand-in apps are shell
// scripts; invented data only. (The Rust app's twin: rust/crates/station/tests/supervise.rs.)
import { strict as assert } from 'node:assert';
import { spawn } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { FAILED, ON_TRIAL, supervise } from '../station/src/supervise.js';

const dirs: string[] = [];
after(() => { for (const d of dirs) rmSync(d, { recursive: true, force: true }); });
const dir = () => { const d = mkdtempSync(join(tmpdir(), 'w1giv-supervise-')); dirs.push(d); return d; };
const script = (path: string, body: string) => { writeFileSync(path, `#!/bin/sh\n${body}\n`); chmodSync(path, 0o755); };
const run = (app: string, home: string, steady = 5000) => supervise(app, ['run'], app, home, { waits: [20, 20, 20], steady });
const starts = (file: string) => readFileSync(file, 'utf8').split('\n').filter(Boolean).length;
const skip = process.platform === 'win32';

test('supervise: a crashed app is started again, and an end on purpose ends it', { skip }, async () => {
  const d = dir(), app = join(d, 'app'), count = join(d, 'count');
  script(app, `echo x >> '${count}'\n[ $(wc -l < '${count}') -ge 3 ]`);
  assert.equal(await run(app, d), 0);
  assert.equal(starts(count), 3);
});

test('supervise: an app that keeps crashing is given up', { skip }, async () => {
  const d = dir(), app = join(d, 'app'), count = join(d, 'count');
  script(app, `echo x >> '${count}'\nexit 1`);
  assert.equal(await run(app, d), 1);
  assert.equal(starts(count), 4);
});

test('supervise: the radio a crashed app left keyed is unkeyed', { skip }, async () => {
  const d = dir(), app = join(d, 'app'), once = join(d, 'once');
  const heard: string[] = [];
  const server = createServer((s) => s.on('data', (b) => { heard.push(b.toString()); s.end('RPRT 0\n'); }));
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  writeFileSync(join(d, 'keyed'), String((server.address() as { port: number }).port));
  script(app, `[ -f '${once}' ] && exit 0\ntouch '${once}'\nexit 1`);
  assert.equal(await run(app, d), 0);
  server.close();
  assert.deepEqual(heard, ['T 0\n']);
});

test('supervise: a new version that does not stay up gives way to the one before', { skip }, async () => {
  const d = dir(), home = join(d, 'home');
  mkdirSync(join(d, 'app', 'previous'), { recursive: true });
  mkdirSync(home);
  const app = join(d, 'app', 'w1giv-station');
  script(app, 'exit 1');
  script(join(d, 'app', 'previous', 'w1giv-station'), 'exit 0');
  writeFileSync(join(home, ON_TRIAL), '1.3.0');
  assert.equal(await run(app, home), 0);
  assert.equal(readFileSync(join(home, FAILED), 'utf8'), '1.3.0');
  assert.ok(!existsSync(join(home, ON_TRIAL)));
});

test('supervise: a version that stays up passes its trial', { skip }, async () => {
  const d = dir(), app = join(d, 'app');
  script(app, 'sleep 0.5');
  writeFileSync(join(d, ON_TRIAL), '1.3.0');
  assert.equal(await run(app, d, 100), 0);
  assert.ok(!existsSync(join(d, ON_TRIAL)) && !existsSync(join(d, FAILED)));
});

test('supervise: it ends when another installer has replaced the app', { skip }, async () => {
  const d = dir(), app = join(d, 'app'), count = join(d, 'count');
  // (what an installer does to a supervisor it does not know: the app is ended and another file is in its place)
  script(app, `echo x >> '${count}'\necho '# another version' >> "$0"\nexit 1`);
  assert.equal(await run(app, d), 0);
  assert.equal(starts(count), 1);
});

test('supervise: a note that cannot be written does not end it', { skip }, async () => {
  const d = dir(), home = join(d, 'home'), app = join(d, 'app', 'w1giv-station');
  mkdirSync(join(d, 'app', 'previous'), { recursive: true });
  mkdirSync(join(home, FAILED), { recursive: true });
  script(app, 'exit 1');
  script(join(d, 'app', 'previous', 'w1giv-station'), 'exit 0');
  writeFileSync(join(home, ON_TRIAL), '1.3.0');
  assert.equal(await run(app, home), 0);
});

test('the installer never takes the supervisor away before the new files are in', () => {
  const iss = readFileSync(new URL('../station/windows/installer.iss', import.meta.url), 'utf8');
  assert.ok(!iss.includes("DeleteFile(ExpandConstant('{app}\\w1giv-watch.exe'))"));
});

test('a closed terminal ends the app in order', { skip }, async () => {
  const home = dir();
  writeFileSync(join(home, 'pairing.json'), JSON.stringify({ server: 'http://127.0.0.1:1', token: 'invented-token', id: 1, pairedAt: '' })); // gitleaks:allow (invented)
  const app = spawn(process.execPath, ['--import', 'tsx', new URL('../station/src/main.ts', import.meta.url).pathname, 'run'], { env: { ...process.env, W1GIV_STATION_HOME: home }, stdio: 'ignore' });
  const said = (part: string) => existsSync(join(home, 'station.log')) && readFileSync(join(home, 'station.log'), 'utf8').includes(part);
  const until = async (ok: () => boolean) => { for (let i = 0; i < 400 && !ok(); i++) await new Promise((r) => setTimeout(r, 50)); assert.ok(ok()); };
  try {
    await until(() => said('W1GIV station'));
    await new Promise((r) => setTimeout(r, 500));
    app.kill('SIGHUP');
    await until(() => app.exitCode !== null || app.signalCode !== null);
    assert.equal(app.exitCode, 0);
    assert.ok(said('SIGHUP: stopping'));
  } finally { app.kill('SIGKILL'); }
});

test('Halt on Windows reads Tune back too', () => {
  // (no PowerShell on the computer that runs these tests: the helper's source is read)
  const host = readFileSync(new URL('../station/windows/host.ps1', import.meta.url), 'utf8');
  const halt = host.slice(host.indexOf('# Halt Tx (WSJT-X'));
  assert.ok(halt.includes('Find-In $w $Ids.tune') && halt.includes("throw 'Tune is still on after Halt Tx'"));
});

test('the installer keeps the version before, puts an update on trial and runs the app supervised', () => {
  const iss = readFileSync(new URL('../station/windows/installer.iss', import.meta.url), 'utf8');
  for (const part of ['supervise --probe', 'w1giv-watch.exe', '\\previous', 'on-trial', 'failed-version', '/IM w1giv-watch.exe']) assert.ok(iss.includes(part), part);
});

test('supervise: a crash unkeys a guarded rigctld at once, noted or not', { skip }, async () => {
  const d = dir(), app = join(d, 'app'), once = join(d, 'once');
  const heard: string[] = [];
  const server = createServer((s) => s.on('data', (b) => { heard.push(b.toString()); s.end('RPRT 0\n'); }));
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  writeFileSync(join(d, 'rigctld.json'), JSON.stringify({ host: '127.0.0.1', port: (server.address() as { port: number }).port }));
  script(app, `[ -f '${once}' ] && exit 0\ntouch '${once}'\nexit 1`);
  assert.equal(await run(app, d), 0);
  server.close();
  assert.deepEqual(heard, ['T 0\n']);
});

test('supervise: a stale hidden address does not keep the unkey from the port the note names', { skip }, async () => {
  const d = dir(), app = join(d, 'app'), once = join(d, 'once');
  const heard: string[] = [];
  const server = createServer((s) => s.on('data', (b) => { heard.push(b.toString()); s.end('RPRT 0\n'); }));
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  // nothing listens at the hidden one
  writeFileSync(join(d, 'rigctld.json'), JSON.stringify({ host: '127.9.9.9', port: 1 }));
  writeFileSync(join(d, 'keyed'), String((server.address() as { port: number }).port));
  script(app, `[ -f '${once}' ] && exit 0\ntouch '${once}'\nexit 1`);
  assert.equal(await run(app, d), 0);
  server.close();
  assert.deepEqual(heard, ['T 0\n']);
});

test('supervise: the version before goes back while the unkey watch of the new one still runs', { skip }, async () => {
  const d = dir(), home = join(d, 'home'), app = join(d, 'app', 'w1giv-station');
  mkdirSync(join(d, 'app', 'previous'), { recursive: true });
  mkdirSync(home);
  // the app is a program of its own here (a copy of node), as the installed one is
  copyFileSync(process.execPath, app);
  chmodSync(app, 0o755);
  script(join(d, 'app', 'previous', 'w1giv-station'), 'exit 0');
  writeFileSync(join(home, ON_TRIAL), '1.3.0');
  // a radio that does not confirm: the watch of a crashed app goes on trying, and so goes on running
  const rig = createServer((s) => s.on('data', () => s.end('RPRT -5\n')));
  await new Promise<void>((r) => rig.listen(0, '127.0.0.1', () => r()));
  writeFileSync(join(home, 'rigctld.json'), JSON.stringify({ host: '127.0.0.1', port: (rig.address() as { port: number }).port }));
  const args = ['--import', 'tsx', new URL('./fakes/crashing-app.ts', import.meta.url).pathname, home];
  try {
    assert.equal(await supervise(app, args, app, home, { waits: [20, 20, 20], steady: 30_000, putBackFor: 1500 }), 0);
    assert.match(readFileSync(app, 'utf8'), /exit 0/);
    assert.equal(readFileSync(join(home, FAILED), 'utf8'), '1.3.0');
  } finally {
    rig.close();
    for (const p of readFileSync(join(home, 'watch-pids'), 'utf8').split('\n').filter(Boolean)) try { process.kill(Number(p), 'SIGKILL'); } catch { /* gone */ }
  }
});

test('supervise: a put back that cannot swap every file swaps none, and notes the version as failed', { skip }, async () => {
  const d = dir(), app = join(d, 'w1giv-station');
  mkdirSync(join(d, 'previous'));
  script(app, 'exit 1');
  script(join(d, 'previous', 'w1giv-station'), 'exit 0');
  writeFileSync(join(d, 'previous', 'host.ps1'), 'old');
  // a folder with something in it where the file goes: it cannot be replaced
  mkdirSync(join(d, 'host.ps1.failed', 'x'), { recursive: true });
  writeFileSync(join(d, 'host.ps1'), 'new');
  writeFileSync(join(d, ON_TRIAL), '1.3.0');
  assert.equal(await supervise(app, [], app, d, { waits: [20, 20], steady: 30_000, putBackFor: 600 }), 1);
  assert.match(readFileSync(app, 'utf8'), /exit 1/);
  assert.equal(readFileSync(join(d, 'host.ps1'), 'utf8'), 'new');
  assert.equal(readFileSync(join(d, FAILED), 'utf8'), '1.3.0');
});
