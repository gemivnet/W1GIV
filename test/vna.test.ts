// NanoVNA from the site: the RF maths, the one-port calibration, the helper's job queue, chunked scans, and a whole
// calibrate + measure run against a simulated analyser (imperfect raw front end, invented antenna) through the same
// long-poll path the shack PC helper uses.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { saveAntenna } from '../src/features/rigs/index.ts';
import { hubFor } from '../src/features/wsjtx.ts';
import * as rf from '../src/features/vna/rf.ts';
import { Agent, NanoVNA, VnaError, checkStandards, combine, correct, solveCal, type Scan } from '../src/features/vna/device.ts';
import { normalize, sweepsOf, TEMPLATES } from '../src/features/vna/profiles.ts';
import { atAntenna, compare, farEnd, spikesOf, summarize, sweepData, tunerNeeded, zAt, type Run } from '../src/features/vna/analysis.ts';
import { analyse, calibrate, importScan, inferLocation, listScans, measure, readTouchstone, saveProfile, stateOf, status } from '../src/features/vna/index.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cfg = { stations } as Config;
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };

test('rf: impedance and reflection round trip, SWR', () => {
  const g = rf.gammaFromZ(25, 10);
  const z = rf.impedance(g.re, g.im);
  assert.ok(Math.abs(z.re - 25) < 1e-9 && Math.abs(z.im - 10) < 1e-9);
  assert.equal(rf.swrFromMag(0), 1);
  assert.ok(Math.abs(rf.swrFromMag(1 / 3) - 2) < 1e-12);
  assert.ok(Math.abs(rf.returnLoss(0.1) - 20) < 1e-9);
  const r = rf.renormalize({ re: [0], im: [0] }, 75); // 50 ohm against 75: |g| = 0.2
  assert.ok(Math.abs(Math.hypot(r.re[0]!, r.im[0]!) - 0.2) < 1e-9);
});

test('rf: distance to fault finds a single reflection where it is', () => {
  const vf = 0.8, d = 10, f: number[] = [], re: number[] = [], im: number[] = [];
  for (let i = 0; i < 851; i++) {
    const x = 50e6 + ((900e6 - 50e6) * i) / 850, ph = (-4 * Math.PI * x * d) / (rf.C * vf);
    f.push(x); re.push(0.5 * Math.cos(ph)); im.push(0.5 * Math.sin(ph));
  }
  const t = rf.distanceToFault(f, { re, im }, vf);
  const pk = rf.dtfPeaks(t.d, t.db);
  const top = pk.reduce((a, b) => (b.db > a.db ? b : a));
  assert.ok(Math.abs(top.d - d) < 0.2, `peak at ${top.d} m`);
  assert.ok(Math.abs(top.db - 20 * Math.log10(0.5)) < 0.5, `${top.db} dB`);
});

