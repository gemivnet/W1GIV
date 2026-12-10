// Logbook, QSO, QSL and Awards fixes (audit 2026-12-09). Invented calls and grids only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { awards, awardScope, titleCase } from '../src/extras.ts';
import { applyLotwRecord, transientFailure } from '../src/sync.ts';
import { createApp, exportRecords, retryDelay, RETRY_DELAYS_MS, SECURITY_HEADERS } from '../src/server.ts';
import { parseAdif } from '../src/adif.ts';
import { applySchemas } from '../src/features/index.ts';
import { cardWarnings, queueCard, receiveCard } from '../src/features/qsl.ts';

// home and a portable outing 20 km away (same WAS and VUCC circle), an old QTH 1,000 km off, all in the USA.
const YAML = `callsign: N0CALL
stations:
  - id: home
    name: Home
    grid: EN52wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    cq_zone: 4
    rig: Example 100
    antenna: Dipole
    upload: true
  - id: park
    kind: portable
    name: Park
    grid: EN52xb
    from: 2024-06-01
    to: 2024-06-02
    dxcc: 291
    state: IL
    upload: true
  - id: oldqth
    name: Old QTH
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    state: MA
    archive: true
`;

function setup() {
  const stations = parseStations(YAML);
  const log = new Log(':memory:', stations);
  applySchemas(log);
  log.qrzFrom = '2000-01-01';
  const cfg = { stations, qrzLogbooks: {}, lotw: { baseUrl: 'https://lotw.invalid' }, tqsl: { helper: '/bin/false' }, dataDir: '/nonexistent' } as unknown as Config;
  return { log, cfg, stations };
}
const q = (o: Record<string, string>) => ({ QSO_DATE: '20250101', TIME_ON: '1200', BAND: '20M', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'EN52wa', ...o });
const lotwQsl = (o: Record<string, string>) => ({ APP_LOTW_OWNCALL: 'N0CALL', STATION_CALLSIGN: 'N0CALL', MODE: 'FT8', APP_LOTW_MODEGROUP: 'DATA', QSL_RCVD: 'Y', QSLRDATE: '20250105', ...o });

test('awards: each award counts the profiles its rules allow; no station means the live one', () => {
  const { log, stations } = setup();
  log.addQso(q({ CALL: 'K1AAA', DXCC: '291', STATE: 'CT' }), 't');
  log.addQso(q({ CALL: 'K2AAA', DXCC: '291', STATE: 'NY', QSO_DATE: '20240601', MY_GRIDSQUARE: 'EN52xb' }), 't');
  log.addQso(q({ CALL: 'G3AAA', DXCC: '223', STATE: '', QSO_DATE: '20200101', MY_GRIDSQUARE: 'FN42aa' }), 't');
  log.addQso(q({ CALL: 'K3AAA', DXCC: '291', STATE: 'PA', QSO_DATE: '20200101', MY_GRIDSQUARE: 'FN42aa' }), 't');
  const s = awardScope(stations, 'home').scope;
  assert.deepEqual(s.dxcc.stations.sort(), ['home', 'park'], 'an archived profile no longer counts toward another station');
  assert.deepEqual(s.was.stations.sort(), ['home', 'park'], 'WAS: within 50 miles only');
  assert.deepEqual(s.vucc.stations.sort(), ['home', 'park']);
  const a = awards(log, 'home');
  assert.equal(a.station, 'home');
  assert.deepEqual(a.dxcc.entities.map((e) => e.dxcc).sort(), ['291'], 'DXCC: the archived old QTH (G3AAA) is left out');
  assert.deepEqual(awards(log, 'oldqth').dxcc.entities.map((e) => e.dxcc).sort(), ['223', '291'], 'picked itself, the old QTH still counts its own');
  assert.deepEqual(a.was.states.map((x) => x.state), ['CT', 'NY'], 'the old QTH is 1,000 km away: not for WAS');
  assert.equal(a.totals.qsos, 1, "totals are the station's own contacts");
  assert.equal(awards(log).station, 'home', 'the live station by default');
  assert.deepEqual(awards(log, 'oldqth').was.states.map((x) => x.state), ['PA']);
});

