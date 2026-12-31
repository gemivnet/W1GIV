// The paper card manager in a browser, the whole way through, at phone and desktop width: suggest, queue, copy sheet,
// mailed, their card arrives with scans, a mark, its undo. A card is looked for in its stage after every step. It starts its own two servers on a seeded invented station
// (loopback only, every outside feed off) and takes a screenshot of each screen, light and dark.
//
//   (cd rust/crates/web && trunk build --dist <dist>) && (cd rust && cargo build -p w1giv-server)
//   W1GIV_SERVER_BIN=<target>/debug/w1giv-server node rust/crates/web/tests/qsl-flow.mjs --dist <dist> [--out <dir>]
//   One size or theme only, to run several beside each other (each its own --ts-port): --only "390 dark"
import { spawn } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { chromium } from 'playwright';

const root = new URL('../../../../', import.meta.url).pathname;
const args = process.argv.slice(2);
const opt = (k, d) => (args.includes(k) ? args[args.indexOf(k) + 1] : d);
const DIST = resolve(opt('--dist', join(root, 'rust/crates/web/dist')));
const OUT = resolve(opt('--out', join(tmpdir(), 'w1giv-qsl-shots')));
const BIN = process.env.W1GIV_SERVER_BIN ?? join(root, 'rust/target/debug/w1giv-server');
const TS_PORT = Number(opt('--ts-port', 18611));
const PORT = TS_PORT + 1;
const NOW = '2025-06-14T18:30:00Z';
mkdirSync(OUT, { recursive: true });

const children = [];
const stopAll = () => { for (const c of children.splice(0)) c.kill('SIGTERM'); };
process.on('exit', stopAll);

async function servers() {
  stopAll();
  await new Promise((r) => setTimeout(r, 500));
  const work = mkdtempSync(join(tmpdir(), 'w1giv-qsl-flow-'));
  const app = join(work, 'app');
  mkdirSync(join(app, 'web'), { recursive: true });
  symlinkSync(DIST, join(app, 'web/next'));
  copyFileSync(join(root, 'package.json'), join(app, 'package.json'));
  const ts = spawn(join(root, 'node_modules/.bin/tsx'), ['rust/crates/web/tests/seeded-server.ts', String(TS_PORT)], { cwd: root, env: { ...process.env, TMPDIR: work }, stdio: ['ignore', 'pipe', 'inherit'] });
  children.push(ts);
  await new Promise((ok, no) => {
    let out = '';
    ts.stdout.on('data', (d) => { out += d; if (/^READY/m.test(out)) ok(); });
    ts.on('exit', (c) => no(new Error(`the seeded server ended with ${c}`)));
  });
  const data = join(work, readdirSync(work).find((n) => n.startsWith('w1giv-shots-')));
  seed(join(data, 'w1giv.sqlite'));
  const rs = spawn(BIN, [], {
    stdio: ['ignore', 'ignore', 'ignore'],
    env: {
      PATH: process.env.PATH, HOST: '127.0.0.1', PORT: String(PORT), W1GIV_TS_URL: `http://127.0.0.1:${TS_PORT}`, W1GIV_DATA: data,
      W1GIV_DB: join(data, 'w1giv.sqlite'), W1GIV_STATIONS: join(root, 'test/fixtures/stations.yaml'), W1GIV_APP_ROOT: app, W1GIV_FAKE_NOW: NOW,
      TZ: 'America/Denver', W1GIV_DXCLUSTER: 'off', W1GIV_RBN: '0', W1GIV_POTA: '0', W1GIV_CALLOOK: 'off', W1GIV_CTY_URL: 'off',
      W1GIV_WSJTX_PORT: 'off', W1GIV_PSK_MQTT: 'off', W1GIV_PSK_URL: 'http://127.0.0.1:9', W1GIV_SOLAR_URL: 'http://127.0.0.1:9',
      SATS_TLE_URL: 'http://127.0.0.1:9', SATS_TX_URL: 'off', LOTW_BASE_URL: 'http://127.0.0.1:9', W1GIV_QRZ_XML_URL: 'http://127.0.0.1:9',
      W1GIV_QSL_FETCH: 'off', W1GIV_LOTW_USERS: 'off',
    },
  });
  children.push(rs);
  for (let i = 0; i < 100; i++) {
    const r = await fetch(`http://127.0.0.1:${PORT}/api/qsl/desk/overview`).catch(() => null);
    if (r?.ok) return work;
    await new Promise((r2) => setTimeout(r2, 200));
  }
  throw new Error('the server did not answer');
}

