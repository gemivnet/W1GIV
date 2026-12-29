// The nightly LoTW sync a restart made the server miss runs after the next start, and so does a retry the restart
// dropped. Nothing talks to LoTW: fetch is a stand-in that answers an empty report.
import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, type Config } from '../src/config.ts';
import { CATCH_UP_DELAY_MS, lastSlot, missedSync, schedule } from '../src/server.ts';

const stations = parseStations(`callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    upload: true
`);

test('lastSlot is the latest HH:MM at or before now, also across a DST change', () => {
  assert.equal(lastSlot('03:30', new Date(2026, 0, 2, 4, 0)).getTime(), new Date(2026, 0, 2, 3, 30).getTime());
  assert.equal(lastSlot('03:30', new Date(2026, 0, 2, 3, 30)).getTime(), new Date(2026, 0, 2, 3, 30).getTime());
  assert.equal(lastSlot('03:30', new Date(2026, 0, 2, 3, 29)).getTime(), new Date(2026, 0, 1, 3, 30).getTime());
  const fall = lastSlot('03:30', new Date(2026, 10, 1, 12, 0)); // the day the clocks go back
  assert.deepEqual([fall.getDate(), fall.getHours(), fall.getMinutes()], [1, 3, 30]);
});

test('missedSync: a night without a sync is caught up, a sync since the slot (by hand too) is enough', () => {
  const now = new Date(2026, 0, 2, 9, 0);
  const at = (d: Date) => ({ started: d.toISOString() });
  // the server restarted at 03:30 and the last sync is from the night before
  assert.deepEqual(missedSync('03:30', at(new Date(2026, 0, 1, 3, 30, 5)), null, now), { inMs: CATCH_UP_DELAY_MS, nightly: true, attempt: 0 });
  assert.deepEqual(missedSync('03:30', null, null, now), { inMs: CATCH_UP_DELAY_MS, nightly: true, attempt: 0 }, 'never synced');
  assert.equal(missedSync('03:30', at(new Date(2026, 0, 2, 3, 30, 2)), null, now), null);
  assert.equal(missedSync('03:30', at(new Date(2026, 0, 2, 7, 52)), null, now), null, 'a Sync press after the slot');
  // just before the slot, yesterday's run counts
  assert.equal(missedSync('03:30', at(new Date(2026, 0, 1, 3, 30, 2)), null, new Date(2026, 0, 2, 3, 29)), null);
});

test('missedSync: a retry lost with the old process runs at its time, at the earliest after the start delay', () => {
  const now = new Date(2026, 0, 2, 4, 0);
  const last = { started: new Date(2026, 0, 2, 3, 30).toISOString() };
  const later = { at: new Date(2026, 0, 2, 4, 30).toISOString(), attempt: 1 };
  assert.deepEqual(missedSync('03:30', last, later, now), { inMs: 30 * 60_000, nightly: false, attempt: 1 });
  const overdue = { at: new Date(2026, 0, 2, 3, 0).toISOString(), attempt: 2 };
  assert.deepEqual(missedSync('03:30', last, overdue, now), { inMs: CATCH_UP_DELAY_MS, nightly: false, attempt: 2 });
  assert.equal(missedSync('03:30', last, { at: 'garbage', attempt: 1 }, now), null);
  // a missed night wins over an old retry: the nightly run (with QRZ) is the bigger one
  assert.equal(missedSync('03:30', { started: new Date(2026, 0, 1, 3, 30).toISOString() }, overdue, now)!.nightly, true);
});

