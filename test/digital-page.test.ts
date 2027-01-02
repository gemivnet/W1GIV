// What the Digital page decides: which rows can be answered, who a click would drop, what a row says, when it sounds.
import test from 'node:test';
import assert from 'node:assert/strict';
import { awardChips, busyWith, txEnabledText, callerDecode, cqText, forAbout, localQso, passes, pickQso, rowAction, rowChips, rowColor, rowCtx, rowTier, storedFilters, TIER_RANK, unfinished, type Filters, waitingCallers, workedHere, workingNow } from '../web/src/components/digital/logic.ts';
import { ALERT_KINDS, AlertGate, claim, TONES, type Claims } from '../web/src/alerts.ts';
import { newStations, type NewOptions } from '../web/src/components/digital/newStations.ts';
import { freeTextSaid } from '../web/src/components/WsjtxPanel.tsx';
import { recentPeriods } from '../web/src/components/digital/BandActivity.tsx';
import { waitsForNext, type WDecode, type WInstance, type WStatus } from '../web/src/api/wsjtx.ts';

const NOW = Date.parse('2026-12-10T15:00:20Z'), ME = 'N0CALL';
const iso = (s: number) => new Date(NOW + s * 1000).toISOString();
let seq = 0;
/** A decode of the period that began `s` seconds ago. */
const dec = (message: string, s: number, o: Partial<WDecode> = {}): WDecode => {
  const t = new Date(NOW - s * 1000), w = message.split(' ');
  const cq = w[0] === 'CQ';
  return { seq: ++seq, isNew: true, utc: t.toISOString().slice(11, 19).replace(/:/g, ''), at: new Date(t.getTime() + 14_000).toISOString(), snr: -10, dt: 0.1, df: 1000, mode: '~', message, lowConfidence: false,
    cq, call: cq ? w.find((x, i) => i > 0 && /\d/.test(x))! : w[1]!, grid: null, toMe: w[0] === ME, needed: 'call', band: '20M', ...o };
};
const status = (o: Partial<WStatus> = {}): WStatus => ({ dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: false, rxDf: 1500, txDf: 1500, deCall: ME, deGrid: 'DM79', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: '', txMessage: '', ...o });
const inst = (decodes: WDecode[] = [], o: Partial<WInstance> = {}): WInstance => ({ id: 'X', address: '', version: '', lastSeen: '', online: true, status: status(), band: '20M', decodes, lastSeq: seq, logged: [], tries: null, notice: null, meter: null, periodS: 15, ...o });
const act = (d: WDecode, i: WInstance, stalled: string | null = null) => rowAction(d, rowCtx(i, NOW, stalled));

test('digital: a CQ and a call to us can be answered, also after the deadline; a late R-report, RR73 or 73 cannot', () => {
  for (const [m, want] of [['CQ K9ZZA EN51', 'answer'], [`${ME} K9ZZA EN51`, 'answer'], [`${ME} K9ZZA -12`, 'answer'], [`${ME} K9ZZA R-12`, null], [`${ME} K9ZZA RR73`, null], [`${ME} K9ZZA 73`, null], ['K5ZZQ K9ZZA -09', null]] as const) {
    const d = dec(m, 20);
    assert.equal(act(d, inst([d])), want, m);
    const old = dec(m, 80);
    assert.equal(act(old, inst([old])), want, `${m}, four periods on`);
  }
  const cqAs = dec('CQ AS K9ZZA EN51', 20, { notForMe: 'CQ AS: only AS stations' });
  assert.equal(act(cqAs, inst([cqAs])), null);
  const d = dec('CQ K9ZZA EN51', 20);
  assert.equal(act(d, inst([d], { online: false })), null, 'WSJT-X gone');
});

test('digital: a station left for another that sends its R-report can be answered, until our RR73 has gone out', () => {
  const s = (message: string, ago: number) => ({ utc: '', message, df: 1000, at: iso(-ago) });
  const d = dec(`${ME} K9ZZA R-07`, 20), callers = [{ call: 'K9ZZA', at: d.at, utc: d.utc, snr: -7, message: d.message }];
  const left = inst([d], { sent: [s(`K9ZZA ${ME} -12`, 65), s(`K5ZZQ ${ME} -07`, 35)], callers });
  assert.equal(act(d, left), 'answer');
  assert.deepEqual(waitingCallers(left, 'K5ZZQ', 600_000, NOW).map((c) => c.call), ['K9ZZA']);
  assert.equal(callerDecode(left, 'K9ZZA', rowCtx(left, NOW, null))?.seq, d.seq);
  const on = inst([d], { sent: [s(`K9ZZA ${ME} -12`, 35)], callers });
  assert.equal(act(d, on), null, 'the contact that is on goes on by itself');
  assert.equal(waitingCallers(on, null, 600_000, NOW).length, 0);
  const back = inst([d], { status: status({ txEnabled: true, txMessage: `CQ ${ME} DM79` }), asked: { cq: false, call: 'K9ZZA', at: iso(-3) }, sent: [s(`K9ZZA ${ME} -12`, 65), s(`CQ ${ME} DM79`, 5)], callers });
  assert.equal(act(d, back), null, 'the server is answering it already');
  const late = { ...d, at: iso(-4) };
  assert.equal(act(late, inst([late], { sent: [s(`K9ZZA ${ME} RR73`, 5), s(`CQ ${ME} DM79`, 1)], callers })), null, 'decoded late: our RR73 is the answer to it');
  const done = inst([d], { sent: [s(`K9ZZA ${ME} RR73`, 5), s(`CQ ${ME} DM79`, 1)], callers });
  assert.equal(act(d, done), null, 'our RR73 went out after it');
});

