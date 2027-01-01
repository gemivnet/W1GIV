// The Digital page's advice (src/features/digital): saved messages, who hears us, why a try failed, who to call next,
// the contact under way and its rescue, logging by hand, the live feed. Invented stations; nothing goes on the net.
process.env.W1GIV_WSJTX_WHO = 'off';
import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer, type Socket } from 'node:net';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { discarded, encode, hubFor, stampGrid, type WDecode, type WStatus } from '../src/features/wsjtx.ts';
import { advice, digital, forget, logFinished, type Only } from '../src/features/digital/index.ts';
import { flush, lastGrid, read, recordMessage, search } from '../src/features/digital/messages.ts';
import { evidence, hearsFor } from '../src/features/digital/hears.ts';
import { groupTries, latest, markTails, missedOn, odds, settle, type TryCtx } from '../src/features/digital/tries.ts';
import { pickBest, score, tierOf, type Candidate } from '../src/features/digital/rank.ts';
import { whyFor, workedOf, type Why } from '../src/features/digital/awards.ts';
import { answerSpot, bandsNow, cqSpot, quietSpots, review, sessionNow, usualHours } from '../src/features/digital/bands.ts';
import { lotwOf, parseUsers, refreshUsers } from '../src/features/digital/lotw.ts';
import { logByHand } from '../src/features/digital/strip.ts';
import { connectPacket, packet, Parser, publish, subscribe, subscribePacket } from '../src/features/digital/mqtt.ts';
import { liveTopics, storeQueue, storeSpot } from '../src/features/psk.ts';
import type { Ctx } from '../src/features/types.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const live = stations.find((s) => !s.archive)!, old = stations.find((s) => s.archive)!;
const ME = live.callsign, cfg = { stations, qrzLogbooks: {} } as unknown as Config;
const P = 15_000;

function setup() {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  log.setState('psk.upload', 'off');
  return log;
}
const msg = (log: Log, at: number, message: string, o: { band?: string; snr?: number; df?: number } = {}) =>
  recordMessage(log, { at, band: o.band ?? '20M', dial: 14_074_000, df: o.df ?? 1000, mode: 'FT8', snr: o.snr ?? -10, message, call: read(message).from });
const tx = (log: Log, start: number, message: string, o: { fwd?: number | null; swr?: number; len?: number; band?: string } = {}) =>
  log.db.prepare('INSERT INTO perf_tx (start, end, band, freq, mode, msg, fwd, swr) VALUES (?, ?, ?, ?, ?, ?, ?, ?)').run(start, start + (o.len ?? 12_600), o.band ?? '20M', 14_075_300, 'FT8', message, o.fwd ?? null, o.swr ?? null);
const heardBy = (log: Log, rx: string, grid: string, minAgo: number, snr: number | null = -12, band = '20M', now = Date.now()) =>
  log.db.prepare('INSERT INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)').run(ME, rx, grid, 14_075_300, band, 'FT8', snr, Math.floor(now / 1000) - minAgo * 60);
const qso = (log: Log, call: string, o: Record<string, string> = {}) =>
  log.addQso({ CALL: call, QSO_DATE: '20260601', TIME_ON: '120000', BAND: '20M', MODE: 'FT8', FREQ: '14.075', MY_GRIDSQUARE: live.grid, STATION_CALLSIGN: ME, ...o }, 'test')!;

/** A fake WSJT-X on the real hub: no socket, so what the hub would send is collected. */
function station(log: Log) {
  const hub = hubFor(log, cfg), from = { address: '127.0.0.1', port: 50_000 };
  const toWsjtx: Buffer[] = [];
  hub.send = async (_i, b) => { toWsjtx.push(b); };
  const st: WStatus = { dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: true, rxDf: 1500, txDf: 1300,
    deCall: ME, deGrid: live.grid.slice(0, 4), dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: 'Default', txMessage: '' };
  const status = (o: Partial<WStatus> = {}) => { Object.assign(st, o); hub.handle(encode.status('WSJT-X', st), from); };
  const decode = (message: string, o: Partial<WDecode> & { at?: number } = {}) => {
    const at = o.at ?? Date.now();
    hub.handle(encode.decode('WSJT-X', { isNew: true, timeMs: Math.floor((at % 86400_000) / 1000) * 1000, snr: -10, dt: 0.2, df: 1000, mode: '~', message, lowConfidence: false, offAir: false, ...o }), from);
    flush(log);
  };
  const adif = (s: string) => hub.handle(encode.adif('WSJT-X', s), from);
  status();
  return { hub, status, decode, adif, toWsjtx, inst: hub.pick()!, ask: () => { forget(log); return advice(cfg, log); } };
}
const until = async (f: () => unknown, ms = 4000) => { const t = Date.now(); while (!f()) { if (Date.now() - t > ms) throw new Error('timed out'); await new Promise((r) => setTimeout(r, 10)); } };

// ── messages ────────────────────────────────────────────────────────────────────────────────────────────────

test('messages: what each kind of message says', () => {
  const w = (m: string, me = '') => { const r = read(m, me); return [r.from, r.to, r.what, r.report]; };
  assert.deepEqual(w('CQ DX K9ZZA EN51'), ['K9ZZA', null, 'cq', null]);
  assert.deepEqual(w('CQ 290 K9ZZA EN51'), ['K9ZZA', null, 'cq', null]);
  assert.deepEqual(w('N0CALL K9ZZA EN51'), ['K9ZZA', 'N0CALL', 'grid', null]);
  assert.deepEqual(w('N0CALL K9ZZA'), ['K9ZZA', 'N0CALL', 'call', null]);
  assert.deepEqual(w('N0CALL K9ZZA -07'), ['K9ZZA', 'N0CALL', 'report', '-07']);
  assert.deepEqual(w('N0CALL K9ZZA R+03'), ['K9ZZA', 'N0CALL', 'rreport', '+03']);
  assert.deepEqual(w('N0CALL K9ZZA RR73'), ['K9ZZA', 'N0CALL', 'roger', null], 'RR73 is no grid');
  assert.deepEqual(w('<PJ4/K9ZZA> N0CALL 73'), ['N0CALL', 'PJ4/K9ZZA', '73', null]);
  assert.deepEqual(w('W1ZZK RR73; N0CALL <KH1/KH7Z> -12', 'N0CALL'), ['KH1/KH7Z', 'N0CALL', 'report', '-12'], 'a Fox speaks to two');
  assert.deepEqual(w('N0CALL RR73; W1ZZK <KH1/KH7Z> -12', 'N0CALL'), ['KH1/KH7Z', 'N0CALL', 'roger', null]);
  assert.equal(w('TNX FER QSO')[2], 'other');
});

test('messages: fresh decodes are kept, once; replays, weak guesses and off-air ones are not', () => {
  const log = setup(), s = station(log), at = Date.now() - P;
  s.decode('CQ K9ZZA EN51', { at, df: 640, snr: -6 });
  s.decode('CQ K9ZZA EN51', { at, df: 641 });
  s.decode('K9ZZA W1ZZK -05', { at });
  s.decode('CQ W8ZZD EN82', { at, isNew: false });
  s.decode('CQ W7ZZD DN17', { at, lowConfidence: true });
  s.decode('CQ W6ZZD CM87', { at, offAir: true });
  const rows = search(log, '', 10).rows;
  assert.deepEqual(rows.map((r) => r.message).sort(), ['CQ K9ZZA EN51', 'K9ZZA W1ZZK -05']);
  const k = rows.find((r) => r.call === 'K9ZZA')!;
  assert.deepEqual([k.band, k.mode, k.snr, k.df], ['20M', 'FT8', -6, 640]);
  assert.equal(Math.floor(k.at / 1000), Math.floor(at / 1000));
  assert.deepEqual(search(log, 'k9zza', 10).rows.length, 2, 'from or to the call');
  assert.deepEqual(search(log, 'EN5', 10).rows.map((r) => r.call), ['K9ZZA'], 'any text');
  assert.equal(search(log, '%', 10).rows.length, 0, 'no wildcards');
});

test('messages: kept forever, a text search reaches the oldest, and a broken table never stops decoding', async () => {
  const log = setup(), now = Date.now();
  msg(log, now - 400 * 86400_000, 'CQ K1OLD FN42'); msg(log, now - 89 * 86400_000, 'CQ K1NEW FN42'); flush(log);
  assert.deepEqual(search(log, 'CQ', 10, now, 5000).rows.map((r) => r.call), ['K1NEW', 'K1OLD'], 'a message from over a year ago is still there');
  const s = station(log);
  log.db.exec('DROP TABLE digital_messages');
  const err = console.error; console.error = () => {};
  try { s.decode('CQ K9ZZA EN51'); } finally { console.error = err; }
  assert.equal(s.inst.decodes.at(-1)!.call, 'K9ZZA');
});

// ── who hears us ────────────────────────────────────────────────────────────────────────────────────────────