test('awards: a US QSO without STATE takes it from the lookup cache, worked only', () => {
  const { log } = setup();
  log.addQso(q({ CALL: 'W9AAA', DXCC: '291' }), 't');
  applyLotwRecord(log, lotwQsl({ CALL: 'W9AAA', BAND: '20M', QSO_DATE: '20250101', TIME_ON: '120000', DXCC: '291', MY_GRIDSQUARE: 'EN52WA' }));
  log.addQso(q({ CALL: 'W8AAA', DXCC: '291', TIME_ON: '1300' }), 't');
  const put = log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', '2025-01-01T00:00:00Z', 1, ?)");
  put.run('W9AAA', JSON.stringify({ fields: { state: 'WI', dxcc: 291 } }));
  put.run('W8AAA', JSON.stringify({ fields: { state: 'OH', dxcc: 291 } }));
  const a = awards(log, 'home');
  assert.deepEqual(a.was.states, [{ state: 'OH', confirmed: false, derived: true }, { state: 'WI', confirmed: false, derived: true }],
    'a LoTW confirmation without STATE does not confirm a state from the lookup');
  assert.equal(a.was.confirmed, 0);
});

test('a LoTW confirmation decides the entity, state and zone over what a logger wrote first', () => {
  const { log } = setup();
  log.addQso(q({ CALL: 'VE3AAA', CQZ: '5', GRIDSQUARE: 'FN03' }), 'import:x.adi');
  applyLotwRecord(log, lotwQsl({ CALL: 'VE3AAA', BAND: '20M', QSO_DATE: '20250101', TIME_ON: '120000', DXCC: '1', CQZ: '4', GRIDSQUARE: 'EN93AB', MY_GRIDSQUARE: 'EN52WA' }));
  const f = JSON.parse(log.qsos()[0]!.fields) as Record<string, string>;
  assert.equal(f.CQZ, '4');
  assert.equal(f.GRIDSQUARE, 'EN93AB', 'another square: LoTW wins');
  assert.equal(f.QSL_RCVD, 'Y');
  const a = awards(log, 'home');
  assert.deepEqual(a.waz.zones, [{ zone: 4, confirmed: true }]);
});

test('rows merged before: the one-time migration and awards() both read the confirming record', () => {
  const { log } = setup();
  const r = log.addQso(q({ CALL: 'VE3BBB', CQZ: '5' }), 'import:x.adi')!;
  // as an older version stored it: the logger's CQZ kept, the QSL only in lotw_records
  log.setLotw(r.id, { status: 'in_lotw', qsl: true, qslDate: '20250105' });
  log.upsertLotwRecord('k', r.id, lotwQsl({ CALL: 'VE3BBB', BAND: '20M', QSO_DATE: '20250101', TIME_ON: '120000', CQZ: '4', DXCC: '1' }));
  assert.deepEqual(awards(log, 'home').waz.zones, [{ zone: 4, confirmed: true }]);
  assert.equal(log.lotwWins(), 1);
  assert.equal((JSON.parse(log.qso(r.id)!.fields) as Record<string, string>).CQZ, '4');
});

test('busted calls never count, and QRZ is told to delete them', () => {
  const { log } = setup();
  const a = log.addQso(q({ CALL: 'K1BAD', DXCC: '291', STATE: 'VT' }), 't')!;
  log.setQrz(a.id, { status: 'uploaded', logid: '777', hash: 'x' });
  log.markBusted(a.id);
  const aw = awards(log, 'home');
  assert.equal(aw.dxcc.worked, 0);
  assert.equal(aw.was.worked, 0);
  assert.equal(aw.busted, 1);
  assert.deepEqual(log.db.prepare('SELECT station, logid FROM qrz_deletes').all().map((r) => ({ ...r })), [{ station: 'home', logid: '777' }]);
  assert.equal(log.qso(a.id)!.qrz_status, 'skip');
  assert.equal(log.qso(a.id)!.qrz_logid, null);
});

test('QSO page: edit in place before LoTW; a sent QSO is corrected as a new one and the old marked busted', () => {
  const { log } = setup();
  const a = log.addQso(q({ CALL: 'K1ABX' }), 't')!;
  assert.deepEqual(log.editQso(a.id, { call: 'k1abc', name: 'Pat', rstSent: '-10' }), { id: a.id });
  const r = log.qso(a.id)!;
  assert.equal(r.call, 'K1ABC');
  assert.equal((JSON.parse(r.fields) as Record<string, string>).NAME, 'Pat');
  assert.throws(() => log.editQso(a.id, { band: '11M' }), /not an amateur band/);
  log.setLotw(a.id, { status: 'uploaded', uploadedAt: '2025-01-02T00:00:00Z' });
  const res = log.editQso(a.id, { call: 'K1ABD' });
  assert.equal(res.busted, a.id);
  assert.notEqual(res.id, a.id);
  assert.equal(log.qso(res.id)!.call, 'K1ABD');
  assert.equal(log.qso(res.id)!.lotw_status, 'new', 'the corrected QSO uploads');
  assert.equal((JSON.parse(log.qso(a.id)!.fields) as Record<string, string>).APP_W1GIV_BUSTED, 'Y');
  assert.throws(() => log.editQso(a.id, { name: 'x' }), /busted/);
});