/** A line with reflections (metres along it at VF 0.8, magnitude) on the 50-900 MHz grid, as one run. */
function lineRun(id: number, echoes: [number, number][]): Run {
  const f: number[] = [], re: number[] = [], im: number[] = [];
  for (let i = 0; i < 851; i++) {
    const x = 50e6 + ((900e6 - 50e6) * i) / 850;
    let a = 0, b = 0;
    for (const [d, g] of echoes) { const ph = (-4 * Math.PI * x * d) / (rf.C * 0.8); a += g * Math.cos(ph); b += g * Math.sin(ph); }
    f.push(x); re.push(a); im.push(b);
  }
  return { id, taken: `2026-01-0${id}T00:00:00Z`, location: 'shack', source: 'scan', note: '', sweeps: { wide: sweepData('wide', f, re, im) }, spots: [], z0: 50 };
}
test('compare: a reflection past the far end is the antenna; a line whose far end moved is not compared point by point', () => {
  const prof = normalize({ ...TEMPLATES.vhfUhf!.profile, bands: [], markers: [] });
  const cmp = (a: Run, b: Run) => compare(a, b, prof, summarize(a, prof), summarize(b, prof));
  const ref = lineRun(1, [[5, 0.05], [11, 0.4]]);
  assert.deepEqual(cmp(lineRun(2, [[5, 0.05], [11, 0.4]]), ref).filter((x) => x.level !== 'ok'), []);
  const past = cmp(lineRun(2, [[5, 0.05], [11, 0.4], [13, 0.08]]), ref).find((x) => x.item.startsWith('Reflection at'));
  assert.ok(past, 'the new reflection is reported');
  assert.match(past.hint!, /past the end of the coax/);
  const inside = cmp(lineRun(2, [[5, 0.05], [8, 0.15], [11, 0.4]]), ref).find((x) => x.item.startsWith('Reflection at'));
  assert.match(inside!.hint!, /check connectors/);
  const longer = cmp(lineRun(2, [[5, 0.05], [17, 0.4]]), ref);
  const end = longer.find((x) => x.item === 'Far end of the coax');
  assert.ok(end && end.level === 'changed' && /longer/.test(end.hint!), JSON.stringify(longer));
  assert.equal(longer.filter((x) => x.item.startsWith('Reflection at') || x.item.startsWith('Echo from far end')).length, 0);
  // a short jumper or a barrel moves the end too: never read as loss (both did before, at 2 ft and 1 ft)
  for (const dm of [0.6, 0.3]) {
    const j = cmp(lineRun(2, [[5, 0.05], [11 + dm, 0.4]]), ref);
    assert.ok(j.some((x) => x.item === 'Far end of the coax'), `${dm} m: ${JSON.stringify(j)}`);
    assert.equal(j.filter((x) => x.item.startsWith('Echo from far end') || x.item.startsWith('Reflection at')).length, 0, `${dm} m: ${JSON.stringify(j)}`);
  }
  // a line that ends sooner may be broken there
  const open = cmp(lineRun(2, [[5, 0.05], [6, 0.6]]), ref).find((x) => x.item === 'Far end of the coax');
  assert.match(open!.hint!, /open or shorted/);
  // a new bad connector is still found when the line also got longer
  const both = cmp(lineRun(2, [[5, 0.05], [8, 0.15], [17, 0.4]]), ref);
  assert.ok(both.some((x) => x.item === 'Far end of the coax'));
  assert.match(both.find((x) => x.item.startsWith('Reflection at'))!.hint!, /check connectors/);
  // the far end's echo bouncing a second time (twice its distance) is not a new reflection
  assert.equal(cmp(lineRun(2, [[5, 0.05], [11, 0.4], [22, 0.04]]), ref).filter((x) => x.item.startsWith('Reflection at')).length, 0);
});

test('farEnd: the strongest reflection past the port, not the most distant one near it', () => {
  assert.equal(farEnd([{ d: 0.1, db: -5 }, { d: 5, db: -20 }, { d: 17, db: -11 }, { d: 18.5, db: -12 }])!.d, 17);
  assert.equal(farEnd([{ d: 0.1, db: -5 }]), null);
});

test('summarize: from the shack the far end is picked out by its distance, so an adapter at the port does not count against the antenna', () => {
  const prof = normalize({ ...TEMPLATES.vhfUhf!.profile, markers: [] });
  // a strong adapter at the port, an arrestor at 5 m, and the antenna end at 17 m reflecting 0.15
  const run = lineRun(1, [[0.03, 0.19], [5.15, 0.07], [17.07, 0.15]]);
  const uhf = summarize(run, prof).bands.find((b) => b.band === '70cm')!.atAntenna!;
  assert.ok(uhf.gated && Math.abs(uhf.gated.magShack - 0.15) < 0.01, JSON.stringify(uhf));
  assert.ok(uhf.swrRange && uhf.swrRange[0] < uhf.swrAntenna && uhf.swrAntenna < uhf.swrRange[1]);
  assert.equal(uhf.uncertain, false);
});

