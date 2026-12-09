// Station assignment, reassign and profile saving: the audit's history, archive, time-zone and validation cases.
// Invented calls, grids and places only.
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { createProfile, updateProfile } from '../src/features/profiles.ts';
import { assignStation, baseCall, liveStation, localDay } from '../src/stations.ts';

const BASE = `callsign: N0CALL
stations:
  - id: home
    grid: EN52wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    county: Lake
    upload: true
    tqsl_location: Home
  - id: old
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    state: MA
    archive: true
`;
const MOBILE = `  - id: car
    kind: mobile
    callsign: N0CALL/M
    grid: EN52
    dxcc: 291
    upload: true
    tqsl_location: Car
`;
const rec = (o: Record<string, string>) => ({ CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', ...o });

function setup(text = BASE) {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-fix-'));
  const path = join(dir, 'stations.yaml');
  writeFileSync(path, text);
  const stations = parseStations(text);
  const cfg = { stations, stationsPath: path, dataDir: dir } as unknown as Config;
  const log = new Log(':memory:', stations);
  applySchemas(log);
  return { dir, path, cfg, log, done: () => rmSync(dir, { recursive: true, force: true }) };
}

test('L1: an undated mobile profile never takes the no-grid date fallback', () => {
  const st = parseStations(BASE + MOBILE);
  assert.equal(assignStation(rec({ QSO_DATE: '20200101', STATION_CALLSIGN: '' }), st), 'old');
  assert.equal(assignStation(rec({ QSO_DATE: '20250101', STATION_CALLSIGN: '' }), st), 'home');
});

test('L1: a fixed profile wins over an undated outing in its square; portable needs from', () => {
  // An undated outing written by hand (older files): the home square still belongs to home.
  const st = parseStations(BASE).concat([{ ...parseStations(BASE)[0]!, id: 'park', kind: 'portable', grid: 'EN52aa', from: undefined, tqslLocation: undefined }]);
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52' }), st), 'home');
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52zz' }), st), 'home');
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52aa' }), st), 'park', 'its exact grid is still its own');
  // a dated outing in the square wins on its dates
  const fd = parseStations(`${BASE}  - id: fd\n    kind: portable\n    grid: EN52aa\n    from: 2025-06-28\n    to: 2025-06-29\n`);
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52', QSO_DATE: '20250628' }), fd), 'fd');
  assert.throws(() => parseStations(`${BASE}  - id: park\n    kind: portable\n    grid: EN52aa\n`), /portable and needs from/);
  const t = setup();
  try {
    assert.throws(() => createProfile(t.cfg, t.log, { kind: 'portable', name: 'Park', grid: 'EN52aa' }), /needs its first day/);
  } finally { t.done(); }
});

test('L1: reassign never moves a QSO already in LoTW to another station, and says how many it held', () => {
  const t = setup();
  try {
    const a = t.log.addQso(rec({ MY_GRIDSQUARE: 'EN52wa', QSO_DATE: '20250301' }), 'lotw', { lotwStatus: 'in_lotw' })!;
    const b = t.log.addQso(rec({ MY_GRIDSQUARE: 'EN52wa', QSO_DATE: '20250302', CALL: 'K2ZZZ' }), 'logger')!;
    assert.equal(a.station, 'home');
    // a new profile at the same exact grid, dated over those days
    createProfile(t.cfg, t.log, { kind: 'portable', name: 'Trip', grid: 'EN52wa', from: '2025-03-01', to: '2025-03-05', upload: false, tqslLocation: 'Trip' });
    assert.equal(t.log.qso(a.id)!.station, 'home', 'the LoTW copy stays where it was sent from');
    assert.equal(t.log.qso(b.id)!.station, 'trip', 'an unsent QSO follows the profiles');
    assert.equal(t.log.lastReassign.held, 1);
    assert.match(t.log.events(5).find((e) => e.kind === 'reassign')!.summary, /^1 QSOs already sent to LoTW stay/);
  } finally { t.done(); }
});

test('L2b: a base-call record lands on a /M or /P profile, an exact call still first', () => {
  const st = parseStations(`${BASE}${MOBILE}  - id: fdp\n    kind: portable\n    callsign: N0CALL/P\n    grid: EM10aa\n    from: 2025-06-28\n    to: 2025-06-29\n`);
  assert.equal(baseCall('n0call/m'), 'N0CALL');
  assert.equal(baseCall('VE3/N0CALL'), 'VE3/N0CALL');
  assert.equal(baseCall('N0CALL/MM'), 'N0CALL/MM');
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EM48' }), st), 'car', 'WSJT-X stamps N0CALL while mobile');
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EM10aa', QSO_DATE: '20250628' }), st), 'fdp');
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52wa' }), st), 'home', 'the exact call wins where it fits');
  assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EM48', STATION_CALLSIGN: 'N0CALL/M' }), st), 'car');
});

test('L5: reassign keeps defaults of sent QSOs; archiving holds only QSOs after the profile\'s to', () => {
  const t = setup();
  try {
    const sent = t.log.addQso(rec({ QSO_DATE: '20250301', MY_GRIDSQUARE: 'EN52wa' }), 'lotw', { lotwStatus: 'in_lotw' })!;
    const early = t.log.addQso(rec({ QSO_DATE: '20250301', MY_GRIDSQUARE: 'EN52wa', CALL: 'K2ZZZ' }), 'logger')!;
    const late = t.log.addQso(rec({ QSO_DATE: '20250401', MY_GRIDSQUARE: 'EN52wa', CALL: 'K3ZZZ' }), 'logger')!;
    const before = t.log.qso(sent.id)!.defaults;
    assert.match(before, /Lake/);
    updateProfile(t.cfg, t.log, 'home', { county: 'Oakvale' });
    assert.equal(t.log.qso(sent.id)!.defaults, before, 'what went to LoTW keeps the county it went with');
    assert.match(t.log.qso(early.id)!.defaults, /Oakvale/, 'an unsent QSO takes the edit');
    // moved house: the profile ends on 2025-03-15 and is archived
    updateProfile(t.cfg, t.log, 'home', { to: '2025-03-15', archive: true });
    assert.equal(t.log.qso(early.id)!.lotw_status, 'new', 'an unsent QSO from before the move keeps its queue');
    assert.equal(t.log.qso(late.id)!.lotw_status, 'not_for_upload');
  } finally { t.done(); }
});

test('L7: profile dates are local days in TZ, for assignment and the live station', () => {
  const tz = process.env.TZ;
  process.env.TZ = 'America/Chicago';
  try {
    const st = parseStations(`${BASE}  - id: fd\n    kind: portable\n    grid: EN52aa\n    from: 2026-06-27\n    to: 2026-06-28\n`);
    // Sunday 19:30 CDT is Monday 00:30 UTC: still Field Day
    assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52', QSO_DATE: '20260629', TIME_ON: '0030' }), st), 'fd');
    assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52', QSO_DATE: '20260629', TIME_ON: '0600' }), st), 'home');
    // Friday 19:00 CDT is Saturday 00:00 UTC: not Field Day yet
    assert.equal(assignStation(rec({ MY_GRIDSQUARE: 'EN52', QSO_DATE: '20260627', TIME_ON: '0000' }), st), 'home');
    assert.equal(localDay('2026-06-29T00:30:00Z'), '2026-06-28');
    assert.equal(liveStation(st, localDay(new Date('2026-06-29T00:30:00Z')))?.id, 'fd');
    assert.equal(liveStation(st, localDay(new Date('2026-06-29T06:00:00Z')))?.id, 'home');
  } finally {
    if (tz === undefined) delete process.env.TZ; else process.env.TZ = tz;
  }
});

test('L16: OPERATOR is never the station callsign', () => {
  const st = parseStations(BASE);
  assert.equal(assignStation({ ...rec({ MY_GRIDSQUARE: 'EN52wa' }), STATION_CALLSIGN: undefined as never, OPERATOR: 'K9GST' }, st), 'home');
});

test('L17: yes/no booleans, uppercase state, one TQSL location per profile', () => {
  const [a] = parseStations('callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: yes\n    state: ma\n');
  assert.equal(a!.upload, true);
  assert.equal(a!.state, 'MA');
  assert.equal(parseStations('callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: "no"\n')[0]!.upload, false);
  assert.equal(parseStations('callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: "True"\n    archive: yes\n')[0]!.archive, true);
  assert.throws(() => parseStations('callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    upload: sure\n'), /yes\/no or true\/false/);
  assert.throws(() => parseStations('callsign: N0CALL\nstations:\n  - id: a\n    grid: FN42\n    tqsl_location: X\n  - id: b\n    grid: FN43\n    tqsl_location: X\n'),
    /stations\[1\]\.tqsl_location "X" is already used by a/);
});

test('L18: SSB and USB from two loggers are one QSO; a conflicting value keeps the first', () => {
  const log = new Log(':memory:', parseStations(BASE));
  const a = log.addQso(rec({ MODE: 'SSB', SUBMODE: 'USB', MY_GRIDSQUARE: 'EN52wa', RST_RCVD: '59' }), 'one')!;
  const b = log.addQso(rec({ MODE: 'USB', TIME_ON: '1510', MY_GRIDSQUARE: 'EN52wa', RST_RCVD: '57', NAME: 'Pat' }), 'two')!;
  assert.equal(b.id, a.id);
  const f = JSON.parse(log.qso(a.id)!.fields) as Record<string, string>;
  assert.equal(f.RST_RCVD, '59');
  assert.equal(f.NAME, 'Pat');
  assert.deepEqual(Log.sourcesOf(log.qso(a.id)!), ['one', 'two']);
});

test('L19: a failed re-sort puts the previous stations.yaml and profiles back; tmp names are unique', () => {
  const t = setup();
  try {
    const orig = t.log.reassign.bind(t.log);
    t.log.reassign = () => { throw new Error('disk full'); };
    assert.throws(() => createProfile(t.cfg, t.log, { name: 'Shack 2', grid: 'EM10' }), /profiles not saved: .*disk full/);
    assert.equal(readFileSync(t.path, 'utf8'), BASE);
    assert.deepEqual(t.cfg.stations.map((s) => s.id), ['home', 'old']);
    assert.deepEqual(readdirSync(t.dir).filter((f) => f.endsWith('.tmp') || f.endsWith('.restore')), []);
    t.log.reassign = orig;
    assert.equal(createProfile(t.cfg, t.log, { name: 'Shack 2', grid: 'EM10' }).id, 'shack-2');
  } finally { t.done(); }
});

test('a mobile profile does not stamp its typed zones on QSOs (they come from the position)', async () => {
  const { stationDefaults } = await import('../src/stations.ts');
  const out = stationDefaults({ id: 'm', kind: 'mobile', callsign: 'N0CALL', dxcc: 291, grid: 'EN52', cqZone: 4, ituZone: 8 } as never);
  assert.equal(out.MY_ITU_ZONE, undefined);
  assert.equal(out.MY_CQ_ZONE, undefined);
  const home = stationDefaults({ id: 'h', kind: 'fixed', callsign: 'N0CALL', dxcc: 291, grid: 'EN52wa', cqZone: 4, ituZone: 8 } as never);
  assert.equal(home.MY_ITU_ZONE, '8');
});
