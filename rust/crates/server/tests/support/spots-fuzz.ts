// The TypeScript half of tests/spots_fuzz.rs: one JSON case per line of the file named, one JSON answer per line out.
import { createReadStream, createWriteStream } from 'node:fs';
import { createInterface } from 'node:readline';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../../../../..');
const s = await import(join(root, 'src/features/spots.ts'));
const [input, output] = process.argv.slice(2);
const out = createWriteStream(output!);
const buffer = new s.SpotBuffer(7);
const now = new Date('2026-03-01T00:10:00Z');

function answer(c: any): unknown {
  switch (c.k) {
    case 'dx': {
      const sp = s.parseDxLine(c.line, c.src, now);
      if (sp) buffer.add(sp);
      buffer.prune(now.getTime());
      return { sp, list: buffer.list() };
    }
    case 'pota': {
      try {
        const list = s.parsePotaSpots(JSON.parse(c.json));
        buffer.replace('pota', list);
        return { list, buffer: buffer.list() };
      } catch (e) { return { error: (e as Error).message }; }
    }
    case 'text': return {
      mode: s.guessMode(c.khz, c.text), qrt: s.isQrt({ comment: c.text }), beacon: s.isBeacon({ call: c.text, comment: c.text, mode: 'CW' }),
      // (the self-spot listener's own expression: it is not exported)
      somebody: /^(?:To )?\S+ de [A-Z0-9]/i.test(c.text), grid: s.commentGrid(c.text) ?? null, split: s.splitCall(c.text), region: s.callRegion(c.text),
      line: s.selfSpotLine(c.khz * 1000, c.text, 'ft8', c.text),
    };
    case 'chunks': {
      let partial = '';
      return c.chunks.map((b: string) => {
        const r = s.telnetChunk(partial, Buffer.from(b, 'base64').toString('latin1'));
        partial = r.partial;
        return { prompt: r.prompt, lines: r.lines };
      });
    }
  }
  return null;
}

for await (const line of createInterface({ input: createReadStream(input!), crlfDelay: Infinity })) out.write(`${JSON.stringify(answer(JSON.parse(line)))}\n`);
out.end();
