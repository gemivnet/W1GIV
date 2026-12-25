// A stand-in for LoTW in the sync tests: answers from a script file (re-read for every request) and writes each
// request to a log file. usage: node fake-lotw.mjs <log file> <script file>; prints {port} when ready.
//   script: { qsos: [answer...], qsls: [answer...], upload: [answer...] }, an answer { status, body, close } used in
//   turn (the last one repeats). Invented data only.
import { createServer } from 'node:http';
import { readFileSync, appendFileSync } from 'node:fs';
import { gunzipSync } from 'node:zlib';

const [logFile, scriptFile] = process.argv.slice(2);
const used = { qsos: 0, qsls: 0, upload: 0 };

function parts(body, ct) {
  const boundary = /boundary=([^;]+)/.exec(ct ?? '')?.[1];
  if (!boundary) return [];
  const raw = body.toString('latin1').split(`--${boundary}`).slice(1, -1);
  return raw.map((p) => {
    const at = p.indexOf('\r\n\r\n');
    const head = p.slice(2, at), data = Buffer.from(p.slice(at + 4, p.length - 2), 'latin1');
    const name = /name="([^"]*)"/.exec(head)?.[1], filename = /filename="([^"]*)"/.exec(head)?.[1];
    const contentType = /content-type: ([^\r\n]*)/i.exec(head)?.[1];
    let text;
    try { text = gunzipSync(data).toString('utf8'); } catch { text = `(not gzip) ${data.toString('utf8')}`; }
    return { name, filename, contentType, text };
  });
}

createServer((req, res) => {
  const chunks = [];
  req.on('data', (c) => chunks.push(c));
  req.on('end', () => {
    const body = Buffer.concat(chunks);
    const u = new URL(req.url, 'http://x');
    const script = JSON.parse(readFileSync(scriptFile, 'utf8'));
    let kind = null;
    if (req.method === 'GET' && u.pathname === '/lotwuser/lotwreport.adi') kind = u.searchParams.get('qso_qsl') === 'yes' ? 'qsls' : 'qsos';
    else if (req.method === 'POST' && u.pathname === '/lotw/upload') kind = 'upload';
    const entry = { method: req.method, url: req.url, ua: kind && kind !== 'upload' ? req.headers['user-agent'] : undefined };
    if (kind === 'upload') { entry.type = (req.headers['content-type'] ?? '').split(';')[0]; entry.parts = parts(body, req.headers['content-type']); }
    appendFileSync(logFile, JSON.stringify(entry) + '\n');
    if (!kind) { res.writeHead(404); return res.end('no'); }
    const list = script[kind] ?? [{ status: 500, body: 'no script' }];
    const a = list[Math.min(used[kind]++, list.length - 1)];
    if (a.close) return req.socket.destroy();
    res.writeHead(a.status ?? 200, { 'content-type': 'text/plain' });
    res.end(a.body ?? '');
  });
}).listen(0, '127.0.0.1', function () { console.log(JSON.stringify({ port: this.address().port })); });
