// The QRZ Logbook API: one POST endpoint, form fields KEY and ACTION (STATUS, INSERT, FETCH) plus ADIF or OPTION.
//
// Replies are key=value pairs joined by &: RESULT=OK | FAIL | AUTH | REPLACE, REASON on failure, LOGID on insert,
// COUNT on fetch. A bad key answers STATUS=AUTH or RESULT=AUTH. FETCH returns the records as ADIF=..., HTML-escaped
// (&lt;CALL:5&gt;...), so the reply is split only before an UPPERCASE key followed by "=", never on an entity.
// The key is a secret: it goes in the form body only, and redact() takes it out of any message that is kept.

import { LockLost } from '../locks.js';
import { readFileSync } from 'node:fs';
import { parseAdif, type AdifRecord } from '../adif.js';
import { LOG, readText, secretFetch } from '../net.js';

export const QRZ_LOGBOOK_URL = process.env.QRZ_LOGBOOK_URL || 'https://logbook.qrz.com/api';

let version = '0';
try { version = (JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8')) as { version?: string }).version ?? '0'; } catch { /* unknown */ }
export const USER_AGENT = `w1giv/${version}`;

export interface QrzReply {
  /** RESULT (or STATUS when the reply has no RESULT), upper case. */
  result: string;
  reason?: string;
  logid?: string;
  count?: number;
  /** FETCH: the records, unescaped. */
  records: AdifRecord[];
  /** Every key=value pair (DATA's own pairs merged in). */
  raw: Record<string, string>;
}

export class QrzAuthError extends Error {}

const ENTITIES: Record<string, string> = { '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#39;': "'", '&apos;': "'", '&amp;': '&' };
export function unescapeHtml(s: string): string {
  return s.replace(/&(lt|gt|quot|#39|apos|amp);/g, (m) => ENTITIES[m] ?? m);
}

/** A value as sent: URL-decoded only when it is URL-encoded (QRZ's reasons come with plain spaces). */
function value(v: string): string {
  if (!/%[0-9A-Fa-f]{2}/.test(v)) return v;
  try { return decodeURIComponent(v.replace(/\+/g, ' ')); } catch { return v; }
}

function pairs(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of text.trim().split(/&(?=[A-Z][A-Z0-9_]*=)/)) {
    const i = part.indexOf('=');
    if (i <= 0) continue;
    out[part.slice(0, i)] = part.slice(i + 1);
  }
  return out;
}

export function parseReply(text: string): QrzReply {
  const raw0 = pairs(text);
  const raw: Record<string, string> = {};
  for (const [k, v] of Object.entries(raw0)) raw[k] = k === 'ADIF' ? v : value(v);
  // STATUS puts the book's details in DATA, itself key=value pairs (sometimes URL-encoded as one value)
  if (raw.DATA && raw.DATA.includes('=')) for (const [k, v] of Object.entries(pairs(raw.DATA))) if (!(k in raw)) raw[k] = value(v);
  let records: AdifRecord[] = [];
  if (raw0.ADIF !== undefined) {
    let adif = raw0.ADIF;
    if (!adif.includes('<') && !adif.includes('&lt;')) adif = value(adif);
    adif = unescapeHtml(adif);
    records = parseAdif(adif).records;
  }
  const count = raw.COUNT !== undefined && /^\d+$/.test(raw.COUNT.trim()) ? Number(raw.COUNT) : undefined;
  return {
    result: (raw.RESULT ?? raw.STATUS ?? '').trim().toUpperCase(),
    reason: raw.REASON?.trim() || undefined,
    logid: raw.LOGID?.trim() || raw.LOGIDS?.trim() || undefined,
    count,
    records,
    raw,
  };
}

export const isAuth = (r: QrzReply) =>
  r.result === 'AUTH' || r.raw.STATUS?.toUpperCase() === 'AUTH' || /invalid api key|api key (is )?(invalid|required)|access denied/i.test(r.reason ?? '');

/** QRZ's answer to a QSO it already has. */
export const isDuplicate = (r: QrzReply) => /duplicate/i.test(r.reason ?? '');

/** Take a key out of anything about to be stored or shown. */
export function redact(s: string, key: string): string {
  return key ? s.split(key).join('[key]') : s;
}

export async function qrzPost(key: string, form: Record<string, string>, fetchImpl: typeof fetch = fetch): Promise<QrzReply> {
  let res: Response;
  try {
    res = await secretFetch(QRZ_LOGBOOK_URL, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded', 'User-Agent': USER_AGENT },
      body: new URLSearchParams({ KEY: key, ...form }).toString(),
      signal: AbortSignal.timeout(30_000),
    }, fetchImpl);
  } catch (e) {
    if (e instanceof LockLost) throw e;
    // no `cause`: the original message is not redacted and could show the API key
    // eslint-disable-next-line preserve-caught-error
    throw new Error(`QRZ did not answer: ${redact((e as Error).message, key)}`);
  }
  const text = await readText(res, LOG);
  if (!res.ok) throw new Error(`QRZ answered HTTP ${res.status}`);
  return parseReply(text);
}
