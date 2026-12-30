// The station app's side of the server's API. Every call carries X-W1GIV: 1 (the server refuses changes without it)
// and, once paired, the station's token.
import { ANSWER, PICTURE, readBytes, readText } from './limits.js';

export class ServerError extends Error { constructor(readonly status: number, message: string) { super(message); } }

export class Client {
  constructor(readonly server: string, private token: string | null = null, private fetchImpl: typeof fetch = fetch) {
    this.server = server.replace(/\/+$/, '');
  }

  async call<T>(path: string, body?: unknown, timeoutMs = 10_000): Promise<T> {
    const headers: Record<string, string> = { 'X-W1GIV': '1', 'Content-Type': 'application/json', 'User-Agent': 'w1giv-station' };
    if (this.token) headers.Authorization = `Bearer ${this.token}`;
    const res = await this.fetchImpl(`${this.server}${path}`, {
      method: body === undefined ? 'GET' : 'POST', headers, body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
      signal: AbortSignal.timeout(timeoutMs),
    });
    const text = await readText(res, ANSWER);
    let j: unknown = null;
    try { j = text ? JSON.parse(text) : null; } catch { /* not JSON */ }
    if (!res.ok) throw new ServerError(res.status, (j as { error?: string } | null)?.error ?? `HTTP ${res.status}`);
    return j as T;
  }

  /** A file from the server (an SSTV picture as WAV). */
  async bytes(path: string, timeoutMs = 30_000): Promise<Buffer> {
    const headers: Record<string, string> = { 'X-W1GIV': '1', 'User-Agent': 'w1giv-station' };
    if (this.token) headers.Authorization = `Bearer ${this.token}`;
    const res = await this.fetchImpl(`${this.server}${path}`, { headers, signal: AbortSignal.timeout(timeoutMs) });
    if (!res.ok) throw new ServerError(res.status, `HTTP ${res.status}`);
    return readBytes(res, PICTURE);
  }
}