test('spikes: one point off both neighbours is the analyser, a long line turning fast is not', () => {
  const run = lineRun(1, [[0.03, 0.05], [17, 0.3]]);
  const w = run.sweeps.wide!;
  assert.deepEqual(spikesOf(w), []);
  const flat = lineRun(2, [[0.03, 0.05]]), v = flat.sweeps.wide!;
  v.g!.re[700] = v.g!.re[700]! + 0.08; v.mag[700] = Math.hypot(v.g!.re[700]!, v.g!.im[700]!);
  assert.deepEqual(spikesOf(v), [700]);
  const prof = normalize({ ...TEMPLATES.vhfUhf!.profile, markers: [] });
  const sum = summarize(flat, prof);
  assert.equal(sum.spikes.length, 1);
  assert.ok(Math.abs(sum.spikes[0]!.f - 750e6) < 1);
});

test('zAt: between sweep points on a long line the reflection keeps its size', () => {
  const run = lineRun(1, [[17, 0.3]]);
  const z = zAt(run, 146.5e6)!; // halfway between two points 1 MHz apart, about 50 degrees of phase
  const g = Math.hypot((z.re - 50) ** 2 + z.im ** 2) / Math.hypot((z.re + 50) ** 2 + z.im ** 2);
  assert.ok(Math.abs(Math.sqrt(g) - 0.3) < 0.003, String(Math.sqrt(g)));
});

test('rf: coax loss with a mismatch, and the far end worked back from the shack', () => {
  assert.ok(Math.abs(rf.lineLossDb(1, 0) - 1) < 1e-9); // matched: just the coax
  assert.ok(rf.lineLossDb(0.3, 0.9) > 1.5); // SWR 19 on 0.3 dB of coax costs much more
  assert.ok(Math.abs(rf.coaxLossDb('RG-8X', 10, 100)! - 0.9) < 1e-9); // Belden 9258
  assert.equal(rf.coaxLossDb('nope', 10, 100), null);
  const p = normalize({ ...TEMPLATES.hfWire!.profile, coax: { type: 'RG-8X', lengthFt: 30, vf: 0.8 } });
  const j = atAntenna(p, 'junction', 7.15e6, rf.magFromSwr(18), null)!;
  assert.ok(Math.abs(j.swrAntenna - 18) < 1e-6 && j.swrShack < 18 && j.reachPct > 50 && j.reachPct < 75 && !j.uncertain);
  const s = atAntenna(p, 'shack', 7.15e6, rf.magFromSwr(2), null)!;
  assert.ok(s.swrAntenna > 2 && !s.uncertain);
  assert.equal(atAntenna(p, 'arrestor', 7.15e6, 0.5, null), null); // partway along: not worked out
});

// An imperfect raw front end, as the simulator in the desktop tool had it
const E00 = { re: 0.05, im: 0.03 }, E11 = { re: 0, im: 0.08 }, T = { re: 0.9, im: -0.05 };
function rawOf(g: rf.Cx): rf.Cx {
  const den = { re: 1 - (E11.re * g.re - E11.im * g.im), im: -(E11.re * g.im + E11.im * g.re) };
  const num = { re: T.re * g.re - T.im * g.im, im: T.re * g.im + T.im * g.re };
  const d = den.re ** 2 + den.im ** 2;
  return { re: E00.re + (num.re * den.re + num.im * den.im) / d, im: E00.im + (num.im * den.re - num.re * den.im) / d };
}
/** An invented antenna: series RLC resonant at 14.1 MHz, 50 ohm at resonance. */
const antenna = (f: number): rf.Cx => { const q = 8, f0 = 14.1e6; return rf.gammaFromZ(50, q * 50 * (f / f0 - f0 / f)); };
const STD: Record<string, (f: number) => rf.Cx> = { open: () => ({ re: 1, im: 0 }), short: () => ({ re: -1, im: 0 }), load: () => ({ re: 0, im: 0 }), antenna };

