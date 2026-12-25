// The transmit screens: the same clicks in the React app and the Leptos app must send the same requests. Against the
// simulated station only (never a real radio).
//   tsx scripts/dev.ts 18800 &                 # the app, WSJT-X and a radio, all simulated (control on port + 1)
//   node rust/crates/web/tests/requests.mjs --dist DIR [--app http://127.0.0.1:18800] [scenario names...]
// A step is waited for by the request it sends (3 s at most when it sends none). Prints each scenario's requests and
// whether the two apps sent the same ones.
import { chromium } from 'playwright';
import { createHash } from 'node:crypto';
import { serveDist } from './serve-dist.mjs';

const args = process.argv.slice(2);
const opt = (k, d) => { const i = args.indexOf(k); if (i < 0) return d; const v = args[i + 1]; args.splice(i, 2); return v; };
const APP = opt('--app', 'http://127.0.0.1:18800');
const DIST = opt('--dist', '');
const CONTROL = APP.replace(/\d+$/, (p) => String(Number(p) + 1));
const J = { 'content-type': 'application/json', 'x-w1giv': '1' };
const api = async (path, body, headers = {}) => (await fetch(APP + path, { method: body === undefined ? 'GET' : 'POST', headers: { ...J, ...headers }, body: body === undefined ? undefined : JSON.stringify(body) })).json().catch(() => null);

// A station app that can play a picture, so that SSTV Send is not refused.
const code = await api('/api/station/pair-code', {});
const paired = await api('/api/station/pair', { code: code.code, name: 'Test station', platform: 'linux', host: 'test', version: '9.9.9' });
let playing;
const agent = setInterval(async () => {
  const r = await api('/api/sstv/agent', { listening: true, canPlay: true, device: 'Example Audio', ...(playing ? { playing } : {}) }, { authorization: `Bearer ${paired.token}` }).catch(() => null);
  if (r?.job) playing = { id: r.job.id, state: 'playing' };
  if (r?.cancel) playing = { id: r.cancel, state: 'stopped' };
}, 500);

/** The same starting point for both apps. */
async function reset() {
  await api('/api/setup/operator', { ack: true }); // the simulated operator has read the warning; else every page is the setup one
  await api('/api/sstv/off', {});
  await api('/api/scanner/stop', {});
  await api('/api/noise/stop', {});
  await api('/api/wsjtx/halt', { id: 'WSJT-X' });
  await api('/api/rigs/1/activate', {});
  await api('/api/rigs/active/set', { freq: 14_074_000, mode: 'PKTUSB', power: 30 });
  await fetch(`${CONTROL}/reset`);
  playing = undefined;
}

// a segmented control's choices may be radios, not buttons
const click = (name) => ({ what: `click ${name}`, do: (p) => { const o = { name, exact: typeof name === 'string' }; return p.getByRole('button', o).or(p.getByRole('radio', o)).or(p.getByRole('tab', o)).first().click(); } });
const answer = (name) => ({ what: `dialog: ${name}`, do: (p) => p.locator('dialog[open]').getByRole('button', { name, exact: true }).click() });
const pick = (label, value) => ({ what: `select ${label} = ${value}`, do: (p) => p.getByLabel(label, { exact: true }).first().selectOption(value) });
const fill = (label, value) => ({ what: `fill ${label} = ${value}`, quiet: true, do: (p) => p.getByLabel(label).first().fill(value === 'K1ABC' ? call : value) });
// each app logs its own call: the second would otherwise find the first one's contact and treat it as a duplicate
let call = 'K1ABC';
const sleep = (s) => ({ what: `wait ${s} s`, quiet: true, do: (p) => p.waitForTimeout(s * 1000) });
/** Click the passband panel a third of the way along, at its top, where no station sits. */
const passband = { what: 'click the passband', do: async (p) => { const box = p.locator('[title="Click an empty spot to move the Rx offset there"]'); const b = await box.boundingBox(); await box.click({ position: { x: b.width * 0.33, y: 2 } }); } };

/** The stopped scan the other app left behind stands where the setup form would be. */
const newScan = { what: 'New scan (when a stopped scan is shown)', quiet: true, do: async (p) => { const b = p.getByRole('button', { name: 'New scan', exact: true }); if (await b.count()) await b.click(); } };