// Invented lookups for the demo calls, so there is something to judge.
function seed(path) {
  const db = new DatabaseSync(path);
  db.exec('PRAGMA busy_timeout = 10000');
  const rows = db.prepare("SELECT call, fields FROM qsos WHERE station = 'home' ORDER BY ts DESC").all();
  const names = ['Ann Example', 'Bo Sample', 'Cy Placeholder', 'Di Invented', 'Ed Testcase', 'Fay Madeup', 'Gus Fiction', 'Hal Nobody', 'Ida Pretend', 'Jo Specimen'];
  const says = ['DIRECT, LOTW', 'QSL DIRECT OR BURO', 'YES PAPER OR EQSL', '', 'VIA LOTW ONLY NO CARDS PLEASE', 'VIA BURO', 'DIRECT WITH SASE', 'LOTW, DIRECT', 'QRZ, LOTW, EQSL', '', 'DIRECT OK', 'K1ABC MANAGER'];
  const put = db.prepare("INSERT OR REPLACE INTO lookup_cache VALUES (?, ?, '2025-06-10T00:00:00.000Z', 1, ?)");
  const seen = new Set();
  let i = 0;
  for (const { call, fields } of rows) {
    if (seen.has(call)) continue;
    seen.add(call);
    if (++i > 110) continue;
    const f = JSON.parse(fields);
    const address = { name: names[i % 10], street: `${100 + i} Invented Road`, city: f.STATE ? 'Springfield' : 'Sampletown', state: f.STATE ?? '', zip: f.STATE ? '00000' : '1000', country: f.DXCC === '291' ? 'United States' : String(f.COUNTRY ?? '') };
    if (i % 13 === 5) delete address.street;
    put.run(call, 'qrz', JSON.stringify({ fields: address, raw: { qslmgr: says[i % says.length] }, notes: [] }));
    if (i === 1) put.run(call, 'callook', JSON.stringify({ fields: { state: 'ZZ', zip: '99999', licenseStatus: 'Active' }, raw: {}, notes: [] }));
  }
  // the demo log's own few cards would sit ahead of the ones this flow queues
  db.exec('DELETE FROM qsl_scans; DELETE FROM qsl_cards');
  db.exec('PRAGMA user_version = 7');
  db.close();
}

const problems = [];
const check = (ok, what) => { if (!ok) { problems.push(what); console.log('FAIL', what); } };