/** A server's log and config with LoTW credentials and no upload key (so a sync only pulls), fetch stubbed. */
function setup() {
  const log = new Log(':memory:', stations);
  // schedule() reads the real clock: the nightly time is always 6 hours ago here, so the night's own run never comes
  // due inside a test (with a fixed 03:30 these failed when run at 03:28)
  const slot = new Date(Date.now() - 6 * 3600_000);
  const cfg = {
    stations, syncAt: `${String(slot.getHours()).padStart(2, '0')}:${String(slot.getMinutes()).padStart(2, '0')}`,
    lotw: { username: 'u', password: 'p', baseUrl: 'https://lotw.invalid' },
    tqsl: { keyPassword: undefined, helper: 'false' },
  } as unknown as Config;
  const calls: string[] = [];
  const real = globalThis.fetch;
  globalThis.fetch = (async (url: string | URL) => { calls.push(String(url)); return new Response('<APP_LoTW_NUMREC:1>0\n<eoh>\n'); }) as typeof fetch;
  mock.timers.enable({ apis: ['setTimeout'] });
  return {
    log, cfg, calls,
    done: () => { mock.timers.reset(); globalThis.fetch = real; },
  };
}

/** Let the sync's promises (real I/O, real microtasks) run after a timer fired. */
async function settle(until: () => boolean): Promise<void> {
  for (let i = 0; i < 200 && !until(); i++) await new Promise((r) => setImmediate(r));
}

test('a server that starts after a missed night syncs two minutes later, once', async () => {
  const t = setup();
  try {
    t.log.setState('sync.last', JSON.stringify({ started: new Date(Date.now() - 50 * 3600_000).toISOString(), ok: true }));
    schedule(t.cfg, t.log);
    mock.timers.tick(CATCH_UP_DELAY_MS - 1000);
    await settle(() => false);
    assert.equal(t.calls.length, 0, 'not before the start delay');
    mock.timers.tick(1000);
    await settle(() => !!t.log.events(5).find((e) => e.kind === 'pull'));
    assert.ok(t.calls.some((u) => u.startsWith('https://lotw.invalid/')), 'pulled from LoTW');
    const last = JSON.parse(t.log.getState('sync.last')!) as { started: string; ok: boolean };
    assert.ok(Date.now() - Date.parse(last.started) < 60_000, 'sync.last is this run');
    const n = t.calls.length;
    mock.timers.tick(CATCH_UP_DELAY_MS);
    await settle(() => false);
    assert.equal(t.calls.length, n, 'nothing more until the nightly run');
  } finally { t.done(); }
});

test('a server that starts after tonight\'s sync ran does not sync again', async () => {
  const t = setup();
  try {
    t.log.setState('sync.last', JSON.stringify({ started: new Date().toISOString(), ok: true }));
    schedule(t.cfg, t.log);
    mock.timers.tick(CATCH_UP_DELAY_MS * 3);
    await settle(() => false);
    assert.deepEqual(t.calls, []);
  } finally { t.done(); }
});

test('a retry the restart dropped runs at its time and clears itself when LoTW answers', async () => {
  const t = setup();
  try {
    t.log.setState('sync.last', JSON.stringify({ started: new Date().toISOString(), ok: false, error: 'fetch failed' }));
    t.log.setState('sync.retry', JSON.stringify({ at: new Date(Date.now() + 10 * 60_000).toISOString(), attempt: 1 }));
    schedule(t.cfg, t.log);
    mock.timers.tick(CATCH_UP_DELAY_MS);
    await settle(() => false);
    assert.equal(t.calls.length, 0, 'waits for the retry time');
    mock.timers.tick(10 * 60_000 - CATCH_UP_DELAY_MS + 1000);
    await settle(() => t.log.getState('sync.retry') === undefined || t.log.getState('sync.retry') === null);
    assert.ok(t.calls.length > 0, 'the retry ran');
    assert.ok(!t.log.getState('sync.retry'), 'a sync that worked leaves no retry behind');
  } finally { t.done(); }
});

test('no LoTW login and no QRZ book: nothing to catch up', async () => {
  const t = setup();
  try {
    const cfg = { ...t.cfg, lotw: { baseUrl: 'https://lotw.invalid' } } as unknown as Config;
    schedule(cfg, t.log);
    mock.timers.tick(CATCH_UP_DELAY_MS * 3);
    await settle(() => false);
    assert.deepEqual(t.calls, []);
    assert.equal(t.log.events(5).length, 0);
  } finally { t.done(); }
});
