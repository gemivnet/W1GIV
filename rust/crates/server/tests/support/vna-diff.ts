// The TypeScript side of the NanoVNA differential test (tests/contract_vna.rs): seeds invented scans, writes down what
// every read route answers for them, then runs a list of changes and writes down those answers too.
//
//   tsx vna-diff.ts <empty work dir> <seed> <antennas> <scans> <changes>

import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { antenna, rawProfile, rng, sweep } from './vna-cases.ts';

const root = resolve(import.meta.dirname, '../../../../..');
const [work, seedArg, nAnt, nScans, nChanges] = [resolve(process.argv[2] ?? ''), ...process.argv.slice(3).map(Number)] as [string, number, number, number, number];
mkdirSync(work, { recursive: true });
for (const k of Object.keys(process.env)) if (/^(QRZ_|LOTW_|TQSL_|W1GIV_|CLUBLOG_|HAMQTH_|WRL_)/.test(k)) delete process.env[k];
Object.assign(process.env, { W1GIV_DATA: work, W1GIV_STATIONS: join(root, 'test/fixtures/stations.yaml'), W1GIV_DB: join(work, 'a.sqlite'), TZ: 'UTC' });

const { loadConfig } = await import(join(root, 'src/config.ts'));
const { Log } = await import(join(root, 'src/db.ts'));
const { applySchemas } = await import(join(root, 'src/features/index.ts'));
const { markSchema } = await import(join(root, 'src/schema.ts'));
const V = await import(join(root, 'src/features/vna/index.ts'));
const P = await import(join(root, 'src/features/vna/profiles.ts'));
const D = await import(join(root, 'src/features/vna/device.ts'));
const { Reply } = await import(join(root, 'src/features/types.ts'));
const { seedVna } = await import('./vna-seed.ts');

const cfg = loadConfig();
const log = new Log(cfg.dbPath, cfg.stations);
applySchemas(log);
const seeded = seedVna(log, seedArg, nAnt, nScans);
markSchema(log.db);

/** A route of the feature, run as server.ts runs it. */
async function route(method: string, path: string, query: string, ct: string | null, text: string) {
  const url = new URL(`http://local${path}${query ? `?${query}` : ''}`);
  for (const rt of V.vna.routes!) {
    if (rt.method !== method) continue;
    const m = typeof rt.path === 'string' ? (rt.path === url.pathname ? { groups: {} } : null) : url.pathname.match(rt.path);
    if (!m) continue;
    class Http extends Error { status = 400; }
    const body = async () => {
      if ((ct ?? '').split(';')[0]!.trim().toLowerCase() !== 'application/json') return text;
      try { return JSON.parse(text || 'null'); } catch { throw new Http('send JSON'); }
    };
    try {
      const out = await rt.handle({ cfg, log, url, params: { ...(m.groups ?? {}) }, body } as never);
      if (out instanceof Reply) return { status: out.status, text: out.type === 'application/json' ? JSON.stringify(out.body) : String(out.body) };
      return { status: 200, text: JSON.stringify(out ?? { ok: true }) };
    } catch (e) {
      return { status: e instanceof Http ? 400 : 500, text: JSON.stringify({ error: (e as Error).message }) };
    }
  }
  throw new Error(`no route ${method} ${path}`);
}

const scans = [];
for (const id of seeded.scans) {
  const a = await route('GET', `/api/vna/scans/${id}`, '', null, ''), s = await route('GET', `/api/vna/scans/${id}.s1p`, '', null, '');
  scans.push({ id, status: a.status, analysis: a.text, s1p: s.text });
}
const lists = [];
for (const q of ['', ...seeded.antennas.slice(0, 8).map((a) => `antenna=${a}`), 'antenna=abc', 'antenna=999999', 'antenna=1.5', 'antenna=']) {
  lists.push({ query: q, text: (await route('GET', '/api/vna/scans', q, null, '')).text });
}
const profiles = (await route('GET', '/api/vna/profiles', '', null, '')).text;

log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
copyFileSync(join(work, 'a.sqlite'), join(work, 'b.sqlite'));

