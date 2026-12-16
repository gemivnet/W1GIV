// PSK Reporter upload: bytes against the examples on pskreporter.info/pskdev.html, dedupe and template timing.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { PskUploader, datagram, rxRecord, rxTemplate, txRecords, txTemplate, type Spot } from '../src/features/pskupload.js';

const hex = (s: string) => Buffer.from(s.replace(/\s+/g, ''), 'hex');

test('psk upload: receiver template and record match the spec examples', () => {
  assert.deepEqual(rxTemplate(false), hex('00 03 00 24 99 92 00 03 00 01 80 02 FF FF 00 00 76 8F 80 04 FF FF 00 00 76 8F 80 08 FF FF 00 00 76 8F 00 00'));
  assert.deepEqual(rxTemplate(true), hex('00 03 00 2C 99 92 00 04 00 01 80 02 FF FF 00 00 76 8F 80 04 FF FF 00 00 76 8F 80 08 FF FF 00 00 76 8F 80 09 FF FF 00 00 76 8F 00 00'));
  assert.deepEqual(rxRecord({ call: 'N1DQ', grid: 'FN42hn', software: 'Homebrew v5.6' }),
    hex('99 92 00 20 04 4E 31 44 51 06 46 4E 34 32 68 6E 0D 48 6F 6D 65 62 72 65 77 20 76 35 2E 36 00 00'));
});

test('psk upload: sender template and records are well formed and padded to 4 bytes', () => {
  const t = txTemplate();
  assert.equal(t.readUInt16BE(0), 2);
  assert.equal(t.readUInt16BE(2), t.length);
  assert.equal(t.readUInt16BE(4), 0x9993);
  assert.equal(t.readUInt16BE(6), 7);
  const spot: Spot = { call: 'K0AAA', grid: 'EM12', hz: 14_075_500, snr: -12, mode: 'FT8', at: 1_765_000_000_000, band: '20m' };
  const r = txRecords([spot]);
  assert.equal(r.readUInt16BE(0), 0x9993);
  assert.equal(r.readUInt16BE(2), r.length);
  assert.equal(r.length % 4, 0);
  // call, then frequency, sNR, mode, source 1, locator, time
  let o = 4;
  assert.equal(r[o], 5); assert.equal(r.subarray(o + 1, o + 6).toString(), 'K0AAA'); o += 6;
  assert.equal(r.readUInt32BE(o), 14_075_500); o += 4;
  assert.equal(r.readInt8(o), -12); o += 1;
  assert.equal(r[o], 3); assert.equal(r.subarray(o + 1, o + 4).toString(), 'FT8'); o += 4;
  assert.equal(r[o], 1); o += 1;
  assert.equal(r[o], 4); assert.equal(r.subarray(o + 1, o + 5).toString(), 'EM12'); o += 5;
  assert.equal(r.readUInt32BE(o), 1_765_000_000);
});

test('psk upload: datagram header carries total length, time, report sequence and domain', () => {
  const rx = { call: 'N0ZZZ', grid: 'EM12ab', software: 'test' };
  const spots: Spot[] = [{ call: 'K0AAA', grid: null, hz: 7_075_000, snr: 3, mode: 'FT8', at: 1_765_000_000_000, band: '40m' }];
  const d = datagram({ now: 1_765_000_123_000, seq: 7, domain: 42, templates: true, rx, spots });
  assert.equal(d.readUInt16BE(0), 10);
  assert.equal(d.readUInt16BE(2), d.length);
  assert.equal(d.readUInt32BE(4), 1_765_000_123);
  assert.equal(d.readUInt32BE(8), 7);
  assert.equal(d.readUInt32BE(12), 42);
  const without = datagram({ now: 1_765_000_123_000, seq: 7, domain: 42, templates: false, rx, spots });
  assert.equal(d.length - without.length, rxTemplate(false).length + txTemplate().length);
});

