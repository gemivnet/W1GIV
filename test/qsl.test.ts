// Paper QSL cards: queue, mail, receive, scans, suggestions, labels. Invented calls only.
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { addScan, labels, listCards, markSent, matchScan, queueCard, receiveCard, suggestions, summary, unmatchedScans, updateCard } from '../src/features/qsl.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const add = (log: Log, call: string, date: string, extra: Record<string, string> = {}) =>
  log.addQso({ CALL: call, QSO_DATE: date, TIME_ON: '120000', BAND: '20M', MODE: 'CW', FREQ: '14.025', RST_SENT: '599', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...extra }, 'test')!.id;

test('qsl: queue, mail with postage by destination, receive, tabs and totals', () => {
  const log = fresh();
  const dx = add(log, 'JA1ZZZ', '20250301');
  const us = add(log, 'K1ZZZ', '20250302');
  const bu = add(log, 'DL1ZZZ', '20250303');
  const a = queueCard(log, { qsoId: dx, route: 'direct', reason: 'New entity' });
  const b = queueCard(log, { qsoId: us });
  const c = queueCard(log, { qsoId: bu });
  assert.equal(b.route, 'direct'); // a US call goes direct by default
  assert.equal(c.route, 'bureau');
  assert.equal(a.entity, 'Japan');
  assert.equal(listCards(log, 'send').length, 3);
  const r = markSent(log, [a.id, b.id, c.id], '2025-03-10');
  assert.equal(r.postageCents, 170 + 78 + 0);
  assert.equal(listCards(log, 'send').length, 0);
  assert.equal(listCards(log, 'await').length, 3);
  updateCard(log, a.id, { rcvd: { at: '2025-05-01' } });
  assert.equal(listCards(log, 'recv')[0]!.qso.call, 'JA1ZZZ');
  const s = summary(log);
  assert.equal(s.awaiting, 2);
  assert.equal(s.received, 1);
  assert.equal(s.postageAll, 248);
  // undo the mailing
  updateCard(log, b.id, { sent: false });
  assert.equal(listCards(log, 'send')[0]!.qso.call, 'K1ZZZ');
});

test('qsl: a card that arrives first queues a reply; skip clears it', () => {
  const log = fresh();
  const q = add(log, 'G0ZZZ', '20250401');
  const c = receiveCard(log, q, { route: 'bureau' });
  assert.ok(c.rcvdAt);
  assert.ok(c.queuedAt);
  assert.equal(c.reason, 'Reply to their card');
  assert.equal(listCards(log, 'send').length, 1);
  updateCard(log, c.id, { skip: true });
  assert.equal(listCards(log, 'send').length, 0);
});

test('qsl: suggestions are entities neither LoTW nor a card confirmed', async () => {
  const log = fresh();
  add(log, 'JA1ZZZ', '20250301');
  add(log, 'JA2ZZZ', '20250305');
  const dl = add(log, 'DL1ZZZ', '20250303');
  const g = add(log, 'G0ZZZ', '20250304');
  log.setLotw(dl, { qsl: true });
  receiveCard(log, g);
  const s = await suggestions(log, 30, { licensesDir: '', callook: false, qrz: null });
  assert.deepEqual(s.map((x) => x.call), ['JA2ZZZ']); // newest JA, Germany on LoTW, England by card
  assert.equal(s[0]!.qsos, 2);
  assert.equal(s[0]!.reason, 'Japan not confirmed');
});

test('qsl: scans are stored, matched to a QSO and mark the card received', () => {
  const log = fresh();
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-qsl-'));
  try {
    const q = add(log, 'EA8ZZZ', '20250601');
    const png = 'data:image/png;base64,' + Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.alloc(292, 7)]).toString('base64');
    const sc = addScan(log, dir, { image: png, call: 'ea8zzz' });
    assert.equal(sc.candidates[0]!.qsoId, q);
    assert.throws(() => addScan(log, dir, { image: 'data:text/html;base64,AAAA' }), /data URL/);
    assert.equal(unmatchedScans(log).length, 1);
    const card = matchScan(log, sc.id, { qsoId: q });
    assert.ok(card.rcvdAt);
    assert.deepEqual(card.scans, [sc.id]);
    assert.equal(unmatchedScans(log).length, 0);
    assert.equal(readFileSync(join(dir, 'qsl-scans', `${sc.id}.png`)).length, 300);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('qsl: QSO labels carry the contact, manager cards say via', async () => {
  const log = fresh();
  const q = add(log, 'VP2ZZZ', '20250701', { QSL_VIA: 'K9ZZZ' });
  const c = queueCard(log, { qsoId: q });
  assert.equal(c.route, 'manager');
  const html = await labels(log, 'N0CALL', [c.id], 'qso');
  assert.match(html, /To: VP2ZZZ via K9ZZZ/);
  assert.match(html, /2025-07-01 12:00 UTC · 14\.025 MHz · CW · RST 599/);
  assert.match(html, /PSE QSL/);
});
