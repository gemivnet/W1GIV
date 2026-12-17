import { readFileSync } from 'node:fs';
// Nets feature: sheet parsers, recurrence rules, time zones, the store and the calendar. Invented rows only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import {
  expand, parseCsv, parseDirectory, parseHamfestDate, parseHamfests, parseRule, parseTime, ruleOn, zonedInstant, hamfestCancelled,
} from '../src/features/nets/parse.ts';
import { nets, calendar, checkIn, directory, due, hamfests, mineValues, refresh, storeDirectory, storeHamfests, upNext } from '../src/features/nets.ts';

const Z = 'America/Denver';

const DIRECTORY = readFileSync(new URL('./fixtures/net-directory.csv', import.meta.url), 'utf8');

const HAMFESTS = readFileSync(new URL('./fixtures/hamfests.csv', import.meta.url), 'utf8');

function freshLog(): Log {
  const log = new Log(':memory:', []);
  log.db.exec(nets.schema!);
  return log;
}

test('CSV: quoted fields with commas, quotes and newlines', () => {
  assert.deepEqual(parseCsv('a,"b, c","say ""hi""","x\ny"\r\n1,2'), [['a', 'b, c', 'say "hi"', 'x\ny'], ['1', '2']]);
});

test('times', () => {
  assert.equal(parseTime('8:00PM'), '20:00');
  assert.equal(parseTime('12:00AM'), '00:00');
  assert.equal(parseTime('12:00PM'), '12:00');
  assert.equal(parseTime('7:00 AM'), '07:00');
  assert.equal(parseTime('9:07pm'), '21:07');
  assert.equal(parseTime('20:30'), '20:30');
  assert.equal(parseTime('noonish'), undefined);
});

test('recurrence vocabulary', () => {
  assert.deepEqual(parseRule('Daily'), { kind: 'weekly', days: [0, 1, 2, 3, 4, 5, 6] });
  assert.deepEqual(parseRule('Weekdays'), { kind: 'weekly', days: [1, 2, 3, 4, 5] });
  assert.deepEqual(parseRule('Monday - Saturday'), { kind: 'weekly', days: [1, 2, 3, 4, 5, 6] });
  assert.deepEqual(parseRule('Daily - Except Fridays'), { kind: 'weekly', days: [0, 1, 2, 3, 4, 6] });
  assert.deepEqual(parseRule('1st 3rd 5th Saturday'), { kind: 'weekly', days: [6], nth: [1, 3, 5] });
  assert.deepEqual(parseRule('First & Third Tuesday'), { kind: 'weekly', days: [2], nth: [1, 3] });
  assert.deepEqual(parseRule('2nd & 4th\nWednesday'), { kind: 'weekly', days: [3], nth: [2, 4] });
  assert.deepEqual(parseRule('1st, 2nd, 4th\nThursday'), { kind: 'weekly', days: [4], nth: [1, 2, 4] });
  assert.deepEqual(parseRule('Last Friday'), { kind: 'weekly', days: [5], nth: [-1] });
  assert.deepEqual(parseRule('1st Thurs (Oct to Feb) @ 7:00PM'), { kind: 'weekly', days: [4], nth: [1], months: [10, 11, 12, 1, 2], time: '19:00' });
  assert.deepEqual(parseRule('Dec 26'), { kind: 'yearly', month: 12, day: 26 });
  assert.deepEqual(parseRule('2026-12-20'), { kind: 'once', date: '2026-12-20' });
  assert.deepEqual(parseRule('?'), { kind: 'unscheduled' });
  assert.deepEqual(parseRule(''), { kind: 'unscheduled' });
  assert.deepEqual(parseRule('Every blue moon'), { kind: 'unparsed', raw: 'Every blue moon' });
  assert.deepEqual(parseRule('Monday (sometimes)'), { kind: 'unparsed', raw: 'Monday (sometimes)' });
});

test('nth weekdays, last weekdays, month windows', () => {
  const r = parseRule('1st 3rd 5th Saturday');
  assert.deepEqual(expand(r, '20:00', '2026-08-01', '2026-08-31', Z).map((o) => o.date), ['2026-08-01', '2026-08-15', '2026-08-29']);
  assert.equal(ruleOn(parseRule('Last Friday'), '2026-12-25'), true);
  assert.equal(ruleOn(parseRule('Last Friday'), '2026-12-18'), false);
  const w = parseRule('1st Thurs (Oct to Feb) @ 7:00PM');
  assert.deepEqual(expand(w, null, '2026-03-01', '2027-03-31', Z).map((o) => o.date), ['2026-10-01', '2026-11-05', '2026-12-03', '2027-01-07', '2027-02-04']);
  assert.deepEqual(expand(parseRule('?'), '20:00', '2026-01-01', '2026-12-31', Z), []);
});