// ── changes ──────────────────────────────────────────────────────────────────────────────────────────────────
const r = rng(seedArg * 7 + 3);
const JSONT = 'application/json', TEXT = 'text/plain';
function capture(k: number) {
  const a = antenna(r);
  const names = r.pick([['wide'], ['wide', '20m'], ['coax', 'wide', '2']]);
  const sweeps = names.map((name) => {
    const start = r.pick([1.8e6, 7e6, 50e6, 0.5e6]), stop = start + r.pick([1e6, 30e6, 800e6, 2e9]);
    const n = r.pick([11, 51, 101]);
    const w = sweep(r, a, name, start, stop, n);
    return { name, start_hz: start, stop_hz: stop, points: n, freq_hz: w.f.map(Math.round), re: w.re, im: w.im };
  });
  return JSON.stringify({ kind: 'scan', label: r.pick(['At the Junction box', 'feed point', 'bench', 'Ground Block é', '']), time: r.pick(['2025-04-01T10:00:00Z', 'bad 2025-04-02', 5, `2025-04-03T10:00:${String(10 + (k % 40))}Z`]), ...(r.chance(0.3) ? { raw: false } : {}), ...(r.chance(0.5) ? { device: { board: 'H4', version: 1.5 } } : {}), sweeps });
}
function touchstoneText() {
  const a = antenna(r), unit = r.pick([['HZ', 1], ['KHZ', 1e3], ['MHZ', 1e6], ['GHZ', 1e9]] as [string, number][]), fmt = r.pick(['RI', 'MA', 'DB']), z0 = r.pick([50, 75, 25, 0]);
  const w = sweep(r, a, 'x', 7e6, r.pick([14e6, 450e6]), r.pick([1, 2, 21, 101]));
  const rows = w.f.map((f, i) => {
    const re = w.re[i]!, im = w.im[i]!;
    const m = Math.hypot(re, im), ang = (Math.atan2(im, re) * 180) / Math.PI;
    const [x, y] = fmt === 'RI' ? [re, im] : [fmt === 'DB' ? 20 * Math.log10(m) : m, ang];
    return `${f / unit[1]} ${x} ${y}${r.chance(0.05) ? ' ! a note' : ''}`;
  });
  return ['! invented', `# ${unit[0]} S ${fmt} R ${z0}`, ...rows, 'junk line', ''].join(r.pick(['\n', '\r\n']));
}
function saved(k: number) {
  const a = antenna(r);
  const w = sweep(r, a, 'wide', 1.8e6, 55e6, r.pick([2, 11, 101]));
  return JSON.stringify({
    taken: r.pick(['2025-05-05T05:05:05Z', '2025-05-05', 'yesterday', 12]), location: r.pick(['Junction', 'shack', null]), source: r.pick(['tool', 'scan', 'other', null, 'screenshot']),
    note: r.pick(['', 'saved é', null, 7, 'n'.repeat(320)]), meta: r.pick([null, {}, { calibration: { wide: { when: '2025-05-01T00:00:00Z' } }, 10: 1, 2: [1.5, 1e-7, -0] }, 'text', 3]),
    importKey: r.pick([`k-${k % 5}`, null, 'k'.repeat(130) + k]), antennaId: r.pick(seeded.antennas),
    spots: r.pick([undefined, [], [{ f: 7.1e6, z: [50, -3.5] }], [{ f: '14200000', z: ['49', 'x'], label: 5 }]]),
    sweeps: r.pick([
      [{ name: 'wide', f: w.f, re: w.re, im: w.im }],
      [{ f: w.f, rl: w.f.map(() => r.int(1, 30)), rlLo: w.f.map(() => 1), rlHi: w.f.map(() => 40) }],
      [{ name: 'a'.repeat(60), f: w.f.map((x) => x + 0.5), re: w.re, im: w.im }, { name: 'bad', f: ['x', 1], re: [1, 'y'], im: [0, 0] }],
      [], [{ name: 'none', f: [] }],
    ]),
  });
}
const ops: { method: string; path: string; query: string; ct: string | null; body: string }[] = [];
const answers: { status: number; text: string }[] = [];
for (let k = 0; k < nChanges; k++) {
  const ids = (log.db.prepare('SELECT id FROM vna_scans').all() as { id: number }[]).map((x) => x.id);
  const ant = r.chance(0.95) ? r.pick(seeded.antennas) : 999999;
  const scan = r.chance(0.95) && ids.length ? r.pick(ids) : 999999;
  const q = (extra: Record<string, string> = {}) => new URLSearchParams({ ...(r.chance(0.9) ? { antenna: String(ant) } : {}), ...(r.chance(0.3) ? { location: r.pick([' Shack ', 'JUNCTION', '']) } : {}), ...(r.chance(0.3) ? { note: r.pick(['hand note', 'é'.repeat(250)]) } : {}), ...(r.chance(0.3) ? { taken: r.pick(['2025-02-02T02:02:02Z', '2025-02-02', 'nope']) } : {}), ...extra }).toString();
  const pick = r.int(0, 9);
  let op;
  if (pick === 0) op = { method: 'PUT', path: `/api/vna/profiles/${ant}`, query: '', ct: r.pick([JSONT, JSONT, TEXT]), body: r.pick([JSON.stringify({ profile: rawProfile(r, P.TEMPLATES) }), JSON.stringify(rawProfile(r, P.TEMPLATES)), JSON.stringify({ template: r.pick(['hfWire', 'tv', 'receive', 'vhfUhf', 'hfResonant', 'nope', '']) }), '', 'null', '[1]', '"{\\"template\\":\\"tv\\"}"', 'not json', JSON.stringify({ template: 5 }), JSON.stringify({ profile: null, z0: 75 })]) };
  else if (pick === 1) op = { method: 'DELETE', path: `/api/vna/profiles/${ant}`, query: '', ct: null, body: '' };
  else if (pick === 2) op = { method: 'DELETE', path: `/api/vna/scans/${scan}`, query: '', ct: null, body: '' };
  else if (pick === 3) op = { method: 'POST', path: `/api/vna/scans/${scan}/baseline`, query: '', ct: JSONT, body: '{}' };
  else if (pick <= 5) op = { method: 'POST', path: '/api/vna/import', query: q(), ct: r.pick([JSONT, TEXT]), body: capture(k) };
  else if (pick <= 7) op = { method: 'POST', path: '/api/vna/import', query: q(r.chance(0.6) ? { name: r.pick(['my.s1p', 'Trace.S2P', '.s1p', 'x'.repeat(50)]) } : {}), ct: r.pick([TEXT, 'application/octet-stream', null]), body: r.chance(0.9) ? touchstoneText() : r.pick(['', 'nothing here', '{broken']) };
  else op = { method: 'POST', path: '/api/vna/import', query: q(), ct: r.pick([JSONT, TEXT]), body: r.chance(0.9) ? saved(k) : r.pick(['{}', '{"a":1}', '[]', 'null']) };
  ops.push(op);
  answers.push(await route(op.method, op.path, op.query, op.ct, op.body));
}
log.db.exec('PRAGMA wal_checkpoint(TRUNCATE)');

