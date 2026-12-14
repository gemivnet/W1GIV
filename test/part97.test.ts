// Part 97 reader: the eCFR XML parser (on a small excerpt of the real document's structure), the weekly cache, the
// routes' answers, search and the station notes. Never touches the network: fetch is a stub.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Log } from '../src/db.ts';
import { makeLeveler, parsePart97, part97, listPart97, plain, refreshPart97, searchPart97, sectionPart97, storePart97 } from '../src/features/part97.ts';
import { PART97_NOTES } from '../src/features/part97-notes.ts';

const XML = readFileSync(new URL('./fixtures/part97.xml', import.meta.url), 'utf8');
const NOW = new Date('2026-12-14T12:00:00Z');

function freshLog(): Log {
  const log = new Log(':memory:', []);
  log.db.exec(part97.schema!);
  return log;
}
const fetchStub = (opts: { xml?: string; asOf?: string; fail?: string } = {}) => {
  const urls: string[] = [];
  const f = async (url: string) => {
    urls.push(url);
    if (opts.fail) return new Response('no', { status: 500 });
    if (url.endsWith('titles.json')) return Response.json({ titles: [{ number: 46, up_to_date_as_of: '2020-01-01' }, { number: 47, up_to_date_as_of: opts.asOf ?? '2026-12-10', latest_amended_on: '2026-12-03' }] });
    return new Response(opts.xml ?? XML);
  };
  return Object.assign(f, { urls });
};

