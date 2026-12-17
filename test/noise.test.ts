// Noise: the scan plan, floors and reference levels, a scan over a fake rigctld (PTT holds, preamp off and back, the
// radio put back, the lease), and the reading in the quiet end of an FT8 period.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { bandFloors, currentScan, hamBand, HAM, listScans, logSummary, P372, pct, quietGap, recordSample, refDb, restoreLeftover, sampleGap, scanDetail, scanPlan, startScan, OWNER } from '../src/features/noise.ts';
import { activate, rigFreedAt, rigHolder, saveRig } from '../src/features/rigs/index.ts';
import { RigctldError } from '../src/features/rigs/rigctld.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
const until = async (f: () => boolean, ms = 5000) => { const end = Date.now() + ms; while (!f() && Date.now() < end) await wait(5); };

function setup() {
  const log = new Log(':memory:', stations);
  applySchemas(log);
  const rig = saveRig(log, { name: 'Test rig', control: 'rigctld', rigctld: '127.0.0.1:1' });
  activate(log, rig.id);
  return { log, rig };
}

/**
 * A rig with a noise level per frequency; records the commands it was sent. Starts on 14.074 PKTUSB, preamp on.
 * With `bandOf`, it keeps the preamp and attenuator per band as the IC-7100 does: a retune into another band loads that band's.
 */
function fakeRig(level: (hz: number) => number, bandOf?: (hz: number) => string, stored: Record<string, { preamp: string; att: string }> = {}) {
  const rig = { f: 14_074_000, m: 'PKTUSB', pb: 3000, ptt: '0' as string | null, preamp: '10', att: '0', tuner: '1', keyOnTuner: false, tunerDuring: new Set<string>() };
  const keep = () => { if (bandOf) stored[bandOf(rig.f)] = { preamp: rig.preamp, att: rig.att }; };
  const sent: string[] = [], retunedUnderTx: number[] = [];
  return {
    sent, rig, retunedUnderTx,
    link: async () => ({
      command: async (cmd: string) => {
        if (cmd === 't') {
          if (rig.ptt === null) throw new RigctldError('not available', -11);
          return { lines: [`PTT: ${rig.ptt}`], values: { PTT: rig.ptt } };
        }
        sent.push(cmd);
        if (cmd.startsWith('F ')) {
          if (rig.ptt !== '0') retunedUnderTx.push(Number(cmd.slice(2)));
          keep(); rig.f = Number(cmd.slice(2));
          const m = bandOf && stored[bandOf(rig.f)];
          if (m) { rig.preamp = m.preamp; rig.att = m.att; }
        }
        if (cmd.startsWith('M ')) { const [, m, pb] = cmd.split(' '); rig.m = m!; if (Number(pb)) rig.pb = Number(pb); }
        if (cmd.startsWith('L PREAMP ')) { rig.preamp = cmd.slice(9); keep(); }
        if (cmd.startsWith('L ATT ')) { rig.att = cmd.slice(6); keep(); }
        if (cmd.startsWith('U TUNER ')) { rig.tuner = cmd.slice(8); if (rig.tuner === '1' && rig.keyOnTuner) rig.ptt = '1'; }
        if (cmd === 'T 0') rig.ptt = '0';
        if (cmd === 'u TUNER') return { lines: [rig.tuner], values: {} };
        if (cmd === 'l STRENGTH') rig.tunerDuring.add(rig.tuner);
        if (cmd === 'f') return { lines: [`Frequency: ${rig.f}`], values: { Frequency: String(rig.f) } };
        if (cmd === 'm') return { lines: [`Mode: ${rig.m}`, `Passband: ${rig.pb}`], values: { Mode: rig.m, Passband: String(rig.pb) } };
        if (cmd === 'l STRENGTH') return { lines: [String(level(rig.f) + (rig.preamp === '0' ? 0 : 10) - Number(rig.att))], values: {} };
        if (cmd === 'l PREAMP') return { lines: [rig.preamp], values: {} };
        if (cmd === 'l ATT') return { lines: [rig.att], values: {} };
        if (cmd === 'l AGC') return { lines: ['2'], values: {} };
        if (cmd === 'u NB') return { lines: ['0'], values: {} };
        return { lines: [], values: {} };
      },
    }),
  };
}

