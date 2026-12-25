// The words about LoTW on the React pages and the Leptos pages, for the same invented states of /api/status and answers
// of /api/sync. Build both pages first (node web/build.mjs; trunk build). usage: node words.mjs <seeded server URL> <Leptos dist folder>
import { chromium } from 'playwright';
import { createServer } from 'node:http';
import { readdirSync, readFileSync } from 'node:fs';
import { extname, join, relative } from 'node:path';

const [base, dist] = process.argv.slice(2);
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.svg': 'image/svg+xml' };
// the files that exist, by their address: a request only picks one of these
const files = new Map(readdirSync(dist, { recursive: true, withFileTypes: true }).filter((e) => e.isFile())
  .map((e) => { const f = join(e.parentPath, e.name); return [`/next/${relative(dist, f)}`, { type: TYPES[extname(f)] ?? 'application/octet-stream', body: readFileSync(f) }]; }));
const next = createServer(async (q, a) => {
  if (q.url.startsWith('/next/')) {
    const f = files.get(q.url.split('?')[0]) ?? files.get('/next/index.html');
    a.writeHead(200, { 'content-type': f.type });
    return a.end(f.body);
  }
  const r = await fetch(base + q.url).catch(() => null);
  if (!r) { a.writeHead(502); return a.end(); }
  a.writeHead(r.status, { 'content-type': r.headers.get('content-type') ?? '' });
  a.end(Buffer.from(await r.arrayBuffer()));
}).listen(0, '127.0.0.1');
await new Promise((r) => next.once('listening', r));
const real = await (await fetch(`${base}/api/status`)).json();
const ago = (m) => new Date(Date.now() - m * 60_000).toISOString();
const WAIT = 'waiting for LoTW to show them; sent 2025-06-14 13:02 UTC, ';
const first = `${WAIT}sent again by the first sync after 2025-06-14 14:02 UTC`, night = `${WAIT}sent again by the nightly sync at 2025-06-15 08:30 UTC`;
const up = (count, meaning, ok = true, sent = false) => ({ station: 'home', count, ok, sent, meaning });
const state = (queued, ok, uploads, more = {}) => ({ ...real, stations: real.stations.map((s, i) => ({ ...s, to_upload: i ? 0 : queued })),
  lastSync: { started: ago(12), finished: ago(11), ok, result: { ok, uploads } }, retry: null, ...more });
const cut = `connection to LoTW failed; sent again by the nightly sync at 2025-06-15 08:30 UTC`;
const states = {
  'all sent': [state(0, true, []), { ok: true, uploads: [] }],
  'one waits': [state(1, true, [up(1, first)]), { ok: true, uploads: [up(1, first)] }],
  'some wait, some new': [state(9, true, [up(4, first)]), { ok: true, uploads: [up(4, first), up(5, 'ok', true, true)] }],
  'all had their tries': [state(4, true, [up(4, night)]), { ok: true, uploads: [up(4, night)] }],
  'last try cut off': [state(4, false, [up(4, cut, false)], { retry: { at: new Date(Date.now() + 3_600_000).toISOString(), attempt: 2 }, lastUpload: { at: ago(11), ok: false, summary: cut } }), { ok: false, uploads: [up(4, cut, false)] }],
  'plain failure': [state(4, false, [up(4, 'connection to LoTW failed', false)], { retry: { at: new Date(Date.now() + 3_600_000).toISOString(), attempt: 1 }, lastUpload: { at: ago(11), ok: false, summary: 'connection to LoTW failed' } }), { ok: false, uploads: [up(4, 'connection to LoTW failed', false)] }],
};
const browser = await chromium.launch(process.env.W1GIV_CHROMIUM ? { executablePath: process.env.W1GIV_CHROMIUM } : {});
let bad = 0;
for (const [name, [status, answer]] of Object.entries(states)) {
  const said = [];
  for (const root of [base, `http://127.0.0.1:${next.address().port}/next`]) {
    const page = await browser.newPage();
    const json = (body) => ({ status: 200, contentType: 'application/json', body: JSON.stringify(body) });
    await page.route('**/api/status', (r) => r.fulfill(json(status)));
    await page.route('**/api/sync**', (r) => r.fulfill(json(answer)));
    const lines = async () => (await page.evaluate(() => [...document.querySelectorAll('body *')].filter((e) => !e.children.length || e.getAttribute('role') === 'status')
      .flatMap((e) => [e.textContent, e.getAttribute('title'), e.getAttribute('aria-label')]).filter((t) => t && /LoTW/.test(t) && /ago|failed|waiting for LoTW to|not sent|uploaded|new confirm/.test(t)).map((t) => t.replace(/\s+/g, ' ').replace(/\d+ min ago/g, 'N min ago').trim())));
    const out = new Set();
    await page.goto(`${root}/logbook?view=upload`);
    await page.waitForTimeout(3500);
    for (const l of await lines()) out.add(l);
    const button = page.locator('button[title*="waiting to LoTW"]').first();
    if (await button.count() && await button.isEnabled()) {
      await button.click();
      await page.getByRole('button', { name: 'Upload', exact: true }).click({ timeout: 5000 }); // the question before it
      const answer = page.getByText(/new confirmation/i).last();
      await answer.waitFor({ timeout: 8000 }).catch(() => {});
      out.add(`after Upload: ${await answer.count() ? (await answer.textContent()).replace(/\s+/g, ' ').trim() : `NOTHING SHOWN: ${(await page.locator('body').innerText()).slice(0, 300)}`}`);
    } else out.add('nothing to upload');
    said.push([...out].sort());
    await page.close();
  }
  const same = JSON.stringify(said[0]) === JSON.stringify(said[1]) && said[0].length > 0;
  if (!same) bad++;
  console.log(`${same ? 'same' : 'DIFFERENT'}: ${name}`);
  for (const l of said[0]) console.log(`    ${l}`);
  if (!same) for (const l of said[1]) console.log(`  L ${l}`);
}
await browser.close(); next.close();
process.exit(bad ? 1 : 0);
