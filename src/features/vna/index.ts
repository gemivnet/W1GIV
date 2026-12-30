// NanoVNA antenna tester, run from the site. The analyser sits on the shack PC's USB; the helper there
// (the station app) long-polls /api/vna/agent and runs the shell commands it is handed (device.ts). Here:
// one profile per antenna (what to sweep and judge), open/short/load calibration per frequency grid, measurements
// saved per antenna and place, the comparison with that place's baseline and the previous scan, a live SWR view,
// and imports (.s1p, the desktop tool's saved scans, the Mac field kit's captures).
//   GET  /api/vna/status                     helper, analyser, calibration ages, the running job
//   POST /api/vna/agent | /api/vna/agent/result   the PC helper (long poll / job output)
//   GET  /api/vna/profiles, PUT/DELETE /api/vna/profiles/:antenna
//   POST /api/vna/calibrate {standard: open|short|load, antennas?}   POST /api/vna/measure {antenna, location?, note?}
//   GET  /api/vna/job                        progress of calibrate / measure
//   POST /api/vna/live {antenna, sweep? | start, stop, points}       one quick calibrated sweep
//   GET  /api/vna/scans?antenna=, GET /api/vna/scans/:id (analysis), GET /api/vna/scans/:id.s1p,
//   DELETE /api/vna/scans/:id, POST /api/vna/scans/:id/baseline, POST /api/vna/import
// While the analyser works, transmitting is held (wsjtx.ts holdTx): it may be on the radio's own coax.
import { rollback } from '../../dbsafe.js';
import type { Log } from '../../db.js';
import type { Config } from '../../config.js';
import type { Ctx, Feature } from '../types.js';
import { Reply } from '../types.js';
import { hubFor } from '../wsjtx.js';
import { KEYING_JOBS, morseSending, rigHolders } from '../rigs/index.js';
import * as rf from './rf.js';
import { Agent, NanoVNA, VnaError, checkStandards, correct, describeSweep, interpTerms, solveCal, type CalTerms, type Scan } from './device.js';
import { BANDS, MHZ, TEMPLATES, ProfileError, gridKey, normalize, sweepsOf, type Profile, type Sweep } from './profiles.js';
import { compare, renormalized, summarize, sweepData, thin, verdict, type Finding, type Level, type Run, type Spot, type SweepData } from './analysis.js';

export const SCHEMA = `
CREATE TABLE IF NOT EXISTS vna_profiles (
  antenna_id INTEGER PRIMARY KEY REFERENCES rigs_antennas(id) ON DELETE CASCADE,
  profile TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS vna_cal (
  grid TEXT PRIMARY KEY,
  start REAL NOT NULL, stop REAL NOT NULL, points INTEGER NOT NULL,
  terms TEXT NOT NULL,
  taken TEXT NOT NULL,
  device TEXT NOT NULL DEFAULT '',
  reads INTEGER NOT NULL DEFAULT 1,
  load_rl REAL
);
CREATE TABLE IF NOT EXISTS vna_scans (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  antenna_id INTEGER NOT NULL REFERENCES rigs_antennas(id) ON DELETE CASCADE,
  taken TEXT NOT NULL,
  location TEXT NOT NULL DEFAULT 'shack',
  source TEXT NOT NULL DEFAULT 'scan',
  note TEXT NOT NULL DEFAULT '',
  spots TEXT NOT NULL DEFAULT '[]',
  meta TEXT NOT NULL DEFAULT '{}',
  import_key TEXT UNIQUE,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS vna_scans_antenna ON vna_scans (antenna_id, location, taken);
CREATE TABLE IF NOT EXISTS vna_sweeps (
  scan_id INTEGER NOT NULL REFERENCES vna_scans(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (scan_id, name)
);
CREATE TABLE IF NOT EXISTS vna_baselines (
  antenna_id INTEGER NOT NULL,
  location TEXT NOT NULL,
  scan_id INTEGER NOT NULL REFERENCES vna_scans(id) ON DELETE CASCADE,
  PRIMARY KEY (antenna_id, location)
);`;

export class Bad extends Error {}
class NotFound extends Error { constructor(what = 'not found') { super(what); } }
const now = () => new Date().toISOString();
const STANDARDS = ['open', 'short', 'load'] as const;
type Standard = typeof STANDARDS[number];

// ---- per-server state ------------------------------------------------------------------------------------------

export interface Job {
  id: number; kind: 'calibrate' | 'measure'; label: string; started: string; finished?: string;
  done: number; total: number; text: string; error?: string; result?: unknown;
}
interface State {
  agent: Agent; vna: NanoVNA; job: Job | null; jobs: number;
  /** Raw readings of the standards so far, per grid, for the calibration in progress. */
  cal: { grids: Sweep[]; raw: Partial<Record<Standard, Map<string, Scan>>>; antennas: number[] } | null;
  liveBusy: boolean;
}
const STATES = new WeakMap<Log, State>();
export function stateOf(log: Log): State {
  let s = STATES.get(log);
  if (!s) { const agent = new Agent(); s = { agent, vna: new NanoVNA(agent), job: null, jobs: 0, cal: null, liveBusy: false }; STATES.set(log, s); }
  return s;
}

// ---- profiles --------------------------------------------------------------------------------------------------

