// Pairing a station computer, what it is told, and the update it is offered.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { applySchemas } from '../src/features/index.ts';
import { helperRefused, HELPER_PATHS, agentOf, agentsJson, autoConfig, configProblem, hello, newPairCode, pair, PairError, updateFor } from '../src/features/station.ts';

const mk = () => { const l = new Log(':memory:', []); applySchemas(l); return l; };

test('a pairing code works once and gives a token that identifies the computer', () => {
  const log = mk();
  const { code } = newPairCode(log);
  assert.match(code, /^[A-Z2-9]{4}-[A-Z2-9]{4}$/);
  const p = pair(log, { code: code.toLowerCase(), name: 'Shack PC', platform: 'win32', host: 'SHACK', version: '1.0.0' });
  assert.ok(p.token.length >= 40);
  assert.equal(p.name, 'Shack PC', 'the name goes back, so the station app can say what it was paired as');
  assert.throws(() => pair(log, { code }), PairError, 'used up');
  assert.equal(agentOf(log, `Bearer ${p.token}`)!.id, p.id);
  assert.equal(agentOf(log, `Bearer ${p.token}x`), null);
  assert.equal(agentOf(log, undefined), null);
  const stored = log.db.prepare('SELECT token_hash FROM station_agents').get() as { token_hash: string };
  assert.notEqual(stored.token_hash, p.token, 'only a hash is kept');
});

test('an expired code is refused', () => {
  const log = mk();
  const { code } = newPairCode(log);
  log.db.prepare("UPDATE station_pair_codes SET expires_at = '2000-01-01T00:00:00.000Z'").run();
  assert.throws(() => pair(log, { code }), /expired/);
});

test('hello records the report, fills only unambiguous devices and offers the server version', () => {
  const log = mk();
  const { code } = newPairCode(log);
  const { token } = pair(log, { code });
  log.db.prepare('UPDATE station_agents SET config = ?').run(JSON.stringify({ radio: { model: 3070, port: '' } }));
  const agent = agentOf(log, `Bearer ${token}`)!;
  const devices = { serial: [{ path: 'COM6', vid: '10C4', pid: 'EA60' }, { path: 'COM1' }], playback: ['Speakers (USB Audio CODEC )', 'Speakers (Realtek)'], capture: ['Microphone (USB Audio CODEC )', 'Microphone (Webcam)'] };
  const r = hello(log, agent, { version: '1.0.0', platform: 'win32', devices }, '1.1.0');
  assert.equal(r.config.radio!.port, 'COM6');
  assert.equal(r.config.audio!.playback, 'Speakers (USB Audio CODEC )');
  assert.equal(r.config.audio!.capture, 'Microphone (USB Audio CODEC )');
  assert.equal(r.update!.version, '1.1.0');
  assert.match(r.update!.windows.url, /releases\/download\/v1\.1\.0\/W1GIV-Station-Setup-1\.1\.0\.exe$/);
  assert.equal(r.update!.image, 'ghcr.io/gemivnet/w1giv-station:1.1.0');
  assert.equal(hello(log, agent, { version: '1.1.0' }, '1.1.0').update, null, 'same version: nothing');
  assert.equal(hello(log, agent, { version: '1.0.0' }, '0.0.0').update, null, 'a development server offers nothing');
  const a = agentsJson(log)[0]!;
  assert.equal(a.online, true);
  assert.equal(a.devices!.serial!.length, 2);
});

test('auto config never replaces a choice and never guesses between two', () => {
  const two = { serial: [{ path: 'COM6', vid: '10c4' }, { path: 'COM7', vid: '0403' }], playback: ['USB Audio CODEC', 'USB Audio CODEC 2'] };
  const c = autoConfig({ radio: { model: 3070, port: '' }, audio: { capture: 'Mine' } }, two);
  assert.equal(c.radio!.port, '');
  assert.equal(c.audio!.playback, undefined);
  assert.equal(c.audio!.capture, 'Mine');
  assert.equal(autoConfig({}, { serial: [{ path: 'COM6', vid: '10c4' }] }).radio, undefined, 'no radio model: no radio section');
});

test('a config from the page is checked field by field', () => {
  assert.equal(configProblem({ radio: { model: 3070, port: 'COM6', baud: 19200, civ: '0x88' }, audio: { playback: 'USB Audio CODEC' }, udp: 'server.lan:2237' }), null);
  assert.match(configProblem({ radio: { model: 'ic7100', port: 'COM6' } })!, /model/);
  assert.match(configProblem({ radio: { model: 3070, port: 'COM6" & calc' } })!, /port/);
  assert.match(configProblem({ radio: { model: 3070, port: 'COM6', baud: 12345 } })!, /baud/);
  assert.match(configProblem({ radio: { model: 3070, port: 'COM6', extra: 'a;rm -rf' } })!, /extra/);
  assert.match(configProblem([])!, /object/);
});

test('update links name the release assets', () => {
  const u = updateFor('2.3.4');
  assert.equal(u.windows.sums, 'https://github.com/gemivnet/W1GIV/releases/download/v2.3.4/SHA256SUMS');
});

test('what only the station app sends needs its token once a computer is paired', () => {
  const log = mk();
  for (const p of HELPER_PATHS) assert.equal(helperRefused(log, p, undefined), null, 'nobody paired: open');
  const { token } = pair(log, { code: newPairCode(log).code, name: 'Shack PC' });
  for (const p of HELPER_PATHS) {
    assert.match(helperRefused(log, p, undefined)!, /not paired/);
    assert.match(helperRefused(log, p, 'Bearer ' + 'x'.repeat(43))!, /not paired/);
    assert.equal(helperRefused(log, p, `Bearer ${token}`), null);
  }
  assert.equal(helperRefused(log, '/api/wsjtx/reply', undefined), null, 'the page needs none');
});