test('hears: the best evidence wins, on the same band only; nothing known is null, never "no"', () => {
  const log = setup(), now = Date.now();
  heardBy(log, 'K9ZZA', 'EN51', 6, -12);
  heardBy(log, 'DL9ZZR', 'JO30', 9, -19);
  heardBy(log, 'F5ZZX', 'JN18', 9, -8, '40M');
  heardBy(log, 'W3OLD', 'FM19', 200, -8);
  log.db.prepare('INSERT INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr) VALUES (?, ?, ?, ?, ?, ?, ?)').run(Math.floor(now / 1000) - 240, '20M', 'JA1ZZC', 'PM95', 'K9NBR', 'DM79', -15);
  msg(log, now - 120_000, `${ME} G4ZZF -07`);
  msg(log, now - 120_000, `${ME} W5ZZQ EM12`);
  const ev = evidence(log, ME, '20M', now);
  const h = (c: string, g: string | null, copied: number | null = -10) => hearsFor(ev, c, g, copied, now);
  assert.deepEqual(h('K9ZZA', 'EN51'), { kind: 'them', snr: -12, agoMin: 6, text: 'heard you 6 min ago at -12', strength: 0.95 });
  assert.deepEqual([h('G4ZZF', null)!.kind, h('G4ZZF', null)!.text], ['them', 'answered you 2 min ago, gave you -07']);
  assert.equal(h('W5ZZQ', null)!.text, 'called you 2 min ago');
  assert.deepEqual([h('JA1ZZC', 'PM95')!.kind, h('JA1ZZC', 'PM95')!.agoMin], ['neighbor', 4]);
  assert.equal(h('DL1ZZB', 'JO31')!.kind, 'area');
  assert.equal(h('F5ZZX', 'JN18')!.kind, 'area', 'the 40 m report does not count on 20 m');
  assert.equal(h('W3OLD', 'FM19')!.kind, 'weak', 'too long ago');
  assert.match(h('VK2ZZ', 'QF56')!.text, /only a guess/);
  assert.equal(h('VK2ZZ', null, null), null);
  const s = [h('K9ZZA', 'EN51')!, h('JA1ZZC', 'PM95')!, h('DL1ZZB', 'JO31')!, h('VK2ZZ', null)!].map((x) => x.strength);
  assert.deepEqual([...s].sort((a, b) => b - a), s);
  for (const c of ['K9ZZA', 'VK2ZZ', 'DL1ZZB']) assert.doesNotMatch(h(c, 'EN51')!.text, /\b(not|no|never|cannot)\b/i);
});

// ── tries ───────────────────────────────────────────────────────────────────────────────────────────────────

const ctx: TryCtx = { me: ME, swrStop: 3, notices: [], active: null };
/** One try ten minutes ago: two calls to K9ZZA unless given others, then the messages heard (offsets in periods). */
function tryOf(o: { txs?: [number, string, { fwd?: number | null; swr?: number; len?: number }?][]; heard?: [number, string][]; ctx?: Partial<TryCtx> | ((t0: number) => Partial<TryCtx>); more?: (log: Log, t0: number) => void }) {
  const log = setup(), t0 = Math.floor((Date.now() - 600_000) / P) * P;
  for (const [n, m, x] of o.txs ?? [[0, `K9ZZA ${ME} DM79`], [2, `K9ZZA ${ME} DM79`]] as [number, string][]) tx(log, t0 + n * P + 500, m, x);
  // messages were being saved before it
  msg(log, t0 - 40 * P, 'CQ W0ZZZ DM79');
  for (const [n, m] of o.heard ?? []) msg(log, t0 + n * P, m);
  o.more?.(log, t0);
  settle(log, { ...ctx, ...(typeof o.ctx === 'function' ? o.ctx(t0) : o.ctx) });
  return latest(log)[0];
}
const call2 = [[0, `K9ZZA ${ME} DM79`], [2, `K9ZZA ${ME} DM79`]] as [number, string][];

test('tries: they worked somebody else', () => {
  const r = tryOf({ heard: [[-1, 'CQ K9ZZA EN51'], [1, 'K5ZZQ K9ZZA -09']] })!;
  assert.deepEqual([r.call, r.band, r.tries, r.outcome, r.cause, r.confidence, r.text], ['K9ZZA', '20M', 2, 'no-answer', 'busy', 'likely', 'They answered K5ZZQ instead.']);
  const r2 = tryOf({ heard: [[-3, 'K5ZZQ K9ZZA -09'], [1, 'K5ZZQ K9ZZA R-09']] })!;
  assert.equal(r2.text, 'They were already working K5ZZQ.');
  // called K5ZZQ, worked W1ZZB to the end, was tail-ended, then K5ZZQ came back to them
  const r3 = tryOf({ heard: [[-5, 'K5ZZQ K9ZZA EN51'], [-3, 'W1ZZB K9ZZA -02'], [-1, 'W1ZZB K9ZZA RR73'], [1, 'K5ZZQ K9ZZA R-10']] })!;
  assert.deepEqual([r3.cause, r3.text], ['busy', 'They went back to K5ZZQ, whom they had called earlier.']);
  // ending another contact and calling CQ again is not being busy
  assert.equal(tryOf({ heard: [[1, 'K5ZZQ K9ZZA RR73'], [3, 'CQ K9ZZA EN51']] })!.cause, 'not-copied');
});

test('tries: they kept calling CQ; but not when they reported hearing us', () => {
  const r = tryOf({ heard: [[1, 'CQ K9ZZA EN51'], [3, 'CQ K9ZZA EN51']] })!;
  assert.deepEqual([r.outcome, r.cause, r.confidence], ['no-answer', 'not-copied', 'likely']);
  assert.equal(tryOf({ heard: [[1, 'CQ K9ZZA EN51']] })!.confidence, 'maybe');
  const r2 = tryOf({ heard: [[1, 'CQ K9ZZA EN51'], [3, 'CQ K9ZZA EN51']], more: (log, t0) => heardBy(log, 'K9ZZA', 'EN51', 0, -15, '20M', t0 + 20_000) })!;
  assert.deepEqual([r2.cause, r2.confidence], ['unknown', 'unknown']);
});

test('tries: nothing heard of them says it is not known', () => {
  for (const heard of [[], [[1, 'CQ W8ZZD EN82']], [[-1, 'CQ K9ZZA EN51']], [[1, 'K5ZZQ K9ZZA RR73']]] as [number, string][][]) {
    const r = tryOf({ heard })!;
    assert.deepEqual([r.outcome, r.cause, r.confidence], ['no-answer', 'unknown', 'unknown']);
    assert.match(r.text, /not known why/i);
  }
});

test('tries: our own fault: no power, high SWR, stopped by a problem, cut short', () => {
  const two = (x: object) => call2.map(([n, m]) => [n, m, x]) as [number, string, object][];
  const cq: [number, string][] = [[1, 'CQ K9ZZA EN51'], [3, 'CQ K9ZZA EN51']];
  assert.equal(tryOf({ txs: two({ fwd: 0.2 }), heard: cq })!.text, 'Your radio put out 0 W.');
  assert.deepEqual((({ cause, confidence }) => [cause, confidence])(tryOf({ txs: two({ fwd: 40, swr: 4.2 }), heard: cq })!), ['you', 'likely']);
  assert.equal(tryOf({ txs: two({ len: 2000 }) })!.text, 'Your transmission was cut short.');
  // the notice is timed from the try's own start: computed apart, a period boundary between the two made it miss (CI, 2026-12-17)
  assert.equal(tryOf({ ctx: (t0) => ({ notices: [{ at: new Date(t0 + 5000).toISOString(), level: 'bad', text: 'SWR 3.4 on 20m: transmit stopped. Check the antenna.' }] }) })!.text, 'SWR 3.4 on 20m.');
  // one bad reading among good ones, or no meter at all, proves nothing
  assert.equal(tryOf({ txs: [[0, `K9ZZA ${ME} DM79`, { fwd: 0 }], [2, `K9ZZA ${ME} DM79`, { fwd: 40 }]], heard: cq })!.cause, 'not-copied');
  assert.equal(tryOf({ txs: two({ fwd: null }), heard: cq })!.cause, 'not-copied');
});

test('tries: answered, then lost', () => {
  const rr: [number, string][] = [[0, `K9ZZA ${ME} DM79`], [2, `K9ZZA ${ME} R-10`], [4, `K9ZZA ${ME} R-10`]];
  const lost = (heard: [number, string][], txs = rr) => { const r = tryOf({ txs, heard: [[1, `${ME} K9ZZA -12`], ...heard] })!; return [r.outcome, r.cause, r.confidence, r.tries]; };
  assert.deepEqual(lost([[5, 'CQ W8ZZD EN82']]), ['lost', 'faded', 'likely', 1]);
  assert.deepEqual(lost([]), ['lost', 'unknown', 'unknown', 1], 'the whole band went quiet: that is not them');
  assert.deepEqual(lost([[3, 'K5ZZQ K9ZZA -09']]), ['lost', 'busy', 'likely', 1]);
  assert.deepEqual(lost([[3, 'CQ K9ZZA EN51']]), ['lost', 'not-copied', 'maybe', 1]);
  assert.deepEqual(lost([], [[0, `K9ZZA ${ME} DM79`]]), ['lost', 'you', 'likely', 1], 'they answered and nothing was sent back');
});

test('tries: worked when it is in the log, or both reports went across', () => {
  const r = tryOf({ heard: [[3, `${ME} K9ZZA -12`]], more: (log, t0) => { const d = new Date(t0).toISOString(); qso(log, 'K9ZZA', { QSO_DATE: d.slice(0, 10).replace(/-/g, ''), TIME_ON: d.slice(11, 19).replace(/:/g, '') }); } })!;
  assert.deepEqual([r.outcome, r.tries], ['worked', 2]);
  const r2 = tryOf({ txs: [[0, `K9ZZA ${ME} DM79`], [2, `K9ZZA ${ME} R-10`]], heard: [[1, `${ME} K9ZZA -12`], [3, `${ME} K9ZZA RR73`]] })!;
  assert.deepEqual([r2.outcome, r2.text], ['worked', 'Both reports went across, but it is not in the log.']);
});

test('tries: a later contact does not turn an earlier failed try into a success', () => {
  const r = tryOf({ heard: [[1, 'CQ K9ZZA EN51'], [3, 'CQ K9ZZA EN51']], more: (log, t0) => { const d = new Date(t0 + 300_000).toISOString(); qso(log, 'K9ZZA', { QSO_DATE: d.slice(0, 10).replace(/-/g, ''), TIME_ON: d.slice(11, 19).replace(/:/g, '') }); } })!;
  assert.equal(r.outcome, 'no-answer');
});

