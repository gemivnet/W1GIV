// Client for src/features/part97.ts: 47 CFR Part 97 from the eCFR, cached by the server and refreshed weekly.
import { ApiError, netFetch } from '../api';

export interface SectionRef { num: string; heading: string; reserved: boolean }
export interface SubpartList { id: string; title: string; sections: SectionRef[] }
export interface Part97List {
  /** eCFR's "current as of" date (YYYY-MM-DD), and when the server fetched it (ISO); null before the first fetch. */
  asOf: string | null; fetchedAt: string | null;
  /** Why the last refresh failed, if it did (the cached copy is still shown). */
  error: string | null;
  source: string;
  subparts: SubpartList[];
}
/** Paragraph text carries italics between U+E000 and U+E001. */
export type Block =
  | { k: 'p'; level: number; text: string }
  | { k: 'note'; text: string }
  | { k: 'table'; head: string[][]; rows: string[][] };
export interface Part97Section {
  num: string; heading: string; subpart: { id: string; title: string }; reserved: boolean;
  blocks: Block[];
  /** The trailing source / amendment note, e.g. "[54 FR 25857, June 20, 1989, as amended at ...]". */
  citation: string;
  /** The station note from src/features/part97-notes.ts; empty means none. */
  note: string;
  ecfrUrl: string; asOf: string | null; fetchedAt: string | null;
}
export interface Part97Hit { num: string; heading: string; snippet: string }

async function get<T>(path: string): Promise<T> {
  const res = await netFetch(path);
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

export const part97Api = {
  list: () => get<Part97List>('/api/part97'),
  section: (num: string) => get<Part97Section>(`/api/part97/section/${encodeURIComponent(num)}`),
  search: (q: string) => get<{ q: string; results: Part97Hit[] }>(`/api/part97/search?q=${encodeURIComponent(q)}`).then((r) => r.results),
};
