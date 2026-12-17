// Advice for the Digital page (src/features/digital/): who can hear you, who to call, how the last try went, which
// band. Advice only: nothing here transmits. Polled about every 2 s beside /api/wsjtx.
import { netFetch } from '../api';

/** The best evidence that a station can hear you. Absent = unknown, never "no". */
export interface Hears {
  /** them: they reported your signal. neighbor: they reported a station in your grid square. area: receivers near them reported you. weak: only that you copy them (a guess). */
  kind: 'them' | 'neighbor' | 'area' | 'weak';
  snr: number | null; agoMin: number | null;
  /** Plain words: "heard you 6 min ago at -12". */
  text: string;
  /** 0 to 1, how much this says. */
  strength: number;
}
export interface CallAdvice {
  hears: Hears | null;
  /** Awards this contact would move, best first: "New DXCC: Japan", "Unconfirmed state: Ohio". */
  why: { kind: 'entity' | 'entity-band' | 'entity-confirm' | 'state' | 'state-confirm' | 'grid' | 'grid-confirm' | 'grid-band-confirm' | 'zone' | 'call'; text: string; big: boolean; /** For a chip. */ short?: string; /** They hardly use LoTW, and LoTW is what is missing. */ weak?: 'none' | 'idle' }[];
  /** LoTW: last upload date when they use it, null when they do not, absent while the list has not loaded. */
  lotw?: { last: string } | null;
  worked: { n: number; last: string; bands: string[] } | null;
  /** Your calls to them on this band in the last 24 h that led nowhere. */
  missed: number;
  score: number;
  /** How much a call is worth now: must (new DXCC, zone, state, or a grid being looked for), worth, plain, skip. */
  tier?: 'must' | 'worth' | 'plain' | 'skip';
  /** Their grid, and whether you have contacted it. */
  grid?: { g: string; have: 'no' | 'other-band' | 'yes' };
  /** The chance they answer a call now; absent for a station calling us. */
  chance?: { pct: number; why: string };
}
export interface QsoStrip {
  call: string; instance: string;
  /** calling (you called them), answered (they came back), reports, rogers (RR73 or 73 left), done, stalled */
  stage: 'cq' | 'calling' | 'answered' | 'reports' | 'rogers' | 'done' | 'stalled';
  /** Steps done of 5: call, report, R-report, RR73, 73. */
  step: number;
  /** "Sending your report", "Waiting for RR73", in plain words. */
  now: string; next: string;
  tries: number; triesLimit: number;
  sinceMs: number;
  hears: Hears | null;
  /** A message of theirs that can pick the contact back up (seq for wsjtxApi.reply), when it has stalled. */
  rescue: { seq: number; message: string } | null;
  /** Both reports went across, WSJT-X has not logged it: can be logged by hand. */
  canLog: boolean;
}
export interface TryResult { id: number; at: string; call: string; band: string; tries: number; outcome: 'worked' | 'no-answer' | 'lost'; cause: 'busy' | 'not-copied' | 'faded' | 'you' | 'unknown'; text: string; confidence: 'likely' | 'maybe' | 'unknown'; /** A tail-end call. */ tail?: boolean }
export interface DigitalAdvice {
  at: string; instance: string | null; band: string;
  calls: Record<string, CallAdvice>;
  /** Who to call next, with a decode that can be answered now. Null when nobody stands out or a QSO is on. */
  best: { call: string; seq: number; reason: string } | null;
  qso: QsoStrip | null;
  /** A power to try, from how strongly stations report you; null when it is fine or not known. */
  power?: { watts: number; why: string } | null;
  /** The newest tries, newest first (10 at most). */
  tries: TryResult[];
  /** Last 60 minutes by band. */
  bands: { band: string; hearYou: number; youHear: number; far: string | null; text: string }[];
  /** Quiet transmit offsets in Hz, best first; empty when too little was decoded. */
  quiet: { df: number; text: string }[];
  session: { since: string; qsos: number; perHour: number; called: number; unanswered: number; newOnes: number } | null;
  /** How often calls like these got an answer: plain counts; percent only past 200 tries, with how right it has been. */
  odds: { tries: number; answered: number; percentReady: boolean; calibration: string | null; /** How right the chance of an answer has been. */ record?: string | null; /** Tail-ends, counted apart. */ tails?: { n: number; worked: number } };
}
export interface ReviewItem { call: string; entity: string; why: string; band: string; times: number; hears: string | null; usually: string | null; last: string }
export interface DecodeRow { at: string; band: string; mode: string; snr: number; df: number; message: string; call: string | null }

async function get<T>(path: string): Promise<T> {
  const r = await netFetch(path);
  const j = await r.json().catch(() => undefined) as T & { error?: string };
  if (!r.ok) throw new Error(j?.error ?? `HTTP ${r.status}`);
  return j;
}
async function post<T>(path: string, body: unknown): Promise<T> {
  const r = await netFetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const j = await r.json().catch(() => undefined) as T & { error?: string };
  if (!r.ok) throw new Error(j?.error ?? `HTTP ${r.status}`);
  return j;
}
export const digitalApi = {
  advice: (instance?: string, need = '') => get<DigitalAdvice>(`/api/digital/advice?${new URLSearchParams({ ...(instance ? { id: instance } : {}), ...(need ? { need } : {}) }).toString()}`),
  /** Needed stations decoded and not worked since `days` ago. */
  review: (days = 1) => get<{ from: string; items: ReviewItem[] }>(`/api/digital/review?days=${days}`),
  /** Saved decodes, newest first: a call or text; every decode is kept. */
  history: (q: string, limit = 100) => get<{ rows: DecodeRow[]; complete?: boolean; searchedTo?: string | null }>(`/api/digital/messages?q=${encodeURIComponent(q)}&limit=${limit}`),
  /** Log the contact under way (or just ended) with this station by hand. */
  logNow: (call: string) => post<{ id: number }>('/api/digital/log', { call }),
};
