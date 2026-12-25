// Puts invented antennas, profiles, calibrations and scans into a log, through the TypeScript's own functions.

import { antenna, rawProfile, rng, sweep, type Antenna, type Rng } from './vna-cases.ts';
import type { Log } from '../../../../../src/db.ts';
import * as vna from '../../../../../src/features/vna/index.ts';
import { TEMPLATES, sweepsOf, gridKey, type Profile } from '../../../../../src/features/vna/profiles.ts';
import { solveCal } from '../../../../../src/features/vna/device.ts';

const PLACES = ['shack', 'shack', 'shack', 'junction', 'feedpoint', 'arrestor', 'ground block'];

function calibration(log: Log, r: Rng, grids: { start: number; stop: number; points: number }[]) {
  const put = log.db.prepare('INSERT OR REPLACE INTO vna_cal (grid, start, stop, points, terms, taken, device, reads, load_rl) VALUES (?,?,?,?,?,?,?,?,NULL)');
  for (const g of grids) {
    const f = Array.from({ length: g.points }, (_, i) => Math.round(g.start + ((g.stop - g.start) * i) / Math.max(1, g.points - 1)));
    const std = (re: number, im: number) => ({ f, re: f.map(() => re + (r.next() - 0.5) * 0.05), im: f.map((x) => im + (x / 1e9) * 0.1) });
    put.run(gridKey(g), g.start, g.stop, g.points, JSON.stringify(solveCal(std(0.95, 0.02), std(-0.96, -0.01), std(0.01, 0.005))), '2025-06-01T12:00:00.000Z', 'NanoVNA-H4 1.2', 3);
  }
}

/** One scan of a profile's sweeps (some left out, a few points now and then), of antenna `a`. */
function scan(r: Rng, p: Profile, a: Antenna) {
  const few = r.chance(0.08);
  let specs = sweepsOf(p).filter(() => r.chance(0.85));
  if (!specs.length) specs = sweepsOf(p).slice(0, 1);
  if (!specs.length) specs = [{ name: 'wide', start: 1.8e6, stop: 55e6, points: 201, bands: [] }];
  return specs.slice(0, 6).map((s) => {
    const n = few ? r.pick([1, 2, 3, 8, 9, 11]) : Math.min(s.points, r.pick([51, 101, 201, 401, 851]));
    const w = sweep(r, a, s.name, s.start, s.stop, n);
    if (r.chance(0.05)) return { name: w.name, f: w.f, rl: w.re.map((re, i) => Math.round(-200 * Math.log10(Math.max(1e-3, Math.hypot(re, w.im[i]!)))) / 10), ...(r.chance(0.5) ? { rlLo: w.re.map(() => r.int(1, 20)), rlHi: w.re.map(() => r.int(20, 40)) } : {}) };
    return w;
  });
}

export interface Seeded { antennas: number[]; scans: number[] }

