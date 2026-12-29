// Every page with each of its API calls in turn answered late, with an error, and with nothing: the app must not fail
// (boundary.rs), and after a failure that is provoked on purpose the other pages must still open. Invented data only.
//   tsx rust/crates/web/tests/seeded-server.ts 18500 &     # READY line gives a QSO id
//   (cd rust/crates/web && trunk build)
//   node rust/crates/web/tests/faults.mjs --dist rust/crates/web/dist [--server URL] [--qso ID] [page names...]
import { chromium } from 'playwright';
import { serveDist } from './serve-dist.mjs';

const args = process.argv.slice(2);
const opt = (k, d) => { const i = args.indexOf(k); if (i < 0) return d; const v = args[i + 1]; args.splice(i, 2); return v; };
const SERVER = opt('--server', 'http://127.0.0.1:18500');
const DIST = opt('--dist', 'rust/crates/web/dist');
const QSO = opt('--qso', '1');
const proxy = await serveDist(DIST, SERVER);
const PAGES = {
  operate: '', call: '?call=K1ABC&freq=14.074&mode=FT8', memories: 'memories', scanner: 'scanner', digital: 'digital', sstv: 'digital#sstv',
  noise: 'noise', tune: 'tune', rigs: 'rigs', rules: 'rules', stations: 'stations', spots: 'spots', settings: 'settings', station: 'station',
  setup: 'setup', qsl: 'qsl', contest: 'contest', logbook: 'logbook', qso: `qso/${QSO}`, awards: 'awards', grids: 'grids', performance: 'performance',
  'antenna-lab': 'antenna-lab', nets: 'nets', satellites: 'satellites',
};
const names = args.length ? args : Object.keys(PAGES);
const browser = await chromium.launch(process.env.W1GIV_CHROMIUM ? { executablePath: process.env.W1GIV_CHROMIUM } : {});
const failures = [];
let tried = 0;

/** Loads a page with `fault` applied to the calls of `path`; says what went wrong, if anything. */
async function load(name, path, fault) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await context.newPage();
  const errors = [], calls = new Set();
  page.on('pageerror', (e) => errors.push(e.message));
  // the calls still under way, the held one aside
  const open = new Set();
  page.on('request', (r) => { const p = new URL(r.url()).pathname; if (p.startsWith('/api/') && !p.endsWith('/stream') && !(fault === 'late' && p === path)) open.add(r); });
  page.on('requestfinished', (r) => open.delete(r));
  page.on('requestfailed', (r) => open.delete(r));
  /** Every other call is answered and the page has had a moment to draw what it got. */
  const settled = async () => {
    for (let i = 0, still = 0; i < 300 && still < 5; i++) { await page.waitForTimeout(100); still = open.size ? 0 : still + 1; }
    await page.waitForTimeout(200);
  };
  let release;
  const held = new Promise((r) => { release = r; });
  await page.route('**/api/**', async (route) => {
    const p = new URL(route.request().url()).pathname;
    calls.add(p);
    if (p !== path || route.request().method() !== 'GET') return route.continue().catch(() => {});
    if (fault === 'late') { await held; return route.continue().catch(() => {}); }
    if (fault === 'error') return route.fulfill({ status: 500, contentType: 'application/json', body: '{"error":"invented fault"}' }).catch(() => {});
    if (fault === 'empty-object') return route.fulfill({ status: 200, contentType: 'application/json', body: '{}' }).catch(() => {});
    return route.fulfill({ status: 200, contentType: 'application/json', body: '[]' }).catch(() => {});
  });
  await page.goto(`${proxy.url}/${PAGES[name]}`);
  await page.waitForSelector('#main', { timeout: 15000 }).catch(() => {});
  await settled();
  if (fault === 'late') { release(); await settled(); }
  const broken = await page.locator('#app-failed').count();
  if (broken) errors.push(await page.locator('#app-failed').innerText());
  await context.close();
  return { errors, calls };
}

async function onePage(name) {
  const first = await load(name, '', 'none');
  if (first.errors.length) failures.push(`${name}: ${first.errors[0]}`);
  for (const path of first.calls) {
    if (path.endsWith('/stream')) continue;
    for (const fault of ['late', 'error', 'empty-object', 'empty-list']) {
      tried++;
      const { errors } = await load(name, path, fault);
      if (errors.length) failures.push(`${name}: ${path} ${fault}: ${errors.join(' | ').slice(0, 300)}`);
    }
  }
  console.log(`${name}: ${first.calls.size} calls`);
}

const queue = [...names];
await Promise.all([1, 2, 3].map(async () => { while (queue.length) await onePage(queue.shift()); }));

// the next nets answer before the calendar, and are days away by this browser's clock (the seeded server's stands still)
if (names.includes('nets')) {
  tried++;
  const page = await browser.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  let release;
  const held = new Promise((r) => { release = r; });
  await page.route('**/api/nets/calendar*', async (route) => { await held; return route.continue().catch(() => {}); });
  await page.route('**/api/nets/next*', async (route) => {
    const list = await (await route.fetch()).json();
    const later = new Date(Date.now() + 2 * 86400000).toISOString();
    await route.fulfill({ json: list.map((e) => ({ ...e, start: later, date: later.slice(0, 10) })) });
  });
  const answered = page.waitForResponse('**/api/nets/next*');
  await page.goto(`${proxy.url}/nets`);
  if (!(await (await answered).json()).length) failures.push('nets order: the seeded server has no next nets to try');
  await page.waitForTimeout(1000);
  release();
  await page.waitForTimeout(1000);
  if (await page.locator('#app-failed').count()) errors.push('This page could not be shown');
  if (errors.length) failures.push(`nets: next before calendar: ${errors.join(' | ').slice(0, 300)}`);
  await page.close();
}

// after a failure the app cannot recover from, the other pages still open
{
  tried++;
  const page = await browser.newPage();
  await page.goto(`${proxy.url}/logbook`);
  await page.waitForSelector('#main');
  await page.evaluate(() => { window.realIso = Date.prototype.toISOString; Date.prototype.toISOString = () => { throw new RangeError('invented failure'); }; });
  try {
    await page.waitForSelector('#app-failed', { timeout: 15000 });
    await page.getByRole('link', { name: 'Settings' }).click();
    await page.waitForSelector('h1:has-text("Settings"), h2:has-text("Control operator")', { timeout: 15000 });
    if (await page.locator('#app-failed').count()) failures.push('after a failure: Settings shows the failure panel');
  } catch (e) { failures.push(`after a failure: ${e.message.split('\n')[0]}`); }
  await page.close();
}

await browser.close();
proxy.close();
for (const f of failures) console.log(`FAIL ${f}`);
console.log(`${tried} cases, ${failures.length} failures`);
process.exit(failures.length ? 1 : 0);