const SCENARIOS = {
  'digital-cq': { url: '/digital', steps: [click(/^Call CQ$/), answer('I will stay'), sleep(2), click(/^Stop CQ$/), click('Halt TX')] },
  'digital-band': { url: '/digital', steps: [pick('Band', '40m'), pick('Band', '20m'), pick('WSJT-X mode', 'FT4'), pick('WSJT-X mode', 'FT8'), pick('Tries before giving up on a station', '3')] },
  'digital-passband': { url: '/digital', steps: [click('Advanced'), passband, click('Halt TX')] },
  sstv: { url: '/digital#sstv', steps: [click('Switch to SSTV'), sleep(2), click('40m'), sleep(2), click('Send'), answer('Send'), sleep(2), click('Stop'), click('Back to FT8')] },
  operate: { url: '/', steps: [sleep(1), click(/^40m?$/), click('CW'), click('USB'), click(/^20m?$/), fill('Callsign', 'K1ABC'), sleep(1), click(/^Log QSO/)] },
  tune: { url: '/tune', steps: [click('Tune'), sleep(3), click(/^Check SWR here/), sleep(5), click(/^Sweep/), sleep(8)] },
  rigs: { url: '/rigs', steps: [click(/^Edit$/), click('Save'), sleep(1)] },
  memories: { url: '/memories', steps: [click('New entry'), fill('Name', 'Test repeater'), fill('Freq (MHz)', '146.94'), click('Add')] },
  scanner: { url: '/scanner', steps: [newScan, click('Frequency range'), click('Start scanning'), sleep(2), click('Hold'), click('Resume'), click('Skip'), click('Lock out'), click('Stop')] },
  noise: { url: '/noise', steps: [click('Scan HF'), answer('Scan'), sleep(2), click('Stop the scan')] },
};

/** A request as one line; a picture's pixels become their size and a digest. */
function line(r) {
  const u = new URL(r.url());
  const path = u.pathname.replace(/^\/next(?=\/api)/, '') + u.search;
  let body = r.postData() ?? '';
  try {
    const o = JSON.parse(body);
    if (o && typeof o.rgb === 'string') o.rgb = `${o.rgb.length} chars ${createHash('sha1').update(o.rgb).digest('hex').slice(0, 8)}`;
    body = JSON.stringify(o, (k, v) => (v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort()) : v));
  } catch { /* not JSON */ }
  return `${r.method()} ${path} ${body}`.trim();
}
// sent on their own by an open page, not by a click
const BACKGROUND = /\/api\/(wsjtx\/watching|station\/|sstv\/agent)/;

const browser = await chromium.launch(process.env.W1GIV_CHROMIUM ? { executablePath: process.env.W1GIV_CHROMIUM } : {});
const next = await serveDist(DIST, APP);
async function run(base, sc) {
  await reset();
  const context = await browser.newContext({ viewport: { width: 1440, height: 960 } });
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  await page.route((u) => u.hostname !== '127.0.0.1', (r) => r.abort());
  const sent = [], errors = [];
  page.on('request', (r) => { if (r.method() !== 'GET' && !BACKGROUND.test(r.url())) sent.push(line(r)); });
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(base + sc.url, { waitUntil: 'load' });
  await page.getByRole('navigation').first().waitFor();
  await page.waitForTimeout(2500);
  for (const st of sc.steps) {
    sent.push(`— ${st.what}`);
    const request = st.quiet ? null : page.waitForRequest((r) => r.method() !== 'GET' && !BACKGROUND.test(r.url()), { timeout: 3000 }).catch(() => null);
    try { await st.do(page); } catch (e) { sent.push(`  could not: ${e.message.split('\n')[0]}`); }
    await request;
    if (!st.quiet) await page.waitForTimeout(600);
  }
  await context.close();
  return { sent, errors };
}
let differing = 0;
for (const name of args.length ? args : Object.keys(SCENARIOS)) {
  const sc = SCENARIOS[name];
  call = 'K1ABC';
  const r = await run(APP, sc);
  call = 'K2ABC';
  const l = await run(next.url, sc);
  l.sent = l.sent.map((x) => x.replaceAll('K2ABC', 'K1ABC'));
  const same = r.sent.join('\n') === l.sent.join('\n');
  if (!same) differing++;
  console.log(`\n=== ${name}: ${same ? 'SAME' : 'DIFFERENT'}${r.errors.length ? `  React errors: ${r.errors[0]}` : ''}${l.errors.length ? `  Leptos errors: ${l.errors[0]}` : ''}`);
  if (same) console.log(r.sent.join('\n'));
  else console.log(`--- React\n${r.sent.join('\n')}\n--- Leptos\n${l.sent.join('\n')}`);
}
await reset();
clearInterval(agent);
await browser.close();
next.close();
console.log(`\n${differing} scenario(s) differ`);
process.exit(0);