test('digital: a message from long ago is not answered, one WSJT-X sent again goes stale sooner', () => {
  const a = dec('CQ K9ZZA EN51', 700), b = dec('CQ K9ZZA EN51', 200, { isNew: false }), c = dec('CQ K9ZZA EN51', 60, { isNew: false });
  assert.equal(act(a, inst([a])), null);
  assert.equal(act(b, inst([b])), null);
  assert.equal(act(c, inst([c])), 'answer', 'a server restart mid-operation keeps the CQ it interrupted');
});

test('digital: a CQ caller that has started working someone is queued, not answered, until it calls CQ again', () => {
  const cq = dec('CQ K9ZZA EN51', 50), rpt = dec('K5ZZQ K9ZZA -09', 20), i = inst([cq, rpt]);
  assert.equal(workingNow(cq, rowCtx(i, NOW, null)), 'K5ZZQ');
  assert.equal(act(cq, i), 'queue', 'a click waits until they are free (2026-12-14)');
  const again = dec('CQ K9ZZA EN51', 5), j = inst([cq, rpt, again]);
  assert.equal(act(again, j), 'answer');
  const us = inst([cq, dec(`${ME} K9ZZA -09`, 20)]);
  assert.equal(act(cq, us), 'answer', 'working us is not working someone else');
});

test('digital: tail-ending: RR73 or 73 to someone else can be called, when it is the last we heard of them', () => {
  for (const m of ['K5ZZQ K9ZZA RR73', 'K5ZZQ K9ZZA 73']) { const d = dec(m, 20); assert.equal(act(d, inst([d])), 'tail', m); }
  const end = dec('K5ZZQ K9ZZA RR73', 50), next = dec('W8ZZD K9ZZA -01', 20);
  assert.equal(act(end, inst([end, next])), null, 'already working the next one');
  const worked = dec('K5ZZQ K9ZZA RR73', 20, { needed: null });
  assert.equal(act(worked, inst([worked])), null, 'worked on this band: nothing to gain');
  const old = dec('K5ZZQ K9ZZA RR73', 100);
  assert.equal(act(old, inst([old])), null);
  const rep = dec('K5ZZQ K9ZZA RR73', 20, { isNew: false });
  assert.equal(act(rep, inst([rep])), null, 'replayed');
});

test('digital: a late R-report or RR73 to us picks up a stalled contact with that station only', () => {
  for (const m of [`${ME} W8ZZD R-09`, `${ME} W8ZZD RR73`]) {
    const d = dec(m, 20);
    assert.equal(act(d, inst([d]), 'W8ZZD'), 'rescue');
    assert.equal(act(d, inst([d]), 'K9ZZA'), null);
  }
  const bye = dec(`${ME} W8ZZD 73`, 20);
  assert.equal(act(bye, inst([bye]), 'W8ZZD'), null, 'a 73 ends it');
});

test('digital: a message from before the contact was logged is finished business', () => {
  const d = dec(`${ME} K9ZZA -08`, 60);
  assert.equal(act(d, inst([d], { logged: [{ at: iso(-5), call: 'K9ZZA', band: '20M', mode: 'FT8', id: 1 }] })), null);
  assert.equal(act(d, inst([d], { logged: [{ at: iso(-900), call: 'K9ZZA', band: '20M', mode: 'FT8', id: 1 }] })), 'answer', 'calls again later');
});

test('digital: who a click would drop', () => {
  assert.equal(busyWith(inst([], { status: status({ txEnabled: true, dxCall: '<K9ZZA>', txMessage: 'K9ZZA N0CALL DM79' }) }), null), 'K9ZZA');
  assert.equal(busyWith(inst([], { status: status({ txEnabled: true, dxCall: 'K9ZZA', txMessage: 'CQ N0CALL DM79' }) }), null), null, 'calling CQ drops nobody');
  assert.equal(busyWith(inst([], { status: status({ dxCall: 'K9ZZA', txMessage: 'K9ZZA N0CALL DM79' }) }), null), null, 'TX off: a leftover call');
  const strip = { call: 'K9ZZA', instance: 'X', step: 3, now: '', next: '', tries: 0, triesLimit: 2, sinceMs: 0, hears: null, rescue: null, canLog: false };
  assert.equal(busyWith(inst(), { ...strip, stage: 'reports' }), 'K9ZZA', 'TX paused in the middle of a contact');
  assert.equal(busyWith(inst(), { ...strip, stage: 'stalled' }), null);
  // 2026-12-15: the server switched from our CQ to a late R-report; WSJT-X's Tx message still said CQ
  const late = dec(`${ME} K9ZZA R-09`, 20);
  const cq = status({ txEnabled: true, dxCall: 'K9ZZA', txMessage: 'CQ N0CALL DM79' });
  assert.equal(busyWith(inst([late], { status: cq }), null, NOW), 'K9ZZA', 'their R-report is in: our RR73 goes next');
  assert.equal(busyWith(inst([dec(`${ME} K9ZZA DM79`, 20)], { status: cq }), null, NOW), null, 'only their grid: still just a CQ answer');
  assert.equal(busyWith(inst([dec(`${ME} K9ZZA R-09`, 200)], { status: cq }), null, NOW), null, 'an old one says nothing');
});

