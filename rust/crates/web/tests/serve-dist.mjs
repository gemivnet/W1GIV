// A `trunk build` folder at /next/ with everything else passed to a running server, as `trunk serve` does.
import { readFileSync, readdirSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join, relative } from 'node:path';
import { Readable } from 'node:stream';

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.svg': 'image/svg+xml' };

export async function serveDist(dist, server) {
  const files = new Map(readdirSync(dist, { recursive: true, withFileTypes: true }).filter((e) => e.isFile())
    .map((e) => { const f = join(e.parentPath, e.name); return [`/next/${relative(dist, f)}`, { type: TYPES[extname(f)] ?? 'application/octet-stream', body: readFileSync(f) }]; }));
  const proxy = createServer(async (q, a) => {
    if (q.url.startsWith('/next')) {
      const f = files.get(q.url.split('?')[0]) ?? files.get('/next/index.html');
      a.writeHead(200, { 'content-type': f.type });
      return a.end(f.body);
    }
    const body = [];
    for await (const c of q) body.push(c);
    const h = { ...q.headers }; delete h.host; delete h.connection; delete h['content-length'];
    if (h.origin) h.origin = server;
    // piped, not buffered: the live streams (radio state, decodes) never end
    const gone = new AbortController();
    a.on('close', () => gone.abort());
    const r = await fetch(server + q.url, { method: q.method, headers: h, body: body.length ? Buffer.concat(body) : undefined, signal: gone.signal }).catch(() => null);
    if (!r) { if (!a.destroyed) { a.writeHead(502); a.end(); } return; }
    // every header (the log's total count is one), but not those of the encoding fetch already undid
    a.writeHead(r.status, Object.fromEntries([...r.headers].filter(([k]) => !['content-encoding', 'content-length', 'transfer-encoding', 'connection', 'keep-alive'].includes(k))));
    if (!r.body) return a.end();
    Readable.fromWeb(r.body).on('error', () => a.end()).pipe(a);
  }).listen(0, '127.0.0.1');
  await new Promise((r) => proxy.once('listening', r));
  return { url: `http://127.0.0.1:${proxy.address().port}/next`, close: () => { proxy.close(); proxy.closeAllConnections(); } };
}
