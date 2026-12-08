// Client for src/features/lookup.ts: callsign lookup (QRZ, local FCC license data, callook.info, cty), each field
// labelled with the provider it came from.
import { ApiError, netFetch } from '../api';

export type LookupSource = 'qrz' | 'fcc' | 'callook' | 'cty';
export interface LookupFields {
  name?: string; street?: string; city?: string; state?: string; zip?: string; county?: string; country?: string;
  grid?: string; lat?: number; lon?: number;
  licenseClass?: string; licenseStatus?: string; granted?: string; expires?: string; previousCall?: string;
  dxcc?: number; entity?: string; cqz?: number; ituz?: number; continent?: string;
  /** QSL manager (QRZ qslmgr). */
  qslVia?: string;
  /** Accepts LoTW, accepts eQSL, returns paper cards (QRZ lotw / eqsl / mqsl). Absent when unknown. */
  qslLotw?: boolean; qslEqsl?: boolean; qslPaper?: boolean;
  /** Attention line, printed above the mailing address. */
  attn?: string;
  email?: string; web?: string;
  /** Full URL of the QRZ primary photo. */
  photo?: string;
  aliases?: string[]; iota?: string; timeZone?: string;
  /** Hours from UTC. */
  utcOffset?: number;
}
export interface QslPrefs { lotw?: boolean; eqsl?: boolean; paper?: boolean; manager?: string; note?: string; attn?: string }
export type LookupField = keyof LookupFields;
export interface LookupSourceStatus { source: LookupSource; status: 'found' | 'not found' | 'error' | 'skipped'; cachedAt?: string; detail?: string }
export interface Lookup extends LookupFields {
  call: string;
  /** The licensed call behind a portable one (W1AW for VP2E/W1AW). */
  homeCall?: string;
  /** A license provider knew the call (the cty country alone does not count). */
  found: boolean;
  from: Partial<Record<LookupField, LookupSource>>;
  notes: Partial<Record<LookupField, string>>;
  sources: LookupSourceStatus[];
  /** The call's QRZ.com page. */
  qrzUrl: string;
  qsl: QslPrefs;
  /** Envelope address, attention line first, from one provider. */
  address?: { lines: string[]; from: LookupSource };
}

export const SOURCE_LABEL: Record<LookupSource, string> = { qrz: 'QRZ', fcc: 'FCC license data', callook: 'callook.info', cty: 'cty country file' };

async function get<T>(path: string): Promise<T> {
  const res = await netFetch(path);
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

export const lookupApi = {
  /** Look a call up (W1AW/P works; the slash is encoded). `refresh` skips the 30-day cache. */
  lookup: (call: string, refresh = false) => get<Lookup>(`/api/lookup/${encodeURIComponent(call.trim().toUpperCase())}${refresh ? '?refresh=1' : ''}`),
};

/** The providers that answered, for a "Source" line: "FCC license data, cty country file". */
export const lookupSources = (l: Lookup) => [...new Set(Object.values(l.from))].map((s) => SOURCE_LABEL[s!]).join(', ');

/**
 * The QSL line of a lookup card: "LoTW, eQSL, paper direct", "LoTW, paper via K9ABC", "No paper cards, LoTW", or null
 * when the lookup says nothing about QSLs.
 */
export function qslLine(q: QslPrefs): string | null {
  const parts: string[] = [];
  if (q.paper === false) parts.push('No paper cards');
  if (q.lotw) parts.push('LoTW');
  if (q.eqsl) parts.push('eQSL');
  if (q.paper === true) parts.push(q.manager ? `paper via ${q.manager}` : 'paper direct');
  else if (q.manager) parts.push(`via ${q.manager}`);
  // their own words from QRZ ("VIA BUREAU", "LOTW OR DIRECT WITH SASE"), in sentence case
  if (q.note) parts.push(`"${q.note.length > 80 ? `${q.note.slice(0, 78)}…` : q.note}"`);
  return parts.length ? parts.join(', ') : null;
}

/** Their local time from a UTC offset in hours: "14:05 (UTC+1)". */
export function localTime(offset: number, now = new Date()): string {
  const t = new Date(now.getTime() + offset * 3600_000);
  const sign = offset < 0 ? '-' : '+';
  const a = Math.abs(offset);
  const off = Number.isInteger(a) ? String(a) : `${Math.floor(a)}:${String(Math.round((a % 1) * 60)).padStart(2, '0')}`;
  return `${String(t.getUTCHours()).padStart(2, '0')}:${String(t.getUTCMinutes()).padStart(2, '0')} (UTC${sign}${off})`;
}
