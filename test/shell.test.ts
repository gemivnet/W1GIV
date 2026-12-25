// The shell of the web app: the callsign panel (a call inside a row that transmits), search, the status card's words.
import test from 'node:test';
import assert from 'node:assert/strict';
import { callClick, callPanel, closeCall, logbookUrl, looksLikeCall, needsFor, openCall, settle, SETTLE_MS, swallows, swallowsKey, workUrl } from '../web/src/callpanel.ts';
import type { Qso } from '../web/src/api.ts';
import { clublogChip } from '../web/src/api/clublog.ts';
import { hamqthChip } from '../web/src/api/hamqth.ts';
import { qrzChip } from '../web/src/api/qrz.ts';
import { lotw } from '../web/src/format.ts';
import { clublogWords, hamqthWords, lotwWords, qrzWords, staleWords, syncLine, wrlWords, type Feed } from '../web/src/status.ts';
import { loadTune, sameBand, tuneWords } from '../web/src/tunechecks.ts';

/** A click on a call link inside a row, as React delivers it. */
function click(over: Record<string, unknown> = {}) {
  const did = { stopped: false, prevented: false };
  return { did, e: { stopPropagation: () => { did.stopped = true; }, preventDefault: () => { did.prevented = true; }, button: 0, ...over } };
}

test('a click on a call opens the panel and never reaches the row, which on Digital transmits', () => {
  for (const over of [{}, { ctrlKey: true }, { metaKey: true }, { shiftKey: true }, { button: 1 }]) {
    closeCall();
    const { e, did } = click(over);
    callClick(e, { call: 'k9zza', freq: 14.074, mode: 'FT8' });
    assert.equal(did.stopped, true, `the row must not see it: ${JSON.stringify(over)}`);
    const plain = Object.keys(over).length === 0;
    assert.equal(did.prevented, plain, 'ctrl, shift and middle click stay a link to QRZ');
    assert.equal(callPanel.get()?.info.call, plain ? 'K9ZZA' : undefined);
  }
});

const on = (main: boolean, button = '') => ({ closest: (s: string) => (s === '#main' ? (main ? {} : null) : s === 'button' ? (button ? { textContent: button } : null) : null) }) as never;
test('the click after the panel opens or closes does not land on a row that moved; Halt TX always works', () => {
  openCall({ call: 'K9ZZA' });
  assert.equal(swallows(on(true)), true);
  assert.equal(swallows(on(true, 'Call CQ')), true);
  assert.equal(swallows(on(true, 'Halt TX')), false);
  assert.equal(swallows(on(false)), false, 'the panel itself takes clicks');
  assert.equal(swallows(on(true), Date.now() + SETTLE_MS + 5), false);
  closeCall();
  assert.equal(swallows(on(true)), true);
  // Enter held down while search closes must not press the row that gets the focus back
  settle();
  const key = (k: string, target: never, repeat = false) => swallowsKey({ key: k, repeat, target });
  assert.equal(key('Enter', on(true)), true);
  assert.equal(key('Enter', on(true, 'Halt TX')), false);
  assert.equal(key('a', on(true)), false);
  assert.equal(key('Enter', on(false)), false);
  assert.equal(key('Enter', on(true), true), true, 'a held key never presses a row, however long');
});

test('callsign panel: links and what counts as a call', () => {
  assert.equal(workUrl({ call: 'k9zza' }), '/?call=K9ZZA');
  assert.equal(workUrl({ call: 'K9ZZA/P', freq: 14.074, mode: 'ft8' }), '/?call=K9ZZA%2FP&freq=14.074&mode=FT8');
  assert.equal(logbookUrl('K9ZZA/P'), '/logbook?q=K9ZZA%2FP');
  for (const c of ['K9ZZA', 'w1zz', 'VE3/K9ZZA', '2E0ZZA', 'N0CALL']) assert.equal(looksLikeCall(c), true, c);
  for (const c of ['logbook', 'K9', '14074', '', 'spots & prop']) assert.equal(looksLikeCall(c), false, c);
});