test('digital: a contact is not over until they have our RR73', () => {
  // now is 15:00:20; our RR73 went out in the slot of 14:59:45, theirs is 15:00:00 to 15:00:15
  const rr = (s: number, m = `N6ZZY ${ME} RR73`) => ({ utc: '000000', message: m, df: 1500, at: iso(-s) });
  assert.deepEqual(unfinished(inst([], { sent: [rr(20)] }), NOW), { call: 'N6ZZY', again: null, movedOn: false }, 'their turn is still on');
  assert.equal(unfinished(inst([], { sent: [rr(35)] }), NOW), null, 'their turn went by with nothing');
  const again = dec(`${ME} N6ZZY R-03`, 20);
  assert.equal(unfinished(inst([again], { sent: [rr(35)] }), NOW)!.again, again, 'they ask again');
  assert.equal(unfinished(inst([dec(`${ME} N6ZZY 73`, 20)], { sent: [rr(35)] }), NOW), null, 'they have it');
  assert.equal(unfinished(inst([dec('CQ N6ZZY CM99', 20)], { sent: [rr(35)] }), NOW), null, 'they moved on');
  assert.equal(unfinished(inst([dec(`${ME} N6ZZY R-03`, 50)], { sent: [rr(20)] }), NOW)!.again, null, 'the R-report it answered does not count');
  assert.equal(unfinished(inst([again], { sent: [rr(35), rr(5, `N1ZZG ${ME} -17`)] }), NOW)!.movedOn, true);
  assert.equal(unfinished(inst([], { sent: [rr(20, `N6ZZY ${ME} 73`)] }), NOW), null, 'our 73 answers their RR73');
});

test('digital: the contact from WSJT-X alone: calling, waiting, stalled with a way back, done', () => {
  const sent = (m: string, s: number) => ({ utc: '000000', message: m, df: 1500, at: iso(-s) });
  const on = (msg: string, o: Partial<WStatus> = {}) => status({ txEnabled: true, dxCall: 'W8ZZD', txMessage: msg, ...o });
  const a = localQso(inst([], { status: on(`W8ZZD ${ME} DM79`, { transmitting: true }), tries: { call: 'W8ZZD', n: 1, stopped: false } }), 2, NOW)!;
  assert.deepEqual([a.stage, a.step, a.now, a.tries, a.triesLimit], ['calling', 0, 'Calling', 1, 2]);
  const b = localQso(inst([], { status: on(`W8ZZD ${ME} R-09`), sent: [sent(`W8ZZD ${ME} R-09`, 8)] }), 2, NOW)!;
  assert.deepEqual([b.stage, b.step, b.now], ['reports', 3, 'Waiting for their RR73']);
  const c = localQso(inst([], { status: status({ txEnabled: true, txMessage: `CQ ${ME} DM79` }) }), 2, NOW)!;
  assert.equal(c.stage, 'cq');
  const theirs = dec(`${ME} W8ZZD -11`, 120);
  const s = localQso(inst([theirs], { status: status({ dxCall: 'W8ZZD', txMessage: `W8ZZD ${ME} R-09` }), sent: [sent(`W8ZZD ${ME} R-09`, 80)] }), 2, NOW)!;
  assert.equal(s.stage, 'stalled');
  const late = dec(`${ME} W8ZZD R-11`, 20);
  const r = localQso(inst([late], { status: status({ dxCall: 'W8ZZD', txMessage: `W8ZZD ${ME} R-09` }), sent: [sent(`W8ZZD ${ME} R-09`, 80)] }), 2, NOW)!;
  assert.deepEqual([r.stage, r.now, r.rescue?.seq], ['stalled', 'W8ZZD came back', late.seq], 'they came back while TX is off: pick up at once, not after the wait');
  assert.deepEqual(s.rescue, { seq: theirs.seq, message: theirs.message });
  assert.equal(localQso(inst([], { status: status({ dxCall: 'JA1ZZC' }), sent: [sent(`JA1ZZC ${ME} DM79`, 80)] }), 2, NOW), null, 'never answered: a failed try, nothing to pick up');
  const done = { at: iso(-30), call: 'W8ZZD', band: '20M', mode: 'FT8', id: 4 };
  assert.equal(localQso(inst([theirs], { status: status({ dxCall: 'W8ZZD' }), sent: [sent(`W8ZZD ${ME} R-09`, 80)], logged: [done] }), 2, NOW), null, 'logged');
  assert.equal(localQso(inst([], { online: false }), 2, NOW), null);
});

