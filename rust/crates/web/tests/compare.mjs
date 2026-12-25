// Screenshot comparison of the React app (served at /) and the Leptos app (at /next/) against the same dev server.
//   export PATH=/nas/workspace/w1giv/node_modules/.bin:$PATH
//   tsx rust/crates/web/tests/seeded-server.ts 18500 &     # a seeded invented station (READY line gives a QSO id)
//   (cd rust/crates/web && trunk serve --port 18590) &       # proxies /api to 18500 (Trunk.toml)
//   node rust/crates/web/tests/compare.mjs [--out DIR] [--react URL] [--next URL] [--qso ID] [screen names...]
// Prints, per screen and width, the share of pixels that differ (any channel by more than 16) and both page heights;
// writes <screen>-<width>-{react,leptos,diff}.png to DIR.
import { chromium } from 'playwright';
import { mkdirSync, writeFileSync } from 'node:fs';

const args = process.argv.slice(2);
const opt = (k, d) => { const i = args.indexOf(k); if (i < 0) return d; const v = args[i + 1]; args.splice(i, 2); return v; };
const OUT = opt('--out', '/tmp/claude-1000/s/952188957140/scratchpad/web/shots');
const REACT = opt('--react', 'http://127.0.0.1:18500');
const NEXT = opt('--next', 'http://127.0.0.1:18590/next');
const QSO = opt('--qso', '577');
const NOW = '2025-06-14T18:30:00Z';
const SCREENS = {
  rules: '/rules?s=97.221', contest: '/contest', awards: '/awards', spots: '/spots', stations: '/stations', logbook: '/logbook', setup: '/setup', qso: `/qso/${QSO}`,
  grids: '/grids', 'grids-dxcc': '/grids?map=dxcc&heard=rx,tx', 'grids-cq': '/grids?map=cq&band=6M', 'grids-state': '/grids?map=state&grid=US-CO', 'grids-pick': '/grids?grid=DM79&heard=rx,tx', satellites: '/satellites', nets: '/nets', 'nets-month': '/nets|click:Month', 'nets-dir': '/nets|click:Browse directory', 'nets-form': '/nets|click:New sked', qsl: '/qsl', performance: '/performance', 'antenna-lab': '/antenna-lab', rigs: '/rigs', 'rigs-add': '/rigs|click:Add rig', 'rigs-edit': '/rigs|click:Edit', 'rigs-two': '/rigs?rig=2',
  'lab-scan': '/antenna-lab#mockvna', 'lab-more': '/antenna-lab#mockvna|sum:Full sweep', 'lab-scan-open': '/antenna-lab#mockvna|click:Settings', 'lab-scan-cal': '/antenna-lab#mockvna|click:Measure', 'perf-data': '/performance#mockperf|sum:How this is worked out|sum:Table|click:Receive', 'perf-variants': '/performance|sum:Antenna variants', 'perf-all': '/performance|sum:Compare two periods|sum:Day by day|sum:Always collecting|sum:How this is worked out', 'perf-newvar': '/performance|sum:Antenna variants|click:New variant',
  'noise-mock': '/noise#mocknoise', memories: '/memories', 'memories-new': '/memories|click:New entry|click:All fields', 'memories-rep': '/memories?group=Repeaters&radio=2', 'memories-vb': '/memories|click:Virtual banks', scanner: '/scanner', noise: '/noise', tune: '/tune', operate: '/', 'operate-link': '/?call=K1ABC&freq=14.074&mode=FT8', 'operate-call': '/|fill:Callsign=K1ABC', 'operate-mine': '/|click:Example 100', 'operate-past': '/|click:Another time', digital: '/digital', 'digital-adv': '/digital|click:Advanced', 'digital-sstv': '/digital#sstv', settings: '/settings', station: '/station',
};