test('noise: the scan plan covers 1.8 to 30 MHz, finer inside the bands, every band edge included', () => {
  const p = scanPlan();
  assert.equal(p[0], 1_800_000);
  assert.ok(p[p.length - 1]! <= 30_000_000 && p[p.length - 1]! > 29_900_000);
  for (const b of HAM) assert.ok(p.includes(b.from), `${b.band} starts the plan's steps`);
  assert.ok(p.includes(14_070_000) && p.includes(14_080_000), 'every 10 kHz in a band');
  assert.ok(p.includes(15_000_000 + 0) || p.some((f) => f > 14_350_000 && f < 18_068_000 && (f - p[p.indexOf(f) - 1]!) === 25_000), 'every 25 kHz between bands');
  assert.ok(p.length > 1200 && p.length < 1500, `${p.length} steps: a few minutes`);
  assert.deepEqual([...new Set(p)].length, p.length);
  assert.equal(hamBand(14_074_000), '20M');
  assert.equal(hamBand(15_000_000), null);
});

test('noise: reference levels follow ITU-R P.372 in a 3 kHz filter, relative to S9 = -73 dBm', () => {
  const res = P372.find((e) => e.key === 'residential')!;
  // -174 + 10 log10(3000) + (72.5 - 27.7 log10(14.074)) + 73
  assert.equal(refDb(res, 14_074_000), -25.5);
  const city = P372.find((e) => e.key === 'city')!, quiet = P372.find((e) => e.key === 'quiet')!;
  assert.ok(refDb(city, 14e6) > refDb(res, 14e6) && refDb(res, 14e6) > refDb(quiet, 14e6));
  assert.ok(refDb(res, 3.5e6) > refDb(res, 28e6), 'man-made noise falls with frequency');
});

test('noise: a band floor is its quiet steps, not the stations on some of them', () => {
  const pts = [...Array(20)].map((_, i) => ({ hz: 14_000_000 + i * 10_000, db: i < 15 ? -20 + (i % 3) : 20 }));
  const f = bandFloors(pts).find((b) => b.band === '20M')!;
  assert.equal(f.floor, -20);
  assert.equal(f.n, 20);
  assert.equal(pct([], 25), null);
  assert.equal(pct([5, 1, 3], 50), 3);
});

test('noise: a scan reads every step with the preamp off, holds under PTT, then puts the radio back as it was', async () => {
  const { log, rig } = setup();
  const fake = fakeRig((hz) => (hz < 10e6 ? -10 : -25));
  const plan = [7_000_000, 7_010_000, 14_000_000, 14_010_000, 21_000_000];
  fake.rig.ptt = '1';
  const s = startScan(log, fake.link, plan, 5);
  assert.equal(rigHolder(log, rig.id), OWNER, 'the scan holds the rig: WSJT-X transmitting is held meanwhile');
  assert.throws(() => startScan(log, fake.link, plan, 5), /already running/);
  await wait(400);
  assert.equal(s.done, 0, 'nothing is read while transmitting');
  assert.equal(s.tx, 'tx');
  fake.rig.ptt = '0';
  await until(() => s.status !== 'scanning');
  assert.equal(s.status, 'done');
  assert.deepEqual(fake.retunedUnderTx, [], 'never retuned while PTT was on');
  assert.ok(fake.sent.includes('L PREAMP 0'), 'preamp off for the scan');
  const d = scanDetail(log, s.id)!;
  assert.deepEqual(d.points.map((p) => p.db), [-10, -10, -25, -25, -25], 'read with the preamp off');
  assert.equal(d.scan.preampBefore, 10);
  assert.equal(fake.rig.f, 14_074_000);
  assert.equal(fake.rig.m, 'PKTUSB');
  assert.equal(fake.rig.preamp, '10', 'preamp back on as it was');
  assert.deepEqual([...fake.rig.tunerDuring], ['0'], 'every reading with the tuner in bypass');
  assert.equal(fake.rig.tuner, '1', 'the tuner back on after it');
  assert.equal(d.scan.bypassed, true);
  assert.equal(d.scan.tunerBefore, '1');
  assert.equal(s.restore?.ok, true);
  assert.equal(rigHolder(log, rig.id), undefined);
  assert.ok(Number.isFinite(rigFreedAt(log, rig.id)), 'auto-tune ignores the dial coming back for a minute after this');
  assert.equal(log.getState('noise.restore'), '');
  assert.equal(currentScan(log)?.status, 'done');
});