test('digital: the advice speaks for its own contact only', () => {
  const q = (call: string, now: string) => ({ call, instance: 'X', stage: 'calling' as const, step: 0, now, next: '', tries: 0, triesLimit: 2, sinceMs: 0, hears: null, rescue: null, canLog: false });
  assert.equal(pickQso(q('K9ZZA', 'here'), q('K9ZZA', 'advice'))!.now, 'advice');
  assert.equal(pickQso(q('K9ZZA', 'here'), q('W8ZZD', 'advice'))!.now, 'here', 'advice is two seconds behind a click');
  assert.equal(pickQso(null, q('W8ZZD', 'advice'))!.now, 'advice');
  assert.equal(pickQso(null, null), null);
  assert.equal(pickQso(q('K9ZZA', 'here'), undefined)!.now, 'here');
});

test('digital: a caller chip never answers a message from another band', () => {
  const on40 = dec(`${ME} G4ZZF IO91`, 60, { band: '40M' }), i = inst([on40], { callers: [{ call: 'G4ZZF', at: iso(-400), utc: '', snr: -5, message: `${ME} G4ZZF IO91` }] });
  assert.equal(callerDecode(i, 'G4ZZF', rowCtx(i, NOW, null)), undefined);
  const here = dec(`${ME} G4ZZF IO91`, 30), j = { ...i, decodes: [here, on40] };
  assert.equal(callerDecode(j, 'G4ZZF', rowCtx(j, NOW, null)), here);
  assert.equal(callerDecode({ ...j, band: null }, 'G4ZZF', rowCtx(j, NOW, null)), undefined, 'band unknown');
  assert.equal(waitingCallers(j, null, 600_000, NOW).length, 1);
  assert.equal(waitingCallers(j, 'G4ZZF', 600_000, NOW).length, 0, 'the one we are working is not waiting');
  assert.equal(waitingCallers({ ...j, logged: [{ at: iso(-100), call: 'G4ZZF', band: '20M', mode: 'FT8', id: 1 }] }, null, 600_000, NOW).length, 0, 'logged since');
});

test('digital: an unknown band says nothing about worked', () => {
  const d = dec('CQ K9ZZA EN51', 20, { band: '', needed: null });
  assert.equal(workedHere(d), false);
  assert.equal(rowTier(d, 'answer', undefined), 'plain');
});

test('digital: at most two chips, the useful ones first, the rest in the tooltip', () => {
  const d = dec('CQ JA1ZZC PM95', 20, { needed: 'entity', dxcc: 339 });
  const advice = { hears: { kind: 'them' as const, snr: -12, agoMin: 6, text: 'heard you 6 min ago at -12', strength: 0.9 }, why: [{ kind: 'entity' as const, text: 'New country: Japan', big: true }], lotw: { last: '2026-11-30' }, worked: { n: 2, last: '2025-01-02T00:00:00Z', bands: ['40M'] }, missed: 3, score: 9 };
  const r = rowChips(d, { action: 'answer', working: null, awards: undefined, advice });
  assert.deepEqual(r.chips.map((c) => c.text), ['New DXCC'], 'one reason; Uses LoTW and the history go to the tooltip (2026-12-15)');
  for (const t of ['New country: Japan', 'Heard you 6 min ago at -12', 'got no contact: 3', 'Uses LoTW', 'Contacted 2 times']) assert.ok(r.title.includes(t), t);
  const odds = rowChips(d, { action: 'answer', working: null, awards: undefined, advice: { ...advice, chance: { pct: 55, why: 'x' } } });
  assert.deepEqual(odds.chips.map((c) => c.text), ['55%, heard you', 'New DXCC'], 'the chance, then the reason');
  assert.deepEqual(rowChips(d, { action: 'answer', working: null, awards: undefined, advice: { ...advice, lotw: null } }).chips.map((c) => c.text), ['New DXCC · no LoTW'], 'no LoTW is said beside the award');
  assert.deepEqual(rowChips(d, { action: 'answer', working: null, awards: undefined, advice, newest: false }).chips, [], 'an older row of the same station: none');
  const quiet = rowChips(dec('K5ZZQ JA1ZZC -09', 20, { needed: 'call' }), { action: null, working: null, awards: undefined, advice });
  assert.deepEqual(quiet.chips, [], 'a station busy with someone else: no chips (2026-12-15)');
  assert.ok(quiet.title.includes('New country: Japan'), 'the tooltip still says it');
  assert.equal(rowChips(dec('CQ K9ZZA EN51', 20, { needed: 'mode' }), { action: 'answer', working: null, awards: undefined, advice: { ...advice, why: [], chance: { pct: 80, why: 'x' } } }).chips.map((c) => c.text).join(), 'Already contacted', 'no chance on a station already contacted');
  assert.equal(rowChips(dec('CQ DX K9ZZA EN51', 20, { notForMe: 'CQ DX: only DX' }), { action: null, working: null, awards: undefined }).title.includes('CQ DX'), true);
  const gridChip = (have: 'no' | 'other-band', why = [] as typeof advice.why) => rowChips(d, { action: 'answer', working: null, awards: undefined, advice: { ...advice, why, grid: { g: 'EM89', have } }, grid: 'EM89' }).chips[0]!.text;
  assert.deepEqual([gridChip('no'), gridChip('other-band')], ['New grid: EM89', 'New grid 20m: EM89']);
  // the owner's order for the label: DXCC, CQ zone, state, grid, then the unconfirmed
  const w = (kind: string, short: string, big = true) => ({ kind, text: short, short, big }) as (typeof advice.why)[number];
  const all = [w('state-confirm', 'Unconfirmed state: OH', false), w('state', 'New state: OH'), w('zone', 'New CQ zone: 4'), w('entity', 'New DXCC: Japan')];
  assert.deepEqual([4, 3, 2, 1].map((n) => gridChip('no', all.slice(0, n))), ['New DXCC: Japan', 'New CQ zone: 4', 'New state: OH', 'New grid: EM89']);
  const aw = { dxcc: { worked: ['291'], confirmed: ['291'] }, states: { worked: ['OH'], confirmed: [] } };
  assert.deepEqual(awardChips(dec('CQ W8ZZD EN82', 20, { dxcc: 291 }), 'OH', aw).map((c) => c.text), ['Unconfirmed state: OH']);
  assert.deepEqual(awardChips(dec('CQ W8ZZD EN82', 20, { dxcc: 339 }), 'WI', aw).map((c) => c.text), ['New DXCC', 'New state: WI']);
});

