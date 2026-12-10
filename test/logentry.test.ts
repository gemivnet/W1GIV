// Logging by hand, from any date, and undoing an import (src/features/logentry.ts, src/importer.ts). This log feeds
// LoTW, which never forgets: each test here is a way a wrong QSO could have reached it. Invented calls and grids only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { createApp } from '../src/server.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { checkEntry, type Entry } from '../src/features/logentry.ts';
import { importAdifText, imports, undoImport, UndoBusy } from '../src/importer.ts';
import { applyLotwRecord } from '../src/sync.ts';
import { queueCard } from '../src/features/qsl.ts';
import { adifMode } from '../src/qso.ts';
import { writeAdif, type AdifRecord } from '../src/adif.ts';
import { linkKhz, targetFrom } from '../web/src/components/log/target.ts';
import { parseTime } from '../web/src/components/log/fields.tsx';
import { changes } from '../web/src/components/log/EditQso.tsx';
import { listParams, listSearch, qsoUrl } from '../web/src/components/log/list.ts';
import { keptWords } from '../web/src/components/log/Imports.tsx';

process.env.TZ = 'America/Chicago';
const YAML = `callsign: N0CALL
stations:
  - id: home
    name: Home
    grid: EN52wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    rig: Example 100
    antenna: Dipole
    upload: true
  - id: park
    kind: portable
    name: Park
    grid: EN53aa
    from: 2025-06-27
    to: 2025-06-29
    dxcc: 291
    state: IL
    upload: true
  - id: car
    kind: mobile
    name: Car
    callsign: N0CALL/M
    grid: EN52
    from: 2024-01-01
    dxcc: 291
    upload: true
  - id: oldqth
    name: Old QTH
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    state: MA
    archive: true
`;
const NOW = new Date('2025-07-10T15:00:00Z');
function setup() {
  const stations = parseStations(YAML);
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const cfg = { stations, qrzLogbooks: {}, lotw: { baseUrl: 'https://lotw.invalid' }, tqsl: { helper: '/bin/false' }, dataDir: '/nonexistent' } as unknown as Config;
  const check = (e: Partial<Entry>, now = NOW) => checkEntry(cfg, log, { call: 'K9ZZA', when: '2025-07-01T14:32', mode: 'USB', freq: '14.205', ...e }, now);
  return { log, cfg, stations, check };
}
const bad = (c: { problems: string[] }, re: RegExp) => assert.match(c.problems.join(' | '), re);
const adi = (o: AdifRecord): AdifRecord => ({ CALL: 'K9ZZA', QSO_DATE: '20250701', TIME_ON: '143200', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52wa', ...o });

test('entry: a past QSO becomes proper ADIF on the station its date picks, with that station\'s grid', () => {
  const { check, log } = setup();
  const r = check({ mode: 'FT4', freq: '14.080', power: '100 W', rig: 'DB-1', antenna: 'Beam', rstSent: '-10', state: 'wi' });
  assert.deepEqual(r.problems, []);
  assert.equal(r.station!.id, 'home');
  assert.deepEqual(r.rec, { CALL: 'K9ZZA', QSO_DATE: '20250701', TIME_ON: '143200', BAND: '20M', FREQ: '14.080000', MODE: 'MFSK', SUBMODE: 'FT4', RST_SENT: '-10',
    STATE: 'WI', TX_PWR: '100', MY_RIG: 'DB-1', MY_ANTENNA: 'Beam' });
  const row = log.qso(log.addQso(r.rec, 'manual')!.id)!;
  assert.deepEqual([row.station, Log.fullFields(row).MY_GRIDSQUARE, Log.fullFields(row).STATION_CALLSIGN], ['home', 'EN52wa', 'N0CALL']);
  log.deleteQso(row.id);
  assert.equal(log.qsos().length, 0, 'checking saves nothing');
  assert.equal(check({ freq: undefined, band: '40m', mode: 'CW' }).rec.BAND, '40M', 'a band alone is enough');
  assert.equal(check({ freq: undefined, band: '40m', mode: 'CW' }).rec.FREQ, undefined);
});

test('entry: modes as ADIF has them', () => {
  for (const [m, want] of [['USB', { MODE: 'SSB', SUBMODE: 'USB' }], ['FT8', { MODE: 'FT8' }], ['FT4', { MODE: 'MFSK', SUBMODE: 'FT4' }], ['JS8', { MODE: 'MFSK', SUBMODE: 'JS8' }],
    ['PSK31', { MODE: 'PSK', SUBMODE: 'PSK31' }], ['DMR', { MODE: 'DIGITALVOICE', SUBMODE: 'DMR' }], ['cw', { MODE: 'CW' }]] as const) assert.deepEqual(adifMode(m), want);
  assert.deepEqual(adifMode('SSB', 'LSB'), { MODE: 'SSB', SUBMODE: 'LSB' });
});

test('entry: the local day decides the station, not the UTC one', () => {
  const { check } = setup();
  // the outing's last day is Sunday the 29th: 19:30 local that evening is already Monday in UTC
  assert.equal(check({ when: '2025-06-30T00:30' }).station!.id, 'park');
  assert.equal(check({ when: '2025-06-30T04:59' }).station!.id, 'park');
  assert.equal(check({ when: '2025-06-30T05:00' }).station!.id, 'home');
  // and its first day starts at local midnight
  assert.equal(check({ when: '2025-06-27T04:59' }).station!.id, 'home');
  assert.equal(check({ when: '2025-06-27T05:00' }).station!.id, 'park');
  // a QSO logged now, that same Sunday evening, goes to the outing too
  const now = check({ when: 'now' }, new Date('2025-06-30T00:30:15Z'));
  assert.equal(now.station!.id, 'park');
  assert.equal(now.rec.MY_GRIDSQUARE, 'EN53aa');
  assert.equal(now.rec.QSO_DATE + now.rec.TIME_ON!, '20250630003015', 'stamped in UTC by the server');
});

test('entry: midnight UTC, and times that do not exist', () => {
  const { check, log } = setup();
  assert.equal(check({ when: '2025-07-02T00:00' }).rec.QSO_DATE, '20250702');
  assert.equal(check({ when: '2025-07-02T00:00' }).rec.TIME_ON, '000000');
  assert.equal(check({ when: '2025-07-01T23:59:59Z' }).rec.TIME_ON, '235959');
  for (const when of ['', '2025-07-01', '2025-07-01T24:00', '2025-02-30T10:00', '2025-07-01T10:60', 'yesterday', '2025-07-01T10:00-05:00']) bad(check({ when }), /UTC date and time/);
  bad(check({ when: '2025-07-10T20:00' }), /future/);
  assert.deepEqual(check({ when: '2025-07-10T15:05' }).problems, [], 'a clock five minutes off is fine');
  bad(check({ when: '1925-07-10T15:00' }), /before 1945/);
  // a duplicate across midnight is still seen
  log.addQso(adi({ MODE: 'SSB', SUBMODE: 'USB', TIME_ON: '235500' }), 't');
  assert.equal(check({ when: '2025-07-02T00:10' }).duplicates.length, 1);
  assert.equal(check({ when: '2025-07-02T00:26' }).duplicates.length, 0);
});

test('entry: an archived station refuses, and a station picked against its dates does too', () => {
  const { check } = setup();
  const old = check({ when: '2023-05-01T12:00' });
  assert.equal(old.station!.id, 'oldqth');
  bad(old, /archived station/);
  bad(check({ profile: 'oldqth' }), /archived/);
  bad(check({ profile: 'park' }), /dated 2025-06-27 to 2025-06-29/);
  bad(check({ profile: 'home', when: '2023-05-01T12:00' }), /dated 2024-01-01/);
  assert.deepEqual(check({ profile: 'home', when: '2025-06-28T12:00' }).problems, [], 'at home on a day the outing also covers');
  assert.equal(check({ profile: 'home', when: '2025-06-28T12:00' }).rec.MY_GRIDSQUARE, 'EN52wa');
  bad(check({ profile: 'nope' }), /does not exist/);
});

test('entry: a mobile station needs to know where it was', () => {
  const { check, log } = setup();
  bad(check({ profile: 'car' }), /Give the grid/);
  const r = check({ profile: 'car', myGrid: 'EM79', myState: 'oh' });
  assert.deepEqual(r.problems, []);
  assert.equal(r.rec.MY_GRIDSQUARE, 'EM79'); assert.equal(r.rec.MY_STATE, 'OH');
  assert.equal(log.addQso(r.rec, 't')!.station, 'car');
  assert.match(check({ profile: 'car', myGrid: 'EM79' }).warnings.join(), /state/);
  // a QSO placed in the home square would be sorted onto the home station: say so instead of logging it there
  bad(check({ profile: 'car', myGrid: 'EN52' , when: '2025-07-01T12:00' }).problems.length ? check({ profile: 'car', myGrid: 'EN53' , when: '2025-06-28T12:00' }) : check({ profile: 'car', myGrid: '' }), /do not put this QSO on|Give the grid/);
});

test('entry: odd calls, and things that are not calls', () => {
  const { check } = setup();
  for (const call of ['W1AW/M', 'VP2E/W1AW', 'w1aw/m', '3DA0ZZ', 'R1ZZ']) { const c = check({ call }); assert.deepEqual(c.problems, [], call); assert.equal(c.rec.CALL, call.toUpperCase()); }
  for (const call of ['HELLO', '123', 'W1AW/', '/W1AW', 'W1//AW', 'W1AW!', 'K9']) bad(check({ call }), /not a callsign/);
  bad(check({ call: '' }), /Type a callsign/);
  bad(check({ call: 'N0CALL' }), /your own call/);
});

test('entry: W1AW and W1AW/M are two stations, not a duplicate', () => {
  const { check, log } = setup();
  log.addQso(adi({ CALL: 'W1AW/M', MODE: 'SSB', SUBMODE: 'USB' }), 't');
  assert.equal(check({ call: 'W1AW' }).duplicates.length, 0);
  assert.equal(check({ call: 'W1AW/M' }).duplicates.length, 1);
});

test('entry: a band and frequency that disagree never get in', () => {
  const { check } = setup();
  bad(check({ freq: '7.1', band: '20M' }), /is on 40m, not 20m/);
  bad(check({ freq: '27.185' }), /not on an amateur band/);
  bad(check({ freq: '14205' }), /not on an amateur band/);
  bad(check({ freq: 'abc' }), /not on an amateur band/);
  bad(check({ freq: undefined, band: '11M' }), /not an amateur band/);
  bad(check({ freq: undefined, band: undefined }), /band or the frequency/);
  bad(check({ mode: '' }), /mode/); bad(check({ power: 'lots' }), /watts/); bad(check({ grid: 'ZZ99' }), /locator/); bad(check({ state: 'Ohio' }), /two letter/);
});

test('entry: duplicates are found on any station, by mode, and not for other modes', () => {
  const { check, log } = setup();
  const at = (m: string, o: AdifRecord) => log.addQso(adi({ TIME_ON: m, ...o }), 't');
  at('140500', { MODE: 'SSB', SUBMODE: 'LSB' });
  assert.equal(check({}).duplicates.length, 1, 'USB and LSB are one mode, 27 minutes apart');
  assert.equal(check({ when: '2025-07-01T14:36' }).duplicates.length, 0, '31 minutes apart');
  assert.equal(check({ mode: 'FM' }).duplicates.length, 0, 'FM twenty minutes later is another contact');
  assert.equal(check({ freq: '7.2' }).duplicates.length, 0);
  // the same contact filed at the old QTH by an import
  at('143300', { CALL: 'K8ZZB', MODE: 'SSB', MY_GRIDSQUARE: 'FN42aa' });
  assert.equal(check({ call: 'K8ZZB' }).duplicates[0]!.station, 'oldqth');
});

async function serve() {
  const s = setup();
  const srv = createApp(s.cfg, s.log).listen(0);
  const base = `http://127.0.0.1:${(srv.address() as AddressInfo).port}`;
  const http = async (method: string, path: string, body?: unknown) => {
    const res = await fetch(`${base}${path}`, { method, headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: body === undefined ? undefined : JSON.stringify(body) });
    return { status: res.status, body: await res.json() as any };
  };
  return { ...s, http, done: () => srv.close() };
}
const E = { call: 'K9ZZA', when: '2025-07-01T14:32', mode: 'FT8', freq: '14.074' };

test('API: saving, the duplicate stop, and a second contact on purpose that never merges', async () => {
  const t = await serve();
  try {
    const a = await t.http('POST', '/api/logentry', { ...E, station: 'home' });
    assert.equal(a.status, 200); assert.equal(a.body.qso.station, 'home'); assert.equal(a.body.qso.lotw.status, 'new'); assert.equal(a.body.qso.fields.MY_ANTENNA, 'Dipole');
    const b = await t.http('POST', '/api/logentry', { ...E, when: '2025-07-01T14:40', name: 'Someone else' });
    assert.equal(b.status, 409); assert.equal(b.body.duplicate, true); assert.equal(b.body.duplicates[0].id, a.body.id);
    assert.equal(t.log.qsos().length, 1);
    assert.equal(t.log.qso(a.body.id)!.fields.includes('Someone else'), false, 'and nothing was merged into the first');
    const c = await t.http('POST', '/api/logentry', { ...E, when: '2025-07-01T14:40', duplicateOk: true });
    assert.equal(c.status, 200); assert.notEqual(c.body.id, a.body.id);
    assert.equal(t.log.qsos().length, 2);
    // only a real yes counts
    assert.equal((await t.http('POST', '/api/logentry', { ...E, duplicateOk: 'false' })).status, 409);
  } finally { t.done(); }
});

test('API: the station on screen must be the one it lands on; archived and unplaced are refused whole', async () => {
  const t = await serve();
  try {
    const moved = await t.http('POST', '/api/logentry', { ...E, station: 'park' });
    assert.equal(moved.status, 409); assert.match(moved.body.error, /Home/); assert.ok(!moved.body.duplicate);
    assert.equal((await t.http('POST', '/api/logentry', { ...E, when: '2023-05-01T12:00' })).status, 422);
    assert.equal((await t.http('POST', '/api/logentry', { ...E, freq: '7.1', band: '20M' })).status, 422);
    assert.equal((await t.http('POST', '/api/logentry', null)).status, 422);
    assert.equal(t.log.qsos().length, 0);
    const c = await t.http('POST', '/api/logentry/check', { ...E });
    assert.equal(c.status, 200); assert.equal(c.body.station.id, 'home'); assert.equal(c.body.defaults.antenna, 'Dipole'); assert.match(c.body.fate, /goes to LoTW/);
    assert.equal(t.log.qsos().length, 0);
  } finally { t.done(); }
});

test('API: previous and next follow the filtered list, and ties in time keep their order', async () => {
  const t = await serve();
  try {
    const ids = ['K1ZZA', 'K2ZZA', 'W3ZZB', 'K4ZZA'].map((c, i) => t.log.addQso(adi({ CALL: c, TIME_ON: i < 2 ? '120000' : `13000${i}` }), 't')!.id);
    const all = (await t.http('GET', '/api/logentry/ids')).body.ids as number[];
    assert.deepEqual(all, [ids[3], ids[2], ids[1], ids[0]]);
    assert.deepEqual((await t.http('GET', '/api/qsos')).body.map((r: { id: number }) => r.id), all);
    assert.deepEqual((await t.http('GET', `/api/logentry/neighbors/${ids[1]}?q=ZZA`)).body, { newer: ids[3], older: ids[0], index: 1, total: 3 });
    assert.deepEqual((await t.http('GET', `/api/logentry/neighbors/${ids[2]}?q=ZZA`)).body, { newer: null, older: null, index: -1, total: 3 });
  } finally { t.done(); }
});

test('API: an edit reaches state, power, rig and antenna; a bad one says why', async () => {
  const t = await serve();
  try {
    const { body: { id } } = await t.http('POST', '/api/logentry', E);
    const r = await t.http('PUT', `/api/logentry/${id}`, { state: 'wi', power: '50 W', rig: 'DB-1', antenna: 'Beam' });
    assert.equal(r.status, 200);
    const f = r.body.qso.fields;
    assert.deepEqual([f.STATE, f.TX_PWR, f.MY_RIG, f.MY_ANTENNA], ['WI', '50', 'DB-1', 'Beam']);
    const back = await t.http('PUT', `/api/logentry/${id}`, { rig: '', antenna: '', power: '' });
    assert.deepEqual([back.body.qso.fields.MY_RIG, back.body.qso.fields.MY_ANTENNA, back.body.qso.fields.TX_PWR], ['Example 100', 'Dipole', undefined]);
    for (const e of [{ power: 'x' }, { state: 'Ohio' }, { freq: '7.1', band: '20M' }, { freq: '27.2' }, { time: '2099-01-01T00:00:00Z' }, { time: '2023-05-01T00:00:00Z' }, { call: 'HELLO' }]) assert.equal((await t.http('PUT', `/api/logentry/${id}`, e)).status, 422, JSON.stringify(e));
    const m = (await t.http('PUT', `/api/logentry/${id}`, { mode: 'FT4' })).body.qso;
    assert.deepEqual([m.mode, m.submode], ['MFSK', 'FT4']);
    assert.equal((await t.http('PUT', '/api/logentry/9999', { name: 'x' })).status, 404);
  } finally { t.done(); }
});

test('edit: an unsent QSO moved to another day moves to that day\'s station before it can upload', () => {
  const { log } = setup();
  const { MY_GRIDSQUARE: _g, ...noGrid } = adi({});
  const a = log.addQso(noGrid, 't')!;
  assert.equal(a.station, 'home');
  log.editQso(a.id, { time: '2025-06-28T12:00:00Z' });
  const r = log.qso(a.id)!;
  assert.equal(r.station, 'park');
  assert.equal(Log.fullFields(r).MY_GRIDSQUARE, 'EN53aa', 'and is stamped with that station');
  assert.throws(() => log.editQso(a.id, { time: '2023-05-01T12:00:00Z' }), /archived/);
  assert.equal(log.qso(a.id)!.ts, '2025-06-28T12:00:00Z', 'a refused edit changes nothing');
  // one that says where it was made cannot be dated before that station existed
  const b = log.addQso(adi({ CALL: 'K8ZZB' }), 't')!;
  assert.throws(() => log.editQso(b.id, { time: '2023-05-01T12:00:00Z' }), /Home is dated/);
});

test('edit: the state typed with a corrected call is kept, and a new band takes its own antenna', () => {
  const { log } = setup();
  const a = log.addQso(adi({ STATE: 'OH' }), 't')!;
  log.editQso(a.id, { call: 'K9ZZB', state: 'IN' });
  assert.equal(JSON.parse(log.qso(a.id)!.fields).STATE, 'IN');
  log.editQso(a.id, { call: 'K9ZZC' });
  assert.equal(JSON.parse(log.qso(a.id)!.fields).STATE, undefined);
  log.db.prepare("INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES ('Dipole', '', '[\"20m\"]', 'up', '', 1, '', ''), ('Vertical', '', '[\"2m\"]', 'up', '', 2, '', '')").run();
  log.editQso(a.id, { freq: '144.174' });
  const r = log.qso(a.id)!;
  assert.deepEqual([r.band, Log.fullFields(r).MY_ANTENNA], ['2M', 'Vertical']);
});

const imp = (log: Log, recs: AdifRecord[], name = 'demo.adi') => importAdifText(log, writeAdif(recs), `import:${name}`);

test('undo an import: what it added goes, once, and QRZ is told', () => {
  const { log } = setup();
  const s = imp(log, [adi({}), adi({ CALL: 'K8ZZB' }), { CALL: 'BROKEN' }]);
  assert.deepEqual([s.added, s.merged, s.skipped], [2, 0, 1]);
  log.setQrz(log.qsos()[0]!.id, { status: 'uploaded', logid: '42' });
  assert.equal(imports(log)[0]!.undo.remove, 2);
  const u = undoImport(log, s.importId!);
  assert.deepEqual(u.undo, { remove: 2, kept: [], gone: 0 });
  assert.ok(u.undoneAt);
  assert.equal(log.qsos().length, 0);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM qrz_deletes').get() as { n: number }).n, 1);
  assert.throws(() => undoImport(log, s.importId!), /already/);
  assert.throws(() => undoImport(log, 99), /no such import/);
  assert.equal(log.getState('lock.sync'), undefined, 'locks are let go');
  // and it can be imported again
  assert.equal(imp(log, [adi({})]).added, 1);
});

test('undo: rows that were there before stay, details it filled in included, and it says so', () => {
  const { log } = setup();
  const mine = log.addQso(adi({ NAME: 'Pat' }), 'wsjtx')!;
  const s = imp(log, [adi({ TIME_ON: '143300', NAME: 'Wrong', QTH: 'Springfield' }), adi({ CALL: 'K8ZZB' })]);
  assert.deepEqual([s.added, s.merged, s.filled], [1, 1, 1]);
  const u = undoImport(log, s.importId!);
  assert.equal(u.undo.remove, 1); assert.equal(u.filled, 1);
  const f = JSON.parse(log.qso(mine.id)!.fields) as AdifRecord;
  assert.deepEqual([f.NAME, f.QTH, f.TIME_ON], ['Pat', 'Springfield', '143200']);
  assert.equal(log.qsos().length, 1);
});

test('undo: never what LoTW has, was sent, or confirmed', () => {
  const { log } = setup();
  const s = imp(log, ['K1ZZA', 'K1ZZB', 'K1ZZC', 'K1ZZD', 'K1ZZE'].map((c) => adi({ CALL: c })));
  const id = (c: string) => log.qsos({ call: c })[0]!.id;
  log.setLotw(id('K1ZZA'), { status: 'uploaded', uploadedAt: '2025-07-02T00:00:00Z' });
  applyLotwRecord(log, { ...adi({ CALL: 'K1ZZB' }), APP_LOTW_OWNCALL: 'N0CALL', APP_LOTW_MODEGROUP: 'DATA', QSL_RCVD: 'Y', QSLRDATE: '20250703' });
  // sent, then put back in the queue because LoTW did not show it: it may still turn up there
  log.setLotw(id('K1ZZC'), { status: 'new', uploadedAt: '2025-07-02T00:00:00Z' });
  const u = undoImport(log, s.importId!);
  assert.equal(u.undo.remove, 2);
  assert.deepEqual(u.undo.kept.map((k) => [k.call, k.reason]).sort(), [['K1ZZA', 'lotw'], ['K1ZZB', 'lotw'], ['K1ZZC', 'lotw']]);
  assert.deepEqual(log.qsos().map((r) => r.call).sort(), ['K1ZZA', 'K1ZZB', 'K1ZZC']);
  for (const r of log.qsos()) assert.ok(!r.fields.includes('BUSTED'), 'kept as they were, not marked busted');
});

test('undo: never what another log, an edit, a paper card or a later import has touched', () => {
  const { log } = setup();
  const s = imp(log, ['K1ZZA', 'K1ZZB', 'K1ZZC', 'K1ZZD', 'K1ZZE'].map((c) => adi({ CALL: c })), 'a.adi');
  const id = (c: string) => log.qsos({ call: c })[0]!.id;
  log.addQso(adi({ CALL: 'K1ZZA' }), 'wsjtx'); // the same contact from WSJT-X, with nothing new in it
  log.editQso(id('K1ZZB'), { comment: 'good one' });
  queueCard(log, { qsoId: id('K1ZZC') });
  const b = imp(log, [adi({ CALL: 'K1ZZD' })], 'b.adi');
  assert.deepEqual([b.added, b.merged], [0, 1]);
  const why = () => Object.fromEntries(imports(log).find((x) => x.file === 'a.adi')!.undo.kept.map((k) => [k.call, k.reason]));
  assert.deepEqual(why(), { K1ZZA: 'source', K1ZZB: 'changed', K1ZZC: 'card', K1ZZD: 'source' });
  undoImport(log, b.importId!);
  assert.equal(log.qsos().length, 5, 'undoing an import that added nothing removes nothing');
  const u = undoImport(log, s.importId!);
  assert.equal(u.undo.remove, 1);
  assert.deepEqual(log.qsos().map((r) => r.call).sort(), ['K1ZZA', 'K1ZZB', 'K1ZZC', 'K1ZZD']);
  assert.match(keptWords(u.undo.kept), /^4 QSOs from it stay/);
});

test('undo: the same file imported twice comes out when both are undone', () => {
  const { log } = setup();
  const one = imp(log, [adi({})]), two = imp(log, [adi({})]);
  assert.equal(imports(log).find((x) => x.id === one.importId)!.undo.remove, 0);
  undoImport(log, two.importId!); undoImport(log, one.importId!);
  assert.equal(log.qsos().length, 0);
});

test('undo: a new QSO that got a deleted row\'s number is not the import\'s', () => {
  const { log } = setup();
  const s = imp(log, [adi({})]);
  const id = log.qsos()[0]!.id;
  log.deleteQso(id);
  const other = log.addQso(adi({ CALL: 'W8ZZD' }), 'wsjtx')!;
  assert.equal(other.id, id, 'SQLite hands the number out again');
  const u = undoImport(log, s.importId!);
  assert.deepEqual(u.undo, { remove: 0, kept: [], gone: 1 });
  assert.equal(log.qsos()[0]!.call, 'W8ZZD');
});

test('undo: not while an upload has the rows in hand', async () => {
  const { log } = setup();
  const s = imp(log, [adi({})]);
  assert.ok(log.tryLock('sync'));
  assert.throws(() => undoImport(log, s.importId!), UndoBusy);
  assert.equal(log.qsos().length, 1);
  assert.ok(log.getState('lock.sync'), 'the upload keeps its lock');
  log.unlock('sync');
  assert.ok(log.tryLock('qrz'));
  assert.throws(() => undoImport(log, s.importId!), UndoBusy);
  assert.equal(log.getState('lock.sync'), undefined);
});

test('import: twin records in one file are one QSO, and undo takes it out; the events list stays small', () => {
  const { log } = setup();
  const s = imp(log, [adi({}), adi({ TIME_ON: '143230', QTH: 'Springfield' })]);
  assert.deepEqual([s.added, s.merged], [1, 1]);
  assert.equal(undoImport(log, s.importId!).undo.remove, 1);
  assert.ok(log.events(5).every((e) => (e.detail ?? '').length < 400));
  // one QSO logged through the API is not an import
  importAdifText(log, writeAdif([adi({})]), 'api');
  assert.equal(imports(log).length, 1);
});

test('work this station: the link, with its frequency in MHz', () => {
  assert.deepEqual(['14.205', '14.2055', '146.52', '5.357', '10489.55', '', 'x', '-3'].map(linkKhz), [14205, 14205.5, 146520, 5357, 10489550, null, null, null]);
  assert.equal(targetFrom('view=x'), null);
  assert.deepEqual(targetFrom('call=w1aw/m&freq=14.205&mode=SSB&grid=EN52'), { call: 'W1AW/M', grid: 'EN52', tune: { mhz: 14.205, mode: 'USB', label: '14.205 USB' } });
  assert.deepEqual(targetFrom('call=K9ZZA&freq=14.0752&mode=FT8'), { call: 'K9ZZA', grid: '', data: 'FT8', tune: { mhz: 14.074, mode: 'DATA', label: '14.074 FT8' } });
  assert.equal(targetFrom('call=K9ZZA&freq=7.2&mode=SSB')!.tune!.mode, 'LSB');
  assert.equal(targetFrom('call=K9ZZA&freq=14.3&mode=LSB')!.tune!.mode, 'LSB', 'a sideband named in the link is meant');
  assert.deepEqual(targetFrom('call=K9ZZA')!.tune, undefined);
  assert.deepEqual(targetFrom('freq=146.52&mode=FM'), { call: '', grid: '', tune: { mhz: 146.52, mode: 'FM', label: '146.520 FM' } }, 'Scanner sends no call');
  assert.equal(targetFrom('call=<b>K9ZZA')!.call, 'BK9ZZA');
});

test('page helpers: times as typed, what an edit sends, the logbook in the URL', () => {
  assert.deepEqual(['1432', '932', '14:32', '14:32:10', '2400', '1460', 'x', ''].map(parseTime), ['14:32', '09:32', '14:32', '14:32:10', '', '', '', '']);
  const v = { call: 'K9ZZA', date: '2025-07-01', time: '14:32', band: '20M', mode: 'FT8', freq: '14.074', rstSent: '', rstRcvd: '', grid: '', name: '', qth: '', state: '', comment: '', power: '', rig: 'A', antenna: '' };
  assert.deepEqual(changes(v, v), {}, 'the seconds of an untouched time are not rounded away');
  assert.deepEqual(changes(v, { ...v, time: '1432' }), {});
  assert.deepEqual(changes(v, { ...v, time: '0001', rig: '' }), { time: '2025-07-01T00:01:00Z', rig: '' });
  assert.deepEqual(listSearch('q=K9ZZA&undo=3&add=1'), 'q=K9ZZA');
  assert.equal(listParams('view=upload&archive=0&q=K9').lotw, 'new');
  assert.equal(listParams('archive=0').archive, false);
  assert.equal(qsoUrl(5, 'q=a&station=home'), '/qso/5?list=q%3Da%26station%3Dhome');
});
