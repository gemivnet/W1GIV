// Upload: mobile TQSL locations, TQSL exit 8/9, out-of-range QSOs, /M calls signed with the base certificate,
// archives' last queued QSOs. TQSL and tqsl-crq are stand-in shell scripts; nothing talks to LoTW.
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseAdif } from '../src/adif.ts';
import { parseStations, type Config } from '../src/config.ts';
import { certificateFor, mobileGroups, sync, upload } from '../src/sync.ts';

const YAML_TEXT = `callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    upload: true
    tqsl_location: Home
  - id: car
    kind: mobile
    callsign: N0CALL/M
    grid: DM79
    dxcc: 291
    upload: true
    tqsl_location: Car
`;

function setup(text = YAML_TEXT, certs = 'N0CALL\tdxcc=291\tstatus=active\tqso_from=2020-01-01\tqso_to=\n') {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-sync-'));
  const tq = join(dir, 'tqsl');
  // the helper: `list` prints the certificates; `sign in out location call` keeps what it was given and signs
  const helper = join(dir, 'fake-crq');
  writeFileSync(helper, '#!/bin/sh\nif [ "$1" = sign ]; then\n  cp "$2" "$TQSLDIR/last.adi"; cp "$TQSLDIR/station_data" "$TQSLDIR/last.xml"; echo "$@" > "$TQSLDIR/args"\n  [ -n "$TQSL_KEY_PASSWORD" ] && { cat "$TQSLDIR/contacts" 2>/dev/null || echo "<Rec_Type:8>tCONTACT"; } > "$3"; echo signed=1 skipped=0\n  exit $(cat "$TQSLDIR/code" 2>/dev/null || echo 0)\nfi\ncat "$TQSLDIR/certs"\n');
  chmodSync(helper, 0o755);
  const stations = parseStations(text);
  const cfg = {
    stations, dataDir: dir, tqslDir: tq, stationsPath: join(dir, 'stations.yaml'),
    tqsl: { keyPassword: 'secret', helper },
    lotw: { username: 'u', password: 'p', baseUrl: 'https://lotw.invalid' },
  } as unknown as Config;
  const log = new Log(':memory:', stations);
  const w = (f: string, v: string) => { writeFileSync(join(tq, f), v); };
  // LoTW stand-in: uploads are accepted (and kept), report pulls are empty
  const posted: string[] = [];
  const lotw = (async (url: string | URL) => {
    if (String(url).endsWith('/lotw/upload')) { posted.push(String(url)); return new Response('<html><!-- .UPL. accepted --><!-- .UPLMESSAGE. 1 QSO processed --></html>'); }
    return new Response('<APP_LoTW_NUMREC:1>0\n<eoh>\n');
  }) as unknown as typeof fetch;
  mkdirSync(tq, { recursive: true });
  w('certs', certs);
  return { dir, tq, cfg, log, w, lotw, posted, read: (f: string) => readFileSync(join(tq, f), 'utf8'), done: () => rmSync(dir, { recursive: true, force: true }) };
}

const rec = (o: Record<string, string>) => ({ CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...o });

test('L8: mobile groups take CQ zone from the state, ITU from the grid; a US QSO without a state waits', () => {
  const t = setup();
  try {
    const car = t.cfg.stations.find((s) => s.id === 'car')!;
    t.log.addQso(rec({ STATION_CALLSIGN: 'N0CALL/M', MY_GRIDSQUARE: 'DM79', MY_STATE: 'CO', MY_CNTY: 'CO,Example' }), 'test');
    t.log.addQso(rec({ STATION_CALLSIGN: 'N0CALL/M', MY_GRIDSQUARE: 'EM48', CALL: 'K2ZZZ' }), 'test');
    t.log.addQso(rec({ STATION_CALLSIGN: 'N0CALL/M', MY_GRIDSQUARE: 'FN42', MY_CNTY: 'MA,Example', CALL: 'K3ZZZ' }), 'test');
    const groups = mobileGroups(t.log, car, t.log.qsos({ station: 'car' }));
    const by = Object.fromEntries(groups.map((g) => [g.loc.grid, g.loc]));
    assert.deepEqual([by.DM79!.cqZone, by.DM79!.ituZone], [4, 7]);
    assert.deepEqual([by.FN42!.state, by.FN42!.cqZone, by.FN42!.ituZone], ['MA', 5, 8], 'the state from MY_CNTY');
    assert.equal(by.EM48, undefined);
    assert.match(t.log.events(5).map((e) => e.summary).join('\n'), /car: 1 mobile QSOs have no MY_STATE/);
  } finally { t.done(); }
});

