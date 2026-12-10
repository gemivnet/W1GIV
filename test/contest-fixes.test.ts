// Contest log: shared main-log rows, busted calls after upload, where an edited or back-dated QSO was made from,
// rules (ARRL DX, NAQP, IARU, VHF rovers, CQ WW RTTY, Field Days, QSO parties), Cabrillo bands, ADIF modes, UTC.
// Invented calls only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { cabrillo, check, createSession, deleteQso, editQso, logQso, sessionView, utcTime, adifMode } from '../src/features/contest.ts';
import { cabrilloName, contestDef, defForTitle, type Q, type Station } from '../src/features/contest/defs.ts';
import { setPosition } from '../src/features/profiles.ts';

const YAML_TEXT = `callsign: N0CALL
stations:
  - id: home
    grid: EN52wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    upload: true
    tqsl_location: Home
`;
const stations = parseStations(YAML_TEXT);
const cfg = { stations } as unknown as Config;
const fresh = (st = stations) => { const log = new Log(':memory:', st); applySchemas(log); return log; };
const count = (log: Log, call: string) => log.countQsos({ call });

test('L3: deleting a contest QSO keeps a main-log row another log or contest row also holds', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'GENERIC' });
  const q1 = logQso(cfg, log, s, { call: 'K9AAA', band: '20M', mode: 'FT8', ts: '2025-03-01T15:00:00Z', rcvd: { exch: 'IL' } });
  // the same QSO arrives from a logger and merges into the contest's row
  log.addQso({ CALL: 'K9AAA', QSO_DATE: '20250301', TIME_ON: '150015', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52wa' }, 'wsjtx');
  assert.equal(count(log, 'K9AAA'), 1);
  deleteQso(log, s, q1.id);
  assert.equal(count(log, 'K9AAA'), 1, 'the logger\'s QSO stays');
  // two contest rows on one main-log row: deleting the first keeps it for the second, and the second now owns it
  const b1 = logQso(cfg, log, s, { call: 'K9BBB', band: '40M', mode: 'CW', ts: '2025-03-01T16:00:00Z', rcvd: { exch: '5' } });
  const b2 = logQso(cfg, log, s, { call: 'K9BBB', band: '40M', mode: 'CW', ts: '2025-03-01T16:10:00Z', rcvd: { exch: '5' } });
  assert.equal(b1.qsoId, b2.qsoId);
  deleteQso(log, s, b1.id);
  assert.ok(log.qso(b2.qsoId!), 'still there for the second contest row');
  deleteQso(log, s, b2.id);
  assert.equal(log.qso(b2.qsoId!), undefined, 'gone with the last one');
});

test('L4: a busted call corrected after upload is added as a new QSO and the old one marked', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'GENERIC' });
  const c1 = logQso(cfg, log, s, { call: 'K9CCX', band: '20M', mode: 'SSB', ts: '2025-03-01T17:00:00Z', rcvd: { exch: 'OH' } });
  log.setLotw(c1.qsoId!, { status: 'uploaded', uploadedAt: new Date().toISOString() });
  const e = editQso(cfg, log, s, c1.id, { call: 'K9CCC' });
  assert.match(e.mainLog, /^corrected: added as a new QSO for LoTW/);
  const fixed = log.qso(e.qso.qsoId!)!;
  assert.equal(fixed.call, 'K9CCC');
  assert.equal(fixed.lotw_status, 'new');
  assert.equal((JSON.parse(log.qso(c1.qsoId!)!.fields) as Record<string, string>).APP_W1GIV_BUSTED, 'Y');
  assert.ok(log.events(5).some((x) => x.kind === 'busted'));
  // the corrected one is local, so an exchange fix rewrites it; once uploaded, an exchange fix has nothing to send
  log.setLotw(fixed.id, { status: 'uploaded', uploadedAt: new Date().toISOString() });
  assert.match(editQso(cfg, log, s, c1.id, { rcvd: { exch: 'PA' } }).mainLog, /^unchanged/);
});

