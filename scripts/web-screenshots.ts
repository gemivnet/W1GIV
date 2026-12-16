// Renders every web app screen into docs/screenshots/web/*.png from invented demo data (no real log, no
// network), at a frozen date so the images only change when the UI does. CI runs it on every push to main.
//
//   yarn build:web && tsx scripts/web-screenshots.ts

import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, chmodSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { AddressInfo } from 'node:net';

const NOW = '2025-06-14T18:30:00Z';
const tmp = mkdtempSync(join(tmpdir(), 'w1giv-shots-'));

// A stand-in for tqsl-crq that reports one active certificate.
const helper = join(tmp, 'tqsl-crq');
writeFileSync(helper, '#!/bin/sh\nprintf "N0CALL\\tdxcc=291\\tstatus=active\\tserial=1001\\tqso_from=2015-01-01\\tqso_to=\\texpires=2028-06-30\\n"\n');
chmodSync(helper, 0o755);

// Contest calendar around the demo date.
const rss = [
  ['Demo QSO Party', '1800Z, Jun 14 to 0400Z, Jun 15'], ['Example State QSO Party', '0000Z-0400Z, Jun 15'],
  ['ARRL June VHF Contest', '1800Z, Jun 14 to 0300Z, Jun 16'], ['Mock CW Weekly', '1300Z-1400Z, Jun 17'],
  ['Placeholder RTTY Cup', '1200Z, Jun 20 to 1200Z, Jun 21'], ['ARRL Field Day', '1800Z, Jun 28 to 2059Z, Jun 29'],
].map(([t, w], i) => `<item><title>${t}</title><link>https://example.org/contest/${i}</link><description>${w}</description></item>`).join('');
writeFileSync(join(tmp, 'contests.rss'), `<rss><channel>${rss}</channel></rss>`);

// Start from a clean environment: a local run must never pull real data or credentials into committed images
for (const k of Object.keys(process.env)) {
  if (/^(QRZ_|LOTW_|TQSL_|P12_|KUMA_|W1GIV_|SATS_)/.test(k) || ['TQSLDIR'].includes(k)) delete process.env[k];
}
Object.assign(process.env, { W1GIV_POTA: '0', W1GIV_DXCLUSTER: 'off', W1GIV_CTY_URL: 'off', W1GIV_CALLOOK: 'off', W1GIV_WSJTX_PORT: 'off' });
Object.assign(process.env, {
  W1GIV_DATA: tmp, W1GIV_STATIONS: new URL('../test/fixtures/stations.yaml', import.meta.url).pathname,
  TQSLDIR: join(tmp, 'tqsl'), TQSL_CRQ_BIN: helper, W1GIV_CONTESTS_FILE: join(tmp, 'contests.rss'), W1GIV_FAKE_NOW: NOW,
  W1GIV_NET_DIRECTORY_CSV: new URL('../test/fixtures/net-directory.csv', import.meta.url).pathname,
  W1GIV_HAMFEST_CSV: new URL('../test/fixtures/hamfests.csv', import.meta.url).pathname, TZ: 'America/Denver',
});

const { loadConfig } = await import('../src/config.ts');
const { Log } = await import('../src/db.ts');
const { writeAdif } = await import('../src/adif.ts');
const { importAdifText } = await import('../src/importer.ts');
const { applyLotwRecord } = await import('../src/sync.ts');
const { createApp } = await import('../src/server.ts');

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
const { applySchemas } = await import('../src/features/index.ts');
applySchemas(log);

