// The HamQTH API v2 (https://www.hamqth.com/api/v2, documented at hamqth.com/developers.php, read 2026-12-19).
//
// Every log request carries `Authorization: Bearer`: an API key the user made in their HamQTH settings (hqk_...), or a
// token from POST /login with callsign and password, good for 60 minutes and kept that long instead of logging in for
// each request. A refused token is replaced once; a refused login or key is an answer, and repeated wrong passwords get
// the login locked for a while (429), so the caller stops. Errors are problem details: { detail }. Passwords, keys and
// tokens go in the body or the header only, and redact() takes them out of any message that is kept.

import { LockLost } from '../locks.js';
import { scryptSync } from 'node:crypto';
import { USER_AGENT } from '../qrzlog/client.js';
import { LOG, readText, secretFetch } from '../net.js';

export const HAMQTH_API = process.env.HAMQTH_API_URL || 'https://www.hamqth.com/api/v2';

export interface HamqthLogin { key?: string; username?: string; password?: string }

export class HamqthError extends Error {
  constructor(message: string, readonly status: number, readonly retryAfterS?: number) { super(message); }
}

/** The login from the environment, or undefined when it is not complete. */
export function hamqthLogin(env: NodeJS.ProcessEnv): HamqthLogin | undefined {
  const key = env.HAMQTH_API_KEY?.trim(), username = env.HAMQTH_USERNAME?.trim(), password = env.HAMQTH_PASSWORD;
  if (key) return { key };
  return username && password ? { username, password } : undefined;
}

const loginText = (l: HamqthLogin): string => l.key ?? `${l.username}\0${l.password}`;
/**
 * Tells a refused login from another one in the log's state table, without keeping it. Slow on purpose (about 50 ms), so
 * a copy of the log does not give the password away: work it out only when a refused login is on record.
 */
export const loginId = (l: HamqthLogin): string => scryptSync(loginText(l), `w1giv hamqth ${l.username?.toUpperCase() ?? ''}`, 16).toString('hex');

interface Token { token: string; until: number }
/** Tokens by login, for the hour they are good. Memory only. */
const tokens = new Map<string, Token>();

export class Hamqth {
  constructor(private readonly login: HamqthLogin, private readonly fetchImpl: typeof fetch = fetch) {}

  redact(s: string): string {
    const secrets = [this.login.key, this.login.password, tokens.get(loginText(this.login))?.token].filter((x): x is string => !!x);
    return secrets.reduce((a, x) => a.split(x).join('[secret]'), s);
  }

  /** `auth: false` for the endpoints that need none. A 204 answers undefined. */
  async request<T>(method: 'GET' | 'POST' | 'PUT' | 'DELETE', path: string, body?: unknown, auth = true): Promise<T> {
    if (!auth) return this.send<T>(method, path, body);
    if (this.login.key) return this.send<T>(method, path, body, this.login.key);
    const had = this.cached();
    try { return await this.send<T>(method, path, body, had ?? await this.newToken()); } catch (e) {
      if (!(e instanceof HamqthError) || e.status !== 401 || !had) throw e;
      return this.send<T>(method, path, body, await this.newToken());
    }
  }

  private cached(): string | undefined {
    const t = tokens.get(loginText(this.login));
    return t && t.until > Date.now() ? t.token : undefined;
  }

  private async newToken(): Promise<string> {
    const r = await this.send<{ token?: string; expiresIn?: number }>('POST', '/login', { callsign: this.login.username, password: this.login.password });
    if (!r?.token) throw new HamqthError('HamQTH answered the login without a token', 0);
    // a few minutes early, so a token does not run out in the middle of a run
    tokens.set(loginText(this.login), { token: r.token, until: Date.now() + Math.max(60, (r.expiresIn ?? 3600) - 300) * 1000 });
    return r.token;
  }

  private async send<T>(method: string, path: string, body?: unknown, bearer?: string): Promise<T> {
    const form = body instanceof FormData;
    let res: Response;
    try {
      res = await secretFetch(`${HAMQTH_API}${path}`, {
        method,
        headers: {
          'User-Agent': USER_AGENT, Accept: 'application/json',
          ...(bearer ? { Authorization: `Bearer ${bearer}` } : {}),
          ...(body === undefined || form ? {} : { 'Content-Type': 'application/json' }),
        },
        body: body === undefined ? undefined : form ? body as FormData : JSON.stringify(body),
        signal: AbortSignal.timeout(form ? 180_000 : 60_000),
      }, this.fetchImpl);
    } catch (e) {
      if (e instanceof LockLost) throw e;
      throw new HamqthError(`HamQTH did not answer: ${this.redact((e as Error).message)}`, 0);
    }
    const text = await readText(res, LOG);
    let json: unknown;
    try { json = text ? JSON.parse(text) : undefined; } catch { json = undefined; }
    if (!res.ok) {
      const p = json as { detail?: string; title?: string } | undefined;
      const what = p?.detail ?? p?.title, ra = Number(res.headers.get('retry-after'));
      const msg = res.status === 401 ? `HamQTH refused the ${this.login.key ? 'API key' : 'login'}` : res.status === 429 ? "HamQTH's request limit was reached" : `HamQTH answered HTTP ${res.status}`;
      throw new HamqthError(this.redact(`${msg}${what ? `: ${what}` : ''}`).slice(0, 400), res.status, Number.isFinite(ra) && ra > 0 ? ra : undefined);
    }
    if (json === undefined && res.status !== 204) throw new HamqthError(`HamQTH answered HTTP ${res.status} without JSON`, 0);
    return json as T;
  }
}
