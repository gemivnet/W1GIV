// Contract test support for the radio pages (tests/rigs_contract.rs). Invented gear and calls only.
//
//   tsx rigs-serve.ts <dir> seed    make an invented log with radios, antennas, a memory library and virtual banks
//   tsx rigs-serve.ts <dir> serve   serve the log in <dir> with the TypeScript server on 127.0.0.1 (nothing started:
//                                   no rig is ever connected to), writing every request line to <dir>/requests.log
//
// Both print one JSON line {port, db} when done.

import { appendFileSync, mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const dir = resolve(process.argv[2] ?? '');
const mode = process.argv[3];
if (!process.argv[2] || (mode !== 'seed' && mode !== 'serve')) throw new Error('usage: rigs-serve.ts <dir> seed|serve');
mkdirSync(dir, { recursive: true });
for (const k of Object.keys(process.env)) if (k !== 'W1GIV_HOME_LATLON' && /^(QRZ_|LOTW_|TQSL|P12_|KUMA_|W1GIV_|SATS_|CLUBLOG_|HAMQTH_|WRL_|RIGS_)/.test(k)) delete process.env[k];
Object.assign(process.env, {
  W1GIV_POTA: '0', W1GIV_DXCLUSTER: 'off', W1GIV_CTY_URL: 'off', W1GIV_CALLOOK: 'off', W1GIV_WSJTX_PORT: 'off',
  W1GIV_DATA: dir, W1GIV_STATIONS: join(root, 'test/fixtures/stations.yaml'), TQSLDIR: join(dir, 'tqsl'), TZ: 'America/Denver',
});

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);