test('digital: a CQ that does not fit 13 characters goes without the grid, not with half of it', () => {
  assert.equal(cqText('K9ZZ', 'DM79wa'), 'CQ K9ZZ DM79');
  assert.equal(cqText('K9ZZA', 'DM79'), 'CQ K9ZZA DM79');
  assert.equal(cqText('N0CALL', 'DM79'), 'CQ N0CALL');
  assert.equal(cqText(undefined), '');
});

test('digital: words that promise only what happens', () => {
  assert.match(freeTextSaid('TNX 73 GL', false), /Enable Tx is off.*will not go out/);
  assert.match(freeTextSaid('TNX 73 GL', true), /goes out from the next period/);
  for (const s of [61, 300, 4000, 30_712]) assert.doesNotMatch(forAbout(s), /\d{3}/);
});

test('digital: alerts are rate limited', () => {
  const g = new AlertGate();
  assert.equal(g.ask('caller', 'K9ZZA', 0), true);
  assert.equal(g.ask('caller', 'K9ZZA', 60_000), false, 'the same caller again within 5 minutes');
  assert.equal(g.ask('caller', 'W8ZZD', 61_000), true);
  assert.equal(g.ask('caller', 'G4ZZF', 61_500), false, 'two callers in one breath are one sound');
  assert.equal(g.ask('caller', 'K9ZZA', 400_000), true);
  assert.equal(g.ask('big', 'JA1ZZC|20M', 400_000), true, 'kinds do not hold each other back');
  assert.equal(g.ask('big', 'DL1ZZB|20M', 400_500), true, 'nor one new station another');
  assert.equal(g.ask('big', 'JA1ZZC|20M', 900_000), false);
});

test('digital: what the filters let through, which is also what dings', () => {
  const i = inst([], { who: { K9ZZA: { name: '', place: '', state: 'IL' } } } as Partial<WInstance>);
  const awards = { dxcc: { worked: ['291', '230'], confirmed: ['291'] }, states: { worked: ['IL', 'OH'], confirmed: ['OH'] } };
  const f: Filters = { cqOnly: true, looking: 'award', longShots: false, hideTail: false }, ok = (d: WDecode, o = f) => passes(d, o, { inst: i, awards, advice: null });
  assert.equal(ok(dec('CQ K9ZZA EN51', 20, { dxcc: 291 })), true, 'a state not confirmed');
  assert.equal(ok(dec('CQ W8ZZD EN82', 20, { dxcc: 291 })), false, 'nothing new');
  assert.equal(ok(dec('CQ DL1ZZB JO31', 20, { dxcc: 230 })), true, 'a country not confirmed');
  assert.equal(ok(dec('CQ JA1ZZC PM95', 20, { dxcc: 339 })), true, 'a new country');
  assert.equal(ok(dec('CQ JA1ZZC PM95', 20, { dxcc: 339, needed: null })), false, 'worked on this band');
  assert.equal(ok(dec('K5ZZQ JA1ZZC -09', 20, { dxcc: 339 })), false, 'not a CQ');
  assert.equal(ok(dec('K5ZZQ JA1ZZC -09', 20, { dxcc: 339 }), { ...f, cqOnly: false }), true);
  // Callable only lets a tail-end through: a click calls it (2026-12-15 audit), once its grid was sent on the air
  const sent = { calls: { JA1ZZC: { hears: null, why: [{ kind: 'entity' as const, text: 'New DXCC: Japan', big: true }], worked: null, missed: 0, score: 0, grid: { g: 'PM95', have: 'no' as const } } } };
  assert.equal(passes(dec('K5ZZQ JA1ZZC RR73', 20, { dxcc: 339 }), f, { inst: i, awards, advice: sent, action: 'tail' }), true);
  assert.equal(passes(dec('K5ZZQ JA1ZZC RR73', 20, { dxcc: 339 }), f, { inst: i, awards, advice: null, action: 'tail' }), false, 'no grid from the station: no 73 row');
  assert.equal(passes(dec('K5ZZQ JA1ZZC 73', 20, { dxcc: 339 }), { ...f, cqOnly: false, looking: 'any' }, { inst: i, awards, advice: null }), false, 'with no filter on too');
  assert.equal(passes(dec(`${ME} JA1ZZC RR73`, 20, { dxcc: 339 }), f, { inst: i, awards, advice: null, action: 'rescue' }), true, 'our own contact always shows');
  assert.equal(passes(dec('K5ZZQ JA1ZZC RR73', 20, { dxcc: 339 }), { ...f, hideTail: true }, { inst: i, awards, advice: sent, action: 'tail' }), false, 'Hide tailing: not even with its grid');
  assert.equal(passes(dec('CQ JA1ZZC PM95', 20, { dxcc: 339 }), { ...f, hideTail: true }, { inst: i, awards, advice: sent }), true, 'its CQ still shows');
});