test('Mountain time across DST', () => {
  assert.equal(zonedInstant('2026-07-07', '20:00', Z).toISOString(), '2026-07-08T02:00:00.000Z'); // MDT
  assert.equal(zonedInstant('2026-12-08', '20:00', Z).toISOString(), '2026-12-09T03:00:00.000Z'); // MST
  const [o] = expand(parseRule('Sunday'), '02:30', '2026-03-08', '2026-03-08', Z); // skipped hour moves forward
  assert.equal(o!.start, '2026-03-08T09:30:00.000Z');
  assert.equal(expand(parseRule('Daily'), null, '2026-01-01', '2026-01-01', Z)[0]!.start, null);
});

test('directory sheet: header, continuation rows, footer, flags', () => {
  const d = parseDirectory(DIRECTORY);
  assert.equal(d.updated, 'Mar 3, 2026');
  assert.deepEqual(d.nets.map((n) => n.name), ['Morning Coffee Net', 'Lunch Net', 'AM Gathering', 'Mobile Net', 'Music Net', 'Emcomm Net', 'Builders Net', 'Winter Net', 'RTTY Autostart Net', 'Boxing Day Net', 'Mystery Net']);
  const coffee = d.nets[0]!;
  assert.equal(coffee.freqs.length, 2);
  assert.equal(coffee.freqs[1]!.freq, '442.100');
  assert.equal(d.nets[1]!.freqs[1]!.label, 'Backup Repeater for Lunch Net');
  assert.equal(d.nets.find((n) => n.name === 'RTTY Autostart Net')!.rule.kind, 'unscheduled');
  const mystery = d.nets.find((n) => n.name === 'Mystery Net')!;
  assert.equal(mystery.flagged, true);
  assert.deepEqual(mystery.rule, { kind: 'unparsed', raw: 'Every blue moon' });
  assert.equal(new Set(d.nets.map((n) => n.key)).size, d.nets.length);
  assert.throws(() => parseDirectory('a,b\n1,2'), /not a net directory/);
});

test('hamfest dates as people write them', () => {
  assert.deepEqual(parseHamfestDate('Sun Jan 14, 2024'), { start: '2024-01-14', end: '2024-01-14' });
  assert.deepEqual(parseHamfestDate('Sat, Jan 23, 2027'), { start: '2027-01-23', end: '2027-01-23' });
  assert.deepEqual(parseHamfestDate('Sat Feb. 21, 2026'), { start: '2026-02-21', end: '2026-02-21' });
  assert.deepEqual(parseHamfestDate('Sat May. 2, 2026'), { start: '2026-05-02', end: '2026-05-02' });
  assert.deepEqual(parseHamfestDate('Fri-Sun May 15-17 2026'), { start: '2026-05-15', end: '2026-05-17' });
  assert.deepEqual(parseHamfestDate('Fri-Sat July 31 & Aug 1, 2026'), { start: '2026-07-31', end: '2026-08-01' });
  assert.deepEqual(parseHamfestDate('Sat/Sun Sept 19-20, 2026'), { start: '2026-09-19', end: '2026-09-20' });
  assert.deepEqual(parseHamfestDate('Fri/Sat Sept 19-20, 2025'), { start: '2025-09-19', end: '2025-09-20' });
  assert.equal(parseHamfestDate('TBD'), null);
  assert.equal(parseHamfestDate('Feb 30, 2026'), null);
});

test('hamfest sheet and cancellations', () => {
  const list = parseHamfests(HAMFESTS);
  assert.equal(list.length, 7); // footer rows dropped
  const by = (n: string) => list.find((h) => h.name === n)!;
  assert.equal(by('Old Winter Hamfest').cancelled, false); // "No Venue for 2025" is about another year
  assert.equal(by('Summerfest').cancelled, true);
  assert.equal(by('Gone Hamfest').cancelled, true);
  assert.equal(by('Superfest').cancelled, false);
  assert.equal(by('Radiofest').end, '2026-08-01');
  assert.equal(hamfestCancelled('CANCELED', 2026), true);
  assert.equal(hamfestCancelled('Talk-in on simplex', 2026), false);
});