if (mode === 'serve') {
  const server = createApp(cfg, log);
  server.prependListener('request', (req: { method?: string; url?: string }) => appendFileSync(join(dir, 'requests.log'), `${req.method} ${req.url}\n`));
  server.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port, db: cfg.dbPath })));
} else {
  const rigs = await import(join(root, 'src/features/rigs/index.ts'));
  const vb = await import(join(root, 'src/features/rigs/vbanks.ts'));
  const { importAdifText } = await import(join(root, 'src/importer.ts'));
  const { writeAdif } = await import(join(root, 'src/adif.ts'));

  importAdifText(log, writeAdif([
    ['K1ABC', 'Example 7100', '20250510'], ['K1ABD', 'EXAMPLE 7100', '20250610'], ['K1ABE', 'Mock HT', '20240101'],
    ['K1ABF', 'Acme Mock HT', '20250301'], ['K1ABG', '', '20250302'],
  ].map(([CALL, MY_RIG, QSO_DATE]) => ({ CALL: CALL!, QSO_DATE: QSO_DATE!, TIME_ON: '120000', BAND: '20M', MODE: 'SSB', FREQ: '14.250000', MY_GRIDSQUARE: 'DM79wa', STATION_CALLSIGN: 'N0CALL', ...(MY_RIG ? { MY_RIG } : {}) }))), 'import:rigs.adi');

  rigs.saveAntenna(log, { name: 'Example Vertical', type: 'vertical', bands: ['40m', '20m'] });
  rigs.saveAntenna(log, { name: 'Attic Dipole', type: 'dipole', bands: '10m, 6m', status: 'stored', notes: 'invented' });
  rigs.saveRig(log, {
    name: 'Base', maker: 'Example', model: 'Example 7100', modes: ['SSB', 'CW', 'FM', 'AM'], maxPower: 100, coverage: '0.03-199.999, 400-470',
    preset: { antennaId: 1, power: 50 }, active: true,
    profile: { banks: 'A-E', bankSize: 99, bankWord: 'memory group', nameLen: 16, tx: '1.8-30, 50-54, 144-148, 430-450', memModes: ['FM', 'NFM', 'AM', 'USB', 'LSB', 'CW', 'DV'], ctcss: true, dcs: true, settings: { power: ['High 100 W', 'Mid 50 W', 'Low 5 W'], note: [] }, powers: 'High 100 W, Mid 50 W, Low 5 W' },
  });
  rigs.saveRig(log, {
    name: 'Pocket', maker: 'Acme', model: 'Mock HT', channels: 200, coverage: '18-1000', modes: ['FM'],
    profile: { nameLen: 8, tx: '144-148, 420-450', memModes: ['FM', 'NFM', 'AM'], ctcss: true, dcs: false, tones: [67, 100, 123, 146.2], split: false, maxOffsetMhz: 8, powers: 'LOW <1 W, MID 2 W, HIGH 5 W', settings: { power: ['LOW', 'MID', 'HIGH'], 'scan list': ['1', '2'], '10': [], '2': [] } },
  });
  rigs.saveRig(log, { name: 'Wideband', model: 'Listener R', kind: 'receiver', channels: 900, profile: { numberFrom: 0, bankInLabel: false, banks: '0-8', bankSize: 100, nameLen: 0, ctcss: false, dcs: false } });
  rigs.saveRig(log, { name: 'Tiny', channels: 12, profile: { nameLen: 6 } });
  rigs.saveRig(log, { name: 'Plain Ünit', maxPower: 50 });

  const mems: Record<string, unknown>[] = [];
  for (let i = 0; i < 18; i++) mems.push({ name: `N0CALL Repeater ${i + 1}`, freq: 146.61 + i * 0.015, offset: -0.6, tone: [100, 123, 88.5, 67][i % 4], category: 'Repeaters', ...(i % 3 === 0 ? { lat: 39.5 + i / 20, lon: -105 + i / 30, site: 'Invented Hill' } : {}) });
  for (let i = 0; i < 8; i++) mems.push({ name: `Simplex ${i + 1}`, freq: 446.0 + i * 0.025, category: 'Simplex' });
  for (let i = 0; i < 6; i++) mems.push({ name: `Weather Radio ${i + 1}`, freq: 162.4 + i * 0.025, mode: 'NFM', duplex: 'off', category: 'Weather' });
  mems.push(
    { name: 'Airport Tower Example Field', freq: 118.3, mode: 'AM', category: 'Air' },
    { name: 'DCS Door', freq: 447.0, toneMode: 'DTCS', dtcs: 23, offset: -5, category: 'Repeaters' },
    { name: 'Cross Band', freq: 145.2, offset: 301_800_000, toneMode: 'Cross', crossMode: 'Tone->DTCS', tone: 100, dtcs: 'D431N', category: 'Repeaters' },
    { name: 'Odd Split', freq: 146.52, txFreq: 147.555, duplex: 'split', tone: 162.2, category: 'Odd' },
    { name: '=Formula, "quoted"', freq: 7.074, mode: 'USB', category: 'HF', notes: '+1, "two"\nthree' },
    { name: 'Sechzig Meter Ünïcode', freq: 5.3305, mode: 'USB', category: 'HF' },
    { name: 'Old DCS in notes', freq: 444.5, offset: 5, notes: 'CHIRP tone mode DTCS 432 NR', category: 'Repeaters' },
  );
  for (const m of mems) rigs.saveMemory(log, m);
  for (const [group, rig] of [['Repeaters', 1], ['Simplex', 1], ['Weather', 1], ['Air', 1], ['Repeaters', 2], ['Simplex', 2], ['Weather', 3], ['HF', 1]] as const) {
    try { rigs.planGroup(log, rig, group); } catch { /* a category a radio cannot hold */ }
  }
  rigs.assignSlot(log, 1, 4, 3, { name: 'ONE' });
  vb.seedVBanks(log, 1);
  vb.seedVBanks(log, 2);
  for (const [id, state] of [[2, 'txrx'], [4, 'rx'], [27, 'rx']] as const) rigs.setVerified(log, id, { state, rig: 1 });
  rigs.addSweep(log, 1, '! invented\n# MHZ S MA R 50\n14.0 0.4 10\n14.1 0.1 2\n14.2 0.3 -5\n', { name: 'v.s1p', taken: '2025-05-01T10:00:00Z' });
  rigs.addSweep(log, 2, '# HZ S RI R 50\n28000000 0.2 0.1\n28100000 0.05 0.02\n28200000 -0.3 0.4\n', { label: 'attic' });
  log.db.exec(`CREATE TABLE IF NOT EXISTS scanner_hits (id INTEGER PRIMARY KEY AUTOINCREMENT, rig INTEGER NOT NULL, freq_hz INTEGER NOT NULL, at TEXT NOT NULL, seconds REAL NOT NULL, peak_db REAL)`);
  for (const [f, at, db] of [[146_610_000, '2025-06-01T00:00:00.000Z', -40.5], [146_610_000, '2025-06-03T00:00:00.000Z', null], [162_400_000, '2025-06-02T00:00:00.000Z', 12]] as const) {
    const cols = (log.db.prepare('PRAGMA table_info(scanner_hits)').all() as { name: string; notnull: number; dflt_value: unknown; pk: number }[]);
    const values: Record<string, unknown> = { rig: 1, freq_hz: f, at, seconds: 4.5, peak_db: db, name: 'x', mode: 'FM', group_name: 'x', grp: 'x' };
    const use = cols.filter((c) => !c.pk && (c.name in values || (c.notnull && c.dflt_value === null)));
    log.db.prepare(`INSERT INTO scanner_hits (${use.map((c) => c.name).join(',')}) VALUES (${use.map(() => '?').join(',')})`).run(...use.map((c) => (c.name in values ? values[c.name] : 0)) as never[]);
  }
  markSchema(log.db);
  log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
  log.close();
  console.log(JSON.stringify({ port: 0, db: cfg.dbPath }));
  process.exit(0);
}