test('calibration: open/short/load recovers the true reflection through an imperfect front end', () => {
  const f = [7e6, 14e6, 21e6];
  const scanOf = (fn: (f: number) => rf.Cx): Scan => { const s: Scan = { f, re: [], im: [] }; for (const x of f) { const r = rawOf(fn(x)); s.re.push(r.re); s.im.push(r.im); } return s; };
  const t = solveCal(scanOf(STD.open!), scanOf(STD.short!), scanOf(STD.load!));
  const c = correct(scanOf(antenna), t);
  f.forEach((x, i) => { const g = antenna(x); assert.ok(Math.hypot(c.re[i]! - g.re, c.im[i]! - g.im) < 1e-9); });
  assert.deepEqual(checkStandards({ open: scanOf(STD.open!), short: scanOf(STD.short!), load: scanOf(STD.load!) }), []);
  assert.equal(checkStandards({ open: scanOf(STD.open!), short: scanOf(STD.open!), load: scanOf(STD.load!) }).length, 1);
});

test('reads: three are combined by median (a broadcast spike is thrown out), two by mean', () => {
  const a: Scan = { f: [1], re: [0.1], im: [0] }, b: Scan = { f: [1], re: [0.12], im: [0] }, spike: Scan = { f: [1], re: [0.9], im: [0] };
  assert.equal(combine([a, spike, b]).re[0], 0.12);
  assert.ok(Math.abs(combine([a, b]).re[0]! - 0.11) < 1e-12);
});

/** The shack PC helper, simulated: polls the agent and answers each command from the DUT now "connected". */
function fakeHelper(agent: Agent, o: { maxPoints?: number; dut: () => string; spikeEvery?: number; dropRows?: (scan: number) => number; garble?: (scan: number) => boolean }) {
  let stop = false, scans = 0;
  const sent: string[] = [];
  void (async () => {
    while (!stop) {
      const job = await agent.poll({ present: true, port: 'COM9', host: 'SHACK' }, 20);
      if (!job) continue;
      const outs = job.commands.map(({ cmd }) => {
        sent.push(cmd);
        if (cmd === 'version') return 'version\r\n1.2.44\r\nch>';
        if (cmd === 'info') return `info\r\nBoard: NanoVNA-H 4\r\nVersion: 1.2.44 [p:${o.maxPoints ?? 101}, IF:12k]\r\nch>`;
        const m = /^scan (\d+) (\d+) (\d+) (\d+)$/.exec(cmd);
        if (!m) return `${cmd}\r\nch>`;
        const [f0, f1, n] = [Number(m[1]), Number(m[2]), Number(m[3])];
        if (n > (o.maxPoints ?? 101)) return `${cmd}\r\nerror: points exceeds range ${o.maxPoints ?? 101}\r\nch>`;
        scans++;
        const rows = Array.from({ length: n }, (_, i) => {
          const f = Math.round(f0 + ((f1 - f0) * i) / Math.max(1, n - 1));
          const r = rawOf(STD[o.dut()]!(f));
          const spike = o.spikeEvery && scans % o.spikeEvery === 0 && i === 3 ? 0.3 : 0;
          return `${f} ${(r.re + spike).toFixed(9)} ${r.im.toFixed(9)}`;
        });
        const drop = o.dropRows?.(scans) ?? 0;
        if (drop) rows.splice(n >> 1, drop);
        // bytes lost inside a line: the row count stays right, the frequency is wrong
        if (o.garble?.(scans)) rows[5] = rows[5]!.slice(2);
        return [cmd, ...rows, 'ch>'].join('\r\n');
      });
      agent.result(job.id, outs, null);
    }
  })();
  return { sent, stop: () => { stop = true; } };
}