test('noise: a band whose own preamp or attenuator comes back on with the retune reads with them off, and gets them back after', async () => {
  const { log } = setup();
  // the radio's bands: 10 m with nothing on (the scan starts there), 11 to 15 MHz with P.AMP2, 21 MHz with the attenuator
  const bandOf = (hz: number) => (hz >= 11e6 && hz < 15e6 ? '20' : hz >= 15e6 && hz < 22e6 ? '15' : hz >= 22e6 ? '10' : '40');
  const stored = { '20': { preamp: '2', att: '0' }, '15': { preamp: '0', att: '12' }, '40': { preamp: '0', att: '0' } };
  const fake = fakeRig(() => -30, bandOf, stored);
  fake.rig.f = 28_074_000; fake.rig.preamp = '0';
  const s = startScan(log, fake.link, [7_000_000, 11_010_000, 14_000_000, 14_010_000, 21_000_000, 28_000_000], 5);
  await until(() => s.status !== 'scanning');
  assert.equal(s.status, 'done', s.error);
  const d = scanDetail(log, s.id)!;
  assert.deepEqual(d.points.map((p) => p.db), [-30, -30, -30, -30, -30, -30], 'every step read with the preamp and attenuator off');
  assert.equal(d.scan.preampBefore, 0, 'off where the scan started, as on 2026-12-12');
  assert.deepEqual(fake.sent.filter((c) => c === 'L PREAMP 0').length, 1, 'switched off once, where the band brought it back');
  assert.deepEqual(stored['20'], { preamp: '2', att: '0' }, 'P.AMP2 back on that band');
  assert.deepEqual(stored['15'], { preamp: '0', att: '12' }, 'the attenuator back on that band');
  assert.equal(fake.rig.f, 28_074_000, 'and the radio back where it was');
  assert.equal(fake.rig.preamp, '0');
  assert.equal(s.restore?.ok, true);
  assert.equal(log.getState('noise.restore'), '');
});

test('noise: a scan stopped midway still puts the radio back; one cut by a restart is put back at the next start', async () => {
  const { log } = setup();
  const fake = fakeRig(() => -20);
  const s = startScan(log, fake.link, scanPlan(14_000_000, 14_350_000), 20);
  await until(() => s.done >= 2);
  const { noise } = await import('../src/features/noise.ts');
  const stop = noise.routes!.find((r) => r.path === '/api/noise/scan/stop')!;
  await stop.handle({ log } as never);
  assert.equal(s.status, 'stopped');
  assert.equal(fake.rig.f, 14_074_000);

  // a restart in the middle: the saved settings put the radio back once
  fake.rig.f = 3_500_000; fake.rig.m = 'PKTUSB';
  log.setState('noise.restore', JSON.stringify({ rig: s.rig, at: new Date().toISOString(), before: { freq: 7_074_000, mode: 'PKTUSB', passband: 3000, preamp: 0, att: 0 }, last: 3_510_000, prev: 3_500_000 }));
  assert.equal(await restoreLeftover(log, fake.link), 'put back', 'the retune to the last step failed: the step before counts');
  assert.equal(fake.rig.f, 7_074_000);
  assert.equal(await restoreLeftover(log, fake.link), null, 'only once');

  // cut before the first retune: only the preamp goes back, and only if the dial is still where it was
  fake.rig.preamp = '0';
  log.setState('noise.restore', JSON.stringify({ rig: s.rig, at: new Date().toISOString(), before: { freq: 7_074_000, mode: 'PKTUSB', passband: 3000, preamp: 10, att: 0 } }));
  const n = fake.sent.length;
  assert.equal(await restoreLeftover(log, fake.link), 'put back');
  assert.equal(fake.rig.preamp, '10');
  assert.ok(!fake.sent.slice(n).some((c) => /^[FM] /.test(c)), 'not retuned');
  log.setState('noise.restore', JSON.stringify({ rig: s.rig, at: new Date().toISOString(), before: { freq: 14_074_000, mode: 'PKTUSB', passband: 3000, preamp: 10, att: 0 } }));
  assert.match((await restoreLeftover(log, fake.link))!, /moved since/, 'he went to 40 m meanwhile');
});

