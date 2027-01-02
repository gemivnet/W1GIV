// Contest audit fixes: real WA7BNM calendar titles, the Cabrillo name and header, serials, US and Canadian zones,
// deletes, WPX prefixes and points, the calendar's stale copy, and station profile warnings. Invented calls only.
import './fakes/own-tmp.ts';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations, realDay, type Config, type Station } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { cabrillo, check, createSession, deleteQso, getSession, logQso, sessionView, suggestions, updateSession } from '../src/features/contest.ts';
import { CONTESTS, defForTitle, famForTitle, wpxPrefix, zoneHint } from '../src/features/contest/defs.ts';
import { contests, isMajorContest } from '../src/extras.ts';
import { profileWarnings } from '../src/stations.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const cfg = { stations } as unknown as Config;
const fresh = () => { const log = new Log(':memory:', stations); applySchemas(log); return log; };
const at = (m: number) => new Date(Date.now() - (60 - m) * 60_000).toISOString();
const header = (text: string, tag: string) => text.split('\r\n').find((l) => l.startsWith(`${tag}:`))?.slice(tag.length + 1).trim();

test('calendar: the titles WA7BNM really uses pick the right rules, and the big ones are major', () => {
  // From contestcalendar.com/alphabetical.php (December 2026)
  const want: [string, string | undefined, boolean][] = [
    ['ARRL Inter. DX Contest, CW', 'ARRL-DX', true],
    ['ARRL Inter. DX Contest, SSB', 'ARRL-DX', true],
    ['ARRL Inter. Digital Contest', 'ARRL-DIGI', true],
    ['ARRL Sweepstakes Contest, CW', 'ARRL-SS', true],
    ['ARRL Sweepstakes Contest, SSB', 'ARRL-SS', true],
    ['ARRL 10-Meter Contest', 'ARRL-10', true],
    ['ARRL January VHF Contest', 'ARRL-VHF', true],
    ['ARRL June VHF Contest', 'ARRL-VHF', true],
    ['ARRL September VHF Contest', 'ARRL-VHF', true],
    ['ARRL Field Day', 'ARRL-FD', true],
    ['ARRL RTTY Roundup', 'ARRL-RTTY', true],
    ['CQ Worldwide DX Contest, CW', 'CQ-WW', true],
    ['CQ Worldwide DX Contest, SSB', 'CQ-WW', true],
    ['CQ Worldwide DX Contest, RTTY', 'CQ-WW-RTTY', true],
    ['CQ Worldwide VHF SSB/CW Contest', 'CQ-VHF', true],
    ['CQ Worldwide VHF Digital Contest', 'CQ-VHF', true],
    ['CQ WW WPX Contest, CW', 'CQ-WPX', true],
    ['CQ WW WPX Contest, SSB', 'CQ-WPX', true],
    ['CQ WW RTTY WPX Contest', 'CQ-WPX', true],
    ['CQ 160-Meter Contest, CW', 'CQ-160', true],
    ['IARU HF World Championship', 'IARU-HF', true],
    ['North American QSO Party, CW', 'NAQP', true],
    ['North American QSO Party, SSB', 'NAQP', true],
    ['North American QSO Party, RTTY', 'NAQP', true],
    ['Winter Field Day', 'WFD', true],
    ['CWops Test (CWT)', 'CWT', true],
  ];
  for (const [title, def, major] of want) {
    assert.equal(defForTitle(title)?.id, def, title);
    assert.equal(isMajorContest(title), major, title);
  }
  assert.equal(famForTitle('CQ WW WPX Contest, SSB'), 'PH');
  assert.equal(famForTitle('ARRL Sweepstakes Contest, CW'), 'CW');
  assert.equal(famForTitle('CQ WW RTTY WPX Contest'), 'DG');
  assert.equal(famForTitle('CQ Worldwide VHF SSB/CW Contest'), undefined);
  assert.equal(famForTitle('ARRL 10-Meter Contest'), undefined);
});

