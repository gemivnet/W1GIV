// What answers us is not trusted: redirects, sizes, and the parsers behind them. All stand-ins and invented data.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';
import { parseContestRss } from '../src/extras.ts';
import { mayFollow, readBytes, safeFetch, secretFetch, TooLarge } from '../src/net.ts';
import { parseQrz } from '../src/features/lookup.ts';
import { parseXml } from '../src/features/part97.ts';
import { parsePskXml, queueSpot, type SpotQueue } from '../src/features/psk.ts';
import { parseTle } from '../src/features/sats.ts';

const listen = (s: Server) => new Promise<number>((r) => s.listen(0, '127.0.0.1', () => r((s.address() as AddressInfo).port)));

test('a redirect never leads into the house', async () => {
  let came = 0;
  const other = createServer((_, res) => { came++; res.end('ok'); });
  const port = await listen(other);
  let to = '';
  const first = createServer((_, res) => { res.writeHead(307, { location: to }).end(); });
  const at = `http://127.0.0.1:${await listen(first)}/x`;
  for (const host of ['127.0.0.1', 'localhost', '[::1]', '[::ffff:127.0.0.1]']) {
    to = `http://${host}:${port}/control`;
    await assert.rejects(safeFetch(at), /fetch failed/, host);
    await assert.rejects(secretFetch(at, { method: 'POST', body: 'KEY=invented' }), /fetch failed/, host);
  }
  assert.equal(came, 0);
  // the address configured, and the same host and port again, work as before
  to = '/y';
  const two = createServer((req, res) => (req.url === '/x' ? res.writeHead(302, { location: to }).end() : res.end(`${req.method}`)));
  const same = `http://127.0.0.1:${await listen(two)}/x`;
  assert.equal(await (await safeFetch(same, { method: 'POST', body: 'b' })).text(), 'GET');
  for (const s of [other, first, two]) s.close();
});

test('which redirects are followed', () => {
  const go = (from: string, to: string, secret = false, hops = 1) => mayFollow(Array<URL>(hops).fill(new URL(from)), new URL(to), secret);
  assert.ok(go('https://docs.google.com/a', 'https://x.googleusercontent.com/b'));
  assert.ok(go('http://example.com/a', 'https://example.com/a', true));
  assert.ok(go('http://192.168.1.9:8000/a', 'http://192.168.1.9:8000/b', true));
  for (const to of ['https://127.1/', 'https://10.0.0.1/', 'https://172.17.0.1/', 'https://192.168.1.1/', 'https://169.254.1.1/', 'https://100.64.0.1/', 'https://0.0.0.0/',
    'https://[fe80::1]/', 'https://[fd00::1]/', 'https://LOCALHOST./', 'https://printer/', 'https://tv.local/', 'http://example.org/']) assert.ok(!go('https://example.com/', to), to);
  assert.ok(!go('https://example.com/', 'https://example.org/', true));
  assert.ok(!go('https://example.com/', 'https://example.com:444/', true));
  assert.ok(!go('http://127.0.0.1:1/', 'http://127.0.0.1:2/'));
  assert.ok(go('https://example.com/', 'https://example.com/n', false, 5));
  assert.ok(!go('https://example.com/', 'https://example.com/n', false, 6));
});

test('a packed answer is counted unpacked', async () => {
  const body = gzipSync(Buffer.alloc(64 << 20));
  const s = createServer((_, res) => res.writeHead(200, { 'content-encoding': 'gzip' }).end(body));
  const at = `http://127.0.0.1:${await listen(s)}/`;
  await assert.rejects(readBytes(await safeFetch(at), 2 << 20), (e) => e instanceof TooLarge && /too large \(over 2 MB\)/.test(e.message));
  assert.equal((await readBytes(await safeFetch(at), 80 << 20)).length, 64 << 20);
  s.close();
});

