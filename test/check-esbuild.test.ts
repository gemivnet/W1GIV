import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
// @ts-expect-error a build script, plain JavaScript
import { checkEsbuild } from '../scripts/check-esbuild.mjs';

// yarn.lock has no checksum for the platform packages: the build's own check is what refuses an altered one.
test('a platform package that is not what esbuild was published with stops the build', () => {
  const root = mkdtempSync(join(tmpdir(), 'w1giv-esbuild-'));
  const pkg = `@esbuild/${process.platform}-${process.arch}`, binary = process.platform === 'win32' ? 'esbuild.exe' : 'bin/esbuild';
  const put = (path: string, text: string) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  try {
    put('package.json', '{}');
    put('node_modules/esbuild/package.json', JSON.stringify({ version: '0.0.0', main: 'lib/main.js',
      'esbuild.binaryHashes': { [`${pkg}/${binary}`]: createHash('sha256').update('published').digest('hex') } }));
    put('node_modules/esbuild/lib/main.js', '');
    put(`node_modules/${pkg}/package.json`, '{}');
    put(`node_modules/${pkg}/${binary}`, 'published');
    checkEsbuild(root);
    put(`node_modules/${pkg}/${binary}`, 'altered');
    assert.throws(() => checkEsbuild(root), /differs/);
    put(`node_modules/${pkg}/${binary}`, 'published');
    put(`node_modules/${pkg}/package.json`, '{"bin":{"tsc":"x"}}');
    assert.throws(() => checkEsbuild(root), /has bin/);
    put(`node_modules/${pkg}/package.json`, '{}');
    put(`node_modules/${pkg}/more.js`, '');
    assert.throws(() => checkEsbuild(root), /other files/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
