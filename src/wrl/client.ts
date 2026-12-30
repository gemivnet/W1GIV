// The World Radio League API v1 (https://api.worldradioleague.com, its OpenAPI document read and the calls below tried
// 2026-12-19).
//
// Every request carries the user's own key (`Authorization: Bearer wrl_live_...`, made under Integrations, Developer API;
// one per account, free). Every answer is { data, meta, error: { code, message, field, existingContactId } }. Reads and
// writes have their own budgets: 120 and 60 a minute, 20,000 and 5,000 a day; a 429 says how long in Retry-After. The key
// goes in the header only, and redact() takes it out of any message that is kept.

import { LockLost } from '../locks.js';
import { scryptSync } from 'node:crypto';
import { USER_AGENT } from '../qrzlog/client.js';
import { LOG, readText, secretFetch } from '../net.js';

const api = () => process.env.WRL_API_URL || 'https://api.worldradioleague.com';

export class WrlError extends Error {
  constructor(message: string, readonly status: number, readonly code = '', readonly existing?: string, readonly retryAfterS?: number) { super(message); }
}

/** Tells a refused key from another one without keeping it. Slow on purpose, as loginId in ../hamqth/client.ts. */
export const keyId = (key: string): string => scryptSync(key, 'w1giv wrl', 16).toString('hex');

export interface Reply<T> { data: T; meta: { nextCursor?: string | null } | null }

export class Wrl {
  constructor(private readonly key: string, private readonly fetchImpl: typeof fetch = fetch) {}

  redact(s: string): string { return s.split(this.key).join('[secret]'); }

  async request<T>(method: 'GET' | 'POST' | 'PATCH' | 'DELETE', path: string, body?: unknown): Promise<Reply<T>> {
    const res = await this.send(`${api()}${path}`, {
      method,
      headers: { 'User-Agent': USER_AGENT, Accept: 'application/json', Authorization: `Bearer ${this.key}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(60_000),
    });
    const text = await readText(res, LOG);
    let j: { data?: T; meta?: Reply<T>['meta']; error?: { code?: string; message?: string; field?: string; existingContactId?: string } | null } | undefined;
    try { j = text ? JSON.parse(text) : undefined; } catch { j = undefined; }
    if (!res.ok) {
      const e = j?.error, ra = Number(res.headers.get('retry-after'));
      const msg = res.status === 401 ? 'World Radio League refused the API key' : res.status === 429 ? "World Radio League's request limit was reached" : `World Radio League answered HTTP ${res.status}`;
      const what = e?.message ? `${e.message}${e.field ? ` (${e.field})` : ''}` : '';
      throw new WrlError(this.redact(`${msg}${what ? `: ${what}` : ''}`).slice(0, 400), res.status, e?.code, e?.existingContactId, Number.isFinite(ra) && ra > 0 ? ra : undefined);
    }
    if (j?.data === undefined) throw new WrlError(`World Radio League answered HTTP ${res.status} without data`, 0);
    return { data: j.data, meta: j.meta ?? null };
  }

  /** The ADIF file of an import, to the address the import gave: their file storage, so without the key. */
  async putFile(url: string, adif: string): Promise<void> {
    if (!/^https:\/\//.test(url) && !process.env.WRL_API_URL) throw new WrlError('World Radio League gave no usable upload address', 0);
    const res = await this.send(url, { method: 'PUT', headers: { 'User-Agent': USER_AGENT, 'Content-Type': 'text/plain' }, body: adif, signal: AbortSignal.timeout(180_000) });
    if (!res.ok) throw new WrlError(`World Radio League did not take the file: HTTP ${res.status}`, 0);
  }

  private async send(url: string, init: RequestInit): Promise<Response> {
    try { return await secretFetch(url, init, this.fetchImpl); } catch (e) { if (e instanceof LockLost) throw e; throw new WrlError(`World Radio League did not answer: ${this.redact((e as Error).message)}`, 0); }
  }
}
