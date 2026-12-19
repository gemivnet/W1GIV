// A whole station to try things on, with nothing real behind it: the app on a scratch database, a simulated WSJT-X
// (decodes, replies, sequencing, logging) on its UDP link and a simulated radio (rigctld). Nothing is transmitted and
// no outside feed is started.  npx tsx scripts/dev.ts [port]   then open http://127.0.0.1:<port>/digital
// Control (GET on port+1): /log every transmission and why; /radio/off, /radio/on; /reset. Stations, by what they do:
//   K9ZZA, VE3ZZG answer and finish; JA1ZZC hears nothing; DL1ZZB answers someone else; EA5ZZE answers, then fades;
//   W8ZZD answers, goes quiet for 4 periods, then sends an R-report again; G4ZZF calls us.
import { mkdtempSync } from 'node:fs';
import { createServer as http } from 'node:http';
import { createServer as tcp, type Socket } from 'node:net';
import { createSocket } from 'node:dgram';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const port = Number(process.argv[2] ?? 5871), udp = port + 2000, rigPort = port + 1000;
for (const k of Object.keys(process.env)) if (/^(QRZ_|LOTW_|TQSL_|P12_|KUMA_|W1GIV_|SATS_|CLUBLOG_TOKEN|HAMQTH_(API_KEY|USERNAME|PASSWORD)|WRL_API_KEY)/.test(k)) delete process.env[k];
const tmp = mkdtempSync(join(tmpdir(), 'w1giv-dev-'));
Object.assign(process.env, { W1GIV_POTA: '0', W1GIV_DXCLUSTER: 'off', W1GIV_CTY_URL: 'off', W1GIV_CALLOOK: 'off', W1GIV_PSK: 'off', W1GIV_WSJTX_PORT: String(udp),
  W1GIV_DATA: tmp, W1GIV_STATIONS: new URL('../test/fixtures/stations.yaml', import.meta.url).pathname, TQSLDIR: join(tmp, 'tqsl') });
const { loadConfig } = await import('../src/config.ts');
const { Log } = await import('../src/db.ts');
const { applySchemas } = await import('../src/features/index.ts');
const { createApp } = await import('../src/server.ts');
const { encode, parse, Reader, T, wsjtx } = await import('../src/features/wsjtx.ts');
const { liveStation } = await import('../src/stations.ts');
const cfg = loadConfig(), log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);
log.setState('psk.upload', 'off'); // invented decodes must never reach PSK Reporter
const home = liveStation(cfg.stations)!, ME = home.callsign, GRID = home.grid.slice(0, 4);
wsjtx.start!(cfg, log);
(await import('../src/features/boost.ts')).boost.start!(cfg, log);
(await import('../src/features/noise.ts')).noise.start!(cfg, log);
createApp(cfg, log).listen(port, '127.0.0.1');
const J = { 'content-type': 'application/json', 'x-w1giv': '1' };
const base = `http://127.0.0.1:${port}`;

