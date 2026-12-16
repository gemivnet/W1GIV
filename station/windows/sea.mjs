// Builds station/dist/win/w1giv-station.exe: the bundled station app inside a copy of node.exe (a Node single
// executable application), with host.ps1 beside it. Runs on Windows (CI) or Linux: elsewhere than Windows it fetches
// the matching official node.exe from nodejs.org and checks it against that release's SHASUMS256.txt.
//
//   node station/windows/sea.mjs
//
// The SEA blob is made without a snapshot or code cache, so the same blob is valid inside the Windows node.exe.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const OUT = 'station/dist/win', CACHE = 'station/dist/.cache';
mkdirSync(OUT, { recursive: true });
mkdirSync(CACHE, { recursive: true });

execFileSync(process.execPath, ['station/build.mjs'], { stdio: 'inherit' });

writeFileSync('station/dist/sea-config.json', JSON.stringify({
  main: 'station/dist/w1giv-station.cjs',
  output: 'station/dist/sea-prep.blob',
  disableExperimentalSEAWarning: true,
  useSnapshot: false,
  useCodeCache: false,
}));
execFileSync(process.execPath, ['--experimental-sea-config', 'station/dist/sea-config.json'], { stdio: 'inherit' });

async function windowsNode() {
  if (process.platform === 'win32') return process.execPath;
  const file = join(CACHE, `node-${process.version}-win-x64.exe`);
  if (!existsSync(file)) {
    const base = `https://nodejs.org/dist/${process.version}`;
    const sums = await (await fetch(`${base}/SHASUMS256.txt`)).text();
    const want = /^([0-9a-f]{64})\s+win-x64\/node\.exe$/m.exec(sums)?.[1];
    if (!want) throw new Error(`no win-x64/node.exe in ${base}/SHASUMS256.txt`);
    const res = await fetch(`${base}/win-x64/node.exe`);
    if (!res.ok) throw new Error(`node.exe: HTTP ${res.status}`);
    const buf = Buffer.from(await res.arrayBuffer());
    const got = createHash('sha256').update(buf).digest('hex');
    if (got !== want) throw new Error(`node.exe checksum ${got}, SHASUMS256 says ${want}`);
    writeFileSync(file, buf);
  }
  return file;
}

const exe = join(OUT, 'w1giv-station.exe');
copyFileSync(await windowsNode(), exe);
// node.exe is signed by the OpenJS Foundation; injecting breaks that signature, so on Windows it comes off first
// (Node's SEA guide). SIGNTOOL names signtool.exe when it is not on PATH.
if (process.platform === 'win32') execFileSync(process.env.SIGNTOOL ?? 'signtool', ['remove', '/s', exe], { stdio: 'inherit' });
// postject writes the blob into the copy and flips the fuse that tells node to run it
execFileSync(process.execPath, [
  'node_modules/postject/dist/cli.js', exe, 'NODE_SEA_BLOB', 'station/dist/sea-prep.blob',
  '--sentinel-fuse', 'NODE_SEA_FUSE_fce680ab2cc467b6e072b8b5df1996b2', '--overwrite',
], { stdio: 'inherit' });
copyFileSync('station/windows/host.ps1', join(OUT, 'host.ps1'));
const size = readFileSync(exe).length;
console.log(`[station] ${exe} (${(size / 1e6).toFixed(1)} MB, Node ${process.version})`);