test('psk upload: a call once per 5 minutes, again on a band after an hour or when its grid first arrives', async () => {
  let t = 1_765_000_000_000;
  const sent: Buffer[] = [];
  const u = new PskUploader(async (b) => { sent.push(b); }, () => ({ call: 'N0ZZZ', grid: 'EM12ab', software: 'test' }), () => t);
  const s = (call: string, band = '20m', grid: string | null = null): Spot => ({ call, grid, hz: 14_075_000, snr: 0, mode: 'FT8', at: t, band });
  assert.equal(u.add(s('K0AAA')), true);
  assert.equal(u.add(s('k0aaa')), false, 'same call, same minute');
  assert.equal(u.add(s('<K0AAA>')), false, 'hashed calls are never reported');
  assert.equal(u.add(s('CQ')), false);
  t += 6 * 60_000;
  assert.equal(u.add(s('K0AAA')), false, 'same band, within the hour, nothing new');
  assert.equal(u.add(s('K0AAA', '20m', 'EM12')), true, 'its grid is known now');
  t += 6 * 60_000;
  assert.equal(u.add(s('K0AAA', '40m')), true, 'another band');
  t += 61 * 60_000;
  assert.equal(u.add(s('K0AAA')), true, 'an hour later');
  assert.equal(await u.flush(), 4);
  assert.equal(u.queue.length, 0);
  assert.equal(u.seq, 4);
});

test('psk upload: templates in the first three datagrams, then hourly; a failed send keeps the spots', async () => {
  let t = 1_765_000_000_000, fail = false;
  const sizes: number[] = [];
  const u = new PskUploader(async (b) => { if (fail) throw new Error('no route'); sizes.push(b.length); }, () => ({ call: 'N0ZZZ', grid: 'EM12ab', software: 'test' }), () => t);
  const spot = (i: number): Spot => ({ call: `K${i}AAA`, grid: null, hz: 14_075_000, snr: 0, mode: 'FT8', at: t, band: '20m' });
  for (let i = 0; i < 5; i++) { u.add(spot(i)); await u.flush(); t += 5 * 60_000; }
  assert.equal(sizes[0], sizes[2]);
  assert.ok(sizes[3]! < sizes[2]!, 'the fourth leaves the templates out');
  t += 60 * 60_000;
  u.add(spot(8)); await u.flush();
  assert.equal(sizes.at(-1), sizes[0], 'an hour on, templates again');
  fail = true;
  u.add(spot(9));
  assert.equal(await u.flush(), 0);
  assert.equal(u.queue.length, 1);
  assert.equal(u.status().lastError, 'no route');
});

test('psk upload: nothing is sent without a receiver (WSJT-X not heard yet)', async () => {
  let n = 0;
  const u = new PskUploader(async () => { n++; }, () => null);
  u.add({ call: 'K0AAA', grid: null, hz: 14_075_000, snr: 0, mode: 'FT8', at: Date.now(), band: '20m' });
  assert.equal(await u.flush(), 0);
  assert.equal(n, 0);
  assert.equal(u.queue.length, 1);
});

test('psk upload: off on a new log, kept on for a log that already had QSOs (it uploaded by default before)', async () => {
  const { Log } = await import('../src/db.ts');
  const { settleDefault, pskUploadOn } = await import('../src/features/pskupload.ts');
  const fresh = new Log(':memory:');
  settleDefault(fresh);
  assert.equal(pskUploadOn(fresh), false);
  const old = new Log(':memory:');
  old.db.exec("INSERT INTO qsos (station, call, band, mode, mode_group, ts, source, fields, created_at, updated_at) VALUES ('home', 'K1ABC', '20M', 'FT8', 'DATA', '2026-12-01T12:00:00Z', 'test', '{}', '2026-12-01', '2026-12-01')");
  settleDefault(old);
  assert.equal(pskUploadOn(old), true);
  old.setState('psk.upload', 'off'); settleDefault(old);
  assert.equal(pskUploadOn(old), false, 'a choice made stays');
});