test('Cabrillo: a phone SS left on Mixed is ARRL-SS-SSB with SSB mode and the section as LOCATION', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'ARRL-SS', sent: { prec: 'A', check: '15', section: 'IL' }, category: { mode: 'MIXED', assisted: 'NON-ASSISTED' } });
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 14250, mode: 'USB', rcvd: { nr: '1', prec: 'B', check: '99', section: 'CT' }, ts: at(1) });
  logQso(cfg, log, s, { call: 'K2ZZZ', freq: 14255, mode: 'USB', rcvd: { nr: '2', prec: 'B', check: '98', section: 'ENY' }, ts: at(2) });
  const text = cabrillo(log, s, stations[0]);
  assert.equal(header(text, 'CONTEST'), 'ARRL-SS-SSB');
  assert.equal(header(text, 'CATEGORY-MODE'), 'SSB');
  assert.equal(header(text, 'LOCATION'), 'IL');
  assert.equal(getSession(log, s.id)!.cabrillo, 'ARRL-SS-SSB', 'the session follows the mode worked');
  // the main-log copy carries the corrected CONTEST_ID
  const main = log.db.prepare("SELECT json_extract(fields, '$.CONTEST_ID') AS c FROM qsos WHERE call = 'K1ZZZ'").get() as { c: string };
  assert.equal(main.c, 'ARRL-SS-SSB');
});

test('Cabrillo: CQ WW on RTTY-free CW stays CW; a typed name is kept and checked; the category change renames', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW', sent: { zone: '4' } });
  logQso(cfg, log, s, { call: 'JA1ZZZ', freq: 14025, mode: 'CW', rcvd: {}, ts: at(1) });
  assert.equal(header(cabrillo(log, s, stations[0]), 'CONTEST'), 'CQ-WW-CW');
  assert.equal(header(cabrillo(log, s, stations[0]), 'LOCATION'), 'CO', 'the station state when no section is sent');
  const party = createSession(cfg, log, { def: 'QSO-PARTY', cabrillo: 'oh-qso-party', sent: { loc: 'IL' } });
  assert.equal(party.cabrillo, 'OH-QSO-PARTY');
  assert.throws(() => createSession(cfg, log, { def: 'QSO-PARTY', cabrillo: 'A'.repeat(33) }), /at most 32/);
  assert.throws(() => createSession(cfg, log, { def: 'QSO-PARTY', cabrillo: 'OH_QSO' }), /letters, digits and hyphens/);
  const naqp = createSession(cfg, log, { def: 'NAQP', sent: { name: 'PAT', loc: 'IL' } });
  assert.equal(naqp.cabrillo, 'NAQP-CW');
  assert.equal(updateSession(log, naqp.id, { category: { mode: 'PH' } }).cabrillo, 'NAQP-SSB');
  assert.equal(updateSession(log, naqp.id, { cabrillo: 'NAQP-TEST' }).cabrillo, 'NAQP-TEST');
  assert.equal(updateSession(log, naqp.id, { cabrillo: '' }).cabrillo, 'NAQP-SSB', 'empty goes back to automatic');
});

test('serials: a deleted QSO\'s number is never sent again', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WPX', category: { mode: 'CW' } });
  logQso(cfg, log, s, { call: 'K1ZZZ', freq: 14025, mode: 'CW', rcvd: { nr: '5' }, ts: at(1) });
  const two = logQso(cfg, log, s, { call: 'K2ZZZ', freq: 14026, mode: 'CW', rcvd: { nr: '6' }, ts: at(2) });
  const three = logQso(cfg, log, s, { call: 'K3ZZZ', freq: 14027, mode: 'CW', rcvd: { nr: '7' }, ts: at(3) });
  assert.equal(three.sent.nr, '3');
  const del = deleteQso(log, s, two.id);
  assert.equal(del.mainLog, 'deleted');
  assert.equal(sessionView(log, s).nextSerial, 4);
  const four = logQso(cfg, log, s, { call: 'K4ZZZ', freq: 14028, mode: 'CW', rcvd: { nr: '8' }, ts: at(4) });
  assert.equal(four.sent.nr, '4');
});

test('deleting a QSO already sent to LoTW keeps the main-log copy and says so', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW', sent: { zone: '4' } });
  const q = logQso(cfg, log, s, { call: 'JA1ZZZ', freq: 14025, mode: 'CW', rcvd: { zone: '25' }, ts: at(1) });
  log.db.prepare("UPDATE qsos SET lotw_status = 'uploaded', lotw_uploaded_at = '2026-01-01T00:00:00Z' WHERE id = ?").run(q.qsoId);
  assert.equal(deleteQso(log, s, q.id).mainLog, 'kept: already uploaded to LoTW');
  assert.ok(log.qso(q.qsoId!));
});

