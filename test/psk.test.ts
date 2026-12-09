import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Log } from '../src/db.ts';
import { parseStations } from '../src/config.ts';
import { applySchemas } from '../src/features/index.ts';
import { parsePskXml, pollPsk, pskView } from '../src/features/psk.ts';
import type { Config } from '../src/config.ts';

const now = Math.floor(Date.now() / 1000);
const XML = `<?xml version="1.0"?><receptionReports currentSeconds="${now}">
<activeReceiver callsign="X" />
<receptionReport receiverCallsign="K1AAA" receiverLocator="FN42ab" senderCallsign="N0CALL" senderLocator="EM58" frequency="7075314" flowStartSeconds="${now - 120}" mode="FT8" isSender="1" receiverDXCC="United States" sNR="-21" />
<receptionReport receiverCallsign="K1AAA" receiverLocator="FN42ab" senderCallsign="N0CALL" frequency="7075320" flowStartSeconds="${now - 60}" mode="FT8" receiverDXCC="United States" sNR="-15" />
<receptionReport receiverCallsign="EA8ZZ" receiverLocator="IL18" senderCallsign="N0CALL" frequency="14075000" flowStartSeconds="${now - 90}" mode="FT8" receiverDXCC="Canary Islands" sNR="-18" />
<receptionReport receiverCallsign="W9NOGRID" senderCallsign="N0CALL" frequency="7075000" flowStartSeconds="${now - 30}" mode="FT8" />
</receptionReports>`;

function setup() {
  const stations = parseStations('callsign: N0CALL\nstations:\n  - id: home\n    grid: EM58aa\n    dxcc: 291\n');
  const log = new Log(':memory:', stations); applySchemas(log);
  return { cfg: { stations } as unknown as Config, log };
}

test('parse: attributes of every reception report, missing SNR and grid allowed', () => {
  const r = parsePskXml(XML);
  assert.equal(r.length, 4);
  assert.deepEqual([r[0]!.rxCall, r[0]!.rxGrid, r[0]!.freq, r[0]!.snr, r[0]!.dxcc], ['K1AAA', 'FN42ab', 7075314, -21, 'United States']);
  assert.equal(r[3]!.snr, null);
});

test('poll stores once (overlap ignored); view gives receivers, paths, bands and trend', async () => {
  const { cfg, log } = setup();
  let url = '';
  const f = (async (u: string) => { url = u; return new Response(XML); }) as unknown as typeof fetch;
  assert.equal(await pollPsk(log, 'N0CALL', 3600, f), 4);
  assert.equal(await pollPsk(log, 'N0CALL', 1800, f), 0, 'the same reports again add nothing');
  assert.match(url, /senderCallsign=N0CALL&flowStartSeconds=-1800&rronly=1/);
  const v = pskView(cfg, log, { minutes: 60 });
  assert.equal(v.call, 'N0CALL');
  assert.equal(v.summary.receivers, 3);
  const k1 = v.receivers.find((r) => r.call === 'K1AAA')!;
  assert.deepEqual([k1.reports, k1.best, k1.snr], [2, -15, -15], 'latest and best of two reports');
  assert.ok(k1.km! > 1000 && k1.km! < 2000 && k1.bearing! > 30 && k1.bearing! < 90, `EM58 to FN42 is about 1400 km north-east (${k1.km} km, ${k1.bearing})`);
  assert.equal(v.receivers.find((r) => r.call === 'W9NOGRID')!.km, null);
  assert.deepEqual(v.bands.map((b) => [b.band, b.receivers]), [['40M', 2], ['20M', 1]]);
  assert.equal(v.bands[0]!.median, -18);
  assert.equal(pskView(cfg, log, { band: '20m' }).summary.receivers, 1);
  assert.ok(v.trend.some((t) => t.receivers > 0));
  const bad = (async () => new Response('<html>busy</html>')) as unknown as typeof fetch;
  await assert.rejects(pollPsk(log, 'N0CALL', 60, bad), /something else/);
});
