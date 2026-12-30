// Limits on what may be uploaded: each refused what an honest sender never sends, and still takes what one does.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Config } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import { importScan } from '../src/features/noise.ts';
import { encode, RATE } from '../src/features/sstv/encode.ts';
import { agentAudio, status } from '../src/features/sstv/index.ts';
import { modeById } from '../src/features/sstv/modes.ts';
import { importScan as importVna } from '../src/features/vna/index.ts';
import { audioIn, audioLive, audioUpTo, ingest } from '../src/features/noiseaudio.ts';

const newLog = () => { const log = new Log(':memory:', []); applySchemas(log); return log; };
const sweep = (n: number) => ({ started: '2025-06-01T00:00:00Z', finished: '2025-06-01T00:09:00Z', points: Array.from({ length: n }, (_, i) => ({ hz: 1_800_000 + i * 100, db: -20 })) });
const count = (log: Log, t: string) => (log.db.prepare(`SELECT count(*) AS n FROM ${t}`).get() as { n: number }).n;

test('noise import: more points than any sweep has are refused, an honest one is taken', () => {
  const log = newLog();
  assert.throws(() => importScan(log, sweep(10_001)), /at most 10000/);
  assert.equal(count(log, 'noise_scans'), 0);
  assert.equal(importScan(log, sweep(10_000)).points, 10_000);
});

test('noise import: all or nothing', () => {
  const log = newLog();
  log.db.exec("CREATE TRIGGER stop BEFORE INSERT ON noise_points WHEN NEW.hz = 1802000 BEGIN SELECT RAISE(ABORT, 'full'); END");
  assert.throws(() => importScan(log, sweep(50)), /full/);
  assert.deepEqual([count(log, 'noise_scans'), count(log, 'noise_points')], [0, 0]);
  log.db.exec('DROP TRIGGER stop');
  assert.equal(importScan(log, sweep(50)).again, false);
});

const levels = (from: number, n: number) => Array.from({ length: n }, (_, i) => [from + i * 50, -60, -30, -20]);

test('noise audio: blocks from the future or past the 15 minutes are not kept', () => {
  const log = newLog(), now = 1_000_000_000_000;
  assert.equal(ingest(log, { sent: now, blocks: [...levels(now - 1000, 2), ...levels(now + 6000, 3), ...levels(now - 16 * 60_000, 4)] }, false, now), 2);
  assert.equal(audioUpTo(log), now - 1000 + 100);
  // a station computer whose clock is a minute fast: judged after the offset
  assert.equal(ingest(log, { sent: now + 61_000, blocks: levels(now + 61_000 - 500, 2) }, false, now + 1000), 2);
});

test('noise audio: the store is capped', () => {
  const log = newLog(), now = 1_000_000_000_000;
  // the same quarter hour over and over, as no honest app sends it
  for (let i = 0; i < 60; i++) ingest(log, { sent: now, blocks: levels(now - 20_000, 400) }, false, now);
  assert.equal(audioIn(log, now - 30_000, now + 1000)!.n, 20_000);
});

test('noise audio: the page asks for 15 minutes without a copy a block', () => {
  const log = newLog(), now = 1_000_000_000_000;
  for (let i = 0; i < 50; i++) ingest(log, { sent: now, blocks: levels(now - 1000, 400).map((b) => [now - 1000, b[1]!, b[2]!, b[3]!]) }, false, now);
  const t = performance.now();
  audioLive(log, 15, now);
  assert.ok(performance.now() - t < 500, 'all in one second');
});

async function listeningLog(dir: string) {
  const log = new Log(join(dir, 'w1giv.sqlite'), []);
  applySchemas(log);
  log.setState('sstv.on', JSON.stringify({ since: '2025-06-01T00:00:00Z', band: '20M', freq: 14_230_000, back: { freq: 14_074_000, mode: 'PKTUSB' } }));
  return log;
}
const tap = (seconds: number) => ({ rate: RATE, pcm: Buffer.alloc(Math.round(seconds * RATE) * 2).toString('base64') });

test('sstv audio: one post holds no more than 15 s', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-sstv-'));
  const log = await listeningLog(dir);
  assert.equal(agentAudio(log, tap(15.1)), 0);
  assert.equal(agentAudio(log, tap(15)), 15 * RATE);
  rmSync(dir, { recursive: true, force: true });
});

test('sstv audio: a backlog after a stall is taken, a stream much faster than real time is not', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-sstv-'));
  const log = await listeningLog(dir);
  // a minute of audio and a full tap on top, all at once
  for (let i = 0; i < 7; i++) assert.equal(agentAudio(log, tap(10)), 10 * RATE);
  for (let i = 0; i < 2; i++) assert.equal(agentAudio(log, tap(10)), 10 * RATE);
  assert.equal(agentAudio(log, tap(10)), 0, '100 s within a minute');
  rmSync(dir, { recursive: true, force: true });
});

test('sstv: with under 1 GB free a received picture is not saved, and the page is told', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-sstv-'));
  const log = await listeningLog(dir);
  const m = modeById('R36')!;
  const data = new Uint8Array(m.width * m.height * 3).fill(128);
  const pcm = encode(m, { width: m.width, height: m.height, data }, 'K1ABC', { leadMs: 300 });
  const push = () => {
    for (let i = 0; i < pcm.length; i += RATE * 10) agentAudio(log, { rate: RATE, pcm: Buffer.from(pcm.buffer, i * 2, Math.min(RATE * 10, pcm.length - i) * 2).toString('base64') });
    agentAudio(log, tap(3));
    return (log.db.prepare('SELECT count(*) AS n FROM sstv_images').get() as { n: number }).n;
  };
  const cfg = { stations: [] } as unknown as Config;
  process.env.W1GIV_SSTV_MIN_FREE_BYTES = String(Number.MAX_SAFE_INTEGER);
  try {
    assert.equal(push(), 0);
    assert.match(status(cfg, log).notice!, /not being saved/);
  } finally { delete process.env.W1GIV_SSTV_MIN_FREE_BYTES; }
  assert.equal(status(cfg, log).notice, null);
  rmSync(dir, { recursive: true, force: true });
});

test('vna import: more points than any measurement has are refused', () => {
  const log = newLog();
  const q = new URLSearchParams('antenna=1');
  const s1p = (n: number) => `# HZ S RI R 50\n${Array.from({ length: n }, (_, i) => `${1_800_000 + i * 100} 0.1 0.1`).join('\n')}\n`;
  const f = (n: number) => Array.from({ length: n }, (_, i) => 1_800_000 + i * 100);
  const sweep = (name: string, n: number) => ({ name, f: f(n), re: f(n).map(() => 0.1), im: f(n).map(() => 0.1) });
  assert.throws(() => importVna(log, s1p(10_001), q), /at most 10000 points/);
  assert.throws(() => importVna(log, { sweeps: [sweep('a', 6000), sweep('b', 6000)] }, q), /at most 10000 points/);
  assert.throws(() => importVna(log, { kind: 'scan', sweeps: [{ name: 'a', freq_hz: f(10_001), re: [], im: [] }] }, q), /at most 10000 points/);
  assert.equal(count(log, 'vna_scans'), 0);
});
