// What the inbox (and so the upload on the setup page) hands to tqsllib: nothing that unpacks to gigabytes, and no
// .tq6 that brings no certificate (one with only a configuration would replace TQSL's).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { Log } from '../src/db.ts';
import type { Config } from '../src/config.ts';
import { processInbox } from '../src/inbox.ts';

const wrap = (inner: string) => Buffer.from(`<?xml version="1.0"?>\n<tqsldata>${inner}</tqsldata>\n`);
const cert = wrap('<tqslcerts><usercert>invented</usercert></tqslcerts>');
const config = wrap('<tqslconfig majorversion="999" minorversion="0"></tqslconfig>');

async function take(name: string, bytes: Buffer) {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-cert-'));
  mkdirSync(join(dir, 'inbox'));
  writeFileSync(join(dir, 'inbox', name), bytes);
  const helper = join(dir, 'fake-crq'), ran = join(dir, 'imported');
  writeFileSync(helper, `#!/bin/sh\nif [ "$1" = import ]; then touch ${ran}; fi\nprintf 'N0CALL\\tdxcc=291\\tstatus=active\\n'\n`);
  chmodSync(helper, 0o755);
  const cfg = { stations: [], dataDir: dir, tqslDir: join(dir, 'tqsl'), tqsl: { keyPassword: 'x', helper } } as unknown as Config;
  try {
    const [r] = await processInbox(cfg, new Log(':memory:', []));
    return { ok: r!.ok, detail: r!.detail, ran: existsSync(ran) };
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

test('a certificate, gzipped or plain, goes to the helper', async () => {
  for (const b of [cert, gzipSync(cert)]) assert.deepEqual(await take('n0call.tq6', b), { ok: true, detail: 'installed', ran: true });
  assert.equal((await take('n0call.p12', Buffer.from('backup bytes'))).ran, true);
});

test('a .tq6 that unpacks to more than 2 MB never reaches the helper', async () => {
  const bomb = gzipSync(wrap(`<tqslcerts><usercert>${'A'.repeat(3 << 20)}</usercert></tqslcerts>`));
  const r = await take('n0call.tq6', bomb);
  assert.equal(r.ran, false);
  assert.match(r.detail, /unpacks to more/);
  // in two gzip members, as tqsllib would read them both
  const two = Buffer.concat([gzipSync(cert), gzipSync(Buffer.alloc(3 << 20, 32))]);
  assert.equal((await take('n0call.tq6', two)).ran, false);
});

test('a .tq6 with no certificate in it never reaches the helper', async () => {
  for (const b of [config, gzipSync(config)]) {
    const r = await take('config.tq6', b);
    assert.equal(r.ran, false);
    assert.match(r.detail, /holds no certificate/);
  }
});

test('a file too large to be a certificate never reaches the helper', async () => {
  assert.equal((await take('n0call.p12', Buffer.alloc(300 * 1024, 1))).ran, false);
  assert.equal((await take('n0call.tq6', Buffer.concat([cert, Buffer.alloc(3 << 20, 32)]))).ran, false);
});
