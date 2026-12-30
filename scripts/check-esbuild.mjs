// Yarn keeps no checksum in yarn.lock for the @esbuild/<platform> packages (none for any package that depends on the
// platform), so an altered binary from a registry or cache would install unnoticed. The `esbuild` package does have
// one, and carries the SHA-256 of every platform's binary: each build checks the installed one against it before
// running it. A version bump brings its own hashes, so there is nothing here to update.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, relative } from 'node:path';

export function checkEsbuild(root = process.cwd()) {
  const main = createRequire(join(root, 'package.json')).resolve('esbuild');
  const meta = JSON.parse(readFileSync(join(dirname(main), '..', 'package.json'), 'utf8'));
  const pkg = `@esbuild/${process.platform}-${process.arch}`;
  const binary = process.platform === 'win32' ? 'esbuild.exe' : 'bin/esbuild';
  const refuse = (why) => { throw new Error(`${pkg} is not what esbuild ${meta.version} was published with: ${why}. Nothing was built.`); };
  // found the way esbuild itself finds it, so this is the file that would run
  const path = createRequire(main).resolve(`${pkg}/${binary}`);
  const want = meta['esbuild.binaryHashes']?.[`${pkg}/${binary}`];
  if (!want) refuse('esbuild lists no hash for it');
  if (createHash('sha256').update(readFileSync(path)).digest('hex') !== want) refuse(`the binary ${path} differs`);
  // the rest of the package: nothing added, and nothing in its manifest that would put a command on the PATH or run
  const dir = process.platform === 'win32' ? dirname(path) : dirname(dirname(path));
  const files = readdirSync(dir, { recursive: true, withFileTypes: true }).filter((f) => !f.isDirectory())
    .map((f) => relative(dir, join(f.parentPath, f.name)).replaceAll('\\', '/'));
  const extra = files.filter((f) => ![binary, 'package.json', 'README.md'].includes(f));
  if (extra.length) refuse(`it holds other files (${extra.slice(0, 3).join(', ')})`);
  const manifest = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  const added = ['bin', 'exports', 'scripts', 'dependencies'].filter((k) => manifest[k] !== undefined);
  if (added.length) refuse(`its package.json has ${added.join(', ')}`);
}
