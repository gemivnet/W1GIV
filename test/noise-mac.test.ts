// The Mac noise sweep (station/tools/w1giv-noise-mac.py) reads the IC-7100 over its own USB; its tests run here on a
// simulated radio whenever a python3 is on the path, and its plan must be the site's, step for step.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import { importScan, scanPlan } from '../src/features/noise.ts';

const py = ['python3', 'python'].find((p) => spawnSync(p, ['--version']).status === 0);

test('noise from the Mac: simulated radio tests', { skip: py ? false : 'no python on the path' }, () => {
  const r = spawnSync(py!, ['-I', 'station/tools/w1giv-noise-mac.test.py'], { encoding: 'utf8', timeout: 90_000 });
  assert.equal(r.status, 0, r.stderr || r.stdout);
  assert.match(r.stderr, /\nOK\s*$/);
});

test('noise from the Mac: the same steps as the site', { skip: py ? false : 'no python on the path' }, () => {
  const code = "import importlib.util,json;s=importlib.util.spec_from_file_location('m','station/tools/w1giv-noise-mac.py');m=importlib.util.module_from_spec(s);s.loader.exec_module(m);print(json.dumps(m.scan_plan()))";
  const r = spawnSync(py!, ['-I', '-c', code], { encoding: 'utf8' });
  assert.deepEqual(JSON.parse(r.stdout), scanPlan());
});

test('noise from the Mac: a sweep is imported once, and a bad one refused', () => {
  const log = new Log(':memory:', []);
  applySchemas(log);
  const points = scanPlan().slice(0, 50).map((hz) => ({ hz, db: -30 }));
  const body = { started: '2026-12-15T18:40:00Z', finished: '2026-12-15T18:49:00Z', label: 'PC and router off', preampBefore: 0, attBefore: 0, tunerBefore: '1', bypassed: true, points };
  const a = importScan(log, body);
  assert.deepEqual([a.points, a.again], [50, false]);
  assert.equal(importScan(log, body).again, true, 'sent twice: kept once');
  const row = log.db.prepare('SELECT status, kind, label, rig, bypassed FROM noise_scans WHERE id = ?').get(a.id) as Record<string, unknown>;
  assert.deepEqual({ ...row }, { status: 'done', kind: 'full', label: 'PC and router off', rig: null, bypassed: 1 });
  assert.throws(() => importScan(log, { ...body, started: '2026-12-15T19:00:00Z', points: [...points, { hz: 14_000_000, db: 'x' }] }), /points/);
  assert.throws(() => importScan(log, { ...body, started: 'soon' }), /ISO/);
});
