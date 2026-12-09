import { test } from 'node:test';
import assert from 'node:assert/strict';
import { encode, parse, T } from '../src/features/wsjtx.ts';

test('configure: a WSJT-X Configure message that changes only the mode', () => {
  const b = encode.configure('WSJT-X', 'FT8');
  const p = parse(b) as { type: string; id: string; kind: number };
  assert.equal(p.kind, T.Configure);
  assert.equal(p.id, 'WSJT-X');
  // after the header and id: mode, then "unchanged" markers
  let o = 12 + 4 + 'WSJT-X'.length;
  assert.equal(b.readUInt32BE(o), 3); assert.equal(b.toString('utf8', o + 4, o + 7), 'FT8'); o += 7;
  assert.equal(b.readUInt32BE(o), 0xffffffff, 'frequency tolerance unchanged'); o += 4;
  assert.equal(b.readUInt32BE(o), 0, 'submode empty'); o += 4;
  assert.equal(b[o], 0, 'fast mode off'); o += 1;
  assert.equal(b.readUInt32BE(o), 0xffffffff, 'T/R period unchanged'); o += 4;
  assert.equal(b.readUInt32BE(o), 0xffffffff, 'RX DF unchanged'); o += 4;
  assert.equal(b.readUInt32BE(o), 0); o += 4;
  assert.equal(b.readUInt32BE(o), 0); o += 4;
  assert.equal(b[o], 0, 'do not regenerate messages'); o += 1;
  assert.equal(o, b.length);
});
