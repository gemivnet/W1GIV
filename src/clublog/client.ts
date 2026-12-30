// The Club Log REST API (https://clublog.org/api/v1): JSON over HTTPS, the account's token as `Authorization: Bearer`.
//
// Club Log's own rules (support knowledge base, REST API articles, read 2026-12-16): 60 requests a minute, 500 general
// requests a UTC day, 10,000 QSO upload requests a day (POST /qso and /qso/batch). Errors come back as JSON
// { error: { code, message } }. 401 = the token was not accepted, and repeating it can get the address blocked for a
// while, so a refused token stops automatic runs until the token changes. 403 = the callsign is not on the account.
// 429 = a limit was reached: wait for Retry-After. 422 = the request needs correcting. The token is a secret: it goes
// in the header only, and redact() takes it out of any message that is kept.

import { LockLost } from '../locks.js';
import { USER_AGENT } from '../qrzlog/client.js';
import { LOG, readText, secretFetch } from '../net.js';

export const CLUBLOG_API = process.env.CLUBLOG_API_URL || 'https://clublog.org/api/v1';

export class ClublogError extends Error {
  constructor(message: string, readonly status: number, readonly code?: string, readonly retryAfterS?: number) { super(message); }
}

/** Take a token out of anything about to be stored or shown. */
export function redact(s: string, token: string): string {
  return token ? s.split(token).join('[token]') : s;
}

export async function clublogRequest<T>(token: string, method: 'GET' | 'POST' | 'DELETE', path: string, body?: unknown, fetchImpl: typeof fetch = fetch): Promise<T> {
  let res: Response;
  try {
    res = await secretFetch(`${CLUBLOG_API}${path}`, {
      method,
      headers: { Authorization: `Bearer ${token}`, 'User-Agent': USER_AGENT, Accept: 'application/json', ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(60_000),
    }, fetchImpl);
  } catch (e) {
    if (e instanceof LockLost) throw e;
    throw new ClublogError(`Club Log did not answer: ${redact((e as Error).message, token)}`, 0);
  }
  const text = await readText(res, LOG);
  let json: unknown;
  try { json = text ? JSON.parse(text) : undefined; } catch { json = undefined; }
  if (!res.ok) {
    const err = (json as { error?: { code?: string; message?: string } } | undefined)?.error;
    const ra = Number(res.headers.get('retry-after'));
    const what = err?.message ? `: ${err.message}` : '';
    const msg = res.status === 401 ? `Club Log refused the token${what}`
      : res.status === 403 ? `Club Log refused the request${what}`
      : res.status === 429 ? `Club Log's request limit was reached${what}`
      : `Club Log answered HTTP ${res.status}${what}`;
    throw new ClublogError(redact(msg, token).slice(0, 400), res.status, err?.code, Number.isFinite(ra) && ra > 0 ? ra : undefined);
  }
  if (json === undefined) throw new ClublogError(`Club Log answered HTTP ${res.status} without JSON`, res.status);
  return json as T;
}
