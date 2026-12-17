// Client for src/features/nets.ts: the nets calendar (followed directory nets, your own nets and skeds, hamfests,
// contests), the area net directory, your nets CRUD, check-ins and hamfests.
import { ApiError, netFetch } from '../api';

export type Kind = 'net' | 'sked' | 'contest' | 'hamfest' | 'sat';
export interface Checkin { id: number; at: string; source: string; ref: string; name: string; occurrence: string; heard: string; notes: string }
export interface CalEvent {
  id: string; kind: Kind; source: 'directory' | 'mine' | 'contest' | 'hamfest' | 'sats'; ref: string; title: string;
  /** Local date ("YYYY-MM-DD") and time ("HH:MM") in the calendar zone; time null = all day. */
  date: string; endDate?: string; time: string | null; endTime?: string | null;
  start: string | null; end: string | null; occurrence: string;
  freq?: string; freqs?: string[]; mode?: string; tone?: string; ncs?: string; reminderMin?: number | null; notes?: string;
  status?: string; sponsor?: string; location?: string; address?: string; type?: string; info?: string; links?: string[];
  price?: string; timeText?: string; cancelled?: boolean; schedule?: string;
  /** a directory net you follow, or one of your own */ following?: boolean;
  checkins?: { count: number; of: number; last: string | null };
  checkedIn?: Checkin | null;
}
export interface SourceState { configured: boolean; attemptedAt: string | null; okAt: string | null; error: string | null; rows: number | null; updated: string | null }
export interface Calendar { from: string; to: string; today: string; zone: string; events: CalEvent[]; contestsError?: string; directory: SourceState; hamfests: SourceState }
export interface DirFreq { freq: string; offset: string; pl: string; link: string; location: string; label: string; text: string; band?: string }
export interface DirectoryNet {
  key: string; name: string; day: string; time: string; at: string | null; sponsor: string; location: string; type: string;
  freqs: DirFreq[]; bands: string[]; info: string; links: string[]; lastChecked: string;
  schedule: 'weekly' | 'yearly' | 'once' | 'unscheduled' | 'unparsed'; flagged: boolean; following: boolean;
}
export interface Hamfest {
  key: string; state: string; dateText: string; start: string | null; end: string | null; time: string; name: string;
  location: string; address: string; price: string; website: string; link?: string; comment: string; cancelled: boolean;
}
export interface MyNet {
  id: number; kind: 'net' | 'sked'; name: string; freq: string; mode: string; tone: string; recurrence: string; time: string;
  durationMin: number | null; ncs: string; reminderMin: number | null; notes: string; status: string; following: boolean;
  createdAt: string; updatedAt: string; rule: string;
}
export type MyNetInput = Partial<Omit<MyNet, 'id' | 'createdAt' | 'updatedAt' | 'rule'>>;

async function req<T>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
  const res = await netFetch(path, init?.body === undefined ? { method: init?.method } : {
    method: init.method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(init.body),
  });
  const body = await res.json().catch(() => undefined);
  if (!res.ok) throw new ApiError(res.status, (body as { error?: string } | undefined)?.error ?? `HTTP ${res.status}`, body);
  return body as T;
}

const qs = (p: Record<string, string | undefined>) => {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(p)) if (v) q.set(k, v);
  const s = q.toString();
  return s ? `?${s}` : '';
};

export const netsApi = {
  /** Occurrences between two dates (inclusive), or the current week/month when from is left out. */
  calendar: (p: { from?: string; to?: string; view?: 'week' | 'month' } = {}) => req<Calendar>(`/api/nets/calendar${qs(p)}`),
  /** The next followed nets and skeds (yours and followed directory nets), soonest first. */
  next: (limit = 3) => req<CalEvent[]>(`/api/nets/next?limit=${limit}`),
  /** The next nets from the whole directory and your own (two days ahead), followed or not, soonest first. */
  nextAll: (limit = 5) => req<CalEvent[]>(`/api/nets/next?limit=${limit}&all=1`),
  directory: (p: { q?: string; day?: string; band?: string } = {}) => req<{ nets: DirectoryNet[]; source: SourceState }>(`/api/nets/directory${qs(p)}`),
  follow: (key: string, on: boolean) => req<{ key: string; following: boolean }>(`/api/nets/directory/${encodeURIComponent(key)}/follow`, { method: on ? 'POST' : 'DELETE' }),
  mine: () => req<MyNet[]>('/api/nets/mine'),
  create: (n: MyNetInput) => req<MyNet>('/api/nets/mine', { method: 'POST', body: n }),
  update: (id: number, n: MyNetInput) => req<MyNet>(`/api/nets/mine/${id}`, { method: 'PUT', body: n }),
  remove: (id: number) => req<{ deleted: number }>(`/api/nets/mine/${id}`, { method: 'DELETE' }),
  /** Check in to one occurrence; sending `heard` again for the same occurrence adds the list to that check-in. */
  checkIn: (e: Pick<CalEvent, 'source' | 'ref' | 'title' | 'occurrence'>, extra: { heard?: string; notes?: string } = {}) =>
    req<Checkin>('/api/nets/checkins', { method: 'POST', body: { source: e.source, ref: e.ref, name: e.title, occurrence: e.occurrence, ...extra } }),
  hamfests: (upcoming = true) => req<{ hamfests: Hamfest[]; source: SourceState }>(`/api/hamfests${upcoming ? '?upcoming=1' : ''}`),
};

/** The next followed net or sked (for Operate's Up next), or null when nothing is followed in the next 14 days. */
export const nextFollowedNet = (): Promise<CalEvent | null> => netsApi.next(1).then((l) => l[0] ?? null);