test('L6: an edit keeps where the QSO was made; a back-dated mobile QSO takes the profile grid and says so', () => {
  const st = parseStations(`${YAML_TEXT}  - id: car\n    kind: mobile\n    callsign: N0CALL/M\n    grid: EN52\n    dxcc: 291\n    state: IL\n    upload: true\n    tqsl_location: Car\n`);
  const c = { stations: st } as unknown as Config;
  const log = fresh(st);
  const s = { ...createSession(c, log, { def: 'GENERIC' }) };
  log.db.prepare("UPDATE contest_sessions SET station = 'car', callsign = 'N0CALL/M' WHERE id = ?").run(s.id);
  const ses = { ...s, station: 'car', callsign: 'N0CALL/M' };
  setPosition(c, log, 'car', { grid: 'EM48aa', state: 'MO', county: 'Example' });
  const now = logQso(c, log, ses, { call: 'K1ZZZ', band: '20M', mode: 'CW', rcvd: { exch: '1' } });
  assert.equal(now.note, undefined);
  const f0 = JSON.parse(log.qso(now.qsoId!)!.fields) as Record<string, string>;
  assert.deepEqual([f0.MY_GRIDSQUARE, f0.MY_STATE], ['EM48aa', 'MO']);
  // drive on, then fix the call: the QSO stays where it was made
  setPosition(c, log, 'car', { grid: 'EM58aa', state: 'IL', county: 'Other' });
  const e = editQso(c, log, ses, now.id, { call: 'K1ZZY' });
  const f1 = JSON.parse(log.qso(e.qso.qsoId!)!.fields) as Record<string, string>;
  assert.deepEqual([f1.MY_GRIDSQUARE, f1.MY_STATE, f1.MY_CNTY], ['EM48aa', 'MO', 'MO,Example']);
  // logged an hour late: not the current position
  const late = logQso(c, log, ses, { call: 'K2ZZZ', band: '20M', mode: 'CW', rcvd: { exch: '1' }, ts: new Date(Date.now() - 3600_000).toISOString() });
  assert.match(late.note!, /more than 15 minutes back/);
  assert.equal((JSON.parse(log.qso(late.qsoId!)!.fields) as Record<string, string>).MY_GRIDSQUARE, 'EN52');
});

const st = (o: Partial<Station>): Station => ({ call: 'X', ...o });
const q = (o: Partial<Q>): Q => ({ call: 'X1X', band: '20M', fam: 'CW', rcvd: {}, them: st({}), ...o });

test('L12: ARRL DX counts KH6 and KL7 as DX', () => {
  const d = contestDef('ARRL-DX')!;
  const me = st({ dxcc: 291, cont: 'NA' });
  assert.equal(d.points(q({ them: st({ dxcc: 110, cont: 'OC' }) }), me), 3);
  assert.deepEqual(d.mults!(q({ them: st({ dxcc: 6, cont: 'NA' }) }), me), ['20M:6']);
  assert.equal(d.points(q({ them: st({ dxcc: 1, cont: 'NA' }) }), me), 0);
});

test('L12: NAQP gives QSO credit for non-NA, KH6 and KL7 are state multipliers', () => {
  const d = contestDef('NAQP')!;
  const me = st({ dxcc: 291, cont: 'NA' });
  assert.equal(d.points(q({ rcvd: { name: 'ANA', loc: 'DX' }, them: st({ dxcc: 230, cont: 'EU' }) }), me), 1);
  assert.deepEqual(d.mults!(q({ rcvd: { loc: 'DX' }, them: st({ dxcc: 230, cont: 'EU' }) }), me), []);
  assert.deepEqual(d.mults!(q({ rcvd: {}, them: st({ dxcc: 110, cont: 'OC' }) }), me), ['20M:HI']);
  assert.deepEqual(d.mults!(q({ rcvd: {}, them: st({ dxcc: 6, cont: 'NA' }) }), me), ['20M:AK']);
  assert.deepEqual(d.mults!(q({ rcvd: { loc: 'KP4' }, them: st({ dxcc: 202, cont: 'NA' }) }), me), ['20M:DX202'], 'another NA country counts by its entity, whatever was typed');
});

test('L12: IARU HF: HQ stations and officials are one point', () => {
  const d = contestDef('IARU-HF')!;
  const me = st({ dxcc: 291, cont: 'NA', ituz: 8 });
  assert.equal(d.points(q({ rcvd: { zone: 'DARC' }, them: st({ dxcc: 230, cont: 'EU', ituz: 28 }) }), me), 1);
  assert.equal(d.points(q({ rcvd: { zone: 'R2' }, them: st({ cont: 'SA' }) }), me), 1);
  assert.equal(d.points(q({ rcvd: { zone: '28' }, them: st({ cont: 'EU' }) }), me), 5);
  assert.equal(d.points(q({ rcvd: { zone: '7' }, them: st({ cont: 'NA' }) }), me), 3);
});

