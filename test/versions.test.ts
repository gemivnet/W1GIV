// The sidebar's versions (the owner, 2026-12-16: "put the client, server, and host version on the bottom left of the
// sidebar"): /api/version names each paired station app's version, and the lines say which one is behind.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { AddressInfo } from 'node:net';
import { parseStations, type Config } from '../src/config.js';
import { Log } from '../src/db.js';
import { applySchemas } from '../src/features/index.js';
import { newPairCode, pair } from '../src/features/station.js';
import { createApp } from '../src/server.js';
import { VERSION } from '../src/version.js';
import { versionLines } from '../web/src/components/Sidebar.js';
import { CLIENT_VERSION } from '../web/src/version.js';

const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79aa\n    dxcc: 291\n    from: 2020-01-01\n');

test('versions: /api/version names each paired station app, with its version and whether it is heard', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'w1giv-versions-'));
  const log = new Log(join(dir, 'w1giv.sqlite'), stations);
  applySchemas(log);
  const cfg = { stations, qrzLogbooks: {}, dataDir: dir, lotw: { baseUrl: '' }, tqsl: { helper: 'true' }, tqslDir: dir } as unknown as Config;
  const s = createApp(cfg, log).listen(0, '127.0.0.1');
  await new Promise((r) => s.on('listening', r));
  t.after(() => { s.closeAllConnections(); s.close(); log.close(); rmSync(dir, { recursive: true, force: true }); });
  const url = `http://127.0.0.1:${(s.address() as AddressInfo).port}/api/version`;
  assert.deepEqual((await (await fetch(url)).json()).stations, [], 'nothing paired yet');
  pair(log, { code: newPairCode(log).code, name: 'Shack PC', platform: 'win32', version: '1.0.0' });
  const v = await (await fetch(url)).json() as { version: string; stations: unknown[] };
  assert.equal(v.version, VERSION);
  assert.deepEqual(v.stations, [{ name: 'Shack PC', version: '1.0.0', online: false }]);
});

test('versions: the lines show client, server and host, and say which is behind', () => {
  const base = { commit: null, schema: 1, source: '' };
  const txt = (v: Parameters<typeof versionLines>[0], client?: string) => versionLines(v, client).map((l) => l.text);
  // the tests run the page code unbuilt: its client version is 'dev', which never asks for a reload
  assert.equal(CLIENT_VERSION, 'dev');
  const same = versionLines({ ...base, version: '1.2.0', stations: [{ name: 'Shack PC', version: '1.2.0', online: true }] });
  assert.deepEqual(same.map((l) => l.text), ['Client dev', 'Server 1.2.0', 'Host 1.2.0']);
  assert.ok(same.every((l) => !l.behind && !l.reloadFor));
  const old = versionLines({ ...base, version: '1.2.0' }, '1.1.0')[0]!;
  assert.deepEqual([old.text, old.behind, old.reloadFor], ['Client 1.1.0', true, '1.2.0'], 'an old page in the browser offers a reload');
  const behind = versionLines({ ...base, version: '1.2.0', stations: [{ name: 'Shack PC', version: '1.1.0', online: false }] })[2]!;
  assert.equal(behind.text, 'Host 1.1.0 · offline');
  assert.equal(behind.behind, true);
  assert.match(behind.title, /updates to 1\.2\.0 by itself once the station has been idle for 30 minutes/);
  assert.deepEqual(txt({ ...base, version: '1.2.0', stations: [{ name: 'Shack PC', version: '1.2.0', online: true }, { name: 'shack-pi', version: '1.2.0', online: true }] }).slice(2), ['Host Shack PC 1.2.0', 'Host shack-pi 1.2.0']);
  assert.deepEqual(txt(null), ['Client dev', 'Server …'], 'before the server has answered');
  assert.deepEqual(txt({ ...base, version: '1.2.0' }), ['Client dev', 'Server 1.2.0'], 'no station app paired: no host line');
});