const browser = await chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {});
for (const [width, height] of [[1440, 1000], [820, 1180], [390, 844]]) {
  for (const theme of ['light', 'dark']) {
    if (opt('--only', `${width} ${theme}`) !== `${width} ${theme}`) continue;
    const work = await servers();
    // the buttons stand beside the card from 1150 px, under it below that
    const beside = width >= 1150;
    const context = await browser.newContext({ viewport: { width, height }, colorScheme: theme, hasTouch: !beside, reducedMotion: 'reduce' });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    // the text file the flow adds on purpose is refused
    page.on('response', (r) => { if (r.status() >= 400 && !r.url().includes('name=notes.txt')) errors.push(`${r.status()} ${r.url()}`); });
    page.on('console', (m) => { if (m.type() === 'error' && !m.text().includes('status of 422')) errors.push(m.text()); });
    const base = `http://127.0.0.1:${PORT}/next`;
    const at = `${width} ${theme}`;
    const shot = async (name, full = true) => {
      await page.waitForTimeout(350);
      const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      check(over <= 0, `${at} ${name}: the page scrolls sideways by ${over} px`);
      await page.screenshot({ path: join(OUT, `${name}-${width}-${theme}.png`), fullPage: full });
    };
    const go = async (path, wait) => {
      await page.goto(base + path);
      await page.getByText(wait).first().waitFor({ timeout: 90000 }).catch(async (e) => { await page.screenshot({ path: join(OUT, 'failed.png') }); console.log(errors.join('\n')); throw e; });
    };
    const stages = page.getByRole('navigation', { name: 'Stages of a card' });
    const tab = async (name) => (/^(QSOs|To write|To mail|Waiting|Received)$/.test(name) ? stages : page.getByRole('navigation', { name: 'More about cards' })).getByRole('link', { name: new RegExp(`^${name}`) }).click();
    // the numbers beside the stages, each the length of its list
    const counts = async (want) => {
      const read = () => stages.locator('a').evaluateAll((l) => l.slice(1).map((a) => Number(a.querySelector('.qsl-n')?.textContent)).join(' '));
      for (let i = 0; i < 50 && (await read()) !== want; i++) await page.waitForTimeout(100);
      check((await read()) === want, `${at}: the stages count ${await read()}, not ${want}`);
    };

    page.setDefaultTimeout(15000);
    process.removeAllListeners('uncaughtException');
    process.once('uncaughtException', async (e) => { await page.screenshot({ path: join(OUT, 'failed.png'), fullPage: true }).catch(() => {}); console.log(errors.join('\n'), e.message); process.exit(1); });

    // suggest and queue
    await go('/qsl', 'Others who reply direct');
    await counts('0 0 0 0');
    await shot('send', false);
    const row = page.locator('.qsl-row').filter({ has: page.locator('.qsl-call') }).first();
    const rowCall = await row.locator('.qsl-call').innerText();
    const qrz = row.getByRole('link', { name: `${rowCall} on QRZ` });
    check((await qrz.count()) === 1 && (await qrz.getAttribute('target')) === '_blank' && /^https:\/\/www\.qrz\.com\/db\/\w+$/.test(await qrz.getAttribute('href')), `${at}: no link to QRZ beside ${rowCall}`);
    const first = page.getByRole('region', { name: 'New state' }).locator('.qsl-row');
    const calls = [await first.nth(0).locator('.qsl-call').innerText(), await first.nth(1).locator('.qsl-call').innerText()];
    await page.getByRole('checkbox', { name: `Select ${calls[0]}` }).check();
    await page.getByRole('checkbox', { name: `Select ${calls[1]}` }).check();
    await page.getByRole('button', { name: 'Add 2 to write list' }).click();
    await page.getByText('2 cards added under To write.').waitFor();
    await page.getByRole('checkbox', { name: `Select ${calls[0]}` }).waitFor({ state: 'detached', timeout: 5000 }).catch(() => check(false, `${at}: a queued station is still suggested`));

    // under To write and nowhere else, and the counts say so
    await counts('2 0 0 0');
    await tab('To write');
    const rows_ = page.locator('.qsl-row');
    check((await rows_.count()) === 2, `${at}: To write shows ${await rows_.count()} cards`);
    await shot('to-write');
    await tab('To mail');
    await page.getByText('No written card waits for the mail', { exact: false }).waitFor();
    check(!(await rows_.count()), `${at}: a card to write shows under To mail`);
    // everything else under More: taken off and put back, the first place, the manager with words typed in one go
    await tab('To write');
    const later = page.locator('.qsl-row').nth(1);
    const second = await later.locator('.qsl-call').innerText();
    await later.getByRole('button', { name: `More for ${second}` }).click();
    await shot('more', false);
    await later.getByLabel('Send it').selectOption('manager');
    await later.getByRole('textbox', { name: 'QSL manager' }).fill('n0call');
    await later.getByLabel('Note').fill('A note');
    await later.getByRole('button', { name: 'Save', exact: true }).click();
    await page.getByText('via N0CALL').waitFor();
    check(await page.getByText('A note').isVisible(), `${at}: the note typed with the manager is lost`);
    const mine = page.locator('.qsl-row').filter({ has: page.locator('.qsl-call', { hasText: second }) });
    await mine.getByRole('button', { name: `More for ${second}` }).click();
    await mine.getByLabel('Send it').selectOption('direct');
    await mine.getByRole('button', { name: 'Save', exact: true }).click();
    await page.getByText('via N0CALL').waitFor({ state: 'detached' });
    await mine.getByRole('button', { name: `More for ${second}` }).click();
    await mine.getByRole('button', { name: 'Take off the list' }).click();
    await counts('1 0 0 0');
    check((await page.evaluate(() => document.activeElement.className)).includes('qsl-call'), `${at}: the focus is lost with the row that left`);
    await page.getByRole('button', { name: 'Undo' }).last().click();
    await counts('2 0 0 0');
    check(await page.getByText('A note').isVisible(), `${at}: a card put back lost its note`);
    // the search finds a card in its stage
    await page.getByLabel('Find a card').fill(second.toLowerCase());
    await page.getByRole('region', { name: 'Found' }).locator('.qsl-row').getByText('To write', { exact: true }).waitFor();
    await shot('found', false);
    await page.getByLabel('Find a card').fill('');

    // the copy sheet
    await page.getByRole('link', { name: 'Write all 2' }).click();
    await page.getByText('1 of 2').waitFor();
    const sheet = page.locator('.qsl-sheet .qsl-card');
    // untouched: DIRECT, LoTW only while a contact on the card is not confirmed there, BURO not
    const boxed = async (name) => (await sheet.getByRole('checkbox', { name }).getAttribute('aria-checked')) === 'true';
    const top = await sheet.locator('.qsl-box-to_radio .qsl-value').innerText();
    const db = new DatabaseSync(join(work, readdirSync(work).find((n) => n.startsWith('w1giv-shots-')), 'w1giv.sqlite'), { readOnly: true });
    const unconfirmed = db.prepare('SELECT COUNT(*) AS n FROM qsos q WHERE q.lotw_qsl IS NOT 1 AND (q.id IN (SELECT qso_id FROM qsl_cards WHERE queued_at IS NOT NULL) OR q.id IN (SELECT qso_id FROM qsl_card_qsos)) AND q.call = ?').get(top).n;
    db.close();
    check(await boxed('DIRECT'), `${at}: DIRECT is not ticked`);
    check(!(await boxed('BURO')), `${at}: BURO ticked itself`);
    check((await boxed('LoTW')) === unconfirmed > 0, `${at}: LoTW ticked is ${await boxed('LoTW')} with ${unconfirmed} unconfirmed contacts on the card`);
    console.log('sheet', top, 'unconfirmed on LoTW:', unconfirmed);
    await shot('write');
    // the whole address is on the first screen and nothing lies over it
    // a date is never broken over two lines, and no cell cuts its text
    const broken = await sheet.locator('.qsl-contacts td').evaluateAll((cells) => cells.filter((td) => {
      if (!td.textContent) return false;
      const r = document.createRange();
      r.selectNodeContents(td);
      const lines = new Set([...r.getClientRects()].map((x) => Math.round(x.top))).size;
      return td.scrollWidth > td.clientWidth || (lines > 1 && /qsl-col-(date|utc)/.test(td.className));
    }).map((td) => td.textContent));
    check(!broken.length, `${at}: cells broken or cut: ${broken.join(', ')}`);
    if (beside) {
      const clear = await page.evaluate(() => {
        const a = document.querySelector('.qsl-sheet .qsl-to').getBoundingClientRect();
        const b = document.querySelector('.qsl-turn').getBoundingClientRect();
        return { bottom: a.bottom, height: innerHeight, over: a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom };
      });
      check(!clear.over && clear.bottom <= clear.height, `${at}: the address is cut: ${JSON.stringify(clear)}`);
    } else {
      await page.locator('.qsl-sheet details.qsl-adjust').scrollIntoViewIfNeeded();
      await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
      const clear = await page.evaluate(() => document.querySelector('.qsl-sheet .qsl-to').getBoundingClientRect().bottom <= document.querySelector('.qsl-turn').getBoundingClientRect().top + 1);
      check(clear, `${at}: the buttons lie over the address at the end of the page`);
      await shot('write-end', false);
    }
    await sheet.locator('button.qsl-box').first().click();
    check((await sheet.locator('button.qsl-box').first().getAttribute('aria-pressed')) === 'true', `${at}: a box is not ticked off`);
    check((await sheet.locator('.qsl-contacts tbody tr').count()) === 3, `${at}: the card does not show three contact rows`);
    check((await sheet.locator('.qsl-contacts th').allInnerTexts()).join('|').toUpperCase() === '1 DATE|2 UTC|3 BAND / MHZ|4 MODE|5 UR RST', `${at}: the contact columns`);
    check((await sheet.locator('.qsl-to div').first().innerText()).startsWith('ATTN '), `${at}: no attention line`);
    const buro = sheet.getByRole('checkbox', { name: 'BURO' });
    check((await sheet.getByRole('checkbox', { name: 'DIRECT' }).getAttribute('aria-checked')) === 'true' && (await buro.getAttribute('aria-checked')) === 'false', `${at}: the QSL VIA boxes`);
    await buro.click();
    await sheet.getByRole('checkbox', { name: 'BURO', checked: true }).waitFor().catch(() => check(false, `${at}: BURO was not kept`));
    check((await page.evaluate(() => document.activeElement.id)) === 'via-buro', `${at}: the focus left the box that was ticked`);
    await page.evaluate(() => { window.print = () => { window.printed = true; }; });
    await page.getByRole('button', { name: 'Print all' }).click();
    await page.waitForFunction(() => window.printed && document.querySelectorAll('.qsl-print article').length === 2);
    await page.emulateMedia({ media: 'print' });
    await page.screenshot({ path: join(OUT, `print-${width}-${theme}.png`), fullPage: true });
    await page.emulateMedia({ media: null });
    await page.evaluate(() => window.dispatchEvent(new Event('afterprint')));
    await page.locator('.qsl-print').waitFor({ state: 'detached' });
    await page.getByRole('button', { name: 'Skip' }).click();
    await page.getByText('2 of 2').waitFor();
    await page.getByRole('button', { name: 'Back' }).click();
    await page.getByText('1 of 2').waitFor();
    // arrows turn the page and mark nothing; Enter is the button, and two presses at once are one card
    await page.keyboard.press('ArrowRight');
    await page.getByText('2 of 2').waitFor();
    await page.keyboard.press('ArrowLeft');
    await page.getByText('1 of 2').waitFor();
    const isWritten = () => page.evaluate(async () => (await (await fetch('/api/qsl/desk/overview')).json()).written);
    check((await isWritten()) === 0, `${at}: an arrow marked a card written`);
    await page.waitForFunction(() => document.activeElement.id === 'qsl-written');
    await page.keyboard.press('Enter');
    await page.keyboard.press('Enter');
    await page.getByText('2 of 2').waitFor();
    await page.waitForTimeout(300);
    check((await isWritten()) === 1, `${at}: Enter twice marked ${await isWritten()} cards`);
    // back to the written one: it says so, and can be taken back
    await page.keyboard.press('ArrowLeft');
    await page.getByRole('button', { name: 'Not written' }).click();
    await page.getByRole('button', { name: 'Written, next' }).click();
    await page.getByText('2 of 2').waitFor();
    // a reload opens the same card
    const kept = page.url();
    check(/[?&]at=\d+/.test(kept), `${at}: the address does not name the card: ${kept}`);
    // a change to this card reads the cards again: it stays this card, the written one still counted
    const who = await sheet.locator('.qsl-box-to_radio .qsl-value').innerText();
    const rows = sheet.locator('.qsl-contacts tbody tr');
    await rows.first().click();
    check(await rows.first().evaluate((e) => e.classList.contains('done')), `${at}: a row is not ticked off`);
    await page.getByText('Change contacts or remark').click();
    await page.getByLabel('Or your own words').fill('Fine signal');
    const shownDate = await sheet.locator('.qsl-col-utc').first().innerText();
    check((await page.locator('.qsl-adjust label.ss-check').first().innerText()).includes(`${shownDate.slice(0, 2)}:${shownDate.slice(2)}`), `${at}: the choices under the card are another card's`);
    // Enter in the box saves the words; a second one must not reach the button
    await page.getByLabel('Or your own words').press('Enter');
    await page.waitForTimeout(250);
    await page.keyboard.press('Enter');
    check((await isWritten()) === 1, `${at}: Enter in the remark marked the card written`);
    await sheet.getByText('Fine signal').waitFor({ timeout: 5000 }).catch(() => check(false, `${at}: the remark is not on the card`));
    check((await sheet.locator('.qsl-box-to_radio .qsl-value').innerText()) === who && (await page.getByText('2 of 2').isVisible()), `${at}: the sheet moved to another card after an edit`);
    check(await rows.first().evaluate((e) => e.classList.contains('done')), `${at}: the tick was lost over a remark`);
    // another contact comes onto the card: the rows are other contacts now, so none stays ticked
    await page.evaluate(async (call) => {
      await fetch('/api/qsos', { method: 'POST', headers: { 'content-type': 'application/json', 'x-w1giv': '1' },
        body: JSON.stringify({ call, qso_date: '20250601', time_on: '1200', band: '15M', mode: 'CW', station_callsign: 'N0CALL' }) });
    }, who);
    const adjust = page.locator('details.qsl-adjust');
    const unfold = async () => { if (!(await adjust.evaluate((d) => d.open))) await page.getByText('Change contacts or remark').click(); };
    await unfold();
    await page.getByLabel('Or your own words').fill('Fine signal again');
    await page.getByLabel('Or your own words').press('Tab');
    await sheet.getByText('Fine signal again').waitFor({ timeout: 5000 }).catch(() => {});
    await unfold();
    // a finger drawn across the remark box turns no page
    await page.evaluate(() => { const b = document.querySelector('.qsl-adjust input[maxlength]'); const o = (x) => ({ bubbles: true, pointerType: 'touch', clientX: x, clientY: 300 }); b.dispatchEvent(new PointerEvent('pointerdown', o(300))); b.dispatchEvent(new PointerEvent('pointerup', o(20))); });
    check((await page.getByText('2 of 2').isVisible()) && (await isWritten()) === 1, `${at}: a swipe in the remark box turned the page`);
    const boxes = adjust.locator('fieldset input[type=checkbox]');
    const before = await boxes.evaluateAll((b) => b.filter((x) => x.checked).length);
    const free = boxes.and(page.locator(':not(:checked)'));
    if (before < 3 && await free.count()) {
      await free.first().check();
      await adjust.getByRole('button', { name: 'Use these' }).click();
      await page.waitForFunction((n) => [...document.querySelectorAll('.qsl-sheet .qsl-contacts tbody tr td.qsl-col-date')].filter((td) => td.textContent).length > n, before, { timeout: 5000 })
        .catch(() => check(false, `${at}: the new contact is not on the card`));
      check(!(await sheet.locator('.qsl-contacts tbody tr.done').count()), `${at}: a tick followed its row to another contact`);
    } else check(false, `${at}: no other contact to put on the card`);
    await page.getByRole('button', { name: 'Written, next' }).click();
    await page.getByText('All 2 cards are written').waitFor();

    // mailed: all are ticked, a failure keeps the choice, and an undo brings them back
    await page.locator('.qsl-end').getByRole('link', { name: 'To mail' }).click();
    await counts('0 2 0 0');
    const mail = page.getByRole('group', { name: 'Mail the ticked cards' });
    await page.getByRole('checkbox', { name: `Mail ${second}` }).uncheck();
    await mail.getByLabel('Stamp').selectOption('intl');
    await page.route('**/api/qsl/desk/mail', (r) => r.abort());
    await mail.getByRole('button', { name: 'Mark 1 mailed' }).click();
    await page.getByText('Could not reach', { exact: false }).waitFor();
    check((await mail.getByRole('button', { name: 'Mark 1 mailed' }).isVisible()) && (await mail.getByLabel('Stamp').inputValue()) === 'intl', `${at}: a mailing that failed lost the choice`);
    await page.unroute('**/api/qsl/desk/mail');
    while (errors.length && /ERR_FAILED/.test(errors.at(-1))) errors.pop();
    await mail.getByLabel('Stamp').selectOption('auto');
    await page.getByRole('checkbox', { name: `Mail ${second}` }).check();
    await shot('to-mail');
    await mail.getByRole('button', { name: 'Mark 2 mailed' }).click();
    await page.getByText('2 cards marked mailed, $1.30 postage.', { exact: false }).waitFor();
    await counts('0 0 2 0');
    await page.getByRole('button', { name: 'Undo' }).last().click();
    await counts('0 2 0 0');
    await mail.getByRole('button', { name: 'Mark 2 mailed' }).click();
    await counts('0 0 2 0');
    await tab('Waiting');
    await page.locator('.qsl-row').first().getByRole('button', { name: 'Their card came' }).waitFor();
    await shot('waiting');

    // a card in the post: the contacts on the card he mailed are offered first
    await page.getByRole('button', { name: 'A card arrived' }).click();
    const came = page.getByRole('dialog', { name: 'A card arrived' });
    await came.getByLabel('Callsign on the card').fill(calls[1]);
    await came.getByRole('button', { name: 'Find' }).click();
    await came.locator('.qsl-row').first().getByText('On the card you mailed').waitFor();
    await shot('arrived', false);
    await came.getByRole('button', { name: 'This one' }).first().click();
    await came.waitFor({ state: 'detached' });
    await counts('0 0 1 1');

    // their card arrives, with scans of both sides
    await tab('Pictures');
    const picture = async (text, hue) => Buffer.from((await page.evaluate(([t, h]) => {
      const c = document.createElement('canvas'); c.width = 900; c.height = 580;
      const x = c.getContext('2d'); x.fillStyle = `hsl(${h} 60% 82%)`; x.fillRect(0, 0, 900, 580);
      x.fillStyle = `hsl(${h} 60% 25%)`; x.font = 'bold 90px sans-serif'; x.fillText(t, 60, 310);
      return c.toDataURL('image/jpeg', 0.9);
    }, [text, hue])).split(',')[1], 'base64');
    const files = [
      { name: `${calls[0]} front.jpg`, mimeType: 'image/jpeg', buffer: await picture(`${calls[0]} front`, 200) },
      { name: `${calls[0]} back.jpg`, mimeType: 'image/jpeg', buffer: await picture('confirming our QSO', 40) },
      { name: 'eQSL card.jpg', mimeType: 'image/jpeg', buffer: await picture('eQSL', 120) },
      { name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('not a picture at all, just words '.repeat(10)) },
    ];
    await page.getByLabel('Card files').setInputFiles(files);
    await page.getByText(/notes\.txt: that is not/).waitFor();
    check(await page.getByText(/front\.jpg: added to .*their card marked received/).count() === 1, `${at}: the front did not mark their card received`);
    await page.locator('.qsl-thumb img').first().waitFor();
    await page.waitForFunction(() => [...document.querySelectorAll('.qsl-thumb img')].every((i) => i.complete && i.naturalWidth > 0));
    await shot('cards');
    await page.getByRole('button', { name: `Open ${calls[0]} Paper, front` }).click();
    const dialog = page.getByRole('dialog', { name: 'Picture' });
    await dialog.getByText('Turn and crop').click();
    await dialog.getByRole('button', { name: 'Turn right' }).click();
    await page.getByText('Saved.').waitFor();
    await page.waitForFunction(() => { const c = document.querySelector('canvas.qsl-big'); return c && c.height > c.width; });
    await shot('picture', false);
    await dialog.getByRole('button', { name: 'Close' }).click();
    await counts('0 0 0 2');
    await tab('Received');
    check((await page.locator('.qsl-row').count()) === 2, `${at}: Received does not show both`);
    await shot('received');

    // check these: a mark, and its undo
    await tab('Stations to check');
    const ask = page.getByRole('region', { name: 'Check these' }).locator('.qsl-row').first();
    await ask.waitFor();
    const doubted = await ask.locator('.qsl-call').innerText();
    await shot('check');
    await ask.getByRole('button', { name: /^Does not direct QSL/ }).click();
    await page.getByRole('dialog').getByRole('button', { name: 'Does not direct QSL' }).click();
    const marks = page.getByRole('region', { name: 'Your marks' });
    await marks.getByRole('button', { name: doubted, exact: true }).waitFor();
    await shot('marks');
    // words typed while the list is read again stay, and nothing breaks
    const why = marks.getByLabel('Reason');
    const lost = [];
    page.on('pageerror', (e) => lost.push(e.message));
    await why.fill('Said so on the air');
    await page.evaluate(() => fetch('/api/qsl/desk/settings', { method: 'PUT', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: '{"stockUs":9}' }));
    await why.press('Tab');
    await marks.getByLabel('Reason').pressSequentially(' twice');
    await page.waitForTimeout(500);
    check(!lost.length && (await marks.isVisible()), `${at}: typing over a reload broke the page: ${lost[0]}`);
    await marks.getByRole('button', { name: /^Clear my mark/ }).click();
    await marks.getByText('No marks yet.').waitFor();

    // one station, the awards, the settings
    await page.getByRole('region', { name: 'Check these' }).getByRole('button', { name: doubted, exact: true }).click();
    await page.getByRole('dialog').getByText('Timeline').waitFor();
    await shot('station', false);
    await page.getByRole('dialog').getByRole('button', { name: 'Close' }).click();
    await tab('Paper awards');
    await page.getByText('of 50', { exact: false }).first().waitFor();
    await page.getByRole('heading', { name: 'Totals and replies' }).waitFor();
    await shot('awards');
    await tab('Settings');
    await page.getByRole('heading', { name: 'My card' }).waitFor();
    await page.getByLabel('US stamps I have').fill('1');
    await page.getByRole('button', { name: 'Save', exact: true }).click();
    await page.getByText('Saved.').last().waitFor();
    await shot('settings');
    await tab('QSOs');
    for (let k = 0; k < 2; k++) {
      const top = await first.nth(0).locator('.qsl-call').innerText();
      await first.nth(0).getByRole('button', { name: 'Add to write list' }).click();
      await page.getByRole('checkbox', { name: `Select ${top}` }).waitFor({ state: 'detached' });
    }
    await page.getByText(/more US postcard stamp/).waitFor();
    await tab('LoTW');
    await page.getByText('Newest confirmation first').waitFor();

    // the mark on a contact's own page
    await go('/qso/577', 'Do they send cards');
    await page.getByRole('button', { name: /^Does direct QSL/ }).waitFor();
    // the page is drawn again as each of its answers comes in
    const asks = page.getByRole('region', { name: 'Does this station send cards' });
    for (let i = 0; i < 5; i++) if (await asks.scrollIntoViewIfNeeded().then(() => true, () => false)) break;
    await shot('qso', false);
    await page.getByRole('button', { name: 'Write card' }).click();
    await page.locator('.qsl-sheet .qsl-card').waitFor().catch(() => check(false, `${at}: Write card on the QSO page opened no sheet`));

    // and in the callsign panel
    await page.goto(base + '/logbook');
    await page.locator('a[aria-haspopup="dialog"]').first().waitFor();
    await page.locator('a[aria-haspopup="dialog"]').first().click();
    const direct = page.getByRole('button', { name: /^Does direct QSL/ });
    for (let i = 0; i < 5; i++) if (await direct.scrollIntoViewIfNeeded().then(() => true, () => false)) break;
    await shot('callpanel', false);
    await page.getByRole('button', { name: 'Write card' }).click();
    await page.locator('.qsl-sheet .qsl-card').waitFor().catch(() => check(false, `${at}: Write card in the callsign panel opened no sheet`));
    await shot('write-from-panel');

    // from the logbook: one contact ticked
    await page.goto(base + '/logbook');
    await page.getByRole('checkbox', { name: /^Select [A-Z0-9]+$/ }).first().check();
    await page.getByRole('button', { name: 'Write card' }).click();
    await page.locator('.qsl-sheet .qsl-card').waitFor().catch(() => check(false, `${at}: Write card in the logbook opened no sheet`));

    check(!errors.length, `${at}: browser errors: ${errors.slice(0, 3).join(' | ')}`);
    console.log('done', at);
    await context.close();
    stopAll();
    rmSync(work, { recursive: true, force: true });
  }
}
await browser.close();
console.log(problems.length ? `${problems.length} problems` : 'all passed', `screenshots in ${OUT}`);
process.exit(problems.length ? 1 : 0);