export function getProfile(log: Log, antennaId: number): Profile | null {
  const r = log.db.prepare('SELECT profile FROM vna_profiles WHERE antenna_id = ?').get(antennaId) as { profile: string } | undefined;
  if (!r) return null;
  try { return normalize(JSON.parse(r.profile)); } catch { return null; }
}
export function saveProfile(log: Log, antennaId: number, body: Record<string, unknown>): Profile {
  if (!log.db.prepare('SELECT 1 FROM rigs_antennas WHERE id = ?').get(antennaId)) throw new NotFound('no such antenna');
  const tpl = typeof body.template === 'string' ? TEMPLATES[body.template] : undefined;
  if (body.template !== undefined && !tpl) throw new Bad(`no template ${String(body.template)}`);
  let p: Profile;
  try { p = tpl ? normalize(tpl.profile, tpl.profile) : normalize(body.profile ?? body, getProfile(log, antennaId) ?? TEMPLATES.hfWire!.profile); } catch (e) { if (e instanceof ProfileError) throw new Bad(e.message); throw e; }
  log.db.prepare('INSERT INTO vna_profiles (antenna_id, profile, updated_at) VALUES (?,?,?) ON CONFLICT(antenna_id) DO UPDATE SET profile = excluded.profile, updated_at = excluded.updated_at')
    .run(antennaId, JSON.stringify(p), now());
  return p;
}
const antennaName = (log: Log, id: number) => (log.db.prepare('SELECT name FROM rigs_antennas WHERE id = ?').get(id) as { name: string } | undefined)?.name;

// ---- calibration ----------------------------------------------------------------------------------------------

interface CalRow { grid: string; start: number; stop: number; points: number; terms: string; taken: string; device: string; reads: number; load_rl: number | null }
const calRows = (log: Log) => log.db.prepare('SELECT * FROM vna_cal ORDER BY start, stop').all() as unknown as CalRow[];
/** Terms for a sweep: the same grid, else the finest calibrated grid that spans it (interpolated). */
export function termsFor(log: Log, s: { start: number; stop: number; points: number }, f: number[]): { terms: CalTerms; when: string; how: 'exact' | 'interpolated' } | null {
  const exact = log.db.prepare('SELECT * FROM vna_cal WHERE grid = ?').get(gridKey(s)) as CalRow | undefined;
  const parse = (r: CalRow) => JSON.parse(r.terms) as CalTerms;
  if (exact) {
    const t = parse(exact);
    if (t.f.length === f.length && t.f.every((x, i) => Math.abs(x - f[i]!) <= 2)) return { terms: t, when: exact.taken, how: 'exact' };
  }
  const lo = Math.min(s.start, f[0] ?? s.start), hi = Math.max(s.stop, f[f.length - 1] ?? s.stop);
  const cover = calRows(log).filter((r) => r.start <= lo + 1 && r.stop >= hi - 1).sort((a, b) => (a.stop - a.start) / a.points - (b.stop - b.start) / b.points)[0];
  return cover ? { terms: interpTerms(parse(cover), f), when: cover.taken, how: 'interpolated' } : null;
}
export const calAgeDays = (taken: string) => (Date.now() - Date.parse(taken)) / 86400_000;

// ---- scans ----------------------------------------------------------------------------------------------------

interface ScanRow { id: number; antenna_id: number; taken: string; location: string; source: string; note: string; spots: string; meta: string; import_key: string | null }
interface StoredSweep { f: number[]; re?: number[]; im?: number[]; rl?: number[]; rlLo?: number[]; rlHi?: number[] }
const r6 = (x: number) => Math.round(x * 1e6) / 1e6;

export function saveScan(log: Log, s: { antennaId: number; taken: string; location: string; source: string; note: string; spots?: Spot[]; meta?: unknown; importKey?: string | null; sweeps: (StoredSweep & { name: string })[] }): number {
  if (!log.db.prepare('SELECT 1 FROM rigs_antennas WHERE id = ?').get(s.antennaId)) throw new NotFound('no such antenna');
  if (!s.sweeps.length) throw new Bad('a scan needs at least one sweep');
  log.db.exec('BEGIN');
  try {
    const id = Number(log.db.prepare('INSERT INTO vna_scans (antenna_id, taken, location, source, note, spots, meta, import_key, created_at) VALUES (?,?,?,?,?,?,?,?,?)')
      .run(s.antennaId, s.taken, s.location, s.source, s.note, JSON.stringify(s.spots ?? []), JSON.stringify(s.meta ?? {}), s.importKey ?? null, now()).lastInsertRowid);
    const ins = log.db.prepare('INSERT INTO vna_sweeps (scan_id, name, data) VALUES (?,?,?)');
    for (const w of s.sweeps) {
      const d: StoredSweep = { f: w.f.map((x) => Math.round(x)) };
      if (w.re && w.im) { d.re = w.re.map(r6); d.im = w.im.map(r6); } else if (w.rl) { d.rl = w.rl; if (w.rlLo) d.rlLo = w.rlLo; if (w.rlHi) d.rlHi = w.rlHi; }
      ins.run(id, w.name, JSON.stringify(d));
    }
    log.db.exec('COMMIT');
    return id;
  } catch (e) { rollback(log.db); throw e; }
}
function scanRow(log: Log, id: number): ScanRow {
  const r = log.db.prepare('SELECT * FROM vna_scans WHERE id = ?').get(id) as ScanRow | undefined;
  if (!r) throw new NotFound('no such scan');
  return r;
}
export function loadRun(log: Log, id: number): Run & { antennaId: number; meta: Record<string, unknown> } {
  const r = scanRow(log, id);
  const sweeps: Record<string, SweepData> = {};
  for (const w of log.db.prepare('SELECT name, data FROM vna_sweeps WHERE scan_id = ? ORDER BY rowid').all(id) as { name: string; data: string }[]) {
    const d = JSON.parse(w.data) as StoredSweep;
    sweeps[w.name] = sweepData(w.name, d.f, d.re ?? null, d.im ?? null, d.rl, d.rlLo, d.rlHi);
  }
  return { id: r.id, antennaId: r.antenna_id, taken: r.taken, location: r.location, source: r.source, note: r.note, sweeps, spots: JSON.parse(r.spots) as Spot[], z0: 50, meta: JSON.parse(r.meta) as Record<string, unknown> };
}
/** A calibration holds about a day: cables and temperature move. */
const CAL_HOURS = 24;
/** How far a scan can be trusted: calibrated shortly before it, with an older calibration, or not known to be calibrated. */
function scanTrust(r: ScanRow): { cal: 'fresh' | 'old' | 'none'; calTaken: string | null } {
  const c = (JSON.parse(r.meta) as { calibration?: unknown }).calibration;
  const whens = c && typeof c === 'object' ? Object.values(c).map((x) => String((x as { when?: unknown } | null)?.when ?? '')).filter((w) => !Number.isNaN(Date.parse(w))).sort() : [];
  if (!whens.length) return { cal: 'none', calTaken: null };
  return { cal: Date.parse(r.taken) - Date.parse(whens[0]!) > CAL_HOURS * 3600_000 ? 'old' : 'fresh', calTaken: whens[0]! };
}
export function listScans(log: Log, antennaId?: number) {
  const rows = (antennaId ? log.db.prepare('SELECT * FROM vna_scans WHERE antenna_id = ? ORDER BY taken, id').all(antennaId) : log.db.prepare('SELECT * FROM vna_scans ORDER BY taken, id').all()) as unknown as ScanRow[];
  const base = new Set((log.db.prepare('SELECT scan_id FROM vna_baselines').all() as { scan_id: number }[]).map((b) => b.scan_id));
  // a setup change of this antenna after a scan (Performance's timeline) means the scan shows the one before
  const vars = (log.db.prepare("SELECT name FROM sqlite_master WHERE name = 'perf_variants'").get()
    ? log.db.prepare('SELECT antenna_id, effective FROM perf_variants WHERE antenna_id IS NOT NULL').all() : []) as { antenna_id: number; effective: string }[];
  const changed = (r: ScanRow) => vars.filter((v) => v.antenna_id === r.antenna_id && Date.parse(v.effective) > Date.parse(r.taken)).map((v) => v.effective).sort().at(-1) ?? null;
  return rows.map((r) => ({ ...scanTrust(r), changedSince: changed(r), id: r.id, antennaId: r.antenna_id, taken: r.taken, location: r.location, source: r.source, note: r.note, baseline: baselineId(log, r.antenna_id, r.location) === r.id, pinned: base.has(r.id) }));
}
/** The baseline of one antenna at one place: the pinned scan, else the oldest from there. */
export function baselineId(log: Log, antennaId: number, location: string): number | null {
  const pin = log.db.prepare('SELECT scan_id FROM vna_baselines WHERE antenna_id = ? AND location = ?').get(antennaId, location) as { scan_id: number } | undefined;
  if (pin) return pin.scan_id;
  const first = log.db.prepare('SELECT id FROM vna_scans WHERE antenna_id = ? AND location = ? ORDER BY taken, id LIMIT 1').get(antennaId, location) as { id: number } | undefined;
  return first?.id ?? null;
}