test('digital: the old seven filters are read once into the three (2026-12-15)', () => {
  const from = (o: Record<string, string>) => storedFilters((k) => o[k] ?? null);
  assert.deepEqual(from({}), { cqOnly: false, looking: 'any', longShots: true, hideTail: false }, 'nothing stored: long shots hidden, as the -17 slider did');
  assert.deepEqual(from({ 'digital.cqOnly': '1', 'digital.needOnly': '1', 'digital.gridBand': '1', 'digital.minSnr': '-25' }), { cqOnly: true, looking: 'gridband', longShots: false, hideTail: false });
  assert.deepEqual(from({ 'digital.gridOnly': '1', 'digital.minSnr': '-12' }), { cqOnly: false, looking: 'grid', longShots: true, hideTail: false });
  assert.deepEqual(from({ 'digital.looking': 'award', 'digital.longShots': '0', 'digital.gridBand': '1' }), { cqOnly: false, looking: 'award', longShots: false, hideTail: false }, 'the new keys win');
});

test('digital: a station worked from where it is now is never listed, calls to us included; one from a new grid is not grey (2026-12-17)', () => {
  const dupe = dec('CQ K9ZZA EM12', 20, { needed: null, dupe: true }), call = dec(`${ME} K9ZZA EM12`, 20, { needed: null, dupe: true });
  const moved = dec('CQ K8ZZB EM13', 20, { needed: null, moved: true }), fresh = dec('CQ K7ZZC EM14', 20);
  const v = recentPeriods(inst([dupe, call, moved, fresh]));
  assert.deepEqual(v.recent.map((d) => d.call), ['K8ZZB', 'K7ZZC']);
  assert.deepEqual(recentPeriods(inst([dupe])).periods, [], 'a period of dupes only is not shown');
  assert.equal(workedHere(moved), false);
  assert.equal(rowTier(moved, 'answer', undefined), 'plain', 'worked, but from elsewhere: a normal row');
  assert.equal(rowTier(dec('CQ K9ZZA EM12', 20, { needed: null }), 'answer', undefined), 'skip', 'worked from here in another mode stays grey');
});

test('digital: a random with no known grid cannot call us or be tail-ended; its other rows and the station worked still show (2026-12-17)', () => {
  const call = dec(`${ME} K7ZZQ -07`, 20, { noGrid: true }), cq = dec('CQ K7ZZQ', 20, { noGrid: true }), tail = dec('K5ZZR K7ZZQ RR73', 20, { noGrid: true });
  const busy = dec('K5ZZR K7ZZQ -07', 20, { noGrid: true }), known = dec(`${ME} K8ZZH -07`, 20);
  assert.deepEqual(recentPeriods(inst([call, cq, tail, busy, known])).recent.map((d) => d.message), ['K5ZZR K7ZZQ -07', `${ME} K8ZZH -07`]);
  assert.equal(recentPeriods(inst([call], { status: status({ dxCall: 'K7ZZQ' }) })).recent.length, 1, 'the station being worked');
});

test('digital: rows are coloured and ordered by worth (2026-12-15)', () => {
  const a = (tier: 'must' | 'worth' | 'plain' | 'skip') => ({ hears: null, why: [], worked: null, missed: 0, score: 0, tier });
  assert.equal(rowTier(dec(`${ME} K9ZZA EN51`, 20), 'answer', a('skip')), 'you');
  assert.equal(rowTier(dec('CQ K9ZZA EN51', 20, { needed: 'mode' }), 'answer', a('must')), 'skip', 'contacted on this band');
  assert.equal(rowTier(dec('CQ DX K9ZZA EN51', 20, { notForMe: 'CQ DX' }), null, a('must')), 'skip');
  assert.equal(rowTier(dec('K5ZZQ K9ZZA -09', 20), null, a('must')), 'busy');
  assert.equal(rowTier(dec('CQ K9ZZA EN51', 20), 'answer', a('worth')), 'worth');
  assert.equal(rowTier(dec('CQ JA1ZZC PM95', 20, { needed: 'entity' }), 'answer', undefined), 'must', 'before the server has judged it');
  assert.deepEqual((['busy', 'skip', 'plain', 'worth', 'must', 'you'] as const).slice().sort((x, y) => TIER_RANK[x] - TIER_RANK[y]), ['you', 'must', 'worth', 'plain', 'skip', 'busy']);
  assert.equal(rowColor('must', 0), 'var(--row-must)'); assert.equal(rowColor('plain', 1), 'var(--row-alt)'); assert.equal(rowColor('plain', 0), undefined);
  assert.deepEqual([rowColor('must', 0, true), rowColor('plain', 1, true), rowColor('you', 0, true)], ['var(--row-tail)', 'var(--row-tail)', 'var(--row-you)'], 'a tail-end is purple, never blue (2026-12-15)');
});