// Invented Performance data (the seeded server has no neighbor comparisons): served for /api/perf/score, compare and daily
// when the screen's address ends in "#mockperf".
const J = (db, pairs = 80, ok = true, word = null) => ({ db: ok ? db : null, lo: ok ? db - 1.2 : null, hi: ok ? db + 1.1 : null, pct: ok ? Math.round(100 * 10 ** (db / 10)) : null, pctLo: null, pctHi: null, word: ok ? (word ?? (db >= 1 ? 'ahead' : db <= -1 ? 'behind' : 'even')) : null, ok, pairs, neighbors: ['K1ABC', 'N0CALL', 'W9XYZ', 'K2DEF', 'W3GHI', 'N4JKL', 'K5MNO', 'W6PQR'].slice(0, ok ? 8 : 3), hours: ok ? 5 : 2, receivers: ok ? 12 : 3, needed: ok ? null : 14 });
const CH = (c, w) => ({ change: c, lo: c === null ? null : c - 1, hi: c === null ? null : c + 1, word: w, neighbors: ['K1ABC', 'N0CALL', 'W9XYZ'], bands: ['40M'] });
const MOCK_PERF = {
  score: { period: { from: 0, to: 1, label: 'x' }, source: 'psk', tx: J(2.4), psk: J(2.4), wspr: J(-0.6, 30, true), rx: J(-1.8, 55, true), power: { measured: 40, setOnly: 7, none: 3 },
    distance: [{ key: 'near', label: 'Under 500 km', tx: J(3.1), rx: J(0.2, 20, true) }, { key: 'far', label: 'Over 2,000 km', tx: J(0, 5, false), rx: J(-2.2) }],
    unplaced: { tx: 4, rx: 0 }, sectors: ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'].map((sector, i) => ({ sector, tx: J(i % 3 === 0 ? 2.5 : i % 3 === 1 ? -2 : 0.1, 40, i !== 5), rx: J(i % 2 ? 1.5 : -1.6, 40, i !== 2) })),
    previous: { label: 'Dipole, flat top at 25 ft', variants: [1], source: 'psk', tx: CH(1.4, 'ahead'), other: CH(0.2, 'even'), rx: CH(-1.1, 'behind'), near: CH(null, null), far: CH(0.3, null) },
    bands: [{ band: '40M', source: 'psk', tx: J(2.4), psk: J(2.4), wspr: J(0, 0, false), rx: J(-1.8), txMinutes: 120, watts: 40 }, { band: '20M', source: 'wspr', tx: J(-0.4, 25, true, 'even'), psk: J(0, 0, false), wspr: J(-0.4, 25), rx: J(0, 3, false), txMinutes: 30, watts: 5 }] },
  compare: (() => { const side = (k) => ({ psk: J(k), wspr: J(0, 0, false), rx: J(-k), power: { measured: 1, setOnly: 0, none: 0 }, tx: { minutes: 45.5, transmissions: 90, watts: 40, fwd: 37, measured: 3, setOnly: 0, noPower: 0, swr: 1.4, swrPeak: 2.1, alc: 0 }, psk_: { stations: 31, medianSnr100W: -9 }, rbn: { stations: 0 }, wspr_: { stations: 4 }, rx_: { stations: 12 }, qsos: 1234, activeMinutes: 60 });
    return { a: { from: 0, to: 1, label: 'a', solar: { hours: 5, sfi: 140, a: 4, kMax: 3 } }, b: { from: 0, to: 1, label: 'b', solar: { hours: 5, sfi: null, a: 4, kMax: null } },
      bands: [{ band: '40M', a: side(1), b: side(2.5), change: { psk: CH(1.5, 'ahead'), wspr: CH(null, null), rx: CH(-0.4, 'even') }, sameHours: 62 }, { band: '20M', a: { ...side(0), psk: J(0, 0, false), rx: J(0, 0, false) }, b: { ...side(0), psk: J(0, 0, false), rx: J(0, 0, false) }, change: { psk: CH(null, null), wspr: CH(null, null), rx: CH(null, null) }, sameHours: null }] }; })(),
  daily: { band: '40M', variants: [], days: Array.from({ length: 30 }, (_, i) => { const d = new Date(Date.UTC(2025, 4, 16 + i)); const ok = i % 4 !== 3; return { day: d.toISOString().slice(0, 10), source: i % 2 ? 'wspr' : 'psk', tx: J(Math.sin(i / 3) * 3, 60, ok), other: J(0, 0, false), rx: J(Math.cos(i / 4) * 2, 40, i % 5 !== 0), txMinutes: 20 + i, watts: 40, swr: 1.5, qsos: i, heardBy: 10 + i, heardPer10: 1, snr100W: -9, farthestKm: 1000, heard: 3, rxSnr: -12, sfi: 140, kMax: 2 }; }) },
};

