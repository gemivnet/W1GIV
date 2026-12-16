// Pairing: a one-time code from the server's Station page buys this computer its own token.
import { hostname } from 'node:os';
import { Client } from './client.js';
import { writePairing } from './home.js';

export async function pair(server: string, code: string, home: string, version: string, name = hostname(), fetchImpl: typeof fetch = fetch): Promise<string> {
  const c = new Client(server, null, fetchImpl);
  const r = await c.call<{ id: number; token: string; name: string }>('/api/station/pair', { code, name, version, platform: process.platform });
  writePairing(home, { server: c.server, token: r.token, id: r.id, name: r.name, pairedAt: new Date().toISOString() });
  return `paired with ${c.server} as "${r.name}"`;
}