test('store: fetch at most daily, keep the last good copy when a fetch fails', async () => {
  const log = freshLog();
  process.env.W1GIV_NET_DIRECTORY_CSV = 'https://example.invalid/directory.csv';
  try {
    const ok = (async () => new Response(DIRECTORY, { headers: { 'content-type': 'text/csv' } })) as typeof fetch;
    const t0 = new Date('2026-03-01T12:00:00Z');
    await refresh(log, 'directory', { fetchImpl: ok, now: t0 });
    assert.equal(directory(log).length, 11);
    let calls = 0;
    const counting = (async () => { calls++; return new Response('x'); }) as typeof fetch;
    await refresh(log, 'directory', { fetchImpl: counting, now: new Date('2026-03-02T06:00:00Z') });
    assert.equal(calls, 0, 'not due within a day');
    const html = (async () => new Response('<html>sign in</html>', { headers: { 'content-type': 'text/html' } })) as typeof fetch;
    await refresh(log, 'directory', { fetchImpl: html, now: new Date('2026-03-02T13:00:00Z') });
    assert.equal(directory(log).length, 11, 'last good copy kept');
    const st = log.db.prepare("SELECT * FROM nets_sources WHERE source = 'directory'").get() as { error: string; ok_at: string };
    assert.match(st.error, /web page/);
    assert.equal(st.ok_at, t0.toISOString());
    assert.equal(due({ attemptedAt: '2026-03-02T13:00:00Z', okAt: t0.toISOString(), error: 'x' }, new Date('2026-03-02T15:00:00Z')), false);
    assert.equal(due({ attemptedAt: '2026-03-02T13:00:00Z', okAt: t0.toISOString(), error: 'x' }, new Date('2026-03-02T16:00:00Z')), true);
  } finally { delete process.env.W1GIV_NET_DIRECTORY_CSV; }
});

test('directory search and follows survive a changed row', () => {
  const log = freshLog();
  storeDirectory(log, DIRECTORY);
  assert.deepEqual(directory(log, { q: 'lunch' }).map((n) => n.name), ['Lunch Net']);
  assert.deepEqual(directory(log, { day: 'sat' }).map((n) => n.name), ['Morning Coffee Net', 'AM Gathering', 'Mobile Net', 'Music Net']);
  assert.deepEqual(directory(log, { band: '160m' }).map((n) => n.name), ['Mobile Net']);
  assert.equal(directory(log, { band: '70cm' })[0]!.name, 'Morning Coffee Net');
  const lunch = directory(log, { q: 'lunch' })[0]!;
  log.db.prepare('INSERT INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?)').run(lunch.key, lunch.name, '2026-01-01T00:00:00Z');
  storeDirectory(log, DIRECTORY.replace('Weekdays,12:00PM,Lunch Net', 'Weekdays,12:30PM,Lunch Net'));
  const moved = directory(log, { q: 'lunch' })[0]!;
  assert.notEqual(moved.key, lunch.key);
  assert.equal(moved.following, true);
  assert.equal(moved.at, '12:30');
});

test('own nets: validation', () => {
  assert.deepEqual(mineValues({ name: '', recurrence: 'whenever' }).problems, ['name is required', 'recurrence "whenever" is not understood']);
  assert.match(mineValues({ name: 'X', recurrence: 'Tuesday', time: '25:00' }).problems![0]!, /not a time/);
  const v = mineValues({ name: 'Club net', recurrence: '1st & 3rd Sunday', time: '8:00PM', ncs: 'n0call', reminderMin: '10' }).values!;
  assert.equal(v.time, '20:00');
  assert.equal(v.ncs, 'N0CALL');
  assert.equal(v.reminderMin, 10);
  assert.equal(v.following, true);
});

