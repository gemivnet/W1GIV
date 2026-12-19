// How answers go out: compressed when the client can read it, with an ETag so an unchanged answer is not sent again,
// and the web app's files cached so that a deploy is picked up on the next page load.
//
// index.html is never cached and names its files with a content hash (/app.js?v=1a2b...): a file asked for by its
// current hash may be kept for a year, since a changed file gets a new name. Streams (server-sent events) and images
// write to the response themselves and never come through here.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, statSync } from 'node:fs';
import type { ServerResponse } from 'node:http';
import { extname, join, normalize, sep } from 'node:path';
import { promisify } from 'node:util';
import { brotliCompress, constants, gzip } from 'node:zlib';

const br = promisify(brotliCompress), gz = promisify(gzip);
export type Encoding = 'br' | 'gzip';

/** Under this many bytes the saving is not worth the work (one network packet either way). */
export const MIN_COMPRESS = 1024;
const TEXTUAL = /^(text\/|application\/(json|javascript|xml|manifest\+json)|image\/svg\+xml)/;

/** The encoding to answer in: brotli, else gzip, else none. "q=0" refuses one; "*" covers those not named. */
export function pickEncoding(accept: string | string[] | undefined): Encoding | null {
  const q = new Map<string, number>();
  for (const part of String(accept ?? '').toLowerCase().split(',')) {
    const [name = '', ...params] = part.split(';').map((x) => x.trim());
    if (!name) continue;
    const w = params.find((x) => x.startsWith('q='));
    q.set(name, w ? Number(w.slice(2)) || 0 : 1);
  }
  const of = (n: Encoding) => q.get(n) ?? q.get('*') ?? 0;
  const b = of('br'), g = of('gzip');
  return b > 0 && b >= g ? 'br' : g > 0 ? 'gzip' : null;
}

const encode = (data: Buffer, e: Encoding, quality: number): Promise<Buffer> => (e === 'br'
  ? br(data, { params: { [constants.BROTLI_PARAM_QUALITY]: quality, [constants.BROTLI_PARAM_SIZE_HINT]: data.length } })
  : gz(data, { level: 6 }));

/** Whether If-None-Match names this ETag (weak comparison, so a proxy's W/ prefix does not matter). */
const sameTag = (header: string | undefined, tag: string) =>
  !!header && header.split(',').some((t) => t.trim() === '*' || t.trim().replace(/^W\//, '') === tag.replace(/^W\//, ''));

const tagOf = (data: Buffer) => createHash('sha256').update(data).digest('base64url').slice(0, 20);

/** Send a body: compressed when it pays, 304 when the client already has it. Never throws; the socket may be gone. */
export async function sendBody(res: ServerResponse, code: number, type: string, body: string | Buffer): Promise<void> {
  const req = res.req, data = Buffer.isBuffer(body) ? body : Buffer.from(body);
  res.setHeader('Content-Type', type);
  const big = data.length >= MIN_COMPRESS && TEXTUAL.test(type);
  if (big) res.appendHeader('Vary', 'Accept-Encoding');
  if (req.method === 'GET' && code === 200) {
    // kept only to be checked again: an old count or a missed decode must never show as current
    if (!res.hasHeader('Cache-Control')) res.setHeader('Cache-Control', 'no-cache');
    if (big) {
      const tag = `W/"${tagOf(data)}"`;
      res.setHeader('ETag', tag);
      if (sameTag(req.headers['if-none-match'], tag)) { res.removeHeader('Content-Type'); res.writeHead(304); res.end(); return; }
    }
  }
  const enc = big ? pickEncoding(req.headers['accept-encoding']) : null;
  let out = data;
  if (enc) { try { out = await encode(data, enc, 4); res.setHeader('Content-Encoding', enc); } catch { out = data; } }
  if (res.headersSent || res.destroyed) return;
  res.writeHead(code, { 'Content-Length': out.length });
  res.end(out);
}

const TYPES: Record<string, string> = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon', '.json': 'application/json; charset=utf-8', '.map': 'application/json',
  '.webmanifest': 'application/manifest+json', '.woff2': 'font/woff2', '.txt': 'text/plain; charset=utf-8',
};

interface Cached { stamp: string; data: Buffer; hash: string; packed: Partial<Record<Encoding, Promise<Buffer>>> }
const files = new Map<string, Cached>();
/** A file from memory, read again when it changes on disk (a rebuild while the server runs). */
function cached(file: string): Cached {
  const s = statSync(file), stamp = `${s.mtimeMs}:${s.size}`;
  const have = files.get(file);
  if (have?.stamp === stamp) return have;
  const data = readFileSync(file);
  const c = { stamp, data, hash: tagOf(data), packed: {} };
  files.set(file, c);
  return c;
}

/** Which file answers a path: the file itself, else index.html (the app's own pages). Null: there is no web app. */
function fileFor(root: string, path: string): string | null {
  const index = join(root, 'index.html');
  if (!existsSync(index)) return null;
  let rel: string;
  try { rel = normalize(decodeURIComponent(path)); } catch { return index; }
  const file = join(root, rel);
  if (rel.includes('\0') || !file.startsWith(root + sep) || !existsSync(file) || !statSync(file).isFile()) return index;
  return file;
}

/** Serve the web app. False when there is none built. */
export function serveStatic(root: string, path: string, res: ServerResponse, version: string | null = null): boolean {
  root = normalize(root).replace(/[/\\]+$/, '');
  const file = fileFor(root, path);
  if (!file) return false;
  if (file.endsWith('index.html')) {
    // name the script and the stylesheet by content, so a browser can keep them and still get a new build at once
    const html = cached(file).data.toString('utf8').replace(/(src|href)="(\/[\w./-]+\.(?:js|css))"/g, (all, attr: string, ref: string) => {
      const f = join(root, ref);
      return f.startsWith(root + sep) && existsSync(f) ? `${attr}="${ref}?v=${cached(f).hash}"` : all;
    });
    void sendBody(res, 200, TYPES['.html']!, html);
    return true;
  }
  void sendFile(res, cached(file), TYPES[extname(file)] ?? 'application/octet-stream', version);
  return true;
}

async function sendFile(res: ServerResponse, c: Cached, type: string, version: string | null): Promise<void> {
  const tag = `W/"${c.hash}"`, big = c.data.length >= MIN_COMPRESS && TEXTUAL.test(type);
  res.setHeader('Cache-Control', version === c.hash ? 'public, max-age=31536000, immutable' : 'no-cache');
  res.setHeader('ETag', tag);
  if (big) res.appendHeader('Vary', 'Accept-Encoding');
  if (sameTag(res.req.headers['if-none-match'], tag)) { res.writeHead(304); res.end(); return; }
  const enc = big ? pickEncoding(res.req.headers['accept-encoding']) : null;
  let out = c.data;
  if (enc) {
    // once per build and encoding, so worth a harder squeeze than an answer that is sent once
    try { out = await (c.packed[enc] ??= encode(c.data, enc, 9)); res.setHeader('Content-Encoding', enc); } catch { delete c.packed[enc]; }
  }
  if (res.headersSent || res.destroyed) return;
  res.writeHead(200, { 'Content-Type': type, 'Content-Length': out.length });
  res.end(out);
}
