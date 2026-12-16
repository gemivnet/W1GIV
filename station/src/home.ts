// Where the station app keeps its pairing (the server's address and its token) and its log.
//   Windows: %ProgramData%\W1GIV Station      Linux: /var/lib/w1giv-station      W1GIV_STATION_HOME overrides both
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export interface Pairing { server: string; token: string; id: number; name?: string; pairedAt: string }

export function homeDir(env: NodeJS.ProcessEnv = process.env, platform = process.platform): string {
  if (env.W1GIV_STATION_HOME) return env.W1GIV_STATION_HOME;
  return platform === 'win32' ? join(env.ProgramData ?? 'C:\\ProgramData', 'W1GIV Station') : '/var/lib/w1giv-station';
}

export function readPairing(dir: string): Pairing | null {
  const f = join(dir, 'pairing.json');
  if (!existsSync(f)) return null;
  try { const p = JSON.parse(readFileSync(f, 'utf8')) as Pairing; return p.server && p.token ? p : null; } catch { return null; }
}

export function writePairing(dir: string, p: Pairing): void {
  mkdirSync(dir, { recursive: true });
  const f = join(dir, 'pairing.json'), tmp = `${f}.tmp`;
  writeFileSync(tmp, JSON.stringify(p, null, 2), { mode: 0o600 });
  renameSync(tmp, f);
  try { chmodSync(f, 0o600); } catch { /* Windows: the folder's ACL protects it (the installer limits it to the user, SYSTEM and Administrators) */ }
}