test('noise: the FT8 reading is taken in the quiet end of the period, lowest of a few, and skipped when it would mean nothing', async () => {
  let t = 999_999_995_000; // 5 s into a period (999_999_990_000 is a multiple of 15 s)
  const now = () => t, waitT = async (ms: number) => { t += Math.max(ms, 0); };
  const reads = [-9, -13, -11, -12];
  let k = 0;
  const fake = fakeRig(() => 0);
  const link = await fake.link();
  const c = { command: async (cmd: string) => (cmd === 'l STRENGTH' ? { lines: [String(reads[k++ % reads.length])], values: {} } : link.command(cmd)) };
  fake.rig.preamp = '0';
  const s = await sampleGap(c, 14_074_000, 'FT8', now, waitT);
  assert.ok(s);
  assert.equal(s.db, -13);
  assert.equal(s.band, '20M');
  assert.equal(s.at % 15_000, 0);
  assert.ok(t % 15_000 >= quietGap('FT8')!.from && t % 15_000 <= 15_000);

  t = 999_999_995_000; fake.rig.ptt = '1';
  assert.equal(await sampleGap(c, 14_074_000, 'FT8', now, waitT), null, 'a period we transmit in is skipped');
  t = 999_999_995_000; fake.rig.ptt = '0'; fake.rig.f = 7_074_000;
  assert.equal(await sampleGap(c, 14_074_000, 'FT8', now, waitT), null, 'the radio is not where WSJT-X is');
  t = 999_999_995_000; fake.rig.f = 14_074_000; fake.rig.pb = 1200;
  assert.equal(await sampleGap(c, 14_074_000, 'FT8', now, waitT), null, 'a narrow filter does not compare');
  t = 1_000_000_003_500; fake.rig.pb = 3000;
  assert.equal(await sampleGap(c, 14_074_000, 'FT8', now, waitT), null, 'too late in the period to check PTT first');
  assert.equal(quietGap('JT65'), null);
});

test('noise: the log summary gives a median per band and per antenna setup, leaving out preamp readings', () => {
  const { log } = setup();
  const t0 = Date.now() - 3600_000;
  log.db.prepare("INSERT INTO perf_variants (station, name, effective, created_at) VALUES ('', 'Before', ?, ?), ('', 'After', ?, ?)").run(new Date(t0 - 86_400_000).toISOString(), new Date().toISOString(), new Date(t0 + 1800_000).toISOString(), new Date().toISOString());
  for (let i = 0; i < 6; i++) recordSample(log, { at: t0 + i * 600_000, hz: 14_074_000, band: '20M', mode: 'FT8', db: i < 3 ? -10 : -20, reads: 4, preamp: 0, att: 0 });
  recordSample(log, { at: t0 + 3_700_000, hz: 14_074_000, band: '20M', mode: 'FT8', db: 30, reads: 4, preamp: 10, att: 0 });
  const s = logSummary(log, 7, '20m');
  assert.equal(s.skipped, 1);
  const b = s.bands.find((x) => x.band === '20M')!;
  assert.equal(b.n, 6);
  assert.deepEqual(b.setups.map((x) => [x.name, x.median]), [['Before', -10], ['After', -20]]);
  assert.equal(s.series?.length, 7);
});

test('noise: a radio still transmitting when the scan ends is not retuned; it is put back later only if nobody moved it', async () => {
  const { log } = setup();
  const fake = fakeRig(() => -20);
  const s = startScan(log, fake.link, [7_000_000, 7_010_000, 7_020_000, 7_030_000, 7_040_000, 7_050_000], 30, 100);
  await until(() => s.done >= 1);
  fake.rig.ptt = '1';
  const before = fake.sent.length;
  const { noise } = await import('../src/features/noise.ts');
  await noise.routes!.find((r) => r.path === '/api/noise/scan/stop')!.handle({ log } as never);
  assert.equal(s.restore?.ok, false);
  assert.ok(!fake.sent.slice(before).some((c) => /^[FM] /.test(c)), 'no retune under PTT');
  assert.notEqual(fake.rig.f, 14_074_000);
  assert.ok(log.getState('noise.restore'), 'kept, to be put back later');
  assert.throws(() => startScan(log, fake.link, [7_000_000], 5), /still to be put back/);
  assert.equal(await restoreLeftover(log, fake.link), null, 'still transmitting: not yet');
  fake.rig.ptt = '0';
  assert.equal(await restoreLeftover(log, fake.link), 'put back');
  assert.equal(fake.rig.f, 14_074_000);
  assert.equal(fake.rig.preamp, '10');

  // stopped again, and this time the operator tunes away before it can be put back: left where he put it
  const s2 = startScan(log, fake.link, [21_000_000, 21_010_000, 21_020_000, 21_030_000], 30, 100);
  await until(() => s2.done >= 1);
  fake.rig.ptt = '1';
  await noise.routes!.find((r) => r.path === '/api/noise/scan/stop')!.handle({ log } as never);
  fake.rig.ptt = '0'; fake.rig.f = 18_100_000;
  assert.match((await restoreLeftover(log, fake.link))!, /moved since/);
  assert.equal(fake.rig.f, 18_100_000);
  assert.equal(log.getState('noise.restore'), '');
});