// Invented NanoVNA data for the Antennas screen ("#mockvna"): one antenna set up, an online analyser, two scans.
const linspace = (a, b, n) => Array.from({ length: n }, (_, i) => +(a + ((b - a) * i) / (n - 1)).toFixed(4));
const swrCurve = (f, c, k) => f.map((x) => +(1.1 + k * Math.abs(x - c) ** 1.2 + 0.2 * Math.sin(x * 3)).toFixed(3));
const SW = (name, a, b, c, bands, k = 0.6, n = 40) => { const f = linspace(a, b, n); return { name, start: a, stop: b, f, swr: swrCurve(f, c, k), smith: n > 1 ? f.map((x, i) => [0.5 * Math.cos(i / 4), 0.5 * Math.sin(i / 4)]) : null, bands }; };
const BAND = (band, lo, hi, over = {}) => ({ band, lo, hi, sweep: band, swrLo: 2.31, swrMid: 1.42, swrHi: 3.05, swrBest: 1.18, fBest: (lo + hi) / 2, swrWorst: 3.4, swrMedian: 1.9, pctLe2: 64, zBest: { r: 48.2, x: 3.1 }, bw2: [lo + 0.05, hi - 0.1, true, true], dip: { f: (lo + hi) / 2 + 0.05, swr: 1.18 }, deepest: null, tuner: 'Tuner will match it (best 1.2)', atAntenna: { at: 1, coaxDb: 0.4, swrShack: 1.4, swrAntenna: 1.9, lossDb: 0.4, reachPct: 91, lengthFt: 80, lengthFrom: 'profile', uncertain: false }, ...over });
const MOCK_VNA = {
  status: { agent: { online: true, present: true, port: 'COM7', error: null, host: 'pc', lastSeen: null }, device: { board: 'NanoVNA-H', firmware: '1.2.3', maxPoints: 101 }, job: null, live: false, calibrating: null, calibration: [{ grid: 'a', start: 1, stop: 30, points: 101, taken: '2025-06-14T10:00:00Z', ageDays: 0.3, device: 'x', loadRlDb: 38 }], txHeld: null },
  profiles: { templates: { hfWire: 'HF wire, tuner-fed (G5RV, doublet, random wire)', hfResonant: 'HF resonant (dipole, vertical, trap or parallel dipole)' }, coax: { 'RG-58': { label: 'RG-58', vf: 0.66, z0: 50 }, 'RG-213': { label: 'RG-213', vf: 0.66, z0: 50 } }, bands: ['80m', '40m', '20m', '15m', '10m', '2m', '70cm'],
    profiles: [{ antennaId: 1, profile: { kind: 'multiband', bands: ['40m', '20m'], sweeps: [{ name: 'HF', start: 1.8, stop: 30, points: 101 }], bandPoints: 41, bandMargin: 0.1, average: 3, dtfSweep: 'HF', markers: [7.1], z0: 50, coax: { type: 'RG-213', lengthFt: 80, vf: 0.66 }, location: 'shack', connect: 'Connect the NanoVNA to the coax at the shack end.', thresholds: {} } }] },
  scans: [{ id: 11, antennaId: 1, taken: '2025-05-20T15:00:00Z', location: 'shack', source: 'nanovna', note: 'before trimming', baseline: true, pinned: false, cal: 'fresh', calTaken: '2025-05-20T14:00:00Z', changedSince: null }, { id: 12, antennaId: 1, taken: '2025-06-13T15:00:00Z', location: 'shack', source: 'nanovna', note: 'after trimming', baseline: false, pinned: false, cal: 'old', calTaken: '2025-06-10T14:00:00Z', changedSince: null }],
  analysis: { scan: { id: 12, antennaId: 1, antenna: 'Dipole', taken: '2025-06-13T15:00:00Z', location: 'shack', source: 'nanovna', sourceLabel: 'NanoVNA', note: 'after trimming', meta: {}, spots: [] }, profile: { kind: 'multiband', z0: 50, coax: { type: 'RG-213', lengthFt: 80, vf: 0.66 } },
    bands: [BAND('40m', 7, 7.3), BAND('20m', 14, 14.35, { atAntenna: { at: 1, coaxDb: 0.4, swrShack: 1.4, swrAntenna: 2.4, lossDb: 0.4, reachPct: 88, lengthFt: 80, lengthFrom: 'echo', uncertain: false, gated: { lo: 14e6, hi: 14.35e6 }, swrRange: [1.9, 3.1], reachRange: [85, 91] } })],
    dips: {}, markers: [{ f: 7.1, swr: 1.3, rl: 17.7, z: { r: 51.2, x: -2.4 } }],
    sweeps: [SW('HF', 1.8, 30, 14, [], 0.15, 101), SW('40m', 7, 7.3, 7.15, ['40m'], 4), SW('20m', 14, 14.35, 14.2, ['20m'], 4)],
    overlays: [{ role: 'baseline', name: '40m', f: linspace(7, 7.3, 40), swr: swrCurve(linspace(7, 7.3, 40), 7.1, 5) }],
    dtf: { ft: linspace(0, 160, 80), db: linspace(0, 160, 80).map((x) => -50 + 30 * Math.exp(-((x - 80) ** 2) / 50) - x / 20), peaks: [{ ft: 80, db: -20 }, { ft: 12, db: -38 }], resFt: 1.6, farEndFt: 80, vf: 0.66 },
    spikes: [{ sweep: 'HF', f: 12.34 }], comparisons: [{ role: 'baseline', scan: { id: 11, taken: '2025-05-20T15:00:00Z', note: '', source: 'nanovna' }, level: 'watch', findings: [{ item: '40m best SWR', before: '1.40', now: '1.18', change: '-0.22', level: 'watch', hint: 'Better after trimming.' }, { item: '20m', before: '1.2', now: '1.2', change: '', level: 'ok' }] }], verdict: 'watch' },
};

