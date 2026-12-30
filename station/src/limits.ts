// What answers us is not trusted to end: every body is read in chunks, up to a size counted as it arrives (never taken
// from Content-Length). (The server's own reading is src/net.ts; the Rust app's twin is in client.rs.)

/** API answers, SHA256SUMS and its signature. */
export const ANSWER = 2 << 20;
/** An SSTV picture as WAV: the longest mode is about 7 MB. */
export const PICTURE = 20 << 20;
/** An installer or a program. */
export const PROGRAM = 300 << 20;

export class TooLarge extends Error {
  constructor(max: number) { super(`the answer was too large (over ${max >> 20} MB)`); }
}

/** The body's chunks, until there is more than `max` of it. Leaving by the throw cancels the rest. */
export async function* chunks(res: Response, max: number): AsyncGenerator<Uint8Array> {
  let size = 0;
  for await (const chunk of res.body ?? []) {
    size += chunk.length;
    if (size > max) throw new TooLarge(max);
    yield chunk;
  }
}

/** The whole body, at most `max` bytes of it, never held past that. */
export async function readBytes(res: Response, max: number): Promise<Buffer> {
  const parts: Uint8Array[] = [];
  for await (const chunk of chunks(res, max)) parts.push(chunk);
  return Buffer.concat(parts);
}

/** As `res.text()`: UTF-8 without a byte order mark. */
export const readText = async (res: Response, max: number): Promise<string> => new TextDecoder().decode(await readBytes(res, max));
