// Contest log against the sponsors' rules: what counts as a multiplier, what an entry warns about, which modes and
// times count, distance scoring, and a QSO deleted in the logbook. Invented calls only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { seedSpots } from '../src/features/spots.ts';
import { bandMap, cabrillo, check, createSession, logQso, sessionView, setWindow } from '../src/features/contest.ts';
import { contestDef, exchangeProblems, modesOf, type Q, type Station } from '../src/features/contest/defs.ts';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: EN52\n    dxcc: 291\n    state: IL\n');
const cfg = { stations } as unknown as Config;
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const ten = (log: Log) => createSession(cfg, log, { def: 'ARRL-10', sent: { loc: 'IL' } });
const base = { freq: 28030, mode: 'CW', ts: '2025-12-13T15:00:00Z' };
const q = (o: Partial<Q>): Q => ({ call: 'K1ZZZ', band: '10M', fam: 'CW', rcvd: {}, them: { call: 'K1ZZZ', dxcc: 291, cont: 'NA' }, ...o });
const W = { call: 'K1ZZZ', dxcc: 291, cont: 'NA' }, VE = { call: 'VE3ZZZ', dxcc: 1, cont: 'NA' }, XE = { call: 'XE1ZZZ', dxcc: 50, cont: 'NA' }, DL = { call: 'DL1ZZZ', dxcc: 230, cont: 'EU', cqz: 14 };

test('ARRL 10 m: multipliers are the ARRL list, by where the station is', () => {
  const d = contestDef('ARRL-10')!;
  const m = (them: Station, loc?: string, call = them.call) => d.mults!(q({ call, them, rcvd: loc ? { loc } : {} }), W);
  assert.deepEqual(m(W, 'OH'), ['CW:OH']); assert.deepEqual(m(W, 'DC'), ['CW:DC']);
  assert.deepEqual(m(W, 'NYY'), []); assert.deepEqual(m(W, 'JAL'), [], 'Jalisco is not a US state'); assert.deepEqual(m(W), []);
  assert.deepEqual(m(VE, 'ON'), ['CW:ON']); assert.deepEqual(m(VE, 'LB'), ['CW:LB']); assert.deepEqual(m(VE, 'OH'), []);
  assert.deepEqual(m(VE, 'NF'), m(VE, 'NL'));
  assert.deepEqual(m(XE, 'JAL'), ['CW:JAL']); assert.deepEqual(m(XE, 'ZZZ'), []);
  assert.deepEqual(m(DL, '12'), ['CW:DX230']);
  assert.deepEqual(m({ call: 'KH6ZZ', dxcc: 110 }, 'HI'), ['CW:HI']); assert.deepEqual(m({ call: 'KL7ZZ', dxcc: 6 }), ['CW:AK']);
  assert.deepEqual(m(W, '2', 'K1ZZZ/MM'), ['CW:ITU2']);
  assert.deepEqual(m({ call: 'QQ0ZZ' }, '5'), [], 'an unknown country');
});

test('a wrong exchange is asked about once, kept when forced, and earns no multiplier', () => {
  const log = fresh(), s = ten(log);
  assert.throws(() => logQso(cfg, log, s, { ...base, call: 'K1ZZZ', rcvd: { loc: 'NYY' } }), /NYY is not a US state/);
  logQso(cfg, log, s, { ...base, call: 'K1ZZZ', rcvd: { loc: 'NYY' }, force: true });
  const v = sessionView(log, s);
  assert.deepEqual([v.qsos[0]!.points, v.qsos[0]!.mults.length, v.qsos[0]!.problems.length], [4, 0, 1]);
  assert.throws(() => logQso(cfg, log, s, { ...base, call: 'K2ZZZ' }), /missing/);
  assert.match(check(log, s, 'K3ZZZ', '10M', 'CW', { loc: 'QX' }).problems.join(), /QX is not a US state/);
  assert.deepEqual(check(log, s, 'K3ZZZ', '10M', 'CW', { loc: 'OH' }).problems, []);
  assert.match(check(log, s, 'K3ZZZ', '10M', 'CW', {}, 28350).problems.join(), /28\.3/);
});

