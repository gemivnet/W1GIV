// Client for src/features/lookup.ts: callsign lookup (QRZ, local FCC license data, callook.info, cty), each field
// labelled with the provider it came from.
import { ApiError, netFetch } from '../api';

export type LookupSource = 'qrz' | 'fcc' | 'callook' | 'cty';
export interface LookupFields {
  name?: string; city?: string; state?: string; zip?: string; county?: string; country?: string;
  grid?: string; lat?: number; lon?: number;
  licenseClass?: string; licenseStatus?: string; granted?: string; expires?: string; previousCall?: string;
  dxcc?: number; entity?: string; cqz?: number; ituz?: number; continent?: string;
}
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
