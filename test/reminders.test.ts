// Reminders: which nets, skeds and passes are due for a notification. Invented rows only.
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { nets, storeDirectory } from '../src/features/nets.ts';
import { reminders, upcoming } from '../src/features/reminders.ts';

test('reminders: own nets, followed directory nets and chosen passes in the window', async () => {
  const prev = { now: process.env.W1GIV_FAKE_NOW, tz: process.env.TZ };
  process.env.W1GIV_FAKE_NOW = '2026-07-28T11:00:00Z'; // Tuesday 06:00 Central
  process.env.TZ = 'America/Chicago';
  try {
    const log = new Log(':memory:', []);
    log.db.exec(nets.schema!);
    log.db.exec(reminders.schema!);
    storeDirectory(log, readFileSync(new URL('./fixtures/net-directory.csv', import.meta.url), 'utf8'), new Date('2026-07-01T00:00:00Z'));
    const coffee = log.db.prepare("SELECT key FROM nets_directory WHERE name = 'Morning Coffee Net'").get() as { key: string };
    const lunch = log.db.prepare("SELECT key FROM nets_directory WHERE name = 'Lunch Net'").get() as { key: string };
    for (const k of [coffee.key, lunch.key]) log.db.prepare('INSERT INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?)').run(k, 'x', '2026-07-01T00:00:00Z');
    log.db.prepare('INSERT INTO reminders_nets (key, lead_min) VALUES (?, 10)').run(coffee.key); // lunch: followed, no reminder
    const now = new Date().toISOString();
    log.db.prepare(`INSERT INTO nets_mine (kind, name, freq, mode, tone, recurrence, time, ncs, reminder_min, notes, status, following, created_at, updated_at)
      VALUES ('sked', 'Sked with a friend', '14.250', 'USB', '', '2026-07-28', '19:00', '', 15, '', 'confirmed', 1, ?, ?)`).run(now, now);
    log.db.prepare('INSERT INTO reminders_sats (norad, sat, aos, los, lead_min, created_at) VALUES (1, ?, ?, ?, 5, ?)').run('XO-1', '2026-07-28T20:00:00.000Z', '2026-07-28T20:10:00.000Z', now);
    log.db.prepare('INSERT INTO reminders_sats (norad, sat, aos, los, lead_min, created_at) VALUES (1, ?, ?, ?, 5, ?)').run('XO-1', '2026-07-27T20:00:00.000Z', '2026-07-27T20:10:00.000Z', now);

    const list = await upcoming(log, 24);
    assert.deepEqual(list.map((r) => [r.kind, r.title, r.at, r.leadMin]), [
      ['net', 'Morning Coffee Net', '2026-07-28T12:00:00.000Z', 10],
      ['sked', 'Sked with a friend', '2026-07-29T00:00:00.000Z', 15],
      ['sat', 'XO-1 pass', '2026-07-28T20:00:00.000Z', 5],
    ].sort((a, b) => String(a[2]).localeCompare(String(b[2]))));
    assert.ok(!list.some((r) => r.title === 'Lunch Net'));
  } finally {
    process.env.W1GIV_FAKE_NOW = prev.now; if (prev.now === undefined) delete process.env.W1GIV_FAKE_NOW;
    process.env.TZ = prev.tz; if (prev.tz === undefined) delete process.env.TZ;
  }
});

test('reminders: a pass re-predicted a few seconds later replaces its reminder; the calendar shows reminded passes only', async () => {
  const { calendarPasses, goodPass } = await import('../src/features/nets.ts');
  const log = new Log(':memory:', []);
  log.db.exec(nets.schema!);
  log.db.exec(reminders.schema!);
  const post = reminders.routes!.find((r) => r.method === 'POST' && r.path === '/api/reminders/sats')!;
  const add = (aos: string) => post.handle({ log, body: async () => ({ norad: 1, sat: 'XO-1', aos, los: '2026-07-28T20:10:00Z', leadMin: 5 }) } as never);
  await add('2026-07-28T20:00:00Z');
  await add('2026-07-28T20:00:07Z');
  const rows = log.db.prepare('SELECT aos FROM reminders_sats').all() as { aos: string }[];
  assert.deepEqual(rows.map((r) => r.aos), ['2026-07-28T20:00:07.000Z']);

  const pass = (id: string, norad: number, aos: string, maxEl: number, active = true) =>
    ({ id, norad, sat: `XO-${norad}`, kind: 'FM', mode: 'FM', aos, los: aos, maxEl, aosAz: 0, losAz: 0, active });
  const all = () => [pass('a', 1, '2026-07-28T20:00:03Z', 40), pass('b', 2, '2026-07-28T21:00:00Z', 70), pass('c', 3, '2026-07-28T22:00:00Z', 70, false)];
  assert.deepEqual(calendarPasses(log, all, null).map((p) => p.id), ['a'], 'only the reminded pass, matched within 2 min');
  assert.deepEqual(calendarPasses(log, all, 'good').map((p) => p.id), ['a', 'b'], 'passes=good adds active good passes');
  assert.equal(goodPass(pass('d', 4, '2026-07-28T22:00:00Z', 70, false)), false);
  log.db.exec('DELETE FROM reminders_sats');
  let computed = false;
  assert.deepEqual(calendarPasses(log, () => { computed = true; return all(); }, null), []);
  assert.equal(computed, false, 'no reminders: the passes are not even computed');
});