// Invented feeds so the nets, spots and conditions panels have something to show (no network in this script).
const fx = (f: string) => readFileSync(new URL(`../test/fixtures/${f}`, import.meta.url), 'utf8');
const { storeDirectory, storeHamfests } = await import('../src/features/nets.ts');
storeDirectory(log, fx('net-directory.csv'), new Date(NOW));
storeHamfests(log, fx('hamfests.csv'), new Date(NOW));
for (const name of ['Morning Coffee Net', 'Emcomm Net', 'Builders Net']) {
  const key = (log.db.prepare('SELECT key FROM nets_directory WHERE name = ?').get(name) as { key: string } | undefined)?.key;
  if (key) log.db.prepare('INSERT OR IGNORE INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?)').run(key, name, NOW);
}
// Part 97: a small excerpt in the eCFR's own XML shape (no network here), as of a demo date.
{
  const { parsePart97, storePart97 } = await import('../src/features/part97.ts');
  storePart97(log, parsePart97(fx('part97.xml')), '2025-06-10', new Date(NOW));
}
log.db.prepare('INSERT OR REPLACE INTO solar_cache (id, fetched_at, xml) VALUES (1, ?, ?)').run(new Date().toISOString(), fx('solar.xml'));
// Satellites: public element sets re-dated to the demo day (same orbits, epoch moved), plus demo transmitters.
const { storeTle, storeTransmitters } = await import('../src/features/sats.ts');
const doy = (d: Date) => (Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()) - Date.UTC(d.getUTCFullYear(), 0, 0)) / 86_400_000;
const sum = (l: string) => String([...l.slice(0, 68)].reduce((a, c) => a + (c === '-' ? 1 : /\d/.test(c) ? Number(c) : 0), 0) % 10);
const demoDay = new Date(Date.parse(NOW) - 6 * 3600_000);
const epoch = `${String(demoDay.getUTCFullYear()).slice(2)}${String(doy(demoDay)).padStart(3, '0')}.25000000`;
const redate = (l1: string) => { const l = l1.slice(0, 18) + epoch + l1.slice(32, 68); return l + sum(l); };
storeTle(log, [
  { norad: 25544, name: 'ISS (ZARYA)', line1: redate('1 25544U 98067A   26342.22910186  .00008710  00000+0  16156-3 0  9993'), line2: '2 25544  51.6296 158.7492 0007309 107.1355 253.0434 15.49783396598736' },
  { norad: 27607, name: 'SAUDISAT 1C (SO-50)', line1: redate('1 27607U 02058C   26341.97679363  .00001109  00000+0  14808-3 0  9997'), line2: '2 27607  64.5526 311.1533 0065983 230.2116 129.3170 14.83390102290235' },
], new Date(NOW));
const tx = (uuid: string, norad: number, description: string, up: number, down: number) =>
  ({ uuid, norad, description, type: 'Transceiver', service: 'Amateur', mode: 'FM', uplinkMode: 'FM', uplinkLow: up, uplinkHigh: null, downlinkLow: down, downlinkHigh: null, invert: false });
storeTransmitters(log, [tx('d1', 25544, 'Mode V/U FM - Voice Repeater', 145_990_000, 437_800_000), tx('d2', 27607, 'Mode V/U FM - Voice Repeater', 145_850_000, 436_795_000)], new Date(NOW));

const { seedSpots } = await import('../src/features/spots.ts');
const spotAt = (min: number) => new Date(Date.parse(NOW) - min * 60_000).toISOString();
seedSpots([
  ['3B8ZZA', 14025, 'CW', 'cluster', 2], ['VK6ZZB', 21074, 'FT8', 'cluster', 4], ['TI2ZZC', 7165, 'SSB', 'cluster', 6],
  ['ZS6ZZD', 28480, 'SSB', 'cluster', 9], ['JA7ZZE', 10136, 'FT8', 'cluster', 12], ['K0ZZF', 14062, 'CW', 'pota', 3],
  ['OH2ZZG', 18080, 'CW', 'cluster', 15], ['PY2ZZH', 24950, 'SSB', 'cluster', 20],
].map(([call, freq, mode, source, ago]) => ({ call: call as string, freq: freq as number, mode: mode as string, source: source as 'cluster' | 'pota', time: spotAt(ago as number) })));

