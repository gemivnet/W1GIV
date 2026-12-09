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

test('configureFrom: checks each field, keeps fast mode as WSJT-X has it, refuses an empty request', async () => {
  const { configureFrom } = await import('../src/features/wsjtx.ts');
  const st = { mode: 'Q65', fastMode: true } as never;
  assert.deepEqual(configureFrom({ submode: 'c', trPeriod: 60 }, st), { fastMode: true, submode: 'C', trPeriod: 60 });
  assert.deepEqual(configureFrom({ rxDf: 1200 }, st), { fastMode: true, rxDf: 1200 });
  assert.deepEqual(configureFrom({ dxCall: 'k1abc', dxGrid: 'fn42AB', generate: true }, st), { fastMode: true, dxCall: 'K1ABC', dxGrid: 'FN42ab', generate: true });
  assert.throws(() => configureFrom({ mode: 'PSK31' }, st), /mode must be one of/);
  assert.throws(() => configureFrom({ mode: 'FT8', trPeriod: 30 }, st), /FT8 T\/R period/);
  assert.throws(() => configureFrom({ rxDf: 50 }, st), /100 to 5000/);
  assert.throws(() => configureFrom({ submode: 'Z' }, st), /no submode/);
  assert.throws(() => configureFrom({}, st), /send something/);
});

test('WSPR decodes, Clear and Location round-trip through the wire format', async () => {
  const { encode, parse, Writer, MAGIC, T } = await import('../src/features/wsjtx.ts');
  const w = new Writer().u32(MAGIC).u32(2).u32(T.WSPRDecode).str('WSJT-X').bool(true).u32(3_600_000).i32(-21).f64(0.5)
    .u32(0).u32(14_097_050).i32(-1).str('K1ABC').str('FN42').i32(37).bool(false).done();
  const p = parse(w) as { type: string; wspr: { call: string; freqHz: number; power: number; drift: number } };
  assert.equal(p.type, 'wspr');
  assert.deepEqual([p.wspr.call, p.wspr.freqHz, p.wspr.power, p.wspr.drift], ['K1ABC', 14_097_050, 37, -1]);
  const c = encode.clear('WSJT-X', 2);
  assert.equal(c.readUInt32BE(8), T.Clear); assert.equal(c[c.length - 1], 2);
  const l = encode.location('WSJT-X', 'FN42ab');
  assert.equal(l.readUInt32BE(8), T.Location); assert.equal(l.toString('utf8', l.length - 6), 'FN42ab');
});
