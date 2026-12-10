// Contest logging: rules, scoring, dupes, the main-log copy, edits and deletes, Cabrillo. Invented calls only.
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { receiveCard } from '../src/features/qsl.ts';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { cabrillo, check, createSession, deleteQso, editQso, logQso, sessionView } from '../src/features/contest.ts';
import { SECTIONS, US_STATES, defForTitle, wpxPrefix } from '../src/features/contest/defs.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cfg = { stations } as unknown as Config;
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };

test('contest rules: lists, prefixes, calendar titles', () => {
  assert.equal(SECTIONS.length, 85);
  assert.equal(new Set(SECTIONS).size, 85);
  assert.equal(US_STATES.length, 50);
  assert.equal(wpxPrefix('K1ABC'), 'K1');
  assert.equal(wpxPrefix('9A1A'), '9A1');
  assert.equal(wpxPrefix('N0ABC/4'), 'N4');
  assert.equal(wpxPrefix('VP2E/K1ABC'), 'VP2');
  assert.equal(wpxPrefix('RAEM'), 'RA0');
  assert.equal(defForTitle('ARRL 10-Meter Contest')?.id, 'ARRL-10');
  assert.equal(defForTitle('CQ World Wide DX Contest, SSB')?.id, 'CQ-WW');
  assert.equal(defForTitle('CQ World Wide VHF Contest')?.id, 'CQ-VHF');
  assert.equal(defForTitle('Ohio QSO Party')?.id, 'QSO-PARTY');
  assert.equal(defForTitle('ARRL Field Day')?.id, 'ARRL-FD');
  assert.equal(defForTitle('Winter Field Day')?.id, 'WFD');
});

test('contest: ARRL 10-Meter scoring, dupes per mode, mults per mode', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'ARRL-10', sent: { loc: 'IL' }, category: { power: 'HIGH' } });
  assert.equal(s.callsign, 'N0CALL');
  const at = (m: number) => new Date(Date.now() - (60 - m) * 60_000).toISOString();
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28025, mode: 'CW', rcvd: { loc: 'CT' }, ts: at(1) });
  logQso(cfg, log, s, { call: 'K2ZZZ', freq: 28030, mode: 'CW', rcvd: { loc: 'CT' }, ts: at(2) });
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28400, mode: 'USB', rcvd: { loc: 'CT' }, ts: at(3) }); // new mode: not a dupe
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 28026, mode: 'CW', rcvd: { loc: 'CT' }, ts: at(4) }); // dupe
  logQso(cfg, log, s, { call: 'DL1ZZZ', freq: 28027, mode: 'CW', rcvd: { loc: '001' }, ts: at(5) });
  const v = sessionView(log, s);
  // points: CW 4 + 4 + phone 2 + dupe 0 + 4 = 14; mults: CW:CT, PH:CT, CW:DX230 = 3
  assert.equal(v.stats.points, 14);
  assert.equal(v.stats.mults, 3);
  assert.equal(v.stats.score, 42);
  assert.equal(v.stats.dupes, 1);
  assert.equal(v.qsos[0]!.call, 'DL1ZZZ'); // newest first
  assert.deepEqual(v.qsos.find((q) => q.dupe)!.points, 0);
  const c = check(log, s, 'k1zzz', '10M', 'CW');
  assert.ok(c.dupe);
  assert.equal(check(log, s, 'K3ZZZ', '10M', 'CW').dupe, null);
  assert.throws(() => logQso(cfg, log, s, { call: 'K3ZZZ', freq: 28025, mode: 'CW', rcvd: {} }), /missing State/);
});

