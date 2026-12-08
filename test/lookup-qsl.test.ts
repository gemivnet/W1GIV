// QRZ QSL fields in the lookup: flags, manager, attention line, contact details, mailing address, cache re-mapping.
// Invented calls and addresses only.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { lookupCall, mailingAddress, parseQrz, qrzFields, qrzFlag } from '../src/features/lookup.ts';
import { applySchemas } from '../src/features/index.ts';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';

const stations = parseStations(readFileSync(new URL('./fixtures/stations.yaml', import.meta.url), 'utf8'));
const freshLog = () => { const l = new Log(':memory:', stations); applySchemas(l); return l; };

const LOGIN = `<?xml version="1.0" ?><QRZDatabase version="1.34" xmlns="http://xmldata.qrz.com"><Session><Key>k3y</Key><Count>1</Count></Session></QRZDatabase>`;
/** A full v1.34 Callsign record, as QRZ sends it (eqsl/mqsl as Y like the spec sample). */
const RECORD = (call = 'DL0QSL', extra = '') => `<?xml version="1.0" ?><QRZDatabase version="1.34" xmlns="http://xmldata.qrz.com">
<Callsign><call>${call}</call><aliases>DL0ALT, DA0ALT</aliases><dxcc>230</dxcc><fname>Kim</fname><name>Beispiel</name><nickname>Kimmy</nickname>
<name_fmt>Kim "Kimmy" Beispiel</name_fmt><attn>c/o Example Radio Club</attn><addr1>Musterweg 1</addr1><addr2>Musterstadt</addr2>
<zip>00000</zip><country>Germany</country><ccode>230</ccode><lat>50.1</lat><lon>8.6</lon><grid>JO40bc</grid><land>Germany</land>
<efdate>2010-01-01</efdate><expdate>0000-00-00</expdate><class>A</class><qslmgr>DL9MGR</qslmgr><email>kim@example.invalid</email>
<url>https://example.invalid/dl0qsl</url><u_views>12</u_views><image>https://cdn.example.invalid/dl0qsl.jpg</image><moddate>2026-01-01 00:00:00</moddate>
<eqsl>Y</eqsl><mqsl>Y</mqsl><lotw>1</lotw><iota>EU-042</iota><cqzone>14</cqzone><ituzone>28</ituzone><geoloc>user</geoloc>
<TimeZone>Europe/Central</TimeZone><GMTOffset>1</GMTOffset><user>DL0QSL</user>${extra}</Callsign>
<Session><Key>k3y</Key><Count>2</Count></Session></QRZDatabase>`;

/** A fake QRZ server: login gives a key, every lookup answers with `reply(call)`. Counts lookups. */
function fakeQrz(reply: (call: string) => string) {
  const seen: string[] = [];
  const f = (async (u: string) => {
    const url = new URL(u);
    if (!url.hostname.endsWith('qrz.com')) throw new Error(`unexpected fetch ${u}`);
    if (url.searchParams.has('username')) return new Response(LOGIN);
    seen.push(url.searchParams.get('callsign')!);
    return new Response(reply(url.searchParams.get('callsign')!));
  }) as typeof fetch;
  return { f, seen };
}

test('QRZ flags: 1 and Y are yes, 0 and N are no, blank is unknown', () => {
  assert.deepEqual(['1', 'Y', 'y', '0', 'N', '', ' ', undefined, '?'].map(qrzFlag), [true, true, true, false, false, undefined, undefined, undefined, undefined]);
});

test('QRZ record: QSL flags, manager, attn, contact, photo, aliases, IOTA and time offset', () => {
  const f = qrzFields(parseQrz(RECORD()).callsign!).fields;
  assert.equal(f.name, 'Kim "Kimmy" Beispiel');
  assert.deepEqual([f.qslLotw, f.qslEqsl, f.qslPaper, f.qslVia, f.attn], [true, true, true, 'DL9MGR', 'c/o Example Radio Club']);
  assert.deepEqual([f.email, f.web, f.photo], ['kim@example.invalid', 'https://example.invalid/dl0qsl', 'https://cdn.example.invalid/dl0qsl.jpg']);
  assert.deepEqual(f.aliases, ['DL0ALT', 'DA0ALT']);
  assert.deepEqual([f.iota, f.timeZone, f.utcOffset], ['EU-042', 'Europe/Central', 1]);

  const none = qrzFields({ call: 'DL0NO', qslmgr: 'NONE', mqsl: '0', eqsl: 'N', lotw: '', url: 'javascript:alert(1)', image: '', GMTOffset: '' }).fields;
  assert.equal(none.qslVia, undefined, 'NONE is no manager');
  assert.deepEqual([none.qslPaper, none.qslEqsl, none.qslLotw], [false, false, undefined]);
  assert.equal(none.web, undefined, 'only http(s) links');
  assert.equal(none.photo, undefined);
  assert.equal(none.utcOffset, undefined, 'blank offset is unknown, not 0');
  assert.equal(qrzFields({ call: 'VU2ZZ', GMTOffset: '5.5' }).fields.utcOffset, 5.5);
});

