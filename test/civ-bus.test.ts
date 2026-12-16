// The CI-V bus helper (station/tools/w1giv-civ-bus.py) is Python, run on the PC beside the radios; its own tests run
// here too, on a simulated bus, whenever a python3 is on the path.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';

const py = ['python3', 'python'].find((p) => spawnSync(p, ['--version']).status === 0);

test('CI-V bus helper: simulated bus tests', { skip: py ? false : 'no python on the path' }, () => {
  const r = spawnSync(py!, ['-I', 'station/tools/w1giv-civ-bus.test.py'], { encoding: 'utf8', timeout: 60_000 });
  assert.equal(r.status, 0, r.stderr || r.stdout);
  assert.match(r.stderr, /\nOK\s*$/);
});
