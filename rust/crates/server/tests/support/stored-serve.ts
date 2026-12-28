// Contract test support for stored JSON (tests/stored_text.rs). Invented calls and places only.
//
//   tsx stored-serve.ts <dir> seed    make an invented log whose stored JSON holds half of a cut emoji
//   tsx stored-serve.ts <dir> serve   serve the log in <dir> with the TypeScript server on 127.0.0.1 (nothing started),
//                                     writing every request line to <dir>/requests.log
//
// W1GIV_STATIONS names the station profiles; W1GIV_FAKE_NOW, when set, is the clock (the test gives both servers the same one). Both print one JSON line {port, db} when done.

import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const dir = resolve(process.argv[2] ?? '');
const mode = process.argv[3];
if (!process.argv[2] || (mode !== 'seed' && mode !== 'serve')) throw new Error('usage: stored-serve.ts <dir> seed|serve');
mkdirSync(dir, { recursive: true });
for (const k of Object.keys(process.env)) if (k !== 'W1GIV_STATIONS' && k !== 'W1GIV_FAKE_NOW' && /^(QRZ_|LOTW_|TQSL|P12_|KUMA_|W1GIV_|SATS_|CLUBLOG_|HAMQTH_|WRL_|RIGS_)/.test(k)) delete process.env[k];
Object.assign(process.env, {
  W1GIV_POTA: '0', W1GIV_DXCLUSTER: 'off', W1GIV_CTY_URL: 'off', W1GIV_CALLOOK: 'off', W1GIV_WSJTX_PORT: 'off',
  W1GIV_DATA: dir, TQSLDIR: join(dir, 'tqsl'), TZ: 'America/Denver',
});

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));

const { applyStoredSettings, registerStore, SettingsStore } = await import(join(root, 'src/settings.ts'));
if (mode === 'serve') applyStoredSettings(registerStore(new SettingsStore(dir)));
const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);

if (mode === 'serve') {
  const server = createApp(cfg, log);
  server.prependListener('request', (req: { method?: string; url?: string }) => appendFileSync(join(dir, 'requests.log'), `${req.method} ${req.url}\n`));
  server.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port, db: cfg.dbPath })));
} else {
  const { importAdifText } = await import(join(root, 'src/importer.ts'));
  const { writeAdif } = await import(join(root, 'src/adif.ts'));
  const club = await import(join(root, 'src/clublog/record.ts'));
  const hq = await import(join(root, 'src/hamqth/record.ts'));
  const wrl = await import(join(root, 'src/wrl/record.ts'));

  const adif = (calls: string[]) => writeAdif(calls.map((CALL, i) => ({ CALL, QSO_DATE: '20250510', TIME_ON: `1${i}0000`, BAND: '20M', MODE: 'SSB', FREQ: '14.250000', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa' })));
  importAdifText(log, adif(['K1ABC', 'K1ABD', 'K1ABE']), 'import:one.adi');
  importAdifText(log, adif(['W1AAA', 'W1AAB']).replaceAll('20250510', '20250511'), 'import:two.adi');
  // half of a cut emoji in the comment and notes of QSOs 2, 4 and 5, as `slice` leaves it
  const cut = '🎉'.slice(0, 1);
  for (const id of [2, 4, 5]) {
    const f = JSON.parse(log.qso(id)!.fields) as Record<string, string>;
    log.db.prepare('UPDATE qsos SET fields = ? WHERE id = ?').run(JSON.stringify({ ...f, COMMENT: `x${cut}`, NOTES: `n${cut}`, NAME: `N${cut}`, QTH: `${'q'.repeat(99)}🎉` }), id);
    // the import still sees its own contact as untouched, so an undo takes it out
    const now = log.qso(id)!;
    log.db.prepare("UPDATE log_import_rows SET state = ? WHERE qso_id = ? AND kind = 'added'").run(createHash('sha1').update(`${now.created_at}\n${now.fields}`).digest('hex'), id);
  }
  const r = log.qso(2)!;
  const at = '2025-06-01T00:00:00.000Z';
  const fields = club.clublogFields(r, 'N0CALL', null);
  log.db.prepare(`INSERT INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, at) VALUES (2, 'N0CALL', 'a', ?, 'uploaded', ?, ?)`).run(club.clublogHash(club.clublogAdif(fields)), at, at);
  log.db.prepare(`INSERT INTO hamqth_qsos (qso_id, call, key, hash, status, uploaded_at) VALUES (2, 'N0CALL', 'k', ?, 'uploaded', ?)`).run(hq.hamqthHash(hq.hamqthFields(r, 'N0CALL', null)), at);
  log.db.prepare(`INSERT INTO wrl_qsos (qso_id, wrl_id, sent, status, uploaded_at) VALUES (2, 'b', ?, 'uploaded', ?)`).run(JSON.stringify(wrl.wrlContact(r, 'N0CALL')), at);
  log.db.exec(`INSERT INTO part97_subparts (id, ord, title) VALUES ('A', 1, 'General Provisions')`);
  log.db.prepare(`INSERT INTO part97_sections (num, ord, subpart, heading, blocks, citation, text) VALUES ('97.1', 1, 'A', 'Basis and purpose.', ?, 'invented', 'invented')`)
    .run(JSON.stringify([{ type: 'p', text: `invented ${cut}` }]));
  markSchema(log.db);
  log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
  log.close();
  console.log(JSON.stringify({ port: 0, db: cfg.dbPath }));
  process.exit(0);
}
