import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** scripts/w1giv-start.sh with stand-ins that say what they were started with. */
function started(env: Record<string, string>): { status: number | null; said: string; err: string } {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-start-'));
  try {
    for (const name of ['node', 'w1giv-server']) {
      writeFileSync(join(dir, name), `#!/bin/sh\necho "${name} $*"\nenv | grep '^W1GIV_' | grep -v '^W1GIV_SERVER=' | sort\n`);
      chmodSync(join(dir, name), 0o755);
    }
    const r = spawnSync('/bin/sh', ['scripts/w1giv-start.sh'], { env: { PATH: `${dir}:/usr/bin:/bin`, ...env }, encoding: 'utf8' });
    return { status: r.status, said: r.stdout.trim(), err: r.stderr };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const left = { W1GIV_RUST_OWNS: 'solar', W1GIV_RUST_URL: 'http://127.0.0.1:9', W1GIV_INTERNAL_TOKEN: 'x', W1GIV_TS_URL: 'http://127.0.0.1:9' };

test('the three ways of running, and what each keeps of a list left in .env', () => {
  assert.match(started(left).said, /^node dist\/cli\.js serve\nW1GIV_TS_URL=/);
  assert.equal(started({ W1GIV_SERVER: 'typescript' }).said, 'node dist/cli.js serve');
  const front = started({ ...left, W1GIV_SERVER: 'rust' }).said;
  assert.match(front, /^w1giv-server supervise node dist\/cli\.js serve\n/);
  assert.match(front, /W1GIV_RUST_OWNS=solar/);
  // alone: one program, no Node, no list
  assert.equal(started({ ...left, W1GIV_SERVER: 'rust-only' }).said, 'w1giv-server serve');
  const unknown = started({ W1GIV_SERVER: 'rustonly' });
  assert.equal(unknown.status, 1);
  assert.equal(unknown.said, '');
  assert.match(unknown.err, /is not known/);
});