// Invented noise data for the Noise screen ("#mocknoise"): one finished scan with audio, a quick-check setup, a log with two bands.
const NOISE_BANDS = [['160M', 1.8e6, 2e6], ['80M', 3.5e6, 4e6], ['40M', 7e6, 7.3e6], ['20M', 14e6, 14.35e6], ['15M', 21e6, 21.45e6], ['10M', 28e6, 29.7e6]];
const NREF = { city: -6, residential: -14, rural: -24, quiet: -32 };
const NOISE_POINTS = Array.from({ length: 120 }, (_, i) => { const hz = 1.8e6 + (i / 119) * 28.2e6; return { hz, db: -30 + 18 * Math.exp(-hz / 9e6) + 5 * Math.sin(i / 3), audio: -62 + 8 * Math.exp(-hz / 9e6) + 2 * Math.cos(i / 4) }; });
const NOISE_SCAN = { id: 7, started: '2025-06-13T15:00:00Z', finished: '2025-06-13T15:20:00Z', status: 'done', total: 120, done: 120, mode: 'PKTUSB', passband: 3000, agc: 'OFF', nb: '0', preampBefore: null, attBefore: null, error: null, tunerBefore: 'on', bypassed: true, rf: null, restore: { ok: true, warnings: [] } };
const MOCK_NOISE = {
  view: { quick: { references: null, spots: [], checks: [] }, scan: null, scans: [NOISE_SCAN], steps: 3000, refs: [], log: { days: 7, count: 2, skipped: 0, bands: [{ band: '40M', n: 2, median: -18, last: { at: 1, hz: 7.07e6, db: -18 }, audio: -60.5, refs: NREF, setups: [{ id: 1, name: 'Dipole', n: 2, median: -18, from: 'a', to: 'b' }] }], series: [{ at: Date.UTC(2025, 5, 12, 18), db: -17, audio: -60, preamp: null, att: null, setup: 'Dipole' }, { at: Date.UTC(2025, 5, 13, 20), db: -19, audio: -61, preamp: null, att: null, setup: 'Vertical' }, { at: Date.UTC(2025, 5, 14, 2), db: -16, audio: -60, preamp: null, att: null, setup: 'Vertical' }] } },
  scanDetail: { scan: NOISE_SCAN, points: NOISE_POINTS, bands: NOISE_BANDS.map(([band, from, to]) => ({ band, from, to, n: 10, floor: -22 + (from > 1e7 ? 4 : 0), median: -20, refs: NREF, audioFloor: -61 })), segments: [{ from: 1.8e6, to: 8e6, floor: -20 }, { from: 8e6, to: 30e6, floor: -26 }], audio: { n: 120, segments: [{ from: 1.8e6, to: 12e6, floor: -58 }, { from: 12e6, to: 30e6, floor: -63 }] } },
  audio: { helper: 'live', device: 'x', error: null, lastAt: null, now: -61.2, series: Array.from({ length: 300 }, (_, i) => ({ t: Date.parse('2025-06-14T18:30:00Z') - (300 - i) * 2000, db: -61 + Math.sin(i / 9), tx: false, clipped: false })) },
};
const want = args.length ? args : Object.keys(SCREENS);
mkdirSync(OUT, { recursive: true });
const browser = await chromium.launch();
const diffPage = await browser.newPage();