const contact = (call: string, time: string) => `<Rec_Type:8>tCONTACT\n<CALL:${call.length}>${call}\n<BAND:3>20M\n<MODE:2>CW\n<QSO_DATE:10>2025-03-01\n<QSO_TIME:9>${time}Z\n<eor>\n`;

test('L9: TQSL exit 9 marks only what was signed, exit 8 nothing; 72 hours of LoTW silence queues again, still as sent', async () => {
  const t = setup();
  try {
    const a = t.log.addQso(rec({}), 'test')!, b = t.log.addQso(rec({ CALL: 'K2ZZZ', TIME_ON: '1600' }), 'test')!;
    t.w('code', '8');
    const [none] = await upload(t.cfg, t.log, { fetchImpl: t.lotw });
    assert.deepEqual([none!.ok, none!.sent, t.posted.length], [false, false, 0]);
    assert.deepEqual([a.id, b.id].map((id) => t.log.qso(id)!.lotw_status), ['new', 'new']);
    assert.equal(t.log.qso(a.id)!.lotw_attempted_at, null, 'nothing went out');
    t.w('code', '9'); // a file that does not say which: nothing is marked sent, all may have been
    await upload(t.cfg, t.log, { fetchImpl: t.lotw });
    assert.equal(t.log.qso(a.id)!.lotw_status, 'new');
    t.w('contacts', `<Rec_Type:5>tCERT\n<eor>\n${contact('K1ZZZ', '15:00:00')}`);
    const [u] = await upload(t.cfg, t.log, { fetchImpl: t.lotw });
    assert.deepEqual([u!.ok, u!.sent, t.posted.length], [true, true, 2]);
    assert.deepEqual([a.id, b.id].map((id) => t.log.qso(id)!.lotw_status), ['uploaded', 'new']);
    assert.match(t.log.events(3).map((e) => e.summary).join('\n'), /1 stay queued/);
    // four days later LoTW still has not reported it
    t.log.db.prepare('UPDATE qsos SET lotw_uploaded_at = ? WHERE id = ?').run(new Date(Date.now() - 96 * 3600_000).toISOString(), a.id);
    const r = await sync(t.cfg, t.log, { upload: false, fetchImpl: t.lotw });
    assert.equal(r.stuck, 1);
    assert.equal(r.ok, false);
    assert.equal(t.log.qso(a.id)!.lotw_status, 'new');
    assert.ok(t.log.qso(a.id)!.lotw_uploaded_at, 'it is still one LoTW was sent');
    assert.equal(t.log.deleteQso(a.id).busted, true);
    assert.match(t.log.events(4).map((e) => e.summary).join('\n'), /not in LoTW after 72 hours; 1 queued for upload again/);
  } finally { t.done(); }
});

