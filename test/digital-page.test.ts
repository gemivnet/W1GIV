// What the Digital page decides: which rows can be answered, who a click would drop, what a row says, when it sounds.
import test from 'node:test';
import assert from 'node:assert/strict';
import { awardChips, busyWith, callerDecode, cqText, forAbout, hearsChip, localQso, passes, pickQso, rowAction, rowChips, rowColor, rowCtx, unfinished, waitingCallers, workedHere, workingNow } from '../web/src/components/digital/logic.ts';
import { AlertGate } from '../web/src/alerts.ts';
import { freeTextSaid } from '../web/src/components/WsjtxPanel.tsx';
import type { WDecode, WInstance, WStatus } from '../web/src/api/wsjtx.ts';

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
const status = (o: Partial<WStatus> = {}): WStatus => ({ dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: false, rxDf: 1500, txDf: 1500, deCall: ME, deGrid: 'EN52', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: '', txMessage: '', ...o });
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

test('digital: a message from long ago is not answered, one WSJT-X sent again goes stale sooner', () => {
  const a = dec('CQ K9ZZA EN51', 700), b = dec('CQ K9ZZA EN51', 200, { isNew: false }), c = dec('CQ K9ZZA EN51', 60, { isNew: false });
  assert.equal(act(a, inst([a])), null);
  assert.equal(act(b, inst([b])), null);
  assert.equal(act(c, inst([c])), 'answer', 'a server restart mid-operation keeps the CQ it interrupted');
});

test('digital: a CQ caller that has started working someone is not answered, until it calls CQ again', () => {
  const cq = dec('CQ K9ZZA EN51', 50), rpt = dec('K5ZZQ K9ZZA -09', 20), i = inst([cq, rpt]);
  assert.equal(workingNow(cq, rowCtx(i, NOW, null)), 'K5ZZQ');
  assert.equal(act(cq, i), null);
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
  assert.equal(busyWith(inst([], { status: status({ txEnabled: true, dxCall: '<K9ZZA>', txMessage: 'K9ZZA N0CALL EN52' }) }), null), 'K9ZZA');
  assert.equal(busyWith(inst([], { status: status({ txEnabled: true, dxCall: 'K9ZZA', txMessage: 'CQ N0CALL EN52' }) }), null), null, 'calling CQ drops nobody');
  assert.equal(busyWith(inst([], { status: status({ dxCall: 'K9ZZA', txMessage: 'K9ZZA N0CALL EN52' }) }), null), null, 'TX off: a leftover call');
  const strip = { call: 'K9ZZA', instance: 'X', step: 3, now: '', next: '', tries: 0, triesLimit: 2, sinceMs: 0, hears: null, rescue: null, canLog: false };
  assert.equal(busyWith(inst(), { ...strip, stage: 'reports' }), 'K9ZZA', 'TX paused in the middle of a contact');
  assert.equal(busyWith(inst(), { ...strip, stage: 'stalled' }), null);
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
  const a = localQso(inst([], { status: on(`W8ZZD ${ME} EN52`, { transmitting: true }), tries: { call: 'W8ZZD', n: 1, stopped: false } }), 2, NOW)!;
  assert.deepEqual([a.stage, a.step, a.now, a.tries, a.triesLimit], ['calling', 0, 'Calling', 1, 2]);
  const b = localQso(inst([], { status: on(`W8ZZD ${ME} R-09`), sent: [sent(`W8ZZD ${ME} R-09`, 8)] }), 2, NOW)!;
  assert.deepEqual([b.stage, b.step, b.now], ['reports', 3, 'Waiting for their RR73']);
  const c = localQso(inst([], { status: status({ txEnabled: true, txMessage: `CQ ${ME} EN52` }) }), 2, NOW)!;
  assert.equal(c.stage, 'cq');
  const theirs = dec(`${ME} W8ZZD -11`, 120);
  const s = localQso(inst([theirs], { status: status({ dxCall: 'W8ZZD', txMessage: `W8ZZD ${ME} R-09` }), sent: [sent(`W8ZZD ${ME} R-09`, 80)] }), 2, NOW)!;
  assert.equal(s.stage, 'stalled');
  const late = dec(`${ME} W8ZZD R-11`, 20);
  const r = localQso(inst([late], { status: status({ dxCall: 'W8ZZD', txMessage: `W8ZZD ${ME} R-09` }), sent: [sent(`W8ZZD ${ME} R-09`, 80)] }), 2, NOW)!;
  assert.deepEqual([r.stage, r.now, r.rescue?.seq], ['stalled', 'W8ZZD came back', late.seq], 'they came back while TX is off: pick up at once, not after the wait');
  assert.deepEqual(s.rescue, { seq: theirs.seq, message: theirs.message });
  assert.equal(localQso(inst([], { status: status({ dxCall: 'JA1ZZC' }), sent: [sent(`JA1ZZC ${ME} EN52`, 80)] }), 2, NOW), null, 'never answered: a failed try, nothing to pick up');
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
  assert.equal(rowColor(d, false, 0), '#E8F5EB');
});

