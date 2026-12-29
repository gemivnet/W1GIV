// CI's stand-in for a W1GIV server, for check-install-rust.ps1: pairing, the link check, and whether the station is
// idle, which the test sets by writing "true", "false" or anything else (unreadable) into the state file. A hello is
// refused, so the installed app never starts a radio, WSJT-X or anything else. Invented data only.
//   node fake-server.mjs <port> <state file>
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';

const [port, state] = process.argv.slice(2);
createServer((req, res) => {
  const answer = (status, body) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(body); };
  req.resume();
  req.on('end', () => {
    if (req.url === '/api/station/pair') return answer(200, '{"id":1,"name":"ci","token":"invented-token"}'); // gitleaks:allow (invented)
    if (req.url === '/api/station/beat') return answer(200, '{"ok":true}');
    if (req.url === '/api/station/agents') {
      let idle = '';
      try { idle = readFileSync(state, 'utf8').trim(); } catch { /* no file: unreadable */ }
      return answer(200, `{"agents":[],"idle":{"idle":${idle},"reason":"set by the test","lastTx":null}}`);
    }
    return answer(503, '{"error":"not in this test"}');
  });
}).listen(Number(port), '127.0.0.1');
