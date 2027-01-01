// QRZ Logbook sync against a fake QRZ (a fetch stub): upload, duplicates, AUTH, REPLACE after an edit, the
// confirmation pull and its matching, keys kept out of everything, archives, busted calls, awards. Nothing here
// talks to QRZ.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { AddressInfo } from 'node:net';
import { Log } from '../src/db.ts';
import { parseAdif, writeAdif, type AdifRecord } from '../src/adif.ts';
import { parseQrzLogbooks, parseStations, type Config } from '../src/config.ts';
import { parseReply } from '../src/qrzlog/client.ts';
import { qrzFields } from '../src/qrzlog/record.ts';
import { qrzStatus, qrzSync } from '../src/qrzlog/sync.ts';
import { sync } from '../src/sync.ts';
import { awards } from '../src/extras.ts';
import { createApp } from '../src/server.ts';

const KEY_HOME = 'AAAA-1111-BBBB-2222';
const KEY_OLD = 'CCCC-3333-DDDD-4444';

const YAML_TEXT = `callsign: N0CALL
stations:
  - id: home
    grid: DM79wa
    from: 2024-01-01
    dxcc: 291
    state: IL
    upload: true
    tqsl_location: Home
  - id: old
    callsign: N0CALL
    grid: EN51
    to: 2023-12-31
    dxcc: 291
    archive: true
  - id: park
    kind: portable
    grid: EN53
    from: 2025-06-01
    to: 2025-06-02
    dxcc: 291
    upload: true
`;

function setup(keys = `home=${KEY_HOME},old=${KEY_OLD}`) {
  const stations = parseStations(YAML_TEXT);
  const cfg = {
    stations, qrzLogbooks: parseQrzLogbooks(keys),
    lotw: { baseUrl: 'https://lotw.invalid' }, tqsl: { helper: '/bin/false' }, dataDir: '/nonexistent',
  } as unknown as Config;
  const log = new Log(':memory:', stations);
  log.qrzFrom = '2000-01-01'; // these tests use 2025 QSOs
  return { cfg, log };
}

const rec = (o: Record<string, string> = {}): AdifRecord => ({
  CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa', ...o,
});

interface FakeOpts {
  /** keys that answer AUTH to everything */
  auth?: Set<string>;
  /** answer AUTH to INSERT after this many inserts */
  authAfter?: number;
  dupCalls?: Set<string>;
  refuse?: Record<string, string>;
  /** FETCH answer per key */
  confirmed?: Record<string, AdifRecord[]>;
  /** COUNT to claim on FETCH (a cut-off reply) */
  fetchCount?: number;
  /** done while an INSERT is on its way */
  during?: () => void;
  bookCall?: string;
}

function fakeQrz(o: FakeOpts = {}) {
  const calls: { key: string; action: string; option?: string; adif?: AdifRecord; ua?: string }[] = [];
  let next = 5000, inserts = 0;
  const reply = (s: string) => new Response(s, { status: 200 });
  const impl = (async (_url: string | URL, init?: RequestInit) => {
    const form = new URLSearchParams(String(init?.body));
    const key = form.get('KEY') ?? '';
    const action = form.get('ACTION') ?? '';
    const adifText = form.get('ADIF');
    const adif = adifText ? parseAdif(adifText).records[0] : undefined;
    calls.push({ key, action, option: form.get('OPTION') ?? undefined, adif, ua: new Headers(init?.headers).get('User-Agent') ?? undefined });
    if (o.auth?.has(key)) return reply('STATUS=AUTH&RESULT=AUTH&REASON=invalid api key');
    if (action === 'STATUS') return reply(`RESULT=OK&COUNT=12&CONFIRMED=3&DATA=CALLSIGN%3D${o.bookCall ?? 'N0CALL'}%26BOOKID%3D77`);
    if (action === 'INSERT') {
      inserts++; o.during?.();
      if (o.authAfter !== undefined && inserts > o.authAfter) return reply('STATUS=AUTH&RESULT=AUTH');
      const call = adif?.CALL ?? '';
      if (o.dupCalls?.has(call)) return reply('STATUS=FAIL&RESULT=FAIL&REASON=Unable to add QSO to database: duplicate&EXTENDED=');
      if (o.refuse?.[call]) return reply(`RESULT=FAIL&REASON=${o.refuse[call]}&EXTENDED=`);
      if (form.get('OPTION') === 'REPLACE') return reply(`RESULT=REPLACE&LOGID=${next++}`);
      return reply(`RESULT=OK&LOGID=${next++}&COUNT=1`);
    }
    if (action === 'DELETE') return reply(`RESULT=OK&COUNT=1&LOGIDS=${form.get('LOGIDS')}`);
    if (action === 'FETCH') {
      const recs = o.confirmed?.[key] ?? [];
      if (!recs.length) return reply('RESULT=OK&COUNT=0');
      // QRZ HTML-escapes the ADIF inside the reply
      const adifOut = writeAdif(recs).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
      return reply(`RESULT=OK&COUNT=${o.fetchCount ?? recs.length}&ADIF=${adifOut}`);
    }
    return reply('RESULT=FAIL&REASON=unknown action');
  }) as unknown as typeof fetch;
  return { impl, calls, inserts: () => calls.filter((c) => c.action === 'INSERT') };
}