test('digital: at most two chips, the useful ones first, the rest in the tooltip', () => {
  const d = dec('CQ JA1ZZC PM95', 20, { needed: 'entity', dxcc: 339 });
  const advice = { hears: { kind: 'them' as const, snr: -12, agoMin: 6, text: 'heard you 6 min ago at -12', strength: 0.9 }, why: [{ kind: 'entity' as const, text: 'New country: Japan', big: true }], lotw: { last: '2026-11-30' }, worked: { n: 2, last: '2025-01-02T00:00:00Z', bands: ['40M'] }, missed: 3, score: 9 };
  const r = rowChips(d, { action: 'answer', working: null, awards: undefined, advice });
  assert.deepEqual(r.chips.map((c) => c.text), ['New DXCC', 'Uses LoTW']);
  for (const t of ['New country: Japan', 'heard you 6 min ago at -12', 'got no contact: 3', 'LoTW', 'Contacted 2 times']) assert.ok(r.title.includes(t), t);
  const quiet = rowChips(dec('K5ZZQ JA1ZZC -09', 20, { needed: 'call' }), { action: null, working: null, awards: undefined, advice });
  assert.deepEqual(quiet.chips.map((c) => c.text), ['New DXCC'], 'a row nobody can answer shows only the award');
  assert.equal(rowChips(dec('K5ZZQ K9ZZA -09', 20, { needed: 'mode' }), { action: null, working: null, awards: undefined }).chips[0]!.text, 'Already contacted');
  assert.equal(hearsChip({ kind: 'weak', snr: null, agoMin: null, text: 'you copy them well', strength: 0.1 }), null, 'a guess is not a chip');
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
  assert.equal(cqText('K9ZZ', 'EN52wa'), 'CQ K9ZZ EN52');
  assert.equal(cqText('K9ZZA', 'EN52'), 'CQ K9ZZA EN52');
  assert.equal(cqText('N0CALL', 'EN52'), 'CQ N0CALL');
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
  assert.equal(g.ask('needed', 'JA1ZZC|20M', 400_000), true, 'kinds do not hold each other back');
  assert.equal(g.ask('needed', 'DL1ZZB|20M', 410_000), false);
  assert.equal(g.ask('needed', 'DL1ZZB|20M', 431_000), true, 'held back, not forgotten');
  assert.equal(g.ask('needed', 'JA1ZZC|20M', 900_000), false);
});

test('digital: what the filters let through, which is also what dings', () => {
  const i = inst([], { who: { K9ZZA: { name: '', place: '', state: 'IL' } } } as Partial<WInstance>);
  const awards = { dxcc: { worked: ['291', '230'], confirmed: ['291'] }, states: { worked: ['IL', 'OH'], confirmed: ['OH'] } };
  const f = { highlight: true, cqOnly: true, needOnly: true, hearMe: false, gridOnly: false, gridBand: false }, ok = (d: WDecode, o = f) => passes(d, o, { inst: i, awards, advice: null });
  assert.equal(ok(dec('CQ K9ZZA EN51', 20, { dxcc: 291 })), true, 'a state not confirmed');
  assert.equal(ok(dec('CQ W8ZZD EN82', 20, { dxcc: 291 })), false, 'nothing new');
  assert.equal(ok(dec('CQ DL1ZZB JO31', 20, { dxcc: 230 })), true, 'a country not confirmed');
  assert.equal(ok(dec('CQ JA1ZZC PM95', 20, { dxcc: 339 })), true, 'a new country');
  assert.equal(ok(dec('CQ JA1ZZC PM95', 20, { dxcc: 339, needed: null })), false, 'worked on this band');
  assert.equal(ok(dec('K5ZZQ JA1ZZC -09', 20, { dxcc: 339 })), false, 'not a CQ');
  assert.equal(ok(dec('K5ZZQ JA1ZZC -09', 20, { dxcc: 339 }), { ...f, cqOnly: false }), true);
  const g = new AlertGate();
  assert.deepEqual([g.ask('match', 'a', 0), g.ask('match', 'b', 0), g.ask('match', 'a', 60_000), g.ask('match', 'a', 1_900_000)], [true, true, false, true]);
});
