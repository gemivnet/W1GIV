// The TypeScript SSTV codec for tests/sstv_diff.rs: it encodes and decodes the files the Rust test names.
//
//   tsx sstv-diff.ts <dir>     reads <dir>/jobs.json, writes <dir>/answers.json
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const { Decoder } = await import(join(root, 'src/features/sstv/decode.ts'));
const { encode } = await import(join(root, 'src/features/sstv/encode.ts'));
const { modeById } = await import(join(root, 'src/features/sstv/modes.ts'));

const dir = resolve(process.argv[2]!);
type Job =
  | { kind: 'encode'; rgb: string; width: number; height: number; mode: string; call: string; leadMs: number; shiftHz: number }
  | { kind: 'decode'; pcm: string; chunks: number[]; reset: number };
const sha = (b: Uint8Array) => createHash('sha256').update(b).digest('hex');
const read = (f: string) => readFileSync(join(dir, f));

const answers = (JSON.parse(readFileSync(join(dir, 'jobs.json'), 'utf8')) as Job[]).map((j) => {
  if (j.kind === 'encode') {
    const pcm = encode(modeById(j.mode), { width: j.width, height: j.height, data: new Uint8Array(read(j.rgb)) }, j.call, { leadMs: j.leadMs, shiftHz: j.shiftHz });
    return { samples: pcm.length, sha: sha(new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength)) };
  }
  const events: unknown[] = [];
  const pic = (p: any) => ({ mode: p.mode.id, start: p.start, shift: p.shift, lines: p.lines, found: p.syncs.found, looked: p.syncs.looked, periodSamples: p.periodSamples, partial: p.partial, call: p.call, rgb: sha(p.rgb) });
  const d = new Decoder({
    start: (p: any) => events.push(['start', p.mode.id, p.start, p.shift]),
    progress: (p: any) => events.push(['progress', p.lines, sha(p.rgb)]),
    done: (p: any) => events.push(['done', pic(p)]),
    id: (_p: any, call: string) => events.push(['id', call]),
  });
  const raw = read(j.pcm);
  const all = new Int16Array(raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.length));
  let at = 0, reset = false;
  for (let k = 0; at < all.length; k++) {
    const n = j.chunks[k % j.chunks.length]!;
    d.push(all.subarray(at, at + n));
    at += n;
    if (j.reset && !reset && at >= j.reset) { d.reset(); reset = true; }
  }
  return { events };
});
writeFileSync(join(dir, 'answers.json'), JSON.stringify(answers));