test('calendar: followed nets, own nets and skeds, hamfests, contests; check-ins', async () => {
  const log = freshLog();
  storeDirectory(log, DIRECTORY);
  storeHamfests(log, HAMFESTS);
  process.env.W1GIV_FAKE_NOW = '2026-07-28T17:00:00Z'; // Tuesday 11:00 Mountain
  const savedTz = process.env.TZ;
  process.env.TZ = Z;
  try {
    const lunch = directory(log, { q: 'lunch' })[0]!;
    log.db.prepare('INSERT INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?)').run(lunch.key, lunch.name, '2026-07-01T00:00:00Z');
    const now = '2026-07-01T00:00:00Z';
    log.db.prepare(`INSERT INTO nets_mine (kind, name, freq, mode, recurrence, time, ncs, reminder_min, following, created_at, updated_at) VALUES
      ('net', 'Club net', '146.940', 'FM', 'Tuesday', '20:00', 'N0CALL', 10, 1, ?, ?),
      ('sked', 'K1ABC', '7.230', 'SSB', '2026-07-30', '21:00', '', NULL, 1, ?, ?),
      ('net', 'Hidden net', '', '', 'Daily', '09:00', '', NULL, 0, ?, ?)`).run(now, now, now, now, now, now);
    const contestFeed = async () => [
      { title: 'Example Sprint', link: 'https://example.org/sprint', when: '0000Z-0400Z, Jul 30', start: '2026-07-30T00:00:00.000Z', end: '2026-07-30T04:00:00.000Z', major: true },
      { title: 'Tiny Weekly Test', link: 'https://example.org/tiny', when: '0100Z-0200Z, Jul 30', start: '2026-07-30T01:00:00.000Z', end: '2026-07-30T02:00:00.000Z', major: false },
    ];
    const passes = () => [
      { id: 'p1', norad: 1, sat: 'XO-1', kind: 'FM', mode: 'FM', aos: '2026-07-29T15:00:00Z', los: '2026-07-29T15:10:00Z', maxEl: 62, aosAz: 200, losAz: 20 },
    ];
    const cal = await calendar(log, { contestFeed, passes });
    assert.equal(cal.events.some((e) => e.title === 'Tiny Weekly Test'), false); // small contests stay off the calendar
    const sat = cal.events.find((e) => e.kind === 'sat');
    assert.equal(sat?.title, 'XO-1 pass');
    assert.equal(sat?.time, '09:00');
    assert.equal(cal.from, '2026-07-27');
    assert.equal(cal.to, '2026-08-02');
    assert.equal(cal.today, '2026-07-28');
    const kinds = cal.events.map((e) => `${e.date} ${e.time ?? '-'} ${e.kind} ${e.title}`);
    assert.ok(kinds.includes('2026-07-28 20:00 net Club net'));
    assert.ok(kinds.includes('2026-07-30 21:00 sked K1ABC'));
    assert.ok(kinds.includes('2026-07-29 18:00 contest Example Sprint'), 'contest in local time');
    assert.ok(kinds.includes('2026-07-31 15:00 hamfest Radiofest'));
    assert.equal(cal.events.filter((e) => e.title === 'Lunch Net').length, 5);
    assert.ok(!kinds.some((k) => k.includes('Hidden net')));
    assert.equal(cal.events.find((e) => e.title === 'Radiofest')!.endDate, '2026-08-01');

    const club = cal.events.find((e) => e.title === 'Club net')!;
    assert.equal(club.start, '2026-07-29T02:00:00.000Z');
    const c1 = checkIn(log, { source: 'mine', ref: club.ref, occurrence: '2026-07-22T02:00:00.000Z' });
    assert.ok(!('problems' in c1));
    const c2 = checkIn(log, { source: 'mine', ref: club.ref, occurrence: '2026-07-22T02:00:00.000Z', heard: 'N0CALL K1ABC W1AW' });
    assert.ok(!('problems' in c2) && c2.id === c1.id && c2.heard === 'N0CALL K1ABC W1AW');
    assert.deepEqual(checkIn(log, { source: 'directory', ref: 'nope' }), { problems: ['no such directory net'] });
    const again = await calendar(log, { contestFeed });
    const stats = again.events.find((e) => e.title === 'Club net')!.checkins!;
    assert.equal(stats.count, 1);
    assert.equal(stats.of, 4); // Jun 30, Jul 7, 14, 21: the Tuesdays since the net was added (Jun 30 local), not tonight's
    const next = upNext(log, 2);
    assert.deepEqual(next.map((e) => e.title), ['Lunch Net', 'Club net']);
    // the Nets page's Up next: every directory net with a time in the next two days, followed or not, marked
    const all = upNext(log, 50, true);
    assert.ok(all.length > 2 && all.some((e) => e.source === 'directory' && !e.following), 'unfollowed directory nets come too');
    assert.equal(all.find((e) => e.title === 'Lunch Net')!.following, true);
    assert.equal(all.find((e) => e.title === 'Club net')!.following, true, 'your own nets count as followed');
    assert.ok(!all.some((e) => e.title === 'Hidden net'), 'an own net you stopped following stays off');
    assert.ok(all.every((e) => e.date <= '2026-07-30'), 'two days ahead');
    assert.deepEqual(all.map((e) => e.start), [...all.map((e) => e.start)].sort(), 'soonest first');
    assert.equal(new Set(all.map((e) => `${e.source}:${e.ref}`)).size, all.length, 'each net once, at its next time');

    assert.deepEqual(hamfests(log, { upcoming: true }).map((h) => h.name), ['Radiofest', 'Superfest']);
    const failing = await calendar(log, { contestFeed: async () => { throw new Error('feed down'); } });
    assert.equal(failing.contestsError, 'feed down');
  } finally {
    delete process.env.W1GIV_FAKE_NOW;
    if (savedTz === undefined) delete process.env.TZ; else process.env.TZ = savedTz;
  }
});