test('tries: grouped, counted, and not judged before they end or before messages were saved', () => {
  const t = (start: number, m: string) => ({ start, end: start + 12_000, band: '20M', mode: 'FT8', msg: m, fwd: null, swr: null });
  const g = groupTries([t(0, `K9ZZA ${ME} DM79`), t(30_000, `K9ZZA ${ME} DM79`), t(60_000, `CQ ${ME} DM79`), t(90_000, `K9ZZA ${ME} DM79`), t(900_000, `K9ZZA ${ME} DM79`)], ME);
  assert.deepEqual(g.map((x) => x.txs.length), [2, 1, 1]);
  const between = [t(0, `K9ZZA ${ME} DM79`), t(30_000, `W8ZZD ${ME} DM79`), t(60_000, `K9ZZA ${ME} R-05`)];
  assert.deepEqual(groupTries(between, ME).map((x) => x.txs.length), [1, 1, 1]);
  assert.deepEqual(groupTries(between, ME, true).map((x) => [x.call, x.txs.length]), [['K9ZZA', 2], ['W8ZZD', 1]]);
  const log = setup(), now = Date.now();
  msg(log, now - 3600_000, 'CQ W0ZZZ DM79');
  tx(log, now - 20_000, `K9ZZA ${ME} DM79`);
  settle(log, ctx); assert.equal(latest(log).length, 0, 'not over yet');
  tx(log, now - 300_000, `W8ZZD ${ME} DM79`);
  settle(log, ctx);
  assert.deepEqual(latest(log).map((r) => r.call), ['W8ZZD']);
  settle(log, ctx); assert.equal(latest(log).length, 1, 'again changes nothing');
  assert.equal(missedOn(log, '20M').get('W8ZZD')!.n, 1);
  assert.equal(missedOn(log, '40M').size, 0);
  assert.deepEqual(odds(log), { tries: 1, answered: 0, percentReady: false, calibration: null, tails: { n: 0, worked: 0 } });
  const early = setup();
  tx(early, now - 300_000, `W8ZZD ${ME} DM79`); msg(early, now - 100_000, 'CQ W0ZZZ DM79');
  settle(early, ctx); assert.equal(latest(early).length, 0);
});

test('tries: a contact in the log shows at once, without waiting out the turn after it (2026-12-15)', () => {
  const log = setup(), now = Date.now();
  msg(log, now - 3600_000, 'CQ W0ZZZ DM79');
  tx(log, now - 50_000, `K9ZZA ${ME} R-05`);
  tx(log, now - 20_000, `K9ZZA ${ME} RR73`);
  settle(log, { ...ctx, active: 'K9ZZA' }); assert.equal(latest(log).length, 0, 'still under way');
  const d = new Date(now - 50_000).toISOString();
  qso(log, 'K9ZZA', { QSO_DATE: d.slice(0, 10).replace(/-/g, ''), TIME_ON: d.slice(11, 19).replace(/:/g, '') });
  settle(log, { ...ctx, active: 'K9ZZA' });
  assert.deepEqual(latest(log).map((r) => [r.call, r.outcome]), [['K9ZZA', 'worked']]);
});

test('tries: a call nobody answered shows after their next period, and a late answer corrects it (2027-01-01)', () => {
  const log = setup(), now = Date.now();
  msg(log, now - 3600_000, 'CQ W0ZZZ DM79');
  tx(log, now - 30_500, `K9ZZA ${ME} DM79`);
  settle(log, ctx); assert.equal(latest(log).length, 0, 'their period has just ended: the decodes are not in yet');
  const late = setup();
  msg(late, now - 3600_000, 'CQ W0ZZZ DM79');
  tx(late, now - 33_000, `K9ZZA ${ME} DM79`);
  settle(late, ctx); assert.deepEqual(latest(late).map((r) => [r.call, r.outcome]), [['K9ZZA', 'no-answer']]);
  msg(late, now - 1000, `${ME} K9ZZA -12`);
  settle(late, ctx); assert.notEqual(latest(late)[0]!.outcome, 'no-answer');
});

test('odds: plain counts until 200 tries, then how the evidence did', () => {
  const log = setup(), ins = log.db.prepare("INSERT INTO digital_tries (id, until, call, band, mode, tries, outcome, cause, text, confidence, cold, answered, heard) VALUES (?, ?, 'K9ZZA', '20M', 'FT8', 1, ?, ?, '', 'unknown', ?, ?, ?)");
  for (let i = 0; i < 199; i++) ins.run(i + 1, i + 2, 'no-answer', 'unknown', 1, i % 4 === 0 ? 1 : 0, i % 2);
  ins.run(5000, 5001, 'no-answer', 'you', 1, 0, 0); ins.run(5002, 5003, 'lost', 'faded', 0, 1, 0); // our fault, and their call: not counted
  assert.deepEqual(odds(log), { tries: 199, answered: 50, percentReady: false, calibration: null, tails: { n: 0, worked: 0 } });
  ins.run(6000, 6001, 'no-answer', 'unknown', 1, 0, 1);
  const o = odds(log);
  assert.equal(o.percentReady, true);
  assert.equal(o.calibration, 'Stations that had reported your signal answered 0 of 100 calls; the rest 50 of 100.');
});

// ── awards and ranking ──────────────────────────────────────────────────────────────────────────────────────

test('why: from the live station only, best first', (t) => {
  const log = setup();
  qso(log, 'F5ZZX', { DXCC: '227', COUNTRY: 'France', CQZ: '14' });
  log.addQso({ CALL: 'JA1ZZQ', QSO_DATE: '20200601', TIME_ON: '120000', BAND: '20M', MODE: 'FT8', MY_GRIDSQUARE: old.grid, STATION_CALLSIGN: old.callsign, DXCC: '339' }, 'test');
  const kinds = (c: string, b = '20M', g: string | null = null) => whyFor(log, c, b, g).map((w) => w.kind);
  assert.deepEqual(kinds('JA1ZZC'), ['entity', 'zone', 'call'], 'the archived station\'s Japan does not count');
  assert.equal(whyFor(log, 'JA1ZZC', '20M', null)[0]!.text, 'New DXCC: Japan');
  assert.deepEqual(kinds('F6ZZB'), ['entity-confirm', 'call']);
  assert.deepEqual(kinds('F6ZZB', '15M'), ['entity-confirm', 'entity-band', 'call']);
  assert.deepEqual(kinds('F5ZZX'), [], 'another contact on the same band confirms nothing');
  assert.equal(workedOf(log, 'F5ZZX/P')!.n, 1);
  assert.equal(workedOf(log, 'JA1ZZQ'), null);
  // a US state, from the lookup cache
  qso(log, 'W8ZZQ', { DXCC: '291', STATE: 'OH' });
  const put = (call: string, state: string) => log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)").run(call, new Date().toISOString(), JSON.stringify({ fields: { state, dxcc: 291 } }));
  put('W8ZZD', 'OH'); put('W7ZZD', 'MT');
  t.mock.timers.enable({ apis: ['Date'], now: Date.now() + 40_000 }); // past the few seconds the log's signature is kept
    assert.deepEqual(whyFor(log, 'W7ZZD', '20M', null).filter((w) => w.big).map((w) => w.text), ['New state: Montana']);
    assert.ok(whyFor(log, 'W8ZZD', '20M', null).some((w) => w.text === 'Unconfirmed state: Ohio, no LoTW or QRZ confirmation yet'));
    put('K7ZZE', 'MT'); put('W1AW', 'CT');
    assert.ok(!whyFor(log, 'K7ZZE/4', '20M', null).some((w) => w.kind === 'state'), 'a portable call is not in its home state');
    assert.equal(whyFor(log, 'KH6/K7ZZE', '20M', null).find((w) => w.kind === 'state')!.text, 'New state: Hawaii');
    assert.ok(whyFor(log, 'W9ZZD', '2M', 'EN40').some((w) => w.text === 'New grid 2m: EN40'));
    assert.ok(!whyFor(log, 'W9ZZD', '20M', 'EN40').some((w) => w.kind === 'grid'));
});

test('why: an unconfirmed state with a station that does not use LoTW is said, but is no reason to call', () => {
  const log = setup();
  qso(log, 'W8ZZQ', { DXCC: '291', STATE: 'OH' });
  const day = new Date().toISOString().slice(0, 10);
  for (const [c, last] of [['K8ZZI', '2020-01-01'], ['K8ZZU', day]]) log.db.prepare('INSERT INTO digital_lotw VALUES (?, ?)').run(c!, last!);
  log.setState('digital.lotw.at', new Date().toISOString());
  for (const c of ['K8ZZI', 'K8ZZU', 'K8ZZN']) log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)").run(c, new Date().toISOString(), JSON.stringify({ fields: { state: 'OH', dxcc: 291 } }));
  const ohio = (c: string) => whyFor(log, c, '40M', null).find((w) => w.kind === 'state-confirm')!;
  assert.deepEqual([ohio('K8ZZI').weak, ohio('K8ZZU').weak, ohio('K8ZZN').weak], ['idle', undefined, 'none']);
  assert.equal(ohio('K8ZZU').short, 'Unconfirmed state: OH (LoTW, QRZ)');
  assert.equal(ohio('K8ZZI').text, 'Unconfirmed state: Ohio, no LoTW or QRZ confirmation yet, but they have sent LoTW nothing since 2020-01');
  assert.equal(pickBest([cand('K8ZZI', { hears: h('them', 0.95), why: [ohio('K8ZZI'), { kind: 'call', text: 'Never contacted', big: false }] })])!.reason, 'Heard you 6 min ago at -12');
});

