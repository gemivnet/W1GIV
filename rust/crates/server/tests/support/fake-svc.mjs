// A stand-in for QRZ, Club Log, HamQTH and World Radio League in the services tests: one HTTP server, answers from a
// script (a list of rules, each `when` and `reply` a JavaScript function body given the request, the rule's hit count
// and a shared state object), and every request written to a log file. usage: node fake-svc.mjs <log> <script>;
// prints {port} when ready. Test-only code: the script is trusted. Invented data only.
import { createServer } from 'node:http';
import { readFileSync, appendFileSync } from 'node:fs';
import { gunzipSync } from 'node:zlib';

const [logFile, scriptFile] = process.argv.slice(2);
const script = JSON.parse(readFileSync(scriptFile, 'utf8'));
const rules = script.rules.map((r) => ({ when: new Function('req', 'state', `return (${r.when});`), reply: new Function('req', 'n', 'state', r.reply), hits: 0 }));
const state = { seq: 0 };

function multipart(body, ct) {
  const boundary = /boundary=([^;]+)/.exec(ct ?? '')?.[1];
  if (!boundary) return [];
  return body.toString('latin1').split(`--${boundary}`).slice(1, -1).map((p) => {
    const at = p.indexOf('\r\n\r\n');
    const head = p.slice(2, at), data = Buffer.from(p.slice(at + 4, p.length - 2), 'latin1');
    const name = /name="([^"]*)"/.exec(head)?.[1], filename = /filename="([^"]*)"/.exec(head)?.[1];
    const contentType = /content-type: ([^\r\n]*)/i.exec(head)?.[1];
    let text = data.toString('utf8');
    if (filename?.endsWith('.gz')) { try { text = gunzipSync(data).toString('utf8'); } catch { text = `(not gzip) ${text}`; } }
    return { name, filename, contentType, text };
  });
}

createServer((req, res) => {
  const chunks = [];
  req.on('data', (c) => chunks.push(c));
  req.on('end', () => {
    const raw = Buffer.concat(chunks);
    const u = new URL(req.url, 'http://x');
    const type = (req.headers['content-type'] ?? '').split(';')[0];
    const r = { method: req.method, path: u.pathname, query: Object.fromEntries(u.searchParams), search: u.search, headers: req.headers, type, text: raw.toString('utf8') };
    if (type === 'application/x-www-form-urlencoded') r.form = Object.fromEntries(new URLSearchParams(r.text));
    if (type === 'application/json') { try { r.json = JSON.parse(r.text); } catch { r.json = undefined; } }
    if (type === 'multipart/form-data') r.parts = multipart(raw, req.headers['content-type']);
    const keep = (k) => req.headers[k];
    appendFileSync(logFile, JSON.stringify({
      method: r.method, url: req.url,
      headers: { authorization: keep('authorization'), 'content-type': type || undefined, 'user-agent': keep('user-agent'), accept: keep('accept') },
      form: r.form, json: r.json, parts: r.parts, text: type === 'text/plain' ? r.text : undefined,
    }) + '\n');
    const rule = rules.find((x) => { try { return x.when(r, state); } catch { return false; } });
    if (!rule) { res.writeHead(404, { 'content-type': 'text/plain' }); return res.end('no rule'); }
    const a = rule.reply(r, rule.hits++, state);
    if (a.close) return req.socket.destroy();
    // `cut`: promise a long body, send this much of it and drop the connection
    if (a.cut !== undefined) { res.writeHead(a.status ?? 200, { 'content-type': 'text/plain', 'content-length': String(a.cut.length + 5000) }); res.write(a.cut); return setTimeout(() => req.socket.destroy(), 30); }
    const body = a.json !== undefined ? JSON.stringify(a.json) : (a.body ?? '');
    res.writeHead(a.status ?? 200, { 'content-type': a.json !== undefined ? 'application/json' : 'text/plain', ...(a.headers ?? {}) });
    res.end(body);
  });
}).listen(0, '127.0.0.1', function () { console.log(JSON.stringify({ port: this.address().port })); });
