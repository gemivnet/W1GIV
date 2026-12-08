// Station profiles from the UI: the YAML round trip, portable outings, mobile positions and LoTW grouping.
// Invented calls, grids and places only.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { createProfile, deleteProfile, positionOf, setPosition, updateProfile } from '../src/features/profiles.ts';
import { assignStation, liveStation, stationDefaults } from '../src/stations.ts';
import { mobileGroups } from '../src/sync.ts';
import { stationDataXml } from '../src/lotw/tqsl.ts';

const YAML_TEXT = `# Invented test stations.
callsign: N0CALL

stations:
  - id: home
    name: Home
    grid: EN52wa   # the shack
    from: 2024-01-01
    dxcc: 291
    state: IL
    upload: true
    tqsl_location: Home EN52wa
`;

function setup() {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-prof-'));
  const path = join(dir, 'stations.yaml');
  writeFileSync(path, YAML_TEXT);
  const stations = parseStations(YAML_TEXT);
  const cfg = { stations, stationsPath: path, dataDir: dir } as unknown as Config;
  const log = new Log(':memory:', stations);
  applySchemas(log);
  return { dir, path, cfg, log, done: () => rmSync(dir, { recursive: true, force: true }) };
}
const rec = (date: string, grid?: string, call = 'N0CALL') => ({ CALL: 'K1ZZZ', QSO_DATE: date, TIME_ON: '1200', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: call, ...(grid ? { MY_GRIDSQUARE: grid } : {}) });