// ── the radio ──
let freq = 14_074_000, ptt = false, radioOn = true;
const socks = new Set<Socket>();
let tuner = '1';
const level: Record<string, string> = { STRENGTH: '-20', RFPOWER: '0.30', SWR: '1.4', RFPOWER_METER_WATTS: '28', RFPOWER_METER: '0.28', ALC: '0.2', PREAMP: '0', ATT: '0' };
/** Invented S-meter readings for the Noise page: noise falling with frequency, broadcasters, and FT8 signals in the period. */
function simStrength(): number {
  const mhz = freq / 1e6, jitter = ((freq / 5000) * 7919) % 5;
  const floor = -8 - 22 * Math.log10(mhz) + jitter;
  const bc = [[5.9, 6.2], [7.2, 7.45], [9.4, 9.9], [11.6, 12.1], [15.1, 15.8], [17.48, 17.9], [21.45, 21.85]].some(([a, b]) => mhz >= a! && mhz <= b!);
  if (bc && (freq / 5000) % 3 < 1) return Math.round(10 + jitter * 3);
  const t = Date.now() % 15_000, ft8 = [1.84, 3.573, 7.074, 10.136, 14.074, 18.1, 21.074, 24.915, 28.074].some((f) => Math.abs(mhz - f) < 0.003);
  return Math.round(ft8 && t > 500 && t < 13_100 ? 15 : floor);
}
// the PC helper's receive audio (invented): the noise under the S-meter's floor still moves, and AGC flattens it above S5
let audioT = Date.now();
setInterval(() => {
  const blocks: number[][] = [];
  for (; audioT + 50 <= Date.now(); audioT += 50) {
    const mhz = freq / 1e6, n = -8 - 22 * Math.log10(mhz) + ((audioT / 50) % 7) * 0.3, agc = n > -24 ? -24 + (n + 24) * 0.25 : n;
    blocks.push([audioT, ptt ? -140 : Math.round((-62 + agc) * 10) / 10, -30, -20]);
  }
  void fetch(`${base}/api/noise/audio`, { method: 'POST', headers: J, body: JSON.stringify({ sent: Date.now(), device: 'Microphone (Example Audio)', blocks }) }).catch(() => {});
}, 1000);
const rig = tcp((s) => {
  if (!radioOn) { s.destroy(); return; }
  socks.add(s); s.on('close', () => socks.delete(s)); s.on('error', () => {});
  let buf = ''; s.setEncoding('utf8');
  s.on('data', (d: string) => {
    buf += d; let i;
    while ((i = buf.indexOf('\n')) >= 0) {
      const [c, ...a] = buf.slice(0, i).trim().replace(/^\+/, '').split(' '); buf = buf.slice(i + 1);
      const ok = (name: string, body = '') => s.write(`${name}:\n${body}RPRT 0\n`);
      if (c === 'f') ok('get_freq', `Frequency: ${freq}\n`); else if (c === 'm') ok('get_mode', 'Mode: PKTUSB\nPassband: 3000\n');
      else if (c === 't') ok('get_ptt', `PTT: ${ptt ? 1 : 0}\n`); else if (c === 'F') { freq = Number(a[0]); ok('set_freq'); } else if (c === 'M') ok('set_mode');
      else if (c === 'L') { level[a[0]!] = a[1]!; ok('set_level'); } else if (c === 'U' && a[0] === 'TUNER') { tuner = a[1]!; ok('set_func'); } else if (c === 'u' && a[0] === 'TUNER') s.write(`get_func: TUNER\n${tuner}\nRPRT 0\n`); else if (c === 'T') { note(`RADIO KEYED OVER CAT: T ${a[0]}`); ok('set_ptt'); }
      else if (c === 'l' && a[0] === 'STRENGTH') s.write(`get_level: STRENGTH\n${ptt ? -54 : simStrength()}\nRPRT 0\n`);
      else if (c === 'l') s.write(level[a[0]!] !== undefined ? `get_level: ${a[0]}\n${level[a[0]!]}\nRPRT 0\n` : `get_level: ${a[0]}\nRPRT -11\n`);
      else s.write(`${c}:\nRPRT -11\n`);
    }
  });
}).listen(rigPort, '127.0.0.1');
void rig;
await fetch(`${base}/api/rigs/import`, { method: 'POST', headers: J, body: JSON.stringify({
  antennas: [{ name: 'Dipole', type: 'Wire', bands: ['40m', '20m', '15m', '10m'], status: 'up', notes: '' }, { name: 'Vertical', type: 'Vertical', bands: ['2m', '70cm'], status: 'up', notes: '' }],
  rigs: [{ name: 'Example 100', maker: 'Example', model: 'EX-100', kind: 'transceiver', bands: ['80m', '40m', '20m', '15m', '10m', '2m'], modes: ['SSB', 'CW', 'DATA'], maxPower: 100, control: 'rigctld', rigctld: '', preset: { antenna: 'Dipole', power: 30 }, active: true, sort: 1 },
    { name: 'Old Tube Rig', maker: 'Demo', model: 'DB-1', kind: 'transceiver', bands: ['40m', '20m'], modes: ['SSB', 'CW'], maxPower: 100, control: 'manual', rigctld: '', sort: 2 }] }) });