test('a busted call, or a record that does not add up, never goes out', async () => {
  const t = setup();
  try {
    const bad = t.log.addQso(rec({}), 'test')!, fine = t.log.addQso(rec({ CALL: 'K2ZZZ', TIME_ON: '1600' }), 'test')!;
    t.log.setLotw(bad.id, { status: 'uploaded', uploadedAt: new Date(Date.now() - 96 * 3600_000).toISOString() });
    t.log.markBusted(bad.id);
    const r = await sync(t.cfg, t.log, { upload: false, fetchImpl: t.lotw });
    assert.equal(r.stuck ?? 0, 0, 'LoTW not showing a busted call is not a QSO to send again');
    t.log.reassign();
    t.log.db.prepare("UPDATE qsos SET lotw_status = 'new' WHERE id = ?").run(bad.id); // however it got there
    const odd = t.log.addQso(rec({ CALL: 'CQ', TIME_ON: '1700' }), 'test')!;
    assert.equal(t.log.qso(odd.id)!.lotw_status, 'not_for_upload');
    t.log.db.prepare("UPDATE qsos SET lotw_status = 'new' WHERE id = ?").run(odd.id);
    const [u] = await upload(t.cfg, t.log, { fetchImpl: t.lotw });
    assert.equal(u!.count, 1);
    assert.deepEqual(parseAdif(t.read('last.adi')).records.map((x) => x.CALL), ['K2ZZZ']);
    assert.equal(t.log.qso(fine.id)!.lotw_status, 'uploaded');
    assert.match(t.log.events(5).map((e) => e.summary).join('\n'), /CQ is not a callsign/);
  } finally { t.done(); }
});

test('no answer from LoTW: the QSO counts as sent from then on', async () => {
  const t = setup();
  try {
    const a = t.log.addQso(rec({}), 'test')!;
    await upload(t.cfg, t.log, { fetchImpl: (async () => { throw new TypeError('fetch failed'); }) as unknown as typeof fetch });
    const row = t.log.qso(a.id)!;
    assert.equal(row.lotw_status, 'new', 'it goes again');
    assert.ok(row.lotw_attempted_at);
    const e = t.log.editQso(a.id, { call: 'K9ZZZ' });
    assert.equal(e.busted, a.id, 'a correction keeps what LoTW may have');
  } finally { t.done(); }
});

test('L10: QSOs on a station but dated outside it are counted in an event, not dropped silently', async () => {
  const t = setup();
  try {
    t.log.addQso(rec({}), 'test');
    const early = t.log.addQso(rec({ CALL: 'K2ZZZ', QSO_DATE: '20230101' }), 'test')!; // one profile at this grid: it lands on home
    assert.equal(early.station, 'home');
    const out = await upload(t.cfg, t.log, { dryRun: true });
    assert.equal(out[0]!.count, 1);
    assert.match(t.log.events(5).map((e) => e.summary).join('\n'), /home: 1 QSOs are assigned here but dated outside 2024-01-01 to open and stay queued/);
  } finally { t.done(); }
});

test('L11: a /M profile without its own certificate signs with the base call, and LoTW sees the base call', async () => {
  const t = setup();
  try {
    t.log.addQso(rec({ STATION_CALLSIGN: 'N0CALL/M', MY_GRIDSQUARE: 'DM79', MY_STATE: 'CO' }), 'test');
    const out = await upload(t.cfg, t.log, { fetchImpl: t.lotw });
    assert.equal(out.find((u) => u.station === 'car')!.ok, true);
    assert.match(t.read('args'), / Car DM79 CO N0CALL$/m);
    assert.equal(parseAdif(t.read('last.adi')).records[0]!.STATION_CALLSIGN, 'N0CALL');
    assert.match(t.read('last.xml'), /name="Car DM79 CO">\n\s+<CALL>N0CALL<\/CALL>/);
    // an exact certificate is preferred when one exists
    const certs = [{ call: 'N0CALL', dxcc: 291, status: 'active' }, { call: 'N0CALL/M', dxcc: 291, status: 'active' }];
    assert.equal(certificateFor(certs, 'N0CALL/M')!.call, 'N0CALL/M');
    assert.equal(certificateFor(certs.slice(0, 1), 'N0CALL/P')!.call, 'N0CALL');
    assert.equal(certificateFor(certs.slice(0, 1), 'VE3/N0CALL'), undefined);
  } finally { t.done(); }
});