const fast = { delayMs: 0 };

test('QRZ_LOGBOOKS: station=key pairs, keys with dashes, blanks dropped', () => {
  assert.deepEqual(parseQrzLogbooks(' home=AB-CD-12 , old=X=Y,=nokey,bad, '), { home: 'AB-CD-12', old: 'X=Y' });
  assert.deepEqual(parseQrzLogbooks(undefined), {});
});

test('reply parsing: URL-encoded DATA, HTML-escaped ADIF, plain reasons', () => {
  const r = parseReply('RESULT=OK&COUNT=1&ADIF=&lt;CALL:5&gt;K1ZZZ &lt;COMMENT:5&gt;A&amp;B+ &lt;eor&gt;');
  assert.equal(r.result, 'OK');
  assert.equal(r.count, 1);
  assert.equal(r.records[0]!.CALL, 'K1ZZZ');
  assert.equal(r.records[0]!.COMMENT, 'A&B+ ');
  const s = parseReply('RESULT=OK&DATA=CALLSIGN%3DN0CALL%26COUNT%3D4');
  assert.equal(s.raw.CALLSIGN, 'N0CALL');
  const f = parseReply('STATUS=FAIL&REASON=Unable to add QSO to database: duplicate&EXTENDED=');
  assert.equal(f.result, 'FAIL');
  assert.match(f.reason!, /duplicate/);
});

test('insert ok: one QSO per call, log id kept, station call stamped, internal fields stay home', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({ STATION_CALLSIGN: 'N0CALL', APP_W1GIV_NOTE: 'x', APP_LOTW_RXQSO: '2025-03-02', QSL_RCVD: 'Y' }), 'import')!;
  log.addQso(rec({ CALL: 'K2YYY', TIME_ON: '1600' }), 'import');
  const q = fakeQrz();
  const r = await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  assert.equal(r.ok, true);
  const home = r.books.find((b) => b.station === 'home')!;
  assert.equal(home.uploaded, 2);
  assert.equal(q.inserts().length, 2);
  const sent = q.inserts()[0]!;
  assert.equal(sent.key, KEY_HOME);
  assert.equal(sent.adif!.STATION_CALLSIGN, 'N0CALL');
  assert.equal(sent.adif!.CALL, 'K1ZZZ');
  assert.equal(sent.option, undefined);
  for (const k of Object.keys(sent.adif!)) assert.ok(!k.startsWith('APP_') && k !== 'QSL_RCVD', `${k} must not go to QRZ`);
  assert.match(sent.ua!, /^w1giv\//);
  const row = log.qso(a.id)!;
  assert.equal(row.qrz_status, 'uploaded');
  assert.equal(row.qrz_logid, '5000');
  assert.ok(row.qrz_uploaded_at);
  // second run: nothing left to send
  const q2 = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q2.impl });
  assert.equal(q2.inserts().length, 0);
});