test('parses subparts, sections, headings and the amendment note', () => {
  const doc = parsePart97(XML);
  assert.deepEqual(doc.subparts.map((s) => s.id), ['A', 'C', 'D', 'Appendix']);
  assert.equal(doc.subparts[0]!.title, 'General Provisions');
  assert.deepEqual(doc.sections.map((s) => s.num), ['97.13', '97.27-97.29', '97.221', '97.301', 'Appendix 1 to Part 97']);
  const s221 = doc.sections.find((s) => s.num === '97.221')!;
  assert.equal(s221.heading, 'Automatically controlled digital station.');
  assert.equal(s221.subpart, 'C');
  assert.match(s221.citation, /^\[.*FR/);
  assert.match(s221.text, /14\.0950-14\.0995 MHz/);
  assert.equal(doc.sections.find((s) => s.num === '97.27-97.29')!.heading, '[Reserved]');
  assert.equal(doc.sections.find((s) => s.num === 'Appendix 1 to Part 97')!.heading, 'Places Where the Amateur Service is Regulated by the FCC');
});

test('paragraphs keep the (a) (1) (i) levels; italics are marked; an inserted notice is a note', () => {
  const doc = parsePart97(XML);
  const s13 = doc.sections.find((s) => s.num === '97.13')!;
  const ps = s13.blocks.filter((b) => b.k === 'p');
  assert.deepEqual(ps.slice(0, 4).map((b) => (b as { level: number }).level), [0, 0, 0, 1]);
  assert.ok(s13.blocks.some((b) => b.k === 'note' && /delayed indefinitely/.test(b.text)));
  const italic = ps.find((b) => //.test((b as { text: string }).text)) as { text: string };
  assert.ok(italic, 'an italic run');
  assert.ok(!/[]/.test(plain(italic.text)));
});

test('tables come out as head rows and body rows with cell text', () => {
  const t = parsePart97(XML).sections.find((s) => s.num === '97.301')!.blocks.find((b) => b.k === 'table');
  assert.ok(t && t.k === 'table');
  assert.equal(t.head[0]![0], 'Wavelength band');
  assert.deepEqual(t.rows.find((r) => r[0] === '2 m'), ['2 m', '144-146', '144-148', '144-148', '(a), (k).']);
});

test('levels: letters, digits, roman numerals, capitals, and (i) after (h)', () => {
  const lv = makeLeveler();
  const levels = ['Intro text', '(a) x', '(1) x', '(i) x', '(ii) x', '(A) x', '(B) x', '(iii) x', '(2) x', '(b) x', '(1) x', '(c) x', '(h) x', '(i) x', '(j) x', '(1) x', '(i) x', '(ii) x']
    .map((t) => lv(t));
  assert.deepEqual(levels, [0, 0, 1, 2, 2, 3, 3, 2, 1, 0, 1, 0, 0, 0, 0, 1, 2, 2]);
});

test('refuses anything that is not Part 97', () => {
  assert.throws(() => parsePart97('<html>nope</html>'), /not the eCFR XML/);
  assert.throws(() => parsePart97('<DIV5 N="95" TYPE="PART"></DIV5>'), /not the eCFR XML/);
});

test('refresh: date from titles.json, document from the full endpoint with that date, stored with both dates', async () => {
  const log = freshLog();
  const f = fetchStub();
  const r = await refreshPart97(log, f, NOW, 1);
  assert.deepEqual(r, { ok: true, sections: 5 });
  assert.equal(f.urls[0], 'https://www.ecfr.gov/api/versioner/v1/titles.json');
  assert.equal(f.urls[1], 'https://www.ecfr.gov/api/versioner/v1/full/2026-12-10/title-47.xml?part=97');
  const l = listPart97(log);
  assert.equal(l.asOf, '2026-12-10');
  assert.equal(l.fetchedAt, NOW.toISOString());
  assert.equal(l.error, null);
  assert.deepEqual(l.subparts.map((s) => [s.id, s.sections.length]), [['A', 2], ['C', 1], ['D', 1], ['Appendix', 1]]);
  assert.equal(l.subparts[0]!.sections[1]!.reserved, true);
});

test('a failed fetch keeps the old copy and records the error', async () => {
  const log = freshLog();
  await refreshPart97(log, fetchStub(), NOW, 1);
  const later = new Date('2026-12-21T12:00:00Z');
  assert.equal((await refreshPart97(log, fetchStub({ fail: 'x' }), later)).ok, false);
  assert.equal((await refreshPart97(log, fetchStub({ xml: '<html>maintenance</html>' }), later)).ok, false);
  const l = listPart97(log);
  assert.equal(l.asOf, '2026-12-10');
  assert.equal(l.fetchedAt, NOW.toISOString());
  assert.match(l.error ?? '', /not the eCFR XML/);
  assert.equal(l.subparts.reduce((n, s) => n + s.sections.length, 0), 5);
  // a good fetch clears the error and moves both dates
  await refreshPart97(log, fetchStub({ asOf: '2026-12-17' }), later, 1);
  assert.equal(listPart97(log).error, null);
  assert.equal(listPart97(log).asOf, '2026-12-17');
});

test('a document far smaller than the real part is refused and the old copy stays', async () => {
  const log = freshLog();
  await refreshPart97(log, fetchStub(), NOW, 1);
  const r = await refreshPart97(log, fetchStub({ asOf: '2026-12-17' }), NOW); // the fixture has 5 sections, the default floor 40
  assert.equal(r.ok, false);
  assert.equal(listPart97(log).asOf, '2026-12-10');
});

test('an empty cache lists nothing and says so', () => {
  const l = listPart97(freshLog());
  assert.deepEqual(l, { asOf: null, fetchedAt: null, error: null, source: l.source, subparts: [] });
});

test('one section: blocks, link to eCFR, station note only from the notes file', () => {
  const log = freshLog();
  storePart97(log, parsePart97(XML), '2026-12-10', NOW);
  const s = sectionPart97(log, '97.221')!;
  assert.equal(s.heading, 'Automatically controlled digital station.');
  assert.equal(s.subpart.title, 'Special Operations');
  assert.equal(s.ecfrUrl, 'https://www.ecfr.gov/current/title-47/section-97.221');
  assert.equal(s.note, PART97_NOTES['97.221']);
  assert.match(s.note, /14\.074/);
  assert.equal(s.asOf, '2026-12-10');
  assert.equal(sectionPart97(log, '97.13')!.note, '');
  assert.equal(sectionPart97(log, '97.999'), null);
  assert.equal(sectionPart97(log, 'Appendix 1 to Part 97')!.ecfrUrl, 'https://www.ecfr.gov/current/title-47/part-97');
  const was = PART97_NOTES['97.221']!;
  PART97_NOTES['97.221'] = 'test note';
  try { assert.equal(sectionPart97(log, '97.221')!.note, 'test note'); } finally { PART97_NOTES['97.221'] = was; }
});

test('the notes file covers the agreed sections, in plain UI copy', () => {
  assert.deepEqual(Object.keys(PART97_NOTES).sort(), ['97.101', '97.105', '97.109', '97.119', '97.221', '97.3', '97.301', '97.305', '97.307', '97.313']);
  for (const v of Object.values(PART97_NOTES)) { assert.ok(v.length > 20); assert.doesNotMatch(v, /[\u2014!]/, 'no em dashes or exclamation marks'); }
});

test('search: matches text and section numbers, best first, with a snippet', () => {
  const log = freshLog();
  storePart97(log, parsePart97(XML), '2026-12-10', NOW);
  const r = searchPart97(log, '14.0950');
  assert.deepEqual(r.map((x) => x.num), ['97.221']);
  assert.match(r[0]!.snippet, /14\.0950-14\.0995 MHz/);
  assert.equal(searchPart97(log, '97.221')[0]!.num, '97.221');
  assert.equal(searchPart97(log, 'automatically controlled')[0]!.num, '97.221');
  assert.deepEqual(searchPart97(log, 'zzzz nothing'), []);
  assert.deepEqual(searchPart97(log, ' '), []);
  assert.deepEqual(searchPart97(log, 'a'), []);
});

test('routes answer through the feature', async () => {
  const log = freshLog();
  storePart97(log, parsePart97(XML), '2026-12-10', NOW);
  const call = async (i: number, params: Record<string, string> = {}, search = '') => part97.routes![i]!.handle({ log, params, url: new URL(`http://x/${search}`) } as never) as unknown;
  assert.equal((await call(0) as { asOf: string }).asOf, '2026-12-10');
  assert.equal((await call(1, { num: '97.221' }) as { num: string }).num, '97.221');
  assert.equal((await call(1, { num: 'Appendix%201%20to%20Part%2097' }) as { num: string }).num, 'Appendix 1 to Part 97');
  assert.equal(((await call(1, { num: '1' })) as { status: number }).status, 404);
  assert.equal((await call(2, {}, '?q=hertz') as { results: unknown[] }).results.length, 0);
});