test('scan: a chunk that comes back a few rows short is asked for again; one that stays short fails the sweep', async () => {
  const agent = new Agent();
  const h = fakeHelper(agent, { maxPoints: 101, dut: () => 'load', dropRows: (n) => (n === 2 ? 3 : 0) });
  try {
    const vna = new NanoVNA(agent);
    const s = await vna.scan(1e6, 30e6, 251);
    assert.equal(s.f.length, 251);
    assert.equal(vna.rescans, 1);
    assert.equal(h.sent.filter((c) => c.startsWith('scan')).length, 4);
  } finally { h.stop(); }
  const agent2 = new Agent();
  const h2 = fakeHelper(agent2, { maxPoints: 101, dut: () => 'load', dropRows: (n) => (n >= 2 ? 3 : 0) });
  try {
    const vna = new NanoVNA(agent2);
    await assert.rejects(vna.scan(1e6, 30e6, 251), /scan returned 80 of 83 points/);
    assert.equal(vna.rescans, 2);
    assert.equal(vna.lastBad?.rows, 80);
    assert.equal(vna.lastBad?.expected, 83);
  } finally { h2.stop(); }
  // a line cut short keeps the count right but not its frequency: that chunk is asked for again too
  const agent3 = new Agent();
  const h3 = fakeHelper(agent3, { maxPoints: 101, dut: () => 'load', garble: (n) => n === 1 });
  try {
    const vna = new NanoVNA(agent3);
    const s = await vna.scan(1e6, 30e6, 251);
    assert.equal(s.f.length, 251);
    assert.equal(vna.rescans, 1);
    assert.ok(s.f.every((f, i) => Math.abs(f - (1e6 + (29e6 * i) / 250)) <= 1), 'every row at its own frequency');
  } finally { h3.stop(); }
});

test('agent: offline or without the analyser it refuses; a job goes out on the poll and its output comes back without the echo', async () => {
  const agent = new Agent();
  await assert.rejects(agent.run([{ cmd: 'version', timeoutMs: 1000 }]), /helper on the shack PC is not running/);
  void agent.poll({ present: false, error: '' }, 10);
  await assert.rejects(agent.run([{ cmd: 'version', timeoutMs: 1000 }]), /no NanoVNA on the shack PC/);
  const h = fakeHelper(agent, { dut: () => 'load' });
  try {
    const out = await agent.run([{ cmd: 'version', timeoutMs: 1000 }]);
    assert.deepEqual(out, ['1.2.44']);
    const vna = new NanoVNA(agent);
    const s = await vna.scan(1e6, 30e6, 251, { reads: 3 }); // 101 points a scan: three chunks, three reads
    assert.equal(s.f.length, 251);
    assert.equal(h.sent.filter((c) => c.startsWith('scan')).length, 9);
    assert.equal(s.f[0], 1e6); assert.equal(s.f[250], 30e6);
    assert.ok(new Set(s.f).size === 251, 'no frequency twice at the chunk edges');
  } finally { h.stop(); }
});

async function finished(log: Log) {
  for (let i = 0; i < 400; i++) { const j = stateOf(log).job; if (j?.finished) return j; await new Promise((r) => setTimeout(r, 10)); }
  throw new Error('job never finished');
}