test('noise: a radio that keys when its tuner is switched back on is unkeyed at once, and the tuner left in bypass', async () => {
  const { log } = setup();
  const fake = fakeRig(() => -20);
  fake.rig.keyOnTuner = true;
  const s = startScan(log, fake.link, scanPlan(14_000_000, 14_030_000), 5);
  await until(() => s.status !== 'scanning');
  assert.equal(fake.rig.ptt, '0', 'unkeyed');
  assert.equal(fake.rig.tuner, '0');
  assert.match(s.restore!.warnings.join(' '), /press TUNE once/);
  assert.equal(log.getState('noise.restore'), '', 'never tried again (it would key again)');
  assert.equal(await restoreLeftover(log, fake.link), null);
  assert.equal(fake.rig.ptt, '0');
});

test('noise audio: the PC clock offset drops out, blocks are kept on the server clock, and a window takes their median', async () => {
  const { ingest, audioIn, audioLive, audioUpTo } = await import('../src/features/noiseaudio.ts');
  const { log } = setup();
  const now = 1_000_000_000_000, pc = now - 3_000; // the PC runs 3 s behind
  // two batches: 40 ms then 5 ms on the way; the smaller one sets the offset
  ingest(log, { sent: pc - 40, blocks: [] }, false, now);
  ingest(log, { sent: pc + 995, device: 'Microphone (USB Audio CODEC )', blocks: [[pc + 0, -70, -30, -20], [pc + 50, -72, -30, -20], [pc + 100, -40, -10, -0.1], [pc + 150, -71, -30, -20]] }, false, now + 1000);
  assert.equal(audioUpTo(log), now + 5 + 200);
  const a = audioIn(log, now, now + 300)!;
  assert.equal(a.n, 4);
  assert.equal(a.db, -71, 'the median: one loud block does not lift it');
  assert.equal(a.clipped, true);
  assert.equal(audioIn(log, now + 400, now + 600), null);
  // while WSJT-X transmits, blocks are kept out
  ingest(log, { sent: pc + 1995, blocks: [[pc + 1000, -10, -5, -3]] }, true, now + 2000);
  assert.equal(audioIn(log, now + 990, now + 1100), null);
  const live = audioLive(log, 10, now + 2000);
  assert.equal(live.helper, 'live');
  assert.equal(live.series.find((p) => p.tx)?.db, -10);
});

