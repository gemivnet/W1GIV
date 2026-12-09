import { test } from 'node:test';
import assert from 'node:assert/strict';
import { check60, limit60, radioWatts, spanOf, where60 } from '../src/rules60.ts';

test('60 m: the segment, the channels, nothing else', () => {
  assert.equal(where60(5_357_200, 5_357_250)?.kind, 'segment', 'FT8 at 5357 kHz dial');
  assert.equal(where60(5_357_200, 5_357_250)?.maxW, 9.1, '9.15 W ERP with a 0 dBd antenna');
  assert.equal(where60(5_351_400, 5_351_600), null, 'straddling the bottom edge');
  assert.equal(where60(5_366_400, 5_366_600), null, 'straddling the top edge');
  const s = spanOf(5_330_500, 'USB')!; // voice: dial 1.5 kHz below the 5332 channel centre
  assert.deepEqual(where60(s[0], s[1]), { kind: 'channel', maxW: 100, channel: 5_332_000 });
  assert.equal(where60(5_404_850, 5_405_150)?.channel, 5_405_000, 'CW on the channel centre');
  assert.equal(where60(5_300_000, 5_302_000), null, 'between channels');
  assert.equal(radioWatts(9.15, 2.15), 5.5, 'a gain antenna lowers the radio limit');
});

test('60 m: what gets refused', () => {
  assert.equal(check60(5_357_200, 5_357_250, 'PKTUSB', 9), null);
  assert.match(check60(5_357_200, 5_357_250, 'PKTUSB', 15)!, /15 W is over the 60 m segment limit of 9.1 W/);
  assert.match(check60(5_287_300, 5_287_400, 'PKTUSB', 5)!, /outside the 60 m allocation/, 'the European WSPR frequency');
  assert.match(check60(5_357_000, 5_360_000, 'FM', 5)!, /FM is not allowed/);
  assert.match(check60(5_346_900, 5_349_100, 'LSB', 50)!, /LSB is not allowed/);
  assert.equal(check60(7_074_000, 7_076_000, 'PKTUSB', 100), null, 'not 60 m: no opinion');
  assert.equal(limit60(5_357_000, 'PKTUSB'), 9.1);
  assert.equal(limit60(5_330_500, 'USB'), 100);
  assert.equal(limit60(5_300_000, 'USB'), null);
  assert.equal(limit60(7_074_000, 'PKTUSB'), null);
});

test('60 m channels: every signal centred on the channel centre (within 50 Hz)', () => {
  assert.equal(check60(5_331_850, 5_332_150, 'CW', 100), null, 'CW carrier on 5332.0');
  assert.match(check60(5_330_850, 5_331_150, 'CW', 100)!, /centred on the channel centre \(5332.0 kHz\): put the CW carrier on 5332.0 kHz/);
  const v = spanOf(5_330_500, 'USB')!;
  assert.equal(check60(v[0], v[1], 'USB', 100), null, 'voice at the channel dial');
  const off = spanOf(5_330_700, 'USB')!;
  assert.match(check60(off[0], off[1], 'USB', 100)!, /set the USB dial to 5330.5 kHz/);
  assert.equal(check60(5_331_975, 5_332_025, 'PKTUSB', 100), null, 'FT8 at dial 5330.5 with the audio at 1475 to 1525 Hz');
  assert.match(check60(5_330_800, 5_330_850, 'PKTUSB', 100)!, /audio centred on 1500 Hz/);
  assert.equal(limit60(5_330_700, 'USB'), null, 'off-centre voice has no power limit because it is not allowed');
  assert.equal(limit60(5_332_000, 'CW'), 100);
  assert.equal(check60(5_357_200, 5_357_250, 'PKTUSB', 9), null, 'the segment needs no centring');
});
