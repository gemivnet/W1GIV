// Small faults found while the server was compared with its Rust port, each with the input that showed it.
import './fakes/own-tmp.ts';
import { chmodSync, mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseStations, type Config } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { inLog } from '../src/features/digital/tries.ts';
import { applySchemas } from '../src/features/index.ts';
import { PskUploader, rxRecord, type Spot } from '../src/features/pskupload.ts';
import { retryUnlogged, stopUnlogged, unloggedCount, unloggedTiming } from '../src/features/unlogged.ts';
import { pendingList, retryPending } from '../src/features/wsjtx.ts';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    upload: true\n');
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const qso = (call: string) => ({ CALL: call, QSO_DATE: '20250614', TIME_ON: '183000', BAND: '20m', MODE: 'FT8', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa' });

test('psk upload: a long antenna name with accents is cut at a whole letter and its length byte is right', () => {
  const name = `x${'é'.repeat(200)}`; // 401 bytes, and byte 255 falls inside a letter
  const r = rxRecord({ call: 'N0CALL', grid: 'DM79wa', software: 'test', antenna: name });
  let o = 4;
  const field = () => { const n = r[o]!; const s = r.subarray(o + 1, o + 1 + n); assert.equal(s.length, n); o += 1 + n; return s.toString('utf8'); };
  assert.deepEqual([field(), field(), field()], ['N0CALL', 'DM79wa', 'test']);
  const got = field();
  assert.ok(got.length > 100 && name.startsWith(got), `cut to ${got.length} letters, none broken`);
  assert.ok(r.length - o < 4, 'only the padding is left');
});

test('psk upload: a failed send with a long queue behind it keeps the queue at 80 and loses nothing newer', async () => {
  let rx: { call: string; grid: string; software: string } | null = null;
  const u = new PskUploader(async () => { throw new Error('no network'); }, () => rx, () => 1_765_000_000_000);
  const spot = (i: number): Spot => ({ call: `K${i % 10}A${String.fromCharCode(65 + Math.floor(i / 10) % 26)}${String.fromCharCode(65 + Math.floor(i / 260))}`, grid: null, hz: 14_075_000 + i, snr: 0, mode: 'FT8', at: 1_765_000_000_000, band: '20m' });
  u.queue = Array.from({ length: 200 }, (_, i) => spot(i));
  rx = { call: 'N0CALL', grid: 'DM79wa', software: 'test' };
  assert.equal(await u.flush(), 0);
  // 80 were taken out to send; the 120 behind them are over the limit already, so none of the 80 goes back
  assert.deepEqual(u.queue.map((s) => s.hz), Array.from({ length: 120 }, (_, i) => 14_075_080 + i));
});

test('tries: a contact marked busted is not a contact made', () => {
  const log = fresh();
  const at = Date.parse('2025-06-14T18:30:00Z');
  const id = log.addQso(qso('K1ABC'), 'wsjtx')!.id;
  assert.equal(inLog(log, 'K1ABC', '20M', at - 30_000, at + 30_000), true);
  log.markBusted(id);
  assert.equal(inLog(log, 'K1ABC', '20M', at - 30_000, at + 30_000), false);
  log.close();
});

test('held contacts: a damaged row is shown as it is and does not keep the others from the log', () => {
  const log = fresh();
  assert.deepEqual(pendingList(log), []);
  const put = log.db.prepare("INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES ('2025-06-14T18:30:00Z', 'WSJT-X', ?, ?, 'no profile', 'profile')");
  put.run('K9BAD', 'x'); put.run('K8BAD', 'null'); put.run('K1ABC', JSON.stringify(qso('K1ABC')));
  assert.deepEqual(retryPending({ stations } as unknown as Config, log), { logged: 1, still: 2 });
  assert.deepEqual(pendingList(log).map((p) => [p.call, p.band]), [['K8BAD', ''], ['K9BAD', '']]);
  log.close();
});

test('unlogged contacts: the file stays readable by its owner only when some go in and some stay', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-unlogged-')), file = join(dir, 'unlogged.adi');
  const one = (call: string) => `<CALL:5>${call} <QSO_DATE:8>20250614 <TIME_ON:6>183000 <BAND:3>20m <EOR>\n`;
  writeFileSync(file, one('K1ABC') + one('K2DEF')); chmodSync(file, 0o600);
  const log = new Log(join(dir, 'w1giv.sqlite'), stations), was = unloggedTiming.retryMs;
  unloggedTiming.retryMs = 10;
  try {
    retryUnlogged(log, (u) => { if (u.rec.CALL !== 'K1ABC') throw new Error('busy'); });
    for (let i = 0; i < 300 && unloggedCount(log) !== 1; i++) await new Promise((r) => setTimeout(r, 10));
    assert.equal(unloggedCount(log), 1);
    assert.match(readFileSync(file, 'utf8'), /K2DEF/);
    assert.doesNotMatch(readFileSync(file, 'utf8'), /K1ABC/);
    assert.equal(statSync(file).mode & 0o777, 0o600);
  } finally { stopUnlogged(log); unloggedTiming.retryMs = was; log.close(); }
});