// ── the calibration maths the server does not call on its own routes ──────────────────────────────────────────
const maths = [];
for (let k = 0; k < 300; k++) {
  const n = r.int(1, 40);
  const s = () => ({ f: Array.from({ length: n }, (_, i) => 1e6 + i * 1e5), re: Array.from({ length: n }, () => r.between(-1, 1)), im: Array.from({ length: n }, () => r.between(-1, 1)) });
  const open = s(), short = k % 5 === 0 ? { ...open, re: open.re.map((x) => x + 0.001) } : s(), load = s(), raw = s();
  const reads = [s(), s(), s(), s()].slice(0, r.int(1, 4));
  const terms = D.solveCal(open, short, load);
  maths.push({
    open, short, load, raw, reads,
    terms: JSON.stringify(terms), corrected: JSON.stringify(D.correct(raw, terms)), combined: JSON.stringify(D.combine(reads)),
    problems: D.checkStandards({ open, short, load }), described: D.describeSweep({ start: r.between(1e4, 1e8), stop: r.between(1e8, 1.5e9), points: n }),
  });
}
const described = maths.map((_, k) => ({ start: 1e4 + k * 12345.678, stop: 2e8 + k * 1000.5, points: k + 11 })).map((s) => ({ ...s, text: D.describeSweep(s) }));
writeFileSync(join(work, 'expected.json'), JSON.stringify({ scans, lists, profiles, ops, answers, maths, described }));
console.log(JSON.stringify({ ok: true, db: cfg.dbPath }));