test('L12: a VHF rover is a new QSO from each new grid; the ARRL VHF name follows the month', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'ARRL-VHF', sent: { grid: 'EN52' } });
  logQso(cfg, log, s, { call: 'K1ZZZ/R', band: '2M', mode: 'FM', ts: '2025-06-14T19:00:00Z', rcvd: { grid: 'EN51' } });
  logQso(cfg, log, s, { call: 'K1ZZZ/R', band: '2M', mode: 'FM', ts: '2025-06-14T21:00:00Z', rcvd: { grid: 'EM58' } });
  logQso(cfg, log, s, { call: 'K1ZZZ/R', band: '2M', mode: 'FM', ts: '2025-06-14T22:00:00Z', rcvd: { grid: 'EM58' } });
  assert.equal(sessionView(log, s).stats.dupes, 1);
  // and when we move, the same station counts again
  logQso(cfg, log, s, { call: 'K1ZZZ/R', band: '2M', mode: 'FM', ts: '2025-06-14T23:00:00Z', rcvd: { grid: 'EM58' }, sent: { grid: 'EN53' } });
  assert.equal(sessionView(log, s).stats.dupes, 1);
  const d = contestDef('ARRL-VHF')!;
  assert.equal(cabrilloName(d, 'CW', undefined, new Date('2026-01-17T19:00:00Z')), 'ARRL-VHF-JAN');
  assert.equal(cabrilloName(d, 'CW', undefined, new Date('2026-06-13T19:00:00Z')), 'ARRL-VHF-JUN');
  assert.equal(cabrilloName(d, 'CW', undefined, new Date('2026-09-12T19:00:00Z')), 'ARRL-VHF-SEP');
  assert.equal(contestDef('CQ-VHF')!.dupeExtra!({ grid: 'EN52' }, { grid: 'EM58aa' }).join('|'), 'EN52|EM58');
});

test('L12: CQ WW RTTY scores 1/2/3 with W/VE QTH multipliers', () => {
  assert.equal(defForTitle('CQ WW RTTY DX Contest')?.id, 'CQ-WW-RTTY');
  assert.equal(defForTitle('CQ World Wide DX Contest, CW')?.id, 'CQ-WW');
  const d = contestDef('CQ-WW-RTTY')!;
  const me = st({ dxcc: 291, cont: 'NA' });
  assert.equal(d.points(q({ fam: 'DG', them: st({ dxcc: 291, cont: 'NA' }) }), me), 1);
  assert.equal(d.points(q({ fam: 'DG', them: st({ dxcc: 1, cont: 'NA' }) }), me), 2);
  assert.equal(d.points(q({ fam: 'DG', them: st({ dxcc: 230, cont: 'EU' }) }), me), 3);
  assert.deepEqual(d.mults!(q({ rcvd: { zone: '5', loc: 'MA' }, them: st({ dxcc: 291 }) }), me), ['20M:Z5', '20M:C291', '20M:SMA']);
  assert.deepEqual(d.mults!(q({ rcvd: { zone: '1', loc: 'AK' }, them: st({ dxcc: 6 }) }), me), ['20M:Z1', '20M:C6'], 'KL7 is a country only');
  assert.deepEqual(d.mults!(q({ rcvd: { zone: '4', loc: 'ON' }, them: st({ dxcc: 1 }) }), me), ['20M:Z4', '20M:C1', '20M:SON']);
  // a DX station sends no QTH: not missing, and Cabrillo writes DX
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW-RTTY', sent: { zone: '4', loc: 'IL' } });
  assert.equal(s.cabrillo, 'CQ-WW-RTTY');
  logQso(cfg, log, s, { call: 'DL1ZZZ', freq: 14085, mode: 'RTTY', rcvd: { zone: '14' }, ts: '2025-09-27T01:00:00Z' });
  assert.match(cabrillo(log, s, stations[0]), /QSO: 14085 RY 2025-09-27 0100 N0CALL\s+599 4\s+IL\s+DL1ZZZ\s+599 14\s+DX/);
});

test('L12: Field Day and Winter Field Day refuse 60, 30, 17 and 12 m; WFD refuses WSJT modes', () => {
  for (const id of ['ARRL-FD', 'WFD']) {
    const d = contestDef(id)!;
    for (const b of ['60M', '30M', '17M', '12M']) assert.equal(d.bands.includes(b), false, `${id} ${b}`);
    assert.ok(d.bands.includes('6M') && d.bands.includes('160M'));
  }
  const log = fresh();
  const s = createSession(cfg, log, { def: 'WFD', sent: { class: '1H', section: 'IL' } });
  assert.throws(() => logQso(cfg, log, s, { call: 'K1ZZZ', band: '30M', mode: 'CW', rcvd: { class: '1H', section: 'CT' } }), /30M is not a Winter Field Day band/);
  assert.throws(() => logQso(cfg, log, s, { call: 'K1ZZZ', band: '20M', mode: 'FT8', rcvd: { class: '1H', section: 'CT' } }), /FT8 does not count/);
});

