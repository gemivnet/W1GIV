// Contract test support (tests/pages_contract.rs): TypeScript's `serveStatic` on a folder the test made, answering as
// `createApp` does for a path that is no route.
//
//   tsx static-serve.ts <web root>
//
// Prints one JSON line {port} when ready.

import { createServer } from 'node:http';
import { join, resolve } from 'node:path';
import type { AddressInfo } from 'node:net';

const root = resolve(import.meta.dirname, '../../../../..');
const web = resolve(process.argv[2] ?? '');
if (!process.argv[2]) throw new Error('usage: static-serve.ts <web root>');

const { serveStatic } = await import(join(root, 'src/http.ts'));
const { SECURITY_HEADERS } = await import(join(root, 'src/server.ts'));

const server = createServer((req, res) => {
  for (const [k, v] of Object.entries(SECURITY_HEADERS)) res.setHeader(k, v as string);
  const url = new URL(`http://local${req.url ?? '/'}`);
  if (!serveStatic(web, url.pathname, res, url.searchParams.get('v'))) { res.writeHead(404); res.end(); }
});
server.listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port })));
