// Query string helpers (no React, so tests can import them).

/** `search` ("?a=1&b=2" or "") with `key` set to `value`, or removed when the value is `initial`. */
export function withQuery(search: string, key: string, value: string, initial: string): string {
  const q = new URLSearchParams(search);
  if (value === initial) q.delete(key); else q.set(key, value);
  const s = q.toString();
  return s ? `?${s}` : '';
}