test('callsign panel: what a contact would add', () => {
  const a = { dxcc: { entities: [{ dxcc: '291', country: 'United States', confirmed: true, bands: ['20M'] }, { dxcc: '339', country: 'Japan', confirmed: false, bands: ['20M'] }] },
    was: { states: [{ state: 'OH', confirmed: true }, { state: 'TX', confirmed: false }] } };
  const t = (s: Parameters<typeof needsFor>[1]) => needsFor(a, s)?.map((x) => x.text);
  assert.deepEqual(t({ dxcc: 291, entity: 'United States', state: 'OH' }), ['Nothing new for DXCC or WAS']);
  assert.deepEqual(t({ dxcc: 291, entity: 'United States', state: 'TX' }), ['TX worked, not confirmed yet']);
  assert.deepEqual(t({ dxcc: 291, entity: 'United States', state: 'ME' }), ['New state: ME']);
  assert.deepEqual(t({ dxcc: 291, entity: 'United States', state: 'OH', band: '40M' }), ['United States is new on 40m']);
  assert.deepEqual(t({ dxcc: 339, entity: 'Japan' }), ['Japan worked, not confirmed yet']);
  assert.deepEqual(t({ dxcc: 63, entity: 'French Guiana' }), ['New country: French Guiana']);
  // a Japanese "OH" is not Ohio, DC is not a state, and an unknown country is not "nothing needed"
  assert.deepEqual(t({ dxcc: 339, entity: 'Japan', state: 'ME' }), ['Japan worked, not confirmed yet']);
  assert.deepEqual(t({ dxcc: 291, entity: 'United States', state: 'DC' }), ['Nothing new for DXCC or WAS']);
  assert.deepEqual(t({ dxcc: 63, entity: 'French Guiana', band: '60M' }), ['A 60m contact counts for no DXCC or state award']);
  assert.equal(needsFor(a, {}), null);
});

const now = Date.parse('2026-12-10T12:00:00Z');
const st = (to_upload: number) => [{ to_upload } as never];
test('status card: LoTW in plain words', () => {
  const ok = { started: '', finished: '2026-12-10T09:00:00Z', ok: true };
  assert.deepEqual(lotwWords({ stations: st(0), lastSync: ok }, [], now), { tone: 'ok', text: 'LoTW: all sent, synced 3 h ago' });
  assert.deepEqual(lotwWords({ stations: st(1), lastSync: ok }, [], now), { tone: 'ok', text: 'LoTW: 1 new QSO waiting, synced 3 h ago' });
  assert.equal(lotwWords({ stations: st(0), lastSync: null }, [], now).text, 'LoTW: not synced yet');
  const bad = lotwWords({ stations: st(4), lastSync: { ...ok, ok: false }, retry: { at: '2026-12-10T13:00:00Z', attempt: 1 } }, [], now);
  assert.deepEqual(bad, { tone: 'bad', text: 'LoTW: failed 3 h ago, 4 new QSOs waiting, trying again at 13:00 UTC' });
  const held = { ...ok, result: { uploads: [{ ok: true, count: 2, meaning: 'waiting for LoTW to show them; sent then' }] } };
  assert.deepEqual(lotwWords({ stations: st(2), lastSync: held }, [], now), { tone: 'ok', text: 'LoTW: 2 QSOs waiting for LoTW to show them, synced 3 h ago' });
  assert.equal(lotwWords({ stations: st(5), lastSync: held }, [], now).text, 'LoTW: 2 QSOs waiting for LoTW to show them, 3 new QSOs waiting, synced 3 h ago');
  const capped = { ...ok, ok: false, result: { uploads: [{ ok: false, count: 2, meaning: 'LoTW answered HTTP 502; sent again by the nightly sync at then' }] } };
  assert.equal(lotwWords({ stations: st(2), lastSync: capped, retry: { at: '2026-12-10T13:00:00Z', attempt: 1 } }, [], now).text, 'LoTW: failed 3 h ago, 2 new QSOs waiting, looking again at 13:00 UTC');
});