test('contest: QSOs go to the main log with the exchange, deletes and edits follow while local', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'ARRL-SS', sent: { prec: 'A', check: '15', section: 'IL' }, category: { mode: 'CW' } });
  assert.equal(s.cabrillo, 'ARRL-SS-CW');
  const q1 = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 14035, mode: 'CW', rcvd: { nr: '12', prec: 'B', check: '99', section: 'CT' } });
  const q2 = logQso(cfg, log, s, { call: 'K2ZZZ', freq: 7035, mode: 'CW', rcvd: { nr: '3', prec: 'A', check: '01', section: 'ENY' } });
  assert.equal(q1.sent.nr, '1');
  assert.equal(q2.sent.nr, '2');
  const main = log.qso(q1.qsoId!)!;
  const fields = JSON.parse(main.fields) as Record<string, string>;
  assert.equal(fields.CONTEST_ID, 'ARRL-SS-CW');
  assert.equal(fields.ARRL_SECT, 'CT');
  assert.equal(fields.SRX, '12');
  assert.equal(fields.STX, '1');
  assert.equal(fields.STX_STRING, '1 A 15 IL');
  assert.equal(main.station, 'home');
  // SS: one QSO per station for the whole contest
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 21035, mode: 'CW', rcvd: { nr: '40', prec: 'B', check: '99', section: 'CT' } });
  assert.equal(sessionView(log, s).stats.dupes, 1);
  assert.deepEqual(sessionView(log, s).needed!.includes('CT'), false);
  // a busted call fixed: the main log copy is rewritten
  const fixed = editQso(cfg, log, s, q2.id, { call: 'K2ZZY' });
  assert.equal(fixed.mainLog, 'rewritten');
  assert.equal(log.qso(fixed.qso.qsoId!)!.call, 'K2ZZY');
  assert.equal(log.countQsos({ call: 'K2ZZZ' }), 0);
  // delete: gone from both, but not once uploaded
  log.db.prepare("UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = '2025-01-01' WHERE id = ?").run(q1.qsoId);
  deleteQso(log, s, q1.id);
  assert.ok(log.qso(q1.qsoId!), 'an uploaded QSO stays in the main log');
  deleteQso(log, s, fixed.qso.id);
  assert.equal(log.qso(fixed.qso.qsoId!), undefined);
});

test('contest: CQ WW points by continent, zone prefill, Cabrillo', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW', sent: { zone: '4' }, category: { mode: 'CW', power: 'LOW' } });
  assert.equal(s.cabrillo, 'CQ-WW-CW');
  assert.equal(check(log, s, 'JA1ZZZ', '20M', 'CW').prefill.zone, '25');
  logQso(cfg, log, s, { call: 'JA1ZZZ', freq: 14025, mode: 'CW', rcvd: { zone: '25' }, ts: '2025-11-29T01:00:00Z' });
  logQso(cfg, log, s, { call: 'VE3ZZZ', freq: 14026, mode: 'CW', rcvd: { zone: '4' }, ts: '2025-11-29T01:01:00Z' });
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 14027, mode: 'CW', rcvd: { zone: '5' }, ts: '2025-11-29T01:02:00Z' });
  const v = sessionView(log, s);
  // JA 3 (other continent), VE 2 (same continent, NA), K 0 (same country) = 5; mults: zones 25, 4, 5 + countries JA, VE, K = 6
  assert.equal(v.stats.points, 5);
  assert.equal(v.stats.mults, 6);
  const cab = cabrillo(log, s, stations[0]);
  assert.match(cab, /^START-OF-LOG: 3\.0\r\nCONTEST: CQ-WW-CW\r\nCALLSIGN: N0CALL\r\n/);
  assert.match(cab, /CATEGORY-POWER: LOW/);
  assert.match(cab, /CLAIMED-SCORE: 30/);
  assert.match(cab, /\r\nQSO: 14025 CW 2025-11-29 0100 N0CALL\s+599 4\s+JA1ZZZ\s+599 25/);
  assert.match(cab, /END-OF-LOG:\r\n$/);
});

test('contest: nothing is logged to an archive or unknown station', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'GENERIC', sent: { exch: 'IL' } });
  log.db.prepare("UPDATE contest_sessions SET station = 'gone' WHERE id = ?").run(s.id);
  assert.throws(() => logQso(cfg, log, { ...s, station: 'gone' }, { call: 'K1ZZZ', freq: 14025, mode: 'CW', rcvd: { exch: 'X' } }), /no longer in stations/);
});

test('contest: an empty zone is the callsign\'s zone', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW', sent: { zone: '4' } });
  const q = logQso(cfg, log, s, { call: 'JA1ZZZ', freq: 14025, mode: 'CW', rcvd: {} });
  assert.equal(q.rcvd.zone, '25');
});

test('contest: a QSO with a paper card can be corrected (the card stays with it) and deleted', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'ARRL-SS', sent: { prec: 'A', check: '15', section: 'IL' }, category: { mode: 'CW' } });
  const q = logQso(cfg, log, s, { call: 'K1ZZZ', freq: 14035, mode: 'CW', rcvd: { nr: '12', prec: 'B', check: '99', section: 'CT' } });
  receiveCard(log, q.qsoId!, { at: '2026-02-01', route: 'bureau', reply: false });
  const fixed = editQso(cfg, log, s, q.id, { call: 'K1ZZY' });
  assert.equal(fixed.mainLog, 'rewritten');
  const cards = () => (log.db.prepare('SELECT qso_id FROM qsl_cards').all() as { qso_id: number }[]).map((x) => x.qso_id);
  assert.deepEqual(cards(), [fixed.qso.qsoId]);
  deleteQso(log, s, fixed.qso.id);
  assert.equal(log.qsos().length, 0);
  assert.deepEqual(cards(), []);
});