test('noise audio: the app sending batches with no audio for 30 s reads as the sound card stopped', async () => {
  const { ingest, audioStoppedS, resetAudio } = await import('../src/features/noiseaudio.ts');
  const { log } = setup();
  resetAudio(log);
  const t0 = 2_000_000_000_000, blk = (t: number) => [[t, -60, -30, -20]];
  assert.equal(audioStoppedS(log, t0), null, 'nothing sent yet');
  ingest(log, { sent: t0, blocks: blk(t0) }, false, t0);
  // audio stops; the app keeps sending empty batches every second
  for (let t = t0 + 1000; t <= t0 + 29_000; t += 1000) ingest(log, { sent: t, blocks: [] }, false, t);
  assert.equal(audioStoppedS(log, t0 + 29_000), null, 'under 30 s');
  for (let t = t0 + 30_000; t <= t0 + 95_000; t += 1000) ingest(log, { sent: t, blocks: [] }, false, t);
  assert.equal(audioStoppedS(log, t0 + 95_000), 95, 'since the last batch with audio');
  assert.equal(audioStoppedS(log, t0 + 106_000), null, 'the app stopped sending: not known');
  // the app could not open the device: it says why, which is another state
  ingest(log, { sent: t0 + 107_000, blocks: [], error: 'the device is not there' }, false, t0 + 107_000);
  assert.equal(audioStoppedS(log, t0 + 107_000), null);
  // sending again after a pause (the radio was off): counted from then, not from the old audio
  for (let t = t0 + 200_000; t <= t0 + 220_000; t += 1000) ingest(log, { sent: t, blocks: [] }, false, t);
  assert.equal(audioStoppedS(log, t0 + 220_000), null, '20 s since sending resumed');
  for (let t = t0 + 221_000; t <= t0 + 240_000; t += 1000) ingest(log, { sent: t, blocks: [] }, false, t);
  assert.equal(audioStoppedS(log, t0 + 240_000), 40);
  ingest(log, { sent: t0 + 241_000, blocks: blk(t0 + 241_000) }, false, t0 + 241_000);
  assert.equal(audioStoppedS(log, t0 + 241_000), null, 'audio is back');
});

test('noise audio: a scan fills in each step with the receive audio of its own moments', async () => {
  const { ingest, resetAudio } = await import('../src/features/noiseaudio.ts');
  const { log } = setup();
  resetAudio(log);
  const fake = fakeRig((hz) => (hz < 14_020_000 ? -40 : -20));
  // a helper sending 50 ms blocks of the noise where the radio is now (on the server's own clock)
  let t = Date.now(), stop = false;
  const helper = (async () => {
    while (!stop) {
      await wait(50);
      const blocks: number[][] = [];
      for (; t + 50 <= Date.now(); t += 50) blocks.push([t, fake.rig.f < 14_020_000 ? -90 : -60, -30, -20]);
      ingest(log, { sent: Date.now(), blocks });
    }
  })();
  const s = startScan(log, fake.link, [14_000_000, 14_010_000, 14_030_000, 14_040_000], 250);
  await until(() => s.status !== 'scanning', 10_000);
  await wait(300);
  stop = true; await helper;
  const d = scanDetail(log, s.id)!;
  assert.deepEqual(d.points.map((p) => p.audio), [-90, -90, -60, -60]);
  assert.equal(d.bands.find((b) => b.band === '20M')?.audioFloor, -90);
  assert.equal(d.audio.n, 4);
});

test('noise quick check: the hot spots are where the loud scan sat above the quiet one, and a check says how much of it is back', async () => {
  const { references, hotSpots, startQuick, quickView } = await import('../src/features/noise.ts');
  const { log } = setup();
  const plan = Array.from({ length: 61 }, (_, i) => 9_000_000 + i * 100_000);
  // a quiet scan, then a loud one with a hump around 10 to 14 MHz (and a station at 9.5 MHz in the quiet one only)
  const quiet = startScan(log, fakeRig((hz) => (hz === 9_500_000 ? 0 : -54)).link, plan, 1);
  await until(() => quiet.status !== 'scanning', 20_000);
  const loud = startScan(log, fakeRig((hz) => (hz > 10_000_000 && hz < 14_000_000 ? -24 : -54)).link, plan, 1);
  await until(() => loud.status !== 'scanning', 20_000);
  assert.deepEqual(references(log), { quiet: quiet.id, loud: loud.id });
  const spots = hotSpots(log, quiet.id, loud.id);
  assert.ok(spots.length >= 4 && spots.length <= 8);
  assert.ok(spots.every((x) => x.hz > 10_000_000 && x.hz < 14_000_000 && x.loud - x.quiet === 30));
  // the noise half back
  const c = startQuick(log, 'breaker 7 off', undefined, undefined, fakeRig((hz) => (hz > 10_000_000 && hz < 14_000_000 ? -39 : -54)).link, 1);
  await until(() => c.status !== 'scanning', 20_000);
  assert.equal(c.total, spots.length * 3);
  const v = quickView(log);
  assert.equal(v.checks[0]!.label, 'breaker 7 off');
  assert.equal(v.checks[0]!.above, 15);
  assert.equal(v.checks[0]!.share, 0.5);
  assert.equal(listScans(log).some((x) => x.id === c.id), false, 'not among the full scans');
});