test('status card: QRZ and stopped feeds', () => {
  const book = (c: object, more: object = {}) => ({ running: false, lastRun: { ok: true, books: [], started: '', finished: '2026-12-10T11:00:00Z' }, stations: [{ linked: true, lastError: null, counts: { total: 9, new: 0, uploaded: 9, confirmed: 0, error: 0, skip: 0, ...c }, ...more }] }) as never;
  assert.equal(qrzWords(book({}), now).text, 'QRZ: all sent, synced 1 h ago');
  assert.equal(qrzWords(book({ new: 2, error: 1 }), now).text, 'QRZ: 2 QSOs to send, 1 refused, synced 1 h ago');
  assert.equal(qrzWords(book({}, { lastError: 'invalid api key' }), now).tone, 'bad');
  assert.equal(qrzWords({ running: false, lastRun: null, stations: [] }, now).linked, false);
  const f = (id: string, label: string, stale: boolean, okAt: string | null, error: string | null = null): Feed => ({ id, label, enabled: true, okAt, error, stale });
  assert.deepEqual(staleWords([f('solar', 'Solar (HamQSL)', true, '2026-12-10T07:00:00Z'), f('pota', 'POTA spots', false, null), f('lotw', 'LoTW sync', true, null), f('rbn', 'Reverse Beacon Network', true, null)], now),
    ['Solar (HamQSL): last data 5 h ago', 'Reverse Beacon Network: no data yet']);
});

test('status card: Club Log', () => {
  const run = { ok: true, started: '', finished: '2026-12-10T11:00:00Z', uploaded: 0, duplicates: 0, refused: 0, left: 0, deleted: 0, matched: 0, unmatched: 0 };
  const cl = (c: object = {}, more: object = {}) => ({ linked: true, tokenHint: '…abcd', running: false, calls: ['N0CALL'], lastRun: run, counts: { total: 9, uploaded: 9, waiting: 0, error: 0, matched: 0, ...c }, pendingDeletes: 0, holdUntil: null, tokenRefused: false, ...more });
  assert.deepEqual(clublogWords(cl(), now), { tone: 'ok', text: 'Club Log: all sent, synced 1 h ago', linked: true });
  assert.deepEqual(clublogWords(cl({ waiting: 1, error: 2 }), now), { tone: 'warn', text: 'Club Log: 1 QSO to send, 2 not on Club Log, synced 1 h ago', linked: true });
  assert.equal(clublogWords(cl({}, { tokenRefused: true }), now).tone, 'bad');
  assert.equal(clublogWords(cl({}, { lastRun: { ...run, ok: false, error: 'N0CALL: not on the account' } }), now).text, 'Club Log: N0CALL: not on the account');
  assert.equal(clublogWords(cl({}, { holdUntil: '2026-12-10T12:05:00Z' }), now).text, 'Club Log: asked to wait until 12:05 UTC');
  assert.equal(clublogWords(cl({}, { linked: false }), now).linked, false);
});

test('status card: what an upload did', () => {
  assert.equal(syncLine({ ok: true, pull: { newToLog: 0, newQsls: 0 }, uploads: [] }), 'Nothing new to upload to LoTW. No new confirmations.');
  assert.equal(syncLine({ ok: true, pull: { newToLog: 1, newQsls: 1 }, confirm: { newToLog: 0, newQsls: 1 }, uploads: [{ count: 3, ok: true, sent: true, meaning: 'success' }] }),
    '3 QSOs uploaded to LoTW. 2 new confirmations. 1 QSO from LoTW added to your log.');
  // "waiting for certificate" is ok:true on the server, but nothing went out: it must not read as sent
  assert.equal(syncLine({ ok: true, uploads: [{ count: 2, ok: true, sent: false, meaning: 'waiting for certificate' }] }), '2 QSOs not sent: waiting for certificate. No new confirmations.');
  assert.equal(syncLine({ ok: true, uploads: [{ count: 1, ok: true, sent: false, meaning: 'waiting for LoTW to show them; sent then' }] }), '1 QSO waiting for LoTW to show them; sent then. No new confirmations.');
});

