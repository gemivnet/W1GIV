// station/linux/install-station.sh and its host updater, run against stand-ins for docker, curl and systemctl: a
// running station is replaced only while the server says it is idle, asked again after the images were pulled.
// Invented data only.
import { strict as assert } from 'node:assert';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync, sign } from 'node:crypto';
import { createServer } from 'node:net';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';

const dirs: string[] = [];
after(() => { for (const d of dirs) rmSync(d, { recursive: true, force: true }); });

const script = readFileSync(new URL('../station/linux/install-station.sh', import.meta.url), 'utf8');

/** A computer with a running station: the script's folders moved into a temporary one, its tools faked. `idle` says
 *  what the server answers, in turn; the last answer stays. */
function computer(idle: boolean[]) {
  const d = mkdtempSync(join(tmpdir(), 'w1giv-install-'));
  dirs.push(d);
  const at = (p: string) => join(d, p);
  for (const p of ['bin', 'opt', 'lib', 'sbin', 'systemd', 'sleep']) mkdirSync(at(p));
  const tool = (name: string, body: string) => { writeFileSync(at(`bin/${name}`), `#!/bin/sh\n${body}\n`); chmodSync(at(`bin/${name}`), 0o755); };
  // a release: its files and their checksums, signed with a key of this test's own, which takes the project key's
  // place in the script under test. The check itself runs as written
  const key = generateKeyPairSync('ed25519'), sha = (t: string) => createHash('sha256').update(t).digest('hex');
  mkdirSync(at('release'));
  const files: Record<string, string> = {
    'station-compose.yaml': 'image: x${W1GIV_IMAGE_DIGEST:-}\n# W1GIV_IMAGE_SUFFIX\n',
    'station-images.txt': ['1.3.0', '1.4.0'].map((v) => `${v} sha256:${sha(v)}`).join('\n') + '\n',
  };
  files.SHA256SUMS = Object.entries(files).map(([n, t]) => `${sha(t)}  ${n}\n`).join('');
  files['SHA256SUMS.sig'] = sign(null, Buffer.from(files.SHA256SUMS), key.privateKey).toString('base64');
  for (const [n, t] of Object.entries(files)) writeFileSync(at(`release/${n}`), t);
  writeFileSync(at('answers'), idle.map((i) => `{"agents":[],"idle":{"idle":${i},"reason":"x"}}`).join('\n'));
  tool('curl', `case "$*" in
  */releases/download/*) out="" url=""; while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift ;; https://*) url="$1" ;; esac; shift; done; cp "${at('release')}/\${url##*/}" "$out" ;;
  *) n=$(cat ${at('asked')} 2>/dev/null || echo 0); n=$((n+1)); echo $n > ${at('asked')}; line=$(sed -n "\${n}p" ${at('answers')}); [ -n "$line" ] || line=$(tail -n1 ${at('answers')}); echo "$line" ;;
esac`);
  tool('docker', `echo "docker $*" >> ${at('calls')}
case "$*" in *"ps -q"*) echo c1 ;; inspect*) echo "running 0" ;; esac`);
  tool('systemctl', ':');
  tool('chown', ':');
  tool('sleep', ':');
  tool('id', 'echo 0');
  const pem = key.publicKey.export({ type: 'spki', format: 'pem' }).toString().split('\n')[1]!;
  const pinned = /(-----BEGIN PUBLIC KEY-----\n).*/;
  assert.match(script, pinned);
  const moved = script.replace(pinned, `$1${pem}`)
    .replaceAll('/opt/w1giv-station', at('opt')).replaceAll('/var/lib/w1giv-station', at('lib'))
    .replaceAll('/usr/local/sbin', at('sbin')).replaceAll('/etc/systemd/system', at('systemd'))
    .replaceAll('/usr/lib/systemd/system-sleep', at('sleep'));
  writeFileSync(at('install.sh'), moved);
  writeFileSync(at('opt/.env'), 'W1GIV_VERSION=1.2.0\nW1GIV_SERVER=http://192.0.2.10:8080\nW1GIV_STATION_NAME=shack\n');
  writeFileSync(at('opt/compose.yaml'), 'image: old\n');
  writeFileSync(at('lib/pairing.json'), '{}');
  const env = { ...process.env, PATH: `${at('bin')}:${process.env.PATH}` };
  const run = (file: string, args: string[] = []) => spawnSync('sh', [file, ...args], { env, encoding: 'utf8' });
  const calls = () => (existsSync(at('calls')) ? readFileSync(at('calls'), 'utf8') : '');
  return { d, at, run, calls, env };
}