test('L12: a QSO party mobile in a new county is a new QSO; CNTY is "ST,County"', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'QSO-PARTY', cabrillo: 'OH-QSO-PARTY', sent: { loc: 'IL' } });
  const a = logQso(cfg, log, s, { call: 'K8ZZZ/M', band: '40M', mode: 'CW', ts: '2025-08-23T16:00:00Z', rcvd: { county: 'ADAM' } });
  logQso(cfg, log, s, { call: 'K8ZZZ/M', band: '40M', mode: 'CW', ts: '2025-08-23T17:00:00Z', rcvd: { county: 'BROW' } });
  logQso(cfg, log, s, { call: 'K8ZZZ/M', band: '40M', mode: 'CW', ts: '2025-08-23T17:10:00Z', rcvd: { county: 'BROW' } });
  assert.equal(sessionView(log, s).stats.dupes, 1);
  const f = JSON.parse(log.qso(a.qsoId!)!.fields) as Record<string, string>;
  assert.deepEqual([f.CNTY, f.STATE], ['OH,ADAM', 'OH']);
});

test('L13: Cabrillo writes the band designator for a QSO with no frequency', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'GENERIC' });
  logQso(cfg, log, s, { call: 'K9BBB', band: '40M', mode: 'CW', ts: '2025-03-01T16:00:00Z', rcvd: { exch: '5' } });
  logQso(cfg, log, s, { call: 'K9CCC', band: '20M', mode: 'SSB', ts: '2025-03-01T17:00:00Z', rcvd: { exch: 'OH' } });
  logQso(cfg, log, s, { call: 'K9DDD', band: '2M', mode: 'FM', ts: '2025-03-01T18:00:00Z', rcvd: { exch: 'OH' } });
  const lines = cabrillo(log, s, stations[0]).split('\r\n').filter((l) => l.startsWith('QSO:'));
  assert.deepEqual(lines.map((l) => l.slice(5, 10).trim()), ['7000', '14000', '144']);
});

test('L14: ADIF modes: JS8 and FT4 are MFSK, PSK31 is PSK, DIGI is refused', () => {
  assert.deepEqual(adifMode('JS8'), { MODE: 'MFSK', SUBMODE: 'JS8' });
  assert.deepEqual(adifMode('psk31'), { MODE: 'PSK', SUBMODE: 'PSK31' });
  const log = fresh();
  const s = createSession(cfg, log, { def: 'GENERIC' });
  const x = logQso(cfg, log, s, { call: 'K9JS', band: '20M', mode: 'JS8', ts: '2025-03-01T18:00:00Z', rcvd: { exch: '1' } });
  assert.deepEqual([log.qso(x.qsoId!)!.mode, log.qso(x.qsoId!)!.submode], ['MFSK', 'JS8']);
  assert.throws(() => logQso(cfg, log, s, { call: 'K9DG', band: '20M', mode: 'DIGI', rcvd: { exch: '1' } }), /DIGI is not an ADIF mode/);
});

test('L15: a contest time without a zone is UTC whatever the server zone', () => {
  const tz = process.env.TZ;
  process.env.TZ = 'America/Chicago';
  try {
    assert.equal(utcTime('2026-12-08 18:30').toISOString(), '2026-12-08T18:30:00.000Z');
    assert.equal(utcTime('2026-12-08T18:30:15').toISOString(), '2026-12-08T18:30:15.000Z');
    assert.equal(utcTime('2026-12-08T12:30:00-06:00').toISOString(), '2026-12-08T18:30:00.000Z');
    const log = fresh();
    const s = createSession(cfg, log, { def: 'GENERIC' });
    assert.equal(logQso(cfg, log, s, { call: 'K9TZ', band: '20M', mode: 'CW', ts: '2026-12-08 18:30', rcvd: { exch: '1' } }).ts, '2026-12-08T18:30:00.000Z');
    assert.equal(check(log, s, 'K9TZ', '20M', 'CW').dupe?.call, 'K9TZ');
  } finally {
    if (tz === undefined) delete process.env.TZ; else process.env.TZ = tz;
  }
});

test('ARRL VHF: 902/1296 count 4 and 2.3 GHz up 8 in January, 3 and 4 in June (rules 5.1, 5.2)', () => {
  const d = contestDef('ARRL-VHF')!;
  const q = (band: string, ts: string) => ({ call: 'K1ABC', band, fam: 'PH', rcvd: { grid: 'FN42' }, them: {} as Station, ts }) as Q;
  assert.equal(d.points(q('33CM', '2027-01-16T20:00:00Z'), {} as Station), 4);
  assert.equal(d.points(q('13CM', '2027-01-16T20:00:00Z'), {} as Station), 8);
  assert.equal(d.points(q('23CM', '2026-06-13T20:00:00Z'), {} as Station), 3);
  assert.equal(d.points(q('13CM', '2026-09-12T20:00:00Z'), {} as Station), 4);
  assert.equal(d.points(q('2M', '2027-01-16T20:00:00Z'), {} as Station), 1);
});