test('sections, precedences, zones and grids are checked', () => {
  const p = (id: string, rcvd: Record<string, string>, them: Station = W) => exchangeProblems(contestDef(id)!, q({ rcvd, them, band: '20M' })).join();
  const ss = contestDef('ARRL-SS')!;
  assert.match(p('ARRL-SS', { section: 'ZZZ' }), /not an ARRL or RAC section/);
  assert.equal(p('ARRL-SS', { prec: 'Q', check: '99', section: 'IL' }), '', 'Q is QRP: a real precedence');
  assert.match(p('ARRL-SS', { prec: 'X' }), /precedence/); assert.match(p('ARRL-SS', { check: '1' }), /check/);
  assert.deepEqual(ss.mults!(q({ rcvd: { section: 'ZZZ' } }), W), []);
  assert.match(p('CQ-WW', { zone: '99' }, DL), /CQ zone/); assert.equal(p('CQ-WW', { zone: '14' }, DL), '');
  assert.ok(!contestDef('CQ-WW')!.mults!(q({ rcvd: { zone: '99' }, them: DL }), W).some((m) => m.includes('Z99')));
  assert.match(p('IARU-HF', { zone: '91' }, DL), /ITU zone/); assert.equal(p('IARU-HF', { zone: 'DARC' }, DL), '');
  assert.match(p('ARRL-VHF', { grid: 'ZZ99' }), /grid/);
});

test('only the contest\'s modes count: refused on entry, and an old row scores nothing', () => {
  const log = fresh(), s = ten(log);
  assert.throws(() => logQso(cfg, log, s, { ...base, freq: 28074, mode: 'FT8', call: 'K1ZZZ', rcvd: { loc: 'OH' }, force: true }), /FT8 does not count in .*CW and phone only/);
  const x = logQso(cfg, log, s, { ...base, call: 'K1ZZZ', rcvd: { loc: 'OH' } });
  log.db.prepare("UPDATE contest_qsos SET mode = 'FT8' WHERE id = ?").run(x.id);
  const v = sessionView(log, s);
  assert.equal(v.qsos[0]!.points, 0); assert.match(v.qsos[0]!.out!, /FT8/);
  assert.match(cabrillo(log, s, stations[0]), /X-QSO: /); assert.doesNotMatch(cabrillo(log, s, stations[0]), /\nQSO: /);
  assert.deepEqual(modesOf(contestDef('CQ-WW-RTTY')!), ['RTTY']); assert.deepEqual(modesOf(contestDef('ARRL-10')!).filter((m) => /FT|RTTY/.test(m)), []);
  const r = createSession(cfg, log, { def: 'CQ-WW-RTTY', sent: { zone: '4', loc: 'IL' } });
  assert.throws(() => logQso(cfg, log, r, { band: '20M', mode: 'FT8', call: 'DL1ZZZ', rcvd: { zone: '14' }, ts: base.ts }), /RTTY only/);
});

test('an unworked US station is no multiplier until its state is known', () => {
  const log = fresh(), s = ten(log);
  seedSpots([{ call: 'K5ZZZ', freq: 28031, mode: 'CW', source: 'cluster', time: new Date().toISOString() }, { call: 'K6ZZZ', freq: 28074, mode: 'FT8', source: 'cluster', time: new Date().toISOString() }]);
  const map = bandMap(log, s, '10M');
  assert.equal(map.find((b) => b.call === 'K5ZZZ')!.tag, 'New');
  assert.ok(!map.some((b) => b.call === 'K6ZZZ'), 'FT8 does not count here');
  assert.deepEqual(check(log, s, 'K5ZZZ', '10M', 'CW').newMults, []);
  assert.equal(check(log, s, 'K5ZZZ', '10M', 'CW', { loc: 'TX' }).newMults.length, 1);
});