test('QSO page: delete removes an unsent QSO (card and QRZ copy with it); a sent one is marked busted', () => {
  const { log } = setup();
  const a = log.addQso(q({ CALL: 'K1DEL' }), 't')!;
  log.setQrz(a.id, { status: 'uploaded', logid: '55', hash: 'x' });
  queueCard(log, { qsoId: a.id });
  { const { undo, ...d } = log.deleteQso(a.id); assert.deepEqual(d, { deleted: true, busted: false }); assert.ok(undo); }
  assert.equal(log.qso(a.id), undefined);
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM qrz_deletes').get() as { n: number }).n, 1);
  const b = log.addQso(q({ CALL: 'K1KEEP', TIME_ON: '1400' }), 't')!;
  log.setLotw(b.id, { status: 'in_lotw' });
  assert.deepEqual(log.deleteQso(b.id), { deleted: false, busted: true });
  assert.ok(log.qso(b.id));
});

test('the rig and antenna stamped when a QSO was logged survive a profile change', () => {
  const { log, stations } = setup();
  const a = log.addQso(q({ CALL: 'K1RIG' }), 't')!;
  assert.equal((JSON.parse(log.qso(a.id)!.defaults) as Record<string, string>).MY_RIG, 'Example 100');
  stations[0]!.rig = 'Example 200';
  stations[0]!.antenna = 'Vertical';
  log.reassign();
  const d = JSON.parse(log.qso(a.id)!.defaults) as Record<string, string>;
  assert.equal(d.MY_RIG, 'Example 100');
  assert.equal(d.MY_ANTENNA, 'Dipole');
  const b = log.addQso(q({ CALL: 'K1NEW', TIME_ON: '1500' }), 't')!;
  assert.equal((JSON.parse(log.qso(b.id)!.defaults) as Record<string, string>).MY_RIG, 'Example 200', 'new QSOs get the new rig');
});

test('ADIF export: LoTW in LOTW_ fields, paper cards in QSL_, no internal fields, and LoTW report QSL_RCVD left out', () => {
  const { log } = setup();
  const a = log.addQso(q({ CALL: 'G4AAA', QSL_RCVD: 'N' }), 'import:x.adi')!;
  log.setLotw(a.id, { status: 'uploaded', uploadedAt: '2025-01-02T00:00:00Z' });
  applyLotwRecord(log, lotwQsl({ CALL: 'G4AAA', BAND: '20M', QSO_DATE: '20250101', TIME_ON: '120000', DXCC: '223', MY_GRIDSQUARE: 'EN52WA' }));
  const b = log.addQso(q({ CALL: 'G4BBB', TIME_ON: '1300' }), 't')!;
  receiveCard(log, b.id, { at: '2025-02-01', route: 'bureau', reply: false });
  log.markBusted(b.id);
  const [ra, rb] = exportRecords(log, [log.qso(a.id)!, log.qso(b.id)!]);
  assert.equal(ra!.LOTW_QSL_SENT, 'Y');
  assert.equal(ra!.LOTW_QSL_RCVD, 'Y');
  assert.equal(ra!.LOTW_QSLRDATE, '20250105');
  assert.equal(ra!.QSL_RCVD, undefined, "LoTW's QSL_RCVD is not a paper card");
  assert.equal(rb!.QSL_RCVD, 'Y');
  assert.equal(rb!.QSL_RCVD_VIA, 'B');
  assert.equal(rb!.LOTW_QSL_SENT, 'N', 'a busted call is never sent');
  assert.equal(rb!.APP_W1GIV_BUSTED, undefined);
  assert.equal(exportRecords(log, [log.qso(b.id)!], { internal: true })[0]!.APP_W1GIV_BUSTED, 'Y');
});

test('card warnings: entity already confirmed, no paper cards, busted', () => {
  const { log } = setup();
  const a = log.addQso(q({ CALL: 'G4CCC', DXCC: '223' }), 't')!;
  applyLotwRecord(log, lotwQsl({ CALL: 'G4CCC', BAND: '20M', QSO_DATE: '20250101', TIME_ON: '120000', DXCC: '223', COUNTRY: 'ENGLAND', MY_GRIDSQUARE: 'EN52WA' }));
  const b = log.addQso(q({ CALL: 'G4DDD', DXCC: '223', COUNTRY: 'ENGLAND', BAND: '40M' }), 't')!;
  log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES ('G4DDD', 'qrz', '2025-01-01T00:00:00Z', 1, ?)").run(JSON.stringify({ fields: { qslPaper: false } }));
  assert.match(cardWarnings(log, a.id).join(' '), /already confirmed on LoTW/);
  const w = cardWarnings(log, b.id).join(' ');
  assert.match(w, /England is already confirmed on LoTW/);
  assert.match(w, /do not return paper cards/);
});

