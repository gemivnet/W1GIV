// The cluster command for spotting our own signal.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { selfSpotLine } from '../src/features/spots.js';

test('self-spot line: dial plus offset in kHz to 0.1, mode, CQ and the 4-character grid', () => {
  assert.equal(selfSpotLine(144_174_000 + 1562, 'k1abc', 'FT8', 'FM18lv'), 'DX 144175.6 K1ABC FT8 CQ FM18');
  assert.equal(selfSpotLine(14_074_000 + 1200, 'K1ABC', 'ft4', ''), 'DX 14075.2 K1ABC FT4 CQ');
  assert.equal(selfSpotLine(7_074_000, 'K1ABC', 'FT8', 'bad'), 'DX 7074.0 K1ABC FT8 CQ');
});
