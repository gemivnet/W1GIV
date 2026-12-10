// How long the server's event loop (which also runs Halt TX and the SWR cutoff) is held up by each page request, on a
// scratch log with a year's worth of invented data.   npx tsx scripts/bench-loop.ts [decodes] [neighbor reports]
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { AddressInfo } from 'node:net';

const N = Number(process.argv[2] ?? 1_000_000), REF = Number(process.argv[3] ?? 200_000), DAYS = 90;
for (const k of Object.keys(process.env)) if (/^(QRZ_|LOTW_|TQSL_|P12_|KUMA_|W1GIV_|SATS_)/.test(k)) delete process.env[k];
Object.assign(process.env, { W1GIV_CALLOOK: 'off', W1GIV_WSJTX_WHO: 'off', W1GIV_PSK: 'off' });
const { Log } = await import('../src/db.ts');
const { parseStations } = await import('../src/config.ts');
const { applySchemas } = await import('../src/features/index.ts');
const { ensureRefColumns } = await import('../src/features/psk.ts');
const { createApp } = await import('../src/server.ts');
const { encode, hubFor } = await import('../src/features/wsjtx.ts');

const tmp = mkdtempSync(join(tmpdir(), 'w1giv-bench-'));
const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: EN52aa\n    dxcc: 291\n    from: 2020-01-01\n');
const cfg = { stations, qrzLogbooks: {}, dataDir: tmp, lotw: { baseUrl: '' }, tqsl: { helper: 'true' }, tqslDir: tmp } as never;
const log = new Log(join(tmp, 'bench.sqlite'), stations);
applySchemas(log); ensureRefColumns(log); log.setState('psk.upload', 'off');

const GRIDS = ['FN42', 'FN20', 'EM79', 'EL96', 'EM12', 'DM79', 'CN87', 'JO31', 'IO91', 'PM95'];
const calls = Array.from({ length: 4000 }, (_, i) => `K${i % 10}${String.fromCharCode(65 + (i % 26), 65 + (Math.floor(i / 26) % 26), 65 + (Math.floor(i / 676) % 26))}`);
const nbrs = Array.from({ length: 8 }, (_, i) => `N${i}NBR`);
const t0 = Date.now() - DAYS * 86400_000, step = (DAYS * 86400_000) / N;
let seed = 1; const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const any = <T>(xs: T[]) => xs[Math.floor(rnd() * xs.length)]!;
const rx = log.db.prepare('INSERT OR IGNORE INTO perf_rx VALUES (?, ?, ?, ?, ?, ?, ?, 0)');
const ref = log.db.prepare('INSERT OR IGNORE INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
const rtx = log.db.prepare('INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const rep = log.db.prepare('INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
const msg = log.db.prepare('INSERT OR IGNORE INTO digital_messages VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)');
const tx = log.db.prepare('INSERT OR IGNORE INTO perf_tx (start, end, band, freq, mode, msg, watts, fwd, swr, alc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)');
console.log(`seeding ${N} decodes, ${REF} neighbor reports`);
log.db.exec('BEGIN');
for (let i = 0; i < N; i++) {
  const at = Math.floor((t0 + i * step) / 15_000) * 15_000, band = Math.floor(i / 5000) % 2 ? '40M' : '20M', c = any(calls), f = 14_074_000 + Math.floor(rnd() * 2500);
  rx.run(at, band, f, 'FT8', c, any(GRIDS), -Math.floor(rnd() * 24));
  if (i % 2 === 0) msg.run(at, band, 14_074_000, f - 14_074_000, 'FT8', -10, `CQ ${c} FN42 ${i}`, c, null);
  if (i % Math.max(1, Math.floor(N / REF)) === 0) {
    const s = Math.floor(at / 1000) + 5;
    ref.run(s, band, c, any(nbrs), 'EN52aa', -Math.floor(rnd() * 24), 'FT8', f);
    rtx.run(s, band, c, 'FN42', any(nbrs), 'EN52aa', -Math.floor(rnd() * 24), 'FT8', f);
    rep.run('N0CALL', c, any(GRIDS), f, band, 'FT8', -Math.floor(rnd() * 24), s);
  }
  if (i % 50 === 0) tx.run(at, at + 12_600, band, f, 'FT8', `${c} N0CALL EN52`, 100, 90, 1.2, 0);
  if (i % 400 === 0) log.db.prepare("INSERT INTO psk_ref_cov (kind, band, via, from_s, to_s, rows, at) VALUES ('rx', ?, '', ?, ?, 1, ?)").run(band, Math.floor(at / 1000) - 1500, Math.floor(at / 1000), Math.floor(at / 1000));
}
log.db.prepare("INSERT INTO perf_variants (station, name, bands, effective, created_at) VALUES ('home', 'Dipole', '', ?, '')").run(new Date(t0 + 45 * 86400_000).toISOString());
log.db.prepare("INSERT INTO perf_variants (station, name, bands, effective, created_at) VALUES ('home', 'Wire', '', ?, '')").run(new Date(t0 - 86400_000).toISOString());
log.db.exec('COMMIT'); log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
console.log('seeded', (log.db.prepare('SELECT COUNT(*) n FROM perf_rx').get() as { n: number }).n);

const server = createApp(cfg, log).listen(0, '127.0.0.1');
await new Promise((r) => server.on('listening', r));
const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
const hub = hubFor(log, cfg);
hub.send = async () => {};
hub.handle(encode.status('WSJT-X', { dialHz: 14_074_000, mode: 'FT8', dxCall: '', report: '', txMode: 'FT8', txEnabled: false, transmitting: false, decoding: false, rxDf: 1500, txDf: 1500, deCall: 'N0CALL', deGrid: 'EN52', dxGrid: '', txWatchdog: false, subMode: '', fastMode: false, trPeriod: 15, config: '', txMessage: '' }), { address: '127.0.0.1', port: 9 });
const iso = (d: number) => new Date(Date.now() - d * 86400_000).toISOString();
const paths = ['/api/wsjtx', '/api/digital/advice', '/api/psk?minutes=60', '/api/psk?minutes=10080', '/api/health', '/healthz', '/api/perf/variants', '/api/perf/status', `/api/perf/score?p=r:${iso(7)},${iso(0)}`, '/api/perf/score?p=v:1',
  '/api/perf/compare?a=v:2&b=v:1', '/api/perf/daily?band=20M&days=60', '/api/digital/review?days=30', '/api/digital/messages?q=NOSUCHTEXT', '/api/digital/messages?q=K0AAA'];
const only = process.argv[4];
for (const p of paths.filter((x) => !only || x.includes(only))) {
  let last = performance.now(), worst = 0;
  const beat = setInterval(() => { const t = performance.now(); worst = Math.max(worst, t - last - 5); last = t; }, 5);
  await new Promise((r) => setTimeout(r, 50));
  worst = 0;
  const a = performance.now();
  const res = await fetch(base + p), body = await res.text();
  const ms = performance.now() - a;
  await new Promise((r) => setTimeout(r, 30));
  clearInterval(beat);
  console.log(`${p.replace(/r:.*/, 'r:7 days').padEnd(38)} HTTP ${res.status}  answered in ${ms.toFixed(0).padStart(6)} ms   longest block ${worst.toFixed(0).padStart(6)} ms   ${body.length} bytes${res.status === 200 ? '' : ` ${body.slice(0, 200)}`}`);
}
server.close(); server.closeAllConnections();
log.close();
if (process.argv[5]) console.log('kept', tmp); else rmSync(tmp, { recursive: true, force: true });
process.exit(0);