test('a duplicate counts as uploaded; a refused QSO records its reason and is retried after an edit', async () => {
  const { cfg, log } = setup();
  const d = log.addQso(rec({ CALL: 'K3DUP' }), 'import')!;
  const bad = log.addQso(rec({ CALL: 'K4BAD', TIME_ON: '1700' }), 'import')!;
  const q = fakeQrz({ dupCalls: new Set(['K3DUP']), refuse: { K4BAD: 'outside date range' } });
  const r = await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  const home = r.books.find((b) => b.station === 'home')!;
  assert.equal(home.duplicates, 1);
  assert.equal(home.errors, 1);
  assert.equal(log.qso(d.id)!.qrz_status, 'uploaded');
  assert.equal(log.qso(bad.id)!.qrz_status, 'error');
  assert.equal(log.qso(bad.id)!.qrz_error, 'outside date range');
  // not tried again as is
  const q2 = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q2.impl });
  assert.equal(q2.inserts().length, 0);
  // an edit (a merge that fills a field) puts it back in the queue
  log.addQso(rec({ CALL: 'K4BAD', TIME_ON: '1700', NAME: 'Pat' }), 'import:other.adi');
  assert.equal(log.qso(bad.id)!.qrz_status, 'new');
  assert.equal(log.qso(bad.id)!.qrz_error, null);
});

test('AUTH stops the book: a bad key sends nothing, AUTH mid-run leaves the rest queued', async () => {
  const { cfg, log } = setup();
  for (let i = 0; i < 4; i++) log.addQso(rec({ CALL: `K${i}AA`, TIME_ON: `1${i}00` }), 'import');
  const q = fakeQrz({ auth: new Set([KEY_HOME]) });
  const r = await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  const home = r.books.find((b) => b.station === 'home')!;
  assert.equal(r.ok, false);
  assert.equal(home.ok, false);
  assert.match(home.error!, /refused the API key/);
  assert.equal(q.inserts().filter((c) => c.key === KEY_HOME).length, 0);
  assert.equal(log.countQsos({ station: 'home', qrzStatus: 'new' }), 4);

  const q2 = fakeQrz({ authAfter: 2 });
  const r2 = await qrzSync(cfg, log, { ...fast, fetchImpl: q2.impl });
  const h2 = r2.books.find((b) => b.station === 'home')!;
  assert.equal(h2.ok, false);
  assert.equal(h2.uploaded, 2);
  assert.equal(q2.inserts().length, 3);
  assert.equal(log.countQsos({ station: 'home', qrzStatus: 'uploaded' }), 2);
  assert.equal(log.countQsos({ station: 'home', qrzStatus: 'new' }), 2);
  assert.equal(log.countQsos({ station: 'home', qrzStatus: 'error' }), 0);
});

test('an edit to an uploaded QSO is sent again with OPTION=REPLACE; LoTW-only merges are not edits', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 'import')!;
  await qrzSync(cfg, log, { ...fast, fetchImpl: fakeQrz().impl });
  assert.equal(log.qso(a.id)!.qrz_logid, '5000');
  // LoTW's copy merges in: only APP_LOTW_* and QSL fields are new, so QRZ's copy is still right
  log.addQso(rec({ APP_LOTW_RXQSO: '2025-03-02 10:00:00', QSL_RCVD: 'Y', QSLRDATE: '20250305' }), 'lotw');
  assert.equal(log.qso(a.id)!.qrz_status, 'uploaded');
  // a real edit: a field QRZ carries
  log.addQso(rec({ GRIDSQUARE: 'FN42pr' }), 'import:other.adi');
  const row = log.qso(a.id)!;
  assert.equal(row.qrz_status, 'new');
  assert.equal(row.qrz_logid, '5000');
  const q = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  const sent = q.inserts();
  assert.equal(sent.length, 1);
  assert.equal(sent[0]!.option, 'REPLACE');
  assert.equal(sent[0]!.adif!.GRIDSQUARE, 'FN42pr');
  assert.equal(log.qso(a.id)!.qrz_status, 'uploaded');
});