async function shot(base, path, width, height) {
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1 });
  await page.clock.setFixedTime(new Date(NOW));
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  // "/nets|click:Month|click:Browse directory": steps after loading, for screens whose views are not in the address
  const [url0, ...steps] = path.split('|');
  const mockNoise = url0.endsWith('#mocknoise');
  const mock = url0.endsWith('#mockperf'); const mockVna = url0.endsWith('#mockvna'); const url = url0.replace('#mockperf', '').replace('#mockvna', '').replace('#mocknoise', '');
  if (mockNoise) await page.route('**/api/noise**', (r) => { const u = new URL(r.request().url()); if (r.request().method() !== 'GET') return r.continue(); if (u.pathname === '/api/noise') return r.fulfill({ json: MOCK_NOISE.view }); if (u.pathname.startsWith('/api/noise/scans/')) return r.fulfill({ json: MOCK_NOISE.scanDetail }); if (u.pathname === '/api/noise/audio') return r.fulfill({ json: MOCK_NOISE.audio }); return r.continue(); });
  if (mockVna) await page.route('**/api/vna/**', (r) => { const u = new URL(r.request().url()); const k = u.pathname.replace('/api/vna/', ''); if (r.request().method() !== 'GET') return r.continue(); if (k === 'status') return r.fulfill({ json: MOCK_VNA.status }); if (k === 'profiles') return r.fulfill({ json: MOCK_VNA.profiles }); if (k === 'scans') return r.fulfill({ json: MOCK_VNA.scans }); if (/^scans\/\d+$/.test(k)) return r.fulfill({ json: MOCK_VNA.analysis }); return r.continue(); });
  if (mock) await page.route('**/api/perf/*', (r) => { const k = new URL(r.request().url()).pathname.split('/').pop(); if (MOCK_PERF[k]) r.fulfill({ json: MOCK_PERF[k] }); else r.continue(); });
  // Digital polls every half second, so the network is never idle
  await page.goto(base + url, { waitUntil: url.startsWith('/digital') ? 'load' : 'networkidle' });
  await page.waitForTimeout(url.startsWith('/digital') ? 2500 : 900);
  if (mock) await page.waitForTimeout(1500);
  for (const st of steps) {
    const [verb, arg] = [st.slice(0, st.indexOf(':')), st.slice(st.indexOf(':') + 1)];
    if (verb === 'click') await page.getByRole('button', { name: arg, exact: true }).first().click();
    if (verb === 'sum') await page.locator('summary', { hasText: arg }).first().click();
    if (verb === 'fill') { const [label, v] = arg.split('='); await page.getByLabel(label).first().fill(v); }
    await page.waitForTimeout(700);
  }
  if (mock) console.log(base, await page.evaluate(() => [...document.querySelectorAll('details')].map((d) => (d.open ? 1 : 0)).join('')));
  const buf = await page.screenshot({ fullPage: true });
  await page.close();
  return { buf, errors };
}
async function diff(a, b) {
  return diffPage.evaluate(async ([a, b]) => {
    const load = (s) => new Promise((ok) => { const i = new Image(); i.onload = () => ok(i); i.src = 'data:image/png;base64,' + s; });
    const [x, y] = await Promise.all([load(a), load(b)]);
    const w = Math.max(x.width, y.width), h = Math.max(x.height, y.height);
    const px = (img) => { const c = document.createElement('canvas'); c.width = w; c.height = h; const g = c.getContext('2d'); g.fillStyle = '#fff'; g.fillRect(0, 0, w, h); g.drawImage(img, 0, 0); return g.getImageData(0, 0, w, h); };
    const A = px(x), B = px(y);
    const out = document.createElement('canvas'); out.width = w; out.height = h;
    const g = out.getContext('2d'); const D = g.createImageData(w, h);
    let n = 0;
    for (let i = 0; i < A.data.length; i += 4) {
      const d = Math.max(Math.abs(A.data[i] - B.data[i]), Math.abs(A.data[i + 1] - B.data[i + 1]), Math.abs(A.data[i + 2] - B.data[i + 2]));
      if (d > 16) { n++; D.data[i] = 255; D.data[i + 1] = 0; D.data[i + 2] = 60; D.data[i + 3] = 255; } else { D.data[i] = D.data[i + 1] = D.data[i + 2] = 255 - (255 - A.data[i]) * 0.25; D.data[i + 3] = 255; }
    }
    g.putImageData(D, 0, 0);
    return { pct: (100 * n) / (w * h), diffPng: out.toDataURL('image/png').split(',')[1], hx: x.height, hy: y.height };
  }, [a.toString('base64'), b.toString('base64')]);
}

const rows = [];
for (const name of want) {
  const path = SCREENS[name];
  if (!path) { console.error(`unknown screen ${name}`); continue; }
  for (const [width, height] of [[1440, 960], [390, 844]]) {
    const r = await shot(REACT, path, width, height), l = await shot(NEXT, path, width, height);
    const d = await diff(r.buf, l.buf);
    const base = `${OUT}/${name}-${width}`;
    writeFileSync(`${base}-react.png`, r.buf); writeFileSync(`${base}-leptos.png`, l.buf); writeFileSync(`${base}-diff.png`, Buffer.from(d.diffPng, 'base64'));
    rows.push({ name, width, differ: `${d.pct.toFixed(2)}%`, reactH: d.hx, leptosH: d.hy, errors: l.errors.slice(0, 3).join(' | ') });
    console.log(`${name.padEnd(12)} ${String(width).padEnd(5)} ${d.pct.toFixed(2).padStart(6)}% differ   height react ${d.hx} leptos ${d.hy}${l.errors.length ? `   LEPTOS ERRORS: ${l.errors[0]}` : ''}`);
  }
}
await browser.close();