test('why: unconfirmed until LoTW and QRZ have both confirmed, naming what is missing; grids in general, then per band', () => {
  const confirm = (log: Log, id: number, by: { lotw?: boolean; qrz?: boolean }) =>
    log.db.prepare('UPDATE qsos SET lotw_qsl = ?, qrz_confirmed_at = ? WHERE id = ?').run(by.lotw ? 1 : 0, by.qrz ? '2026-06-02T00:00:00Z' : null, id);
  const lookup = (log: Log, call: string) => log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)").run(call, new Date().toISOString(), JSON.stringify({ fields: { state: 'OH', dxcc: 291 } }));
  const run = (by: { lotw?: boolean; qrz?: boolean }) => {
    const log = setup();
    qso(log, 'W8ZZQ', { DXCC: '291', STATE: 'OH', GRIDSQUARE: 'EN80' });
    confirm(log, (log.db.prepare("SELECT id FROM qsos WHERE call = 'W8ZZQ'").get() as { id: number }).id, by);
    lookup(log, 'K8ZZN');
    log.setState('digital.lotw.at', new Date().toISOString()); // the LoTW user list is loaded, and K8ZZN is not on it
    return { why: whyFor(log, 'K8ZZN', '20M', 'EN80') };
  };
  const pick = (w: Why[], kind: Why['kind']) => w.find((x) => x.kind === kind);
  // LoTW only: QRZ is missing, and the station's LoTW habits do not matter (K8ZZN has no LoTW upload on record)
  const l = run({ lotw: true }).why;
  assert.equal(pick(l, 'state-confirm')!.short, 'Unconfirmed state: OH (QRZ)');
  assert.equal(pick(l, 'state-confirm')!.text, 'Unconfirmed state: Ohio, no QRZ confirmation yet');
  assert.equal(pick(l, 'state-confirm')!.weak, undefined);
  assert.equal(pick(l, 'entity-confirm')!.short, 'Unconfirmed DXCC (QRZ)');
  assert.equal(pick(l, 'grid-confirm')!.short, 'Unconfirmed grid: EN80 (QRZ)', 'confirmed on no band: unconfirmed in general');
  assert.equal(pick(l, 'grid-band-confirm'), undefined);
  // QRZ only: LoTW is missing, and a station that does not use LoTW will not bring it
  const q = run({ qrz: true }).why;
  assert.equal(pick(q, 'state-confirm')!.short, 'Unconfirmed state: OH (LoTW)');
  assert.equal(pick(q, 'state-confirm')!.text, 'Unconfirmed state: Ohio, no LoTW confirmation yet, but they do not use LoTW');
  // both: nothing unconfirmed is said
  assert.deepEqual(run({ lotw: true, qrz: true }).why.map((w) => w.kind), ['call']);
  // a grid confirmed on 20 m only is unconfirmed on 40 m, where it was also worked
  const w40 = (call: string, band: string) => {
    const log = setup();
    for (const [c, bd, f] of [['W8ZZQ', '20M', '14.075'], ['W8ZZR', '40M', '7.074']] as const) qso(log, c, { DXCC: '291', STATE: 'OH', GRIDSQUARE: 'EN80', BAND: bd, FREQ: f });
    log.db.prepare("UPDATE qsos SET lotw_qsl = 1, qrz_confirmed_at = '2026-06-02T00:00:00Z' WHERE call = 'W8ZZQ'").run();
    lookup(log, call);
    return whyFor(log, call, band, 'EN80').map((w) => w.short ?? w.text);
  };
  // confirmed on 20 m: on 40 m it is unconfirmed on this band only (the owner, 2026-12-16), never in general
  assert.ok(w40('K8ZZM', '40M').includes('Unconfirmed grid 40m: EN80 (LoTW, QRZ)'));
  assert.ok(!w40('K8ZZM', '40M').some((t) => t.startsWith('Unconfirmed grid: ')));
  assert.ok(!w40('K8ZZM', '20M').some((t) => t.startsWith('Unconfirmed')), 'on 20 m the grid and Ohio are confirmed on both');
  // LoTW on one band and QRZ on another: each has confirmed the grid, so it is confirmed in general
  const split = () => {
    const log = setup();
    for (const [c, bd, f] of [['W8ZZQ', '20M', '14.075'], ['W8ZZR', '40M', '7.074']] as const) qso(log, c, { DXCC: '291', STATE: 'OH', GRIDSQUARE: 'EN80', BAND: bd, FREQ: f });
    log.db.prepare("UPDATE qsos SET lotw_qsl = 1 WHERE call = 'W8ZZQ'").run();
    log.db.prepare("UPDATE qsos SET qrz_confirmed_at = '2026-06-02T00:00:00Z' WHERE call = 'W8ZZR'").run();
    lookup(log, 'K8ZZM');
    return whyFor(log, 'K8ZZM', '20M', 'EN80');
  };
  assert.deepEqual(split().filter((w) => w.kind.startsWith('grid')).map((w) => [w.kind, w.short]), [['grid-band-confirm', 'Unconfirmed grid 20m: EN80 (QRZ)']]);
});

const cand = (call: string, o: Partial<Candidate> = {}): Candidate => ({ call, seq: 1, hears: null, why: [], missed: 0, callsUs: false, ...o });
const h = (kind: 'them' | 'neighbor' | 'area' | 'weak', strength: number) => ({ kind, strength, snr: -12, agoMin: 6, text: kind === 'weak' ? 'only a guess: you copy them at -10' : 'heard you 6 min ago at -12' });
const japan = [{ kind: 'entity' as const, text: 'New country: Japan', big: true }];

test('best: needed with real evidence first, otherwise the likeliest answer', () => {
  const easy = cand('K9ZZA', { hears: h('them', 0.95) });
  assert.equal(pickBest([easy, cand('JA1ZZC', { hears: h('neighbor', 0.6), why: japan })])!.call, 'JA1ZZC');
  // a new DXCC, zone or state goes first however unlikely (the owner, 2026-12-15); it was 'a guess is no evidence'
  assert.equal(pickBest([easy, cand('JA1ZZC', { hears: h('weak', 0.25), why: japan })])!.call, 'JA1ZZC', 'a new DXCC on a guess');
  assert.equal(pickBest([easy, cand('W8ZZD', { hears: h('them', 0.7) })])!.call, 'K9ZZA');
  assert.equal(pickBest([easy, cand('W8ZZD', { callsUs: true })])!.call, 'W8ZZD', 'calling us is the surest');
  assert.equal(pickBest([easy, cand('F5ZZX', { hears: h('area', 0.4), why: [{ kind: 'call', text: 'New call', big: false }] })])!.call, 'K9ZZA', 'a new call is no award');
  assert.equal(pickBest([cand('W8ZZD', { hears: h('weak', 0.1) })]), null, 'nobody stands out');
  assert.equal(pickBest([]), null);
  assert.equal(pickBest([cand('JA1ZZC', { hears: h('them', 0.95), why: japan })])!.reason, 'New country: Japan, heard you 6 min ago at -12');
  // a caller comes before even a new country, receivers near them are no evidence, and a hopeless one is dropped
  assert.equal(pickBest([cand('W8ZZD', { callsUs: true }), cand('JA1ZZC', { hears: h('them', 0.95), why: japan })])!.call, 'W8ZZD');
  assert.equal(pickBest([easy, cand('JA1ZZC', { hears: h('area', 0.5), why: japan })])!.call, 'JA1ZZC');
  assert.equal(pickBest([cand('JA1ZZC', { hears: h('them', 0.95), why: japan, missed: 8 })]), null);
  assert.ok(score(cand('A', { hears: h('them', 0.95), missed: 3 })) < score(cand('A', { hears: h('them', 0.95) })));
});

test('best: only a decode that can be answered, never during a contact', () => {
  const log = setup(), s = station(log), now = Date.now();
  for (const c of ['K9ZZA', 'W8ZZD', 'F5ZZX', 'DL1ZZB', 'W1ZZK', 'JA1ZZC']) heardBy(log, c, '', 5, -10);
  qso(log, 'F5ZZX');
  s.decode('CQ K9ZZA EN51', { at: now - P });
  assert.equal(s.ask().best!.call, 'K9ZZA');
  assert.equal(s.ask().best!.seq, s.inst.decodes.at(-1)!.seq);
  s.decode('W5ZZQ K9ZZA -04', { at: now });
  assert.equal(s.ask().best, null, 'working someone');
  s.decode('CQ F5ZZX JN18', { at: now });
  assert.equal(s.ask().best, null, 'worked on this band');
  s.decode(`${ME} F5ZZX JN18`, { at: now });
  assert.equal(s.ask().best, null, 'worked from where it is now: not even when it calls us (2026-12-17)');
  s.decode(`${ME} F5ZZX 73`, { at: now });
  assert.equal(s.ask().best, null, 'a 73 opens nothing');
  s.decode('CQ AS DL1ZZB JO31', { at: now });
  assert.equal(s.ask().best, null, 'a CQ for Asia');
  s.decode('CQ W8ZZD EN82', { at: now, isNew: false });
  assert.equal(s.ask().best, null, 'a replayed line');
  s.decode('CQ W1ZZK FN42', { at: now - 5 * P });
  assert.equal(s.ask().best, null, 'too old');
  log.db.prepare("INSERT INTO digital_tries (id, until, call, band, mode, tries, outcome, cause, text, confidence, cold, answered, heard) VALUES (?, ?, 'JA1ZZC', '20M', 'FT8', 2, 'no-answer', 'unknown', '', 'unknown', 1, 0, 0)").run(now - 300_000, now - 280_000);
  s.decode('CQ JA1ZZC PM95', { at: now });
  const a = s.ask();
  assert.equal(a.best, null, 'given up on five minutes ago');
  assert.equal(a.calls.JA1ZZC!.missed, 2);
  log.db.exec('DELETE FROM digital_tries');
  assert.equal(s.ask().best!.call, 'JA1ZZC');
  s.status({ txEnabled: true, txMessage: `CQ ${ME} DM79` });
  assert.equal(s.ask().best!.call, 'JA1ZZC', 'a CQ can be dropped for it');
  s.status({ txEnabled: true, dxCall: 'W8ZZD', txMessage: `W8ZZD ${ME} DM79` });
  assert.equal(s.ask().best, null, 'a contact is on');
});

test('advice: a grid confirmed on another band is suggested only by the last step of Looking for', () => {
  const log = setup();
  for (const [c, bd, f] of [['W8ZZQ', '20M', '14.075'], ['W8ZZR', '40M', '7.074']] as const) qso(log, c, { DXCC: '291', STATE: 'OH', GRIDSQUARE: 'EN80', BAND: bd, FREQ: f });
  log.db.prepare("UPDATE qsos SET lotw_qsl = 1, qrz_confirmed_at = '2026-06-02T00:00:00Z' WHERE call = 'W8ZZQ'").run();
  log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES ('K8ZZM', 'qrz', ?, 1, ?)").run(new Date().toISOString(), JSON.stringify({ fields: { state: 'OH', dxcc: 291 } }));
  const s = station(log);
  s.status({ dialHz: 7_074_000 });
  s.decode('CQ K8ZZM EN80');
  const ask = (only: Only[]) => { forget(log); return advice(cfg, log, undefined, only); };
  assert.deepEqual(ask([]).calls.K8ZZM!.why.map((w) => w.kind), ['grid-band-confirm', 'call'], 'the row still says it');
  assert.equal(ask(['award']).best, null, 'New or unconfirmed: confirmed in general, so not suggested');
  assert.equal(ask(['award', 'gridband']).best, null);
  assert.notEqual(ask(['award']).calls.K8ZZM!.tier, 'worth');
  const wide = ask(['award', 'gridconfirm']);
  assert.equal(wide.best?.call, 'K8ZZM');
  assert.equal(wide.calls.K8ZZM!.tier, 'worth');
});

