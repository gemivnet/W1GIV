/** A WAV as the players read it: where the samples are. Throws when a player could not play it. */
export function wavData(f: Buffer): { rate: number; start: number; len: number } {
  const bad = new Error('not a WAV file');
  if (f.length < 28 || f.toString('latin1', 0, 4) !== 'RIFF' || f.toString('latin1', 8, 12) !== 'WAVE') throw bad;
  const rate = f.readUInt32LE(24);
  for (let at = 12; at + 8 <= f.length; at += 8 + f.readUInt32LE(at + 4)) {
    if (f.toString('latin1', at, at + 4) !== 'data') continue;
    const len = Math.min(f.readUInt32LE(at + 4), f.length - at - 8);
    if (rate > 0 && len >= 2) return { rate, start: at + 8, len };
    break;
  }
  throw bad;
}

/** 80 samples of silence at 8 kHz, mono, 16 bit. */
export function silentWav(): Buffer {
  const b = Buffer.alloc(44 + 160);
  b.write('RIFF'); b.writeUInt32LE(b.length - 8, 4); b.write('WAVEfmt ', 8);
  b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(8000, 24); b.writeUInt32LE(16_000, 28);
  b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write('data', 36); b.writeUInt32LE(160, 40);
  return b;
}