const SOURCE_LABELS: Record<string, string> = { scan: 'scanned from the site', tool: 'scanned with the desktop tool', file: 'imported file', screenshot: 'recovered from NanoVNA-Saver screenshots', field: 'field capture (Mac)' };

/** Everything the page shows for one scan: curves, the numbers, and the comparison with earlier scans from the same place. */
export function analyse(log: Log, id: number) {
  const run0 = loadRun(log, id);
  const profile = getProfile(log, run0.antennaId) ?? TEMPLATES.hfWire!.profile;
  const run = renormalized(run0, profile.z0);
  const summ = summarize(run, profile);
  const refs: { role: 'baseline' | 'previous'; id: number }[] = [];
  const b = baselineId(log, run0.antennaId, run0.location);
  if (b !== null && b !== id) refs.push({ role: 'baseline', id: b });
  const prev = log.db.prepare('SELECT id FROM vna_scans WHERE antenna_id = ? AND location = ? AND (taken < ? OR (taken = ? AND id < ?)) ORDER BY taken DESC, id DESC LIMIT 1')
    .get(run0.antennaId, run0.location, run0.taken, run0.taken, id) as { id: number } | undefined;
  if (prev && prev.id !== b) refs.push({ role: 'previous', id: prev.id });
  const comparisons: { role: string; scan: { id: number; taken: string; note: string; source: string }; findings: Finding[]; level: Level }[] = [];
  const overlays: { role: string; name: string; f: number[]; swr: number[] }[] = [];
  for (const ref of refs) {
    const r = renormalized(loadRun(log, ref.id), profile.z0);
    const findings = compare(run, r, profile, summ, summarize(r, profile));
    comparisons.push({ role: ref.role, scan: { id: r.id, taken: r.taken, note: r.note, source: r.source }, findings, level: verdict(findings) });
    for (const s of Object.values(r.sweeps)) if (run.sweeps[s.name]) overlays.push({ role: ref.role, name: s.name, ...curve(s) });
  }
  const order = sweepsOf(profile).map((s) => s.name);
  const sweeps = Object.values(run.sweeps).sort((a, b2) => (order.indexOf(a.name) + 1 || 99) - (order.indexOf(b2.name) + 1 || 99)).map((s) => {
    const c = curve(s);
    const smith = s.g ? thin(s.g.re.map((re, i) => [r6(re), r6(s.g!.im[i]!)] as [number, number]), 300) : null;
    const spec = sweepsOf(profile).find((x) => x.name === s.name);
    return { name: s.name, start: s.f[0]! / MHZ, stop: s.f[s.f.length - 1]! / MHZ, ...c, smith, bands: spec?.bands.map((x) => x.name) ?? [], rlLo: s.rlLo ? thin(s.rlLo, 600) : undefined, rlHi: s.rlHi ? thin(s.rlHi, 600) : undefined };
  });
  let dtf = null;
  if (summ.dtf) {
    const end = summ.dtf.farEnd, dmax = summ.dtf.d[summ.dtf.d.length - 1]!;
    const xmax = Math.min(Math.max(25 / rf.FT_PER_M, 1.35 * (end?.d ?? 10)), dmax);
    const idx: number[] = [];
    for (let i = 0; i < summ.dtf.d.length && summ.dtf.d[i]! <= xmax; i++) idx.push(i);
    const keep = thin(idx, 600);
    dtf = { ft: keep.map((i) => r6(summ.dtf!.d[i]! * rf.FT_PER_M)), db: keep.map((i) => Math.max(-70, r6(summ.dtf!.db[i]!))), peaks: summ.dtf.peaks.map((p) => ({ ft: p.d * rf.FT_PER_M, db: p.db })), resFt: summ.dtf.res * rf.FT_PER_M, farEndFt: end ? end.d * rf.FT_PER_M : null, vf: profile.coax.vf };
  }
  const zj = (z: rf.Cx | null | undefined) => (z && Number.isFinite(z.re) ? { r: z.re, x: z.im } : null);
  return {
    scan: { id: run0.id, antennaId: run0.antennaId, antenna: antennaName(log, run0.antennaId) ?? '', taken: run0.taken, location: run0.location, source: run0.source, sourceLabel: SOURCE_LABELS[run0.source] ?? run0.source, note: run0.note, meta: run0.meta, spots: run0.spots },
    profile: { kind: profile.kind, z0: profile.z0, coax: profile.coax },
    bands: summ.bands.map((s) => ({ band: s.band, lo: s.lo / MHZ, hi: s.hi / MHZ, sweep: s.sweep, swrLo: s.swrLo, swrMid: s.swrMid, swrHi: s.swrHi, swrBest: s.swrBest, fBest: s.fBest / MHZ, swrWorst: s.swrWorst, swrMedian: s.swrMedian, pctLe2: s.pctLe2, zBest: zj(s.zBest), bw2: s.bw2 ? [s.bw2[0] / MHZ, s.bw2[1] / MHZ, s.bw2[2], s.bw2[3]] : null, dip: s.dip ? { f: s.dip.f / MHZ, swr: s.dip.swr } : null, deepest: s.deepest ? { f: s.deepest.f / MHZ, swr: s.deepest.swr } : null, tuner: s.tuner, atAntenna: s.atAntenna })),
    dips: Object.fromEntries(Object.entries(summ.dips).map(([k, v]) => [k, v.map((d) => ({ f: d.f / MHZ, swr: d.swr, z: zj(d.z) }))])),
    markers: summ.markers.map((m) => ({ f: m.f / MHZ, swr: m.swr, rl: m.rl, z: zj(m.z) })),
    sweeps, overlays, dtf, comparisons, spikes: summ.spikes.map((x) => ({ sweep: x.sweep, f: x.f / MHZ })),
    verdict: comparisons.length ? comparisons.map((c) => c.level).reduce<Level>((a, l) => (l === 'changed' || (l === 'watch' && a === 'ok') ? l : a), 'ok') : null,
  };
}
function curve(s: SweepData): { f: number[]; swr: number[] } {
  let low = 0;
  for (let i = 1; i < s.mag.length; i++) if (s.mag[i]! < s.mag[low]!) low = i;
  const idx = thin(s.f.map((_, i) => i), 600, low);
  return { f: idx.map((i) => r6(s.f[i]! / MHZ)), swr: idx.map((i) => Math.round(rf.swrFromMag(s.mag[i]!) * 1000) / 1000) };
}