test('sync retry: network failures and LoTW busy retry after 1 h, then 3 h; other failures do not', () => {
  const fail = { uploads: [{ station: 'home', count: 3, ok: false, sent: false, meaning: 'connection to LoTW failed', code: 11 }] };
  assert.equal(transientFailure(fail), true);
  assert.equal(retryDelay(fail, 0), RETRY_DELAYS_MS[0]);
  assert.equal(retryDelay(fail, 1), RETRY_DELAYS_MS[1]);
  assert.equal(retryDelay(fail, 2), null);
  assert.equal(retryDelay({ uploads: [{ ...fail.uploads[0]!, code: 15, meaning: 'wrong key passphrase' }] }, 0), null);
  assert.equal(retryDelay(new Error('fetch failed'), 0), RETRY_DELAYS_MS[0]);
  assert.equal(retryDelay(new Error('LOTW_USERNAME / LOTW_PASSWORD are not set'), 0), null);
  assert.equal(retryDelay({ uploads: [] }, 0), null);
});

test('titleCase keeps small words small', () => {
  assert.equal(titleCase('UNITED STATES OF AMERICA'), 'United States of America');
  assert.equal(titleCase('TRINIDAD & TOBAGO'), 'Trinidad & Tobago');
  assert.equal(titleCase('Isle of Man'), 'Isle of Man');
});

test('HTTP: security headers, history import, edit and delete, ADIF export of a selection', async () => {
  const { log, cfg } = setup();
  const server = createApp(cfg, log);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  const w = { 'X-W1GIV': '1' };
  try {
    const st = await fetch(`${base}/api/stations`);
    for (const [k, v] of Object.entries(SECURITY_HEADERS)) assert.equal(st.headers.get(k), v, k);
    assert.match(st.headers.get('content-security-policy')!, /frame-ancestors 'none'/);
    // a history file: an archive station's QSO (the new-QSO route refuses it), a latin1 name keeps its length
    const latin = Buffer.concat([Buffer.from('<CALL:5>K1OLD<QSO_DATE:8>20200101<TIME_ON:4>1200<BAND:3>20M<MODE:2>CW<MY_GRIDSQUARE:6>FN42aa<NAME:4>Jos'), Buffer.from([0xe9]), Buffer.from('<EOR>')]);
    const refused = await fetch(`${base}/api/qsos`, { method: 'POST', headers: { ...w, 'Content-Type': 'text/plain' }, body: latin });
    assert.equal(refused.status, 422);
    const imp = await fetch(`${base}/api/import?name=old.adi`, { method: 'POST', headers: { ...w, 'Content-Type': 'application/octet-stream' }, body: latin });
    assert.equal(imp.status, 200);
    assert.equal(((await imp.json()) as { added: number }).added, 1);
    const row = log.qsos()[0]!;
    assert.equal(row.station, 'oldqth');
    assert.equal(row.source, 'import:old.adi');
    assert.equal((JSON.parse(row.fields) as Record<string, string>).NAME, 'José');
    const put = await fetch(`${base}/api/qsos/${row.id}`, { method: 'PUT', headers: { ...w, 'Content-Type': 'application/json' }, body: JSON.stringify({ name: 'Joe', call: 'K1OLE' }) });
    assert.equal(put.status, 200);
    assert.equal(((await put.json()) as { qso: { call: string } }).qso.call, 'K1OLE');
    const bad = await fetch(`${base}/api/qsos/${row.id}`, { method: 'PUT', headers: { ...w, 'Content-Type': 'application/json' }, body: JSON.stringify({ grid: 'nope' }) });
    assert.equal(bad.status, 422);
    const adi = await fetch(`${base}/api/qsos.adi?ids=${row.id}`);
    assert.match(adi.headers.get('content-disposition')!, /attachment/);
    assert.equal(parseAdif(Buffer.from(await adi.arrayBuffer())).records[0]!.CALL, 'K1OLE');
    const del = await fetch(`${base}/api/qsos/${row.id}`, { method: 'DELETE', headers: w });
    { const { undo, ...d } = await del.json() as { undo: number }; assert.deepEqual(d, { deleted: true, busted: false }); assert.ok(undo); }
    assert.equal((await fetch(`${base}/api/qsos/${row.id}`, { method: 'DELETE', headers: w })).status, 404);
  } finally {
    server.close();
  }
});

test('DXCC endorsement steps: 50 to 250, 25 to 300, then 5', async () => {
  const { nextEndorsement } = await import('../web/src/api.ts');
  assert.deepEqual([100, 149, 240, 250, 290, 300, 333].map(nextEndorsement), [150, 150, 250, 275, 300, 305, 335]);
});