test('profiles: create keeps comments, fills zones and a TQSL location, reloads in place', () => {
  const t = setup();
  try {
    const fd = createProfile(t.cfg, t.log, { kind: 'portable', name: 'Field Day', grid: 'EN52xb', from: '2025-06-28', to: '2025-06-29', state: 'IL' });
    assert.equal(fd.id, 'field-day');
    assert.equal(fd.kind, 'portable');
    assert.equal(fd.cqZone, 4);
    assert.equal(fd.ituZone, 8);
    assert.equal(fd.tqslLocation, 'N0CALL EN52xb 2025-06-28');
    assert.equal(t.cfg.stations.length, 2, 'the shared array now has both');
    const text = readFileSync(t.path, 'utf8');
    assert.match(text, /# the shack/);
    assert.match(text, /kind: portable/);
    assert.doesNotMatch(text, /callsign: N0CALL\n\s+grid/, 'the default call is not repeated');
    assert.equal(readFileSync(`${t.path}.prev`, 'utf8'), YAML_TEXT);
    // a second one with the same name gets its own id
    assert.equal(createProfile(t.cfg, t.log, { kind: 'portable', name: 'Field Day', grid: 'EN52xb', from: '2026-06-27' }).id, 'field-day-2');
    assert.throws(() => createProfile(t.cfg, t.log, { name: 'x', grid: 'ZZ99' }), /locator/);
    assert.throws(() => createProfile(t.cfg, t.log, { name: 'x', grid: 'EN52', from: '2025-02-01', to: '2025-01-01' }), /before/);
  } finally { t.done(); }
});

test('profiles: edit, archive, delete only when empty; the log is re-sorted', () => {
  const t = setup();
  try {
    const p = createProfile(t.cfg, t.log, { kind: 'portable', name: 'Park', grid: 'EN43aa', from: '2025-05-01', to: '2025-05-01' });
    // a QSO from the park logged before the profile existed matched nothing; after the edit it lands there
    t.log.addQso(rec('20250501', 'EN43aa'), 'test');
    assert.equal(t.log.countQsos({ station: p.id }), 1);
    assert.throws(() => deleteProfile(t.cfg, t.log, p.id), /archive it instead/);
    const a = updateProfile(t.cfg, t.log, p.id, { archive: true });
    assert.equal(a.archive, true);
    assert.equal(a.upload, false);
    const e = createProfile(t.cfg, t.log, { name: 'Empty', grid: 'EM10' });
    assert.deepEqual(deleteProfile(t.cfg, t.log, e.id), { deleted: e.id });
    assert.equal(t.cfg.stations.some((s) => s.id === e.id), false);
  } finally { t.done(); }
});

test('assignment: an outing in the home square wins on its dates, and goes live on them', () => {
  const stations = parseStations(`${YAML_TEXT}  - id: fd
    kind: portable
    name: Field Day
    grid: EN52xb
    from: 2025-06-28
    to: 2025-06-29
`);
  assert.equal(assignStation(rec('20250628', 'EN52'), stations), 'fd');
  assert.equal(assignStation(rec('20250701', 'EN52'), stations), 'home');
  assert.equal(assignStation(rec('20250628'), stations), 'fd', 'no grid: the dated outing');
  assert.equal(liveStation(stations, '2025-06-28')?.id, 'fd');
  assert.equal(liveStation(stations, '2025-07-01')?.id, 'home');
});

test('mobile: any grid on its dates, position stamps QSOs, LoTW locations per grid', () => {
  const t = setup();
  try {
    const m = createProfile(t.cfg, t.log, { kind: 'mobile', name: 'Car', callsign: 'N0CALL/M', grid: 'EN52' });
    assert.equal(m.tqslLocation, 'N0CALL/M mobile');
    assert.equal(stationDefaults(m).MY_GRIDSQUARE, undefined, 'a mobile profile does not stamp its own grid');
    assert.equal(assignStation(rec('20250801', 'EM48', 'N0CALL/M'), t.cfg.stations), m.id);
    assert.equal(positionOf(t.log, m).grid, 'EN52');
    setPosition(t.cfg, t.log, m.id, { grid: 'em48sp', state: 'mo', county: 'Example', source: 'gps' });
    assert.deepEqual({ ...positionOf(t.log, m), at: undefined }, { grid: 'EM48sp', state: 'MO', county: 'Example', at: undefined, source: 'gps' });
    assert.throws(() => setPosition(t.cfg, t.log, 'home', { grid: 'EN52' }), /only a mobile/);
    for (const [i, [g, st]] of ([['EM48', 'MO'], ['EM48', 'MO'], ['EM58', 'IL'], ['', '']] as const).entries()) {
      t.log.addQso({ ...rec('20250801', g || undefined, 'N0CALL/M'), CALL: `K${i}ZZZ`, TIME_ON: `1${i}00`, ...(st ? { MY_STATE: st } : {}) }, 'test');
    }
    const rows = t.log.qsos({ station: m.id });
    const groups = mobileGroups(t.log, m, rows);
    assert.deepEqual(groups.map((g) => [g.loc.tqslLocation, g.rows.length]).sort(), [['N0CALL/M mobile EM48 MO', 2], ['N0CALL/M mobile EM58 IL', 1]]);
    assert.equal(groups.find((g) => g.loc.grid === 'EM48')!.loc.cqZone, 4);
    // the mobile profile itself never becomes a TQSL location; its per-grid ones do
    assert.doesNotMatch(stationDataXml([...t.cfg.stations.filter((s) => s.kind !== 'mobile'), groups[0]!.loc]), /name="N0CALL\/M mobile"/);
  } finally { t.done(); }
});

test('profiles: zones follow a move unless typed by hand ("" re-derives)', () => {
  const t = setup();
  try {
    const p = createProfile(t.cfg, t.log, { kind: 'portable', name: 'Trip', grid: 'FN44pr', from: '2026-07-01', state: 'CT' });
    assert.deepEqual([p.cqZone, p.ituZone], [5, 8]);
    // the form sends the stored zones back; a move re-derives them
    const moved = updateProfile(t.cfg, t.log, p.id, { grid: 'DM79lr', state: 'CO', cqZone: 5, ituZone: 8 });
    assert.deepEqual([moved.cqZone, moved.ituZone], [4, 7]);
    // a typed zone stays through a move
    const typed = updateProfile(t.cfg, t.log, p.id, { cqZone: 3 });
    assert.equal(typed.cqZone, 3);
    assert.equal(updateProfile(t.cfg, t.log, p.id, { grid: 'EN52wa', state: 'IL', cqZone: 3 }).cqZone, 3);
    assert.equal(updateProfile(t.cfg, t.log, p.id, { cqZone: '' }).cqZone, 4);
  } finally { t.done(); }
});
