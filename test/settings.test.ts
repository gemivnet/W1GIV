// Settings made in the web app: secrets sealed at rest, the environment always wins, bad values refused whole.
import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync as realMkdtemp, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { applyChanges, applyStoredSettings, SettingError, SettingsStore } from '../src/settings.ts';

// Every folder this file makes is removed when the file's tests end.
const madeDirs: string[] = [];
const mkdtempSync = (prefix: string): string => {
  const d = realMkdtemp(prefix);
  madeDirs.push(d);
  return d;
};
after(() => {
  for (const d of madeDirs) rmSync(d, { recursive: true, force: true });
});

const fresh = () => mkdtempSync(join(tmpdir(), 'w1giv-settings-'));

test('a secret is stored sealed, read back, and shown only by its last four characters', () => {
  const dir = fresh();
  const s = new SettingsStore(dir, {});
  assert.deepEqual(s.set({ LOTW_USERNAME: 'N0CALL', LOTW_PASSWORD: 'hunter2-secret' }), ['LOTW_USERNAME', 'LOTW_PASSWORD']);
  const raw = readFileSync(join(dir, 'settings.json'), 'utf8');
  assert.ok(!raw.includes('hunter2'), 'the password is not in the file in clear');
  assert.ok(raw.includes('N0CALL'), 'a plain setting is');
  assert.equal(statSync(join(dir, 'settings.json')).mode & 0o777, 0o600);
  assert.equal(statSync(join(dir, 'secret.key')).mode & 0o777, 0o600);
  assert.equal(new SettingsStore(dir, {}).all().LOTW_PASSWORD, 'hunter2-secret');
  const d = s.describe({}).find((x) => x.key === 'LOTW_PASSWORD')!;
  assert.equal(d.value, undefined);
  assert.equal(d.hint, '…cret');
  assert.equal(d.source, 'app');
});

test('the environment wins: its keys are not changed from the page and are not overwritten at start', () => {
  const dir = fresh();
  new SettingsStore(dir, {}).set({ LOTW_USERNAME: 'K1ABC' });
  const env: NodeJS.ProcessEnv = { LOTW_USERNAME: 'N0CALL' };
  const s = new SettingsStore(dir, env);
  assert.throws(() => s.set({ LOTW_USERNAME: 'W9XYZ' }), SettingError);
  applyStoredSettings(s, env);
  assert.equal(env.LOTW_USERNAME, 'N0CALL');
  assert.equal(s.describe(env).find((x) => x.key === 'LOTW_USERNAME')!.source, 'environment');
});

test('stored settings fill the environment, and a change on the page follows into it', () => {
  const dir = fresh();
  new SettingsStore(dir, {}).set({ SYNC_AT: '04:15', CLUBLOG_TOKEN: 'cl_abcdef' });
  const env: NodeJS.ProcessEnv = {};
  const s = new SettingsStore(dir, env);
  applyStoredSettings(s, env);
  assert.equal(env.SYNC_AT, '04:15');
  assert.equal(env.CLUBLOG_TOKEN, 'cl_abcdef');
  applyChanges(s, s.set({ CLUBLOG_TOKEN: '' }), env);
  assert.equal(env.CLUBLOG_TOKEN, undefined, 'cleared');
});

test('one bad value refuses the whole change; unknown keys are refused', () => {
  const dir = fresh();
  const s = new SettingsStore(dir, {});
  assert.throws(() => s.set({ SYNC_AT: '03:30', TZ: 'Mars/Olympus' }), /time zone/);
  assert.equal(s.all().SYNC_AT, undefined, 'nothing written');
  assert.throws(() => s.set({ PATH: '/tmp' }), /not a setting/);
  assert.throws(() => s.set({ SYNC_AT: '25:00' }), /HH:MM/);
  assert.throws(() => s.set({ KUMA_PUSH_URL: 'file:///etc/passwd' }), /http/);
  assert.throws(() => s.set({ LOTW_PASSWORD: 'a\nb' }), /one line/);
  assert.throws(() => s.set({ QRZ_LOGBOOKS: 'home' }), /station=KEY/);
});

test('secrets read as unreadable, not wrong, when the key file is lost', () => {
  const dir = fresh();
  new SettingsStore(dir, {}).set({ QRZ_PASSWORD: 'swordfish' });
  rmSync(join(dir, 'secret.key'));
  const s = new SettingsStore(dir, {});
  assert.equal(s.all().QRZ_PASSWORD, undefined);
  assert.equal(s.describe({}).find((x) => x.key === 'QRZ_PASSWORD')!.source, 'unreadable');
});

test('a stored TZ is only one the Rust server starts with (the same forms as tz_supported)', () => {
  const dir = fresh();
  const s = new SettingsStore(dir, {});
  for (const ok of ['America/Denver', 'america/denver', ':America/Denver', 'UTC', 'utc', 'US/Mountain', 'EST5EDT', 'MST7MDT', 'Etc/GMT+5', 'Asia/Kolkata', 'asia/calcutta', 'EUROPE/LONDON']) {
    assert.doesNotThrow(() => s.set({ TZ: ok }), ok);
  }
  for (const bad of ['est5edt', 'mst7mdt', '+05:00', 'UTC+5', 'GMT+5', 'EST5', 'garbage', 'Mars/Olympus', ':america/denver', '::America/Denver', 'Europe/\u212Aiev']) {
    assert.throws(() => s.set({ TZ: bad }), /is not one W1GIV can use: set an IANA zone name such as America\/Denver/, bad);
  }
  assert.doesNotThrow(() => s.set({ TZ: '' }), 'an empty value clears it');
});

test('a secret under 8 characters gets no last-four hint', () => {
  const s = new SettingsStore(fresh(), {});
  s.set({ LOTW_PASSWORD: 'abc1234', P12_PASSWORD: 'abcd1234' });
  const hint = (k: string) => s.describe({}).find((x) => x.key === k)!;
  assert.equal(hint('LOTW_PASSWORD').hint, undefined);
  assert.equal(hint('LOTW_PASSWORD').source, 'app');
  assert.equal(hint('P12_PASSWORD').hint, '…1234');
});