test('from the site: calibrate, measure, analyse and compare, with transmitting held while it works', async () => {
  const log = fresh();
  const ant = saveAntenna(log, { name: 'Test dipole', type: 'Dipole', bands: ['20m'] }) as { id: number };
  const prof = saveProfile(log, ant.id, { profile: { ...TEMPLATES.hfResonant!.profile, bands: ['20m'], sweeps: [{ name: 'wide', start: 10, stop: 30, points: 201 }], average: 3, bandPoints: 51, dtfSweep: 'wide' } });
  assert.deepEqual(sweepsOf(prof).map((s) => [s.name, s.points]), [['wide', 201], ['20m', 51]]);
  let dut = 'open';
  const h = fakeHelper(stateOf(log).agent, { dut: () => dut, spikeEvery: 3 });
  try {
    await assert.rejects(async () => measure(cfg, log, ant.id, '', ''), /calibrate first/);
    assert.throws(() => calibrate(cfg, log, 'short', []), /start with the OPEN/);
    // a standard not swapped: caught, nothing saved
    calibrate(cfg, log, 'open', []); await finished(log);
    calibrate(cfg, log, 'short', []); await finished(log); // still the open on the port
    dut = 'load'; calibrate(cfg, log, 'load', []);
    const bad = await finished(log);
    assert.equal((bad.result as { ok: boolean }).ok, false);
    assert.equal(status(cfg, log).calibration.length, 0);
    // properly
    dut = 'open'; calibrate(cfg, log, 'open', []);
    assert.ok(hubFor(log, cfg).heldReason(), 'transmitting is held while the analyser works');
    await finished(log);
    dut = 'short'; calibrate(cfg, log, 'short', []); await finished(log);
    dut = 'load'; calibrate(cfg, log, 'load', []);
    const ok = (await finished(log)).result as { ok: boolean; loadRlDb: number; grids: number };
    assert.equal(ok.ok, true); assert.equal(ok.grids, 2); assert.ok(ok.loadRlDb > 40, `load ${ok.loadRlDb} dB`);
    assert.equal(hubFor(log, cfg).heldReason(), null, 'released afterwards');
    dut = 'antenna';
    measure(cfg, log, ant.id, '', 'first'); const m1 = (await finished(log)).result as { scanId: number };
    measure(cfg, log, ant.id, '', 'second'); const m2 = (await finished(log)).result as { scanId: number };
    const a = analyse(log, m2.scanId);
    const b20 = a.bands.find((b) => b.band === '20m')!;
    assert.ok(b20.swrBest < 1.05 && Math.abs(b20.fBest - 14.1) < 0.02, `20m best ${b20.swrBest} at ${b20.fBest}`);
    assert.ok(b20.bw2 && b20.bw2[0] < 14.1 && b20.bw2[1] > 14.1);
    assert.equal(a.comparisons.length, 1); // the first scan is the baseline and the previous one
    assert.equal(a.verdict, 'ok');
    assert.deepEqual(listScans(log, ant.id).map((s) => s.baseline), [true, false]);
    assert.ok(analyse(log, m1.scanId).comparisons.length === 0);
  } finally { h.stop(); }
});

test('imports: a .s1p file, a field capture needs a calibration, a saved scan only once', () => {
  const log = fresh();
  const ant = saveAntenna(log, { name: 'Test vertical' }) as { id: number };
  const s1p = '! test\n# MHz S RI R 50\n14.0 0.1 0.0\n14.1 0.0 0.0\n14.2 0.1 0.0\n';
  const q = (o: Record<string, string>) => new URLSearchParams({ antenna: String(ant.id), ...o });
  const r = importScan(log, s1p, q({ name: 'old.s1p' }));
  assert.equal(listScans(log, ant.id)[0]!.id, r.id);
  assert.equal(readTouchstone(s1p).f[1], 14.1e6);
  assert.throws(() => importScan(log, { kind: 'scan', label: 'at the junction', time: '2026-01-01T10:00:00', raw: true, sweeps: [{ name: 'wide', start_hz: 1e6, stop_hz: 2e6, points: 2, freq_hz: [1e6, 2e6], re: [0, 0], im: [0, 0] }] }, q({})), /calibrate first/);
  const saved = { taken: '2026-01-02T10:00:00', location: 'junction', source: 'tool', note: 'x', importKey: 'vnatool:t:1', sweeps: [{ name: 'wide', f: [1e6, 2e6], re: [0.5, 0.4], im: [0, 0] }] };
  const a = importScan(log, saved, q({}));
  const b = importScan(log, saved, q({}));
  assert.equal(b.duplicate, true); assert.equal(b.id, a.id);
  assert.equal(inferLocation('g5rv ladder-line junction direct'), 'junction');
});

test('profiles: checked, and a bad one refused', () => {
  assert.throws(() => normalize({ bands: ['99m'] }), /unknown band/);
  assert.throws(() => normalize({ sweeps: [{ name: 'w', start: 30, stop: 10, points: 101 }] }), /start < stop/);
  assert.throws(() => normalize({ sweeps: [{ name: 'w', start: 1, stop: 10, points: 101 }], dtfSweep: 'coax' }), /not one of the sweeps/);
  const p = normalize({ kind: 'multiband', bands: ['80m'] });
  assert.equal(p.kind, 'multiband');
  assert.ok(sweepsOf(p).find((s) => s.name === '80m')!.start < 3.5e6);
});