test('digital: a new station makes one sound, by what it is and whether it can be called', () => {
  const advice = { calls: Object.fromEntries(([['V31ZZ', 'entity', 'New DXCC: Belize'], ['K5ZZQ', 'state-confirm', 'Unconfirmed state: Texas'], ['W8ZZD', 'call', 'Never contacted'], ['K4ZZG', 'grid-confirm', 'Unconfirmed grid 20m: EM73, no QRZ confirmation yet']] as const)
    .map(([c, kind, text]) => [c, { hears: null, why: [{ kind, text, big: kind === 'entity' }], worked: null, missed: 0, score: 1, grid: { g: 'EK57', have: 'yes' as const } }])) } as NewOptions['advice'];
  const f: Filters = { cqOnly: false, looking: 'award', longShots: false, hideTail: false };
  const found = (msgs: [string, number, Partial<WDecode>?][], o: Partial<NewOptions> = {}) => {
    const i = inst(msgs.map(([m, s, x]) => dec(m, s, x)));
    return newStations(i, { filters: f, awards: undefined, advice, busy: null, stalled: null, opened: 0, now: NOW, hidden: false, ...o }).map((n) => `${n.call} ${n.kind}`);
  };
  assert.deepEqual(found([['CQ V31ZZ EK57', 20], ['CQ K5ZZQ EM10', 20], ['CQ W8ZZD EN82', 20]]), ['V31ZZ big', 'K5ZZQ small']);
  // an unconfirmed grid alone passes "New or unconfirmed only" but rings nothing (2026-12-14)
  assert.deepEqual(found([['CQ K4ZZG EM73', 20]]), []);
  assert.equal(passes(dec('CQ K4ZZG EM73', 20), f, { inst: inst([]), awards: undefined, advice }), true);
  assert.equal(passes(dec('CQ W8ZZD EN82', 20), f, { inst: inst([]), awards: undefined, advice }), false, 'never contacted is no award');
  // a grid confirmed on another band but not this one: only the last step lets it through, and it rings nothing (2026-12-16)
  const band = { calls: { ...advice!.calls, K4ZZH: { hears: null, why: [{ kind: 'grid-band-confirm' as const, text: 'Unconfirmed grid 20m: EM74, no QRZ confirmation yet', big: false }], worked: null, missed: 0, score: 1, grid: { g: 'EM74', have: 'yes' as const } } } };
  for (const looking of ['award', 'grid', 'gridband', 'gridconfirm'] as const) {
    assert.equal(passes(dec('CQ K4ZZH EM74', 20), { ...f, looking }, { inst: inst([]), awards: undefined, advice: band }), looking === 'gridconfirm', looking);
    assert.equal(passes(dec('CQ K4ZZG EM73', 20), { ...f, looking }, { inst: inst([]), awards: undefined, advice: band }), true, `${looking}: unconfirmed in general passes every step`);
  }
  assert.deepEqual(found([['CQ K4ZZH EM74', 20]], { advice: band, filters: { ...f, looking: 'gridconfirm' } }), []);
  assert.deepEqual(found([['K9ZZA V31ZZ -12', 20], ['K9ZZA K5ZZQ -12', 20]]), [], 'busy with someone else');
  assert.deepEqual(found([['K9ZZA V31ZZ -12', 50], ['K9ZZA V31ZZ RR73', 20]]), ['V31ZZ big'], 'free now');
  const noGrid = { calls: { ...advice!.calls, V31ZZ: { ...advice!.calls.V31ZZ!, grid: undefined } } };
  assert.deepEqual(found([['K9ZZA V31ZZ -12', 50], ['K9ZZA V31ZZ RR73', 20]], { advice: noGrid }), [], 'free now, but it never sent its grid: no row, no sound (2026-12-15)');
  assert.deepEqual(found([['CQ V31ZZ EK57', 50], ['K9ZZA V31ZZ -12', 20]]), [], 'taken since');
  const mid = { busy: 'K9ZZA' };
  assert.deepEqual(found([['CQ V31ZZ EK57', 20], ['CQ K5ZZQ EM10', 20]], mid), ['V31ZZ big'], 'in a contact: only the big ones');
  assert.deepEqual(found([['CQ K5ZZQ EM10', 50]]), ['K5ZZQ small'], 'and the rest after it');
  assert.deepEqual(found([['CQ K5ZZQ EM10', 80]]), [], 'gone by then');
  assert.deepEqual(found([['CQ V31ZZ EK57', 20]], { busy: 'V31ZZ' }), [], 'the one being worked');
  const cqOnly = { filters: { ...f, cqOnly: true } };
  assert.deepEqual(found([['K9ZZA V31ZZ RR73', 20], ['CQ K5ZZQ EM10', 20]], cqOnly), ['K5ZZQ small'], 'a row the CQ filter hides is silent');
  for (const x of [{ lowConfidence: true }, { isNew: false }, { needed: null }, { notForMe: 'CQ AS' }]) assert.deepEqual(found([['CQ V31ZZ EK57', 20, x]]), [], JSON.stringify(x));
  assert.deepEqual(found([['CQ V31ZZ EK57', 20]], { opened: NOW }), [], 'there before the page opened');
  assert.deepEqual(found([['CQ JA1ZZC PM95', 20, { dxcc: 339, needed: 'entity' }]]), [], 'the server has not judged it yet');
  assert.deepEqual(found([['CQ JA1ZZC PM95', 20, { dxcc: 339, needed: 'entity' }]], { advice: null }), ['JA1ZZC big'], 'no server advice at all');
  const none = { filters: { ...f, looking: 'any' as const } };
  assert.deepEqual(found([['CQ V31ZZ EK57', 20], ['CQ K5ZZQ EM10', 20]], none), ['V31ZZ big'], 'nothing looked for: a new DXCC still sounds, however unlikely (2026-12-15); an unconfirmed one does not');
  assert.deepEqual(newStations(inst([dec('CQ V31ZZ EK57', 20)], { online: false }), { filters: f, awards: undefined, advice, busy: null, stalled: null, opened: 0, now: NOW, hidden: false }), []);
});