test('advice: no WSJT-X, and no frequency, are empty and not an error', () => {
  const log = setup();
  const a = advice(cfg, log);
  assert.deepEqual([a.instance, a.band, a.calls, a.best, a.qso, a.session], [null, '', {}, null, null, null]);
  const s = station(log);
  s.status({ dialHz: 0 });
  s.decode('CQ K9ZZA EN51');
  const b = s.ask();
  assert.deepEqual([b.instance, b.band, b.calls, b.best], ['WSJT-X', '', {}, null]);
  assert.equal('lotw' in (s.ask().calls.K9ZZA ?? {}), false);
});

// ── the contact under way ───────────────────────────────────────────────────────────────────────────────────

/** Runs a script of periods on a fake clock: t(n) is the n-th period from a start two minutes ago or so. */
function onAir(log: Log, t: TestContext) {
  const t0 = Math.floor(Date.now() / P) * P;
  t.mock.timers.enable({ apis: ['Date'], now: t0 });
  const s = station(log), set = (ms: number) => t.mock.timers.setTime(ms);
  log.setState('wsjtx.tries', '3');
  const at = (n: number, ms = 0) => { set(t0 + n * P + ms); s.status(); };
  /** We send a message in period n. */
  const say = (n: number, m: string, o: { off?: boolean } = {}) => {
    set(t0 + n * P + 300); s.status({ txEnabled: true, transmitting: true, dxCall: read(m).to ?? '', txMessage: m });
    set(t0 + n * P + 12_900); s.status({ transmitting: false, txEnabled: !o.off });
  };
  const hear = (n: number, m: string) => { set(t0 + n * P + 13_500); s.decode(m, { at: t0 + n * P }); };
  return { ...s, at, say, hear, t0, q: () => s.ask().qso };
}

test('strip: a contact from the first call to the log', (t) => {
  const log = setup(), o = onAir(log, t);
  assert.equal(o.q(), null);
  o.status({ txEnabled: true, dxCall: 'K9ZZA', txMessage: `K9ZZA ${ME} DM79` });
  assert.deepEqual([o.q()!.stage, o.q()!.step, o.q()!.now], ['calling', 0, 'Your call goes out next']);
  o.say(0, `K9ZZA ${ME} DM79`);
  let q = o.q()!;
  assert.deepEqual([q.call, q.stage, q.step, q.now, q.next, q.tries, q.triesLimit], ['K9ZZA', 'calling', 1, 'Waiting for their answer', '2 more calls, then transmit stops', 1, 3]);
  o.hear(1, `${ME} K9ZZA -12`);
  o.status({ txMessage: `K9ZZA ${ME} R-10` });
  q = o.q()!;
  assert.deepEqual([q.stage, q.step, q.now, q.canLog], ['answered', 2, 'Your report goes out next', false]);
  assert.equal(q.hears!.kind, 'them');
  o.at(2, 300); o.status({ transmitting: true });
  assert.deepEqual([o.q()!.stage, o.q()!.now, o.q()!.step], ['reports', 'Sending your report back', 3]);
  o.at(2, 12_900); o.status({ transmitting: false });
  assert.equal(o.q()!.now, 'Waiting for their RR73');
  o.hear(3, `${ME} K9ZZA RR73`);
  o.status({ txMessage: `K9ZZA ${ME} 73` });
  q = o.q()!;
  assert.deepEqual([q.stage, q.step, q.canLog, q.rescue], ['rogers', 4, false, null]);
  o.say(4, `K9ZZA ${ME} 73`, { off: true });
  q = o.q()!;
  assert.deepEqual([q.stage, q.step, q.now], ['done', 5, 'Done, but not logged yet']);
  const d = new Date(o.t0).toISOString(), f = (k: string, v: string) => `<${k}:${v.length}>${v} `;
  o.adif(f('CALL', 'K9ZZA') + f('MODE', 'FT8') + f('BAND', '20M') + f('QSO_DATE', d.slice(0, 10).replace(/-/g, '')) + f('TIME_ON', d.slice(11, 19).replace(/:/g, '')) + f('STATION_CALLSIGN', ME) + f('MY_GRIDSQUARE', live.grid) + '<EOR>');
  q = o.q()!;
  assert.deepEqual([q.stage, q.now, q.canLog], ['done', 'Done and logged', false]);
  o.at(14);
  assert.equal(o.q(), null, 'gone after a while');
});

test('strip: CQ, then a station that answers it', (t) => {
  const log = setup(), o = onAir(log, t);
  o.say(0, `CQ ${ME} DM79`);
  assert.deepEqual([o.q()!.stage, o.q()!.call, o.q()!.tries], ['cq', '', 1]);
  o.hear(1, `${ME} G4ZZF IO91`);
  o.status({ txMessage: `G4ZZF ${ME} -08`, dxCall: 'G4ZZF' });
  assert.deepEqual([o.q()!.call, o.q()!.now], ['G4ZZF', 'Your report goes out next']);
  o.say(2, `G4ZZF ${ME} -08`);
  assert.deepEqual([o.q()!.stage, o.q()!.step], ['reports', 2]);
  o.hear(3, `${ME} G4ZZF R-11`);
  o.status({ txEnabled: false }); o.at(4, 5000);
  assert.deepEqual([o.q()!.stage, o.q()!.canLog], ['stalled', true], 'they copied ours, we copied theirs');
});

test('strip: Call CQ clicked after a call shows the CQ at once, not the station before', (t) => {
  const log = setup(), o = onAir(log, t);
  o.say(0, `JA1ZZC ${ME} DM79`);
  assert.equal(o.q()!.call, 'JA1ZZC');
  o.at(1);
  o.inst.asked = { cq: true, call: null, at: Date.now() };
  assert.deepEqual([o.q()!.stage, o.q()!.call, o.q()!.now], ['cq', '', 'Your CQ goes out next']);
});

test('strip: a call nobody answers is no stall, and goes when transmit stops', (t) => {
  const log = setup(), o = onAir(log, t);
  o.say(0, `JA1ZZC ${ME} DM79`); o.say(2, `JA1ZZC ${ME} DM79`);
  assert.deepEqual([o.q()!.stage, o.q()!.tries, o.q()!.rescue], ['calling', 2, null]);
  o.status({ txEnabled: false }); o.at(8);
  assert.equal(o.q(), null);
});

test('strip: stalled when transmit goes off or they go quiet, with their last message to resume from', (t) => {
  const log = setup(), o = onAir(log, t);
  o.say(0, `EA5ZZE ${ME} DM79`);
  o.hear(1, `${ME} EA5ZZE -15`);
  const seq = o.inst.decodes.at(-1)!.seq;
  o.say(2, `EA5ZZE ${ME} R-15`);
  assert.equal(o.q()!.stage, 'reports');
  o.say(4, `EA5ZZE ${ME} R-15`); o.say(6, `EA5ZZE ${ME} R-15`);
  let q = o.q()!;
  assert.deepEqual([q.stage, q.now, q.rescue, q.canLog], ['stalled', 'Nothing heard since their report', null, false], 'still sending: nothing to resume');
  o.at(9); o.status({ txEnabled: false }); o.at(9, 9000);
  q = o.q()!;
  assert.equal(q.stage, 'stalled'); assert.deepEqual(q.rescue, { seq, message: `${ME} EA5ZZE -15` });
  o.hear(11, `${ME} EA5ZZE R-18`); o.at(12, 100);
  assert.equal(o.q()!.rescue!.message, `${ME} EA5ZZE R-18`, 'the newest one');
  o.decode(`CQ EA5ZZE IM98`, { at: o.t0 + 13 * P });
  assert.equal(o.q()!.rescue!.message, `${ME} EA5ZZE R-18`);
  o.hear(15, `${ME} EA5ZZE 73`);
  assert.notEqual(o.q()?.stage, 'stalled', 'a 73 ends it');
});

test('strip: an answer after we gave up can be picked up; on another band or after ten minutes it cannot', (t) => {
  const log = setup(), o = onAir(log, t);
  o.say(0, `W8ZZD ${ME} DM79`); o.status({ txEnabled: false });
  o.at(6); assert.equal(o.q(), null);
  o.hear(7, `${ME} W8ZZD -09`);
  o.at(8, 4000);
  assert.deepEqual([o.q()!.stage, o.q()!.now, o.q()!.rescue!.message], ['stalled', 'Stopped after their report: transmit is off', `${ME} W8ZZD -09`]);
  o.at(60); assert.equal(o.q(), null);
});

test('log by hand: a refusal does not undo the messages that were waiting to be saved', (t) => {
  const log = setup(), o = onAir(log, t);
  recordMessage(log, { at: o.t0, band: '20M', dial: 14_074_000, df: 900, mode: 'FT8', snr: -9, message: 'CQ W8ZZD EN82', call: 'W8ZZD' });
  assert.throws(() => logByHand(cfg, log, o.hub, 'K9ZZA'), /no contact with K9ZZA/);
  flush(log);
  assert.equal((log.db.prepare("SELECT COUNT(*) n FROM digital_messages WHERE call = 'W8ZZD'").get() as { n: number }).n, 1);
});

