// The copy of the Rust server's spots (followRust) is held to the same caps as the parsers. Invented data only.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { capped, type Spot } from '../src/features/spots.ts';

const spot = (o: Partial<Spot>): Spot => ({ source: 'cluster', call: 'N0CALL', freq: 14074, band: '20M', mode: 'FT8', spotter: 'K1ABC', time: '2025-06-14T18:25:00.000Z', comment: '', count: 1, ...o });

test('calls of absurd length are dropped, a POTA spotter is cut, long strings are cut', () => {
  const long = 'A'.repeat(21), text = 'x'.repeat(80_000);
  const got = capped([
    spot({ call: long }), spot({ spotter: long }),
    spot({ source: 'pota', spotter: long, comment: text, park: text, parkName: text, location: text, mode: text }),
    spot({ call: 'VP2E/N0CALL/P' }),
  ]);
  assert.deepEqual(got.map((s) => [s.source, s.call, s.spotter.length]), [['pota', 'N0CALL', 20], ['cluster', 'VP2E/N0CALL/P', 5]]);
  assert.deepEqual([got[0].comment, got[0].park, got[0].parkName, got[0].location, got[0].mode].map((v) => v!.length), [500, 500, 500, 500, 500]);
  assert.equal('park' in got[1], false);
});