test('L5: an archived profile still uploads the QSOs it had queued, under its old TQSL location', async () => {
  const t = setup(YAML_TEXT.replace('    upload: true\n    tqsl_location: Home', '    to: 2025-03-15\n    archive: true\n    tqsl_location: Home'));
  try {
    // queued before the archive (reassign keeps it 'new' because it is dated before `to`)
    const id = t.log.db.prepare(`INSERT INTO qsos (station, call, band, mode, mode_group, ts, source, lotw_status, fields, created_at, updated_at)
      VALUES ('home', 'K1ZZZ', '20M', 'CW', 'CW', '2025-03-01T15:00:00Z', 'test', 'new', ?, '', '')`).run(JSON.stringify(rec({}))).lastInsertRowid;
    t.log.reassign();
    assert.equal(t.log.qso(Number(id))!.lotw_status, 'new');
    const out = await upload(t.cfg, t.log, { fetchImpl: t.lotw });
    assert.equal(out[0]!.ok, true);
    assert.match(t.read('args'), / Home N0CALL$/m);
    assert.equal(t.log.qso(Number(id))!.lotw_status, 'uploaded');
  } finally { t.done(); }
});

test('upload: LoTW rejecting the file, or an unreadable answer, is not ok and leaves the QSOs queued', async () => {
  const t = setup();
  try {
    const a = t.log.addQso(rec({}), 'test')!;
    const rejected = (async () => new Response('<!-- .UPL. rejected --><!-- .UPLMESSAGE. bad signature -->')) as unknown as typeof fetch;
    const [u] = await upload(t.cfg, t.log, { fetchImpl: rejected });
    assert.deepEqual([u!.ok, u!.sent], [false, false]);
    assert.equal(t.log.qso(a.id)!.lotw_status, 'new');
    const odd = (async () => new Response('<html>maintenance</html>')) as unknown as typeof fetch;
    const [v] = await upload(t.cfg, t.log, { fetchImpl: odd });
    assert.equal(v!.ok, false);
    // an answer that says neither way: what it had waits (test/locks-round3.test.ts), so the next case gets a clean slate
    t.log.db.exec("DELETE FROM state WHERE k = 'lotw.unanswered'");
    const down = (async () => { throw new TypeError('fetch failed'); }) as unknown as typeof fetch;
    const [w] = await upload(t.cfg, t.log, { fetchImpl: down });
    assert.equal(w!.ok, false);
    assert.equal(t.log.qso(a.id)!.lotw_status, 'new');
  } finally { t.done(); }
});

test('a contact edited while its upload is running: what LoTW got stays as a busted copy, the corrected one is queued', async () => {
  const t = setup();
  try {
    const a = t.log.addQso(rec({}), 'test')!, b = t.log.addQso(rec({ CALL: 'K2ZZZ', TIME_ON: '1600' }), 'test')!;
    const slow = (async (u: string | URL) => { t.log.editQso(a.id, { call: 'K9ZZZ' }); return t.lotw(u); }) as unknown as typeof fetch;
    await upload(t.cfg, t.log, { fetchImpl: slow });
    const old = t.log.qso(a.id)!;
    assert.deepEqual([old.call, old.lotw_status, JSON.parse(old.fields).APP_W1GIV_BUSTED], ['K1ZZZ', 'uploaded', 'Y']);
    assert.equal(t.log.qsos({ call: 'K9ZZZ' })[0]!.lotw_status, 'new');
    assert.equal(t.log.qso(b.id)!.lotw_status, 'uploaded');
  } finally { t.done(); }
});

test('a contact edited while it is being signed: nothing goes out until the next try', async () => {
  const t = setup();
  try {
    const a = t.log.addQso(rec({}), 'test')!;
    const p = upload(t.cfg, t.log, { fetchImpl: t.lotw });
    for (let i = 0; i < 500 && !t.log.events(1).length; i++) { try { t.read('last.adi'); break; } catch { await new Promise((r) => setTimeout(r, 1)); } }
    t.log.editQso(a.id, { call: 'K9ZZZ' });
    const [u] = await p;
    assert.equal(t.posted.length, 0);
    assert.equal(u!.sent, false);
    assert.deepEqual([t.log.qso(a.id)!.call, t.log.qso(a.id)!.lotw_attempted_at], ['K9ZZZ', null]);
  } finally { t.done(); }
});