test('log by hand: what was exchanged, once', async (t) => {
  const log = setup(), o = onAir(log, t);
  const post = digital.routes!.find((r) => r.method === 'POST')!;
  const send = (call: unknown) => post.handle({ cfg, log, url: new URL('http://x/'), params: {}, body: async () => ({ call }) } as unknown as Ctx) as Promise<{ id?: number; status?: number; body?: { error: string } }>;
  assert.match((await send('K9ZZA')).body!.error, /no contact with K9ZZA/);
  assert.equal((await send('x')).status, 422);
  o.say(0, `K9ZZA ${ME} DM79`);
  o.hear(1, `${ME} K9ZZA -12`);
  o.say(2, `K9ZZA ${ME} R-10`);
  assert.match((await send('K9ZZA')).body!.error, /not exchanged both ways/, 'they may not have our report');
  o.decode('CQ K9ZZA EN51', { at: o.t0 - 2 * P });
  o.hear(3, `${ME} K9ZZA RR73`);
  o.status({ txEnabled: false }); o.at(4, 5000);
  const r = await send('k9zza');
  assert.ok(r.id, JSON.stringify(r));
  const row = log.qso(r.id!)!, f = JSON.parse(row.fields) as Record<string, string>;
  assert.deepEqual([row.call, row.band, row.mode, row.station, row.source], ['K9ZZA', '20M', 'FT8', live.id, 'wsjtx']);
  assert.deepEqual([f.RST_SENT, f.RST_RCVD, f.FREQ, f.GRIDSQUARE, f.MY_GRIDSQUARE], ['-10', '-12', '14.075300', 'EN51', live.grid]);
  assert.equal(Math.abs(Date.parse(row.ts) - (o.t0 + P)) < 2000, true, 'it starts at their first message to us');
  const again = await send('K9ZZA');
  assert.deepEqual([again.status, again.body!.error], [409, 'K9ZZA on 20m is already in the log']);
  assert.equal(log.qsos().length, 1);
  // WSJT-X logging the same contact a moment later adds no second one
  o.adif(`<CALL:5>K9ZZA <MODE:3>FT8 <BAND:3>20m <QSO_DATE:8>${f.QSO_DATE} <TIME_ON:6>${f.TIME_ON} <STATION_CALLSIGN:${ME.length}>${ME} <MY_GRIDSQUARE:6>${live.grid} <EOR>`);
  assert.equal(log.qsos().length, 1);
  assert.equal(o.q()!.canLog, false);
});

test('a contact they finished that WSJT-X never logged is logged by the server, once, after two periods (2026-12-16)', (t) => {
  const log = setup(), o = onAir(log, t);
  o.decode('CQ K9ZZA EN51', { at: o.t0 - 2 * P });
  o.say(0, `K9ZZA ${ME} DM79`); o.hear(1, `${ME} K9ZZA -12`); o.say(2, `K9ZZA ${ME} R-10`);
  o.hear(3, `${ME} K9ZZA RR73`);
  o.status({ txEnabled: false }); o.at(4, 1000);
  assert.deepEqual(logFinished(cfg, log, o.t0 + 4 * P + 1000), [], 'WSJT-X gets two periods to log it first');
  assert.equal(log.qsos().length, 0);
  o.at(7);
  // a log that cannot be read now: tried again, not forgotten
  log.db.exec('ALTER TABLE digital_messages RENAME TO away');
  assert.throws(() => logFinished(cfg, log, o.t0 + 7 * P), /digital_messages/);
  log.db.exec('ALTER TABLE away RENAME TO digital_messages');
  assert.deepEqual(logFinished(cfg, log, o.t0 + 7 * P), ['K9ZZA']);
  const f = JSON.parse(log.qsos()[0]!.fields) as Record<string, string>;
  assert.deepEqual([log.qsos().length, f.RST_SENT, f.RST_RCVD, f.GRIDSQUARE], [1, '-10', '-12', 'EN51']);
  assert.match(o.inst.notices.map((n) => n.text).join('|'), /K9ZZA sent RR73 but WSJT-X did not log the contact: logged it from the messages/);
  assert.deepEqual(logFinished(cfg, log, o.t0 + 8 * P), [], 'once');
  assert.equal(log.qsos().length, 1);
  // no reports both ways: no contact, nothing logged
  o.say(8, `W8ZZD ${ME} DM79`); o.hear(9, `${ME} W8ZZD RR73`); o.at(13);
  assert.deepEqual(logFinished(cfg, log, o.t0 + 13 * P), []);
  // one the operator discarded from the held list is left alone
  o.say(14, `K5ZZQ ${ME} DM79`); o.hear(15, `${ME} K5ZZQ -05`); o.say(16, `K5ZZQ ${ME} R-07`); o.hear(17, `${ME} K5ZZQ RR73`);
  discarded('K5ZZQ', '20M', o.t0 + 17 * P + 2000);
  o.at(21);
  assert.deepEqual(logFinished(cfg, log, o.t0 + 21 * P), []);
  assert.equal(log.qsos().length, 1);
});

test('log by hand: refused when no station profile takes it, and nothing is left behind', (t) => {
  const log = setup(), o = onAir(log, t);
  o.status({ deGrid: 'JO65' });
  o.say(0, `K9ZZA ${ME} -10`); o.hear(1, `${ME} K9ZZA R-12`);
  assert.throws(() => logByHand(cfg, log, o.hub, 'K9ZZA'), /no station profile/);
  assert.equal(log.qsos().length, 0);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM wsjtx_pending').get() as { n: number }).n, 0);
});

test('nothing here transmits: asking for advice sends WSJT-X nothing', (t) => {
  const log = setup(), o = onAir(log, t);
  o.say(0, `EA5ZZE ${ME} DM79`); o.hear(1, `${ME} EA5ZZE -15`);
  o.status({ txEnabled: false }); o.at(9);
  o.toWsjtx.length = 0;
  for (let i = 0; i < 5; i++) o.ask();
  assert.equal(o.q()!.stage, 'stalled');
  assert.equal(o.toWsjtx.length, 0);
});

// ── bands, offsets, session, review ─────────────────────────────────────────────────────────────────────────

test('bands: the last hour, in miles', () => {
  const log = setup(), now = Date.now();
  heardBy(log, 'K9ZZA', 'EN51', 5); heardBy(log, 'K9ZZA', 'EN51', 15); heardBy(log, 'G4ZZF', 'IO91', 30); heardBy(log, 'F5ZZX', 'JN18', 90); heardBy(log, 'W8ZZD', 'EN82', 10, -5, '40M');
  for (const [c, m] of [['K9ZZA', 5], ['W8ZZD', 6], ['W8ZZD', 7], ['W1ZZK', 90]] as const) log.db.prepare('INSERT INTO perf_rx (at, band, freq, mode, call, snr) VALUES (?, ?, ?, ?, ?, ?)').run(now - m * 60_000, '20M', 14_075_000, 'FT8', c, -9);
  const b = bandsNow(cfg, log, ME);
  assert.deepEqual(b.map((x) => [x.band, x.hearYou, x.youHear]), [['40M', 1, 0], ['20M', 2, 2]]);
  assert.match(b[1]!.far!, /^4,\d{3} miles \(G4ZZF\)$/);
});

test('quiet offsets: the widest gaps, and from our own periods when there are enough', () => {
  const log = setup(), s = station(log);
  const t = Math.floor(Date.now() / (2 * P)) * 2 * P - 4 * P;
  s.decode('CQ K9ZZA EN51', { at: t, df: 600 });
  assert.deepEqual(quietSpots(s.inst), [], 'too little decoded');
  for (let f = 400; f <= 2600; f += 60) if (f < 1400 || f > 1700) s.decode(`CQ K9Z${String.fromCharCode(65 + (f / 60) % 26)}A EN51`, { at: t, df: f });
  const q = quietSpots(s.inst);
  assert.equal(q.length >= 1, true);
  assert.ok(q[0]!.df >= 1450 && q[0]!.df <= 1650, `in the hole (${q[0]!.df})`);
  // a CQ moves off somebody else's frequency, and stays where it is clear
  s.inst.status!.txDf = 600; assert.equal(cqSpot(s.inst), q[0]!.df);
  s.inst.status!.txDf = q[0]!.df; assert.equal(cqSpot(s.inst), null);
  s.inst.status!.specialOp = 6; s.inst.status!.txDf = 600; assert.equal(cqSpot(s.inst), null, 'a special mode has its own rules');
  s.inst.status!.specialOp = 0;
  // answering a station heard in the other slot: these are the ones we would cover
  const heard = { timeMs: (t + P) % 86400_000, df: 620 };
  s.inst.status!.txDf = 620; assert.equal(answerSpot(s.inst, heard), q[0]!.df);
  s.inst.status!.txDf = q[0]!.df; assert.equal(answerSpot(s.inst, heard), null, 'clear already');
  assert.notEqual(answerSpot(s.inst, { ...heard, df: q[0]!.df }), null, 'never on the station\'s own frequency');
  s.inst.status!.dialHz = 5_357_000; s.inst.status!.txDf = 620; assert.equal(answerSpot(s.inst, heard), null, '60 m stays');
  s.inst.status!.dialHz = 14_074_000;
  // the other period is full there: it does not matter, we never transmit in it
  for (let f = 1400; f <= 1700; f += 30) s.decode(`CQ W${f % 10}ZZ${String.fromCharCode(65 + (f / 30) % 26)} EN51`, { at: t + P, df: f });
  s.inst.sent = [{ utc: new Date(t).toISOString().slice(11, 19).replace(/:/g, ''), message: 'CQ', df: 1300, at: '' }];
  assert.ok(quietSpots(s.inst)[0]!.df >= 1450);
  s.inst.sent = [];
  assert.ok(!quietSpots(s.inst).some((x) => x.df >= 1450 && x.df <= 1650));
});

test('quiet offsets: never above what we can hear', () => {
  const log = setup(), s = station(log), t = Math.floor(Date.now() / (2 * P)) * 2 * P - 4 * P;
  for (let f = 400; f <= 2400; f += 40) if (f < 1400 || f > 1520) s.decode(`CQ K9Z${String.fromCharCode(65 + (f / 40) % 26)}A EN51`, { at: t, df: f });
  // nothing decoded up there: deaf, not clear
  assert.ok(quietSpots(s.inst).every((x) => x.df + 50 <= 2400), JSON.stringify(quietSpots(s.inst)));
  const spot = quietSpots(s.inst)[0]!.df;
  s.inst.status!.txDf = 2550; assert.equal(cqSpot(s.inst), spot, 'and it leaves there');
  // once something is heard up there, it is a place like any other
  s.decode('CQ W8ZZD EN82', { at: t, df: 2900 });
  s.inst.status!.txDf = 2500; assert.equal(cqSpot(s.inst), null);
});

