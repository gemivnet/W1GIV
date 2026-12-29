import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import type { Config } from '../src/config.ts';
import { processInbox } from '../src/inbox.ts';

function setup(importScript: string, listLine: string) {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-inbox-'));
  const tq = join(dir, 'tqsl'), inbox = join(dir, 'in');
  mkdirSync(tq); mkdirSync(inbox);
  writeFileSync(join(inbox, 'N0CALL.p12'), 'backup bytes');
  const helper = join(dir, 'fake-crq');
  writeFileSync(helper, `#!/bin/sh\nif [ "$1" = import ]; then ${importScript}; fi\nprintf "${listLine}"\n`);
  chmodSync(helper, 0o755);
  const cfg = { stations: [], dataDir: dir, inboxDir: inbox, tqslDir: tq, tqsl: { keyPassword: 'x', helper } } as unknown as Config;
  return { cfg, log: new Log(':memory:', []), done: () => rmSync(dir, { recursive: true, force: true }) };
}
const ACTIVE = 'N0CALL\\tdxcc=291\\tstatus=active\\tqso_from=2020-01-01\\tqso_to=\\texpires=2029-12-07\\n';

test('a certificate backup that is already installed counts as done and is not retried', async () => {
  const t = setup('echo "tqsl-crq: import: Duplicate Callsign certificate" >&2; exit 1', ACTIVE);
  try {
    const first = await processInbox(t.cfg, t.log);
    assert.equal(first.length, 1);
    assert.equal(first[0]!.ok, true);
    assert.equal(first[0]!.detail, 'already installed');
    assert.deepEqual(await processInbox(t.cfg, t.log), []);
  } finally { t.done(); }
});

test('a failed import with no active certificate is still a failure', async () => {
  const t = setup('echo "Duplicate Callsign certificate" >&2; exit 1', '');
  try { assert.equal((await processInbox(t.cfg, t.log))[0]!.ok, false); } finally { t.done(); }
});

test('another import failure is still a failure even with an active certificate', async () => {
  const t = setup('echo "bad password" >&2; exit 1', ACTIVE);
  try { assert.equal((await processInbox(t.cfg, t.log))[0]!.ok, false); } finally { t.done(); }
});