export function touchstone(log: Log, id: number): string {
  const run = loadRun(log, id);
  const pts: [number, number, number][] = [];
  for (const s of Object.values(run.sweeps)) if (s.g) s.f.forEach((f, i) => pts.push([f, s.g!.re[i]!, s.g!.im[i]!]));
  pts.sort((a, b) => a[0] - b[0]);
  const out = [`! ${antennaName(log, run.antennaId) ?? 'antenna'}, ${run.taken}, measured at the ${run.location}`, `! note: ${run.note}`, '# Hz S RI R 50'];
  let last = -1;
  for (const [f, re, im] of pts) { if (f <= last) continue; last = f; out.push(`${Math.round(f)} ${re.toFixed(6)} ${im.toFixed(6)}`); }
  return out.join('\n') + '\n';
}

/** (Hz, S11) from a Touchstone .s1p/.s2p (RI, MA or DB, any reference impedance), referred to 50 ohm. */
export function readTouchstone(text: string): Scan {
  let unit = 1e9, fmt = 'MA', z0 = 50;
  const s: Scan = { f: [], re: [], im: [] };
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.split('!')[0]!.trim();
    if (!line) continue;
    if (line.startsWith('#')) {
      const t = line.slice(1).trim().toUpperCase().split(/\s+/);
      t.forEach((w, i) => {
        if (w === 'HZ') unit = 1; else if (w === 'KHZ') unit = 1e3; else if (w === 'MHZ') unit = 1e6; else if (w === 'GHZ') unit = 1e9;
        else if (w === 'RI' || w === 'MA' || w === 'DB') fmt = w; else if (w === 'R' && t[i + 1]) z0 = Number(t[i + 1]) || 50;
      });
      continue;
    }
    const [f, a, b] = line.split(/\s+/).map(Number);
    if (![f, a, b].every((x) => Number.isFinite(x))) continue;
    let re: number, im: number;
    if (fmt === 'RI') { re = a!; im = b!; } else { const m = fmt === 'DB' ? 10 ** (a! / 20) : a!, ang = (b! * Math.PI) / 180; re = m * Math.cos(ang); im = m * Math.sin(ang); }
    if (z0 !== 50) { const z = rf.impedance(re, im, z0); const g = rf.gammaFromZ(z.re, z.im, 50); re = g.re; im = g.im; }
    s.f.push(f! * unit); s.re.push(re); s.im.push(im);
  }
  return s;
}