log.db.prepare("UPDATE rigs_rigs SET rigctld = ? WHERE name = 'Example 100'").run(`127.0.0.1:${rigPort}`);
// who heard us lately, as PSK Reporter would say
for (const [c, g, ago, r] of [['K9ZZA', 'EN51', 6, -12], ['W8ZZD', 'EN82', 22, -18], ['DL9ZZR', 'JO30', 9, -19]] as const)
  log.db.prepare('INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at) VALUES (?,?,?,?,?,?,?,?)').run(ME, c, g, 14075300, '20m', 'FT8', r, Math.floor(Date.now() / 1000) - ago * 60);
for (const [c, d, b, m, g] of [['K9ZZA', '20261120', '40M', 'FT8', 'EN51'], ['F5ZZX', '20261121', '20M', 'FT8', 'JN18'], ['W1ZZK', '20261201', '20M', 'FT8', 'FN42'], ['VE3ZZG', '20261203', '20M', 'FT4', 'FN03']] as const)
  log.addQso({ CALL: c, QSO_DATE: d, TIME_ON: '150000', BAND: b, MODE: m, GRIDSQUARE: g, STATION_CALLSIGN: ME, MY_GRIDSQUARE: home.grid, RST_SENT: '-08', RST_RCVD: '-12' }, 'dev');

// ── the stations on the air ──
type Kind = 'good' | 'deaf' | 'busy' | 'fade' | 'late' | 'caller';
interface Stn { call: string; grid: string; df: number; snr: number; parity: 0 | 1; kind: Kind; say: string | null; quiet: number; worked: boolean }
const cast = (): Stn[] => ([['K9ZZA', 'EN51', 640, -6, 0, 'good'], ['VE3ZZG', 'FN03', 910, -11, 1, 'good'], ['JA1ZZC', 'PM95', 1240, -17, 0, 'deaf'], ['DL1ZZB', 'JO31', 1510, -14, 1, 'busy'],
  ['EA5ZZE', 'IM98', 1790, -15, 0, 'fade'], ['W8ZZD', 'EN82', 2050, -9, 1, 'late'], ['G4ZZF', 'IO91', 2330, -12, 0, 'caller']] as const).map(([call, grid, df, snr, parity, kind]) => ({ call, grid, df, snr, parity, kind, say: null, quiet: 0, worked: false }));
let stns = cast();

// ── WSJT-X ──
const ID = 'WSJT-X', sock = createSocket('udp4');
const w = { txEnabled: false, transmitting: false, dxCall: '', dxGrid: '', msg: '', parity: 0 as 0 | 1, sentCount: 0, rprt: '', final: false, txDf: 1300, hold: false };
const txLog: { at: string; text: string }[] = [];
const note = (text: string) => { txLog.push({ at: new Date().toISOString(), text }); if (txLog.length > 500) txLog.shift(); console.log(text); };
const send = (b: Buffer) => sock.send(b, udp, '127.0.0.1');
const snr = (x: number) => (x < 0 ? '-' : '+') + String(Math.abs(x)).padStart(2, '0');
const status = () => send(encode.status(ID, { dialHz: radioOn ? freq : 0, mode: 'FT8', dxCall: w.dxCall, report: '-10', txMode: 'FT8', txEnabled: w.txEnabled, transmitting: w.transmitting, decoding: false,
  rxDf: 1500, txDf: w.txDf, deCall: ME, deGrid: GRID, dxGrid: w.dxGrid, txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: 'Default', txMessage: w.msg }));