test('lookup: QSL summary, QRZ link, envelope address with attn on top, each from QRZ', async () => {
  const log = freshLog();
  const { f } = fakeQrz((c) => RECORD(c));
  const r = await lookupCall(log, 'DL0QSL/P', { fetch: f, licensesDir: '', callook: false, qrz: { user: 'n0call', pass: 'x' } });
  assert.equal(r.qrzUrl, 'https://www.qrz.com/db/DL0QSL', 'the home call behind a portable one');
  assert.deepEqual(r.qsl, { lotw: true, eqsl: true, paper: true, manager: 'DL9MGR', attn: 'c/o Example Radio Club' });
  for (const k of ['qslLotw', 'qslEqsl', 'qslPaper', 'qslVia', 'attn', 'email', 'web', 'photo', 'aliases', 'iota', 'utcOffset'] as const) assert.equal(r.from[k], 'qrz', k);
  assert.deepEqual(r.address, { from: 'qrz', lines: ['c/o Example Radio Club', 'Kim "Kimmy" Beispiel', 'Musterweg 1', 'Musterstadt, 00000', 'Germany'] });
});

test('lookup: no QRZ means no QSL flags, an empty summary and the address from the license data', async () => {
  const r = mailingAddress({
    qrz: { fields: { name: 'Q Name', city: 'Only City' } },
    fcc: { fields: { name: 'Pat Doe', street: '1 Elm St', city: 'Exampleville', state: 'IL', zip: '00001' } },
    cty: { fields: { country: 'United States' } },
  });
  assert.deepEqual(r, { from: 'fcc', lines: ['Pat Doe', '1 Elm St', 'Exampleville, IL 00001'] }, 'one provider, not a mix; no country line for the US');
  const log = freshLog();
  const l = await lookupCall(log, 'G0ZZZ', { licensesDir: '', callook: false, qrz: null });
  assert.deepEqual(l.qsl, {});
  assert.equal(l.address, undefined);
  assert.equal(l.qrzUrl, 'https://www.qrz.com/db/G0ZZZ');
});

test('lookup cache: QRZ answers keep the raw record, so old cache rows get the new fields without a refetch', async () => {
  const log = freshLog();
  const { f, seen } = fakeQrz((c) => RECORD(c));
  const o = { fetch: f, licensesDir: '', callook: false, qrz: { user: 'n0call', pass: 'x' }, now: new Date('2026-12-01T00:00:00Z') };
  await lookupCall(log, 'DL0QSL', o);
  assert.equal(seen.length, 1);
  const again = await lookupCall(log, 'DL0QSL', { ...o, now: new Date('2026-12-05T00:00:00Z') });
  assert.equal(seen.length, 1, 'cached');
  assert.equal(again.qsl.manager, 'DL9MGR');
  assert.ok(again.sources[0]!.cachedAt);

  // A row cached before this change: mapped fields only, no raw record. It is fetched again, once.
  log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES ('DL0OLD', 'qrz', ?, 1, ?)")
    .run('2026-12-01T00:00:00.000Z', JSON.stringify({ fields: { name: 'Old Shape', grid: 'JO40aa' } }));
  const old = await lookupCall(log, 'DL0OLD', o);
  assert.deepEqual(seen, ['DL0QSL', 'DL0OLD']);
  assert.equal(old.qsl.lotw, true);
  await lookupCall(log, 'DL0OLD', o);
  assert.equal(seen.length, 2, 'the refetched row is cached with its raw record');

  // The provider down: the old-shape row still answers.
  log.db.prepare("INSERT INTO lookup_cache (call, source, at, found, data) VALUES ('DL0OLE', 'qrz', ?, 1, ?)")
    .run('2026-12-01T00:00:00.000Z', JSON.stringify({ fields: { name: 'Old Shape' } }));
  const down = (async () => { throw new Error('network down'); }) as typeof fetch;
  const d = await lookupCall(log, 'DL0OLE', { ...o, fetch: down, qrz: { user: 'other', pass: 'y' } });
  assert.equal(d.name, 'Old Shape');
  assert.match(d.sources[0]!.detail!, /refresh failed/);
});

test('qslmgr: only a callsign is a manager; requests in words stay a note', async () => {
  const { parseQslmgr } = await import('../src/features/lookup.ts');
  assert.deepEqual(parseQslmgr('K9MGR'), { manager: 'K9MGR' });
  assert.deepEqual(parseQslmgr('QSL via EA5XX'), { manager: 'EA5XX' });
  assert.deepEqual(parseQslmgr('via M0OXO OQRS'), { manager: 'M0OXO' });
  assert.deepEqual(parseQslmgr('VIA BUREAU'), { note: 'VIA BUREAU' });
  assert.deepEqual(parseQslmgr('eQSL'), { note: 'eQSL' });
  assert.deepEqual(parseQslmgr('via QRZ'), { note: 'via QRZ' });
  assert.deepEqual(parseQslmgr('US STATIONS PLEASE QSL VIA LOTW OR DIRECT WITH SASE.'), { note: 'US STATIONS PLEASE QSL VIA LOTW OR DIRECT WITH SASE.' });
  assert.deepEqual(parseQslmgr('N0CALL', 'N0CALL'), { note: 'N0CALL' }, 'never its own manager');
  assert.deepEqual(parseQslmgr('NONE'), {});
  const long = parseQslmgr('Direct to K1ABC only, no bureau, include return postage please');
  assert.equal(long.manager, 'K1ABC');
  assert.match(long.note!, /no bureau/);
});