// Words in a field-capture label that say where it was measured (checked in this order)
const LOCATION_WORDS: [string, string][] = [['flat-top', 'feedpoint'], ['center insulator', 'feedpoint'], ['centre insulator', 'feedpoint'], ['feedpoint', 'feedpoint'], ['feed point', 'feedpoint'],
  ['junction', 'junction'], ['arrestor', 'arrestor'], ['arrester', 'arrestor'], ['ground block', 'ground block'], ['shack', 'shack']];
export const inferLocation = (label: string): string | null => LOCATION_WORDS.find(([w]) => label.toLowerCase().includes(w))?.[1] ?? null;

// A full measurement is a few thousand points; the analysis of far more would hold the server for a long time.
const MAX_IMPORT = 10_000;
const TOO_MANY = `at most ${MAX_IMPORT} points in one import`;
/** The points of a capture or a saved scan, by the longest list of each sweep. */
function pointsIn(sweeps: unknown[]): number {
  return sweeps.reduce<number>((n, w) => {
    const x = (w ?? {}) as Record<string, unknown>;
    return n + Math.max(1, ...['f', 'freq_hz', 're', 'im', 'rl', 'rlLo', 'rlHi'].map((k) => (Array.isArray(x[k]) ? (x[k] as unknown[]).length : 0)));
  }, 0);
}

/** POST /api/vna/import: a saved scan (JSON), a Mac field capture (raw, calibrated here), or a .s1p file. */
export function importScan(log: Log, body: unknown, q: URLSearchParams): { id: number; duplicate?: boolean } {
  const antenna = Number(q.get('antenna') ?? (body as Record<string, unknown>)?.antennaId);
  if (!Number.isInteger(antenna) || antenna < 1) throw new Bad('which antenna? (?antenna=)');
  const where = (q.get('location') ?? '').trim().toLowerCase().slice(0, 30);
  const note = (q.get('note') ?? '').slice(0, 200);
  const takenQ = q.get('taken') ?? '';
  const when = (t: unknown) => (typeof t === 'string' && /^\d{4}-\d{2}-\d{2}/.test(t) && !Number.isNaN(Date.parse(t)) ? t : now());
  const dup = (key: string | null) => (key ? (log.db.prepare('SELECT id FROM vna_scans WHERE import_key = ?').get(key) as { id: number } | undefined) : undefined);
  if (typeof body === 'string') {
    const s = readTouchstone(body);
    if (s.f.length < 2) throw new Bad('no S11 data found: expected a Touchstone .s1p file');
    if (s.f.length > MAX_IMPORT) throw new Bad(TOO_MANY);
    const name = (q.get('name') ?? 'imported').replace(/\.(s1p|s2p)$/i, '').slice(0, 40) || 'imported';
    return { id: saveScan(log, { antennaId: antenna, taken: when(takenQ), location: where || 'shack', source: 'file', note: note || name, sweeps: [{ name, ...s }] }) };
  }
  const b = (body ?? {}) as Record<string, unknown>;
  if (Array.isArray(b.sweeps) && pointsIn(b.sweeps) > MAX_IMPORT) throw new Bad(TOO_MANY);
  // the Mac capture kit: {kind: 'scan', label, time, raw, sweeps: [{name, start_hz, stop_hz, points, freq_hz, re, im}]}
  if (b.kind === 'scan' && Array.isArray(b.sweeps)) {
    const label = String(b.label ?? '');
    const key = `capture:${String(b.time ?? '')}:${label}`;
    const d = dup(key);
    if (d) return { id: d.id, duplicate: true };
    const cal: Record<string, unknown> = {};
    const sweeps = (b.sweeps as Record<string, unknown>[]).map((w) => {
      const s: Scan = { f: (w.freq_hz as number[]).map(Number), re: (w.re as number[]).map(Number), im: (w.im as number[]).map(Number) };
      if (b.raw !== false) {
        const t = termsFor(log, { start: Number(w.start_hz), stop: Number(w.stop_hz), points: Number(w.points) }, s.f);
        if (!t) throw new Bad(`sweep ${String(w.name)}: no calibration covers it here; calibrate first`);
        cal[String(w.name)] = { when: t.when, how: t.how };
        return { name: String(w.name), ...correct(s, t.terms) };
      }
      return { name: String(w.name), ...s };
    });
    return { id: saveScan(log, { antennaId: antenna, taken: when(b.time), location: where || inferLocation(label) || 'shack', source: 'field', note: note || label, meta: { device: b.device, calibration: b.raw === false ? "NanoVNA's own calibration" : cal }, importKey: key, sweeps }) };
  }
  // a scan saved by the desktop tool (or exported from here): {taken, location, source, note, spots, meta, importKey, sweeps: [{name, f, re, im | rl}]}
  if (Array.isArray(b.sweeps)) {
    const key = typeof b.importKey === 'string' ? b.importKey.slice(0, 120) : null;
    const d = dup(key);
    if (d) return { id: d.id, duplicate: true };
    const arr = (v: unknown) => (Array.isArray(v) ? v.map(Number) : undefined);
    const sweeps = (b.sweeps as Record<string, unknown>[]).map((w) => {
      const f = arr(w.f);
      if (!f?.length) throw new Bad('a sweep without frequencies');
      return { name: String(w.name ?? 'sweep').slice(0, 40), f, re: arr(w.re), im: arr(w.im), rl: arr(w.rl), rlLo: arr(w.rlLo), rlHi: arr(w.rlHi) };
    });
    const spots = Array.isArray(b.spots) ? (b.spots as Record<string, unknown>[]).map((s) => ({ f: Number(s.f), z: [Number((s.z as number[])[0]), Number((s.z as number[])[1])] as [number, number], label: String(s.label ?? '') })) : [];
    const src = ['scan', 'tool', 'file', 'screenshot', 'field'].includes(String(b.source)) ? String(b.source) : 'file';
    return { id: saveScan(log, { antennaId: antenna, taken: when(b.taken), location: where || String(b.location ?? 'shack').toLowerCase().slice(0, 30), source: src, note: String(b.note ?? note).slice(0, 300), spots, meta: b.meta ?? {}, importKey: key, sweeps }) };
  }
  throw new Bad('not a scan: send a .s1p file, a field capture or a saved scan');
}

