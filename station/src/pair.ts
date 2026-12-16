// Pairing: a one-time code from the server's Station page buys this computer its own token.
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { hostname } from 'node:os';
import { join } from 'node:path';
import { Client } from './client.js';
import { writePairing } from './home.js';

/** The name the server shows: --name, else W1GIV_STATION_NAME (the Linux installer sets the host's name there, as the
 * container's own hostname is a container id), else this computer's name. */
export const stationName = (given?: string) => given?.trim() || process.env.W1GIV_STATION_NAME?.trim() || hostname();

export async function pair(server: string, code: string, home: string, version: string, name = stationName(), fetchImpl: typeof fetch = fetch): Promise<string> {
  // the pairing is written here: find out it cannot be before the code is used up and the server lists a computer
  // that never got its token
  mkdirSync(home, { recursive: true });
  const probe = join(home, '.write-test');
  writeFileSync(probe, ''); rmSync(probe);
  const c = new Client(server, null, fetchImpl);
  const r = await c.call<{ id: number; token: string; name: string }>('/api/station/pair', { code, name, version, platform: process.platform });
  writePairing(home, { server: c.server, token: r.token, id: r.id, name: r.name, pairedAt: new Date().toISOString() });
  return `paired with ${c.server} as "${r.name}"`;
}