test('confirmations: matched by log id, else by call, band, mode group and time; unmatched only counted', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({ CALL: 'K1AAA', TIME_ON: '1500' }), 'import')!;
  const b = log.addQso(rec({ CALL: 'K2BBB', TIME_ON: '1600', MODE: 'FT8' }), 'import')!;
  const c = log.addQso(rec({ CALL: 'K3CCC', TIME_ON: '1700' }), 'import')!;
  const q0 = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q0.impl, now: () => new Date('2025-03-05T12:00:00Z') });
  // the first pull asks for everything confirmed, later ones only what changed since the last good pull
  assert.equal(q0.calls.find((x) => x.action === 'FETCH' && x.key === KEY_HOME)!.option, 'STATUS:CONFIRMED;TYPE:ADIF');
  const idA = log.qso(a.id)!.qrz_logid!;
  const before = log.countQsos();
  const confirmed = {
    [KEY_HOME]: [
      // by log id (the call as QRZ shows it may even differ in case)
      { CALL: 'k1aaa', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20m', MODE: 'CW', APP_QRZLOG_STATUS: 'C', APP_QRZLOG_QSLDATE: '20250310', APP_QRZLOG_LOGID: idA, STATE: 'nd', CNTY: 'ND,Ward' },
      // no known log id: call, band, mode group (FT4 vs FT8, both data) and 10 minutes off
      { CALL: 'K2BBB', QSO_DATE: '20250301', TIME_ON: '1610', BAND: '20M', MODE: 'MFSK', SUBMODE: 'FT4', APP_QRZLOG_STATUS: 'C', APP_QRZLOG_QSLDATE: '20250311', APP_QRZLOG_LOGID: '999001' },
      // 20 minutes off: not the same QSO
      { CALL: 'K3CCC', QSO_DATE: '20250301', TIME_ON: '1720', BAND: '20M', MODE: 'CW', APP_QRZLOG_STATUS: 'C', APP_QRZLOG_QSLDATE: '20250312' },
      // never in the log
      { CALL: 'K9NEW', QSO_DATE: '20250301', TIME_ON: '1800', BAND: '40M', MODE: 'SSB', APP_QRZLOG_STATUS: 'C', APP_QRZLOG_QSLDATE: '20250312' },
    ],
  };
  const q = fakeQrz({ confirmed });
  const r = await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl, now: () => new Date('2025-04-01T12:00:00Z') });
  const home = r.books.find((x) => x.station === 'home')!;
  assert.equal(home.confirmed, 2);
  assert.equal(home.matched, 2);
  assert.equal(home.unmatched, 2);
  assert.equal(log.qso(a.id)!.qrz_status, 'confirmed');
  assert.equal(log.qso(a.id)!.qrz_confirmed_at, '2025-03-10');
  const got = JSON.parse(log.qso(a.id)!.fields) as Record<string, string>;
  assert.deepEqual([got.STATE, got.CNTY], ['ND', 'ND,Ward']);
  assert.equal(log.qso(b.id)!.qrz_status, 'confirmed');
  assert.equal(log.qso(b.id)!.qrz_confirmed_at, '2025-03-11');
  assert.equal(log.qso(c.id)!.qrz_status, 'uploaded');
  assert.equal(log.countQsos(), before, 'a QRZ record the log lacks is never added');
  assert.equal(q.calls.find((x) => x.action === 'FETCH' && x.key === KEY_HOME)!.option, 'MODSINCE:2025-03-05;STATUS:CONFIRMED;TYPE:ADIF');
  const q2 = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q2.impl });
  assert.equal(q2.calls.find((x) => x.action === 'FETCH' && x.key === KEY_HOME)!.option, 'MODSINCE:2025-04-01;STATUS:CONFIRMED;TYPE:ADIF');
  assert.ok(log.events(20).some((e) => e.kind === 'qrz' && /2 QRZ records not in the log/.test(e.summary)));
});

