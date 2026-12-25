// The licenses of the Rust crates W1GIV ships (server, web app, station app), for THIRD_PARTY_NOTICES.txt. It reads
// what cargo resolves from rust/Cargo.lock and the license files in each package, and FAILS when a crate has a license
// that is not on the list below or no license text at all (give one in notices/rust/overrides.json). So a new
// dependency cannot ship without its notice.
//
//   node scripts/rust-notices.mjs --out rust-notices.txt [--rust-dir rust] [--notices notices/rust]
//
// --fixture file.json replaces the cargo calls (tests): { "trees": ["name vX.Y.Z", ...], "packages": [cargo metadata
// packages] }.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const args = process.argv.slice(2);
const one = (flag, d) => (args.includes(flag) ? args[args.indexOf(flag) + 1] : d);
const out = one('--out', 'rust-notices.txt'), rustDir = one('--rust-dir', 'rust'), noticesDir = one('--notices', 'notices/rust');
const fixture = one('--fixture');

// every program that is released or built for release, and the machines it runs on
const SHIPPED = [
  ['w1giv-server', ['x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu']],
  ['w1giv-web', ['wasm32-unknown-unknown']],
  ['w1giv-station', ['x86_64-pc-windows-msvc', 'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu']],
];
// licenses that may be combined with AGPL-3.0 and shipped (MPL-2.0 file by file, its source named by the crates.io link)
const ALLOWED = new Set(['0BSD', 'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0', 'CC0-1.0', 'ISC', 'MIT', 'MIT-0', 'MPL-2.0', 'Unicode-3.0', 'Unlicense', 'Zlib']);

/** Can the SPDX expression be met with allowed licenses only? (`A/B` is the old way of writing `A OR B`.) */
function acceptable(expr) {
  const t = expr.replaceAll('/', ' OR ').match(/\(|\)|[^\s()]+/g) ?? [];
  let i = 0;
  const or = () => { let ok = and(); while (t[i] === 'OR') { i++; const b = and(); ok = ok || b; } return ok; };
  const and = () => { let ok = term(); while (t[i] === 'AND') { i++; const b = term(); ok = ok && b; } return ok; };
  const term = () => {
    if (t[i] === '(') { i++; const ok = or(); i++; return ok; }
    let id = t[i++] ?? '';
    if (t[i] === 'WITH') { id += ` WITH ${t[i + 1]}`; i += 2; }
    return ALLOWED.has(id);
  };
  const ok = or();
  return ok && i === t.length;
}

function cargo(...a) {
  return execFileSync('cargo', a, { cwd: rustDir, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 });
}

let shipped, packages;
if (fixture) {
  ({ trees: shipped, packages } = JSON.parse(readFileSync(fixture, 'utf8')));
} else {
  shipped = SHIPPED.flatMap(([p, targets]) => targets.flatMap((t) => cargo('tree', '--locked', '-p', p, '--target', t, '-e', 'normal', '--prefix', 'none', '-f', '{p}').split('\n').filter(Boolean)));
  packages = JSON.parse(cargo('metadata', '--locked', '--format-version', '1')).packages;
}
const byKey = new Map(packages.map((p) => [`${p.name} v${p.version}`, p]));
const overrides = existsSync(join(noticesDir, 'overrides.json')) ? JSON.parse(readFileSync(join(noticesDir, 'overrides.json'), 'utf8')).crates : {};

const LICENCE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)/i;
const problems = [], texts = new Map(); // text without its white space -> [text, crates]: one copy of each
for (const key of [...new Set(shipped.map((l) => l.split(' ').slice(0, 2).join(' ')))].sort()) {
  const p = byKey.get(key);
  if (!p) { problems.push(`${key}: not in cargo metadata`); continue; }
  if (!p.source) continue; // ours
  if (!p.license || !acceptable(p.license)) { problems.push(`${key}: license "${p.license ?? 'none given'}" is not on the list in scripts/rust-notices.mjs`); continue; }
  const dir = dirname(p.manifest_path);
  const files = existsSync(dir) ? readdirSync(dir).filter((f) => LICENCE_FILE.test(f) && statSync(join(dir, f)).isFile()).sort() : [];
  if (p.license_file && !files.includes(p.license_file)) files.push(p.license_file);
  let text = files.map((f) => readFileSync(join(dir, f), 'utf8').replaceAll('\r\n', '\n').trim()).join('\n\n');
  if (!text && overrides[p.name]) text = readFileSync(join(noticesDir, overrides[p.name]), 'utf8').trim();
  if (!text) { problems.push(`${key} (${p.license}): no license text in the package and none in notices/rust/overrides.json`); continue; }
  const same = text.replace(/\s+/g, ' ');
  if (!texts.has(same)) texts.set(same, [text, []]);
  texts.get(same)[1].push(`${p.name} ${p.version} (${p.license}) https://crates.io/crates/${p.name}/${p.version}`);
}
if (problems.length) {
  console.error(`[rust-notices] ${problems.length} crate(s) cannot ship:\n  ${problems.join('\n  ')}`);
  process.exit(1);
}
const sections = [...texts.values()].map(([text, crates]) => `${crates.join('\n')}\n\n${text}`);
const n = [...texts.values()].reduce((a, c) => a + c[1].length, 0);
writeFileSync(out, `Rust crates in the server, the web app and the station app (${n}), grouped by license text\n\n${sections.join(`\n\n${'-'.repeat(100)}\n\n`)}\n`);
console.log(`[rust-notices] ${out}: ${n} crates, ${texts.size} texts`);