const skip = process.platform !== 'linux';
const INSTALL = ['--server', 'http://192.0.2.10:8080', '--version', '1.3.0'];

test('install: a station that stops being idle during the pull is not replaced', { skip }, () => {
  const c = computer([true, false]);
  const r = c.run(c.at('install.sh'), INSTALL);
  assert.equal(r.status, 3, r.stdout + r.stderr);
  assert.match(c.calls(), /compose pull/);
  assert.doesNotMatch(c.calls(), /compose up/);
  assert.match(readFileSync(c.at('opt/.env'), 'utf8'), /W1GIV_VERSION=1\.2\.0/);
  assert.equal(readFileSync(c.at('opt/compose.yaml'), 'utf8'), 'image: old\n');
});

test('install: an idle station is replaced, and the updater asks again after its pull', { skip }, () => {
  const c = computer([true]);
  assert.equal(c.run(c.at('install.sh'), INSTALL).status, 0);
  assert.match(c.calls(), /compose up -d/);
  // the updater the script wrote: busy after the pull, then idle
  writeFileSync(c.at('lib/desired-version'), '1.4.0\n');
  writeFileSync(c.at('answers'), '{"idle":{"idle":false}}');
  writeFileSync(c.at('calls'), '');
  execFileSync('sh', [c.at('sbin/w1giv-station-update')], { env: c.env });
  assert.match(c.calls(), /compose pull/);
  assert.doesNotMatch(c.calls(), /compose up/);
  assert.match(readFileSync(c.at('opt/.env'), 'utf8'), /W1GIV_VERSION=1\.3\.0/);
  writeFileSync(c.at('answers'), '{"idle":{"idle":true}}');
  execFileSync('sh', [c.at('sbin/w1giv-station-update')], { env: c.env });
  assert.match(c.calls(), /compose up -d/);
  assert.match(readFileSync(c.at('opt/.env'), 'utf8'), /W1GIV_VERSION=1\.4\.0/);
});

test('install: before the computer sleeps the radio is switched to receive', { skip }, async () => {
  const c = computer([true]);
  assert.equal(c.run(c.at('install.sh'), INSTALL).status, 0);
  const heard: string[] = [];
  const server = createServer((s) => s.on('data', (d) => { heard.push(d.toString()); s.end('RPRT 0\n'); }));
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
  const port = (server.address() as { port: number }).port;
  const hook = (when: string) => new Promise<number | null>((r) => spawn(c.at('sleep/w1giv-station'), [when, 'suspend'], { env: { ...process.env, W1GIV_RIGCTLD_PORT: String(port) } }).on('exit', r));
  assert.equal(await hook('post'), 0);
  assert.deepEqual(heard, []);
  assert.equal(await hook('pre'), 0);
  assert.deepEqual(heard, ['T 0\n']);
  server.close();
});

test('install: a pull that fails does not mark the version as failed', { skip }, () => {
  const c = computer([true]);
  assert.equal(c.run(c.at('install.sh'), INSTALL).status, 0);
  writeFileSync(c.at('lib/desired-version'), '1.4.0\n');
  writeFileSync(c.at('bin/docker'), '#!/bin/sh\ncase "$*" in *"ps -q"*) echo c1 ;; *pull*) exit 1 ;; inspect*) echo "running 0" ;; esac\n');
  const r = spawnSync('sh', [c.at('sbin/w1giv-station-update')], { env: c.env, encoding: 'utf8' });
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.ok(!existsSync(c.at('lib/failed-version')));
  assert.match(readFileSync(c.at('opt/.env'), 'utf8'), /W1GIV_VERSION=1\.3\.0/);
});

test('install: files signed with another key than the pinned one are refused', { skip }, () => {
  const c = computer([true]);
  writeFileSync(c.at('release/SHA256SUMS.sig'), Buffer.alloc(64).toString('base64'));
  const r = c.run(c.at('install.sh'), INSTALL);
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, /BAD SIGNATURE/);
  assert.doesNotMatch(c.calls(), /compose (pull|up)/);
});

test('the compose file gives a stop time to unkey', () => {
  const compose = readFileSync(new URL('../station/linux/station-compose.yaml', import.meta.url), 'utf8');
  assert.match(compose, /stop_grace_period: (4[5-9]|[5-9]\d)s/);
});