test('a cut-off confirmation pull keeps the watermark, so the next run asks again', async () => {
  const { cfg, log } = setup(`home=${KEY_HOME}`);
  log.addQso(rec(), 'import');
  const confirmed = { [KEY_HOME]: [{ CALL: 'K1ZZZ', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', APP_QRZLOG_STATUS: 'C' }] };
  await qrzSync(cfg, log, { ...fast, fetchImpl: fakeQrz({ confirmed, fetchCount: 5 }).impl });
  assert.equal(log.getState('qrz.home.since2'), undefined);
});

test('archive station uploads its old QSOs; an unlinked station sends nothing', async () => {
  const { cfg, log } = setup();
  const old = log.addQso(rec({ QSO_DATE: '20190601', MY_GRIDSQUARE: 'EN51' }), 'lotw')!;
  assert.equal(old.station, 'old');
  const park = log.addQso(rec({ QSO_DATE: '20250601', MY_GRIDSQUARE: 'EN53', CALL: 'K5PRK' }), 'import')!;
  assert.equal(park.station, 'park');
  const q = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  const sent = q.inserts();
  assert.equal(sent.length, 1);
  assert.equal(sent[0]!.key, KEY_OLD);
  assert.equal(log.qso(old.id)!.qrz_status, 'uploaded');
  assert.equal(log.qso(park.id)!.qrz_status, 'new');
  const s = qrzStatus(cfg, log);
  const p = s.stations.find((x) => x.station === 'park')!;
  assert.equal(p.linked, false);
  assert.equal(p.keyHint, null);
});

test('busted calls are skipped, never sent', async () => {
  const { cfg, log } = setup();
  const bad = log.addQso(rec({ CALL: 'K1ZZX' }), 'contest')!;
  const good = log.addQso(rec({ CALL: 'K1ZZZ', TIME_ON: '1501' }), 'contest')!;
  log.markBusted(bad.id, good.id);
  assert.equal(log.qso(bad.id)!.qrz_status, 'skip');
  const q = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  assert.deepEqual(q.inserts().map((c) => c.adif!.CALL), ['K1ZZZ']);
  assert.equal(log.qso(bad.id)!.qrz_status, 'skip');
  // an uploaded QSO later found busted is skipped too
  log.markBusted(good.id, bad.id);
  assert.equal(log.qso(good.id)!.qrz_status, 'skip');
});

test('a run sends at most its cap; the rest go next run', async () => {
  const { cfg, log } = setup(`home=${KEY_HOME}`);
  for (let i = 0; i < 5; i++) log.addQso(rec({ CALL: `K${i}CAP`, TIME_ON: `1${i}00` }), 'import');
  const q = fakeQrz();
  const r = await qrzSync(cfg, log, { ...fast, cap: 3, fetchImpl: q.impl });
  assert.equal(q.inserts().length, 3);
  assert.equal(r.books[0]!.left, 2);
  await qrzSync(cfg, log, { ...fast, cap: 3, fetchImpl: q.impl });
  assert.equal(q.inserts().length, 5);
});

test('keys never appear in events, state, the QRZ status or any API reply', async () => {
  const { cfg, log } = setup();
  log.addQso(rec(), 'import');
  log.addQso(rec({ QSO_DATE: '20190601', MY_GRIDSQUARE: 'EN51' }), 'lotw');
  // the old book's key is refused, and the reason even quotes it back
  const q = fakeQrz({ auth: new Set([KEY_OLD]) });
  const inner = q.impl;
  const echo = (async (u: string | URL, init?: RequestInit) => {
    const key = new URLSearchParams(String(init?.body)).get('KEY');
    if (key === KEY_OLD) return new Response(`RESULT=AUTH&REASON=invalid api key ${KEY_OLD}`);
    return inner(u, init);
  }) as unknown as typeof fetch;
  await qrzSync(cfg, log, { ...fast, fetchImpl: echo });
  const everything = JSON.stringify([log.events(100), log.db.prepare('SELECT * FROM state').all(), log.db.prepare('SELECT * FROM qsos').all(), qrzStatus(cfg, log)]);
  for (const k of [KEY_HOME, KEY_OLD]) assert.ok(!everything.includes(k), 'a key leaked into stored or served data');
  const s = qrzStatus(cfg, log);
  assert.equal(s.stations.find((x) => x.station === 'home')!.keyHint, '…2222');
  assert.equal(s.stations.find((x) => x.station === 'old')!.lastError?.includes('refused'), true);

  const server = createApp(cfg, log);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  try {
    for (const p of ['/api/qrz', '/api/qsos', '/api/status', '/api/stations', `/api/qsos/1`]) {
      const res = await fetch(base + p);
      const text = await res.text();
      for (const k of [KEY_HOME, KEY_OLD]) assert.ok(!text.includes(k), `${p} leaked a key`);
    }
    const one = await (await fetch(`${base}/api/qsos/1`)).json() as { qrz: { status: string; linked: boolean; logid: string } };
    assert.equal(one.qrz.status, 'uploaded');
    assert.equal(one.qrz.linked, true);
    // writes need the header like every other change
    assert.equal((await fetch(`${base}/api/qrz/sync`, { method: 'POST' })).status, 403);
    // ?qrz= filters, and only rows on linked stations
    const list = await (await fetch(`${base}/api/qsos?qrz=uploaded`)).json() as unknown[];
    assert.equal(list.length, 1);
  } finally {
    server.close();
  }
});

test('the nightly sync runs QRZ after LoTW even when LoTW fails, and LoTW-only syncs leave QRZ alone', async () => {
  const { cfg, log } = setup(`home=${KEY_HOME}`);
  log.addQso(rec(), 'import');
  const q = fakeQrz();
  // no LoTW login: the LoTW part throws
  await assert.rejects(sync(cfg, log, { qrz: true, fetchImpl: q.impl }), /LOTW_USERNAME/);
  assert.equal(q.inserts().length, 1);
  log.addQso(rec({ CALL: 'K7NXT', TIME_ON: '1900' }), 'import');
  await assert.rejects(sync(cfg, log, { fetchImpl: q.impl }), /LOTW_USERNAME/);
  assert.equal(q.inserts().length, 1);
});

test('awards never count a QRZ confirmation', async () => {
  const { cfg, log } = setup(`home=${KEY_HOME}`);
  log.addQso(rec({ CALL: 'JA1ZZZ', DXCC: '339', COUNTRY: 'Japan' }), 'import');
  const confirmed = { [KEY_HOME]: [{ CALL: 'JA1ZZZ', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', APP_QRZLOG_STATUS: 'C', APP_QRZLOG_QSLDATE: '20250310' }] };
  await qrzSync(cfg, log, { ...fast, fetchImpl: fakeQrz({ confirmed }).impl });
  assert.equal(log.countQsos({ qrzStatus: 'confirmed' }), 1);
  const a = awards(log, 'home');
  assert.equal(a.dxcc.worked, 1);
  assert.equal(a.dxcc.confirmed, 0);
  assert.equal(a.totals.confirmed, 0);
});

test('the QRZ record: standard fields only, the station call, band from the row', () => {
  const f = qrzFields({ fields: JSON.stringify({ CALL: 'K1ZZZ', FREQ: '14.025', MODE: 'CW', APP_W1GIV_BUSTED: 'N', EQSL_QSL_RCVD: 'Y', STATION_CALLSIGN: 'N0CALL/M' }), defaults: JSON.stringify({ MY_GRIDSQUARE: 'DM79wa' }), band: '20M', mode: 'CW', call: 'K1ZZZ' }, 'n0call');
  assert.deepEqual(f, { BAND: '20M', CALL: 'K1ZZZ', FREQ: '14.025', MODE: 'CW', MY_GRIDSQUARE: 'DM79wa', STATION_CALLSIGN: 'N0CALL' });
});

test('a deleted QSO, or one moved to another station, comes off its old QRZ book', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec({}), 'import')!;
  const b = log.addQso(rec({ CALL: 'K2YYY', TIME_ON: '1600' }), 'import')!;
  await qrzSync(cfg, log, { ...fast, fetchImpl: fakeQrz().impl });
  const idA = log.qso(a.id)!.qrz_logid, idB = log.qso(b.id)!.qrz_logid;
  log.db.prepare('DELETE FROM qsos WHERE id = ?').run(a.id);
  log.db.prepare("UPDATE qsos SET station = 'old' WHERE id = ?").run(b.id);
  const moved = log.qso(b.id)!;
  assert.deepEqual([moved.qrz_status, moved.qrz_logid], ['new', null], 'goes up again to its new book');
  const q = fakeQrz();
  const r = await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  const dels = q.calls.filter((c) => c.action === 'DELETE');
  assert.equal(dels.length, 2);
  assert.ok(dels.every((d) => d.key === KEY_HOME), 'deleted from the home book');
  assert.equal(r.books.find((x) => x.station === 'home')!.deleted, 2);
  assert.equal(q.inserts().filter((c) => c.key === KEY_OLD).length, 1, 'inserted into the old book');
  assert.equal((log.db.prepare('SELECT COUNT(*) n FROM qrz_deletes').get() as { n: number }).n, 0);
  assert.ok(idA && idB);
  assert.ok(log.events(10).some((e) => /QRZ home: .*2 deleted/.test(e.summary)), 'the event says how many came off');
});

test("records carry the book's own call (a /M profile with a book made for the base call)", async () => {
  const { cfg, log } = setup();
  cfg.stations.find((s) => s.id === 'home')!.callsign = 'N0CALL/M';
  log.addQso(rec({ STATION_CALLSIGN: 'N0CALL/M' }), 'import');
  const q = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  const sent = q.inserts().filter((c) => c.key === KEY_HOME);
  assert.equal(sent.length, 1);
  assert.equal(sent[0]!.adif!.STATION_CALLSIGN, 'N0CALL', 'STATUS said the book is N0CALL');
});

test('QSOs dated before qrzFrom never go to QRZ; from that day on they do', async () => {
  const { cfg, log } = setup();
  log.qrzFrom = '2025-03-02';
  const old = log.addQso(rec({}), 'import')!; // 2025-03-01
  const fresh = log.addQso(rec({ CALL: 'K2YYY', QSO_DATE: '20250302' }), 'import')!;
  assert.equal(log.qso(old.id)!.qrz_status, 'skip');
  assert.equal(log.qso(fresh.id)!.qrz_status, 'new');
  const q = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  assert.deepEqual(q.inserts().map((c) => c.adif!.CALL), ['K2YYY']);
  assert.equal(log.qso(old.id)!.qrz_status, 'skip');
});

test('a QSO deleted while its insert is on the way comes off QRZ again', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 't')!;
  const q = fakeQrz({ during: () => { log.deleteQso(a.id); } });
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  assert.equal(log.qso(a.id), undefined);
  const q2 = fakeQrz();
  await qrzSync(cfg, log, { ...fast, fetchImpl: q2.impl });
  assert.equal(q2.calls.filter((c) => c.action === 'DELETE').length, 1);
});

test('a QSO QRZ only ever called a duplicate, then edited: replaced, or an error, never quietly "uploaded"', async () => {
  const { cfg, log } = setup();
  const a = log.addQso(rec(), 't')!;
  await qrzSync(cfg, log, { ...fast, fetchImpl: fakeQrz({ dupCalls: new Set(['K1ZZZ']) }).impl });
  assert.equal(log.qso(a.id)!.qrz_status, 'uploaded');
  log.editQso(a.id, { notes: 'changed' });
  const q = fakeQrz({ dupCalls: new Set(['K1ZZZ']) });
  await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  assert.equal(q.inserts()[0]!.option, 'REPLACE');
  assert.equal(log.qso(a.id)!.qrz_status, 'error');
});

test('a portable profile on the base call\'s book sends each QSO once', async () => {
  const { cfg, log } = setup();
  cfg.stations.find((s) => s.id === 'home')!.callsign = 'N0CALL/P';
  log.addQso(rec({ STATION_CALLSIGN: 'N0CALL/P' }), 't');
  const q = fakeQrz();
  for (let i = 0; i < 3; i++) await qrzSync(cfg, log, { ...fast, fetchImpl: q.impl });
  assert.equal(q.inserts().length, 1);
});
