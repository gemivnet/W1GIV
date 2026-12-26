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
