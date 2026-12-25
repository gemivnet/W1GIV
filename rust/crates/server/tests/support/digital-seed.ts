// Contract test support: an invented log for the Digital page's advice (tests/digital_contract.rs), and the list of
// questions both sides are asked.
//
//   tsx rust/crates/server/tests/support/digital-seed.ts <dir> [messages]
//
// Writes <dir>/w1giv.sqlite, <dir>/stations.yaml and <dir>/ops.json. Everything is invented (N0CALL and made-up
// calls, grids picked from a list). Never run on a real log.

import { mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const dir = resolve(process.argv[2]!);
mkdirSync(dir, { recursive: true });
const { Log } = await import(join(root, 'src/db.ts'));
const { parseStations } = await import(join(root, 'src/config.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));
const { ensureRefColumns } = await import(join(root, 'src/features/psk.ts'));
const { read } = await import(join(root, 'src/features/digital/messages.ts'));

export const STATIONS = `callsign: N0CALL
stations:
  - id: home
    name: Home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: CO
    cq_zone: 4
    itu_zone: 7
    upload: true
    tqsl_location: Home
  - id: old
    name: Old (archive)
    grid: FN42aa
    to: 2023-12-31
    dxcc: 291
    state: MA
    cq_zone: 5
    itu_zone: 8
    archive: true
  - id: cabin
    name: Cabin
    grid: DN70
    from: 2023-01-01
    to: 2023-12-31
    dxcc: 291
    state: WY
    upload: true
    tqsl_location: Cabin
`;
writeFileSync(join(dir, 'stations.yaml'), STATIONS);
const log = new Log(join(dir, 'w1giv.sqlite'), parseStations(STATIONS));
applySchemas(log);
ensureRefColumns(log);
const db = log.db;

let seed = 11;
const rnd = () => ((seed = (seed * 48271) % 2147483647) / 2147483647);
const int = (n: number) => Math.floor(rnd() * n);
const any = <T,>(xs: readonly T[]) => xs[int(xs.length)]!;
const HOUR = 3600_000, DAY = 24 * HOUR;
/** The moment of the questions. */
const NOW = Date.parse('2026-06-15T18:00:00Z');
const MESSAGES = Number(process.argv[3] ?? 40_000);

const GRIDS = ['DM79', 'DN70', 'EM29', 'DM65', 'CN87', 'DM04', 'EN34', 'EM12', 'FN42', 'FN20', 'EL96', 'EN82', 'FN03', 'DO33', 'CN89', 'BP51', 'BL11', 'IO91', 'JO31', 'JN58', 'PM95', 'QF56', 'GG66', 'RF70', 'KP20', 'FK68', 'EK09'];
const L = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';
const PFX = ['K', 'W', 'N', 'KD', 'KL7', 'KH6', 'VE3', 'VE7', 'G', 'DL', 'JA', 'VK', 'PY', 'ZL', 'KP4', 'EA', 'F', 'I', 'UA', 'LU'];
const call = () => { const p = any(PFX); return `${p}${/\d$/.test(p) ? '' : int(10)}${any([...L])}${any([...L])}${rnd() < 0.5 ? any([...L]) : ''}`; };
const stationsFar = Array.from({ length: 900 }, () => ({ call: call(), grid: any(GRIDS) }));
stationsFar.push({ call: 'W1AW/4', grid: 'EL96' }, { call: 'K1ABC/P', grid: 'FN42' }, { call: 'VE3/K1ABC', grid: 'FN03' });
const BANDS = ['20M', '40M', '15M', '6M', '80M', '60M'] as const;
const DIAL: Record<string, number> = { '20M': 14_074_000, '40M': 7_074_000, '15M': 21_074_000, '6M': 50_313_000, '80M': 3_573_000, '60M': 5_357_000 };
const ME = 'N0CALL';
const report = () => `${rnd() < 0.6 ? '-' : '+'}${String(int(22)).padStart(2, '0')}`;
const ymd = (ms: number) => new Date(ms).toISOString().slice(0, 10).replace(/-/g, '');
const hms = (ms: number) => new Date(ms).toISOString().slice(11, 19).replace(/:/g, '');

db.exec('BEGIN');

// --- the log
const STATES = ['CO', 'WY', 'TX', 'CA', 'NY', 'FL', 'WA', 'OH', 'AK', 'HI', 'ME', 'AZ', ''];
for (let i = 0; i < 2500; i++) {
  const who = stationsFar[int(stationsFar.length - (i % 7 ? 300 : 0))]!;
  const which = i % 11 === 0 ? 'old' : i % 13 === 0 ? 'cabin' : 'home';
  const t = which === 'home' ? NOW - HOUR - int(880) * DAY : which === 'old' ? Date.parse('2022-03-01T00:00:00Z') + int(600) * DAY : Date.parse('2023-02-01T00:00:00Z') + int(300) * DAY;
  const band = any(BANDS), grid = rnd() < 0.8 ? who.grid : '';
  const state = rnd() < 0.5 ? any(STATES) : '';
  log.addQso({
    CALL: who.call, QSO_DATE: ymd(t), TIME_ON: hms(t), BAND: band.toLowerCase(), MODE: i % 5 === 0 ? 'SSB' : i % 9 === 0 ? 'CW' : 'FT8', FREQ: (DIAL[band]! / 1e6).toFixed(6),
    STATION_CALLSIGN: ME, MY_GRIDSQUARE: which === 'old' ? 'FN42aa' : which === 'cabin' ? 'DN70' : 'DM79wa', ...(grid ? { GRIDSQUARE: grid } : {}), ...(state ? { STATE: state } : {}),
    ...(i % 97 === 5 ? { APP_W1GIV_BUSTED: 'Y' } : {}), ...(i % 203 === 0 ? { DXCC: '291' } : {}),
  }, 'wsjtx', { noMerge: true });
}
db.exec("UPDATE qsos SET lotw_qsl = 1 WHERE id % 3 = 0");
// (not qrz_status: opening a log with no QRZ key sets it again)
db.exec("UPDATE qsos SET qrz_confirmed_at = '2026-01-01T00:00:00Z' WHERE id % 4 = 0 OR id % 10 = 0");

// --- callbook and LoTW's list
const look = db.prepare('INSERT OR REPLACE INTO lookup_cache (call, source, at, found, data) VALUES (?, ?, ?, ?, ?)');
for (let i = 0; i < 400; i++) {
  const who = stationsFar[i * 2]!;
  look.run(who.call, i % 3 ? 'qrz' : 'callook', '2026-06-01T00:00:00Z', i % 17 === 0 ? 0 : 1, JSON.stringify({ fields: { state: any(STATES), grid: who.grid + (i % 2 ? 'aa' : ''), ...(i % 4 === 0 ? { dxcc: 291 } : {}), name: i % 50 === 0 ? '\ud83d' : 'Sample' } }));
}
const lotw = db.prepare('INSERT OR REPLACE INTO digital_lotw (call, last) VALUES (?, ?)');
for (let i = 0; i < stationsFar.length; i += 2) lotw.run(stationsFar[i]!.call, rnd() < 0.25 ? '2024-02-03' : '2026-06-01');
lotw.run('K1ABC', '2026-05-05');
log.setState('digital.lotw.at', '2026-06-10T00:00:00.000Z');

// --- messages and transmissions
const msg = db.prepare('INSERT OR IGNORE INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const tx = db.prepare('INSERT OR IGNORE INTO perf_tx (start, end, band, freq, mode, msg, watts, fwd, swr, swr_peak, alc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)');
const rx = db.prepare('INSERT OR IGNORE INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
const rep = db.prepare('INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const rtx = db.prepare('INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const say = (at: number, band: string, message: string, mode = 'FT8') => {
  const r = read(message, '');
  msg.run(at, band, DIAL[band]!, 200 + int(2500), mode, -int(22), message, r.from, r.to);
  if (r.from) rx.run(at, band, DIAL[band]! + int(2500), mode, r.from, '', -int(22), rnd() * 0.4);
};

// the band's own traffic over 90 days, with the usual hours of some stations
for (let i = 0; i < MESSAGES; i++) {
  const a = stationsFar[int(stationsFar.length)]!, b = stationsFar[int(stationsFar.length)]!;
  const back = i % 3 === 0 ? int(2 * DAY) : int(90 * DAY);
  const at = Math.floor((NOW - back) / 15_000) * 15_000;
  const band = back < 2 * DAY ? any(['20M', '40M'] as const) : any(BANDS);
  const kind = int(10);
  say(at, band, kind < 4 ? `CQ ${a.call} ${a.grid}` : kind === 4 ? `CQ DX ${a.call} ${a.grid}` : kind === 5 ? `${b.call} ${a.call} ${a.grid}` : kind === 6 ? `${b.call} ${a.call} ${report()}` : kind === 7 ? `${b.call} ${a.call} R${report()}` : kind === 8 ? `${b.call} ${a.call} RR73` : `${b.call} ${a.call} 73`);
}
// one station that is on at the same hours day after day, and one at every hour
for (let d = 1; d < 9; d++) {
  for (const h of [13, 14]) say(NOW - d * DAY - (18 - h) * HOUR, '20M', `CQ ${stationsFar[900]!.call} EL96`);
  for (let h = 0; h < 24; h++) say(NOW - d * DAY - h * HOUR, '15M', `CQ ${stationsFar[901]!.call} FN42`);
}

/** One run of our calls to a station, ending the way `how` says. Returns the call. */
const HOWS = ['worked', 'worked-qso', 'pending', 'busy', 'instead', 'already', 'cq', 'cq2', 'heardcq', 'silent', 'tail', 'tail-silent', 'faded', 'gone', 'dropped', 'txoff', 'nowatts', 'swr', 'badnotice', 'short', 'report-only', 'they-called', 'both-nolog', 'roger-wait', 'busted'] as const;
type How = (typeof HOWS)[number];
const notices: { at: string; text: string; level?: 'warn' | 'bad' }[] = [];
function run(who: { call: string; grid: string }, band: string, t: number, how: How, mode = 'FT8') {
  const P = mode === 'FT4' ? 7500 : 15_000;
  t = Math.floor(t / P) * P;
  const c = who.call, other = stationsFar[int(600)]!.call;
  const freq = DIAL[band]! + 1200;
  const send = (at: number, text: string, extra: { fwd?: number | null; swr?: number; len?: number } = {}) =>
    tx.run(at, at + (extra.len ?? (mode === 'FT4' ? 4480 : 12_640)), band, freq, mode, text, 50, extra.fwd === undefined ? 30 + rnd() * 20 : extra.fwd, extra.swr ?? 1.2 + rnd(), 2.0, 10);
  const hear = (at: number, text: string) => say(at, band, text, mode);
  if (how === 'tail' || how === 'tail-silent') hear(t - P, `${other} ${c} RR73`);
  else if (how === 'already') { hear(t - 3 * P, `${other} ${c} -05`); }
  else if (rnd() < 0.7) hear(t - P, `CQ ${c} ${who.grid}`);
  if (how === 'they-called') hear(t - P, `${ME} ${c} ${who.grid}`);
  const first = how === 'they-called' ? `${c} ${ME} -09` : `${c} ${ME} DM79`;
  const extra = how === 'nowatts' ? { fwd: 0 } : how === 'swr' ? { swr: 4.2 } : how === 'short' ? { len: 3000 } : {};
  const n = how === 'cq2' ? 3 : how === 'worked' || how === 'worked-qso' ? 1 + int(3) : 1;
  for (let i = 0; i < n; i++) send(t + i * 2 * P, first, extra);
  const last = t + (n - 1) * 2 * P;
  const after = last + P;
  switch (how) {
    case 'worked': case 'worked-qso': case 'busted': case 'pending': case 'both-nolog': case 'roger-wait': {
      hear(after, `${ME} ${c} -12`);
      send(after + P, `${c} ${ME} R-09`, extra);
      hear(after + 2 * P, `${ME} ${c} RR73`);
      if (how !== 'roger-wait') send(after + 3 * P, `${c} ${ME} 73`);
      const end = after + 3 * P;
      if (how === 'worked' || how === 'worked-qso' || how === 'busted') { const q = log.addQso({ CALL: c, QSO_DATE: ymd(after), TIME_ON: hms(after), BAND: band.toLowerCase(), MODE: 'FT8', FREQ: (DIAL[band]! / 1e6).toFixed(6), STATION_CALLSIGN: ME, MY_GRIDSQUARE: 'DM79wa', RST_SENT: '-09', RST_RCVD: '-12' }, 'wsjtx'); if (how === 'busted') log.markBusted(q!.id); }
      if (how === 'pending') db.prepare('INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES (?, ?, ?, ?, ?, ?)').run(new Date(end).toISOString(), 'WSJT-X', c, JSON.stringify({ CALL: c, BAND: band.toLowerCase(), MODE: 'FT8', QSO_DATE: ymd(after), TIME_ON: hms(after) }), 'Never decoded them', 'unheard');
      break;
    }
    case 'they-called': hear(after, `${ME} ${c} R-07`); send(after + P, `${c} ${ME} RR73`); break;
    case 'busy': hear(after, `${other} ${c} R-03`); break;
    case 'instead': hear(after, `${other} ${c} -03`); break;
    case 'already': hear(after, `${other} ${c} R-15`); break;
    case 'cq': hear(after, `CQ ${c} ${who.grid}`); break;
    case 'cq2': hear(after, `CQ ${c} ${who.grid}`); hear(after + 2 * P, `CQ ${c} ${who.grid}`); break;
    case 'heardcq': hear(after, `CQ ${c} ${who.grid}`); rep.run(ME, c, who.grid, freq, band.toLowerCase(), mode, -14, Math.floor(last / 1000) + 5, '291'); break;
    case 'silent': case 'tail-silent': break;
    case 'tail': hear(after, `${other} ${c} 73`); break;
    case 'faded': hear(after, `${ME} ${c} -15`); send(after + P, `${c} ${ME} R-10`); hear(after + 3 * P, `CQ ${other} EM29`); break;
    case 'gone': hear(after, `${ME} ${c} -15`); send(after + P, `${c} ${ME} R-10`); break;
    case 'dropped': hear(after, `${ME} ${c} -15`); send(after + P, `${c} ${ME} R-10`); hear(after + 2 * P, `CQ ${c} ${who.grid}`); if (rnd() < 0.5) hear(after + 4 * P, `CQ ${c} ${who.grid}`); break;
    case 'txoff': hear(after, `${ME} ${c} -15`); break;
    case 'badnotice': notices.push({ at: new Date(last + 1000).toISOString(), text: 'Stopped: the radio was tuned somewhere else. More words.', level: 'bad' }); break;
    case 'report-only': hear(after, `${ME} ${c} -15`); send(after + P, `${c} ${ME} R-10`); hear(after + 2 * P, `${ME} ${c} -15`); send(after + 3 * P, `${c} ${ME} R-10`); break;
    default: break;
  }
  return c;
}
// months of history for the chance of an answer
for (let i = 0; i < 700; i++) {
  const who = stationsFar[int(250)]!;
  run(who, any(['20M', '40M', '20M', '6M'] as const), NOW - 2 * HOUR - int(12 * DAY), any(HOWS), i % 9 === 0 ? 'FT4' : 'FT8');
}
// the last 40 minutes: one run of each kind, then contacts in every stage with the stations asked about
const recent: { call: string; grid: string; how: How; at: number }[] = [];
HOWS.forEach((how, i) => {
  const who = stationsFar[300 + i]!;
  const at = NOW - 44 * 60_000 + i * 100_000;
  run(who, '20M', at, how);
  recent.push({ ...who, how, at });
});
// who hears us
for (let i = 0; i < 1500; i++) {
  const who = rnd() < 0.5 ? stationsFar[300 + int(40)]! : stationsFar[int(stationsFar.length)]!;
  const sec = Math.floor((NOW - (i % 2 ? int(HOUR) : int(2 * DAY))) / 1000);
  const band = any(['20M', '40M', '20M'] as const);
  rep.run(ME, who.call, i % 7 ? who.grid : '', DIAL[band]! + int(2500), band.toLowerCase(), 'FT8', i % 13 ? -int(24) : null, sec, '291');
  rtx.run(sec, band, who.call, who.grid, `N${int(10)}NB${any([...L])}`, 'DM79aa', -int(22), 'FT8', DIAL[band]!);
}
for (let i = 0; i < 400; i++) rx.run(NOW - int(HOUR), any(BANDS), 14_075_000 + int(2000), 'FT8', stationsFar[int(300)]!.call, '', -int(20), 0.1);
// power: transmissions this month and reports near them
for (let i = 0; i < 60; i++) tx.run(NOW - 3 * DAY + i * 60_000, NOW - 3 * DAY + i * 60_000 + 12_640, '20M', 14_075_000, 'FT8', 'CQ N0CALL DM79', i % 2 ? 40 : 25, i % 2 ? 35 : 20, 1.3, 1.4, 5);
for (let i = 0; i < 40; i++) {
  const at = NOW - 40 * 60_000 + i * 60_000;
  tx.run(at, at + 12_640, '20M', 14_075_000, 'FT8', 'CQ N0CALL DM79', 25, 21, 1.3, 1.4, 5);
  rep.run(ME, `W${int(10)}PWR${any([...L])}`, any(GRIDS), 14_075_000, '20m', 'FT8', -24 + int(10), Math.floor(at / 1000) + 8, '291');
}
db.exec('COMMIT');

// --- the questions
const at = (ms: number) => new Date(ms).toISOString();
let seq = 100;
type Kind = 'cq' | 'cqdx' | 'us' | 'report' | 'rr73' | '73' | 'other' | 'grid';
const decode = (who: { call: string; grid: string }, kind: Kind, ago: number, extra: object = {}, band = '20M') => {
  const t = Math.floor((NOW - ago) / 15_000) * 15_000;
  const other = stationsFar[int(600)]!.call;
  const message = kind === 'cq' ? `CQ ${who.call} ${who.grid}` : kind === 'cqdx' ? `CQ DX ${who.call} ${who.grid}` : kind === 'us' ? `${ME} ${who.call} ${who.grid}` : kind === 'grid' ? `${ME} ${who.call} -07` : kind === 'report' ? `${ME} ${who.call} R-07` : kind === 'rr73' ? `${ME} ${who.call} RR73` : kind === '73' ? `${ME} ${who.call} 73` : `${other} ${who.call} -04`;
  return { seq: seq++, utc: hms(t), at: at(t), band, call: who.call, grid: kind === 'cq' || kind === 'cqdx' || kind === 'us' ? who.grid : null, message, snr: -int(22), dt: 0.1, df: 300 + int(2400), mode: '~', cq: kind === 'cq' || kind === 'cqdx', toMe: ['us', 'grid', 'report', 'rr73', '73'].includes(kind), lowConfidence: false, isNew: true, offAir: false, ...extra };
};
const status = (o: object = {}) => ({ dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: false, rxDf: 1500, txDf: 1500, deCall: ME, deGrid: 'DM79wa', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: null, config: '', txMessage: '', ...o });
const inst = (o: Record<string, unknown> = {}) => ({ id: 'WSJT-X', address: '127.0.0.1', port: 2237, version: '3.0.2', lastSeen: at(NOW - 2000), status: status(), decodes: [] as object[], logged: [] as object[], notices: notices.slice(-20), addressed: [] as object[], watchSince: NOW - DAY, ...o });

/** A band full of decodes of every kind. */
const busy = () => {
  const d: object[] = [];
  const kinds: Kind[] = ['cq', 'cqdx', 'us', 'grid', 'report', 'rr73', '73', 'other'];
  for (let i = 0; i < 90; i++) {
    const who = i < HOWS.length ? stationsFar[300 + i]! : stationsFar[int(stationsFar.length)]!;
    d.push(decode(who, i % 3 === 0 ? 'cq' : any(kinds), int(i % 4 ? 40_000 : 6 * 60_000), i % 11 === 0 ? { lowConfidence: true } : i % 13 === 0 ? { dupe: true } : i % 17 === 0 ? { moved: true } : i % 19 === 0 ? { noGrid: true } : i % 23 === 0 ? { isNew: false } : i % 29 === 0 ? { offAir: true } : i % 7 === 0 ? { notForMe: 'CQ for others' } : {}));
  }
  // never contacted: a country, a zone and a grid to be had
  for (const [i, who] of [{ call: 'ZS6AAA', grid: 'KG44' }, { call: '9V1ZZ', grid: 'OJ11' }, { call: 'VU2QQ', grid: 'MK82' }].entries()) d.push(decode(who, i === 2 ? 'us' : 'cq', 3000 + i * 1000));
  for (let i = 0; i < 8; i++) d.push(decode(stationsFar[int(900)]!, 'cq', int(20_000), {}, '40M'));
  return d;
};
const ops: Record<string, unknown>[] = [];
let now = NOW;
const advise = (i: object | null, need = '', o: object = {}) => ops.push({ op: 'advice', now: (now += 700), instance: i, need, ...o });
const full = busy();
const rig = { online: true, power: 24.6, freq: 14_074_000 };
advise(inst({ decodes: full }), '', { rig });
advise(inst({ decodes: full }), 'award', { rig });
advise(inst({ decodes: full }), 'grid,gridband', { rig: { ...rig, power: 50 } });
advise(inst({ decodes: full }), 'gridconfirm', { rig: { ...rig, power: 0 } });
advise(inst({ decodes: full }), 'gridband,nonsense', { rig: { ...rig, online: false } });
advise(inst({ decodes: full, status: status({ txEnabled: true, transmitting: true, txMessage: 'CQ N0CALL DM79' }) }), '', { rig, boost: true });
advise(inst({ decodes: full, status: status({ txEnabled: true, txMessage: 'CQ N0CALL DM79' }) }), 'award', { held: true });
advise(inst({ decodes: full, meter: { at: at(NOW), swr: 1.5, peakSwr: 2.6, fwd: 25, alc: 0, band: '20m' } }), '', { rig });
advise(inst({ decodes: full, bandSince: at(NOW - 30_000) }));
advise(inst({ decodes: full, lastSeen: at(NOW - 5 * 60_000) }));
advise(inst({ decodes: full, status: status({ dialHz: 7_074_000 }) }), '', { rig: { ...rig, freq: 7_074_000 } });
advise(inst({ decodes: full, status: status({ dialHz: 1_000 }) }));
advise(inst({ decodes: full, status: status({ deCall: '' }) }));
advise(inst({ decodes: [], status: null }));
advise(null);
advise(inst({ decodes: full.slice(0, 5), status: status({ mode: 'FT4' }), logged: [{ at: at(NOW - 60_000), call: stationsFar[300]!.call, band: '20m', mode: 'FT8', id: 1 }] }));
// a contact with each of the recent stations, as WSJT-X would show it at a few moments of it
for (const r of recent) {
  const t = Math.floor(r.at / 15_000) * 15_000;
  const mine = `${r.call} ${ME} ${r.how === 'they-called' ? '-09' : 'DM79'}`;
  const moments = [5_000, 20_000, 35_000, 50_000, 80_000, 200_000, 700_000];
  for (const [n, m] of moments.entries()) {
    const sent = db.prepare('SELECT msg FROM perf_tx WHERE start >= ? AND start <= ? ORDER BY start DESC LIMIT 1').get(t, t + m) as { msg: string } | undefined;
    const ds = [decode(r, n % 2 ? 'us' : 'cq', 0), decode(r, n % 3 ? 'report' : 'rr73', 0)].map((d) => ({ ...d, at: at(t + m - 8000), utc: hms(t + m - 8000) }));
    const variant = (n + recent.indexOf(r)) % 5;
    ops.push({
      op: 'advice', now: t + m, need: '',
      instance: inst({
        lastSeen: at(t + m - 1000), decodes: ds,
        status: status({ txEnabled: variant === 1 || variant === 2, transmitting: variant === 2, txMessage: sent?.msg ?? mine }),
        ...(variant === 3 ? { wait: { dx: r.call, since: t, until: t + m + 10_000, last: '', replied: false }, tries: { key: `${r.call}|1`, n: 2, stopped: false } } : {}),
        ...(variant === 4 ? { wait: { dx: r.call, since: t, until: t + m - 1, last: '', replied: true }, txAcc: { start: t + m - 3000, band: '20M', freq: 14_075_200, mode: 'FT8', msg: mine.toLowerCase(), watts: 50, swr: [], fwd: [], alc: [] } } : {}),
      }),
    });
  }
}
// questions at the end, with everything settled
now = NOW + 60_000;
advise(inst({ decodes: full }), '', { rig });
now = NOW + 90_000;
advise(inst({ decodes: full }), 'award,grid', { rig });
for (const days of ['1', '7', '30', '400', 'x', '0']) ops.push({ op: 'review', now: now + 1000, instance: inst(), days });
ops.push({ op: 'review', now: now + 2000, instance: null, days: '14' });
// each recent station calling CQ again a while after our last try: given up on for 20 minutes, then suggested again
for (const r of recent) {
  for (const later of [3 * 60_000, 25 * 60_000]) {
    const t = r.at + later;
    ops.push({ op: 'advice', now: t, need: '', instance: inst({ lastSeen: at(t - 1000), decodes: [{ ...decode(r, 'cq', 0), at: at(t - 8000), utc: hms(t - 8000) }] }) });
  }
}
// logging by hand: every recent contact, and some that cannot be
for (const c of [...recent.map((r) => r.call), 'nonsense', 'K1ABC', '', ' k9zz ']) {
  ops.push({ op: 'log', now: NOW - 3 * 60_000, instance: inst({ decodes: [decode({ call: c, grid: 'EM29' }, 'us', 0)] }), call: c });
}
// just after each was over: already in the log, held for review, or still to be logged
for (const r of recent) ops.push({ op: 'log', now: r.at + 4 * 60_000, instance: inst({ decodes: [] }), call: r.call });
ops.push({ op: 'log', now: NOW, instance: null, call: recent[0]!.call });
// what WSJT-X never logged
for (const [n, r] of recent.entries()) {
  const t = NOW - 5 * 60_000;
  ops.push({ op: 'finished', now: NOW, instance: inst({ addressed: [{ call: r.call, band: '20M', at: t, utc: hms(t), snr: -5, message: n % 4 === 3 ? `${ME} ${r.call} -05` : `${ME} ${r.call} ${any(['RR73', 'RRR', '73'])}` }] }) });
}
advise(inst({ decodes: full }), '', { rig });
writeFileSync(join(dir, 'ops.json'), JSON.stringify({ now: NOW, ops }));
markSchema(db);
db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
log.close();
console.log(JSON.stringify({ messages: MESSAGES, ops: ops.length }));
process.exit(0);
