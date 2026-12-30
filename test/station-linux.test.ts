import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { RELEASE_PUBLIC_KEY } from '../station/src/release-key.js';

// The Linux installer (and the updater it writes) pins the release key by itself, and so do the docs' check of it: a key
// changed in one place only would leave stations refusing every release.
test('the Linux installer and its docs pin the release key', () => {
  for (const file of ['station/linux/install-station.sh', 'docs/station/linux.md']) {
    const text = readFileSync(file, 'utf8').replace(/\r/g, '');
    assert.ok(text.includes(RELEASE_PUBLIC_KEY), file);
  }
});
