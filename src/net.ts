// What answers us is not trusted: a redirect may not lead into the house (or, for a request that carries a key or a
// password, to any other host), and an answer is read only here, up to a size counted after decompression. Every
// outgoing request and every read of one goes through this file; test/feed-limits.test.ts keeps it so. The Rust twin is
// rust/crates/server/src/http.rs.
import { BlockList, isIP } from 'node:net';

/** Small XML and JSON answers (a lookup, solar, the contest calendar). */
export const SMALL = 2 << 20;
/** Sheets, the country file, orbital elements, PSK Reporter, WSPR. */
export const FEED = 20 << 20;
/** The eCFR and SatNOGS. */
export const BIG = 40 << 20;
/** The list of LoTW users. */
export const USERS = 60 << 20;
/** LoTW reports and logbook downloads: a big log is honest. */
export const LOG = 200 << 20;

const MAX_HOPS = 5;

const PRIVATE = new BlockList();
for (const [net, bits] of [['0.0.0.0', 8], ['10.0.0.0', 8], ['100.64.0.0', 10], ['127.0.0.0', 8], ['169.254.0.0', 16],
  ['172.16.0.0', 12], ['192.168.0.0', 16], ['224.0.0.0', 4], ['255.255.255.255', 32]] as const) PRIVATE.addSubnet(net, bits, 'ipv4');
for (const [net, bits] of [['::', 127], ['fc00::', 7], ['fe80::', 10], ['ff00::', 8]] as const) PRIVATE.addSubnet(net, bits, 'ipv6');

/** An address or name that only means something on this machine or this network. */
function local(u: URL): boolean {
  const h = u.hostname.replace(/^\[|\]$/g, '').replace(/\.+$/, '').toLowerCase();
  const v = isIP(h);
  if (v) return PRIVATE.check(h, v === 4 ? 'ipv4' : 'ipv6');
  return !h.includes('.') || /\.(localhost|local|internal|home\.arpa)$/.test(h);
}

/** Whether a redirect from the last of `before` to `next` is followed. `secret`: the request carries a key or password. */
export function mayFollow(before: URL[], next: URL, secret: boolean): boolean {
  const first = before[0]!, last = before[before.length - 1]!;
  if (before.length > MAX_HOPS || !/^https?:$/.test(next.protocol)) return false;
  if (last.protocol === 'https:' && next.protocol !== 'https:') return false;
  // the same host and port again is where the request was already sent, wherever that is; so is its https
  const same = (a: URL) => a.host === next.host || (a.hostname === next.hostname && a.protocol === 'http:' && !a.port && !next.port);
  if (secret && !same(first)) return false;
  return !local(next) || same(last);
}

async function follow(secret: boolean, url: string | URL, init: RequestInit | undefined, fetchImpl: typeof fetch): Promise<Response> {
  let at = new URL(url), opts: RequestInit = { ...init, redirect: 'manual' };
  const before: URL[] = [];
  for (;;) {
    const res = await fetchImpl(at.href, opts);
    const to = [301, 302, 303, 307, 308].includes(res.status) ? res.headers.get('location') : null;
    if (to === null) return res;
    await res.body?.cancel();
    before.push(at);
    const next = new URL(to, at);
    if (!mayFollow(before, next, secret)) throw new TypeError('fetch failed', { cause: new Error('redirect refused') });
    // as fetch itself does: a POST redirected this way is asked again as a GET, and a token stays at its origin
    const headers = new Headers(opts.headers);
    if (res.status === 303 || ((res.status === 301 || res.status === 302) && opts.method === 'POST')) {
      opts = { ...opts, method: 'GET', body: undefined };
      headers.delete('content-type');
    }
    if (next.origin !== at.origin) headers.delete('authorization');
    opts = { ...opts, headers };
    at = next;
  }
}

/** fetch for a public feed. */
export const safeFetch = (url: string | URL, init?: RequestInit, fetchImpl: typeof fetch = fetch): Promise<Response> => follow(false, url, init, fetchImpl);
/** fetch with a password, a key or a token in the request: a redirect stays on the host it was sent to. */
export const secretFetch = (url: string | URL, init?: RequestInit, fetchImpl: typeof fetch = fetch): Promise<Response> => follow(true, url, init, fetchImpl);

export class TooLarge extends Error {
  constructor(max: number) { super(`the answer was too large (over ${max >> 20} MB)`); }
}

/** The whole body, at most `max` bytes of it, never held past that. */
export async function readBytes(res: Response, max: number): Promise<Buffer> {
  const parts: Uint8Array[] = [];
  let size = 0;
  // leaving the loop by the throw cancels the rest of the download
  for await (const chunk of res.body ?? []) {
    size += chunk.length;
    if (size > max) throw new TooLarge(max);
    parts.push(chunk);
  }
  return Buffer.concat(parts);
}

/** As `res.text()`: UTF-8 without a byte order mark. */
export const readText = async (res: Response, max: number): Promise<string> => new TextDecoder().decode(await readBytes(res, max));
export const readJson = async (res: Response, max: number): Promise<unknown> => JSON.parse(await readText(res, max));