test('zones: never filled in from the call for the USA and Canada; a call-area guess is a hint only', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW', sent: { zone: '4' } });
  const c = check(log, s, 'W6ZZZ', '20M', 'CW');
  assert.equal(c.prefill.zone, undefined);
  assert.equal(c.hints.zone, '3');
  assert.throws(() => logQso(cfg, log, s, { call: 'W6ZZZ', freq: 14025, mode: 'CW', rcvd: {} }), /missing CQ zone/);
  assert.throws(() => logQso(cfg, log, s, { call: 'VE7ZZZ', freq: 14025, mode: 'CW', rcvd: {} }), /missing CQ zone/);
  const w6 = logQso(cfg, log, s, { call: 'W6ZZZ', freq: 14025, mode: 'CW', rcvd: { zone: '3' } });
  assert.deepEqual(w6.mults, ['20M:Z3', '20M:C291']);
  // elsewhere the country file's zone is still the default
  assert.equal(check(log, s, 'DL1ZZZ', '20M', 'CW').prefill.zone, '14');
  // a forced US QSO with no zone counts no zone multiplier (never the country file's 5)
  const forced = logQso(cfg, log, s, { call: 'K7ZZZ', freq: 14030, mode: 'CW', rcvd: {}, force: true });
  assert.deepEqual(forced.mults, ['20M:C291']);
  assert.deepEqual(zoneHint('VE7ZZZ', 1), { cqz: 3, ituz: 2 });
  assert.equal(zoneHint('DL1ZZZ', 230), undefined);
  // IARU: a W6 with no ITU zone copied is not scored as ITU 8
  const iaru = createSession(cfg, log, { def: 'IARU-HF', sent: { zone: '8' } });
  assert.equal(check(log, iaru, 'W6ZZZ', '20M', 'CW').prefill.zone, undefined);
  assert.equal(check(log, iaru, 'W6ZZZ', '20M', 'CW').hints.zone, '6');
});

test('WPX: prefixes for two-part calls, and the RTTY point table', () => {
  assert.equal(wpxPrefix('VP2E/W1XX'), 'VP2');
  assert.equal(wpxPrefix('VP2E/K1ABC'), 'VP2');
  assert.equal(wpxPrefix('K1ABC/VP2E'), 'VP2');
  assert.equal(wpxPrefix('4X/W1AW'), '4X0');
  assert.equal(wpxPrefix('KH6/W1AW'), 'KH6');
  assert.equal(wpxPrefix('W1AW/KH6'), 'KH6');
  assert.equal(wpxPrefix('LY1000A'), 'LY1000');
  assert.equal(wpxPrefix('N0ABC/4'), 'N4');
  const wpx = CONTESTS.find((c) => c.id === 'CQ-WPX')!;
  const me = { call: 'N0CALL', dxcc: 291, cont: 'NA' };
  const them = (dxcc: number, cont: string) => ({ call: 'X', dxcc, cont });
  assert.equal(wpx.points({ call: 'X', band: '20M', fam: 'DG', rcvd: {}, them: them(1, 'NA') }, me), 2, 'RTTY: same continent, other country, is 2 (cqwpxrtty.com V.B.2)');
  assert.equal(wpx.points({ call: 'X', band: '40M', fam: 'DG', rcvd: {}, them: them(291, 'NA') }, me), 2, 'same country doubles on 40 m');
  assert.equal(wpx.points({ call: 'X', band: '40M', fam: 'DG', rcvd: {}, them: them(230, 'EU') }, me), 6);
  assert.equal(wpx.points({ call: 'X', band: '20M', fam: 'CW', rcvd: {}, them: them(1, 'NA') }, me), 2, 'CW keeps the NA exception');
});

test('CQ WW RTTY: older Canadian area spellings count as the same multiplier', () => {
  const log = fresh();
  const s = createSession(cfg, log, { def: 'CQ-WW-RTTY', sent: { zone: '4', loc: 'IL' } });
  const a = logQso(cfg, log, s, { call: 'VO1ZZZ', freq: 14085, mode: 'RTTY', rcvd: { zone: '5', loc: 'NF' } });
  assert.ok(a.mults.includes('20M:SNL'));
  const b = logQso(cfg, log, s, { call: 'VO1ZZY', freq: 14086, mode: 'RTTY', rcvd: { zone: '5', loc: 'NL' } });
  assert.deepEqual(b.newMults, []);
});