// ---- jobs: calibrate and measure -------------------------------------------------------------------------------

const HOLD_REASON = 'the NanoVNA is measuring (it may be on the radio\'s coax)';
/** One of the server's own jobs may have the radio on the air: the analyzer could be on the same coax. */
function notKeyed(log: Log): void {
  const who = rigHolders(log).find((o) => KEYING_JOBS.has(o));
  if (who) throw new Bad(`${who} has the radio, which may be transmitting: wait for it to stop`);
  if (morseSending(log)) throw new Bad('the radio may still be sending CW: wait for it, or press Stop');
}
function startJob(cfg: Config, log: Log, kind: Job['kind'], label: string, total: number, work: (j: Job) => Promise<unknown>): Job {
  const st = stateOf(log);
  if (st.job && !st.job.finished) throw new Bad(`the NanoVNA is busy: ${st.job.label}`);
  if (st.liveBusy) throw new Bad('the live view is using the NanoVNA');
  const hub = hubFor(log, cfg);
  const tx = [...hub.instances.values()].find((i) => i.status?.transmitting);
  if (tx) throw new Bad('WSJT-X is transmitting: wait for it to stop');
  notKeyed(log);
  const job: Job = { id: ++st.jobs, kind, label, started: now(), done: 0, total, text: 'starting' };
  st.job = job;
  hub.holdTx(HOLD_REASON, 15 * 60_000);
  void work(job).then((r) => { job.result = r; job.text = 'done'; }, (e: Error) => { job.error = e.message; job.text = 'failed'; })
    .finally(() => { job.finished = now(); hub.releaseTx(); });
  return job;
}

/** Grids the calibration covers: every sweep of the chosen antennas' profiles (all profiled antennas by default). */
function calGrids(log: Log, antennas: number[]): Sweep[] {
  const ids = antennas.length ? antennas : (log.db.prepare('SELECT antenna_id FROM vna_profiles').all() as { antenna_id: number }[]).map((r) => r.antenna_id);
  const grids = new Map<string, Sweep>();
  for (const id of ids) { const p = getProfile(log, id); if (p) for (const s of sweepsOf(p)) grids.set(gridKey(s), s); }
  return [...grids.values()].sort((a, b) => a.start - b.start || a.stop - b.stop);
}

export function calibrate(cfg: Config, log: Log, standard: string, antennas: number[]): Job {
  if (!STANDARDS.includes(standard as Standard)) throw new Bad('standard: open, short or load');
  const std = standard as Standard, st = stateOf(log);
  if (std === 'open' || !st.cal) {
    if (std !== 'open') throw new Bad('start with the OPEN standard');
    const grids = calGrids(log, antennas);
    if (!grids.length) throw new Bad('no antenna has a NanoVNA profile yet: pick a template for one first');
    st.cal = { grids, raw: {}, antennas };
  }
  const cal = st.cal;
  // three reads, combined by median: the NanoVNA's own spurs (multiples of its 26 MHz crystal) and an odd spike are
  // thrown out, which the mean of two did not do (seen at 975 and 1040 MHz in the 2026-12-15 calibration)
  const reads = 3;
  return startJob(cfg, log, 'calibrate', `calibrating: ${std.toUpperCase()}`, cal.grids.length, async (job) => {
    const got = new Map<string, Scan>();
    for (const g of cal.grids) {
      job.text = `${std.toUpperCase()}: ${describeSweep(g)}`;
      got.set(gridKey(g), await st.vna.scan(g.start, g.stop, g.points, { raw: true, reads }));
      job.done++;
    }
    cal.raw[std] = got;
    if (std !== 'load' || !cal.raw.open || !cal.raw.short) return { standard: std, next: std === 'open' ? 'short' : std === 'short' ? 'load' : null };
    // all three: check, solve, save
    const problems = new Map<string, string[]>();
    for (const g of cal.grids) {
      const k = gridKey(g);
      for (const p of checkStandards({ open: cal.raw.open.get(k)!, short: cal.raw.short.get(k)!, load: got.get(k)! })) problems.set(p, [...(problems.get(p) ?? []), describeSweep(g)]);
    }
    if (problems.size) { st.cal = null; return { standard: std, ok: false, problems: [...problems].map(([p, w]) => `${p} (${w.join('; ')})`) }; }
    const info = st.vna.info;
    const device = info ? `${info.board} ${info.version}` : '';
    const t = now();
    const put = log.db.prepare('INSERT INTO vna_cal (grid, start, stop, points, terms, taken, device, reads, load_rl) VALUES (?,?,?,?,?,?,?,?,NULL) ON CONFLICT(grid) DO UPDATE SET start=excluded.start, stop=excluded.stop, points=excluded.points, terms=excluded.terms, taken=excluded.taken, device=excluded.device, reads=excluded.reads, load_rl=NULL');
    for (const g of cal.grids) {
      const k = gridKey(g);
      put.run(k, g.start, g.stop, g.points, JSON.stringify(solveCal(cal.raw.open.get(k)!, cal.raw.short.get(k)!, got.get(k)!)), t, device, reads);
    }
    // The LOAD is still on: read it once more on every grid and correct it, it should reflect almost nothing. That is a
    // repeat check (nothing moved, no connector came loose between readings), not a test of the standards themselves, so
    // each grid keeps its own figure (until 2026-12-15 the first grid's was stamped on all of them) and the worst is shown.
    const setRl = log.db.prepare('UPDATE vna_cal SET load_rl = ? WHERE grid = ?');
    let worst = Infinity;
    for (const g of cal.grids) {
      job.text = `checking the LOAD: ${describeSweep(g)}`;
      const again = await st.vna.scan(g.start, g.stop, g.points, { raw: true });
      const c = correct(again, termsFor(log, g, again.f)!.terms), ms = rf.mags(c).sort((a, b) => a - b);
      const rl = rf.returnLoss(ms[Math.floor(0.95 * (ms.length - 1))]!);
      setRl.run(rl, gridKey(g));
      worst = Math.min(worst, rl);
    }
    st.cal = null;
    return { standard: std, ok: true, problems: [], loadRlDb: worst, grids: cal.grids.length };
  });
}