test('session: since the last two hours of nothing', () => {
  const log = setup(), now = Date.now();
  assert.equal(sessionNow(log), null);
  tx(log, now - 5 * 3600_000, `K9ZZA ${ME} DM79`); tx(log, now - 3600_000, `W8ZZD ${ME} DM79`); tx(log, now - 60_000, `K9ZZA ${ME} DM79`);
  const d = new Date(now - 1800_000).toISOString();
  qso(log, 'F5ZZX'); // long ago: France is not new
  for (const c of ['F6ZZB', 'JA1ZZC']) qso(log, c, { QSO_DATE: d.slice(0, 10).replace(/-/g, ''), TIME_ON: d.slice(11, 19).replace(/:/g, '') });
  log.db.prepare("INSERT INTO digital_tries (id, until, call, band, mode, tries, outcome, cause, text, confidence, cold, answered, heard) VALUES (?, ?, 'W8ZZD', '20M', 'FT8', 1, 'no-answer', 'unknown', '', 'unknown', 1, 0, 0)").run(now - 3600_000, now - 3580_000);
  const s = sessionNow(log)!;
  assert.equal(Date.parse(s.since), now - 3600_000);
  assert.deepEqual([s.qsos, s.perHour, s.called, s.unanswered, s.newOnes], [2, 2, 1, 1, 1]);
  assert.equal(sessionNow(log, now + 3 * 3600_000), null);
});

test('review: needed, decoded twice, not worked; the hours only when three days show them', () => {
  const log = setup(), now = Math.floor(Date.now() / 3600_000) * 3600_000 + 600_000;
  qso(log, 'F5ZZX', { DXCC: '227' });
  for (const c of ['JA1ZZC', 'F5ZZX', ME]) { msg(log, now - 60_000, `CQ ${c} PM95`); msg(log, now - 120_000, `CQ ${c} PM95`); }
  msg(log, now - 60_000, 'CQ ZL1ZZ RF70');
  heardBy(log, 'JA1ZZC', 'PM95', 3, -20);
  let r = review(log, ME, 1, now);
  assert.deepEqual(r.items.map((i) => [i.call, i.why, i.times, i.hears, i.usually]), [['JA1ZZC', 'New DXCC: Japan', 2, 'heard you at -20', null]]);
  for (const d of [1, 2]) msg(log, now - d * 86400_000, 'CQ JA1ZZC PM95');
  r = review(log, ME, 1, now);
  const hr = new Date(now - 60_000).getUTCHours(), p = (x: number) => String(x % 24).padStart(2, '0');
  assert.equal(r.items[0]!.usually, `${p(hr)} to ${p(hr + 1)} UTC`);
  assert.equal(usualHours(log, 'ZL1ZZ', '20M', now), null);
});

// ── LoTW users ──────────────────────────────────────────────────────────────────────────────────────────────

test('LoTW list: absent until loaded, then the date or null; a failure stays silent', async () => {
  const log = setup();
  assert.equal(lotwOf(log, 'K9ZZA'), undefined);
  assert.deepEqual(parseUsers('K9ZZA,2026-11-30,12:00:00\r\nnot a line\n"W8ZZD","2020-01-02","01:02:03"\n'), [['K9ZZA', '2026-11-30'], ['W8ZZD', '2020-01-02']]);
  await assert.rejects(refreshUsers(log, { fetch: (async () => new Response('busy', { status: 503 })) as typeof fetch }));
  await assert.rejects(refreshUsers(log, { fetch: (async () => new Response('<html>')) as typeof fetch }), /only 0/);
  assert.equal(lotwOf(log, 'K9ZZA'), undefined);
  const f = (async () => new Response('K9ZZA,2026-11-30,12:00:00\nW8ZZD,2020-01-02,01:02:03\n')) as typeof fetch;
  assert.equal(await refreshUsers(log, { fetch: f, min: 2 }), 2);
  assert.deepEqual({ ...lotwOf(log, 'K9ZZA') }, { last: '2026-11-30' });
  assert.equal(lotwOf(log, 'K9ZZA/P')!.last, '2026-11-30');
  assert.equal(lotwOf(log, 'JA1ZZC'), null);
  assert.equal(await refreshUsers(log, { fetch: f, min: 2 }), 'fresh', 'weekly');
});

// ── the live feed ───────────────────────────────────────────────────────────────────────────────────────────

const pub = (topic: string, payload: string) => { const t = Buffer.from(topic); return packet(0x30, Buffer.concat([Buffer.from([t.length >> 8, t.length & 255]), t, Buffer.from(payload)])); };
const spot = (o: object = {}) => JSON.stringify({ sq: 1, f: 14_075_528, md: 'FT8', rp: -7, t: Math.floor(Date.now() / 1000), sc: ME, sl: live.grid, rc: 'K9ZZA', rl: 'EN51', sa: 291, ra: 291, b: '20m', ...o });

test('mqtt: packets survive being cut anywhere, long ones too; nonsense is refused', () => {
  const long = 'x'.repeat(300), bytes = Buffer.concat([packet(0x20, Buffer.from([0, 0])), pub('a/b', 'hello'), pub('c', long), packet(0xd0)]);
  for (const size of [1, 2, 3, 7, 1000]) {
    const p = new Parser(), got: string[] = [];
    for (let i = 0; i < bytes.length; i += size) for (const x of p.push(bytes.subarray(i, i + size))) { const m = x.type === 3 ? publish(x.flags, x.body) : null; got.push(m ? `${m.topic}=${m.payload.toString().length}` : `#${x.type}`); }
    assert.deepEqual(got, ['#2', 'a/b=5', 'c=300', '#13'], `in pieces of ${size}`);
  }
  assert.throws(() => new Parser().push(Buffer.from([0x30, 0xff, 0xff, 0xff, 0xff, 1])), /length/);
  assert.throws(() => new Parser().push(Buffer.from([0x30, 0xff, 0xff, 0x7f])), /bytes/);
  assert.equal(publish(0, Buffer.from([0, 9, 1])), null);
  assert.deepEqual([...connectPacket('x').subarray(0, 12)], [0x10, 13, 0, 4, 0x4d, 0x51, 0x54, 0x54, 4, 2, 0, 60]);
  assert.deepEqual([...subscribePacket(['a/#'])], [0x82, 8, 0, 1, 0, 3, 0x61, 0x2f, 0x23, 0]);
  assert.deepEqual(liveTopics('N0CALL/P', 'DM79wa'), ['pskr/filter/v2/+/+/N0CALL.P/#', 'pskr/filter/v2/+/FT8/+/+/DM79/#', 'pskr/filter/v2/+/FT4/+/+/DM79/#']);
  assert.deepEqual(liveTopics('', 'DM79'), [], 'never the whole feed');
});

test('mqtt: subscribes, takes messages, and comes back after the broker drops it', async (t) => {
  const seen: string[] = [], socks: Socket[] = []; let conns = 0;
  const broker = createServer((s) => {
    conns++; socks.push(s); s.on('error', () => {});
    const p = new Parser();
    s.on('data', (d) => { for (const x of p.push(d)) {
      if (x.type === 1) s.write(packet(0x20, Buffer.from([0, 0])));
      if (x.type === 8) { seen.push(x.body.toString('utf8', 4, x.body.length - 1)); s.write(packet(0x90, Buffer.from([0, 1, 0]))); s.write(pub('t', `n${conns}`)); if (conns === 1) setTimeout(() => s.destroy(), 20); }
    } });
  });
  await new Promise<void>((r) => broker.listen(0, '127.0.0.1', r));
  const got: string[] = [];
  const sub = subscribe({ host: '127.0.0.1', port: (broker.address() as { port: number }).port, clientId: () => 'test', topics: () => ['pskr/x/#'], onMessage: (_, b) => { got.push(b.toString()); if (got.length === 1) throw new Error('bad'); }, minMs: 20, maxMs: 100 });
  t.after(() => { sub.stop(); for (const s of socks) s.destroy(); broker.close(); });
  await until(() => got.length === 2);
  assert.deepEqual([got, seen, sub.state.connected], [['n1', 'n2'], ['pskr/x/#', 'pskr/x/#'], true]);
  sub.stop();
  assert.equal(sub.state.connected, false);
  await new Promise((r) => setTimeout(r, 150));
  assert.equal(conns, 2, 'stopped for good');
});

test('mqtt: a broker that refuses or is not there is only an error', async (t) => {
  const broker = createServer((s) => { s.on('error', () => {}); s.on('data', () => s.write(packet(0x20, Buffer.from([0, 5])))); });
  await new Promise<void>((r) => broker.listen(0, '127.0.0.1', r));
  const port = (broker.address() as { port: number }).port;
  const sub = subscribe({ host: '127.0.0.1', port, clientId: () => 'x', topics: () => ['a'], onMessage: () => {}, minMs: 60_000 });
  t.after(() => { sub.stop(); broker.close(); });
  await until(() => sub.state.error);
  assert.match(sub.state.error!, /refused \(code 5\)/);
  broker.close();
  const none = subscribe({ host: '127.0.0.1', port: 1, clientId: () => 'x', topics: () => ['a'], onMessage: () => {}, minMs: 60_000 });
  t.after(none.stop);
  await until(() => none.state.error);
  assert.equal(none.state.tries, 1, 'it waits before the next try');
});

