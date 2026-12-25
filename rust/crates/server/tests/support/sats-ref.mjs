// What satellite.js and src/features/sats.ts compute, for tests/sats_sgp4.rs: invented element sets of every orbit
// class, propagated to many times (bit patterns, so the comparison is exact), and their passes over DM79wa.
//
//   tsx sats-ref.mjs <out.json>
import { writeFileSync } from 'node:fs';
import * as satellite from 'satellite.js';
import { findPasses } from '../../../../../src/features/sats.ts';
import { gridToLatLon } from '../../../../../src/geo.ts';

let seed = 4711;
const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
const between = (a, b) => a + rnd() * (b - a);

const sum = (l) => [...l].reduce((n, c) => n + (c === '-' ? 1 : c >= '0' && c <= '9' ? Number(c) : 0), 0) % 10;
const exp = (v) => {
  if (v === 0) return ' 00000+0';
  let e = Math.floor(Math.log10(Math.abs(v))) + 1;
  let m = Math.round(Math.abs(v) / 10 ** (e - 5));
  if (m === 100000) { m = 10000; e += 1; }
  return `${v < 0 ? '-' : ' '}${String(m).padStart(5, '0')}${e <= 0 ? '-' : '+'}${Math.abs(e)}`;
};
const f = (v, w) => v.toFixed(4).padStart(w);
function tle(n, { inc, ecc, mm, bstar, day }) {
  const l1 = `1 ${String(n).padStart(5, '0')}U 26001A   26${day.toFixed(8).padStart(12, '0')}  .00000100  00000+0 ${exp(bstar)} 0  999`;
  const l2 = `2 ${String(n).padStart(5, '0')} ${f(inc, 8)} ${f(between(0, 359.999), 8)} ${ecc.toFixed(7).slice(2)} ${f(between(0, 359.999), 8)} ${f(between(0, 359.999), 8)} ${mm.toFixed(8).padStart(11)}    1`;
  return { line1: l1 + sum(l1), line2: l2 + sum(l2) };
}

// [name, how many, inclination, eccentricity, revolutions a day, B*]
const CLASSES = [
  ['leo', 30, [0, 100], [0, 0.02], [14, 15.8], [0, 3e-4]],
  ['iss', 10, [51.5, 51.7], [0, 0.001], [15.4, 15.6], [5e-5, 3e-4]],
  ['sun-synchronous', 20, [97, 99], [0, 0.003], [14.2, 15.2], [0, 2e-4]],
  ['decaying', 20, [30, 98], [0, 0.01], [16, 16.5], [1e-3, 5e-2]],
  ['very low perigee', 10, [20, 90], [0.01, 0.06], [15.3, 16.2], [1e-4, 1e-3]],
  ['negative drag', 5, [20, 90], [0, 0.01], [14, 15], [-3e-4, -1e-5]],
  ['eccentric near earth', 15, [10, 100], [0.1, 0.3], [9, 12], [1e-5, 3e-4]],
  ['retrograde near 180', 8, [179.0, 180], [0, 0.01], [13, 15], [0, 1e-4]],
  ['equatorial near earth', 6, [0, 0.01], [0, 0.0001], [13, 15], [0, 1e-4]],
  ['meo', 15, [50, 70], [0, 0.02], [1.9, 2.3], [0, 1e-4]],
  ['deep, no resonance', 20, [0, 100], [0, 0.4], [3, 6.3], [0, 1e-4]],
  ['geosynchronous', 20, [0, 15], [0, 0.002], [0.99, 1.01], [0, 1e-4]],
  ['geosynchronous inclined', 8, [30, 70], [0.05, 0.3], [0.95, 1.05], [0, 1e-4]],
  ['geosynchronous retrograde', 4, [170, 180], [0, 0.01], [0.99, 1.01], [0, 0]],
  ['molniya e under 0.65', 10, [62, 65], [0.5, 0.65], [1.95, 2.05], [0, 1e-4]],
  ['molniya e 0.65 to 0.7', 10, [62, 65], [0.65, 0.7], [1.95, 2.05], [0, 1e-4]],
  ['molniya e 0.7 to 0.715', 6, [62, 65], [0.7005, 0.7149], [1.95, 2.05], [0, 1e-4]],
  ['molniya e over 0.715', 15, [0, 100], [0.716, 0.76], [1.95, 2.05], [0, 1e-4]],
  ['transfer orbit', 10, [0, 30], [0.6, 0.74], [2.1, 2.6], [1e-5, 1e-3]],
  ['high elliptical', 10, [0, 90], [0.7, 0.95], [0.2, 0.9], [0, 1e-5]],
  ['lyddane, low inclination deep', 12, [0, 11], [0, 0.1], [1.5, 5], [0, 1e-5]],
];

const buf = new DataView(new ArrayBuffer(8));
const bits = (x) => { buf.setFloat64(0, x); return buf.getBigUint64(0).toString(16); };
const obs = gridToLatLon('DM79wa');
const sets = [];
let n = 10000;
for (const [cls, count, inc, ecc, mm, bstar] of CLASSES) {
  for (let i = 0; i < count; i++) {
    const t = tle(++n, { inc: between(...inc), ecc: between(...ecc), mm: between(...mm), bstar: between(...bstar), day: between(1, 360) });
    const rec = satellite.twoline2satrec(t.line1, t.line2);
    const epochMs = Date.UTC(2026, 0, 1) + (Number(t.line1.slice(20, 32)) - 1) * 86400_000;
    const initError = rec.error;
    const states = [];
    for (let k = 0; k < 120; k++) {
      // near the epoch, days out, months out, before it, and jumps back and forth (the resonance integrator restarts)
      const span = [3 * 3600_000, 3 * 86400_000, 40 * 86400_000, -10 * 86400_000, 900 * 86400_000][k % 5];
      const ms = Math.trunc(epochMs + rnd() * span);
      const pv = satellite.propagate(rec, new Date(ms));
      states.push([ms, pv ? [...[pv.position, pv.velocity].flatMap((v) => [bits(v.x), bits(v.y), bits(v.z)])] : rec.error]);
    }
    // passes of the first few of each class, from the TypeScript module itself
    let passes = null;
    const from = Math.trunc(epochMs + 86400_000);
    if (i < 6) passes = findPasses({ norad: n, name: `T${n}`, ...t }, obs, from, from + 48 * 3600_000, { kind: 'FM', mode: 'FM', active: true });
    sets.push({ cls, norad: n, ...t, initError, no: bits(rec.no), states, from, passes });
  }
}
writeFileSync(process.argv[2], JSON.stringify(sets));
