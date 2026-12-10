// Compression and caching (src/http.ts): what is compressed, for whom, and that a deploy is picked up at once.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync, utimesSync } from 'node:fs';
import { createServer, request, type IncomingHttpHeaders, type IncomingMessage, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { brotliDecompressSync, gunzipSync } from 'node:zlib';
import { pickEncoding, sendBody, serveStatic } from '../src/http.ts';
import { withQuery } from '../web/src/query.ts';

/** A raw GET: fetch() would undo the encoding and hide what was sent. */
async function withServer(handler: (q: IncomingMessage, r: ServerResponse) => void, run: (get: (path: string, headers?: Record<string, string>) => Promise<{ status: number; headers: IncomingHttpHeaders; body: Buffer }>) => Promise<void>) {
  const s = createServer(handler);
  await new Promise<void>((ok) => s.listen(0, '127.0.0.1', ok));
  const { port } = s.address() as AddressInfo;
  try {
    await run((path, headers = {}) => new Promise((ok, bad) => {
      const q = request({ port, host: '127.0.0.1', path, headers, agent: false }, (r) => {
        const parts: Buffer[] = [];
        r.on('data', (c: Buffer) => parts.push(c)); r.on('end', () => ok({ status: r.statusCode!, headers: r.headers, body: Buffer.concat(parts) }));
      });
      q.on('error', bad); q.end();
    }));
  } finally { s.close(); }
}

test('http: the encoding the client can read', () => {
  assert.equal(pickEncoding('gzip, deflate, br'), 'br');
  assert.equal(pickEncoding('gzip, deflate'), 'gzip');
  assert.equal(pickEncoding('br;q=0, gzip'), 'gzip');
  assert.equal(pickEncoding('br;q=0.1, gzip;q=1'), 'gzip');
  assert.equal(pickEncoding('*'), 'br');
  assert.equal(pickEncoding('identity'), null);
  assert.equal(pickEncoding(''), null);
  assert.equal(pickEncoding(undefined), null);
});

test('http: answers are compressed, tagged and not sent twice', async () => {
  const big = JSON.stringify(Array.from({ length: 400 }, (_, i) => ({ call: `K${i % 10}ZZA`, band: '20M', mode: 'FT8' })));
  let cookie = big;
  await withServer((q, r) => {
    if (q.url === '/small') void sendBody(r, 200, 'application/json; charset=utf-8', '{"ok":true}');
    else if (q.url === '/image') void sendBody(r, 200, 'image/png', Buffer.alloc(5000, 7));
    else if (q.url === '/error') void sendBody(r, 500, 'application/json; charset=utf-8', big);
    else void sendBody(r, 200, 'application/json; charset=utf-8', cookie);
  }, async (get) => {
    const plain = await get('/big');
    assert.equal(plain.headers['content-encoding'], undefined);
    assert.equal(plain.headers.vary, 'Accept-Encoding', 'a cache must not give a plain client the compressed copy');
    assert.equal(plain.body.toString(), big);
    const g = await get('/big', { 'accept-encoding': 'gzip' });
    assert.equal(g.headers['content-encoding'], 'gzip');
    assert.equal(Number(g.headers['content-length']), g.body.length, 'the length is of what was sent');
    assert.ok(g.body.length * 4 < big.length);
    assert.equal(gunzipSync(g.body).toString(), big);
    const b = await get('/big', { 'accept-encoding': 'gzip, br' });
    assert.equal(brotliDecompressSync(b.body).toString(), big);
    assert.equal(b.headers['cache-control'], 'no-cache');
    // the same answer again is a 304; a changed one is sent
    const again = await get('/big', { 'accept-encoding': 'br', 'if-none-match': b.headers.etag! });
    assert.equal(again.status, 304); assert.equal(again.body.length, 0);
    cookie = big.replace('20M', '40M');
    assert.equal((await get('/big', { 'accept-encoding': 'br', 'if-none-match': b.headers.etag! })).status, 200);
    for (const p of ['/small', '/image']) assert.equal((await get(p, { 'accept-encoding': 'br' })).headers['content-encoding'], undefined, p);
    const e = await get('/error', { 'accept-encoding': 'gzip' });
    assert.equal(e.status, 500); assert.equal(e.headers.etag, undefined);
  });
});

test('http: the web app is cached by content, and a new build shows at once', async () => {
  const root = mkdtempSync(join(tmpdir(), 'w1giv-web-'));
  try {
    mkdirSync(join(root, 'sub'));
    writeFileSync(join(root, 'index.html'), '<link href="/styles.css"><script src="/app.js"></script><script src="/missing.js"></script>');
    writeFileSync(join(root, 'app.js'), `// one\n${'a();\n'.repeat(1000)}`);
    writeFileSync(join(root, 'styles.css'), 'a{}');
    await withServer((q, r) => { const u = new URL(q.url!, 'http://x'); if (!serveStatic(root, u.pathname, r, u.searchParams.get('v'))) r.end('none'); }, async (get) => {
      const page = await get('/logbook');
      assert.equal(page.headers['cache-control'], 'no-cache', 'the page itself is always checked');
      const ref = /src="(\/app\.js\?v=[^"]+)"/.exec(page.body.toString())![1]!;
      assert.match(page.body.toString(), /href="\/styles\.css\?v=/);
      assert.match(page.body.toString(), /src="\/missing\.js"/);
      const js = await get(ref, { 'accept-encoding': 'br' });
      assert.match(js.headers['cache-control']!, /immutable/);
      assert.equal(js.headers['content-encoding'], 'br');
      assert.match(brotliDecompressSync(js.body).toString(), /^\/\/ one/);
      // without its hash it is only good until checked
      assert.equal((await get('/app.js')).headers['cache-control'], 'no-cache');
      assert.equal((await get('/app.js', { 'if-none-match': js.headers.etag! })).status, 304);
      // a deploy
      writeFileSync(join(root, 'app.js'), `// two\n${'a();\n'.repeat(1000)}`); utimesSync(join(root, 'app.js'), new Date(), new Date(Date.now() + 5000));
      const next = /src="(\/app\.js\?v=[^"]+)"/.exec((await get('/')).body.toString())![1]!;
      assert.notEqual(next, ref);
      assert.match(brotliDecompressSync((await get(next, { 'accept-encoding': 'br' })).body).toString(), /^\/\/ two/);
      // the old name gives the new file, and is not kept
      assert.equal((await get(ref)).headers['cache-control'], 'no-cache');
      // nothing outside the folder, and a broken path is the page, not an error
      assert.match((await get('/..%2f..%2f..%2fetc/passwd')).body.toString(), /styles\.css/);
      assert.equal((await get('/%E0%A4%A')).status, 200);
    });
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('query string: a filter is set, changed and removed without touching the others', () => {
  assert.equal(withQuery('', 'band', '20M', ''), '?band=20M');
  assert.equal(withQuery('?band=20M&q=K9ZZA', 'band', '40M', ''), '?band=40M&q=K9ZZA');
  assert.equal(withQuery('?band=20M&q=K9ZZA', 'band', '', ''), '?q=K9ZZA');
  assert.equal(withQuery('?mode=FT8', 'mode', 'all', 'all'), '');
  // an empty value that is not the starting one has to be remembered
  assert.equal(withQuery('', 'mode', '', 'all'), '?mode=');
  assert.equal(withQuery('', 'q', 'VE3/K9ZZA & co', ''), '?q=VE3%2FK9ZZA+%26+co');
});
