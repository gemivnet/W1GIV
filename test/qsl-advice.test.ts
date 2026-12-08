// QSL Cards and the callsign lookup: manager routes, stations without paper cards, LoTW/eQSL alternatives and the
// envelope address with the attention line. A fake QRZ answers; invented calls and addresses only.
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { adviseCard, cardAdvice, labels, queueCard, queueCardAdvised, suggestions } from '../src/features/qsl.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const add = (log: Log, call: string, date: string, extra: Record<string, string> = {}) =>
  log.addQso({ CALL: call, QSO_DATE: date, TIME_ON: '120000', BAND: '20M', MODE: 'CW', FREQ: '14.025', RST_SENT: '599', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52wa', ...extra }, 'test')!.id;

const LOGIN = `<?xml version="1.0" ?><QRZDatabase version="1.34"><Session><Key>k3y</Key></Session></QRZDatabase>`;
const NOTFOUND = (c: string) => `<?xml version="1.0" ?><QRZDatabase version="1.34"><Session><Error>Not found: ${c}</Error><Key>k3y</Key></Session></QRZDatabase>`;
const rec = (fields: Record<string, string>) => `<?xml version="1.0" ?><QRZDatabase version="1.34"><Callsign>${Object.entries(fields).map(([k, v]) => `<${k}>${v}</${k}>`).join('')}</Callsign><Session><Key>k3y</Key></Session></QRZDatabase>`;

/** Invented QRZ records: a DX station with a manager, a manager with an attn line, one without paper cards, one plain. */
const BOOK: Record<string, Record<string, string>> = {
  VP2EZZ: { call: 'VP2EZZ', name: 'Island Op', addr1: 'PO Box 1', addr2: 'The Valley', country: 'Anguilla', qslmgr: 'K9MGR', lotw: '1', eqsl: '0', mqsl: '1' },
  K9MGR: { call: 'K9MGR', fname: 'Manny', name: 'Ager', attn: 'Attn: QSL Desk', addr1: '9 Manager Ln', addr2: 'Sampletown', state: 'IN', zip: '00009', country: 'United States', mqsl: '1' },
  JA1NOP: { call: 'JA1NOP', name: 'No Paper', addr1: '1-1 Example', addr2: 'Tokyo', country: 'Japan', lotw: '1', eqsl: 'Y', mqsl: '0', qslmgr: 'NONE' },
  K1ZZB: { call: 'K1ZZB', fname: 'Pat', name: 'Plain', attn: 'c/o Example Club', addr1: '1 Elm St', addr2: 'Exampleville', state: 'CT', zip: '00001', country: 'United States', mqsl: 'Y' },
};
const qrzFetch = (async (u: string) => {
  const url = new URL(u);
  if (url.hostname !== 'xmldata.qrz.com') throw new Error(`unexpected fetch ${u}`);
  if (url.searchParams.has('username')) return new Response(LOGIN);
  const c = url.searchParams.get('callsign')!;
  return new Response(BOOK[c] ? rec(BOOK[c]!) : NOTFOUND(c));
}) as typeof fetch;
const opts = { fetch: qrzFetch, licensesDir: '', callook: false, qrz: { user: 'n0call', pass: 'x' } };

test('qsl advice: a manager sets the route and the envelope goes to the manager, attn line on top', async () => {
  const log = fresh();
  const a = await adviseCard(log, 'VP2EZZ', 12, '', opts);
  assert.equal(a.manager, 'K9MGR');
  assert.equal(a.managerFrom, 'qrz');
  assert.equal(a.route, 'manager');
  assert.equal(a.direct, true);
  assert.deepEqual(a.alternatives, ['LoTW']);
  assert.deepEqual(a.address, { to: 'K9MGR', from: 'qrz', lines: ['Attn: QSL Desk', 'Manny Ager', '9 Manager Ln', 'Sampletown, IN 00009'] });
  assert.ok(a.notes.includes('QSL via K9MGR'));
  assert.ok(a.notes.includes('Confirms on LoTW, an alternative to a card'));
  // The log's QSL_VIA wins over the lookup.
  const b = await adviseCard(log, 'VP2EZZ', 12, 'w9log', opts);
  assert.deepEqual([b.manager, b.managerFrom], ['W9LOG', 'log']);
});

test('qsl advice: mqsl 0 means no paper cards, never direct; eQSL and LoTW flagged', async () => {
  const log = fresh();
  const a = await adviseCard(log, 'JA1NOP', 339, '', opts);
  assert.equal(a.paper, false);
  assert.equal(a.direct, false);
  assert.notEqual(a.route, 'direct');
  assert.equal(a.manager, null, 'NONE is no manager');
  assert.deepEqual(a.alternatives, ['LoTW', 'eQSL']);
  assert.equal(a.notes[0], 'Does not return paper cards');
  // A plain US station: direct, attn line first, no country line.
  const k = await adviseCard(log, 'K1ZZB', 291, '', opts);
  assert.deepEqual([k.route, k.direct, k.paper], ['direct', true, true]);
  assert.deepEqual(k.address!.lines, ['c/o Example Club', 'Pat Plain', '1 Elm St', 'Exampleville, CT 00001']);
  // Nothing known: the log's rules alone.
  const u = await adviseCard(log, 'K1UNK', 291, '', opts);
  assert.deepEqual([u.route, u.paper, u.address, u.alternatives], ['direct', null, null, []]);
});

test('qsl suggestions: manager route, no direct card for a station without paper, alternatives carried', async () => {
  const log = fresh();
  add(log, 'VP2EZZ', '20250301');
  add(log, 'JA1NOP', '20250302');
  const s = await suggestions(log, 30, opts);
  const vp = s.find((x) => x.call === 'VP2EZZ')!, ja = s.find((x) => x.call === 'JA1NOP')!;
  assert.deepEqual([vp.route, vp.via], ['manager', 'K9MGR']);
  assert.notEqual(ja.route, 'direct');
  assert.equal(ja.advice.direct, false);
  assert.deepEqual(ja.advice.alternatives, ['LoTW', 'eQSL']);
});

test('qsl queue: the route and via come from the lookup when the caller leaves them out', async () => {
  const log = fresh();
  const vp = add(log, 'VP2EZZ', '20250301');
  const ja = add(log, 'JA1NOP', '20250302');
  const us = add(log, 'K1ZZB', '20250303');
  const c1 = await queueCardAdvised(log, { qsoId: vp }, opts);
  assert.deepEqual([c1.route, c1.via], ['manager', 'K9MGR']);
  const c2 = await queueCardAdvised(log, { qsoId: ja }, opts);
  assert.equal(c2.route, 'bureau');
  const c3 = await queueCardAdvised(log, { qsoId: us, route: 'bureau', via: '' }, opts);
  assert.equal(c3.route, 'bureau', 'what the caller chose stays');
  const again = await queueCardAdvised(log, { qsoId: vp, reason: 'New entity' }, opts);
  assert.deepEqual([again.id, again.route, again.reason], [c1.id, 'manager', 'New entity']);
  const adv = await cardAdvice(log, c2.id, opts);
  assert.equal(adv.notes[0], 'Does not return paper cards');
  // The card's address is the one its label prints: the manager's on a manager card, else the station's.
  assert.equal((await cardAdvice(log, c1.id, opts)).address!.to, 'K9MGR');
  const direct = queueCard(log, { qsoId: add(log, 'VP2EZZ', '20250310'), route: 'direct', via: '' });
  const d = await cardAdvice(log, direct.id, opts);
  assert.equal(d.manager, 'K9MGR', 'the lookup still names the manager');
  assert.deepEqual([d.address!.to, d.address!.lines[0]], ['VP2EZZ', 'Island Op']);
});

test('qsl labels: the address label uses the manager, the attention line on top and the QRZ address', async () => {
  const log = fresh();
  const vp = queueCard(log, { qsoId: add(log, 'VP2EZZ', '20250301'), via: 'K9MGR', route: 'manager' });
  const us = queueCard(log, { qsoId: add(log, 'K1ZZB', '20250302') });
  const html = await labels(log, 'N0CALL', [vp.id, us.id], 'address', opts);
  assert.match(html, /<b>K9MGR<\/b><br>Attn: QSL Desk<br>Manny Ager<br>9 Manager Ln<br>Sampletown, IN 00009/);
  assert.match(html, /<b>K1ZZB<\/b><br>c\/o Example Club<br>Pat Plain<br>1 Elm St<br>Exampleville, CT 00001/);
  const none = queueCard(log, { qsoId: add(log, 'K1UNK', '20250303') });
  assert.match(await labels(log, 'N0CALL', [none.id], 'address', opts), /No address in the lookup/);
});