test('a dead helper rejects a job instead of hanging', async () => {
  let t = 0;
  const agent = new Agent(() => t);
  void agent.poll({ present: true, port: 'COM9' }, 5);
  t = 60_000; // 60 s later: no poll since
  await assert.rejects(agent.run([{ cmd: 'version', timeoutMs: 10 }]), (e: Error) => e instanceof VnaError);
});

test('a band read from the wide sweep ignores dips far outside it', () => {
  const p = normalize({ kind: 'resonant', bands: ['80m'], sweeps: [{ name: 'wide', start: 1.8, stop: 30, points: 600 }], dtfSweep: null });
  const f = Array.from({ length: 600 }, (_, i) => 1.8e6 + (28.2e6 * i) / 599);
  const g = f.map((x) => rf.gammaFromZ(50, 8 * 50 * (x / 12e6 - 12e6 / x))); // resonant at 12 MHz only
  const log = fresh();
  const ant = saveAntenna(log, { name: 'Wide only' }) as { id: number };
  saveProfile(log, ant.id, { profile: p });
  const r = importScan(log, { taken: '2026-01-03T10:00:00', location: 'shack', source: 'tool', note: '', importKey: 't:1', sweeps: [{ name: 'wide', f, re: g.map((x) => x.re), im: g.map((x) => x.im) }] }, new URLSearchParams({ antenna: String(ant.id) }));
  const b = analyse(log, r.id).bands.find((x) => x.band === '80m')!;
  assert.equal(b.dip, null);
});

test('a scan says whether it was calibrated, and whether the antenna changed since', () => {
  const log = fresh();
  const ant = saveAntenna(log, { name: 'Test doublet' }) as { id: number };
  const put = (taken: string, location: string, cal?: unknown) => importScan(log, { taken, location, source: 'tool', note: '', importKey: taken, meta: { calibration: cal }, sweeps: [{ name: 'wide', f: [1e6, 2e6], re: [0.5, 0.4], im: [0, 0] }] }, new URLSearchParams({ antenna: String(ant.id) }));
  put('2026-01-02T10:00:00Z', 'shack', { wide: { when: '2026-01-02T09:00:00Z', how: 'exact' } });
  put('2026-01-03T10:00:00Z', 'shack', { wide: { when: '2025-12-01T09:00:00Z', how: 'exact' } });
  put('2026-01-04T10:00:00Z', 'arrestor', 'unknown');
  assert.deepEqual(listScans(log, ant.id).map((s) => [s.cal, s.changedSince]), [['fresh', null], ['old', null], ['none', null]]);
  log.db.prepare("INSERT INTO perf_variants (station, antenna_id, name, details, effective, notes, created_at) VALUES ('home', ?, 'Higher', '', '2026-01-03T18:00:00Z', '', 'x')").run(ant.id);
  assert.deepEqual(listScans(log, ant.id).map((s) => !!s.changedSince), [true, true, false]);
});

test('tuner words never claim a built-in tuner', () => {
  for (const swr of [1.5, 2.5, 5, 20]) assert.doesNotMatch(tunerNeeded(swr), /built-in/);
});

test('the impedance at a sweep\'s first and last frequency is that point\'s own', () => {
  const g = { re: [0.1, 0.3, -0.2], im: [0, 0.2, 0.4] };
  const run: Run = { id: 1, taken: '', location: 'shack', source: 'tool', note: '', spots: [], z0: 50, sweeps: { wide: sweepData('wide', [1e6, 2e6, 3e6], g.re, g.im) } };
  for (const [f, i] of [[1e6, 0], [3e6, 2]] as const) {
    const z = zAt(run, f)!, want = rf.impedance(g.re[i]!, g.im[i]!);
    assert.ok(Math.abs(z.re - want.re) < 1e-9 && Math.abs(z.im - want.im) < 1e-9, `at ${f}: ${z.re} ${z.im}, want ${want.re} ${want.im}`);
  }
});