test('digital: with the page open twice, one of them makes the sound', () => {
  const said: Claims = {};
  assert.deepEqual(claim(said, ['big|a'], 'one', 0), ['big|a']);
  assert.deepEqual(claim(said, ['big|a'], 'two', 500), []);
  assert.deepEqual(claim(said, ['big|a', 'big|b'], 'two', 600), ['big|b']);
  assert.deepEqual(claim(said, ['big|a'], 'one', 2000), ['big|a'], 'its own do not stop it');
  assert.deepEqual(claim(said, ['big|a'], 'two', 300_000), ['big|a'], 'and not for good');
});

test('digital: every sound is short and well formed', () => {
  for (const k of ALERT_KINDS) for (const [f, at, len, loud = 1] of TONES[k].notes) assert.ok(f > 100 && f < 4000 && at >= 0 && len > 0 && at + len < 2 && loud <= 1, k);
});

test('answer next: past a third of our slot a click waits for the next one, as on the server', () => {
  const at = (hms: string) => Date.parse(`2026-12-08T${hms}Z`);
  // heard at 12:00:15, so our slots are 12:00:30 and 12:01:00
  const x = (hms: string) => waitsForNext('120015', 15, at(hms));
  assert.deepEqual(['12:00:28', '12:00:34.9', '12:00:35', '12:00:44', '12:00:46', '12:01:02', '12:01:06'].map(x), [false, false, true, true, false, false, true]);
});

test('digital: hide long shots: under a 25% chance, or with none yet weaker than -17', () => {
  const i = inst([], { status: status({ dxCall: 'W8ZZD' }) } as Partial<WInstance>);
  const f: Filters = { cqOnly: false, looking: 'any', longShots: true, hideTail: false };
  const ok = (m: string, snr: number, pct?: number, o = f) => passes(dec(m, 20, { snr }), o, { inst: i, awards: undefined, advice: pct === undefined ? null : { calls: { K9ZZA: { hears: null, why: [], worked: null, missed: 0, score: 0, chance: { pct, why: '' } } } } });
  assert.deepEqual([ok('CQ K9ZZA EN51', -17), ok('CQ K9ZZA EN51', -18), ok('CQ K9ZZA EN51', -24, undefined, { ...f, longShots: false })], [true, false, true]);
  assert.deepEqual([ok('CQ K9ZZA EN51', -5, 20), ok('CQ K9ZZA EN51', -22, 30)], [false, true], 'the chance decides when there is one');
  assert.equal(ok(`${ME} K9ZZA EN51`, -24), true, 'a call to us always shows');
  assert.equal(ok('CQ W8ZZD EN82', -20), true, 'so does the station being called');
  assert.equal(passes(dec('CQ V31ZZ EK57', 20, { snr: -22, needed: 'entity' }), f, { inst: i, awards: undefined, advice: null }), true, 'and a new country');
});

test('digital: the TX enabled toast says what the server asked for, never a leftover DX call (2026-12-15)', () => {
  const ago = (s: number) => new Date(NOW - s * 1000).toISOString();
  assert.equal(txEnabledText({ cq: true, call: null, at: ago(1) }, NOW), 'TX enabled: calling CQ.');
  assert.equal(txEnabledText({ cq: false, call: 'K9ZZA', at: ago(1) }, NOW), 'TX enabled for K9ZZA.');
  assert.equal(txEnabledText({ cq: false, call: 'K9ZZA', at: ago(600) }, NOW), 'TX enabled.', 'asked long ago: turned on some other way');
  assert.equal(txEnabledText(null, NOW), 'TX enabled.');
  assert.equal(txEnabledText({ cq: false, call: null, at: ago(1) }, NOW), 'TX enabled.', 'free text');
});