export function measure(cfg: Config, log: Log, antennaId: number, location: string, note: string): Job {
  const profile = getProfile(log, antennaId);
  if (!profile) throw new Bad('this antenna has no NanoVNA profile yet');
  const sweeps = sweepsOf(profile);
  const missing = sweeps.filter((s) => !termsFor(log, s, Array.from({ length: s.points }, (_, i) => s.start + ((s.stop - s.start) * i) / Math.max(1, s.points - 1))));
  if (missing.length) throw new Bad(`calibrate first: no calibration covers ${missing.map((s) => s.name).join(', ')}`);
  const st = stateOf(log), where = location.trim().toLowerCase().slice(0, 30) || profile.location;
  return startJob(cfg, log, 'measure', `measuring ${antennaName(log, antennaId) ?? 'the antenna'}`, sweeps.length, async (job) => {
    const out: { name: string; f: number[]; re: number[]; im: number[] }[] = [];
    const cal: Record<string, { when: string; how: string }> = {};
    for (const s of sweeps) {
      job.text = `${s.name}: ${describeSweep(s)}${profile.average >= 3 ? `, median of ${profile.average}` : profile.average === 2 ? ', average of 2' : ''}`;
      const raw = await st.vna.scan(s.start, s.stop, s.points, { raw: true, reads: profile.average });
      const t = termsFor(log, s, raw.f);
      if (!t) throw new VnaError(`sweep ${s.name} lost its calibration`);
      cal[s.name] = { when: t.when, how: t.how };
      out.push({ name: s.name, ...correct(raw, t.terms) });
      job.done++;
    }
    const info = st.vna.info;
    const id = saveScan(log, { antennaId, taken: now(), location: where, source: 'scan', note, meta: { device: info ? { board: info.board, firmware: info.version, port: info.port } : {}, calibration: cal, average: profile.average, vf: profile.coax.vf }, sweeps: out });
    return { scanId: id };
  });
}

/** One quick sweep for the live view: calibrated when a calibration covers it, against the profile's impedance. */
export async function live(cfg: Config, log: Log, antennaId: number, b: Record<string, unknown>) {
  const st = stateOf(log);
  if (st.job && !st.job.finished) throw new Bad(`the NanoVNA is busy: ${st.job.label}`);
  if (st.liveBusy) throw new Bad('a live sweep is already running');
  const profile = getProfile(log, antennaId) ?? TEMPLATES.hfWire!.profile;
  let s: { start: number; stop: number; points: number };
  if (typeof b.sweep === 'string') {
    const sw = sweepsOf(profile).find((x) => x.name === b.sweep);
    if (!sw) throw new Bad(`no sweep ${b.sweep}`);
    s = { start: sw.start, stop: sw.stop, points: Math.min(sw.points, 401) };
  } else {
    const start = Number(b.start) * MHZ, stop = Number(b.stop) * MHZ, points = Math.round(Number(b.points ?? 201));
    if (!(start >= 10e3 && start < stop && stop <= 1500e6)) throw new Bad('start and stop in MHz, 0.01 to 1500');
    if (!(points >= 11 && points <= 401)) throw new Bad('points: 11 to 401');
    s = { start, stop, points };
  }
  const hub = hubFor(log, cfg);
  if ([...hub.instances.values()].some((i) => i.status?.transmitting)) throw new Bad('WSJT-X is transmitting: wait for it to stop');
  notKeyed(log);
  hub.holdTx(HOLD_REASON, 20_000); // each frame renews it; it lapses 20 s after the live view stops
  st.liveBusy = true;
  try {
    const raw = await st.vna.scan(s.start, s.stop, s.points, { raw: true });
    const t = termsFor(log, s, raw.f);
    const g = t ? correct(raw, t.terms) : raw;
    const gz = rf.renormalize({ re: g.re, im: g.im }, profile.z0);
    const swr = rf.mags(gz).map(rf.swrFromMag);
    let i = 0;
    for (let k = 1; k < swr.length; k++) if (swr[k]! < swr[i]!) i = k;
    return { f: g.f.map((x) => x / MHZ), swr: swr.map((x) => Math.round(x * 1000) / 1000), best: { f: g.f[i]! / MHZ, swr: swr[i]! }, calibrated: t?.how ?? null, z0: profile.z0, markers: profile.markers.filter((m) => m * MHZ >= s.start && m * MHZ <= s.stop) };
  } finally { st.liveBusy = false; }
}

export function status(cfg: Config, log: Log) {
  const st = stateOf(log), a = st.agent;
  return {
    agent: { online: a.online(), present: a.present, port: a.port, error: a.error, host: a.host, lastSeen: a.seen ? new Date(a.seen).toISOString() : null },
    device: st.vna.info ? { board: st.vna.info.board, firmware: st.vna.info.version, maxPoints: st.vna.info.maxPoints, rescans: st.vna.rescans, lastBad: st.vna.lastBad } : null,
    job: st.job, live: st.liveBusy, calibrating: st.cal ? { done: STANDARDS.filter((s) => st.cal!.raw[s]), grids: st.cal.grids.length } : null,
    calibration: calRows(log).map((r) => ({ grid: r.grid, start: r.start / MHZ, stop: r.stop / MHZ, points: r.points, taken: r.taken, ageDays: calAgeDays(r.taken), device: r.device, loadRlDb: r.load_rl })),
    txHeld: hubFor(log, cfg).heldReason(),
  };
}

