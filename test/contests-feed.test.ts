// The WA7BNM contest feed: its address and cache time can be set by the environment (for the Rust comparison tests, which
// point both servers at a fake feed); with nothing set the address and the 6 hour cache are the ones the live server uses.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { afterEach, test } from 'node:test';
import { contests } from '../src/extras.js';
import { contestsCacheMs } from '../src/gap.js';

const rss = (title: string) => `<rss><channel><item><title>${title}</title><link>https://example.org/c</link><description>1800Z, Dec 21 to 0400Z, Dec 22</description></item></channel></rss>`;
const KEYS = ['W1GIV_CONTESTS_URL', 'W1GIV_CONTESTS_CACHE_MS', 'W1GIV_CONTESTS_FILE'] as const;
const saved = Object.fromEntries(KEYS.map((k) => [k, process.env[k]]));
afterEach(() => { for (const k of KEYS) { if (saved[k] === undefined) delete process.env[k]; else process.env[k] = saved[k]; } });

test('the cache lasts 6 hours unless W1GIV_CONTESTS_CACHE_MS says otherwise', () => {
  delete process.env.W1GIV_CONTESTS_CACHE_MS;
  assert.equal(contestsCacheMs(), 6 * 3600 * 1000);
  process.env.W1GIV_CONTESTS_CACHE_MS = '250';
  assert.equal(contestsCacheMs(), 250);
});

test('the feed is the WA7BNM address by default and W1GIV_CONTESTS_URL when set', async () => {
  delete process.env.W1GIV_CONTESTS_FILE;
  delete process.env.W1GIV_CONTESTS_URL;
  const asked: string[] = [];
  const stub = (async (u: unknown) => { asked.push(String(u)); throw new Error('stop'); }) as typeof fetch;
  await assert.rejects(contests(stub, new Date('2090-12-20T00:00:00Z')));
  assert.deepEqual(asked, ['https://www.contestcalendar.com/calendar.rss']);

  let hits = 0, body = rss('First');
  const srv = createServer((_q, r) => { hits++; r.setHeader('content-type', 'application/rss+xml'); r.end(body); });
  await new Promise<void>((ok) => srv.listen(0, '127.0.0.1', ok));
  try {
    process.env.W1GIV_CONTESTS_URL = `http://127.0.0.1:${(srv.address() as AddressInfo).port}/calendar`;
    process.env.W1GIV_CONTESTS_CACHE_MS = '1000';
    const t = new Date('2090-12-20T00:00:00Z').getTime();
    const at = (ms: number) => new Date(t + ms);
    const first = await contests(fetch, at(0));
    assert.equal(first[0]?.title, 'First');
    body = rss('Second');
    assert.equal((await contests(fetch, at(900)))[0]?.title, 'First', 'inside the cache time: no new request');
    assert.equal(hits, 1);
    assert.equal((await contests(fetch, at(1100)))[0]?.title, 'Second', 'past it: asked again');
    assert.equal(hits, 2);
    // a failed request is covered by the older copy until 8 times the cache time, then it is an error
    await new Promise<void>((ok) => srv.close(() => ok()));
    assert.equal((await contests(fetch, at(3000)))[0]?.title, 'Second');
    await assert.rejects(contests(fetch, at(1100 + 8000 + 10)));
  } finally { srv.close(); }
});