// every request goes through net.ts (redirects judged) and every answer is read there (size limited)
test('nothing fetches or reads an answer past net.ts', () => {
  const root = new URL('../src/', import.meta.url);
  const bad: string[] = [];
  for (const f of readdirSync(root, { recursive: true, encoding: 'utf8' })) {
    if (!f.endsWith('.ts') || f === 'net.ts') continue;
    readFileSync(new URL(f, root), 'utf8').split('\n').forEach((line, i) => {
      const code = line.replace(/(^|\s)\/\/.*$/, '').replace(/^\s*\*.*$/, '');
      // the two wrappers hand a request on; sync.ts reads the signed log it is about to post
      if ((f === 'dbsafe.ts' && /fetchImpl\(url, init\)/.test(code)) || (f === 'locks.ts' && /base\(url, init\)/.test(code)) || (f === 'sync.ts' && /file\.arrayBuffer/.test(code))) return;
      if (/\.(text|json|arrayBuffer|blob)\(\)|\b(fetch|fetchImpl|fetchFn|this\.fetchImpl)\(|\bf\(`|res\.body\b/.test(code)) bad.push(`${f}:${i + 1}: ${line.trim()}`);
    });
  }
  assert.deepEqual(bad, []);
});

// 2026-12-08T12:00:00Z
const NOW = 1_796_731_200_000;
const L1 = '1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993';
const L2 = '2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736';
const summed = (l: string) => l.slice(0, 68) + ([...l.slice(0, 68)].reduce((a, c) => a + (c === '-' ? 1 : /\d/.test(c) ? Number(c) : 0), 0) % 10);
const epoch = (e: string) => summed(L1.slice(0, 18) + e.padEnd(14) + L1.slice(32));

test('elements that are not what they claim are left out', () => {
  const n = (l1: string, l2 = L2, now = NOW) => parseTle(`X\n${l1}\n${l2}\n`, now).length;
  assert.equal(n(L1), 1);
  for (const e of ['269e99', '24340.96903829', '26xxx.96903829']) assert.equal(n(epoch(e)), 0, e);
  assert.equal(n(L1.slice(0, 68)), 0);
  assert.equal(n(`${L1.slice(0, 68)}0`), 0);
  assert.equal(n(L1, summed(`${L2.slice(0, 8)}inf     ${L2.slice(16)}`)), 0);
  assert.equal(n(L1, L2, NOW + 500 * 86_400_000), 0);
});

test('deeply nested XML is refused', () => {
  assert.ok(parseXml(`${'<D>'.repeat(64)}x${'</D>'.repeat(64)}`));
  assert.throws(() => parseXml('<D>'.repeat(65)), /nested too deep/);
});

test('tags that never close do not take for ever', () => {
  const t = Date.now();
  const open = Array.from({ length: 100_000 }, (_, i) => `<a${i}>`).join('');
  assert.equal(parseQrz(`<Callsign><call>K1ABC</call>${open}</Callsign>`).callsign!.call, 'K1ABC');
  parseQrz(`<Session><Key>${'<![CDATA['.repeat(100_000)}</Key></Session>`);
  parseContestRss('<item>'.repeat(200_000), new Date(NOW));
  assert.equal(parsePskXml('<receptionReport '.repeat(200_000)).length, 0);
  assert.equal(parsePskXml(`<receptionReport ${'a'.repeat(2_000_000)}>`).length, 0);
  assert.throws(() => parseXml('<!--'.repeat(300_000)), /without an end/);
  assert.throws(() => parseXml('<?'.repeat(300_000)), /without an end/);
  parseContestRss(`<item>${'<description>'.repeat(100_000)}</item>`, new Date(NOW));
  parseContestRss(`<item><title>${'<![CDATA['.repeat(100_000)}</title></item>`, new Date(NOW));
  assert.ok(Date.now() - t < 5000, `${Date.now() - t} ms`);
});

test('the live feed queue is limited in size', () => {
  const q: SpotQueue = { spots: [], bytes: 0 };
  queueSpot(q, Buffer.alloc(2049, 'x'));
  assert.equal(q.spots.length, 0);
  for (let i = 0; i < 3000; i++) queueSpot(q, Buffer.alloc(2048, 'x'));
  assert.deepEqual([q.spots.length, q.bytes], [2048, 4 << 20]);
});