const seen = new Map<string, Stn>();
/** What WSJT-X would send next after hearing `text` from a station. */
function next(text: string, s: Stn): string | null {
  const last = text.split(' ').at(-1)!;
  if (text.startsWith('CQ ')) return `${s.call} ${ME} ${GRID}`;
  if (/^R[+-]\d\d$/.test(last)) return `${s.call} ${ME} RR73`;
  if (/^[+-]\d\d$/.test(last)) return `${s.call} ${ME} R${snr(s.snr)}`;
  if (/^(RR73|RRR)$/.test(last)) return `${s.call} ${ME} 73`;
  if (last === '73') return null;
  return `${s.call} ${ME} ${snr(s.snr)}`;
}
sock.on('message', (b) => {
  const r = new Reader(b); r.u32(); r.u32(); const kind = r.u32(); r.str();
  if (kind === T.Reply) {
    const t = r.time(); r.i32(); r.f64(); const df = r.u32(); r.str(); const text = r.str(), s = seen.get(text);
    note(`SITE -> Reply to "${text}"`);
    if (!s) { note('  ignored: not in this band activity'); return; }
    if (!w.hold) w.txDf = df; // as WSJT-X does without Hold Tx Freq
    const m = next(text, s); if (!m) { note('  nothing to send'); return; }
    Object.assign(w, { txEnabled: true, dxCall: s.call, dxGrid: s.grid, msg: m, parity: (1 - (Math.floor(t / 15000) % 2)) as 0 | 1, final: / 73$/.test(m) });
  } else if (kind === T.HaltTx) { note(`SITE -> Halt TX (autoOnly ${r.bool()})`); w.txEnabled = false; w.transmitting = ptt = false; }
  else if (kind === T.FreeText) { const text = r.str(), go = r.bool(); note(`SITE -> Free text "${text}" send=${go}`); if (go) Object.assign(w, { msg: text, dxCall: '', txEnabled: w.txEnabled || text.startsWith('CQ'), final: false, parity: (Math.floor(Date.now() / 15000 + 1) % 2) as 0 | 1 }); }
  else note(`SITE -> message type ${kind}`);
  status();
});
/** Our message went out: how the station takes it. */
function heardByThem(m: string): void {
  const s = stns.find((x) => m.startsWith(`${x.call} `)); if (!s || s.quiet) return;
  const last = m.split(' ').at(-1)!;
  if (s.kind === 'deaf') return;
  if (s.kind === 'busy') { s.say = `K5ZZQ ${s.call} -09`; return; }
  if (last === GRID) s.say = `${ME} ${s.call} ${snr(s.snr - 2)}`;
  else if (/^[+-]\d\d$/.test(last)) s.say = `${ME} ${s.call} R${snr(s.snr - 2)}`;
  else if (last.startsWith('R') && last !== 'RR73' && last !== 'RRR') {
    if (s.kind === 'fade') { s.quiet = 999; s.say = null; return; }
    if (s.kind === 'late') { s.quiet = 8; s.kind = 'good'; s.say = `${ME} ${s.call} R${snr(s.snr - 2)}`; return; }
    s.say = `${ME} ${s.call} RR73`;
  } else if (last === 'RR73') { s.say = `${ME} ${s.call} 73`; s.worked = true; }
  else if (last === '73') { s.worked = true; s.say = null; }
}
function logIt(call: string, grid: string): void {
  const d = new Date().toISOString(), f = (k: string, v: string) => `<${k}:${v.length}>${v} `;
  send(encode.adif(ID, f('CALL', call) + f('GRIDSQUARE', grid) + f('MODE', 'FT8') + f('RST_SENT', '-10') + f('RST_RCVD', '-12') + f('QSO_DATE', d.slice(0, 10).replace(/-/g, '')) + f('TIME_ON', d.slice(11, 19).replace(/:/g, '')) + f('BAND', '20M') + f('FREQ', (freq / 1e6).toFixed(6)) + f('STATION_CALLSIGN', ME) + f('MY_GRIDSQUARE', home.grid) + '<EOR>'));
  note(`WSJT-X logged ${call}`);
}
let decoded = 0;
let period = Math.floor(Date.now() / 15000);
setInterval(() => {
  const now = Date.now(), p = Math.floor(now / 15000), into = now % 15000;
  if (p !== period) {
    period = p; const par = (p % 2) as 0 | 1;
    w.transmitting = w.txEnabled && !!w.msg && w.parity === par; ptt = w.transmitting && radioOn;
    if (w.transmitting) note(`TRANSMIT "${w.msg}" on ${w.txDf} Hz`);
    status();
  }
  if (into > 12_600 && into < 12_900 && w.transmitting) {
    w.transmitting = ptt = false; heardByThem(w.msg);
    if (/ RR73$/.test(w.msg) || / 73$/.test(w.msg)) { logIt(w.dxCall, w.dxGrid); w.txEnabled = false; }
    status(); return;
  }
  if (into > 13_300 && decoded !== p && !(w.txEnabled && w.msg && w.parity === p % 2)) {
    decoded = p;
    const t = p * 15000 % 86400_000;
    for (const s of stns) {
      if (s.quiet) { s.quiet--; continue; }
      if (s.parity !== p % 2) continue;
      const text = s.say ?? (s.worked ? null : s.kind === 'caller' ? (p % 8 < 2 ? `${ME} ${s.call} ${s.grid}` : null) : `CQ ${s.call} ${s.grid}`);
      if (!text) continue;
      seen.set(text, s);
      send(encode.decode(ID, { isNew: true, timeMs: t, snr: s.snr + Math.round(Math.random() * 4 - 2), dt: 0.2, df: s.df, mode: '~', message: text, lowConfidence: false, offAir: false }));
      if (/ 73$/.test(text)) s.say = null;
      if (text.startsWith(`${ME} `) && w.txEnabled && w.dxCall === s.call) { const m = next(text, s); if (m) w.msg = m; else w.txEnabled = false; }
    }
    status();
  }
}, 250);
setInterval(() => { send(encode.heartbeat(ID)); status(); }, 2000);
// the PC helper
const helper = async (): Promise<void> => {
  let wait = 2000;
  try {
    const r = await (await fetch(`http://127.0.0.1:${port}/api/wsjtx/audio`, { method: 'POST', headers: { 'content-type': 'application/json', 'x-w1giv': '1' }, body: JSON.stringify({ volume: 0.5, hold: w.hold }) })).json() as { pollMs?: number; tickHold?: true; txDf?: number; enableTx?: true };
    if (r.pollMs) wait = r.pollMs;
    if (r.tickHold) { w.hold = true; note('HELPER ticks Hold Tx Freq'); }
    if (r.txDf) { w.txDf = r.txDf; note(`HELPER sets Tx ${r.txDf} Hz`); status(); }
    if (r.enableTx) { w.txEnabled = true; note('HELPER presses Enable Tx'); status(); }
  } catch { /* the app is not up yet */ }
  setTimeout(() => void helper(), wait);
};
void helper();
http((q, r) => {
  if (q.url === '/radio/off') { radioOn = false; for (const s of socks) s.destroy(); } else if (q.url === '/radio/on') radioOn = true;
  else if (q.url === '/reset') { stns = cast(); w.txEnabled = w.transmitting = ptt = false; txLog.length = 0; }
  r.setHeader('content-type', 'application/json'); r.end(JSON.stringify({ radioOn, wsjtx: w, log: txLog }, null, 1));
}).listen(port + 1, '127.0.0.1');
void parse;
console.log(`app http://127.0.0.1:${port}/digital   simulator http://127.0.0.1:${port + 1}/log`);
