// Invented NanoVNA scans for the Rust tests (tests/contract_vna.rs): antennas modelled from circuit theory, never a real
// measurement. Shapes: open, short, matched, a resonant dipole, a long coax with a fault, a multiband wire, noise,
// spikes, a few points, a sweep known by return loss only.

export function rng(seed: number) {
  let s = (seed >>> 0) || 1;
  const next = () => { s ^= s << 13; s >>>= 0; s ^= s >>> 17; s ^= s << 5; s >>>= 0; return s / 4294967296; };
  return {
    next,
    between: (a: number, b: number) => a + next() * (b - a),
    int: (a: number, b: number) => a + Math.floor(next() * (b - a + 1)),
    pick: <T>(a: T[]): T => a[Math.floor(next() * a.length)]!,
    chance: (p: number) => next() < p,
  };
}
export type Rng = ReturnType<typeof rng>;

type C = [number, number];
const mul = (a: C, b: C): C => [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
const gammaOfZ = (r: number, x: number): C => { const d = (r + 50) ** 2 + x * x; return [((r - 50) * (r + 50) + x * x) / d, (100 * x) / d]; };

export interface Antenna {
  shape: string; lengthM: number; vf: number; loss: number; f0: number; q: number; r0: number; noise: number; fault: number; faultAt: number;
}
export function antenna(r: Rng, shape?: string): Antenna {
  return {
    shape: shape ?? r.pick(['open', 'short', 'matched', 'dipole', 'dipole', 'coaxfault', 'coaxfault', 'wire', 'noisy']),
    lengthM: r.chance(0.1) ? 0 : r.between(0.5, 45), vf: r.pick([0.66, 0.8, 0.84, 0.85]), loss: r.between(0.01, 0.25),
    f0: r.pick([3.7e6, 7.15e6, 14.2e6, 28.4e6, 146e6, 446e6, 1090e6]) * r.between(0.96, 1.04), q: r.between(4, 25), r0: r.between(15, 140),
    noise: r.chance(0.3) ? r.between(0, 0.03) : 0.001, fault: r.between(0.05, 0.5), faultAt: r.between(0.2, 0.8),
  };
}
function load(a: Antenna, f: number): C {
  if (a.shape === 'open') return [0.999, -0.0008 * (f / 1e8)];
  if (a.shape === 'short') return [-0.998, 0.0006 * (f / 1e8)];
  if (a.shape === 'matched') return [0.004, 0.002];
  const branch = (f0: number) => gammaOfZ(a.r0, a.r0 * a.q * (f / f0 - f0 / f));
  if (a.shape === 'wire') {
    const x = 400 * Math.sin((2 * Math.PI * f) / (a.f0 * 2)) ;
    return gammaOfZ(a.r0 + 150 * (1 - Math.cos((2 * Math.PI * f) / a.f0)), x);
  }
  return branch(a.f0);
}
/** The reflection seen at the near end of the line. */
export function gamma(a: Antenna, f: number, r: Rng): C {
  const turn = (d: number): C => {
    const ph = (-4 * Math.PI * f * d) / (299792458 * a.vf);
    const k = 10 ** (-(a.loss * d * Math.sqrt(f / 1e8)) / 10);
    return [k * Math.cos(ph), k * Math.sin(ph)];
  };
  let g = mul(load(a, f), turn(a.lengthM));
  if (a.shape === 'coaxfault' || a.noise > 0.002) {
    const e = mul([a.fault, 0], turn(a.lengthM * a.faultAt));
    g = [g[0] * (1 - a.fault) + e[0], g[1] * (1 - a.fault) + e[1]];
  }
  const n = a.shape === 'noisy' ? 0.05 : a.noise;
  return [g[0] + (r.next() - 0.5) * n, g[1] + (r.next() - 0.5) * n];
}

export function sweep(r: Rng, a: Antenna, name: string, startHz: number, stopHz: number, n: number, spikes = r.chance(0.2)) {
  const f: number[] = [], re: number[] = [], im: number[] = [];
  for (let i = 0; i < n; i++) {
    const x = startHz + ((stopHz - startHz) * i) / Math.max(1, n - 1);
    const g = gamma(a, x, r);
    f.push(x); re.push(g[0]); im.push(g[1]);
  }
  if (spikes && n > 8) for (let k = 0; k < 3; k++) { const i = r.int(1, n - 2); re[i] = re[i]! + r.pick([-0.2, 0.2, 0.08]); }
  return { name, f, re, im };
}

/** A profile as a client might send it: a template, changed, sometimes with rubbish in it. */
export function rawProfile(r: Rng, templates: Record<string, { profile: unknown }>): Record<string, unknown> {
  const p = JSON.parse(JSON.stringify(templates[r.pick(Object.keys(templates))]!.profile)) as Record<string, any>;
  if (r.chance(0.4)) p.kind = r.pick(['resonant', 'multiband', 'broadband']);
  if (r.chance(0.4)) p.z0 = r.pick([50, 75, '75', 300, 0, null, 'x']);
  if (r.chance(0.6)) p.coax = { type: r.pick(['RG-8X', 'RG-58', 'RG-213', 'LMR-400', 'RG-6', 'LMR-240', 'ladder']), lengthFt: r.pick([null, '', 0, 12, 55.5, '80', 140, 5000, r.between(1, 200)]), vf: r.pick([0.66, 0.8, 0.85, 2, '0.7']) };
  if (r.chance(0.4)) p.markers = r.pick([[], [7.1, 14.2], ['146.52', 446, 'x', 2000], [3.6, 28.4, 1090], [r.between(1, 500)], [1.8, 55], [50, 900, 14.525], [30.55, 4.25, 480, 1500]]);
  if (r.chance(0.3)) p.dtfSweep = r.pick([null, 'wide', 'coax', '', 5]);
  if (r.chance(0.3)) p.thresholds = { gammaWatch: r.pick([0.01, 0.05, '0.02', null]), gammaChange: r.pick([0.02, 0.1, 5]), dipShiftPct: r.pick([0.5, 2, 10]), dtfNewDb: r.pick([1, 6, 20]) };
  if (r.chance(0.3)) p.bandMargin = r.pick([0, 0.5, 1, 3, 9, '2']);
  if (r.chance(0.3)) p.average = r.pick([1, 2.4, 3, 99, 'three']);
  if (r.chance(0.3)) p.bandPoints = r.pick([11, 50.5, 101, 401, 9000]);
  if (r.chance(0.2)) p.location = r.pick(['  Junction ', 'FEEDPOINT', '', 'Attic Hatch With A Very Long Name Indeed', 7]);
  if (r.chance(0.1)) p.bands = r.pick([['20m'], ['80m', '40m'], [], ['2m', '70cm', '33cm', '23cm'], ['11m'], [20]]);
  if (r.chance(0.08)) p.sweeps = r.pick([[{ name: ' only ', start: '1.8', stop: 30, points: 101.6, analyze: ['20m', '40m'] }], [{ name: '', start: 1, stop: 2, points: 20 }], [{ name: 'x', start: 5, stop: 2, points: 20 }], [{ name: 'x', start: 1, stop: 2, points: 3 }], [{ name: 'a', start: 1, stop: 2, points: 20 }, { name: 'a', start: 3, stop: 4, points: 20 }], [{ name: 'x', start: 1, stop: 2, points: 20, analyze: ['nope'] }], [null], [{ name: 7, start: 1, stop: 60, points: 101 }, { name: '3', start: 1, stop: 60, points: 101 }]]);
  return p;
}