// ---- routes -----------------------------------------------------------------------------------------------------

const obj = async (c: Ctx): Promise<Record<string, unknown>> => {
  const b = await c.body();
  if (typeof b === 'string') { try { const j = JSON.parse(b || '{}'); return j && typeof j === 'object' ? j : {}; } catch { throw new Bad('expected a JSON body'); } }
  return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>;
};
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) {
    if (e instanceof Bad || e instanceof VnaError) return new Reply(422, { error: e.message });
    if (e instanceof NotFound) return new Reply(404, { error: e.message });
    throw e;
  }
};
const idOf = (c: Ctx) => Number(c.params.id);
const R = (rest: string) => new RegExp(`^/api/vna${rest}$`);

export const vna: Feature = {
  name: 'vna',
  schema: SCHEMA,
  routes: [
    { method: 'GET', path: '/api/vna/status', handle: ({ cfg, log }) => status(cfg, log) },
    {
      // the shack PC helper: its report in, a job out (long poll, up to 20 s)
      method: 'POST', path: '/api/vna/agent', handle: wrap(async (c) => {
        const job = await stateOf(c.log).agent.poll(await obj(c));
        return { job };
      }),
    },
    {
      method: 'POST', path: '/api/vna/agent/result', handle: wrap(async (c) => {
        const b = await obj(c);
        return { ok: stateOf(c.log).agent.result(Number(b.id), b.outputs, b.error) };
      }),
    },
    {
      method: 'GET', path: '/api/vna/profiles', handle: ({ log }) => ({
        templates: Object.fromEntries(Object.entries(TEMPLATES).map(([k, t]) => [k, t.label])),
        coax: Object.fromEntries(Object.entries(rf.COAX).map(([k, c]) => [k, { label: c.label, vf: c.vf, z0: c.z0 }])),
        bands: Object.keys(BANDS),
        profiles: (log.db.prepare('SELECT antenna_id FROM vna_profiles').all() as { antenna_id: number }[]).map((r) => ({ antennaId: r.antenna_id, profile: getProfile(log, r.antenna_id) })).filter((p) => p.profile),
      }),
    },
    { method: 'PUT', path: R('/profiles/(?<id>\\d+)'), handle: wrap(async (c) => ({ antennaId: idOf(c), profile: saveProfile(c.log, idOf(c), await obj(c)) })) },
    { method: 'DELETE', path: R('/profiles/(?<id>\\d+)'), handle: wrap((c) => { c.log.db.prepare('DELETE FROM vna_profiles WHERE antenna_id = ?').run(idOf(c)); return { ok: true }; }) },
    {
      method: 'POST', path: '/api/vna/calibrate', handle: wrap(async (c) => {
        const b = await obj(c);
        const ants = Array.isArray(b.antennas) ? b.antennas.map(Number).filter((n) => Number.isInteger(n) && n > 0) : [];
        return calibrate(c.cfg, c.log, String(b.standard ?? ''), ants);
      }),
    },
    { method: 'POST', path: '/api/vna/calibrate/cancel', handle: wrap((c) => { stateOf(c.log).cal = null; return { ok: true }; }) },
    {
      method: 'POST', path: '/api/vna/measure', handle: wrap(async (c) => {
        const b = await obj(c);
        return measure(c.cfg, c.log, Number(b.antenna), String(b.location ?? ''), String(b.note ?? '').slice(0, 300));
      }),
    },
    { method: 'GET', path: '/api/vna/job', handle: ({ log }) => ({ job: stateOf(log).job }) },
    { method: 'POST', path: '/api/vna/live', handle: wrap(async (c) => { const b = await obj(c); return live(c.cfg, c.log, Number(b.antenna), b); }) },
    { method: 'GET', path: '/api/vna/scans', handle: ({ log, url }) => listScans(log, Number(url.searchParams.get('antenna')) || undefined) },
    {
      method: 'GET', path: R('/scans/(?<id>\\d+)\\.s1p'), handle: wrap((c) => new Reply(200, touchstone(c.log, idOf(c)), 'text/plain')),
    },
    { method: 'GET', path: R('/scans/(?<id>\\d+)'), handle: wrap((c) => analyse(c.log, idOf(c))) },
    {
      method: 'DELETE', path: R('/scans/(?<id>\\d+)'), handle: wrap((c) => {
        scanRow(c.log, idOf(c));
        c.log.db.prepare('DELETE FROM vna_baselines WHERE scan_id = ?').run(idOf(c));
        c.log.db.prepare('DELETE FROM vna_sweeps WHERE scan_id = ?').run(idOf(c));
        c.log.db.prepare('DELETE FROM vna_scans WHERE id = ?').run(idOf(c));
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: R('/scans/(?<id>\\d+)/baseline'), handle: wrap((c) => {
        const r = scanRow(c.log, idOf(c));
        c.log.db.prepare('INSERT INTO vna_baselines (antenna_id, location, scan_id) VALUES (?,?,?) ON CONFLICT(antenna_id, location) DO UPDATE SET scan_id = excluded.scan_id').run(r.antenna_id, r.location, r.id);
        return { ok: true };
      }),
    },
    {
      method: 'POST', path: '/api/vna/import', handle: wrap(async (c) => {
        const b = await c.body();
        let body: unknown = b;
        if (typeof b === 'string' && b.trimStart().startsWith('{')) { try { body = JSON.parse(b); } catch { throw new Bad('broken JSON'); } }
        return importScan(c.log, body, c.url.searchParams);
      }),
    },
  ],
};