test('Tune & SWR: a saved setting among the checks does not break the page', async () => {
  const real = globalThis.fetch;
  globalThis.fetch = (async () => new Response(JSON.stringify({ auto: 0, '40M': { at: '2026-12-10T00:00:00Z', band: '40M', mode: 'RTTY', watts: 10, points: [{ freq: 7_100_000, swr: 1.4, fwd: 10, alc: null }], warnings: [] } }))) as typeof fetch;
  try {
    const r = await loadTune();
    assert.deepEqual(Object.keys(r), ['40M']);
    assert.deepEqual(tuneWords(r['40M']!), { text: '1.40', cls: 'ss-tag ss-good' });
    // an IC with no carrier reads 1.0: not a match
    assert.equal(tuneWords({ ...r['40M']!, points: [{ freq: 7_100_000, swr: 1, fwd: 0, alc: 0 }] }).text, 'No reading (0 W out)');
  } finally { globalThis.fetch = real; }
  assert.equal(sameBand('40m', '40M'), true);
});

test('status card: HamQTH (nightly, so waiting is normal)', () => {
  const at = Date.parse('2026-12-10T12:00:00Z');
  const st = (o = {}) => ({ linked: true, login: 'N0CALL', running: false, calls: ['N0CALL'], holdUntil: null, loginRefused: false, counts: { total: 5, uploaded: 5, waiting: 0, error: 0, matched: 0 }, lastRun: { ok: true, started: '2026-12-10T10:59:00Z', finished: '2026-12-10T11:00:00Z', uploaded: 5, refused: 0, left: 0, deleted: 0, whole: false, checked: 0, matched: 0 }, ...o });
  assert.deepEqual(hamqthWords(st(), at), { tone: 'ok', text: 'HamQTH: all sent, synced 1 h ago', linked: true });
  assert.deepEqual(hamqthWords(st({ counts: { total: 7, uploaded: 5, waiting: 2, error: 0, matched: 0 } }), at), { tone: 'ok', text: 'HamQTH: 2 QSOs to send, synced 1 h ago', linked: true });
  assert.equal(hamqthWords(st({ loginRefused: true }), at).tone, 'bad');
  assert.equal(hamqthWords(st({ lastRun: null }), at).text, 'HamQTH: not synced yet');
});

test('list icons: every state has its icon, and LoTW tells sent from there', () => {
  const q = (o: object) => ({ call: 'K1ABC', lotw: { status: 'new', confirmed: false }, ...o }) as unknown as Qso;
  const l = (status: string, confirmed = false) => lotw(q({ lotw: { status, confirmed } })).kind;
  assert.deepEqual([l('new'), l('uploaded'), l('in_lotw'), l('not_for_upload'), l('in_lotw', true)], ['waiting', 'sent', 'there', 'off', 'confirmed']);
  for (const [f, k] of [[clublogChip, 'clublog'], [hamqthChip, 'hamqth']] as const) {
    const s = (status: string, matchedAt?: string) => f(q({ [k]: { linked: true, status, matchedAt } }))!.kind;
    assert.deepEqual([s('uploaded', 'x'), s('uploaded'), s('new'), s('changed'), s('error'), s('skip')], ['matched', 'there', 'waiting', 'waiting', 'problem', 'off']);
  }
  const z = (status: string) => qrzChip(q({ qrz: { linked: true, status } }))!.kind;
  assert.deepEqual(['confirmed', 'uploaded', 'new', 'error', 'skip'].map(z), ['confirmed', 'there', 'waiting', 'problem', 'off']);
});

test('status card: World Radio League', () => {
  const at = Date.parse('2026-12-10T12:00:00Z');
  const st = (o = {}) => ({ linked: true, running: false, holdUntil: null, keyRefused: false, counts: { total: 5, uploaded: 5, waiting: 0, error: 0 }, lastRun: { ok: true, started: '', finished: '2026-12-10T11:00:00Z', uploaded: 5, refused: 0, left: 0, deleted: 0, file: false }, ...o });
  assert.deepEqual(wrlWords(st(), at), { tone: 'ok', text: 'World Radio League: all sent, synced 1 h ago', linked: true });
  assert.equal(wrlWords(st({ keyRefused: true }), at).tone, 'bad');
});