// Deterministic demo log: invented calls, real DXCC entity numbers so the awards screen has something to count.
let seed = 7;
const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
const pick = <T,>(a: T[]) => a[Math.floor(rnd() * a.length)]!;
const ENT: [string, string, string][] = [
  ['K', '291', 'UNITED STATES OF AMERICA'], ['W', '291', 'UNITED STATES OF AMERICA'], ['N', '291', 'UNITED STATES OF AMERICA'],
  ['VE3', '1', 'CANADA'], ['VE7', '1', 'CANADA'], ['G', '223', 'ENGLAND'], ['DL', '230', 'FEDERAL REPUBLIC OF GERMANY'],
  ['F', '227', 'FRANCE'], ['EA', '281', 'SPAIN'], ['I', '248', 'ITALY'], ['JA', '339', 'JAPAN'], ['VK', '150', 'AUSTRALIA'],
  ['PY', '108', 'BRAZIL'], ['LU', '100', 'ARGENTINA'], ['XE', '50', 'MEXICO'], ['CO', '70', 'CUBA'], ['OH', '224', 'FINLAND'],
  ['SM', '284', 'SWEDEN'], ['LA', '266', 'NORWAY'], ['PA', '263', 'NETHERLANDS'], ['ON', '209', 'BELGIUM'], ['OK', '503', 'CZECH REPUBLIC'],
  ['SP', '269', 'POLAND'], ['HA', '239', 'HUNGARY'], ['YO', '275', 'ROMANIA'], ['ZS', '462', 'SOUTH AFRICA'], ['EA8', '29', 'CANARY ISLANDS'],
  ['KP4', '202', 'PUERTO RICO'], ['KH6', '110', 'HAWAII'], ['ZL', '170', 'NEW ZEALAND'],
];
const STATES = ['CA', 'TX', 'FL', 'NY', 'OH', 'MI', 'WA', 'CO', 'GA', 'NC', 'VA', 'PA', 'MN', 'WI', 'AZ', 'TN', 'MA', 'MO', 'OR', 'IN', 'KY', 'AL', 'SC', 'LA', 'UT', 'NM', 'ME', 'NH', 'VT', 'IA', 'KS', 'NE'];
const BANDS: [string, number][] = [['40M', 7.074], ['20M', 14.074], ['17M', 18.1], ['15M', 21.074], ['10M', 28.074], ['80M', 3.573], ['2M', 146.52]];
const MODES: (readonly [string, string])[] = [['FT8', ''], ['FT8', ''], ['SSB', 'USB'], ['CW', ''], ['FT4', '']];
const L = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';

function demo(station: 'home' | 'oldqth', count: number, from: number, to: number) {
  const grid = station === 'home' ? 'DM79wa' : 'FN42aa';
  const recs: Record<string, string>[] = [];
  for (let i = 0; i < count; i++) {
    const t = new Date(from + rnd() * (to - from));
    const [band, f] = pick(BANDS);
    // VHF FM stays local: 2 m contacts are US stations only.
    const [pfx, dxcc, country] = band === '2M' ? pick(ENT.slice(0, 3)) : pick(ENT);
    const call = `${pfx}${pfx.match(/\d$/) ? '' : Math.floor(rnd() * 10)}${pick([...L])}${pick([...L])}${pick([...L])}`;
    const [mode, submode] = band === '2M' ? (['FM', ''] as const) : pick([...MODES]);
    const digital = mode.startsWith('FT');
    const rst = () => (digital ? `${rnd() < 0.5 ? '-' : '+'}${String(Math.floor(rnd() * 20)).padStart(2, '0')}` : mode === 'CW' ? '599' : '59');
    recs.push({
      CALL: call, QSO_DATE: t.toISOString().slice(0, 10).replace(/-/g, ''), TIME_ON: t.toISOString().slice(11, 19).replace(/:/g, ''),
      BAND: band, MODE: mode, ...(submode ? { SUBMODE: submode } : {}), FREQ: (f + rnd() * 0.002).toFixed(6),
      RST_SENT: rst(), RST_RCVD: rst(), MY_GRIDSQUARE: grid, STATION_CALLSIGN: 'N0CALL', DXCC: dxcc, COUNTRY: country,
      ...(dxcc === '291' ? { STATE: pick(STATES) } : {}), ...(station === 'home' ? { TX_PWR: digital ? '35' : '100' } : {}),
    });
  }
  importAdifText(log, writeAdif(recs), `import:demo-${station}.adi`);
  // LoTW has most of them; about half are confirmed.
  for (const r of recs) {
    if (station === 'home' && Date.parse(`${r.QSO_DATE!.slice(0, 4)}-${r.QSO_DATE!.slice(4, 6)}-${r.QSO_DATE!.slice(6, 8)}`) > Date.parse('2025-06-01')) continue;
    const qsl = rnd() < 0.55;
    applyLotwRecord(log, {
      ...r, APP_LOTW_OWNCALL: 'N0CALL', MY_GRIDSQUARE: grid.toUpperCase(), APP_LOTW_MODEGROUP: r.MODE === 'SSB' ? 'PHONE' : r.MODE === 'CW' ? 'CW' : 'DATA',
      QSL_RCVD: qsl ? 'Y' : 'N', ...(qsl ? { QSLRDATE: r.QSO_DATE! } : {}),
    });
  }
}
demo('oldqth', 260, Date.parse('2019-03-01'), Date.parse('2023-11-30'));
demo('home', 240, Date.parse('2024-02-01'), Date.parse('2025-06-14T18:00:00Z'));
// The control operator warning, accepted once by the (invented) operator: without it every page goes to /setup.
log.setState('operator.ack', '2025-06-01T12:00:00.000Z');
log.setState('sync.last', JSON.stringify({ started: '2025-06-14T08:30:00Z', finished: '2025-06-14T08:31:12Z', ok: true }));
log.setState('lotw.qsos.since', '2025-06-14 08:30:40');
log.setState('lotw.qsls.since', '2025-06-14 08:30:55');