export function seedVna(log: Log, seed: number, nAntennas: number, nScans: number): Seeded {
  const r = rng(seed);
  const antennas: number[] = [], profiles = new Map<number, Profile>(), kinds = new Map<number, Antenna>();
  const add = log.db.prepare("INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES (?, '', '[]', 'up', '', ?, '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z')");
  const grids = new Map<string, { start: number; stop: number; points: number }>();
  const shapes = ['open', 'short', 'matched', 'dipole', 'coaxfault', 'wire', 'noisy'];
  for (let i = 0; i < nAntennas; i++) {
    const id = Number(add.run(`Invented ${i + 1} café`, i + 100).lastInsertRowid);
    antennas.push(id);
    let p: Profile | null = null;
    if (i % 9 !== 8) {
      try { p = vna.saveProfile(log, id, r.chance(0.3) ? { template: r.pick(Object.keys(TEMPLATES)) } : { profile: rawProfile(r, TEMPLATES) }); } catch { p = vna.saveProfile(log, id, { template: r.pick(Object.keys(TEMPLATES)) }); }
    }
    const profile = p ?? TEMPLATES.hfWire!.profile;
    profiles.set(id, profile);
    kinds.set(id, antenna(r, shapes[i % shapes.length]));
    if (i < 6) for (const s of sweepsOf(profile)) grids.set(gridKey(s), s);
  }
  grids.set('wide', { start: 1e6, stop: 1500e6, points: 401 });
  calibration(log, r, [...grids.values()]);
  const scans: number[] = [];
  for (let k = 0; k < nScans; k++) {
    const id = antennas[k % antennas.length]!;
    const p = profiles.get(id)!;
    // the same antenna as before, a little different; now and then another line altogether, or broken
    const base = kinds.get(id)!;
    const a: Antenna = r.chance(0.6) ? { ...base, f0: base.f0 * r.between(0.97, 1.03), r0: base.r0 * r.between(0.8, 1.2), loss: base.loss * r.between(0.8, 1.6) }
      : r.chance(0.5) ? { ...base, lengthM: base.lengthM + r.between(-3, 8) } : antenna(r);
    const taken = `2025-0${r.int(1, 6)}-${String(r.int(10, 28))}T${String(r.int(10, 23))}:00:0${r.int(0, 2)}.000Z`;
    const spots = r.chance(0.15) ? [{ f: r.pick([7.1e6, 14.2e6, 146.52e6, p.markers[0] ? p.markers[0] * 1e6 : 3.6e6]), z: [r.between(5, 200), r.between(-80, 80)] as [number, number], label: 'invented' }] : [];
    const meta = r.chance(0.6) ? { calibration: { wide: { when: r.pick(['2025-06-01T12:00:00.000Z', '2025-01-01', '']), how: 'exact' }, coax: { when: '2025-03-02T01:02:03Z', how: 'interpolated' } }, average: 2, vf: 0.8, note: 'x\u0007"é' }
      : r.chance(0.3) ? { calibration: "NanoVNA's own calibration", device: { board: 'H4', 2: 1, big: 12345678901234, small: 0.000001 } } : {};
    scans.push(vna.saveScan(log, {
      antennaId: id, taken, location: r.pick(PLACES), source: r.pick(['scan', 'scan', 'field', 'file', 'tool', 'screenshot', 'other']), note: r.chance(0.3) ? 'invented note é' : '',
      spots, meta, importKey: r.chance(0.1) ? `seed-${seed}-${k}` : null, sweeps: scan(r, p, a),
    }));
  }
  const pin = log.db.prepare('INSERT OR REPLACE INTO vna_baselines (antenna_id, location, scan_id) SELECT antenna_id, location, id FROM vna_scans WHERE id = ?');
  for (let k = 0; k < scans.length; k += 17) pin.run(scans[r.int(0, scans.length - 1)]!);
  log.db.exec('CREATE TABLE IF NOT EXISTS perf_variants (id INTEGER PRIMARY KEY, antenna_id INTEGER, effective TEXT NOT NULL)');
  const cols = (log.db.prepare('PRAGMA table_info(perf_variants)').all() as { name: string; notnull: number; dflt_value: unknown; pk: number; type: string }[]);
  const need = cols.filter((c) => !c.pk && c.name !== 'antenna_id' && c.name !== 'effective' && c.notnull && c.dflt_value === null);
  const v = log.db.prepare(`INSERT INTO perf_variants (antenna_id, effective${need.map((c) => `, ${c.name}`).join('')}) VALUES (?, ?${need.map(() => ', ?').join('')})`);
  for (let k = 0; k < antennas.length; k += 3) v.run(antennas[k]!, r.pick(['2025-02-14T00:00:00.000Z', '2025-05-20', '2024-01-01T00:00:00Z']), ...need.map((c) => (/INT|REAL/i.test(c.type) ? k + 1 : `invented ${k}`)));
  return { antennas, scans };
}