test('times: none in the future, and a QSO outside the contest scores nothing', () => {
  const log = fresh();
  const s0 = ten(log);
  assert.throws(() => logQso(cfg, log, s0, { ...base, ts: new Date(Date.now() + 3600_000).toISOString(), call: 'K1ZZZ', rcvd: { loc: 'OH' }, force: true }), /in the future/);
  const t = Date.parse(s0.startedAt), iso = (h: number) => new Date(t + h * 3600_000).toISOString();
  const cal = [{ title: s0.title, start: iso(-20), end: iso(28) }];
  const s = setWindow(log, s0, cal);
  assert.equal(s.from, iso(-20));
  assert.throws(() => logQso(cfg, log, s, { ...base, ts: iso(-30), call: 'K1ZZZ', rcvd: { loc: 'OH' } }), /the contest starts at/);
  logQso(cfg, log, s, { ...base, ts: iso(-30), call: 'K1ZZZ', rcvd: { loc: 'OH' }, force: true });
  logQso(cfg, log, s, { ...base, ts: iso(-1), call: 'K1ZZZ', rcvd: { loc: 'OH' } });
  const v = sessionView(log, s);
  assert.deepEqual(v.qsos.map((x) => [x.points, x.dupe, !!x.out]), [[4, false, false], [0, false, true]], 'the early one is not what makes the real one a dupe');
  assert.equal(setWindow(log, ten(log), [...cal, { title: s0.title, start: iso(48), end: iso(50) }]).from, null, 'several runs: not guessed');
});

test('a QSO deleted in the logbook stops scoring, and counts again when it is put back', () => {
  const log = fresh(), s = ten(log);
  const x = logQso(cfg, log, s, { ...base, call: 'K1ZZZ', rcvd: { loc: 'OH' } });
  assert.equal(sessionView(log, s).stats.qsos, 1);
  const fields = JSON.parse(log.qso(x.qsoId!)!.fields);
  log.drop(x.qsoId!);
  const v = sessionView(log, s);
  assert.deepEqual([v.stats.qsos, v.stats.points, v.stats.score], [0, 0, 0]); assert.match(v.qsos[0]!.out!, /deleted/);
  assert.doesNotMatch(cabrillo(log, s, stations[0]), /QSO: /);
  log.addQso(fields, 'restore', { noMerge: true });
  assert.equal(sessionView(log, s).stats.qsos, 1);
});

test('WPX RTTY: other country on the same continent 2 points, 4 on 80 and 40 m; nothing on 160 m', () => {
  const d = contestDef('CQ-WPX')!;
  const p = (band: string, them: Station) => d.points(q({ fam: 'DG', band, them }), W);
  assert.deepEqual([p('20M', VE), p('40M', VE), p('20M', W), p('40M', W), p('20M', DL), p('40M', DL), p('160M', DL)], [2, 4, 1, 2, 3, 6, 0]);
});

test('ARRL 160, RTTY Roundup, ARRL Digital, CQ 160, Stew Perry', () => {
  const a = contestDef('ARRL-160')!;
  assert.deepEqual([a.points(q({ them: W }), W), a.points(q({ them: DL }), W)], [2, 5]);
  assert.deepEqual(a.mults!(q({ rcvd: { section: 'IL' } }), W), ['S:IL']); assert.deepEqual(a.mults!(q({ them: DL }), W), ['C:DX230']);
  const r = contestDef('ARRL-RTTY')!;
  assert.deepEqual(r.mults!(q({ rcvd: { loc: 'HI' }, them: { call: 'KH6ZZ', dxcc: 110 } }), W), ['C:DX110']); assert.deepEqual(r.mults!(q({ rcvd: { loc: 'OH' } }), W), ['S:OH']);
  const c = contestDef('CQ-160')!;
  assert.deepEqual([c.points(q({}), W), c.points(q({ them: VE }), W), c.points(q({ them: DL }), W), c.points(q({ call: 'K1ZZZ/MM' }), W)], [2, 5, 10, 5]);
  const me = { ...W, grid: 'EN52' };
  const g = contestDef('ARRL-DIGI')!, sp = contestDef('STEW-PERRY')!;
  assert.equal(g.points(q({ rcvd: { grid: 'EN52' } }), me), 2, 'the same square is one 500 km step');
  assert.equal(sp.points(q({ rcvd: { grid: 'EN52' } }), me), 1);
  const far = g.points(q({ rcvd: { grid: 'JN58' } }), me);
  assert.ok(far >= 15 && far <= 17, `about 7,300 km: ${far}`);
  assert.equal(g.points(q({ rcvd: {} }), me), 0);
  assert.match(contestDef('GENERIC')!.note!, /generic/);
});
