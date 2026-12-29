// Writes THIRD_PARTY_NOTICES.txt: the licence of everything W1GIV ships that someone else wrote. The server image
// serves it at /licenses, the Windows installer installs it, every release attaches it.
//
//   node scripts/notices.mjs --out THIRD_PARTY_NOTICES.txt [--extra path ...] [--node] [--meta file.json ...] [--pkg name ...]
//
// It takes: the server's production dependencies (package.json "dependencies", followed through node_modules), every
// package an esbuild bundle pulled in (--meta: the bundle's metafile, so the web app's React and the station app's
// code are covered though they are dev dependencies), Node's own LICENSE for the running version (--node, fetched
// from the nodejs/node tag), and whole extra files (--extra: TrustedQSL's licence, the map data notices...).
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
const many = (flag) => args.flatMap((a, i) => (a === flag && args[i + 1] ? [args[i + 1]] : []));
const out = many('--out')[0] ?? 'THIRD_PARTY_NOTICES.txt';

const pkgs = new Map(); // name -> dir
function add(name, from = '.') {
  if (pkgs.has(name)) return;
  // node_modules resolution: nested first, then the top
  const dirs = [join(from, 'node_modules', name), join('node_modules', name)];
  const dir = dirs.find((d) => existsSync(join(d, 'package.json')));
  if (!dir) return;
  pkgs.set(name, dir);
  const pj = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  for (const dep of Object.keys(pj.dependencies ?? {})) add(dep, dir);
}

const root = JSON.parse(readFileSync('package.json', 'utf8'));
for (const dep of Object.keys(root.dependencies ?? {})) add(dep);
for (const name of many('--pkg')) add(name);
for (const meta of many('--meta')) {
  const m = JSON.parse(readFileSync(meta, 'utf8'));
  for (const input of Object.keys(m.inputs ?? {})) {
    const hit = /(?:^|\/)node_modules\/((?:@[^/]+\/)?[^/]+)\//.exec(input);
    if (hit) add(hit[1]);
  }
}

const LICENCE_FILES = /^(licen[cs]e|copying|notice)(\.(md|txt|markdown))?$/i;
const sections = [];
for (const [name, dir] of [...pkgs].sort(([a], [b]) => a.localeCompare(b))) {
  const pj = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  const files = readdirSync(dir).filter((f) => LICENCE_FILES.test(f)).sort();
  const text = files.map((f) => readFileSync(join(dir, f), 'utf8').trim()).join('\n\n');
  const licence = typeof pj.license === 'string' ? pj.license : pj.license?.type ?? 'see the package';
  sections.push(`${name} ${pj.version} (${licence})${pj.homepage ? `\n${pj.homepage}` : ''}\n\n${text || `No licence file in the package; its package.json says: ${licence}.`}`);
}

if (args.includes('--node')) {
  const url = `https://raw.githubusercontent.com/nodejs/node/${process.version}/LICENSE`;
  // the file server says 503 now and then: asked again a few times before the build fails
  let res, why = '';
  for (let n = 0; n < 5; n++) {
    if (n) await new Promise((r) => setTimeout(r, 3000 * n));
    try { res = await fetch(url, { signal: AbortSignal.timeout(20_000) }); why = `HTTP ${res.status}`; } catch (e) { res = undefined; why = e.message; }
    if (res?.ok || res?.status === 404) break;
  }
  if (!res?.ok) throw new Error(`Node's LICENSE for ${process.version}: ${why}`);
  sections.push(`Node.js ${process.version} (MIT, and the licences of the components it includes)\nhttps://nodejs.org\n\n${(await res.text()).trim()}`);
}
for (const f of many('--extra')) sections.push(readFileSync(f, 'utf8').trim());

const head = `W1GIV third-party notices

W1GIV itself is free software under the GNU Affero General Public License v3.0 (LICENSE), with the additional
permission in LICENSE-EXCEPTION.txt. It includes or ships with the works below, each under its own licence.
Source: https://github.com/gemivnet/W1GIV
`;
writeFileSync(out, `${head}\n${sections.map((s) => `${'='.repeat(100)}\n${s}\n`).join('\n')}`);
console.log(`[notices] ${out}: ${sections.length} entries`);