const rss = (items: [string, string][]) => `<rss><channel>${items.map(([t, w]) => `<item><title>${t}</title><link>https://example.invalid/${encodeURIComponent(t)}</link><description>${w}</description></item>`).join('')}</channel></rss>`;

test('suggestions: one line per contest, sessions counted, mode from the title', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-cal-'));
  const file = join(dir, 'cal.rss');
  writeFileSync(file, rss([['CWops Test (CWT)', '1300Z-1400Z, Dec 9'], ['CWops Test (CWT)', '1900Z-2000Z, Dec 9'], ['CWops Test (CWT)', '0300Z-0400Z, Dec 10'],
    ['CQ WW WPX Contest, SSB', '0000Z, Dec 9 to 2359Z, Dec 10']]));
  process.env.W1GIV_CONTESTS_FILE = file;
  process.env.W1GIV_FAKE_NOW = '2026-12-09T12:00:00Z';
  try {
    const s = await suggestions();
    assert.deepEqual(s.map((x) => [x.title, x.sessions, x.def, x.mode]), [['CWops Test (CWT)', 3, 'CWT', 'CW'], ['CQ WW WPX Contest, SSB', 1, 'CQ-WPX', 'PH']]);
  } finally {
    delete process.env.W1GIV_CONTESTS_FILE; delete process.env.W1GIV_FAKE_NOW;
  }
});

test('calendar: a failed fetch serves the last good copy for up to two days, then fails', async () => {
  const ok = (async () => new Response(rss([['ARRL 10-Meter Contest', '0000Z, Dec 12 to 2400Z, Dec 13']]))) as typeof fetch;
  const bad = (async () => new Response('down', { status: 503 })) as typeof fetch;
  const t0 = new Date('2026-12-09T00:00:00Z');
  assert.equal((await contests(ok, t0)).length, 1);
  assert.equal((await contests(bad, new Date(t0.getTime() + 7 * 3600_000))).length, 1, 'stale copy after the 6 hour cache');
  await assert.rejects(contests(bad, new Date(t0.getTime() + 49 * 3600_000)), /HTTP 503/);
});

test('profiles: real days only, the last day not before the first', () => {
  assert.ok(realDay('2024-02-29'));
  assert.ok(!realDay('2026-02-30'));
  assert.ok(!realDay('2026-2-3'));
  const y = (extra: string) => `callsign: N0CALL\nstations:\n  - id: a\n    grid: DM79wa\n${extra}`;
  assert.throws(() => parseStations(y('    from: 2026-02-30\n')), /real day/);
  assert.throws(() => parseStations(y('    from: 2026-05-02\n    to: 2026-05-01\n')), /before it starts/);
});

test('profiles: overlapping profiles the assignment rules cannot settle are warned about', () => {
  const st = (o: Partial<Station>): Station => ({ id: 'x', kind: 'fixed', name: o.id ?? 'x', callsign: 'N0CALL', grid: 'DM79wa', dxcc: 291, upload: true, archive: false, ...o });
  // the fixture: old home ends the day before the new one starts
  assert.deepEqual(profileWarnings(stations), []);
  const two = profileWarnings([st({ id: 'old', grid: 'FN42aa' }), st({ id: 'new', grid: 'DM79wa', from: '2026-01-01' })]);
  assert.equal(two.length, 1);
  assert.match(two[0]!.text, /fixed stations on the same days/);
  assert.match(two[0]!.text, /^old \(all dates\) and new \(2026-01-01 to open\)/);
  // a portable outing in the home square is settled by the rules (the outing wins its days)
  assert.deepEqual(profileWarnings([st({ id: 'home' }), st({ id: 'fd', kind: 'portable', from: '2026-06-27', to: '2026-06-28' })]), []);
  assert.equal(profileWarnings([st({ id: 'fd1', kind: 'portable', from: '2026-06-27', to: '2026-06-28' }), st({ id: 'fd2', kind: 'portable', from: '2026-06-28', to: '2026-06-29' })]).length, 1);
  assert.equal(profileWarnings([st({ id: 'm1', kind: 'mobile' }), st({ id: 'm2', kind: 'mobile', from: '2026-03-01' })]).length, 1);
  // other calls never clash; /P is the same station
  assert.deepEqual(profileWarnings([st({ id: 'a' }), st({ id: 'b', callsign: 'N0CALM' })]), []);
  assert.equal(profileWarnings([st({ id: 'a' }), st({ id: 'b', callsign: 'N0CALL/P' })]).length, 1);
});
