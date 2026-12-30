// Bundles the station app into one file, station/dist/w1giv-station.cjs, with the version from package.json.
// The Windows build wraps it into w1giv-station.exe (Node single executable, station/windows/build.ps1); the Linux
// image runs it with node.
import { build } from 'esbuild';
import { cpSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { checkEsbuild } from '../scripts/check-esbuild.mjs';

checkEsbuild();
const version = process.env.W1GIV_VERSION || JSON.parse(readFileSync('package.json', 'utf8')).version;
mkdirSync('station/dist', { recursive: true });
const r = await build({
  entryPoints: ['station/src/main.ts'],
  bundle: true,
  platform: 'node',
  target: 'node24',
  format: 'cjs',
  outfile: 'station/dist/w1giv-station.cjs',
  define: { __VERSION__: JSON.stringify(version) },
  legalComments: 'eof',
  logLevel: 'warning',
  metafile: true,
});
writeFileSync('station/dist/meta.json', JSON.stringify(r.metafile));
cpSync('station/windows/host.ps1', 'station/dist/host.ps1');
cpSync('station/linux/atspi.py', 'station/dist/atspi.py');
console.log(`[station] built station/dist (version ${version})`);