// A WSJT-X instance on 20 m FT8, fed through the same parser the UDP link uses. Invented calls.
{
  const { encode, hubFor } = await import('../src/features/wsjtx.ts');
  const hub = hubFor(log, cfg);
  const from = { address: '127.0.0.1', port: 52237 };
  hub.handle(encode.heartbeat('WSJT-X', '2.7.0'), from);
  hub.handle(encode.status('WSJT-X', {
    dialHz: 14_074_000, mode: 'FT8', dxCall: 'CT1ZZE', report: '-14', txMode: 'FT8', txEnabled: true, transmitting: false, decoding: true,
    rxDf: 1412, txDf: 1690, deCall: 'N0CALL', deGrid: 'DM79', dxGrid: 'IM58', txWatchdog: false, subMode: '', fastMode: false,
    trPeriod: 15, config: 'Default', txMessage: 'CT1ZZE N0CALL R-09',
  }), from);
  const t0 = (Date.parse(NOW) % 86400_000) - 60_000;
  const periods: [number, string, number, number][][] = [
    [[-14, 'CQ CT1ZZE IM58', 1412, 0.2], [-3, 'CQ K0ZZQ DM78', 612, 0.1], [-19, 'JA1ZZQ VK2ZZX R-11', 1890, 0.4], [-8, 'CQ DX EA7ZZH IM76', 2240, 0.0], [-21, 'CQ ZL1ZZY RF73', 330, 0.3]],
    [[-12, 'N0CALL CT1ZZE -14', 1690, 0.2], [-6, 'N0ZZX W4ZZG EM73', 980, 0.1], [-17, 'CQ PJ4ZZM FK52', 2510, 0.5], [-10, 'KD8ZZT VE7ZZC RR73', 1130, 0.2]],
    [[-2, 'CQ K0ZZQ DM78', 612, 0.1], [-15, 'CQ OH8ZZX KP34', 2780, 0.3], [-9, 'W5ZZK HK3ZZW -07', 1505, 0.1], [-13, 'CQ POTA KI5ZZQ EM10', 420, 0.2]],
    [[-11, 'N0CALL CT1ZZE RR73', 1690, 0.2], [-7, 'CQ W4ZZG EM73', 980, 0.1], [-16, 'VK2ZZX JA1ZZQ RR73', 1890, 0.3]],
  ];
  periods.forEach((list, i) => list.forEach(([snr, message, df, dt]) => hub.handle(encode.decode('WSJT-X', {
    isNew: true, timeMs: t0 + i * 15_000, snr, dt, df, mode: '~', message, lowConfidence: false, offAir: false,
  }), from)));
}

