// Contract test support: seeds an invented log and serves it with the TypeScript server on 127.0.0.1 (no features
// started: no network, no radio). Prints one JSON line {port, db, tmp} when ready, then keeps running.
//
//   tsx rust/crates/server/tests/support/seed-and-serve.ts <empty work dir>
//
// Everything is invented (N0CALL, K1ABC, DM79wa). Written for the Rust contract test, never run on a real log.

import { mkdirSync, writeFileSync, chmodSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const tmp = resolve(process.argv[2] ?? '');
if (!process.argv[2]) throw new Error('usage: seed-and-serve.ts <work dir>');
mkdirSync(tmp, { recursive: true });
const NOW = '2025-06-14T18:30:00Z';

const helper = join(tmp, 'tqsl-crq');
writeFileSync(helper, '#!/bin/sh\nprintf "N0CALL\\tdxcc=291\\tstatus=active\\tserial=1001\\tqso_from=2015-01-01\\tqso_to=\\texpires=2028-06-30\\n"\n');
chmodSync(helper, 0o755);
const rss = [
  ['Demo QSO Party', '1800Z, Jun 14 to 0400Z, Jun 15'], ['Example State QSO Party', '0000Z-0400Z, Jun 15'],
  ['ARRL June VHF Contest', '1800Z, Jun 14 to 0300Z, Jun 16'], ['Mock CW Weekly', '1300Z-1400Z, Jun 17'],
  ['Placeholder RTTY Cup', '1200Z, Jun 20 to 1200Z, Jun 21'], ['ARRL Field Day', '1800Z, Jun 28 to 2059Z, Jun 29'],
  ['Fish &amp; Chips Sprint', '2300Z-0100Z, Jun 16'],
].map(([t, w], i) => `<item><title>${t}</title><link>https://example.org/contest/${i}?a=1&amp;b=2</link><description>${w}</description></item>`).join('');
writeFileSync(join(tmp, 'contests.rss'), `<rss><channel>${rss}</channel></rss>`);

const SERVICES = process.env.W1GIV_SEED_SERVICES === '1';
const SERVE_ONLY = process.env.W1GIV_SEED_SERVE_ONLY === '1'; // serve the log already in the folder: no seeding
const SEED_ENV = JSON.parse(process.env.W1GIV_SEED_ENV ?? '{}') as Record<string, string>; // extra environment for the server, applied last
const INTERNAL_TOKEN = process.env.W1GIV_INTERNAL_TOKEN; // read before the clean-up below removes every W1GIV_ variable
for (const k of Object.keys(process.env)) {
  if (/^(QRZ_|LOTW_|TQSL_|P12_|KUMA_|W1GIV_|SATS_|CLUBLOG_|HAMQTH_|WRL_)/.test(k) || ['TQSLDIR'].includes(k)) delete process.env[k];
}
Object.assign(process.env, { W1GIV_POTA: '0', W1GIV_DXCLUSTER: 'off', W1GIV_CTY_URL: 'off', W1GIV_CALLOOK: 'off', W1GIV_WSJTX_PORT: 'off' });
Object.assign(process.env, {
  W1GIV_DATA: tmp, W1GIV_STATIONS: join(root, 'test/fixtures/stations.yaml'), TQSLDIR: join(tmp, 'tqsl'), TQSL_CRQ_BIN: helper,
  W1GIV_CONTESTS_FILE: join(tmp, 'contests.rss'), W1GIV_FAKE_NOW: NOW, TZ: 'America/Denver',
  QRZ_LOGBOOKS: 'home=0000-0000-0000-0001',
});
if (INTERNAL_TOKEN) process.env.W1GIV_INTERNAL_TOKEN = INTERNAL_TOKEN;
Object.assign(process.env, SEED_ENV);
// W1GIV_SEED_SERVICES=1: Club Log, HamQTH and World Radio League are linked (invented keys; nothing is started, so
// nothing is ever sent) and each has a record of what was "sent" for a spread of QSOs
if (SERVICES) Object.assign(process.env, { CLUBLOG_TOKEN: 'invented-clublog-token-0001', HAMQTH_API_KEY: 'invented-hamqth-key-0001', WRL_API_KEY: 'invented-wrl-key-0001' }); // gitleaks:allow (invented keys for the test)

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { writeAdif } = await import(join(root, 'src/adif.ts'));
const { importAdifText } = await import(join(root, 'src/importer.ts'));
const { applyLotwRecord } = await import(join(root, 'src/sync.ts'));
const { createApp } = await import(join(root, 'src/server.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);
if (SERVE_ONLY) {
  log.reassign(); // as `w1giv serve` does at start
  // W1GIV_SEED_FEATURES (in W1GIV_SEED_ENV): features whose background work `w1giv serve` would start, by name
  const wanted = (SEED_ENV.W1GIV_SEED_FEATURES ?? '').split(',').filter(Boolean);
  if (wanted.length) {
    const { FEATURES } = await import(join(root, 'src/features/index.ts'));
    for (const f of FEATURES) if (wanted.includes(f.name)) f.start?.(cfg, log);
  }
  // W1GIV_SEED_WATCH (in W1GIV_SEED_ENV): ask after the Rust server, as `w1giv serve` does
  if (SEED_ENV.W1GIV_SEED_WATCH) (await import(join(root, 'src/owns.ts'))).watchOwns();
  const only = createApp(cfg, log).listen(0, '127.0.0.1', () => {
    console.log(JSON.stringify({ port: (only.address() as AddressInfo).port, db: cfg.dbPath, tmp }));
  });
  if (process.env.W1GIV_SEED_SCHEDULE === '1') { // the nightly schedule and the inbox timer, as `w1giv serve` starts them
    const { schedule, watchInbox } = await import(join(root, 'src/server.ts'));
    schedule(cfg, log);
    watchInbox(cfg, log);
  }
  await new Promise(() => { /* serve until killed */ });
}

let seed = 11;
const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
const pick = <T,>(a: T[]) => a[Math.floor(rnd() * a.length)]!;
const ENT: [string, string, string][] = [['K', '291', 'UNITED STATES OF AMERICA'], ['VE3', '1', 'CANADA'], ['G', '223', 'ENGLAND'], ['DL', '230', 'FEDERAL REPUBLIC OF GERMANY'], ['JA', '339', 'JAPAN'], ['VK', '150', 'AUSTRALIA']];
const STATES = ['CA', 'TX', 'FL', 'NY', 'OH', 'CO'];
const BANDS: [string, number][] = [['40M', 7.074], ['20M', 14.074], ['15M', 21.074], ['80M', 3.573], ['2M', 146.52]];
const MODES: (readonly [string, string])[] = [['FT8', ''], ['FT8', ''], ['SSB', 'USB'], ['CW', ''], ['FT4', '']];
const L = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';

function demo(station: 'home' | 'oldqth', count: number, from: number, to: number) {
  const grid = station === 'home' ? 'DM79wa' : 'FN42aa';
  const recs: Record<string, string>[] = [];
  for (let i = 0; i < count; i++) {
    const t = new Date(from + rnd() * (to - from));
    const [band, f] = pick(BANDS);
    const [pfx, dxcc, country] = band === '2M' ? ENT[0]! : pick(ENT);
    const call = `${pfx}${pfx.match(/\d$/) ? '' : Math.floor(rnd() * 10)}${pick([...L])}${pick([...L])}${pick([...L])}`;
    const [mode, submode] = band === '2M' ? (['FM', ''] as const) : pick([...MODES]);
    recs.push({
      CALL: call, QSO_DATE: t.toISOString().slice(0, 10).replace(/-/g, ''), TIME_ON: t.toISOString().slice(11, 19).replace(/:/g, ''),
      BAND: band, MODE: mode, ...(submode ? { SUBMODE: submode } : {}), FREQ: (f + rnd() * 0.002).toFixed(6),
      RST_SENT: '59', RST_RCVD: '59', MY_GRIDSQUARE: grid, STATION_CALLSIGN: 'N0CALL', DXCC: dxcc, COUNTRY: country,
      ...(dxcc === '291' ? { STATE: pick(STATES), NAME: 'Pat', QTH: '100% Test_Town' } : {}),
    });
  }
  importAdifText(log, writeAdif(recs), `import:demo-${station}.adi`);
  for (const r of recs) {
    if (rnd() < 0.3) continue;
    const qsl = rnd() < 0.55;
    applyLotwRecord(log, {
      ...r, APP_LOTW_OWNCALL: 'N0CALL', MY_GRIDSQUARE: grid.toUpperCase(), APP_LOTW_MODEGROUP: r.MODE === 'SSB' ? 'PHONE' : r.MODE === 'CW' ? 'CW' : 'DATA',
      QSL_RCVD: qsl ? 'Y' : 'N', ...(qsl ? { QSLRDATE: r.QSO_DATE! } : {}),
    });
  }
}
demo('oldqth', 40, Date.parse('2019-03-01'), Date.parse('2023-11-30'));
demo('home', 60, Date.parse('2024-02-01'), Date.parse('2025-06-14T18:00:00Z'));
// odd ones: no station (date outside every profile, no grid), a Latin-1-ish name, a busted call, a bad time
importAdifText(log, writeAdif([
  { CALL: 'K1ABC', QSO_DATE: '20231215', TIME_ON: '120000', BAND: '20M', MODE: 'SSB', FREQ: '14.250000', NAME: 'Zoë Ünal', APP_W1GIV_BUSTED: 'Y' },
  { CALL: 'K1ABD', QSO_DATE: '20240301', TIME_ON: '010203', BAND: '20M', MODE: 'CW', FREQ: '14.030000', MY_GRIDSQUARE: 'DM79wa', COMMENT: 'ragchew, 100% fun' },
]), 'import:odd.adi');

// more kinds of contact for the awards, maps and grids: no DXCC field (the resolver decides), no STATE (the lookup cache
// decides), Alaska and Hawaii, Canada with and without a province, a satellite, 60 m, a ship, a QRZ confirmation, zones
{
  const my = { MY_GRIDSQUARE: 'DM79wa', STATION_CALLSIGN: 'N0CALL' };
  const r = (CALL: string, extra: Record<string, string> = {}, n = 0) => ({
    CALL, QSO_DATE: '20250510', TIME_ON: `12${String(10 + n).padStart(2, '0')}00`, BAND: '20M', MODE: 'FT8', FREQ: '14.074000', ...my, ...extra,
  });
  importAdifText(log, writeAdif([
    r('W0ABC', {}, 1), r('W0ABD', { GRIDSQUARE: 'DM79' }, 2), r('W4XYZ/P', {}, 3), r('KL7ABC', {}, 4), r('KH6ABC', { DXCC: '110', STATE: 'HI' }, 5),
    r('VE3ABC', { DXCC: '1', STATE: 'ON', CQZ: '4', ITUZ: '4' }, 6), r('VE7ABC', {}, 7), r('VE2ABC', { GRIDSQUARE: 'FN35' }, 8),
    r('K1SAT', { PROP_MODE: 'SAT', SAT_NAME: 'SO-50' }, 9), r('K1SIXTY', { BAND: '60M', FREQ: '5.357000' }, 10), r('K1SHIP/MM', {}, 11),
    r('DL1ABC', { GRIDSQUARE: 'JO62', CQZ: '14', ITUZ: '28' }, 12), r('JA1ABC', {}, 13), r('VK9LA', {}, 14), r('UA9ABC', { GRIDSQUARE: 'MO05' }, 15),
    r('G4ABC', { DXCC: '223', COUNTRY: 'ENGLAND', MY_RIG: 'Example 100' }, 16), r('F5ABC', { DXCC: '227', COUNTRY: 'FRANCE' }, 17),
    r('K2VHF', { BAND: '2M', MODE: 'FM', FREQ: '146.520000', GRIDSQUARE: 'DM78' }, 18), r('K2UHF', { BAND: '70CM', MODE: 'FM', FREQ: '446.000000', GRIDSQUARE: 'DM79ab', BAND_RX: '2M' }, 19),
    r('N1CAN', { GRIDSQUARE: 'EN82', STATE: 'dc' }, 20),
  ]), 'import:awards.adi');
  for (const c of ['W0ABC', 'W0ABD', 'W4XYZ']) {
    log.db.prepare("INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, 'qrz', ?, 1, ?)")
      .run(c, NOW, JSON.stringify({ fields: { state: c === 'W4XYZ' ? 'FL' : 'CO', grid: c === 'W4XYZ' ? 'EL87ab' : 'DM79ab', dxcc: 291 } }));
  }
  log.db.prepare("INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES ('K9GONE', 'qrz', ?, 0, NULL)").run(NOW);
  log.db.prepare("UPDATE qsos SET qrz_status = 'confirmed', qrz_confirmed_at = '2025-05-11T00:00:00.000Z' WHERE call IN ('W0ABC', 'VE7ABC', 'DL1ABC', 'G4ABC')").run();
  log.db.prepare("UPDATE qsos SET lotw_qsl = 1, lotw_status = 'in_lotw', lotw_qsl_date = '2025-05-12' WHERE call IN ('W0ABD', 'KL7ABC', 'VE3ABC', 'DL1ABC')").run();
}
// a paper card on one QSO
const first = log.db.prepare("SELECT id FROM qsos WHERE call = 'K1ABD'").get() as { id: number } | undefined;
if (first) {
  log.db.exec(`CREATE TABLE IF NOT EXISTS qsl_cards (
    id INTEGER PRIMARY KEY, qso_id INTEGER NOT NULL UNIQUE REFERENCES qsos(id), route TEXT NOT NULL, via TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '', queued_at TEXT, sent_at TEXT, postage_cents INTEGER, enclosed TEXT NOT NULL DEFAULT '',
    rcvd_at TEXT, rcvd_route TEXT, note TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL)`);
  log.db.prepare("INSERT OR IGNORE INTO qsl_cards (qso_id, route, queued_at, sent_at, rcvd_at, rcvd_route, created_at) VALUES (?, 'bureau', '2025-05-01T00:00:00.000Z', '2025-05-02T00:00:00.000Z', '2025-06-01T00:00:00.000Z', 'direct', '2025-05-01T00:00:00.000Z')").run(first.id);
}
log.db.prepare("INSERT INTO station_agents (name, token_hash, created_at, last_seen, version) VALUES ('Shack PC', 'h1', '2025-06-01T00:00:00.000Z', '2025-06-14T18:29:00.000Z', '1.2.3')").run();
log.db.prepare("INSERT INTO station_agents (name, token_hash, created_at, last_seen, version) VALUES ('Old Pi', 'h2', '2025-06-01T00:00:00.000Z', '2025-06-10T00:00:00.000Z', '0.9.0')").run();
{
  const { parsePart97, storePart97 } = await import(join(root, 'src/features/part97.ts'));
  const { readFileSync } = await import('node:fs');
  storePart97(log, parsePart97(readFileSync(join(root, 'test/fixtures/part97.xml'), 'utf8')), '2025-06-10', new Date(NOW));
}

if (SERVICES) {
  const { logRows, cardOf, offReason } = await import(join(root, 'src/clublog/sync.ts'));
  const { clublogFields, clublogAdif, clublogHash } = await import(join(root, 'src/clublog/record.ts'));
  const { hamqthFields, hamqthHash, keyOf, keyText } = await import(join(root, 'src/hamqth/record.ts'));
  const { wrlContact } = await import(join(root, 'src/wrl/record.ts'));
  const rows = logRows(log) as any[];
  let n = 0;
  for (const r of rows) {
    n++;
    const st = cfg.stations.find((s: any) => s.id === r.station);
    if (!st || offReason(cfg, r) || n % 7 === 0) continue; // some never sent, some off
    const call = st.callsign.toUpperCase();
    const mode = n % 5; // 0 current uploaded, 1 current error, 2 changed hash, 3 changed call, 4 uploaded + matched
    const hash = clublogHash(clublogAdif(clublogFields(r, st.callsign, cardOf(r))));
    log.db.prepare('INSERT OR REPLACE INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, error, warning, matched_at, at) VALUES (?,?,?,?,?,?,?,?,?,?)')
      .run(r.id, mode === 3 ? "K0OLD" : call, String(1000 + r.id), mode === 2 ? 'deadbeef' : hash, mode === 1 ? 'error' : 'uploaded', '2025-06-01T00:00:00.000Z', mode === 1 ? 'Not a band' : null, mode === 0 ? 'Duplicate' : null, mode === 4 ? '2025-06-02T00:00:00.000Z' : null, '2025-06-01T00:00:00.000Z');
    const rec = hamqthFields(r, st.callsign, cardOf(r));
    log.db.prepare('INSERT OR REPLACE INTO hamqth_qsos (qso_id, call, key, hash, status, uploaded_at, error, matched_at, checked_at) VALUES (?,?,?,?,?,?,?,?,?)')
      .run(r.id, mode === 3 ? 'K0OLD' : call, keyText(keyOf(rec)), mode === 2 ? 'deadbeef' : hamqthHash(rec), mode === 1 ? 'error' : 'uploaded', '2025-06-01T00:00:00.000Z', mode === 1 ? 'refused' : null, mode === 4 ? '2025-06-02T00:00:00.000Z' : null, null);
    const sent = JSON.stringify(wrlContact(r, st.callsign));
    log.db.prepare('INSERT OR REPLACE INTO wrl_qsos (qso_id, wrl_id, sent, status, uploaded_at, error, book) VALUES (?,?,?,?,?,?,?)')
      .run(r.id, `w${r.id}`, mode === 2 ? sent.replace('"call"', '"calls"') : sent, mode === 1 ? 'error' : 'uploaded', '2025-06-01T00:00:00.000Z', mode === 1 ? 'bad grid' : null, mode === 3 ? 'Other book' : mode === 0 ? null : 'Home book');
  }
  log.setState('wrl.logbook.home', 'Home book');
  log.setState('wrl.logbook.oldqth', 'Old book');
}
log.setState('qrz.last', JSON.stringify({ ok: true, started: '2025-06-13T02:00:00.000Z', finished: '2025-06-13T02:01:00.000Z', uploaded: 3, rate: 1.0, ratio: 0.5 }));
log.setState('qrz.home.last', JSON.stringify({ at: '2025-06-13T02:00:00.000Z', uploaded: 3, error: 'QRZ said no' }));
log.setState('qrz.home.book', JSON.stringify({ name: 'Invented Book', count: 12 }));
log.setState('qrz.home.since3', '2025-06-01');
log.db.exec("CREATE TABLE IF NOT EXISTS qrz_deletes (id INTEGER PRIMARY KEY, station TEXT NOT NULL, logid TEXT, at TEXT)");
if (SERVICES) {
  log.setState('clublog.last', JSON.stringify({ ok: true, started: '2025-06-13T03:00:00.000Z', finished: '2025-06-13T03:00:30.000Z', uploaded: 5, duplicates: 1, refused: 0, left: 2, deleted: 0, matched: 1, unmatched: 0 }));
  log.setState('clublog.hold_until', '2099-01-01T00:00:00.000Z');
  log.setState('hamqth.last', JSON.stringify({ ok: false, started: '2025-06-13T04:00:00.000Z', finished: '2025-06-13T04:00:30.000Z', uploaded: 0, refused: 1, left: 3, deleted: 0, whole: false, checked: 0, matched: 0, error: 'invented' }));
  log.setState('wrl.last', JSON.stringify({ ok: true, started: '2025-06-13T05:00:00.000Z', finished: '2025-06-13T05:00:30.000Z', uploaded: 2, refused: 0, left: 0, deleted: 0, file: false }));
  log.setState('lock.wrl', JSON.stringify({ at: new Date().toISOString() }));
  log.setState('wrl.refused', 'not-a-real-id');
  log.db.exec("CREATE TABLE IF NOT EXISTS clublog_deletes (id INTEGER PRIMARY KEY, qsoid TEXT NOT NULL UNIQUE, call TEXT NOT NULL, at TEXT NOT NULL)");
  log.db.prepare("INSERT OR IGNORE INTO clublog_deletes (qsoid, call, at) VALUES ('99', 'N0CALL', '2025-06-01T00:00:00.000Z')").run();
}
// W1GIV_SEED_LOOKUP=1 (in W1GIV_SEED_ENV): lookup_cache rows made now, for the calls the lookup test asks for, so no provider
// has to be asked. W1GIV_SEED_NO_NET=1: any fetch fails at once ("NETWORK <url>"), so a request that would have gone out shows.
if (SEED_ENV.W1GIV_SEED_NO_NET === '1') globalThis.fetch = (async (u: unknown) => { throw new Error(`NETWORK ${String(u)}`); }) as typeof fetch;
if (SEED_ENV.W1GIV_SEED_LOOKUP === '1') {
  const { qrzFields, parseCallook } = await import(join(root, 'src/features/lookup.ts'));
  const put = (call: string, source: string, hit: unknown, at = new Date().toISOString()) =>
    log.db.prepare("INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, ?, ?, ?)").run(call, source, at, hit ? 1 : 0, hit ? JSON.stringify(hit) : null);
  const qrz = (call: string, rec: Record<string, string> | null) => put(call, 'qrz', rec ? qrzFields({ call, ...rec }) : null);
  qrz('K1ABC', { name_fmt: 'PAT Q EXAMPLE', addr1: '1 MAIN ST', addr2: 'Anytown', state: 'CO', zip: '80000', country: 'United States', grid: 'DM79wa', geoloc: 'geocode', lat: '39.7', lon: '-105.0', class: 'E', efdate: '2020-01-02', expdate: '2030-01-02', dxcc: '291', cqzone: '4', ituzone: '7', lotw: '1', eqsl: 'N', mqsl: '', qslmgr: 'QSL VIA K9ABC', email: ' pat@example.org ', url: 'https://example.org/pat', image: 'https://example.org/pat.jpg', aliases: 'k1abd, K1ABE', iota: 'NA-001', TimeZone: 'Mountain', GMTOffset: '-7', attn: 'Box 5' });
  qrz('W1AW', null);
  qrz('N0CALL', { name: 'Example', fname: 'Sam', nickname: '', addr1: '2 Side Rd', addr2: 'Othertown', state: 'WY', zip: '82000', country: 'United States', class: 'G', efdate: '0000-00-00', lat: 'x', lotw: 'Y', mqsl: '0', qslmgr: 'US STATIONS PLEASE QSL VIA LOTW OR DIRECT WITH SASE' });
  qrz('KH6ABC', null); qrz('KL7ABC', null); qrz('JA1ZZZ', null);
  qrz('VE3XYZ', { name: 'Doe', fname: 'Jo', addr1: '3 Maple Ave', addr2: 'Toronto', state: 'ON', country: 'Canada', grid: 'FN03aa', geoloc: 'user', lat: '43.7', lon: '-79.4', class: 'Q', qslmgr: 'none', url: 'ftp://example.org', aliases: '' });
  qrz('5B4ABC', { name: 'KOSTAS', addr1: '4 Sea St', addr2: 'Larnaca', country: 'Cyprus', qslmgr: 'VIA BUREAU', lat: '34.9', grid: 'KM64aa', geoloc: 'geocode', TimeZone: ' ', GMTOffset: '2' });
  put('N0CALL', 'callook', parseCallook({ status: 'VALID', name: 'SAM EXAMPLE', current: { callsign: 'N0CALL', operClass: 'EXTRA' }, previous: { callsign: 'N0OLD' }, address: { line1: '2 SIDE RD', line2: 'OTHERTOWN, WY 82000' }, location: { latitude: '41.1', longitude: '-104.8', gridsquare: 'DN71aa' }, otherInfo: { grantDate: '01/02/2019', expiryDate: '01/02/2029' } }));
  put('KL7ABC', 'callook', null);
  put('K1ABC', 'callook', parseCallook({ status: 'VALID', name: 'PAT EXAMPLE', current: { callsign: 'K1ABC', operClass: 'GENERAL' }, address: { line1: '1 MAIN ST', line2: 'ANYTOWN, CO 80000' }, location: { latitude: '39.7', longitude: '-105.0', gridsquare: 'DM79wa' } }));
}
// nets: the invented directory and hamfest sheets of the tests, some followed, the owner's own nets and skeds, check-ins
{
  const { storeDirectory, storeHamfests, checkIn } = await import(join(root, 'src/features/nets.ts'));
  const { readFileSync } = await import('node:fs');
  storeDirectory(log, readFileSync(join(root, 'test/fixtures/net-directory.csv'), 'utf8'), new Date(NOW));
  storeHamfests(log, readFileSync(join(root, 'test/fixtures/hamfests.csv'), 'utf8'), new Date(NOW));
  const keyOf = (name: string) => (log.db.prepare('SELECT key FROM nets_directory WHERE name = ?').get(name) as { key: string }).key;
  const follow = log.db.prepare('INSERT INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?)');
  for (const [name, at] of [['Morning Coffee Net', '2025-05-01T12:00:00.000Z'], ['Lunch Net', '2025-06-02T12:00:00.000Z'], ['Emcomm Net', '2025-03-01T12:00:00.000Z'], ['Winter Net', '2025-05-20T12:00:00.000Z'],
    ['Boxing Day Net', '2025-06-01T12:00:00.000Z'], ['Mystery Net', '2025-06-01T12:00:00.000Z'], ['Builders Net', '2025-06-13T23:00:00.000Z']] as const) follow.run(keyOf(name), name, at);
  const mine = log.db.prepare(`INSERT INTO nets_mine (id, kind, name, freq, mode, tone, recurrence, time, duration_min, ncs, reminder_min, notes, status, following, created_at, updated_at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`);
  mine.run(1, 'net', 'Invented Tuesday Net', '146.520', 'FM', '100.0', 'Tuesday', '19:30', 60, 'K1ABC', 15, 'bring a chair', 'confirmed', 1, '2025-05-01T00:00:00.000Z', '2025-05-02T00:00:00.000Z');
  mine.run(2, 'sked', 'Chat with K1ABD', '14.250', 'SSB', '', '2025-06-20', '10:00', 30, '', null, '', 'proposed', 1, '2025-06-10T00:00:00.000Z', '2025-06-10T00:00:00.000Z');
  mine.run(3, 'net', 'Sunday Ragchew', '7.200', 'LSB', '', '1st & 3rd Sunday', '', null, 'N0CALL', null, 'untimed', '', 1, '2025-06-01T00:00:00.000Z', '2025-06-01T00:00:00.000Z');
  mine.run(4, 'net', 'Whenever Net', '', '', '', 'whenever', '20:00', null, '', null, '', '', 1, '2025-06-01T00:00:00.000Z', '2025-06-01T00:00:00.000Z');
  mine.run(5, 'sked', 'Not following', '', '', '', 'Monday', '08:00', null, '', null, '', 'cancelled', 0, '2025-06-01T00:00:00.000Z', '2025-06-01T00:00:00.000Z');
  mine.run(6, 'net', 'Café Net', '3.920', 'LSB', '', 'Daily', '07:00', 45, '', 10, 'early', '', 1, '2025-06-05T00:00:00.000Z', '2025-06-05T00:00:00.000Z');
  mine.run(7, 'net', 'café net two', '3.925', 'LSB', '', 'Weekdays @ 6:30AM', '', null, '', null, '', '', 1, '2025-06-05T00:00:00.000Z', '2025-06-05T00:00:00.000Z');
  const at = (t: string) => new Date(t);
  checkIn(log, { source: 'directory', ref: keyOf('Morning Coffee Net'), occurrence: '2025-06-12T13:00:00.000Z', heard: 'K1ABC, K1ABD' }, at('2025-06-12T13:10:00.000Z'));
  checkIn(log, { source: 'directory', ref: keyOf('Morning Coffee Net'), occurrence: '2025-06-13T13:00:00.000Z', notes: 'good signal' }, at('2025-06-13T13:20:00.000Z'));
  checkIn(log, { source: 'directory', ref: keyOf('Morning Coffee Net'), occurrence: '2025-06-13T13:00:00.000Z', heard: 'K1ABE' }, at('2025-06-13T13:30:00.000Z'));
  checkIn(log, { source: 'directory', ref: keyOf('Lunch Net'), occurrence: '2025-06-11T18:00:00.000Z' }, at('2025-06-11T18:05:00.000Z'));
  checkIn(log, { source: 'mine', ref: '1', occurrence: '2025-06-11T01:30:00.000Z', heard: 'W0ABC' }, at('2025-06-11T01:40:00.000Z'));
  checkIn(log, { source: 'mine', ref: '3', occurrence: '2025-06-01', notes: 'a date only' }, at('2025-05-31T20:00:00.000Z'));
  checkIn(log, { source: 'mine', ref: '6', occurrence: '2025-06-14T13:00:00.000Z' }, at('2025-06-14T13:05:00.000Z'));
}
log.setState('operator.ack', '2025-06-01T12:00:00.000Z');
markSchema(log.db);
log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');

const server = createApp(cfg, log).listen(0, '127.0.0.1', () => {
  const port = (server.address() as AddressInfo).port;
  console.log(JSON.stringify({ port, db: cfg.dbPath, tmp }));
});