test('live feed: our reports and our neighbours land in the same tables; everything else is dropped', () => {
  const log = setup();
  assert.equal(storeSpot(log, ME, live.grid, spot()), 'own');
  assert.equal(storeSpot(log, ME, live.grid, spot()), 'own');
  const own = log.db.prepare('SELECT rx_call, rx_grid, freq, band, mode, snr, dxcc FROM psk_reports').all() as Record<string, unknown>[];
  assert.deepEqual(own.map((r) => ({ ...r })), [{ rx_call: 'K9ZZA', rx_grid: 'EN51', freq: 14_075_528, band: '20M', mode: 'FT8', snr: -7, dxcc: 'United States' }], 'stored once');
  const near = { sc: 'K9NBR', sl: 'DM79xx', rc: 'JA1ZZC', rl: 'PM95' };
  assert.equal(storeSpot(log, ME, live.grid, spot(near)), null, 'we are not on that band');
  log.db.prepare('INSERT INTO perf_rx (at, band, freq, mode, call, snr) VALUES (?, ?, ?, ?, ?, ?)').run(Date.now(), '20M', 14_075_000, 'FT8', 'W8ZZD', -9);
  assert.equal(storeSpot(log, ME, live.grid, spot(near), Date.now() + 60_000), 'neighbour');
  assert.equal(hearsFor(evidence(log, ME, '20M'), 'JA1ZZC', null, -10)!.kind, 'neighbor');
  for (const bad of ['', '[]', 'null', '{"sc":1}', spot({ t: 5 }), spot({ f: 'x' }), spot({ f: 99_000_000 }), spot({ rc: "'; DROP" }), spot({ sc: 'K1FAR', sl: 'FN42' })])
    assert.equal(storeSpot(log, ME, live.grid, bad, Date.now() + 60_000), null, bad);
});

test('live feed: a burst of more than 300 reports is kept whole, also when the log is busy', () => {
  const log = setup();
  const many = Array.from({ length: 750 }, (_, i) => spot({ rc: `K9${String.fromCharCode(65 + (i % 26), 65 + (Math.floor(i / 26) % 26), 65 + Math.floor(i / 676))}` }));
  const n = () => (log.db.prepare('SELECT COUNT(*) n FROM psk_reports').get() as { n: number }).n;
  const queue = [...many];
  const exec = log.db.exec.bind(log.db);
  log.db.exec = () => { throw Object.assign(new Error('database is locked'), { code: 'ERR_SQLITE_ERROR', errcode: 5 }); };
  storeQueue(log, ME, live.grid, queue);
  log.db.exec = exec;
  assert.equal(queue.length, 750, 'a busy log: all of it waits');
  assert.equal(n(), 0);
  storeQueue(log, ME, live.grid, queue);
  assert.equal(queue.length, 0);
  assert.equal(n(), 750);
});

test('rank: worth tiers and "can probably hear you" (the owner, 2026-12-15)', () => {
  const W = (kind: Why['kind'], big = false, weak?: 'none'): Why => ({ kind, text: kind, big, ...(weak ? { weak } : {}) });
  const t = (o: Partial<Parameters<typeof tierOf>[0]>) => tierOf({ why: [], missed: 0, callsUs: false, workedOnBand: false, ...o });
  assert.equal(t({ why: [W('entity', true)], chance: 0.1 }), 'must', 'a new DXCC is a must, however unlikely');
  assert.equal(t({ why: [W('entity', true)], workedOnBand: true }), 'skip');
  assert.equal(t({ why: [W('state-confirm')], chance: 0.3 }), 'worth');
  assert.equal(t({ why: [W('state-confirm', false, 'none')], chance: 0.3 }), 'plain', 'a weak reason is no reason');
  assert.equal(t({ chance: 0.55 }), 'worth'); assert.equal(t({ chance: 0.35 }), 'plain'); assert.equal(t({ chance: 0.2 }), 'skip');
  assert.equal(t({ chance: 0.6, missed: 2 }), 'skip', 'missed twice today');
  assert.equal(t({ callsUs: true, workedOnBand: true }), 'worth', 'calling us is never a skip');
  // a needed station with a 45% chance and no report now beats a nothing-new one at 55%
  const japan = [W('entity', true)];
  assert.equal(pickBest([cand('W8ZZD', { chance: 0.55 }), cand('JA1ZZC', { why: japan, chance: 0.45 })])!.call, 'JA1ZZC');
  assert.equal(pickBest([cand('W8ZZD', { chance: 0.55 }), cand('JA1ZZC', { why: japan, chance: 0.2 })])!.call, 'JA1ZZC', 'a new DXCC goes first however unlikely');
  assert.equal(pickBest([cand('W8ZZD', { chance: 0.55 }), cand('JA1ZZC', { why: japan, chance: 0.05 })])!.call, 'JA1ZZC', 'even under the floor');
  assert.equal(pickBest([cand('W8ZZD', { chance: 0.55 }), cand('K8ZZI', { why: [W('state-confirm')], chance: 0.3 })])!.call, 'W8ZZD', 'an unconfirmed one under 40% does not');
  assert.equal(pickBest([cand('K8ZZI', { why: [W('entity-confirm')], chance: 0.9, hears: { kind: 'them', snr: -5, agoMin: 1, text: 'heard you', strength: 1 } }), cand('JA1ZZC', { why: japan, chance: 0.3 })])!.call, 'JA1ZZC', 'a new one beats a sure unconfirmed one');
  assert.equal(pickBest([cand('W8ZZD', { callsUs: true }), cand('JA1ZZC', { why: japan, chance: 0.9 })])!.call, 'W8ZZD', 'a caller still comes first');
  assert.equal(pickBest([cand('W8ZZD', { chance: 0.55, hears: { kind: 'area', snr: null, agoMin: 2, text: '33 stations within 250 miles of them heard you', strength: 0.3 } })])!.reason, 'Calling CQ', 'receivers near them are not quoted');
});

test('grids: only as a station sent them on the air, never from a callbook (the owner, 2026-12-15)', () => {
  const log = setup(), t = Date.now() - 3_600_000;
  log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)").run('K9ZZA', new Date().toISOString(), JSON.stringify({ fields: { state: 'IL', dxcc: 291, grid: 'EN51' } }));
  assert.equal(lastGrid(log, 'K9ZZA', t), null, 'a callbook grid is no grid');
  msg(log, t, 'CQ K9ZZA EM48'); msg(log, t + P, 'W8ZZD K9ZZA R-05'); msg(log, t + 2 * P, 'W8ZZD K9ZZA RR73');
  msg(log, t, 'K5ZZQ W8ZZD R EN82'); msg(log, t + P, 'K5ZZQ W8ZZD RR73');
  flush(log);
  assert.equal(lastGrid(log, 'K9ZZA', t + 600_000), 'EM48', 'the CQ before its RR73, which only looks like a grid');
  assert.equal(lastGrid(log, 'W8ZZD', t + 600_000), 'EN82', 'an R with the grid');
  assert.equal(lastGrid(log, 'K9ZZA', t + 600_000 + 1), 'EM48', 'asked again from memory');
});

test('tries: a tail-end is marked, said plainly, and counted apart (the owner, 2026-12-15)', () => {
  // K9ZZA ends its contact with K5ZZQ the period before our first call
  const r = tryOf({ heard: [[-1, 'K5ZZQ K9ZZA RR73']] })!;
  assert.deepEqual([r.tail, r.outcome, r.text], [true, 'no-answer', 'They were not heard again after their contact.']);
  assert.equal(tryOf({ heard: [[-1, 'K5ZZQ K9ZZA 73'], [1, 'CQ W8ZZD EN82'], [3, 'K4ZZG K9ZZA EM73']] })!.tail, true, 'a 73 too');
  assert.equal(tryOf({ heard: [[-6, 'K5ZZQ K9ZZA RR73']] })!.tail, false, 'too long before our call');
  assert.equal(tryOf({ heard: [[-1, 'CQ K9ZZA EN51']] })!.tail, false, 'a CQ is no tail');
  assert.match(tryOf({ heard: [] })!.text, /not known why/i, 'not a tail: as before');
  const log = setup(), t0 = Math.floor((Date.now() - 600_000) / P) * P;
  msg(log, t0 - 40 * P, 'CQ W0ZZZ DM79'); msg(log, t0 - P, 'K5ZZQ K9ZZA RR73');
  tx(log, t0 + 500, `K9ZZA ${ME} DM79`); tx(log, t0 + P + 500, `K9ZZA ${ME} -10`);
  msg(log, t0 + P / 2, `${ME} K9ZZA -06`); msg(log, t0 + 2 * P, `${ME} K9ZZA RR73`);
  qso(log, 'K9ZZA', { QSO_DATE: new Date(t0).toISOString().slice(0, 10).replace(/-/g, ''), TIME_ON: new Date(t0).toISOString().slice(11, 19).replace(/:/g, '') });
  settle(log, ctx);
  assert.deepEqual(odds(log).tails, { n: 1, worked: 1 });
  // a table from before: the column is added and old tail-ends found from the messages kept
  log.db.exec('UPDATE digital_tries SET tail = 0');
  assert.equal(markTails(log, ME), 1);
});

test('log: a tail-end logged with no grid gets the one the station sent on the air (2026-12-15)', () => {
  const log = setup(), at = Date.parse('2026-12-15T17:41:15Z');
  msg(log, at, 'K5ZZQ K9ZZA EM48'); msg(log, at + 2 * P, 'K5ZZQ K9ZZA 73');
  const rec = (o: Record<string, string> = {}) => ({ CALL: 'K9ZZA', BAND: '20M', QSO_DATE: '20261215', TIME_ON: '174300', TIME_OFF: '174345', ...o });
  const a = rec(); stampGrid(log, a); assert.equal(a.GRIDSQUARE, 'EM48');
  const b = rec({ GRIDSQUARE: 'EM49' }); stampGrid(log, b); assert.equal(b.GRIDSQUARE, 'EM49', 'WSJT-X had one: kept');
  const c = rec({ BAND: '40M' }); stampGrid(log, c); assert.equal(c.GRIDSQUARE, 'EM48', 'another band');
  const e = rec({ TIME_ON: '190000', TIME_OFF: '190030' }); stampGrid(log, e); assert.equal(e.GRIDSQUARE, 'EM48', 'over an hour old');
  const d = rec({ TIME_ON: '210000', TIME_OFF: '210030' }); stampGrid(log, d); assert.equal(d.GRIDSQUARE, undefined, 'over 3 hours old');
});