// Names and places for the band activity (invented people), as the lookup feature would fill them in.
{
  const { hubFor } = await import('../src/features/wsjtx.ts');
  const who = (hubFor(log, cfg) as unknown as { who: Map<string, { name: string; place: string; state?: string }> }).who;
  for (const [c, name, place, state] of [['CT1ZZE', 'Rui', 'Lisbon, Portugal'], ['K0ZZQ', 'Jim', 'Pueblo, CO', 'CO'], ['W4ZZG', 'Gail', 'Asheville, NC', 'NC'],
    ['KI5ZZQ', 'Ann', 'Tyler, TX', 'TX'], ['HK3ZZW', 'Luis', 'Bogota, Colombia'], ['PJ4ZZM', 'Mia', 'Bonaire'], ['OH8ZZX', '', 'Finland'], ['ZL1ZZY', 'Bob', 'Auckland, New Zealand'],
    ['VE7ZZC', 'Lee', 'Surrey, BC'], ['EA7ZZH', 'Paco', 'Seville, Spain'], ['JA1ZZQ', 'Ken', 'Tokyo, Japan'], ['VK2ZZX', 'Sam', 'Sydney, Australia']] as [string, string, string, string?][])
    who.set(c, { name, place, ...(state ? { state } : {}) });
}
// PSK Reporter: invented receivers that heard N0CALL in the last half hour (the server counts back from its own clock).
{
  const { pskState } = await import('../src/features/psk.ts');
  const now = Math.floor(Date.now() / 1000);
  const ins = log.db.prepare('INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
  const RX: [string, string, string, number][] = [
    ['K1ZZA', 'FN42', 'United States', -12], ['W2ZZB', 'FN20', 'United States', -8], ['N4ZZC', 'EM73', 'United States', -15], ['K5ZZD', 'EM12', 'United States', -18],
    ['W6ZZE', 'CM87', 'United States', -21], ['K7ZZF', 'CN87', 'United States', -19], ['W0ZZG', 'DM79', 'United States', -11], ['VE3ZZH', 'FN03', 'Canada', -6],
    ['VE6ZZI', 'DO21', 'Canada', -17], ['XE2ZZJ', 'DL44', 'Mexico', -20], ['KP4ZZK', 'FK68', 'Puerto Rico', -14], ['G4ZZL', 'IO91', 'England', -16],
    ['DL1ZZM', 'JO62', 'Germany', -18], ['EA4ZZN', 'IN80', 'Spain', -22], ['PY2ZZO', 'GG66', 'Brazil', -19], ['KH6ZZP', 'BL11', 'Hawaii', -23],
    ['N0ZZQ', 'DN70', 'United States', 2], ['W8ZZR', 'EN80', 'United States', -4], ['K4ZZS', 'EM95', 'United States', -9], ['W5ZZT', 'EM20', 'United States', -13],
  ];
  RX.forEach(([c, g, dx, snr], i) => {
    ins.run('N0CALL', c, g, 14_075_000 + i * 37, '20M', 'FT8', snr, now - 60 - i * 70, dx);
    if (i % 3 === 0) ins.run('N0CALL', c, g, 7_075_000 + i * 41, '40M', 'FT8', snr - 3, now - 900 - i * 50, dx);
  });
  pskState.okAt = new Date().toISOString();
}
// A stored SWR sweep of 20 m for the Tune page.
log.setState('tune.20M', JSON.stringify({ at: '2025-06-14T17:55:00Z', band: '20M', mode: 'RTTY', watts: 10, warnings: [],
  points: [[14000000, 1.9], [14058000, 1.6], [14117000, 1.35], [14175000, 1.2], [14233000, 1.3], [14292000, 1.55], [14350000, 1.85]].map(([freq, swr]) => ({ freq, swr, fwd: 9.6, alc: 0.05 })) }));
const server = createApp(cfg, log).listen(0, '127.0.0.1');
await new Promise((r) => server.once('listening', r));
const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

// Invented station gear (made-up model names) through the same import route a real seed uses.
const gear = {
  antennas: [
    { name: 'Dipole', type: 'Fan dipole', bands: ['40m', '20m', '15m', '10m'], status: 'up', notes: '' },
    { name: 'Vertical', type: 'Dual-band vertical', bands: ['2m', '70cm'], status: 'up', notes: '' },
    { name: 'Loop', type: 'Small magnetic loop', bands: ['30m', '20m', '17m'], status: 'stored', notes: '' },
  ],
  rigs: [
    { name: 'Example 100', maker: 'Example', model: 'EX-100', kind: 'transceiver', bands: ['80m', '40m', '20m', '15m', '10m', '6m', '2m', '70cm'],
      modes: ['SSB', 'CW', 'AM', 'FM'], maxPower: 100, channels: 500, control: 'rigctld', rigctld: '', preset: { antenna: 'Dipole', power: 100 }, active: true, sort: 1 },
    { name: 'Sample 2', maker: 'Sample', model: 'SM-2', kind: 'transceiver', bands: ['2m'], modes: ['FM', 'SSB', 'CW'], maxPower: 25,
      channels: 99, control: 'manual', rigctld: '', preset: { antenna: 'Vertical', power: 25 }, sort: 2 },
    { name: 'Demo Boatanchor', maker: 'Demo', model: 'DB-1', kind: 'transceiver', bands: ['80m', '40m', '20m', '15m', '10m'], modes: ['SSB', 'CW'],
      maxPower: 100, control: 'manual', rigctld: '', notes: 'Tube rig, no CAT.', sort: 3 },
  ],
  memories: [
    { name: 'Calling FM', freq: 146.52, mode: 'FM', group: 'Simplex' },
    { name: 'Club repeater', freq: 147.0, mode: 'FM', offset: 0.6, tone: 100, group: 'Repeaters' },
    { name: 'APRS', freq: 144.39, mode: 'FM', group: 'Digital' },
    { name: 'Weather 1', freq: 162.55, mode: 'FM', group: 'Weather' },
  ],
};
const gr = await fetch(`${base}/api/rigs/import`, { method: 'POST', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: JSON.stringify(gear) });
if (!gr.ok) throw new Error(`rig import: ${gr.status} ${await gr.text()}`);

// A VHF contest under way: invented calls and grids, logged through the API like the Contest screen does.
const post = (path: string, body: unknown) => fetch(base + path, { method: 'POST', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: JSON.stringify(body) }).then((r) => r.json() as Promise<{ id: number }>);
const cs = await post('/api/contest/sessions', { def: 'ARRL-VHF', title: 'ARRL June VHF Contest', sent: { grid: 'DM79' }, category: { operator: 'SINGLE-OP', power: 'LOW', mode: 'MIXED' } });
const VQ: [string, number, string, string][] = [
  ['K0ZZA', 50313, 'FT8', 'DM78'], ['N0ZZB', 50125, 'USB', 'DN70'], ['W7ZZC', 50313, 'FT8', 'DN61'], ['K0ZZD', 144174, 'FT8', 'DN80'],
  ['N0ZZB', 144200, 'USB', 'DN70'], ['W0ZZE', 50125, 'USB', 'DM79'], ['K4ZZF', 50313, 'FT8', 'EM66'], ['VE3ZZG', 50313, 'FT8', 'FN03'],
  ['W5ZZH', 50313, 'FT8', 'EM12'], ['K0ZZA', 144200, 'USB', 'DM78'], ['N8ZZJ', 50313, 'FT8', 'EN91'], ['W1ZZK', 50313, 'FT8', 'FN42'],
  ['K0ZZL', 432100, 'USB', 'DM79'], ['N0ZZM', 50313, 'FT8', 'EN35'], ['W0ZZE', 50126, 'USB', 'DM79'],
];
for (const [i, [call, freq, mode, grid]] of VQ.entries())
  await post(`/api/contest/sessions/${cs.id}/qsos`, { call, freq, mode, rcvd: { grid }, ts: new Date(Date.parse(NOW) - (VQ.length - i) * 4 * 60_000).toISOString() });

// Paper cards on the invented log: queue the suggested ones, mail two, one reply arrived.
const sugg = await fetch(base + '/api/qsl/suggest').then((r) => r.json() as Promise<{ qsoId: number; reason: string }[]>);
const qc: { id: number }[] = [];
const recentJ = await fetch(base + '/api/qsos?limit=40').then((r) => r.json() as Promise<{ id: number }[] | { rows: { id: number }[] }>);
const recent = { rows: Array.isArray(recentJ) ? recentJ : recentJ.rows };
const cardPick = [...sugg.map((x) => ({ qsoId: x.qsoId, reason: x.reason })), ...recent.rows.filter((_, i) => i % 7 === 3).map((r) => ({ qsoId: r.id, reason: 'Asked for a card' }))].slice(0, 6);
for (const x of cardPick) qc.push(await post('/api/qsl/cards', x));
if (qc.length >= 3) {
  await post('/api/qsl/cards/sent', { ids: [qc[0]!.id, qc[1]!.id], at: new Date(Date.parse(NOW) - 40 * 86_400_000).toISOString() });
  await fetch(`${base}/api/qsl/cards/${qc[0]!.id}`, { method: 'PUT', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: JSON.stringify({ rcvd: { at: new Date(Date.parse(NOW) - 3 * 86_400_000).toISOString() } }) });
}

const { chromium } = await import('playwright');
const browser = await chromium.launch();
const out = new URL('../docs/screenshots/web/', import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const firstQso = (log.qsos({ station: 'home', limit: 1 })[0])!.id;
const PAGES: [string, string][] = [
  ['operate', '/'], ['digital', '/digital'], ['contest', '/contest'], ['logbook', '/logbook'], ['qso', `/qso/${firstQso}`],
  ['qsl', '/qsl'], ['awards', '/awards'], ['rigs', '/rigs'], ['memories', '/memories'], ['scanner', '/scanner'],
  ['antenna-lab', '/antenna-lab'], ['stations', '/stations'], ['spots', '/spots'], ['satellites', '/satellites'], ['nets', '/nets'], ['rules', '/rules?s=97.221'], ['tune', '/tune'],
];
// Crops of single cards for the README's feature list: [file, path, card selector, Digital in Advanced view].
const CROPS: [string, string, string, boolean][] = [
  ['digital-activity', '/digital', 'section[aria-label="Band activity"]', false], ['digital-qso', '/digital', 'section[aria-label="Current QSO"]', false],
  ['digital-advanced', '/digital', 'main', true], ['heard-by', '/spots', 'section[aria-label="Heard by"]', false],
  ['tune-sweep', '/tune', '[data-shot="tune"]', false], ['awards-was', '/awards', 'section[aria-label="Worked All States"]', false],
];
const errors: string[] = [];
for (const [name, path] of PAGES) {
  for (const [suffix, width, height] of [['', 1440, 960], ['-phone', 390, 844]] as const) {
    if (suffix && !['operate', 'logbook', 'stations'].includes(name)) continue;
    const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1, permissions: ['notifications'] });
    await page.clock.setFixedTime(new Date(NOW));
    // Fonts come from Google; block them so the system fallback renders the same on every run.
    await page.route(/fonts\.(googleapis|gstatic)\.com/, (r) => r.abort());
    page.on('pageerror', (e) => errors.push(`${path}: ${e.message}`));
    // Digital polls every half second, so the network is never idle there
    await page.goto(base + path, { waitUntil: path === '/digital' ? 'load' : 'networkidle' });
    await page.waitForTimeout(path === '/digital' ? 2000 : 300);
    await page.screenshot({ path: join(out, `${name}${suffix}.png`) });
    await page.close();
  }
}
for (const [name, path, sel, advanced] of CROPS) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 1100 }, deviceScaleFactor: 1, permissions: ['notifications'] });
  await page.clock.setFixedTime(new Date(NOW));
  await page.route(/fonts\.(googleapis|gstatic)\.com/, (r) => r.abort());
  if (advanced) await page.addInitScript(() => localStorage.setItem('digital.advanced', '1'));
  page.on('pageerror', (e) => errors.push(`${path}: ${e.message}`));
  await page.goto(base + path, { waitUntil: path === '/digital' ? 'load' : 'networkidle' });
  await page.waitForTimeout(path === '/digital' ? 2000 : 400);
  const el = page.locator(sel).first();
  if (!(await el.count())) errors.push(`${name}: no ${sel}`);
  else await el.screenshot({ path: join(out, `${name}.png`) });
  await page.close();
}
await browser.close();
server.close();
rmSync(tmp, { recursive: true, force: true });
if (errors.length) { console.error(errors.join('\n')); process.exit(1); }
console.log(`wrote ${out}`);
